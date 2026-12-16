#!/usr/bin/env python3
"""Cross upload scheduling policies on two copies of the same Linux executable."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
from statistics import median
import subprocess
import sys
import tempfile

from seed_sweep_report import report

# With this case and seed the sweep rotates a_next, b_hint, a_hint,
# b_next. Each file sees both orders twice. Each label visits every slot.
CASE = 17
SEED = 1612817
WORKLOAD = dict(cache="warm-file-pages", mib=64, mib_per_second=64, pattern="random",
                peers=4, upload_limit=16777216, window=32)
LABELS = ["a_hint", "b_next", "b_hint", "a_next"]


def summarize(rows, digest):
    report(rows, LABELS[0], LABELS, 4, [CASE])
    by_round = {i: {} for i in range(1, 5)}
    for row in rows:
        label = row["client"]
        if (row["workload"] != WORKLOAD or row["binary_sha256"] != digest or row["kind"] != "torrentngd"
                or row.get("next_turn") is not True
                or row.get("turn_deadline") is not label.endswith("_hint")
                or row["seed"] != SEED or not row.get("vary_requests")):
            raise ValueError("Crossover workload, binary, policy or seed mismatch")
        if (any(row.get(k) for k in ("shared", "paced", "fair", "wide", "drain", "refill_wait",
                                     "text_reclaim", "trim_startup", "lazy_qbit", "native_api",
                                     "retained", "handoff", "vector"))
                or row.get("peer_cache_mib") is not None or row.get("tcache_count") is not None
                or not all(row.get(k) is True for k in ("one_arena", "verify_chunks", "hybrid_nowait",
                                                        "confirm_slow", "demand_prefetch", "overlap_refill"))
                or row.get("rcvlowat") != 16 or row.get("scatter") != 16):
            raise ValueError("Crossover requires identical tuning")
        by_round[row["round"]][label] = row
    for label in LABELS:
        if sorted(r[label]["position"] for r in by_round.values()) != [1, 2, 3, 4]:
            raise ValueError("Unbalanced launch positions")
    trials = []
    for trial, group in by_round.items():
        for slot in ("a", "b"):
            if abs(group[slot + "_next"]["position"] - group[slot + "_hint"]["position"]) != 2:
                raise ValueError("Unbalanced within-copy order")
        cpu = {k: v["cpu_s_gib"] for k, v in group.items()}
        trials.append(dict(trial=trial, **cpu,
            a_ratio=cpu["a_hint"] / cpu["a_next"], b_ratio=cpu["b_hint"] / cpu["b_next"],
            cpu_ratio=(cpu["a_hint"] + cpu["b_hint"]) / (cpu["a_next"] + cpu["b_next"]),
            throughput_ratio=sum(group[k]["payload_s"] for k in ("a_next", "b_next")) /
                             sum(group[k]["payload_s"] for k in ("a_hint", "b_hint"))))
    return dict(trials=trials, wins=sum(r["cpu_ratio"] < 1 for r in trials),
                median_cpu_ratio=median(r["cpu_ratio"] for r in trials),
                median_throughput_ratio=median(r["throughput_ratio"] for r in trials))


def run(binary, output, device_counters):
    from compare_compact_seed import SWEEP, client_options, cpu_sets
    from native_seed_recheck import private_executable
    from seed_efficiency_tools import sha256

    client, receiver = cpu_sets(os.sched_getaffinity(0))
    for path in (output.absolute(), output.resolve()):
        if not re.fullmatch(r"[\w./+-]+", str(path)):
            raise ValueError("Choose a simple output path without spaces or configuration syntax")
    digest = sha256(binary)
    output.mkdir(mode=0o700, parents=True, exist_ok=False)
    raw = output / "raw.jsonl"
    cmd = ["taskset", "-c", receiver, sys.executable, str(SWEEP), "--output", str(raw),
           "--client-cpus", client, "--case", str(CASE), "--repeats", "4", "--seed", str(SEED),
           "--os-counters", "--thread-costs", "--vary-requests", "--request-timings", "--cpu-steal"]
    if device_counters:
        cmd.append("--device-counters")
    with tempfile.TemporaryDirectory(dir=output) as tmp:
        sources = {}
        for slot in ("a", "b"):
            folder = Path(tmp) / slot
            folder.mkdir()
            exe, observed = private_executable(binary, folder, "4k")
            if observed != digest:
                raise ValueError("Daemon changed while preparing copies")
            sources[slot] = exe
        if sources["a"].samefile(sources["b"]):
            raise ValueError("Expected distinct executable files")
        for label in LABELS:
            cmd.extend(client_options(label, sources[label[0]], CASE, True, label.endswith("_hint")))
        subprocess.run(cmd, check=True)
        if any(sha256(exe) != digest for exe in sources.values()):
            raise ValueError("Daemon changed during crossover")
    results = summarize([json.loads(line) for line in raw.read_text().splitlines()], digest)
    results.update(binary_sha256=digest, client_cpus=client, receiver_cpus=receiver)
    (output / "results.json").write_text(json.dumps(results, indent=2, allow_nan=False) + "\n")
    print(f"Deadline vs selective CPU {results['median_cpu_ratio']-1:+.1%}, "
          f"throughput {results['median_throughput_ratio']-1:+.1%}, "
          f"lower CPU in {results['wins']}/4 rounds")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("daemon", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--device-counters", action="store_true")
    args = parser.parse_args()
    if sys.platform != "linux" or not shutil.which("taskset"):
        parser.error("Linux and taskset are required")
    try:
        run(args.daemon.resolve(strict=True), args.output.absolute(), args.device_counters)
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as exc:
        parser.error(str(exc))
