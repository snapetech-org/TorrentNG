#!/usr/bin/env python3
"""Hold one Linux loopback receiver at a closed TCP window and verify both files.

This probe deliberately logs drain counters and establishes socket backlog.
Use native_seed_sweep for comparable timing results.
"""
import argparse
import hashlib
import json
import random
import socket
import struct
import subprocess
import tempfile
import time
from contextlib import closing
from pathlib import Path

import native_seed_cpu_ram_probe as seed
import native_seed_trace as trace
from native_seed_sweep import drain_totals, storage_delta, wake_totals


def server_backlog(sock):
    client, server = sock.getsockname()[1], sock.getpeername()[1]
    for line in Path("/proc/net/tcp").read_text().splitlines()[1:]:
        fields = line.split()
        if fields[1:3] == [f"0100007F:{server:04X}", f"0100007F:{client:04X}"]:
            return int(fields[4].split(":")[0], 16)
    raise RuntimeError("Missing server socket")


def trial(root, args):
    size = 16 * trace.MIB
    _, torrent, ih, digest = seed.make_fixture(root / "fixture", size, args.seed)
    env = {} if args.no_stats else {"RUST_LOG": "warn,torrentng::upload_drain=debug"}
    if args.next_turn:
        env["TNG_UPLOAD_TURN_WAKE"] = ("cycle" if args.turn_cycle else "pulse" if args.turn_pulse
                                       else "batch" if args.turn_batch
                                       else "round" if args.turn_round
                                       else "deadline" if args.turn_deadline else "next")
    if args.handoff:
        env["TNG_UPLOAD_HANDOFF"] = args.handoff
    if args.drain:
        env["TNG_UPLOAD_DRAIN"] = "1"
    if args.scatter is not None:
        env["TNG_STORAGE_SCATTER_READS"] = str(args.scatter)
    if args.rcvlowat is not None:
        env["TNG_UPLOAD_RCVLOWAT"] = str(args.rcvlowat)
    if args.refill_wait:
        env["TNG_UPLOAD_REFILL_WAIT"] = "1"
    if args.window_progress:
        env["TNG_UPLOAD_PROGRESS"] = "window"
    if args.overlap_refill:
        env["TNG_UPLOAD_REFILL_WAIT"] = "overlap"
    if args.credit_refill:
        env["TNG_UPLOAD_REFILL_WAIT"] = "credit"
    if args.gather_refill:
        env["TNG_UPLOAD_REFILL_WAIT"] = "gather"
    if args.demand_prefetch:
        env["TNG_STORAGE_SCATTER_PREFETCH"] = "demand"
    if args.miss_prefetch:
        env["TNG_STORAGE_SCATTER_PREFETCH"] = "miss"
    if args.hybrid_nowait:
        env["TNG_STORAGE_PEER_READ_NOWAIT"] = "hybrid"
    if args.scatter_nowait:
        env["TNG_STORAGE_PEER_READ_NOWAIT"] = "scatter"
    if args.retained:
        env["TNG_STORAGE_PEER_READ_NOWAIT"] = "retained"
    daemon = seed.start_client(("stall", "torrentngd", str(args.daemon)), root, root / "fixture",
        torrent, ih, 30, env_overrides=env, client_cpus=args.client_cpus,
        upload_limit=args.limit * trace.MIB)
    child = daemon["process"]
    try:
        deadline = time.monotonic() + 35
        with closing(trace.connect(daemon, ih, size // seed.PIECE, 0, deadline)) as slow:
            slow.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 32768)
            order = list(range(size // seed.BLOCK))
            random.Random(args.seed).shuffle(order)
            started = time.monotonic()
            slow.sendall(b"".join(trace.request(i) for i in order))
            time.sleep(.65)
            before = server_backlog(slow)
            def register(address):
                seed.add_torrent_peer(daemon["api_port"], ih.hex(), address)
            fast = seed.leecher(daemon["peer_port"], ih, size, root / "healthy", digest, 15,
                lambda: {"monotonic": time.monotonic()}, register_peer=register, rate=64 * trace.MIB,
                window=32, request_pattern="random", request_seed=args.seed + 1, peer_number=1,
                request_timings=True)
            after = server_backlog(slow)
            paused = time.monotonic() - started
            if min(before, after) < 2 * seed.BLOCK:
                raise RuntimeError(f"Insufficient socket backlog {before} and {after}")
            slow.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 2 * trace.MIB)
            missing = set(order)
            with (root / "resumed").open("w+b") as output:
                while missing:
                    try:
                        body = trace.read_message(slow, deadline)
                    except (OSError, RuntimeError) as error:
                        raise RuntimeError(f"Stalled receiver closed after {len(order) - len(missing)} frames, "
                                           f"other receiver verified, paused {paused:.3f}s, "
                                           f"backlog {before} to {after} bytes") from error
                    if not body or body[0] != 7:
                        continue
                    piece, offset = struct.unpack(">II", body[1:9])
                    index, remainder = divmod(piece * seed.PIECE + offset, seed.BLOCK)
                    if index not in missing or remainder or offset >= seed.PIECE or len(body) != seed.BLOCK + 9:
                        raise RuntimeError("Unexpected frame during recovery")
                    missing.remove(index)
                    output.seek(index * seed.BLOCK)
                    output.write(body[9:])
                output.seek(0)
                if hashlib.sha256(output.read()).hexdigest() != digest or not fast["verified"]:
                    raise RuntimeError("File digest mismatch")
            result = dict(drain=args.drain, retained=args.retained, handoff=args.handoff, scatter_nowait=args.scatter_nowait,
                        next_turn=args.next_turn, turn_deadline=args.turn_deadline, turn_round=args.turn_round, turn_batch=args.turn_batch,
                        turn_cycle=args.turn_cycle, turn_pulse=args.turn_pulse, demand_prefetch=args.demand_prefetch,
                        hybrid_nowait=args.hybrid_nowait, miss_prefetch=args.miss_prefetch, scatter=args.scatter,
                        refill_wait=args.refill_wait, overlap_refill=args.overlap_refill, credit_refill=args.credit_refill, gather_refill=args.gather_refill,
                        window_progress=args.window_progress, rcvlowat=args.rcvlowat, limit=args.limit, seed=args.seed, verified=True,
                        fixture_sha256=digest, binary_sha256=daemon["binary_sha256"], per_receiver=size,
                        queue_before=before, queue_after=after, healthy_s=fast["payload_elapsed_seconds"],
                        healthy_p99_ms=fast["request_p99_ms"], paused_s=paused,
                        healthy_first_ms=fast["first_payload_delay_seconds"] * 1000,
                        healthy_total_s=fast["elapsed_seconds"])
        result["drain_stats"] = None
        if not args.no_stats:
            storage_delta(daemon)
            with Path(daemon["log"].name).open(encoding="utf8", errors="replace") as log:
                result["drain_stats"] = drain_totals(log, 2, size)
                if args.rcvlowat is not None or args.next_turn or args.overlap_refill:
                    log.seek(0)
                    result["wake_stats"] = wake_totals(log, 2)
        return result
    finally:
        child.terminate()
        try:
            child.wait(8)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait()
        finally:
            daemon["log"].close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--window-progress", action="store_true",
                        help="Batch seed progress at 1 MiB or 200 ms per peer")
    parser.add_argument("daemon", type=Path)
    parser.add_argument("scratch", type=Path)
    parser.add_argument("--limit", type=int, choices=[0, 16], default=16)
    parser.add_argument("--seed", type=int, default=734071)
    parser.add_argument("--no-stats", action="store_true",
                        help="Test an older daemon without upload drain diagnostics")
    parser.add_argument("--handoff", choices=("queue", "wake", "both"))
    parser.add_argument("--drain", action="store_true")
    reads = parser.add_mutually_exclusive_group()
    reads.add_argument("--retained", action="store_true")
    parser.add_argument("--scatter", type=int, choices=(0, 2, 4, 8, 16))
    parser.add_argument("--rcvlowat", type=int, choices=(4, 8, 16))
    receive = parser.add_mutually_exclusive_group()
    receive.add_argument("--refill-wait", action="store_true")
    receive.add_argument("--overlap-refill", action="store_true",
                         help="Keep paced upload work live while collecting replacement requests")
    turns = parser.add_mutually_exclusive_group()
    turns.add_argument("--turn-cycle", action="store_true",
                       help="apply a shared refill deadline to direct waits and handoffs")
    turns.add_argument("--turn-pulse", action="store_true",
                       help="Let competing automatic turns share a bounded refill")
    turns.add_argument("--turn-batch", action="store_true",
                       help="Fund eligible parked eight-block requests in the same pass")
    turns.add_argument("--turn-round", action="store_true",
                       help="Allow up to three parked upload turns to share one refill")
    turns.add_argument("--turn-deadline", action="store_true",
                       help="Pass a refill deadline to the eligible automatic upload waiter")
    turns.add_argument("--next-turn", action="store_true",
                        help="Wake only the next eligible waiter under shared pacing")
    prefetch = parser.add_mutually_exclusive_group()
    prefetch.add_argument("--miss-prefetch", action="store_true")
    prefetch.add_argument("--demand-prefetch", action="store_true")
    reads.add_argument("--hybrid-nowait", action="store_true")
    reads.add_argument("--scatter-nowait", action="store_true")
    parser.add_argument("--client-cpus", default="1-4")
    receive.add_argument("--credit-refill", action="store_true",
                         help="allow one more credit-checked send during TCP refill")
    receive.add_argument("--gather-refill", action="store_true",
                         help="Allow one bounded extension for an empty or request-only TCP refill")
    options = parser.parse_args()
    if (options.gather_refill or options.credit_refill) and not options.rcvlowat:
        parser.error("--gather-refill and --credit-refill require --rcvlowat")
    options.next_turn |= options.turn_deadline or options.turn_round or options.turn_batch or options.turn_pulse or options.turn_cycle
    if options.rcvlowat and options.refill_wait:
        parser.error("A TCP threshold conflicts with --refill-wait")
    if options.demand_prefetch and options.scatter in (0, 2, 4):
        parser.error("--demand-prefetch needs groups of eight")
    if not 0 <= options.seed < 2**64:
        parser.error("Use an unsigned 64-bit seed")
    options.daemon = options.daemon.resolve(strict=True)
    with tempfile.TemporaryDirectory(dir=options.scratch) as temp:
        print(json.dumps(trial(Path(temp), options)))
