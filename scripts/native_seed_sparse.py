#!/usr/bin/env python3
"""Measure cold read amplification when a private peer needs only scattered blocks.

Send 64 requests for different pieces in one TCP burst. Close after consuming
the specified number of responses. This is a disk cost probe, not a speed test.
"""

import argparse
from contextlib import closing
import hashlib
import json
from pathlib import Path
import random
import struct
import subprocess
import tempfile
import time

import native_seed_cpu_ram_probe as seed
import native_seed_sweep as sweep
import native_seed_trace as trace
from seed_efficiency_tools import balanced_orders

PIECES = 96
REQUESTS = 64
CLIENTS = ("extent", "merge", "window", "rt")
DEMAND_CLIENTS = ("miss", "demand", "window", "rt")
REUSE_CLIENTS = ("miss", "reuse", "window", "rt")
SETTLE = 0.5


def sparse_blocks(request_seed):
    rng = random.Random(request_seed)
    stride = seed.PIECE // seed.BLOCK
    return [i * stride + rng.randrange(stride) for i in rng.sample(range(PIECES), REQUESTS)]


def take_response(body, pending):
    if len(body) != 9 + seed.BLOCK or body[0] != 7:
        raise ValueError("Wrong piece frame")
    piece, offset = struct.unpack_from(">II", body, 1)
    if offset >= seed.PIECE or offset % seed.BLOCK:
        raise ValueError("Invalid block coordinates")
    index = (piece * seed.PIECE + offset) // seed.BLOCK
    if pending.get(index) != body[9:]:
        raise ValueError("Unsolicited, repeated or corrupt block")
    del pending[index]
    return index


def transfer(item, label, ih, wanted, take):
    deadline = time.monotonic() + 20
    peer = dict(item, api_port=None) if label == "rt" else item
    pending = wanted.copy()
    received = []
    with closing(trace.connect(peer, ih, PIECES, 0, deadline)) as sock:
        sock.sendall(b"".join(trace.request(i) for i in wanted))
        while len(received) < take:
            if time.monotonic() >= deadline:
                raise TimeoutError("Sparse probe timed out")
            body = trace.read_message(sock, deadline)
            if body and body[0] == 7:
                received.append(take_response(body, pending))
    return received


def trial(args, root, label, request_seed):
    payload, torrent, ih, digest = seed.make_fixture(root / "fixture", seed.PIECE * PIECES, args.seed)
    blocks = sparse_blocks(request_seed)
    wanted = {}
    with payload.open("rb") as source:
        for index in blocks:
            source.seek(index * seed.BLOCK)
            wanted[index] = source.read(seed.BLOCK)
    if label == "rt":
        kind, binary, env = "rtorrent", args.rtorrent, {}
    else:
        kind, binary = "torrentngd", args.daemon
        env = dict(TNG_STORAGE_SCATTER_READS="8", TNG_STORAGE_SCATTER_PREFETCH=label,
                   TNG_STORAGE_PEER_READ_NOWAIT="hybrid", MALLOC_ARENA_MAX="1",
                   TNG_STORAGE_ANON_LARGE_FRAMES="auto")
    item = seed.start_client((label, kind, str(binary)), root, payload.parent, torrent, ih, 30,
                             env_overrides=env, client_cpus=args.client_cpus)
    child, pid = item["process"], item["proc_pid"]
    try:
        if pid != child.pid or Path(f"/proc/{pid}/exe").resolve() != binary:
            raise RuntimeError("Requires a directly launched daemon")
        path = root / label / "download" / "payload.bin"
        time.sleep(0.35)
        pages = sweep.prepare_pages(path, "drop-file-pages")
        if pages["resident"]:
            raise RuntimeError("Initial file was not cold")
        device = sweep.device_sample(path)
        proc = sweep.process_counters(pid)
        received = transfer(item, label, ih, wanted, args.take)
        time.sleep(SETTLE)
        process = sweep.process_delta(proc, sweep.process_counters(pid))
        disk = sweep.process_delta(device, sweep.device_sample(path))
        storage = {} if label == "rt" else sweep.storage_delta(item)
        if child.poll() is not None:
            raise RuntimeError("Daemon exited after disconnect")
        return dict(client=label, binary_sha256=item["binary_sha256"], options=env,
                    seed=args.seed, fixture_sha256=digest, request_seed=request_seed,
                    requests=blocks, responses=received, take=args.take, verified=True,
                    verified_bytes=len(received) * seed.BLOCK, pages_before=pages,
                    response_sha256=hashlib.sha256(b"".join(wanted[i] for i in received)).hexdigest(),
                    process=process, device=disk, storage=storage, settle_s=SETTLE)
    finally:
        child.terminate()
        try:
            child.wait(8)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait()
        finally:
            item["log"].close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("daemon", type=Path)
    parser.add_argument("rtorrent", type=Path)
    parser.add_argument("scratch", type=Path)
    parser.add_argument("--client-cpus")
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--compare-reuse", dest="clients", action="store_const", const=REUSE_CLIENTS,
                       help="Rotate exact miss, peer reuse, wide window and rTorrent")
    modes.add_argument("--compare-demand", dest="clients", action="store_const", const=DEMAND_CLIENTS,
                       help="Rotate exact miss, miss-triggered history, wide window and rTorrent")
    parser.add_argument("--take", type=int, choices=range(1, REQUESTS + 1), default=REQUESTS)
    parser.add_argument("--repeats", type=int, default=len(CLIENTS))
    parser.add_argument("--seed", type=int, default=924010)
    args = parser.parse_args()
    clients = args.clients or CLIENTS
    if args.repeats <= 0 or args.repeats % len(clients):
        parser.error("Use full four-round rotations")
    args.daemon = args.daemon.resolve(strict=True)
    args.rtorrent = args.rtorrent.resolve(strict=True)
    for number, order in enumerate(balanced_orders(len(clients), args.repeats, args.seed), 1):
        for position, index in enumerate(order, 1):
            with tempfile.TemporaryDirectory(dir=args.scratch) as work:
                result = trial(args, Path(work).resolve(), clients[index], args.seed + number)
            print(json.dumps(dict(result, round=number, position=position), sort_keys=True), flush=True)


if __name__ == "__main__":
    main()
