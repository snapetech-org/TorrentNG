#!/usr/bin/env python3
"""Exercise a busy TCP seed that receives a lone cancel and a shrinking request window."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, closing
import hashlib
import json
from pathlib import Path
import socket
import struct
import subprocess
import tempfile
import time

import native_seed_cpu_ram_probe as seed
import native_seed_trace as trace
from native_seed_sparse import take_response
from native_seed_sweep import check_paired_peaks, storage_delta, storage_gauges, upload_events, wake_totals

ROUNDS = 7
WINDOW = 32
SERIAL_BLOCKS = 32


def fixture_size(window):
    # Both supported depths end on a full piece after the serial tail.
    return (ROUNDS * window + SERIAL_BLOCKS) * seed.BLOCK


def receive(sock, deadline, pending, discarded, output):
    while time.monotonic() < deadline:
        body = trace.read_message(sock, deadline)
        if not body or body[0] != 7:
            continue
        if len(body) != seed.BLOCK + 9:
            raise ValueError("Bad response length")
        piece, offset = struct.unpack_from(">II", body, 1)
        index = (piece * seed.PIECE + offset) // seed.BLOCK
        if index in discarded:
            take_response(body, discarded)
            continue
        index = take_response(body, pending)
        start = index * seed.BLOCK
        output[start:start + seed.BLOCK] = body[9:]
        return
    raise TimeoutError("Peer stalled while shrinking the request window")


def exercise(sock, source, deadline, split_refill=False, window=WINDOW, pair_frames=False):
    if len(source) != fixture_size(window):
        raise ValueError("Fixture does not match request window")
    serial_start = ROUNDS * window

    def reference(index):
        return source[index * seed.BLOCK:(index + 1) * seed.BLOCK]

    output = bytearray(len(source))
    cancelled = {}
    for turn in range(ROUNDS):
        start = turn * window
        pending = {}
        # This speculative block isn't needed until the final serial phase.
        # The other requests must remain live after a short standalone cancel.
        spare = serial_start + turn
        requests = [*range(start, start + window - 1), spare]
        if pair_frames:
            # Adjacent requests use a contiguous read, bypassing scatter pairing.
            # Leave the speculative request last for the standalone cancel.
            requests = requests[:-1:2] + requests[1:-1:2] + [spare]
        if split_refill:
            # Leave a second group outstanding, then refill while the
            # peer is consuming the first response. Send no more requests
            # until both halves have drained, even after the lone cancel.
            first = window // 2
            sock.sendall(b"".join(trace.request(i) for i in requests[:first]))
            # A correct block from the unsent half is still unsolicited.
            pending.update((i, reference(i)) for i in requests[:first])
            receive(sock, deadline, pending, {}, output)
            requests = requests[first:]
        sock.sendall(b"".join(trace.request(i) for i in requests))
        pending.update((i, reference(i)) for i in requests if i != spare)
        receive(sock, deadline, pending, {}, output)
        cancelled[spare] = reference(spare)
        sock.sendall(trace.request(spare, cancel=True))
        while pending:
            receive(sock, deadline, pending, cancelled, output)

        # No second request follows the short prefix, even across the timer.
        single = start + window - 1
        wire = trace.request(single)
        split = (1, 3, 5, 8, 12, 15, 16)[turn]
        sock.sendall(wire[:split])
        time.sleep(.005)
        sock.sendall(wire[split:])
        receive(sock, deadline, {single: reference(single)}, cancelled, output)

    late = ROUNDS - len(cancelled)
    latencies = []
    for index in range(serial_start, len(source) // seed.BLOCK):
        before = time.monotonic()
        sock.sendall(trace.request(index))
        receive(sock, deadline, {index: reference(index)}, {}, output)
        latencies.append((time.monotonic() - before) * 1000)
    if output != source:
        raise ValueError("Payload changed during transition to one outstanding request")
    sock.shutdown(socket.SHUT_WR)
    sock.settimeout(3)
    while sock.recv(4096):
        if time.monotonic() >= deadline:
            raise TimeoutError("Peer did not close")
    return dict(verified=True, window=window, cancels=ROUNDS, late_replies=late, fragments=ROUNDS,
                serial=len(latencies), serial_max_ms=max(latencies), half_close=True,
                sha256=hashlib.sha256(output).hexdigest(), verified_bytes=len(output))


def combine(results, expected, size, window):
    """Preserve every peer's payload and cancellation evidence through the half-close."""
    for result in results:
        if (result["verified"] is not True or result["sha256"] != expected
                or result["verified_bytes"] != size or result["window"] != window
                or result["cancels"] != ROUNDS or not 0 <= result["late_replies"] <= ROUNDS
                or result["fragments"] != ROUNDS or result["serial"] != SERIAL_BLOCKS
                or result["half_close"] is not True):
            raise ValueError("Incomplete receiver evidence")
    combined = dict(results[0], active_peers=len(results))
    if len(results) > 1:
        combined["receivers"] = results
        combined["serial_max_ms"] = max(r["serial_max_ms"] for r in results)
        for key in ("verified_bytes", "cancels", "late_replies", "fragments", "serial"):
            combined[key] = sum(r[key] for r in results)
    return combined


def trial(args, root):
    size = fixture_size(args.window)
    payload, torrent, ih, digest = seed.make_fixture(root / "fixture", size, args.seed)
    source = payload.read_bytes()
    env = {"RUST_LOG": "warn,torrentng::upload_drain=debug",
           "TNG_STORAGE_PEER_READ_NOWAIT": "hybrid"}
    if args.window_progress:
        env["TNG_UPLOAD_PROGRESS"] = "window"
    if args.overlap_refill:
        env["TNG_UPLOAD_REFILL_WAIT"] = "overlap"
    if args.credit_refill:
        env["TNG_UPLOAD_REFILL_WAIT"] = "credit"
    if args.gather_refill:
        env["TNG_UPLOAD_REFILL_WAIT"] = "gather"
    if args.scatter is not None:
        env["TNG_STORAGE_SCATTER_READS"] = str(args.scatter)
    if args.pair_frames:
        env["TNG_STORAGE_SCATTER_FRAMES"] = "pair"
        env["TNG_STORAGE_BACKEND"] = "pread"
    if args.next_turn:
        env["TNG_UPLOAD_TURN_WAKE"] = ("cycle" if args.turn_cycle else "pulse" if args.turn_pulse
                                       else "batch" if args.turn_batch
                                       else "round" if args.turn_round
                                       else "deadline" if args.turn_deadline else "next")
    if args.rcvlowat is not None:
        env["TNG_UPLOAD_RCVLOWAT"] = str(args.rcvlowat)
    # At 8 MiB/s two peers earn eight blocks per paced group. Each
    # half-window therefore spans two groups even on the widest policy.
    limit = 8 if args.split_refill else 16
    item = seed.start_client(("shrink", "torrentngd", str(args.daemon)), root, payload.parent,
                             torrent, ih, 30, env_overrides=env, client_cpus=args.client_cpus,
                             upload_limit=limit * trace.MIB)
    child = item["process"]
    try:
        deadline = time.monotonic() + 30
        # Keep one idle peer in the historical single-receiver control.
        # For contention tests unchoke every peer before issuing requests.
        with ExitStack() as stack:
            peers = [stack.enter_context(closing(trace.connect(item, ih, size // seed.PIECE, i, deadline)))
                     for i in range(max(2, args.active_peers))]
            if args.active_peers == 1:
                results = [exercise(peers[1], source, deadline, args.split_refill, args.window, args.pair_frames)]
            else:
                with ThreadPoolExecutor(max_workers=args.active_peers) as pool:
                    futures = [pool.submit(exercise, peer, source, deadline, args.split_refill, args.window, args.pair_frames)
                               for peer in peers]
                    results = [future.result() for future in futures]
        result = combine(results, digest, size, args.window)
        storage_delta(item)
        gauges = {}
        if args.pair_frames:
            gauges = storage_gauges(Path(item["diagnostics_dir"]) / "after-transfer.metrics.prom")
            check_paired_peaks(gauges)
        with Path(item["log"].name).open(encoding="utf8", errors="replace") as log:
            counters = wake_totals(log, args.active_peers)
            waits = None
            if args.overlap_refill or args.credit_refill:
                log.seek(0)
                summaries = list(upload_events(log, "drain"))
                if (len(summaries) != args.active_peers
                        or any(type(row.get("refill_waits")) is not int or not 0 <= row["refill_waits"] <= row["turns"]
                               for row in summaries)):
                    raise RuntimeError("Missing or invalid refill counters")
                waits = sum(row["refill_waits"] for row in summaries)
                if not waits:
                    raise RuntimeError("No overlapping refill exercised")
        if args.split_refill and not counters["grant_waits"]:
            raise RuntimeError("No shared rate wait exercised")
        if args.rcvlowat is not None and not counters["lowat_armed"]:
            raise RuntimeError("No receive threshold exercised")
        if digest != result["sha256"] or child.poll() is not None:
            raise RuntimeError("Bad hash or unexpected daemon exit")
        return dict(result, seed=args.seed, split_refill=args.split_refill, limit_mib_s=limit,
                    scatter=args.scatter, pair_frames=args.pair_frames, storage_after=gauges,
                    overlap_refill=args.overlap_refill, credit_refill=args.credit_refill, gather_refill=args.gather_refill,
                    window_progress=args.window_progress, refill_waits=waits,
                    next_turn=args.next_turn, turn_deadline=args.turn_deadline, turn_round=args.turn_round, turn_batch=args.turn_batch,
                    turn_cycle=args.turn_cycle, turn_pulse=args.turn_pulse, rcvlowat=args.rcvlowat, wake_stats=counters,
                    binary_sha256=item["binary_sha256"], client_cpus=args.client_cpus)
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
    parser.add_argument("--window-progress", action="store_true",
                        help="Batch seed progress at 1 MiB or 200 ms per peer")
    parser.add_argument("daemon", type=Path)
    parser.add_argument("scratch", type=Path)
    parser.add_argument("--seed", type=int, default=971221)
    parser.add_argument("--client-cpus", default="1-4")
    parser.add_argument("--active-peers", type=int, choices=(1, 2, 4), default=1,
                        help="Verify independent cancellations and serial tails on every active receiver")
    parser.add_argument("--window", type=int, choices=(WINDOW, 96), default=WINDOW,
                        help="Use 96 requests to exercise refills above the shallow queue limit")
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
    parser.add_argument("--split-refill", action="store_true",
                        help="Split each full window into two bursts with no trailing wake request")
    parser.add_argument("--scatter", type=int, choices=(4, 8, 16))
    parser.add_argument("--pair-frames", action="store_true")
    parser.add_argument("--rcvlowat", type=int, choices=(4, 8, 16))
    refills = parser.add_mutually_exclusive_group()
    refills.add_argument("--overlap-refill", action="store_true",
                         help="Keep paced upload work live while collecting replacement requests")
    refills.add_argument("--credit-refill", action="store_true",
                         help="allow one more credit-checked send during TCP refill")
    refills.add_argument("--gather-refill", action="store_true",
                         help="Allow one bounded extension for an empty or request-only TCP refill")
    options = parser.parse_args()
    if options.pair_frames and options.scatter != 16:
        parser.error("--pair-frames requires --scatter 16")
    if (options.gather_refill or options.credit_refill) and not options.rcvlowat:
        parser.error("--gather-refill and --credit-refill require --rcvlowat")
    options.next_turn |= options.turn_deadline or options.turn_round or options.turn_batch or options.turn_pulse or options.turn_cycle
    options.daemon = options.daemon.resolve(strict=True)
    if not 0 <= options.seed < 2**64:
        parser.error("Seed must be an unsigned 64-bit integer")
    with tempfile.TemporaryDirectory(dir=options.scratch) as folder:
        print(json.dumps(trial(options, Path(folder).resolve()), sort_keys=True))


if __name__ == "__main__":
    main()
