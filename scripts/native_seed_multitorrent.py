#!/usr/bin/env python3
"""Compare Linux layout and allocator settings while seeding four distinct private torrents.

The output directory determines the filesystem under test. Each client serves
four independent 32 MiB files at an offered 8 MiB/s per receiver. This test
measures active process memory. Throughput is paced by the test harness.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import shutil
from statistics import median
import subprocess
import tempfile
import threading
import time

import native_seed_cpu_ram_probe as seed
import native_seed_sweep as sweep

MIB = 2**20
COUNT, SIZE, RATE, WINDOW = 4, 32 * MIB, 8 * MIB, 32
SEED = 762615
SETTINGS = {"MALLOC_ARENA_MAX": "2", "TNG_STORAGE_ANON_LARGE_FRAMES": "auto"}
LEAN = {**SETTINGS, "MALLOC_ARENA_MAX": "1", "TNG_DAEMON_TRIM_STARTUP": "1",
        "TNG_STORAGE_PEER_READ_NOWAIT": "hybrid"}


def check(ok, message):
    if not ok:
        raise RuntimeError(message)


def active_window(transfers, samples):
    """Return CPU and elapsed time over the union and PSS over the common interval."""
    check(len(transfers) == COUNT, "Missing torrents")
    starts = [r["first_payload_sample"] for r in transfers]
    ends = [r["payload_complete_sample"] for r in transfers]
    first = min(starts, key=lambda r: r["monotonic"])
    last = max(ends, key=lambda r: r["monotonic"])
    left = max(t["monotonic"] for t in starts)
    right = min(t["monotonic"] for t in ends)
    duration = last["monotonic"] - first["monotonic"]
    cpu = last["cpu_ns"] - first["cpu_ns"]
    active = [s["Pss"] for t, s in samples if left <= t <= right]
    check(right > left and duration > 0 and cpu > 0 and active, "No simultaneous payload window")
    return first["monotonic"], duration, cpu, right - left, active


def measure(client, folder, fixtures, cpus):
    name, kind, binary = client
    first, torrent, ih, _ = fixtures[0]
    env = {"packed": SETTINGS, "lean": LEAN}.get(name, {})
    item = seed.start_client(client, folder, first.parent, torrent, ih, 45,
                             env_overrides=env, client_cpus=cpus, max_peers=COUNT + 4)
    proc, pid = item["process"], item["proc_pid"]
    stop, samples, errors = threading.Event(), [], []

    def monitor():
        try:
            while not stop.is_set():
                reading = sweep.memory(pid)
                samples.append((time.monotonic(), reading))
                stop.wait(.125)
        except Exception as exc:
            errors.append(exc)

    def sample():
        return dict(cpu_ns=time.clock_gettime_ns((~pid << 3) | 2), monotonic=time.monotonic())

    def receive(i):
        _, _, info, digest = fixtures[i]
        register = None
        if kind == "torrentngd":
            def register(address):
                seed.add_torrent_peer(item["api_port"], info.hex(), address)
        return seed.leecher(item["peer_port"], info, SIZE, folder / f"out-{i}", digest, 60, sample,
                            register_peer=register, rate=RATE, window=WINDOW, request_pattern="random",
                            request_seed=SEED + i, peer_number=i, request_timings=True)

    sampler = threading.Thread(target=monitor, daemon=True)
    try:
        check(proc.pid == pid and Path(f"/proc/{pid}/exe").resolve() == Path(binary).resolve(),
              "Launch the daemon directly")
        downloads = [folder / name / "download" / "payload.bin"]
        for i, (payload, data, info, _) in enumerate(fixtures[1:], 1):
            target = folder / name / "download" / f"extra-{i}"
            target.mkdir()
            downloads.append(target / "payload.bin")
            shutil.copyfile(payload, downloads[-1])
            api, endpoint = item["api_port"], item["scgi_endpoint"]
            if kind == "torrentngd":
                seed.add_torrent(api, data, str(target))
            else:
                metainfo = folder / name / f"fixture-{i}.torrent"
                metainfo.write_bytes(data)
                seed.load_rtorrent_fixture(proc, endpoint, metainfo, info, target, 45)
            seed.wait_seed_ready(kind, proc, api, endpoint, info, 45)
        time.sleep(.35)
        pages = [sweep.prepare_pages(p, "warm-file-pages") for p in downloads]
        check(all(p["total"] == p["resident"] for p in pages), "Incomplete residency")
        idle = sweep.memory(pid)
        sampler.start()
        with ThreadPoolExecutor(max_workers=COUNT) as workers:
            transfers = list(workers.map(receive, range(COUNT)))
        stop.set()
        sampler.join()
        if errors:
            raise RuntimeError("Memory collection failed") from errors[0]
        check(all(r["verified"] and r["sha256"] == fixtures[i][3] and r["bytes"] == SIZE
                  for i, r in enumerate(transfers)), "Corrupt or incomplete copy")
        start, duration, cpu, overlap, active = active_window(transfers, samples)
        samples.append((time.monotonic(), sweep.memory(pid)))
        return dict(client=name, kind=kind, binary_sha256=item["binary_sha256"], env=env, client_cpus=cpus,
                    seed=SEED, verified=True, bytes=SIZE * COUNT, rate_per_torrent=RATE, window=WINDOW,
                    pages_before=pages, cpu_ns=cpu, payload_s=duration, overlap_s=overlap,
                    cpu_s_gib=cpu * 1e-9 * 2**30 / (SIZE * COUNT), mib_s=SIZE * COUNT / MIB / duration,
                    idle_kib=idle, samples=len(samples), overlap_samples=len(active),
                    active_pss_kib=median(active),
                    peak_kib={k: max(s[k] for _, s in samples) for k in idle},
                    torrents=[dict(sha256=r["sha256"], bytes=r["bytes"], verified=r["verified"],
                                   p99_ms=r["request_p99_ms"], first_s=r["first_payload_sample"]["monotonic"] - start,
                                   end_s=r["payload_complete_sample"]["monotonic"] - start)
                              for r in transfers])
    finally:
        stop.set()
        if sampler.ident is not None:
            sampler.join()
        proc.terminate()
        try:
            proc.wait(10)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
        finally:
            item["log"].close()


def parse_args(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="New JSONL file on the volume under test")
    parser.add_argument("--lean", action="store_true",
                        help="Replace untreated layout arm with one arena, verification chunks, trim and hybrid reads")
    parser.add_argument("--ordinary", type=Path, default=os.getenv("REFINED"))
    parser.add_argument("--ordered", type=Path, default=os.getenv("ORDERED"))
    parser.add_argument("--rtorrent", type=Path, default=os.getenv("RTORRENT"))
    parser.add_argument("--client-cpus", default=os.getenv("CLIENT_CPUS", "1-4"))
    parser.add_argument("--repeats", default=4, type=int, help="Multiple of four for balanced positions")
    args = parser.parse_args(argv)
    if args.output.exists() or args.output.is_symlink() or not args.output.parent.is_dir():
        parser.error("Choose a new output file in an existing directory")
    if not 4 <= args.repeats <= 100 or args.repeats % 4:
        parser.error("Use a multiple of four repeats between 4 and 100")
    binaries = [args.ordinary, args.ordered, args.rtorrent]
    if not all(b and b.is_file() and os.access(b, os.X_OK) for b in binaries):
        parser.error("Specify three executable paths via arguments or REFINED, ORDERED and RTORRENT")
    if len({(b.stat().st_dev, b.stat().st_ino) for b in binaries}) != len(binaries):
        parser.error("The three executable inputs must be distinct")
    return args


def main():
    args = parse_args()
    output = args.output.absolute()
    clients = [("pure", "torrentngd", str(args.ordinary.resolve())),
               ("lean" if args.lean else "layout", "torrentngd", str(args.ordered.resolve())),
               ("packed", "torrentngd", str(args.ordered.resolve())),
               ("rt", "rtorrent", str(args.rtorrent.resolve()))]
    expected = {path: hashlib.sha256(Path(path).read_bytes()).hexdigest()
                for path in {client[2] for client in clients}}
    check(len(set(expected.values())) == 3, "The three binaries must have distinct content")
    with tempfile.TemporaryDirectory(dir=output.parent) as scratch, output.open("x") as stream:
        root = Path(scratch)
        fixtures = [seed.make_fixture(root / f"file-{i}", SIZE, SEED + i) for i in range(COUNT)]
        check(len({f[3] for f in fixtures}) == COUNT, "Torrents must be different")
        for pair, order in enumerate(sweep.balanced_orders(len(clients), args.repeats, SEED), 1):
            for position, index in enumerate(order, 1):
                client = clients[index]
                print(pair, position, client[0], flush=True)
                with tempfile.TemporaryDirectory(dir=root) as run:
                    row = measure(client, Path(run), fixtures, args.client_cpus)
                check(row["binary_sha256"] == expected[client[2]], "A binary changed during the sweep")
                row.update(round=pair, position=position)
                print(json.dumps(row, sort_keys=True), file=stream, flush=True)


if __name__ == "__main__":
    main()
