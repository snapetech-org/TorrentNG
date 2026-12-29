#!/usr/bin/env python3
"""Measure Linux daemon memory and complete TorrentNG rechecks on private fixtures.

Run each arm in a fresh process. Use --rechecks 0 for a startup, ready and
post-transfer memory comparison that can include rTorrent. Process clocks
include the local recheck command and status polling, never fixture creation.

--executable-cycle starts three fresh processes on the same private executable.
It verifies file cache residency after copying, after dropping that copy's
pages, and after the prior run. Shared library caches are left untouched.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time
import urllib.request

import native_seed_cpu_ram_probe as seed
import native_seed_sweep as sweep
from seed_efficiency_tools import balanced_orders
from seed_phase_pages import PhasePages

MIB = 1 << 20


def read_count(pid):
    fields = Path(f"/proc/{pid}/io").read_text().splitlines()
    return int(dict(line.split(": ", 1) for line in fields)["rchar"])


def complete(rows, info_hash, read_delta, size):
    # The queued command can return while the *previous* state is uploading.
    # rchar is a lower bound on the required process activity, not a payload
    # counter. Independently require the exact cumulative backend byte delta.
    return read_delta >= size and any(
        str(row.get("hash", "")).lower() == info_hash and seed.torrentng_seed_ready(row)
        for row in rows)


def verify_total(storage, size, count):
    if storage.get("backend_bytes_read_total") != size * count:
        raise RuntimeError("Backend reads differ from the requested full rechecks")


def recheck_request(port, ih, qbit):
    path, data = (("/api/qb/v2/torrents/recheck", b"hashes=" + ih.hex().encode("ascii"))
                  if qbit else (f"/api/v1/torrents/{ih.hex()}/recheck", b""))
    return urllib.request.Request(f"http://127.0.0.1:{port}{path}", data=data,
                                  headers={"Authorization": f"Bearer {seed.TOKEN}"})


def prime_native(port, ih):
    rows = seed.api_json(port, "/api/v1/torrents")["torrents"]
    if not any(str(row.get("info_hash", "")).lower() == ih.hex() and seed.native_seed_ready(row)
               for row in rows):
        raise RuntimeError("Native list did not confirm the verified fixture")


def recheck(item, ih, size, *, qbit=False):
    pid, port = item["proc_pid"], item["api_port"]
    clock = seed.process_cpu_clock_id(seed.cpu_clock_pid(pid))
    if clock is None:
        raise RuntimeError("Linux process clock unavailable")
    request = recheck_request(port, ih, qbit)
    before = sweep.process_counters(pid)
    initial = read_count(pid)
    start = time.monotonic_ns()
    cpu = time.clock_gettime_ns(clock)
    # nosemgrep: python.lang.security.audit.dynamic-urllib-use-detected.dynamic-urllib-use-detected -- fixed loopback route with a generated port and fixture hash.
    with urllib.request.urlopen(request, timeout=30) as response:
        if not 200 <= response.status < 300:
            raise RuntimeError(f"Recheck HTTP {response.status}")
    polls = 0
    while time.monotonic_ns() - start < 60 * 10**9:
        delta = read_count(pid) - initial
        if delta >= size:
            rows = seed.api_json(port, f"/api/qb/v2/torrents/info?hashes={ih.hex()}")
            polls += 1
            if complete(rows, ih.hex(), delta, size):
                break
        time.sleep(.002)
    else:
        raise TimeoutError("Full recheck did not return to seeding")
    cost = time.clock_gettime_ns(clock) - cpu
    elapsed = time.monotonic_ns() - start
    if cost <= 0 or elapsed <= 0:
        raise RuntimeError("Invalid recheck clock")
    return dict(cpu_ns=cost, wall_ns=elapsed, rchar=delta, polls=polls,
                process=sweep.process_delta(before, sweep.process_counters(pid)))


PREPARATIONS = ("4k", "1m", "reload")


def private_executable(source, directory, preparation):
    """Create a byte-checked copy inside this run's private temporary directory.

    Change the write size or re-read after dropping only the copy's cache.
    Never use a hardlink or operate on the installed executable's cached pages.
    These are preparation requests, not guarantees about kernel page sizes.
    """
    if preparation not in PREPARATIONS:
        raise ValueError("Unknown executable preparation")
    source = Path(source)
    if not source.is_file() or not os.access(source, os.X_OK):
        raise ValueError("Expected a regular executable")
    target = Path(directory).resolve() / source.name
    width = 4096 if preparation == "4k" else 1 << 20
    expected = hashlib.sha256()
    with source.open("rb") as src, target.open("xb", buffering=0) as out:
        while chunk := src.read(width):
            expected.update(chunk)
            if out.write(chunk) != len(chunk):
                raise OSError("Incomplete executable copy")
        # nosemgrep: python.lang.security.audit.insecure-file-permissions.insecure-file-permissions -- Mode 0o700 intentionally gives only the current runner user access to the generated executable copy.
        os.fchmod(out.fileno(), 0o700)
        os.fsync(out.fileno())
        if preparation == "reload":
            os.posix_fadvise(out.fileno(), 0, 0, os.POSIX_FADV_DONTNEED)
    with target.open("rb") as copy:
        if hashlib.file_digest(copy, "sha256").digest() != expected.digest():
            raise RuntimeError("Private executable differs from the input")
    return target, expected.hexdigest()


def measure(args, client, folder, fixture, torrent, ih, digest):
    name, kind, binary = client
    expected = None
    if args.prepare_executable:
        copies = tempfile.mkdtemp(prefix="executable.", dir=folder)
        binary, expected = private_executable(binary, copies, args.prepare_executable)
        client = (name, kind, str(binary))
    phases = PhasePages()
    env = {"TNG_STORAGE_ANON_LARGE_FRAMES": "0"} if name in args.vector else {}
    if name in args.verify_chunks:
        env["TNG_STORAGE_ANON_LARGE_FRAMES"] = "auto"
    if name in args.text_reclaim:
        env["TNG_DAEMON_TEXT_RECLAIM"] = "1"
    if name in args.one_arena:
        env["MALLOC_ARENA_MAX"] = "1"
    if name in args.two_arenas:
        env["MALLOC_ARENA_MAX"] = "2"
    item = seed.start_client(client, folder, fixture, torrent, ih, 60,
                             env_overrides=env, client_cpus=args.client_cpus,
                             phase_observer=phases.observe, max_peers=8)
    proc, pid = item["process"], item["proc_pid"]
    size = args.mib * MIB
    try:
        if proc.pid != pid or Path(f"/proc/{pid}/exe").resolve() != Path(binary).resolve():
            raise RuntimeError("Measurement requires a directly launched daemon")
        if expected and item["binary_sha256"] != expected:
            raise RuntimeError("Measured daemon differs from the input")
        # Setup and completion polling both use the compatibility API.
        # Isolate the first native route from the cost of reading the file.
        qbit = name in args.qbit_recheck
        if name in args.prime_native:
            prime_native(item["api_port"], ih)
            phases.observe("listed", pid)
        results = []
        for _ in range(args.rechecks):
            result = recheck(item, ih, size, qbit=qbit)
            result["after_kib"] = sweep.memory(pid)
            results.append(result)
        if results:
            phases.observe("rechecked", pid)
            storage = sweep.storage_delta(item)
            verify_total(storage, size, args.rechecks)
        else:
            storage = {}
        register = None
        if kind == "torrentngd":
            def register(address):
                seed.add_torrent_peer(item["api_port"], ih.hex(), address)
        received = seed.leecher(item["peer_port"], ih, size, folder / "receiver", digest,
            90, lambda: dict(monotonic=time.monotonic()), rate=256 * MIB, window=32,
            request_pattern="random", request_seed=args.seed, register_peer=register)
        if not received["verified"] or received["bytes"] != size or received["sha256"] != digest:
            raise RuntimeError("Final upload failed payload verification")
        phases.observe("served", pid)
        return dict(client=name, kind=kind, binary_sha256=item["binary_sha256"],
                    executable_preparation=args.prepare_executable,
                    executable_device=Path(binary).stat().st_dev,
                    fixture_sha256=digest, verified=True, bytes=size, environment=env,
                    recheck_api=("qbit" if qbit else "native") if results else None,
                    primed_native=name in args.prime_native,
                    seed=args.seed, client_cpus=args.client_cpus, rechecks=results,
                    storage=storage, pages=phases.summary())
    finally:
        proc.terminate()
        try:
            proc.wait(8)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
        finally:
            item["log"].close()


def executable_cycle(args, client, folder, fixture, torrent, ih, digest):
    """Hold executable placement fixed, vary its page cache, isolate session state."""
    if args.prepare_executable:
        raise ValueError("Cannot combine per-run copies with an executable cycle")
    name, kind, source = client
    private = folder / "executable"
    private.mkdir()
    binary, expected = private_executable(source, private, "1m")
    identity = binary.stat()
    rows = []
    for stage in ("copied", "cold", "restart"):
        work = folder / stage
        work.mkdir()
        # Only the private copy is ever evicted. Do not hash it between
        # eviction and launch. start_client hashes after the ready snapshot.
        policy = "drop-file-pages" if stage == "cold" else "observe-file-pages"
        pages = sweep.prepare_pages(binary, policy)
        if pages["resident"] != (0 if stage == "cold" else pages["total"]):
            raise RuntimeError(f"Unexpected executable residency before {stage}: {pages}")
        row = measure(args, (name, kind, str(binary)), work, fixture, torrent, ih, digest)
        if not os.path.samestat(identity, binary.stat()):
            raise RuntimeError("Executable changed during the restart cycle")
        if row["binary_sha256"] != expected:
            raise RuntimeError("Restarted daemon differs from the input")
        row.update(executable_preparation=stage, executable_pages_before=pages,
                   executable_inode=identity.st_ino)
        rows.append(row)
    return rows


def validate(clients, vector, rechecks, two_arenas=(), verify_chunks=(), one_arena=(), text_reclaim=(),
             qbit_recheck=(), prime_native=()):
    names = {name for name, _, _ in clients}
    tng = {name for name, kind, _ in clients if kind == "torrentngd"}
    if len(names) != len(clients) or len(names) < 2 or not all(
            re.fullmatch("[a-zA-Z0-9_-]+", name) for name in names):
        raise ValueError("Use at least two unique safe client names")
    if set(vector) & set(verify_chunks):
        raise ValueError("Choose --vector or --verify-chunks for each client")
    if set(one_arena) & set(two_arenas):
        raise ValueError("Choose one arena count per client")
    controlled = set(vector) | set(two_arenas) | set(verify_chunks) | set(one_arena) | set(text_reclaim)
    if qbit_recheck and not rechecks:
        raise ValueError("--qbit-recheck requires at least one recheck")
    controlled |= set(qbit_recheck) | set(prime_native)
    if not controlled <= tng or (rechecks and names != tng):
        raise ValueError("Only TorrentNG supports memory settings and repeated rechecks")


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--client", action="append", type=seed.parse_client, required=True)
    p.add_argument("--vector", action="append", default=[], help="Disable anonymous frames for LABEL")
    p.add_argument("--verify-chunks", action="append", default=[],
                   help="Use scoped 1 MiB verification maps for LABEL")
    p.add_argument("--two-arenas", action="append", default=[],
                   help="Set MALLOC_ARENA_MAX=2 for a named TorrentNG client on glibc")
    p.add_argument("--one-arena", action="append", default=[],
                   help="Set MALLOC_ARENA_MAX=1 for a named TorrentNG client on glibc")
    p.add_argument("--text-reclaim", action="append", default=[],
                   help="Release clean executable pages once after daemon setup")
    copies = p.add_mutually_exclusive_group()
    copies.add_argument("--executable-cycle", action="store_true",
                        help="Compare copied, confirmed cold and restarted launches of one private binary")
    copies.add_argument("--prepare-executable", choices=PREPARATIONS,
                   help="Use private copies on the output volume with 4 KiB or 1 MiB writes, "
                        "or 1 MiB writes followed by cache drop and reload of each copy")
    p.add_argument("--client-cpus")
    p.add_argument("--mib", type=int, default=96)
    p.add_argument("--seed", type=int, default=192701)
    p.add_argument("--repeats", type=int, default=6)
    p.add_argument("--rechecks", type=int, default=4)
    p.add_argument("--qbit-recheck", action="append", default=[], metavar="LABEL",
                   help="request a full recheck through the qBittorrent-compatible API for this daemon")
    p.add_argument("--prime-native", action="append", default=[], metavar="LABEL",
                   help="measure a verified native torrent listing before rechecks for this daemon")
    p.add_argument("--output", type=Path, required=True)
    args = p.parse_args()
    if not (1 <= args.repeats <= 100 and 0 <= args.rechecks <= 100
            and 16 <= args.mib <= 2048 and 0 <= args.seed < 2**64):
        p.error("Invalid repeat count, recheck count, fixture size or seed")
    try:
        validate(args.client, args.vector, args.rechecks, args.two_arenas, args.verify_chunks,
                 args.one_arena, args.text_reclaim, args.qbit_recheck, args.prime_native)
    except ValueError as exc:
        p.error(str(exc))
    orders = balanced_orders(len(args.client), args.repeats, args.seed)
    with args.output.open("x") as output, tempfile.TemporaryDirectory(dir=args.output.parent) as work:
        fixture = Path(work) / "fixture"
        _, torrent, ih, digest = seed.make_fixture(fixture, args.mib * MIB, args.seed)
        for pair, order in enumerate(orders, 1):
            for position, index in enumerate(order, 1):
                print(pair, position, args.client[index][0], flush=True)
                with tempfile.TemporaryDirectory(dir=work) as directory:
                    params = (args, args.client[index], Path(directory), fixture, torrent, ih, digest)
                    rows = executable_cycle(*params) if args.executable_cycle else [measure(*params)]
                for row in rows:
                    row.update(round=pair, position=position)
                    print(json.dumps(row, sort_keys=True), file=output, flush=True)


if __name__ == "__main__":
    main()
