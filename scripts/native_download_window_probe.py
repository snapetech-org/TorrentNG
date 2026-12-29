#!/usr/bin/env python3
"""Measure a disposable TorrentNG download against one delayed private seed.

Peers use loopback and new temporary state. Each request has a
minimum service delay. This is a response-delay test, not WAN emulation.
"""
import argparse
from collections import deque
import hashlib
from http.server import HTTPServer
import json
import sys
from pathlib import Path
import random
import select
import socket
import struct
import tempfile
import threading
import time

from practice_download import Session, Tracker, encode, require, wait_for

MIB = 1 << 20
BLOCK = 1 << 14


def frame(kind, data=b""):
    return struct.pack(">IB", len(data) + 1, kind) + data


def receive_exact(sock, count):
    result = bytearray()
    while len(result) < count:
        packet = sock.recv(count - len(result))
        require(packet, "Receiver closed before completion")
        result.extend(packet)
    return bytes(result)


def serve(sock, data, info_hash, delay, reqq, deadline, verified):
    sock.settimeout(5)
    sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    header = receive_exact(sock, 68)
    require(header[:20] == b"\x13BitTorrent protocol" and header[28:48] == info_hash,
            "Unexpected peer handshake")
    flags = bytearray(8)
    flags[5] = 16
    handshake = header[:20] + flags + info_hash + b"-TG0001-winprobe0001"
    pieces = len(data) // MIB
    require(pieces % 8 == 0, "Use a multiple of eight pieces")
    advertisement = frame(20, b"\0" + encode({"m": {}, "reqq": reqq}))
    sock.sendall(handshake + frame(5, b"\xff" * (pieces // 8)) + advertisement + frame(1))
    queue = deque()
    seen = set()
    maximum = 0
    first = None
    requests = 0
    cancels = after_all = 0
    last_response = next_check = 0
    while True:
        now = time.monotonic()
        all_sent = len(seen) == len(data) // BLOCK
        if all_sent and now >= next_check:
            # A block written to TCP may have already lost its ledger owner.
            # Keep servicing retries until the receiver verifies every piece.
            if verified():
                break
            next_check = now + .05
        if now >= deadline:
            raise TimeoutError(f"Sent {len(seen)} blocks, {len(queue)} waiting, {requests} requests, {cancels} cancels")
        if queue and now >= queue[0][0]:
            _, piece, begin, length = queue.popleft()
            pos = piece * MIB + begin
            sock.sendall(frame(7, struct.pack(">II", piece, begin) + data[pos:pos+length]))
            last_response = time.monotonic()
            seen.add(pos)
            continue
        pause = min(deadline-now, queue[0][0]-now if queue else 1.0)
        if all_sent:
            pause = min(pause, next_check - now)
        if not select.select([sock], [], [], max(0, pause))[0]:
            continue
        if all_sent and not sock.recv(1, socket.MSG_PEEK):
            wait_for(verified, "verified completion after disconnect", max(0, deadline - time.monotonic()))
            break
        size, = struct.unpack(">I", receive_exact(sock, 4))
        if not size:
            continue
        require(size <= 128 * 1024, "Oversize peer message")
        message = receive_exact(sock, size)
        if message[0] not in (6, 8):
            continue
        require(size == 13, "Malformed request")
        piece, begin, length = struct.unpack(">III", message[1:])
        require(piece < pieces and begin % BLOCK == 0 and begin + BLOCK <= MIB and length == BLOCK,
                "Unexpected request geometry")
        if message[0] == 8:
            cancels += 1
            queue = deque(x for x in queue if x[1:] != (piece, begin, length))
            continue
        first = first or time.monotonic()
        requests += 1
        after_all += int(all_sent)
        queue.append((time.monotonic() + delay, piece, begin, length))
        maximum = max(maximum, len(queue))
        require(maximum <= reqq, "Exceeded the advertised request queue")
    return dict(requests=requests, cancels=cancels, requests_after_full_send=after_all,
                max_pending=maximum, response_window_s=last_response - first)


def merkle(leaves):
    require(leaves and len(leaves) & (len(leaves) - 1) == 0, "Expected a complete binary tree")
    while len(leaves) > 1:
        leaves = [hashlib.sha256(lo + hi).digest()
                  for lo, hi in zip(leaves[::2], leaves[1::2])]
    return leaves[0]


def metainfo(data, protocol):
    info = {"name": "payload.bin", "piece length": MIB, "private": 1}
    outer = {"info": info}
    if protocol in ("v1", "hybrid"):
        info["length"] = len(data)
        # nosemgrep: python.lang.security.insecure-hash-algorithms.insecure-hash-algorithm-sha1 -- BEP 3 requires SHA-1 for BitTorrent v1 piece hashes or info hashes; this is protocol interoperability, not a security digest.
        info["pieces"] = b"".join(hashlib.sha1(data[p:p + MIB], usedforsecurity=False).digest()
                                   for p in range(0, len(data), MIB))
    if protocol in ("v2", "hybrid"):
        layer = [merkle([hashlib.sha256(data[p:p + BLOCK]).digest()
                         for p in range(start, start + MIB, BLOCK)])
                 for start in range(0, len(data), MIB)]
        root = merkle(layer)
        info["meta version"] = 2
        info["file tree"] = {"payload.bin": {"": {"length": len(data), "pieces root": root}}}
        outer["piece layers"] = {root: b"".join(layer)}
    digest = (hashlib.sha256(encode(info)) if protocol == "v2" else
              # nosemgrep: python.lang.security.insecure-hash-algorithms.insecure-hash-algorithm-sha1 -- BEP 3 requires SHA-1 for BitTorrent v1 piece hashes or info hashes; this is protocol interoperability, not a security digest.
              hashlib.sha1(encode(info), usedforsecurity=False))
    return outer, digest.digest()


def trial(daemon, root, mib, delay_ms, reqq, timeout, protocol="v1", assembly_mib=None):
    data = random.Random(20261215).randbytes(mib * MIB)
    outer, info_hash = metainfo(data, protocol)
    with socket.socket() as server, HTTPServer(("127.0.0.1", 0), Tracker) as tracker:
        server.bind(("127.0.0.1", 0))
        server.listen(1)
        server.settimeout(min(20, timeout))
        # Bind both listeners before choosing ports for the daemon. A closed
        # temporary port can be immediately recycled by the local tracker.
        client = Session(root / "receiver")
        if assembly_mib is not None:
            with client.config.open("a", encoding="utf8") as config:
                config.write(f"\n[memory]\npiece_assembly_cap_mb={assembly_mib}\n")
        tracker.peers = {client.peer: [], server.getsockname()[1]: []}
        thread = threading.Thread(target=tracker.serve_forever, daemon=True)
        outer["announce"] = f"http://127.0.0.1:{tracker.server_port}/announce"
        torrent = encode(outer)
        thread.start()
        try:
            with client.run(daemon) as process:
                key = client.add(torrent)
                require(key in {info_hash.hex(), info_hash[:20].hex()}, f"Unexpected torrent key {key}")
                path = "/api/v1/torrents/" + key
                process_clock = (~process.pid << 3) | 2 if sys.platform == "linux" else None
                if process_clock is not None:
                    cpu_start = time.clock_gettime_ns(process_clock)
                start = time.monotonic()
                client.call(path + "/start", "POST")
                sock, _ = server.accept()
                with sock:
                    result = serve(sock, data, info_hash[:20], delay_ms / 1000, reqq, start + timeout,
                                   lambda: client.call(path)["amount_left"] == 0)
                result["start_to_complete_s"] = time.monotonic() - start
                if process_clock is not None:
                    delta = time.clock_gettime_ns(process_clock) - cpu_start
                    result["start_to_complete_cpu_s_gib"] = delta * 1e-9 * 1024 / mib
                    # This kernel high water mark covers daemon startup too.
                    status = Path(f"/proc/{process.pid}/status").read_text()
                    result["daemon_peak_rss_kib"] = next(
                        (int(row.split()[1]) for row in status.splitlines() if row.startswith("VmHWM:")),
                        None)
                expected = hashlib.sha256(data).hexdigest()
                with (client.data / "payload.bin").open("rb") as payload:
                    actual = hashlib.file_digest(payload, "sha256").hexdigest()
                require(actual == expected, "Payload hash mismatch")
        finally:
            tracker.shutdown()
            thread.join()
    return dict(result, protocol=protocol, assembly_mib=assembly_mib, verified=True, sha256=actual,
                mib=mib, delay_ms=delay_ms, reqq=reqq,
                payload_mib_s=mib / result["response_window_s"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("daemon", type=Path)
    parser.add_argument("scratch", type=Path)
    parser.add_argument("--protocol", choices=["v1", "v2", "hybrid"], default="v1")
    parser.add_argument("--assembly-mib", type=int, help="Override receiver assembly cap, 0–64 MiB")
    parser.add_argument("--mib", type=int, default=64)
    parser.add_argument("--delay-ms", type=int, default=50)
    parser.add_argument("--require-single-pass", action="store_true",
                        help="Fail if the client requested any data block twice")
    parser.add_argument("--reqq", type=int, default=512)
    parser.add_argument("--timeout", type=int, default=120)
    args = parser.parse_args()
    if not (8 <= args.mib <= 512 and args.mib % 8 == 0 and 0 <= args.delay_ms <= 1000
            and 1 <= args.reqq <= 4096 and 1 <= args.timeout <= 3600):
        parser.error("Use 8–512 MiB in eights, 0–1000 ms delay, 1–4096 requests and 1–3600 seconds")
    if args.protocol != "v1" and args.mib & (args.mib - 1):
        parser.error("Use a power of two MiB for v2 or hybrid")
    if args.assembly_mib is not None and not 0 <= args.assembly_mib <= 64:
        parser.error("Use an assembly cap between 0 and 64 MiB")
    daemon = args.daemon.resolve(strict=True)
    with tempfile.TemporaryDirectory(dir=args.scratch.resolve(strict=True)) as folder:
        result = trial(daemon, Path(folder), args.mib, args.delay_ms, args.reqq, args.timeout,
                       args.protocol, args.assembly_mib)
    with daemon.open("rb") as binary:
        result["binary_sha256"] = hashlib.file_digest(binary, "sha256").hexdigest()
    print(json.dumps(result, sort_keys=True))
    if args.require_single_pass and result["requests"] != args.mib * MIB // BLOCK:
        raise SystemExit("The transfer required additional requests")


if __name__ == "__main__":
    main()
