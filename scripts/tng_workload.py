#!/usr/bin/env python3
"""Local, disposable Linux transfer and storage replay for a specific executable."""
import argparse
import contextlib
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import secrets
import shutil
import statistics
import tempfile
import threading
import time
from http.server import HTTPServer

from practice_download import Session, Tracker, encode, require, wait_for

MIB = 1024 * 1024


def timing(samples):
    if not samples:
        return {'samples': 0}
    ordered = sorted(samples)
    return {'samples': len(ordered), 'p50_ms': statistics.median(ordered),
            'p95_ms': ordered[math.ceil(len(ordered) * .95) - 1], 'max_ms': ordered[-1]}


def cpu(pid):
    stat = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()
    return (int(stat[11]) + int(stat[12])) / os.sysconf('SC_CLK_TCK')


def peak(pid):
    for line in Path(f'/proc/{pid}/status').read_text().splitlines():
        if line.startswith('VmHWM:'):
            return int(line.split()[1])
    return None


def digest(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def fixture(path, size_mib, url):
    piece = MIB // 4
    hashes = bytearray()
    with path.open('xb') as f:
        for _ in range(size_mib * 4):
            data = secrets.token_bytes(piece)
            f.write(data)
            hashes.extend(hashlib.sha1(data, usedforsecurity=False).digest())
        f.flush()
        os.fsync(f.fileno())
    info = {'name': path.name, 'length': size_mib * MIB, 'piece length': piece,
            'pieces': bytes(hashes), 'private': 1}
    return encode({'announce': url, 'info': info}), digest(path)


@contextlib.contextmanager
def playback(path, samples):
    # 128 KiB every 10 ms. Report actual read latency and underruns separately.
    stop = threading.Event()
    errors = []

    def read():
        try:
            with path.open('rb', buffering=0) as source:
                while not stop.is_set():
                    start = time.monotonic()
                    buf = source.read(128 * 1024)
                    if not buf:
                        source.seek(0)
                        continue
                    elapsed = time.monotonic() - start
                    samples.append(elapsed * 1000)
                    stop.wait(max(0, .010 - elapsed))
        except OSError as exc:
            errors.append(exc)
    worker = threading.Thread(target=read, daemon=True)
    worker.start()
    try:
        yield
    finally:
        stop.set()
        worker.join()
        if errors:
            raise errors[0]


def maintain(client, path, expected, timeout):
    start = time.monotonic()
    client.call(path + '/recheck', 'POST')
    wait_for(lambda: client.call(path)['amount_left'] == 0, 'full verification', timeout)
    checked = time.monotonic()
    target = client.data / 'archive'
    target.mkdir()
    receipt = client.call(path, 'PUT', {'save_path': str(target)})
    if receipt and receipt.get('job_id'):
        def finished():
            job = client.call('/api/v1/jobs/' + receipt['job_id'])
            require(job['state'] not in ('failed', 'cancelled'), 'Storage move failed')
            return job['state'] == 'completed'
        wait_for(finished, 'storage job', timeout)
    wait_for(lambda: client.call(path)['save_path'] == str(target), 'move confirmation', timeout)
    moved = time.monotonic()
    require(digest(target / 'existing.bin') == expected, 'Moved bytes differ')
    return {'recheck_ms': (checked - start) * 1000, 'move_ms': (moved - checked) * 1000}


def evict(path):
    # Per-file advice only. Never change machine-wide page cache settings.
    with path.open('rb') as source:
        os.posix_fadvise(source.fileno(), 0, 0, os.POSIX_FADV_DONTNEED)


def trial(args, root, tracker, mixed):
    seed, client = Session(root / 'seed'), Session(root / 'client')
    require(len({seed.api_port, seed.peer, client.api_port, client.peer}) == 4, 'Port collision')
    url = f'http://127.0.0.1:{tracker.server_port}/announce'
    tracker.peers = {seed.peer: [], client.peer: []}
    transfer, expected = fixture(seed.data / 'download.bin', args.mib, url)
    if mixed:
        existing, checksum = fixture(client.data / 'existing.bin', args.mib, url)
        fixture(root / 'playback.bin', min(256, args.mib), url)
        if args.evict_fixtures:
            evict(client.data / 'existing.bin')
            evict(root / 'playback.bin')
    readings, poll = [], []
    result = {'mode': 'mixed' if mixed else 'transfer', 'mib': args.mib}
    with seed.run(args.daemon) as sender, client.run(args.daemon) as receiver:
        if mixed:
            other = '/api/v1/torrents/' + client.add(existing)
        info_hash = seed.add(transfer)
        path = '/api/v1/torrents/' + info_hash
        seed.call(path + '/recheck', 'POST')
        wait_for(lambda: seed.call(path)['amount_left'] == 0, 'seed check', args.timeout)
        seed.call(path + '/start', 'POST')
        wait_for(lambda: seed.call(path)['state'] == 'seeding', 'seed', args.timeout)
        require(client.add(transfer) == info_hash, 'Hash mismatch')
        if args.evict_fixtures:
            evict(seed.data / 'download.bin')
        with playback(root / 'playback.bin', readings) if mixed else contextlib.nullcontext():
            start_cpu = [cpu(p.pid) for p in (sender, receiver)]
            start = time.monotonic()
            client.call(path + '/start', 'POST')
            if mixed:
                result.update(maintain(client, other, checksum, args.timeout))

            def done():
                before = time.monotonic()
                row = client.call(path)
                poll.append((time.monotonic() - before) * 1000)
                return row['amount_left'] == 0 and not row.get('finalizing')
            wait_for(done, 'transfer', args.timeout)
            elapsed = time.monotonic() - start
            for i, (role, proc) in enumerate([('sender', sender), ('receiver', receiver)]):
                result[role] = {'peak_rss_kib': peak(proc.pid),
                                'cpu_seconds_per_gib': (cpu(proc.pid) - start_cpu[i]) * 1024 / args.mib}
        require(digest(client.data / 'download.bin') == expected, 'Downloaded bytes differ')
        require(not mixed or readings, 'No playback reads recorded')
        result.update(window_seconds=elapsed, payload_mib_per_second=args.mib / elapsed,
                      api=timing(poll), reads=timing(readings), reads_over_10ms=sum(t > 10 for t in readings),
                      verified=True)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('daemon', type=Path)
    parser.add_argument('scratch', type=Path, help='Existing directory on the volume to measure')
    parser.add_argument('--medium', choices=['unknown', 'virtual', 'ram', 'ssd', 'hdd', 'nas'], default='unknown')
    parser.add_argument('--mib', type=int, default=64)
    parser.add_argument('--repeat', type=int, default=1)
    parser.add_argument('--timeout', type=int, default=300)
    parser.add_argument('--evict-fixtures', action='store_true', help='Request cache eviction on test files only')
    args = parser.parse_args()
    args.daemon = args.daemon.resolve(strict=True)
    args.scratch = args.scratch.resolve(strict=True)
    if not 1 <= args.mib <= 16384 or not 1 <= args.repeat <= 100 or args.timeout <= 0:
        parser.error('Use 1–16384 MiB, 1–100 repeats and a positive timeout.')
    if platform.system() != 'Linux' or not args.scratch.is_dir():
        parser.error('Choose an existing Linux test directory.')
    meta = dict(binary_sha256=digest(args.daemon), kernel=platform.release(), arch=platform.machine(),
                medium=args.medium, eviction_requested=args.evict_fixtures, filesystem_block_bytes=os.statvfs(args.scratch).f_frsize)
    with HTTPServer(('127.0.0.1', 0), Tracker) as tracker:
        threading.Thread(target=tracker.serve_forever, daemon=True).start()
        try:
            for iteration in range(args.repeat):
                for mixed in ([True, False] if iteration % 2 else [False, True]):
                    require(shutil.disk_usage(args.scratch).free >= (args.mib * 5 + 96) * MIB,
                            'Insufficient free space for a disposable trial')
                    with tempfile.TemporaryDirectory(prefix='tng-mixed-', dir=args.scratch) as tmp:
                        record = trial(args, Path(tmp), tracker, mixed)
                    print(json.dumps({**meta, 'iteration': iteration + 1, **record}), flush=True)
        finally:
            tracker.shutdown()


if __name__ == '__main__':
    main()
