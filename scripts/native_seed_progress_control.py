#!/usr/bin/env python3
"""Verify live progress totals across seed limit edits, pause and disconnect."""
import argparse
from contextlib import closing
from functools import partial
from http.client import HTTPConnection
import json
from pathlib import Path
import struct
import subprocess
import tempfile
import time
from urllib.parse import urlencode

import native_seed_cpu_ram_probe as seed
import native_seed_trace as trace


def limits(port, info_hash, **changes):
    body = urlencode(dict(hashes=info_hash.hex(), **changes))
    with closing(HTTPConnection("127.0.0.1", port, timeout=5)) as http:
        http.request("POST", "/api/qb/v2/torrents/setShareLimits", body,
                     {"Authorization": "Bearer " + seed.TOKEN,
                      "Content-Type": "application/x-www-form-urlencoded"})
        with http.getresponse() as response:
            if response.status != 200:
                raise RuntimeError(f"Share limit update returned HTTP {response.status}")


def wait_total(port, info_hash, expected, *, paused=False, qbit_snapshot=False):
    start = time.monotonic()
    while True:
        # The compatibility list can reuse an older snapshot. Native detail
        # reads the live registry. Use native detail for actor visibility.
        if qbit_snapshot:
            row, = seed.api_json(port, "/api/qb/v2/torrents/info?hashes=" + info_hash.hex())
            key = row["hash"]
            stopped = row["state"] == "pausedUP"
        else:
            row = seed.api_json(port, "/api/v1/torrents/" + info_hash.hex())
            key = row["info_hash"]
            stopped = row["state"] in ("paused", "stopped")
        total = row["uploaded"]
        if key != info_hash.hex() or type(total) is not int or not 0 <= total <= expected:
            raise RuntimeError(f"Unexpected upload accounting, expected up to {expected}, saw {total}")
        elapsed = time.monotonic() - start
        if total == expected and stopped == paused:
            return round(elapsed * 1000, 3)
        if elapsed >= 5:
            raise TimeoutError(f"Expected {expected} bytes, paused={paused}, saw {total} in {row['state']}")
        time.sleep(.005)


def receive(sock, content, index):
    sock.sendall(trace.request(index))
    begin = index * seed.BLOCK
    header = struct.pack(">BII", 7, *divmod(begin, seed.PIECE))
    deadline = time.monotonic() + 5
    while True:
        body = trace.read_message(sock, deadline)
        if not body or body[0] not in (0, 7):
            continue
        if body != header + content[begin:begin + seed.BLOCK]:
            raise RuntimeError(f"Missing or invalid block {index}")
        return


def progress_environment(window, collect):
    env = {}
    if collect:
        archive = Path(__file__).resolve().parents[1] / "certification/reports/seed-pulse-20261217"
        env = json.loads((archive / "profiles.json").read_text())["runtime"]["collect"]
        env["TNG_STORAGE_BACKEND"] = "pread"
    if window:
        env["TNG_UPLOAD_PROGRESS"] = "window"
    return env


def trial(daemon, root, cpus, window, pause, qbit_snapshot, collect=False):
    content_path, torrent, ih, digest = seed.make_fixture(root / "fixture", seed.PIECE, 1613916)
    content = content_path.read_bytes()
    env = progress_environment(window, collect)
    item = seed.start_client(("progress", "torrentngd", str(daemon)), root, content_path.parent,
                             torrent, ih, 30, env_overrides=env, client_cpus=cpus)
    child = item["process"]
    port = item["api_port"]
    check = partial(wait_total, port, ih, qbit_snapshot=qbit_snapshot)
    try:
        check(0)
        with closing(trace.connect(item, ih, 1, 0, time.monotonic() + 15)) as sock:
            # One block never reaches either byte threshold. First prove
            # eventual notification without disconnect or a policy change.
            receive(sock, content, 0)
            timer_ms = check(seed.BLOCK)
            receive(sock, content, 1)
            limits(port, ih, inactiveSeedingTimeLimit=1)
            check(2 * seed.BLOCK)
            receive(sock, content, 2)
            limited_ms = check(3 * seed.BLOCK)
            limits(port, ih, inactiveSeedingTimeLimit=-1)
            receive(sock, content, 3)
            if pause:
                limits(port, ih, seedingTimeLimit=0)
                check(4 * seed.BLOCK, paused=True)
        check(4 * seed.BLOCK, paused=pause)
        # The original reporting deadline must never count a drained
        # counter again. Check after the longest configured window.
        time.sleep(.3)
        check(4 * seed.BLOCK, paused=pause)
        if child.poll() is not None:
            raise RuntimeError("Seed daemon exited during accounting checks")
        return dict(verified=True, binary_sha256=item["binary_sha256"], fixture_sha256=digest,
                    window_progress=window, collect=collect, paused=pause, qbit_snapshot=qbit_snapshot, uploaded=4 * seed.BLOCK,
                    initial_report_ms=timer_ms, limited_report_ms=limited_ms)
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
    parser.add_argument("scratch", type=Path)
    parser.add_argument("--client-cpus")
    parser.add_argument("--collect", action="store_true", help="Use the archived eight-block collect settings with pread")
    parser.add_argument("--qbit-snapshot", action="store_true",
                        help="observe the cached compatibility view instead of native torrent detail")
    args = parser.parse_args()
    daemon = args.daemon.resolve(strict=True)
    for pause in (False, True):
        for window in (False, True):
            with tempfile.TemporaryDirectory(dir=args.scratch.resolve(strict=True)) as folder:
                result = trial(daemon, Path(folder), args.client_cpus, window, pause, args.qbit_snapshot, args.collect)
                print(json.dumps(result, sort_keys=True), flush=True)


if __name__ == "__main__":
    main()
