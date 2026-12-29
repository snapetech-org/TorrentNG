#!/usr/bin/env python3
"""Compare a fixed request clock with live refill against an isolated seed.

The trace is generated from integer block numbers. An occupied window always
delays the next burst. Report its lateness instead of silently dropping work.
"""
import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing, ExitStack
import hashlib
import json
import math
import os
import re
from pathlib import Path
import select
import socket
import struct
import subprocess
import tempfile
import time
import urllib.request

import native_seed_cpu_ram_probe as seed
from seed_phase_pages import PhasePages
from native_seed_sweep import process_counters, process_delta, storage_delta, thread_sample, thread_delta

MIB = 1 << 20
BURST = 8
WINDOW = 64
CLOCK = time.monotonic


def percentile(values, quantile):
    return sorted(values)[max(0, math.ceil(len(values) * quantile) - 1)]


def request(index, cancel=False):
    piece, offset = divmod(index * seed.BLOCK, seed.PIECE)
    return struct.pack(">IBIII", 13, 8 if cancel else 6, piece, offset, seed.BLOCK)


def burst(index, blocks, cancel_every):
    """The extra request/cancel always refers to the final (still future) block."""
    count = min(BURST, blocks - index)
    race = bool(cancel_every and index + count < blocks and (index // BURST) % cancel_every == 0)
    messages = request(blocks - 1) + request(blocks - 1, True) if race else b""
    return messages + b"".join(request(i) for i in range(index, index + count)), count, race


def read_message(sock, deadline):
    length, = struct.unpack(">I", seed.recv_exact(sock, 4, deadline))
    if length > seed.BLOCK + 9:
        raise RuntimeError("Oversized response")
    return seed.recv_exact(sock, length, deadline) if length else b""


def connect(item, ih, pieces, peer, deadline):
    sock = socket.socket()
    try:
        sock.settimeout(5)
        sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        sock.bind(("127.0.0.1", 0))
        if item["api_port"] is not None:
            seed.add_torrent_peer(item["api_port"], ih.hex(), sock.getsockname())
        sock.connect(("127.0.0.1", item["peer_port"]))
        sock.sendall(b"\x13BitTorrent protocol" + bytes(8) + ih + seed.peer_identity(peer))
        hello = seed.recv_exact(sock, 68, deadline)
        if hello[:20] != b"\x13BitTorrent protocol" or hello[28:48] != ih:
            raise RuntimeError("Wrong peer handshake")
        empty = bytes((pieces + 7) // 8)
        sock.sendall(struct.pack(">IB", len(empty) + 1, 5) + empty + b"\0\0\0\1\2")
        seen, unchoked = set(), False
        while not (unchoked and len(seen) == pieces):
            body = read_message(sock, deadline)
            if not body:
                continue
            if body[0] in (0, 1):
                unchoked = body[0] == 1
            if body[0] in (4, 5):
                seen = seed.update_available_pieces(body, pieces, seen)
        return sock
    except BaseException:
        sock.close()
        raise


def first_piece(peer, peers, pieces):
    """Evenly space the first requested pieces. Each peer still verifies the whole file."""
    if not 0 <= peer < peers <= pieces:
        raise ValueError("Each receiver needs a distinct first piece")
    return peer * pieces // peers


def receive(sock, args, start, expected, last, target, start_piece=0):
    blocks = args.mib * MIB // seed.BLOCK
    end = start + args.timeout
    period = BURST * seed.BLOCK / (args.rate * MIB)
    sent = done = cancels = late_replies = 0
    latency, late, outstanding = [], [], {}
    intervals = {}
    with target.open("w+b") as out:
        while done < blocks:
            now = CLOCK()
            if now >= end:
                raise TimeoutError(f"Peer completed {done}/{blocks} blocks")
            due = start + (sent // BURST) * period if args.mode == "clock" else start
            ready = sent < blocks and len(outstanding) <= WINDOW - BURST
            if ready and now >= due:
                # The fixture has whole pieces and an integral number of
                # request bursts per piece. Rotation never splits a burst.
                index = ((start_piece * seed.PIECE // seed.BLOCK + sent) % blocks
                         if start_piece else sent)
                data, count, race = burst(index, blocks, args.cancel_every)
                cancels += int(race)
                stamp = CLOCK()
                sock.sendall(data)
                if args.mode == "clock":
                    late.append(stamp - due)
                outstanding.update((k, stamp) for k in range(index, index + count))
                sent += count
                continue
            wait = min(end - now, max(0, due - now)) if ready else end - now
            if not select.select([sock], [], [], wait)[0]:
                continue
            body = read_message(sock, end)
            if not body:
                continue
            if body[0] == 0:
                raise RuntimeError("Peer choked during trace")
            if body[0] != 7:
                continue
            now = CLOCK()
            if len(body) != seed.BLOCK + 9:
                raise RuntimeError("Wrong payload length")
            piece, offset = struct.unpack(">II", body[1:9])
            index = (piece * seed.PIECE + offset) // seed.BLOCK
            if offset >= seed.PIECE or offset % seed.BLOCK:
                raise RuntimeError("Invalid block offset")
            if index not in outstanding:
                if index == blocks - 1 and late_replies < cancels and body[9:] == last:
                    late_replies += 1
                    continue
                raise RuntimeError("Unsolicited block")
            bucket = int((now - start) * 4)
            intervals[bucket] = intervals.get(bucket, 0) + 1
            latency.append(now - outstanding.pop(index))
            out.seek(index * seed.BLOCK)
            out.write(body[9:])
            done += 1
        elapsed = now - start
        out.seek(0)
        if hashlib.file_digest(out, "sha256").hexdigest() != expected:
            raise RuntimeError("Wrong receiver SHA-256")
    return dict(seconds=elapsed, start_piece=start_piece, quarter_blocks=[intervals.get(i, 0) for i in range(int(elapsed * 4) + 1)],
                mib_s=args.mib / elapsed, blocks=done, cancels=cancels,
                cancel_replies=late_replies, p99_ms=percentile(latency, .99) * 1000,
                p99_late_ms=percentile(late, .99) * 1000 if late else None,
                max_late_ms=max(late) * 1000 if late else None, verified=True)


def common_service(rows):
    """Jain index for complete 250 ms intervals before the first peer finishes."""
    result = []
    for interval in range(int(min(row["seconds"] for row in rows) * 4)):
        counts = [row["quarter_blocks"][interval] for row in rows]
        squares = sum(n * n for n in counts)
        result.append(dict(start_ms=interval * 250, total_blocks=sum(counts), idle_peers=counts.count(0),
                           jain=sum(counts)**2 / (len(rows) * squares) if squares else None))
    return result


def observed_rates(rows, changes, initial):
    """Use whole synchronous quarters outside the API update intervals."""
    bins = common_service(rows)
    phases = []
    begin = 0
    cap = initial
    for change in [*changes, None]:
        end = change["at_s"] if change else len(bins) / 4
        selected = [b for b in bins if b["start_ms"] >= begin * 1000
                    and b["start_ms"] + 250 <= end * 1000]
        speed = (sum(b["total_blocks"] for b in selected) * 4 * seed.BLOCK / (MIB * len(selected))
                 if selected else None)
        phases.append(dict(limit_mib_s=cap, complete_intervals=len(selected), delivered_mib_s=speed))
        if change:
            begin, cap = change["confirmed_s"], change["mib_s"]
    return phases


def set_limit(item, value, torrent_hash):
    if item["api_port"] is None:
        seed.scgi(item["scgi_endpoint"], "throttle.global_up.max_rate.set_kb", "", value // 1024)
        actual = int(seed.scgi(item["scgi_endpoint"], "throttle.global_up.max_rate", ""))
    else:
        route = f"/api/v1/torrents/{torrent_hash}/limits" if torrent_hash else "/api/v1/transfer/limits"
        port = item["api_port"]
        # Global limits are persisted independently of the mode that activates
        # them. Matching the numeric setting alone can hide an unchanged cap.
        payload = {"upload_limit": value}
        if not torrent_hash:
            payload["speed_limits_mode"] = True
        req = urllib.request.Request(f"http://127.0.0.1:{port}{route}", method="PUT",
            headers={"Authorization": "Bearer " + seed.TOKEN, "Content-Type": "application/json"},
            data=json.dumps(payload).encode())
        # The only target is the private test daemon on its generated loopback port.
        # nosemgrep: python.lang.security.audit.dynamic-urllib-use-detected.dynamic-urllib-use-detected -- This probe uses a literal loopback host, its generated daemon port, and fixed API paths.
        with urllib.request.urlopen(req, timeout=5) as response:
            response.read()
        settings = seed.api_json(port, route)
        if not torrent_hash and settings.get("speed_limits_mode") is not True:
            raise RuntimeError("Global speed limits are not enabled")
        actual = settings["upload_limit"]
    if actual != value:
        raise RuntimeError(f"Cap readback mismatch, expected {value}, got {actual}")


def batch_histogram(lines, verified_bytes):
    """Aggregate only numeric dimensions and static split reasons, never peer identifiers."""
    phases = {name: {"payload_bytes": Counter(), "blocks": Counter(), "total_bytes": 0}
              for name in ("requested", "funded", "prepared", "sent")}
    boundaries, failures, counts = Counter(), Counter(), Counter()
    for line in lines:
        if not line.strip():
            continue
        row = json.loads(line)
        if row.get("target") != "torrentng::upload_batches":
            continue
        event = row["fields"]
        op = event["operation"]
        if op == "socket_write":
            counts["vectored_write_attempts"] += 1
            continue
        if op == "aborted":
            failures[event["reason"]] += event["blocks"]
            continue
        if op == "storage_read":
            boundaries[event["boundary"]] += 1
            op = "requested"
        if op not in phases:
            continue
        size, blocks = event["wire_bytes"], event["blocks"]
        # Wide turns can fill all sixteen read-admission slots. The
        # socket can also report a partial final frame after an error.
        if type(size) is not int or type(blocks) is not int or size < 0 or not 0 <= blocks <= 16:
            raise ValueError("Invalid upload batch")
        group = phases[op]
        group["payload_bytes"][size] += 1
        group["blocks"][blocks] += 1
        group["total_bytes"] += size
        if op == "funded":
            counts["unfunded_blocks"] += event["unfunded"]
        elif op == "prepared":
            counts["withheld_blocks"] += event["withheld"]
        elif op == "sent":
            counts["write_failures"] += int(event["failed"])
    totals = [phase["total_bytes"] for phase in phases.values()]
    if verified_bytes <= 0 or totals != sorted(totals, reverse=True) or totals[-1] < verified_bytes:
        raise ValueError("Incomplete upload trace. Build with --features seed-diagnostics and use JSON logs.")
    return dict(phases=phases, boundaries=boundaries, aborted_blocks=failures, counts=counts,
                verified_payload_bytes=verified_bytes, extra_sent_bytes=totals[-1] - verified_bytes)


def trial(args, root):
    fixture = root / "fixture"
    _, torrent, ih, digest = seed.make_fixture(fixture, args.mib * MIB, 20261215)
    with (fixture / "payload.bin").open("rb") as source:
        source.seek(-seed.BLOCK, 2)
        last = source.read()
    kind = "rtorrent" if args.rtorrent else "torrentngd"
    phases = PhasePages() if args.pages else None
    env = {k: "1" for k, enable in (("TNG_STORAGE_SHARE_PEER_READS", args.share),
                                    ("TNG_STORAGE_ANON_LARGE_FRAMES", args.anon),
                                    ("TNG_UPLOAD_PACED_BATCH", args.pace)) if enable}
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
    if args.miss_prefetch:
        env["TNG_STORAGE_SCATTER_PREFETCH"] = "miss"
    if args.hybrid_nowait:
        env["TNG_STORAGE_PEER_READ_NOWAIT"] = "hybrid"
    if args.scatter_nowait:
        env["TNG_STORAGE_PEER_READ_NOWAIT"] = "scatter"
    if args.retained:
        env["TNG_STORAGE_PEER_READ_NOWAIT"] = "retained"
    if args.handoff:
        env["TNG_UPLOAD_HANDOFF"] = args.handoff
    if args.drain:
        env["TNG_UPLOAD_DRAIN"] = "1"
    if args.seed_slots:
        env["TNG_UPLOAD_SEED_SLOTS"] = "auto"
    if args.next_turn:
        env["TNG_UPLOAD_TURN_WAKE"] = ("cycle" if args.turn_cycle else "pulse" if args.turn_pulse
                                       else "batch" if args.turn_batch
                                       else "round" if args.turn_round
                                       else "deadline" if args.turn_deadline else "next")
    if args.recent:
        env["TNG_STORAGE_PEER_READ_NOWAIT"] = "recent"
    if args.resident:
        env["TNG_STORAGE_PEER_READ_NOWAIT"] = "resident"
    if args.unpaced:
        env["TNG_UPLOAD_PACED_BATCH"] = "0"
    if args.wide:
        env["TNG_UPLOAD_PACED_BATCH"] = "wide"
    if args.fair:
        env["TNG_UPLOAD_PACED_BATCH"] = "fair"
    if args.batches:
        env["RUST_LOG"] = "off,torrentng::upload_batches=debug"
    item = seed.start_client(("client", kind, str(args.daemon)), root, fixture, torrent, ih, 30,
        phase_observer=phases.observe if phases else None,
        env_overrides=env,
        client_cpus=args.client_cpus, max_peers=max(8, args.peers + 4), upload_limit=0 if args.torrent_limit else args.limit * MIB)
    process = item["process"]
    try:
        if args.rtorrent:
            item["api_port"] = None
        # An initial global ceiling would also constrain every later local
        # increase, even if the per-torrent value was applied correctly.
        if args.torrent_limit:
            set_limit(item, args.limit * MIB, ih.hex())
        deadline = CLOCK() + args.timeout
        with ExitStack() as stack, ThreadPoolExecutor(max_workers=args.peers) as pool:
            # Without this barrier only peer zero is pre-connected. That is
            # useful for join traces but biases short fairness measurements.
            count = args.peers if args.ready_together else 1
            connected = [stack.enter_context(closing(connect(item, ih, args.mib, i, deadline)))
                         for i in range(count)]
            if args.os_counters:
                proc_start = process_counters(item["proc_pid"])
            if args.thread_costs:
                thread_start = thread_sample(item["proc_pid"])
            origin = CLOCK() + .025

            def run(peer):
                due = origin + args.join_ms * peer / 1000
                time.sleep(max(0, due - CLOCK()))
                candidate = connected[peer] if peer < count else connect(item, ih, args.mib, peer, deadline)
                with closing(candidate) as sock:
                    ready = CLOCK() - due
                    # All peers have already been unchoked. Leave the final
                    # connection idle before sending its first request while
                    # retaining the same clock for every delivery interval.
                    if args.request_lag_ms and peer == args.peers - 1:
                        time.sleep(max(0, due + args.request_lag_ms / 1000 - CLOCK()))
                    offset = first_piece(peer, args.peers, args.mib) if args.spread_pieces else 0
                    row = receive(sock, args, due, digest, last, root / f"copy-{peer}", offset)
                    return dict(row, join_delay_ms=ready * 1000)

            clock = (~item["proc_pid"] << 3) | 2
            cpu = time.clock_gettime_ns(clock)
            work = [pool.submit(run, i) for i in range(args.peers)]
            changes = []
            if args.change:
                for offset, limit in ((.25, args.change), (.875, args.limit)):
                    time.sleep(max(0, origin + offset - CLOCK()))
                    if all(job.done() for job in work):
                        raise RuntimeError("Trace ended before rate change, increase --mib")
                    set_limit(item, limit * MIB, ih.hex() if args.torrent_limit else None)
                    changes.append(dict(at_s=offset, confirmed_s=CLOCK() - origin, mib_s=limit))
            rows = [job.result() for job in work]
            elapsed_cpu_ns = time.clock_gettime_ns(clock) - cpu
            threads = (thread_delta(thread_start, thread_sample(item["proc_pid"]), elapsed_cpu_ns)
                       if args.thread_costs else None)
            counters = None
            if args.os_counters:
                counters = process_delta(proc_start, process_counters(item["proc_pid"]))
                counters["ticks_per_second"] = os.sysconf("SC_CLK_TCK")
        if phases:
            phases.observe("after_transfer", item["proc_pid"])
        storage = storage_delta(item) if args.os_counters and not args.rtorrent else {}
        result = dict(client=args.label, storage=storage, client_cpus=args.client_cpus, kind=kind,
                    pages=phases.summary() if phases else None, anon=args.anon,
                    binary_sha256=item["binary_sha256"], fixture_sha256=digest, verified=True,
                    mode=args.mode, mib=args.mib, rate=args.rate, limit=args.limit,
                    ready_together=args.ready_together, request_lag_ms=args.request_lag_ms,
                    common_service=common_service(rows) if args.ready_together else None,
                    join_ms=args.join_ms, torrent_limit=args.torrent_limit, changes=changes,
                    observed_rates=(observed_rates(rows, changes, args.limit)
                                    if args.ready_together and changes else None),
                    seed_slots=args.seed_slots, share=args.share, paced=args.pace, fair=args.fair, unpaced=args.unpaced, resident=args.resident,
                    cancel_every=args.cancel_every, peers=rows,
                    recent=args.recent, spread_pieces=args.spread_pieces,
                    next_turn=args.next_turn, turn_deadline=args.turn_deadline, turn_round=args.turn_round, turn_batch=args.turn_batch,
                    turn_cycle=args.turn_cycle, turn_pulse=args.turn_pulse, drain=args.drain, retained=args.retained, handoff=args.handoff, scatter_nowait=args.scatter_nowait,
                        hybrid_nowait=args.hybrid_nowait, miss_prefetch=args.miss_prefetch, scatter=args.scatter,
                        refill_wait=args.refill_wait, overlap_refill=args.overlap_refill, credit_refill=args.credit_refill, gather_refill=args.gather_refill,
                        window_progress=args.window_progress, rcvlowat=args.rcvlowat,
                    session_cpu_ns=elapsed_cpu_ns, threads=threads, process=counters, wide=args.wide,
                    session_cpu_s_gib=elapsed_cpu_ns * 1e-9 * 1024 / (args.mib * args.peers))
    finally:
        process.terminate()
        try:
            process.wait(8)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
        finally:
            item["log"].close()
    if args.batches:
        with Path(item["log"].name).open(encoding="utf-8") as stream:
            result["batches"] = batch_histogram(stream, args.mib * args.peers * MIB)
    return result


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--window-progress", action="store_true",
                        help="Batch seed progress at 1 MiB or 200 ms per peer")
    p.add_argument("daemon", type=Path)
    p.add_argument("scratch", type=Path)
    p.add_argument("--label", help="Client label for comparing interleaved live rounds")
    p.add_argument("--rtorrent", action="store_true")
    p.add_argument("--mode", choices=["clock", "live"], default="clock")
    p.add_argument("--mib", type=int, default=32)
    p.add_argument("--rate", type=int, default=16, help="MiB/s per peer in clock mode")
    p.add_argument("--limit", type=int, default=128, help="Initial global MiB/s (zero unlimited)")
    p.add_argument("--peers", type=int, default=1)
    p.add_argument("--ready-together", action="store_true", help="Wait for all unchokes before requesting")
    p.add_argument("--request-lag-ms", type=int, default=0,
                   help="Delay the last already connected peer's first request on the common live clock")
    p.add_argument("--join-ms", type=int, default=0)
    p.add_argument("--cancel-every", type=int, default=0, help="Extra request/cancel every N bursts")
    p.add_argument("--change", type=int, default=0, help="Temporary MiB/s from 250 to 875 ms")
    p.add_argument("--torrent-limit", action="store_true")
    p.add_argument("--client-cpus")
    p.add_argument("--os-counters", action="store_true",
                   help="Record Linux I/O calls and storage bytes, CPU ticks, page faults and TorrentNG storage counters")
    p.add_argument("--thread-costs", action="store_true",
                   help="Sample Linux task CPU and context switches around the session clock")
    p.add_argument("--pages", action="store_true", help="Observe main executable residency on Linux")
    p.add_argument("--seed-slots", action="store_true",
                   help="Allow up to eight seed slots when the shared limit funds them")
    turns = p.add_mutually_exclusive_group()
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
                   help="Notify just the next eligible TorrentNG sender during automatic turns")
    p.add_argument("--spread-pieces", action="store_true",
                   help="Rotate each receiver's initial piece, then wrap and verify the whole payload")
    reuse = p.add_mutually_exclusive_group()
    p.add_argument("--handoff", choices=("queue", "wake", "both"))
    p.add_argument("--drain", action="store_true", help="Join ready TCP upload groups")
    p.add_argument("--scatter", type=int, choices=(0, 2, 4, 8, 16))
    p.add_argument("--rcvlowat", type=int, choices=(4, 8, 16))
    receive = p.add_mutually_exclusive_group()
    receive.add_argument("--refill-wait", action="store_true")
    receive.add_argument("--overlap-refill", action="store_true",
                         help="Keep paced upload work live while collecting replacement requests")
    p.add_argument("--miss-prefetch", action="store_true")
    reuse.add_argument("--hybrid-nowait", action="store_true")
    reuse.add_argument("--scatter-nowait", action="store_true", help="Try cached scatter reads inline on Linux")
    reuse.add_argument("--retained", action="store_true", help="Enable validated packed range reuse")
    reuse.add_argument("--recent", action="store_true", help="Try serving recent ranges across Linux peer uploads")
    reuse.add_argument("--resident", action="store_true", help="Reuse validated retained peer bytes inline on Linux")
    p.add_argument("--anon", action="store_true", help="Use Linux anonymous verification frames")
    p.add_argument("--share", action="store_true")
    p.add_argument("--batches", action="store_true", help="Diagnostic JSON batch events, requires seed-diagnostics")
    pacing = p.add_mutually_exclusive_group()
    pacing.add_argument("--unpaced", action="store_true", help="Force ordinary admission without automatic turns")
    pacing.add_argument("--wide", action="store_true", help="Allow 16-block upload groups")
    pacing.add_argument("--fair", action="store_true", help="Enable shared funded upload turns")
    pacing.add_argument("--pace", action="store_true", help="Wait briefly for a funded group on a lone upload")
    p.add_argument("--timeout", type=int, default=60)
    receive.add_argument("--credit-refill", action="store_true",
                         help="allow one more credit-checked send during TCP refill")
    receive.add_argument("--gather-refill", action="store_true",
                         help="Allow one bounded extension for an empty or request-only TCP refill")
    a = p.parse_args()
    if (a.gather_refill or a.credit_refill) and not a.rcvlowat:
        p.error("--gather-refill and --credit-refill require --rcvlowat")
    a.next_turn |= a.turn_deadline or a.turn_round or a.turn_batch or a.turn_pulse or a.turn_cycle
    if a.rcvlowat and a.refill_wait:
        p.error("A TCP threshold conflicts with --refill-wait")
    if a.label is not None and not re.fullmatch(r"[a-zA-Z0-9_-]+", a.label):
        p.error("Use a short alphanumeric client label, optionally with dashes or underscores")
    if not (1 <= a.mib <= 1024 and 1 <= a.peers <= 16 and 1 <= a.rate <= 4096
            and 0 <= a.limit <= 1024 and 0 <= a.change <= 1024 and 0 <= a.cancel_every <= 65536
            and 0 <= a.join_ms <= 10000 and 1 <= a.timeout <= 3600):
        p.error("Invalid workload size, concurrency, timing or rate")
    if a.spread_pieces and (a.mib < a.peers or a.peers < 2 or a.cancel_every or seed.PIECE % (seed.BLOCK * BURST)):
        p.error("--spread-pieces needs at least two peers, one MiB per peer and no cancellation injection")
    if (a.refill_wait or a.overlap_refill or a.rcvlowat) and (a.rtorrent or a.pace or a.fair or a.unpaced or a.wide):
        p.error("Receive batching trials require automatic TorrentNG pacing")
    if a.window_progress and a.rtorrent:
        p.error("--window-progress requires TorrentNG")
    if a.next_turn and (a.rtorrent or a.pace or a.fair or a.unpaced or a.wide):
        p.error("--next-turn requires automatic TorrentNG pacing")
    if a.seed_slots and (a.rtorrent or a.pace or a.fair or a.unpaced):
        p.error("--seed-slots requires TorrentNG with automatic upload pacing")
    if a.rtorrent and (a.hybrid_nowait or a.miss_prefetch or a.scatter is not None):
        p.error("Only TorrentNG supports --hybrid-nowait, --miss-prefetch and --scatter")
    if (a.rtorrent and (a.scatter_nowait or a.handoff or a.drain or a.retained or a.share or a.torrent_limit or a.anon or a.resident or a.recent or a.pace or a.fair or a.unpaced or a.wide or a.batches)) or (a.torrent_limit and not a.change):
        p.error("Only TorrentNG supports --scatter-nowait, --handoff, --drain, --retained, --batches, --pace, --fair, --wide, --unpaced, --share, --recent, --resident, --anon and --torrent-limit. Use --torrent-limit with --change")
    if a.request_lag_ms and (not 0 < a.request_lag_ms < a.timeout * 1000 or a.peers < 2
                             or not a.ready_together or a.mode != "live" or a.change):
        p.error("Use --request-lag-ms with at least two preconnected live peers and a fixed cap")
    if a.join_ms and a.ready_together:
        p.error("Staggered joins and a synchronized start are mutually exclusive")
    if a.change and not a.limit:
        p.error("Limit transitions require a nonzero starting limit")
    a.daemon = a.daemon.resolve(strict=True)
    with tempfile.TemporaryDirectory(dir=a.scratch) as folder:
        print(json.dumps(trial(a, Path(folder)), sort_keys=True))


if __name__ == "__main__":
    main()
