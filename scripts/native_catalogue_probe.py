#!/usr/bin/env python3
"""Measure restored private libraries before and after full sync and seed activation on Linux."""
import argparse
import hashlib
import json
from pathlib import Path
import sys
import tempfile
import time

from native_seed_cpu_ram_probe import process_tree_cpu_time_ns
from native_seed_sweep import memory
from practice_download import Session, encode, require, wait_for


def idle(proc, seconds):
    # Skip the last control request and allow a snapshot tick before sampling.
    time.sleep(1)
    start = time.monotonic_ns()
    cpu = process_tree_cpu_time_ns(proc.pid, [proc.pid])
    time.sleep(seconds)
    end_cpu = process_tree_cpu_time_ns(proc.pid, [proc.pid])
    wall = time.monotonic_ns() - start
    require(proc.poll() is None and cpu is not None and end_cpu is not None and end_cpu >= cpu,
            "Daemon exited or process CPU unavailable")
    return dict(cpu_ns=end_cpu - cpu, wall_ns=wall, process_kib=memory(proc.pid))


def measure(binary, folder, rows, active, seconds):
    session = Session(folder)
    block = bytes(16384)
    # nosemgrep: python.lang.security.insecure-hash-algorithms.insecure-hash-algorithm-sha1 -- BEP 3 requires SHA-1 for BitTorrent v1 piece hashes or info hashes; this is protocol interoperability, not a security digest.
    piece = hashlib.sha1(block, usedforsecurity=False).digest()
    expected = {}
    with session.config.open('a') as config:
        config.write('\n[memory]\nmetadata_cap_mb=32\n')
    with session.run(binary):
        for i in range(rows):
            name = f"fixture-{i:05}.bin"
            info = {'length': len(block), 'name': name, 'piece length': len(block),
                    'pieces': piece, 'private': 1}
            # nosemgrep: python.lang.security.insecure-hash-algorithms.insecure-hash-algorithm-sha1 -- BEP 3 requires SHA-1 for BitTorrent v1 piece hashes or info hashes; this is protocol interoperability, not a security digest.
            digest = hashlib.sha1(encode(info), usedforsecurity=False).hexdigest()
            require(session.add(encode({'info': info})) == digest, 'Wrong fixture identity')
            expected[digest] = name
            if (i + 1) % 5000 == 0:
                print(f'Added {i + 1} private rows', file=sys.stderr, flush=True)

    started = time.monotonic()
    with session.run(binary) as proc:
        healthy_ms = (time.monotonic() - started) * 1000
        wait_for(lambda: session.call('/api/v1/torrents?limit=1')['total'] == rows, 'row count', 90)
        restored_ms = (time.monotonic() - started) * 1000
        paused = idle(proc, seconds)
        before = time.monotonic()
        full = session.call('/api/v2/sync/maindata?rid=0')
        sync_ms = (time.monotonic() - before) * 1000
        require(full.get('full_update') and set(full['torrents']) == set(expected),
                'Incomplete compatibility sync')
        del full
        synced = idle(proc, seconds)
        selected = []
        for digest, name in list(expected.items())[:active]:
            (session.data / name).write_bytes(block)
            route = '/api/v1/torrents/' + digest
            session.call(route + '/recheck', 'POST')
            wait_for(lambda: session.call(route)['amount_left'] == 0, 'piece verification')
            session.call(route + '/start', 'POST')
            selected.append(route)

        def seeding():
            return all(session.call(route)['state'] == 'seeding' for route in selected)

        wait_for(seeding, 'active seed state')
        seeds = idle(proc, seconds)
        require(seeding(), 'Seed stopped')
        return dict(verified=True, rows=rows, active=len(selected), healthy_ms=healthy_ms,
                    restored_ms=restored_ms, full_sync_ms=sync_ms,
                    paused=paused, synced=synced, seeding=seeds)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('binary', type=Path)
    p.add_argument('scratch', type=Path)
    p.add_argument('--rows', type=int, nargs='+', default=[1, 1000])
    p.add_argument('--active', type=int, default=8)
    p.add_argument('--seconds', type=int, default=5)
    a = p.parse_args()
    if (not 1 <= a.seconds <= 3600 or not 1 <= a.active <= 64
            or not all(1 <= n <= 50000 for n in a.rows)):
        p.error('Use 1 to 50,000 rows, 1 to 64 active seeds and 1 to 3600 seconds.')
    binary = a.binary.resolve(strict=True)
    with binary.open('rb') as stream:
        digest = hashlib.file_digest(stream, 'sha256').hexdigest()
    for count in a.rows:
        with tempfile.TemporaryDirectory(dir=a.scratch) as folder:
            result = measure(binary, Path(folder), count, min(a.active, count), a.seconds)
            print(json.dumps(dict(binary_sha256=digest, **result), sort_keys=True), flush=True)


if __name__ == '__main__':
    main()
