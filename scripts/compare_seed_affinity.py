#!/usr/bin/env python3
"""Compare an eight-block Linux seed and rTorrent under matched CPU placement."""
import argparse
import json
import os
from pathlib import Path
from statistics import median
import subprocess
import sys
import tempfile

from compare_compact_seed import CASES, SWEEP, aggregate_cpu, client_options, cpu_sets
from compare_seed_memory import check_row, layout
from native_seed_recheck import private_executable
from native_seed_sweep import run_order
from seed_efficiency_tools import sha256
from seed_sweep_report import report


LABELS = ("collect", "rt")


def schedule(pool, seed):
    """Cross placement and launch order. Each treatment sees each position once."""
    cpus = pool.split(",")
    if len(set(cpus)) != 4 or any(not cpu.isdecimal() or str(int(cpu)) != cpu for cpu in cpus):
        raise ValueError("Expected four distinct client CPUs")
    if not 0 <= seed <= 2**64 - 4:
        raise ValueError("Leave room for four unsigned fixture seeds")
    for i, cpu in enumerate(cpus):
        placements = [("pool", pool), ("single", cpu)]
        if i in (1, 2):
            placements.reverse()
        for name, mask in placements:
            yield i + 1, name, mask, seed + i, LABELS[::-1] if i % 2 else LABELS


def check_pair(rows, case, order, mask, seed, digests):
    if [(r["round"], r["position"], r["client"]) for r in rows] != [
            (1, i, label) for i, label in enumerate(order, 1)]:
        raise ValueError("Wrong placement trial order")
    for row in rows:
        check_row(row, digests[row["client"]], seed)
        if (row["client_cpus"] != mask or set(row["cpu_steal"]["ticks_by_cpu"]) != set(mask.split(","))
                or row["case"] != case or row["pages_before"]["resident"] != row["pages_before"]["total"]):
            raise ValueError("Unexpected CPU mask or fixture")
    # Each pair has one fixture and one mask. Keep mask changes outside
    # the ordinary sweep report, which requires fixed conditions.
    report(rows, "collect", list(LABELS), 1, [case])


def compare(opts):
    pool, receiver = cpu_sets(os.sched_getaffinity(0))
    trials = list(schedule(pool, opts.seed))
    case = CASES[opts.workload]
    exe, digest, _ = layout(opts.build, True)
    sources = {"collect": exe, "rt": opts.rtorrent.resolve(strict=True)}
    digests = {"collect": digest, "rt": sha256(sources["rt"])}
    root = opts.output.resolve()
    root.mkdir(mode=0o700, parents=True, exist_ok=False)
    measures = {"pool": [], "single": []}
    fixtures = {}
    with tempfile.TemporaryDirectory(dir=root) as scratch, (root / "raw.jsonl").open("x") as raw:
        args = {}
        copies = {}
        for label, source in sources.items():
            folder = Path(scratch) / label
            folder.mkdir()
            path, copied = private_executable(source, folder, "4k")
            if copied != digests[label]:
                raise ValueError("Changed executable before run")
            copies[label] = path
            tuned = label == "collect"
            args[label] = client_options(label, path, case, tuned, group_blocks=8,
                                         turn_pulse=tuned, socket_refill=tuned)
        args["collect"] += ["--tcache-count", "collect=1", "--text-reclaim", "collect"]
        for block, name, mask, seed, order in trials:
            result = Path(scratch) / f"{name}-{block}.jsonl"
            cmd = ["taskset", "-c", receiver, sys.executable, str(SWEEP), "--case", str(case),
                   "--output", str(result), "--client-cpus", mask, "--seed", str(seed), "--repeats", "1",
                   "--os-counters", "--thread-costs", "--request-timings", "--cpu-steal",
                   "--vary-requests"]
            if opts.device_counters:
                cmd.append("--device-counters")
            # The sweep permutes the client arguments. Invert its two-client
            # shuffle to enforce the planned order, then verify the actual rows.
            for _, _, _, index, _ in run_order([case], 2, 1, seed):
                cmd.extend(args[order[index]])
            subprocess.run(cmd, check=True)
            rows = [json.loads(s) for s in result.read_text().splitlines()]
            check_pair(rows, case, order, mask, seed, digests)
            for row in rows:
                identity = row["fixture_sha256"], row["workload"], row["request_seed"], row["bytes"]
                if fixtures.setdefault(block, identity) != identity:
                    raise ValueError("Unmatched placement fixtures")
                row.update(placement=name, block=block)
                print(json.dumps(row, sort_keys=True), file=raw, flush=True)
            measures[name].extend(rows)
        if any(sha256(path) != digests[label] for label, path in copies.items()):
            raise ValueError("Changed executable during run")

    summary = {}
    for name, rows in measures.items():
        cost = aggregate_cpu(rows, LABELS)
        summary[name] = {}
        for label in LABELS:
            trial = [r for r in rows if r["client"] == label]
            summary[name][label] = dict(cpu_s_gib=cost[label],
                mib_s=median(r["mib_s"] for r in trial),
                peak_pss_mib=median(r["peak_kib"]["Pss"] for r in trial) / 1024,
                worst_peer_p99_ms=median(max(t["p99_ms"] for t in r["request_timings"]) for r in trial))
    (root / "results.json").write_text(json.dumps(dict(summary=summary, sha256=digests, client_pool=pool,
        receiver=receiver, seed=opts.seed, case=case), indent=2, allow_nan=False) + "\n")
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("build", type=Path)
    parser.add_argument("--rtorrent", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--seed", type=int, default=1735014)
    parser.add_argument("--workload", choices=("short", "capped"), default="short")
    parser.add_argument("--device-counters", action="store_true")
    opts = parser.parse_args()
    if sys.platform != "linux":
        parser.error("This test requires Linux")
    try:
        print(json.dumps(compare(opts), indent=2))
    except (OSError, KeyError, ValueError, subprocess.CalledProcessError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
