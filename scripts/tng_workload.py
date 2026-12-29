"""Local, disposable Linux transfer and storage replay for a specific executable."""

import argparse
import contextlib
import hashlib
import json
import math
import os
import platform
import secrets
import shutil
import statistics
import tempfile
import threading
import time
from http.server import HTTPServer
from pathlib import Path

from practice_download import Session, Tracker, encode, require, wait_for

MIB = 1024 * 1024


def timing(samples):
    if not samples:
        return {"samples": 0}
    ordered = sorted(samples)
    return {
        "samples": len(ordered),
        "p50_ms": statistics.median(ordered),
        "p95_ms": ordered[math.ceil(len(ordered) * 0.95) - 1],
        "p99_ms": ordered[math.ceil(len(ordered) * 0.99) - 1],
        "max_ms": ordered[-1],
    }


def topology(root):
    """Describe the measurement without exposing mount points or server names."""
    dev = root.stat().st_dev
    device = f"{os.major(dev)}:{os.minor(dev)}"
    record = {"filesystem": None, "rotational": None, "read_ahead_kib": None}
    try:
        for line in Path("/proc/self/mountinfo").read_text().splitlines():
            head, tail = line.split(" - ", 1)
            if head.split()[2] == device:
                record["filesystem"] = tail.split()[0]
                break
    except (OSError, IndexError, ValueError):
        pass
    try:
        queue = Path("/sys/dev/block", device).resolve(strict=True)
        if (queue / "partition").exists():
            queue = queue.parent
        record["rotational"] = bool(int((queue / "queue/rotational").read_text()))
        record["read_ahead_kib"] = int((queue / "queue/read_ahead_kb").read_text())
    except (OSError, ValueError):
        pass
    return record


def energy():
    """Sample package domains only. Nested core counters would double count."""
    values = {}
    for path in Path("/sys/class/powercap").glob("*/energy_uj"):
        try:
            if (path.parent / "name").read_text().strip().startswith("package-"):
                values[path.resolve()] = int(path.read_text())
        except (OSError, ValueError):
            continue
    return values


def energy_delta(before, after, elapsed):
    if (
        not before
        or before.keys() != after.keys()
        or elapsed <= 0
        or any(after[k] < v for k, v in before.items())
    ):
        return None
    joules = sum(after[k] - v for k, v in before.items()) / 1000000
    return {"packages": len(before), "joules": joules, "mean_watts": joules / elapsed}


def cpu(pid):
    stat = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return (int(stat[11]) + int(stat[12])) / os.sysconf("SC_CLK_TCK")


def peak(pid):
    for line in Path(f"/proc/{pid}/status").read_text().splitlines():
        if line.startswith("VmHWM:"):
            return int(line.split()[1])
    return None


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def fixture(path, size_mib, url):
    piece = MIB // 4
    hashes = bytearray()
    with path.open("xb") as f:
        for _ in range(size_mib * 4):
            data = secrets.token_bytes(piece)
            f.write(data)
            # nosemgrep: python.lang.security.insecure-hash-algorithms.insecure-hash-algorithm-sha1 -- BEP 3 requires SHA-1 for BitTorrent v1 piece hashes or info hashes; this is protocol interoperability, not a security digest.
            hashes.extend(hashlib.sha1(data, usedforsecurity=False).digest())
        f.flush()
        os.fsync(f.fileno())
    info = {
        "name": path.name,
        "length": size_mib * MIB,
        "piece length": piece,
        "pieces": bytes(hashes),
        "private": 1,
    }
    return encode({"announce": url, "info": info}), digest(path)


@contextlib.contextmanager
def playback(path, samples):
    # 128 KiB every 10 ms. Report actual read latency and underruns separately.
    stop = threading.Event()
    errors = []

    def read():
        try:
            with path.open("rb", buffering=0) as source:
                while not stop.is_set():
                    start = time.monotonic()
                    buf = source.read(128 * 1024)
                    if not buf:
                        source.seek(0)
                        continue
                    elapsed = time.monotonic() - start
                    samples.append(elapsed * 1000)
                    stop.wait(max(0, 0.010 - elapsed))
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
    client.call(path + "/recheck", "POST")
    wait_for(lambda: client.call(path)["amount_left"] == 0, "full verification", timeout)
    checked = time.monotonic()
    target = client.data / "archive"
    target.mkdir()
    receipt = client.call(path, "PUT", {"save_path": str(target)})
    if receipt and receipt.get("job_id"):

        def finished():
            job = client.call("/api/v1/jobs/" + receipt["job_id"])
            require(job["state"] not in ("failed", "cancelled"), "Storage move failed")
            return job["state"] == "completed"

        wait_for(finished, "storage job", timeout)
    wait_for(lambda: client.call(path)["save_path"] == str(target), "move confirmation", timeout)
    moved = time.monotonic()
    require(digest(target / "existing.bin") == expected, "Moved bytes differ")
    return {"recheck_ms": (checked - start) * 1000, "move_ms": (moved - checked) * 1000}


def evict(path):
    # Per-file advice only. Never change machine-wide page cache settings.
    with path.open("rb") as source:
        os.posix_fadvise(source.fileno(), 0, 0, os.POSIX_FADV_DONTNEED)


def trial(args, root, tracker, mixed, *, prioritize=False):
    seed, client = Session(root / "seed"), Session(root / "client")
    require(len({seed.api_port, seed.peer, client.api_port, client.peer}) == 4, "Port collision")
    url = f"http://127.0.0.1:{tracker.server_port}/announce"
    tracker.peers = {seed.peer: [], client.peer: []}
    transfer, expected = fixture(seed.data / "download.bin", args.mib, url)
    if mixed:
        existing, checksum = fixture(client.data / "existing.bin", args.mib, url)
        fixture(root / "playback.bin", min(256, args.mib), url)
        if args.evict_fixtures:
            evict(client.data / "existing.bin")
            evict(root / "playback.bin")
    if prioritize:
        require(mixed, "Playback priority requires the mixed workload")
        marker = root / "playing"
        client.config.write_text(
            client.config.read_text().replace(
                "[storage]", "[storage]\nplayback_marker=" + json.dumps(str(marker))
            )
        )
        marker.touch()
    readings, poll = [], []
    result = {"mode": "mixed" if mixed else "transfer", "mib": args.mib}
    with seed.run(args.daemon) as sender, client.run(args.daemon) as receiver:
        if mixed:
            if prioritize:
                wait_for(
                    lambda: client.call("/api/v1/engine")["backend"]["playback_active"],
                    "playback scheduling",
                    args.timeout,
                )
            result["playback_priority"] = prioritize
            other = "/api/v1/torrents/" + client.add(existing)
        info_hash = seed.add(transfer)
        path = "/api/v1/torrents/" + info_hash
        seed.call(path + "/recheck", "POST")
        wait_for(lambda: seed.call(path)["amount_left"] == 0, "seed check", args.timeout)
        seed.call(path + "/start", "POST")
        wait_for(lambda: seed.call(path)["state"] == "seeding", "seed", args.timeout)
        require(client.add(transfer) == info_hash, "Hash mismatch")
        if args.evict_fixtures:
            evict(seed.data / "download.bin")
        with playback(root / "playback.bin", readings) if mixed else contextlib.nullcontext():
            energy_before = energy()
            start_cpu = [cpu(p.pid) for p in (sender, receiver)]
            start = time.monotonic()
            client.call(path + "/start", "POST")
            if mixed:
                result.update(maintain(client, other, checksum, args.timeout))

            def done():
                before = time.monotonic()
                row = client.call(path)
                poll.append((time.monotonic() - before) * 1000)
                return row["amount_left"] == 0 and not row.get("finalizing")

            wait_for(done, "transfer", args.timeout)
            elapsed = time.monotonic() - start
            result["host_cpu_energy"] = energy_delta(energy_before, energy(), elapsed)
            for i, (role, proc) in enumerate([("sender", sender), ("receiver", receiver)]):
                result[role] = {
                    "peak_rss_kib": peak(proc.pid),
                    "cpu_seconds_per_gib": (cpu(proc.pid) - start_cpu[i]) * 1024 / args.mib,
                }
        if prioritize:
            require(client.call("/api/v1/engine")["backend"]["playback_active"], "Priority dropped")
            marker.unlink()
            wait_for(
                lambda: not client.call("/api/v1/engine")["backend"]["playback_active"],
                "return to ordinary scheduling",
                args.timeout,
            )
        require(digest(client.data / "download.bin") == expected, "Downloaded bytes differ")
        require(not mixed or readings, "No playback reads recorded")
        result.update(
            window_seconds=elapsed,
            payload_mib_per_second=args.mib / elapsed,
            api=timing(poll),
            reads=timing(readings),
            reads_over_10ms=sum(t > 10 for t in readings),
            verified=True,
        )
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("daemon", type=Path)
    parser.add_argument("scratch", type=Path, help="Existing directory on the volume to measure")
    parser.add_argument(
        "--medium", choices=["unknown", "virtual", "ram", "ssd", "hdd", "nas"], default="unknown"
    )
    parser.add_argument("--mib", type=int, default=64)
    parser.add_argument("--repeat", type=int, default=1)
    parser.add_argument("--timeout", type=int, default=300)
    parser.add_argument(
        "--evict-fixtures", action="store_true", help="Request cache eviction on test files only"
    )
    parser.add_argument(
        "--compare-playback",
        action="store_true",
        help="Repeat mixed trials with native playback scheduling enabled",
    )
    args = parser.parse_args()
    args.daemon = args.daemon.resolve(strict=True)
    args.scratch = args.scratch.resolve(strict=True)
    if not 1 <= args.mib <= 16384 or not 1 <= args.repeat <= 100 or args.timeout <= 0:
        parser.error("Use 1–16384 MiB, 1–100 repeats and a positive timeout.")
    if platform.system() != "Linux" or not args.scratch.is_dir():
        parser.error("Choose an existing Linux test directory.")
    meta = {
        "binary_sha256": digest(args.daemon),
        "kernel": platform.release(),
        "arch": platform.machine(),
        "medium": args.medium,
        "eviction_requested": args.evict_fixtures,
        "filesystem_block_bytes": os.statvfs(args.scratch).f_frsize,
    }
    meta.update(topology(args.scratch))
    meta["cache_policy"] = "per_file_dontneed_requested" if args.evict_fixtures else "uncontrolled"
    with HTTPServer(("127.0.0.1", 0), Tracker) as tracker:
        threading.Thread(target=tracker.serve_forever, daemon=True).start()
        try:
            for iteration in range(args.repeat):
                order = [(False, False), (True, False)]
                if args.compare_playback:
                    order.append((True, True))
                for mixed, priority in reversed(order) if iteration % 2 else order:
                    require(
                        shutil.disk_usage(args.scratch).free >= (args.mib * 5 + 96) * MIB,
                        "Insufficient free space for a disposable trial",
                    )
                    with tempfile.TemporaryDirectory(prefix="tng-mixed-", dir=args.scratch) as tmp:
                        record = trial(args, Path(tmp), tracker, mixed, prioritize=priority)
                    print(json.dumps({**meta, "iteration": iteration + 1, **record}), flush=True)
        finally:
            tracker.shutdown()


if __name__ == "__main__":
    main()
