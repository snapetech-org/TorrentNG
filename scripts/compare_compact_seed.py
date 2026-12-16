#!/usr/bin/env python3
"""Compare a compact Linux build to its ordinary link and optionally rTorrent."""
import argparse
from importlib.util import find_spec
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

from native_seed_recheck import private_executable
from seed_efficiency_tools import sha256
from seed_sweep_report import report


CASES = {"short": 14, "capped": 17, "warm": 12}
SWEEP = Path(__file__).resolve().with_name("native_seed_sweep.py")


def cpu_sets(allowed):
    cpus = sorted(allowed)
    if len(cpus) < 2:
        raise ValueError("Allow at least two CPUs for separate daemon and receiver groups")
    width = min(4, len(cpus) // 2)
    return tuple(",".join(map(str, group)) for group in (cpus[-2 * width:-width], cpus[-width:]))


def check_build(folder):
    manifest = json.loads((folder / "manifest.json").read_text())
    if manifest.get("format") != "torrentng-compact-seed-v1":
        raise ValueError("Expected a compact seed build manifest")
    paths = {"ordinary": folder / "ordinary", "compact": folder / "torrentngd"}
    for label, binary in paths.items():
        key = "sha256" if label == "compact" else "ordinary_sha256"
        if binary.is_symlink() or sha256(binary) != manifest.get(key):
            raise ValueError(f"{label} executable does not match the build")
    return paths, manifest


def client_options(label, exe, case, tuned, turn_deadline=False, *, round_progress=False):
    kind = "rtorrent" if label == "rt" else "torrentngd"
    options = ["--client", f"{label}={kind}:{exe}"]
    if round_progress:
        if kind != "torrentngd" or turn_deadline or not tuned:
            raise ValueError("Round and progress trials require tuned TorrentNG without a single-turn deadline")
        options.extend(["--turn-round", label, "--window-progress", label])
    elif turn_deadline and kind == "torrentngd":
        options.extend(["--turn-deadline", label])
    elif kind == "torrentngd" and (tuned or label == "selective"):
        options.extend(["--next-turn", label])
    if tuned and kind == "torrentngd":
        for flag in ("--one-arena", "--verify-chunks", "--hybrid-nowait", "--confirm-slow",
                     "--demand-prefetch", "--overlap-refill"):
            options.extend([flag, label])
        options.extend(["--scatter", f"{label}=16", "--rcvlowat", f"{label}=16"])
        if case == CASES["warm"]:
            options.extend(["--text-reclaim", label])
    return options


def compare(args):
    if not 1 <= args.repeats <= 100:
        raise ValueError("Use 1 to 100 rounds")
    if args.round_progress and (not args.tuned or args.turn_deadline or args.compare_wakes):
        raise ValueError("--round-progress needs --tuned and its own wake mode")
    paths, manifest = check_build(args.build)
    hashes = {"ordinary": manifest["ordinary_sha256"], "compact": manifest["sha256"]}
    candidate = "compact"
    if args.compare_wakes:
        candidate = "deadline"
        paths = dict.fromkeys(("selective", candidate), paths[args.compare_wakes])
        hashes = dict.fromkeys(paths, hashes[args.compare_wakes])
    if args.rtorrent:
        if find_spec("defusedxml") is None:
            raise ValueError("Install defusedxml==0.7.1 to run the optional rTorrent client")
        paths["rt"] = args.rtorrent.resolve(strict=True)
        hashes["rt"] = sha256(paths["rt"])
    client, receiver = cpu_sets(os.sched_getaffinity(0))
    case = CASES[args.workload]
    out = args.output.absolute()
    # The probe interpolates these paths into TOML and rTorrent commands.
    for path in (out, out.resolve()):
        if not re.fullmatch(r"[\w./+-]+", str(path)):
            raise ValueError("Choose a simple output path without spaces or configuration syntax")
    out.mkdir(mode=0o700, parents=True, exist_ok=False)
    raw = out / "raw.jsonl"
    cmd = ["taskset", "-c", receiver, sys.executable, str(SWEEP), "--output", str(raw),
           "--client-cpus", client, "--case", str(case), "--repeats", str(args.repeats),
           "--seed", str(1610600 + case), "--os-counters", "--thread-costs",
           "--request-timings", "--vary-requests"]
    if args.cpu_steal:
        cmd.append("--cpu-steal")
    if args.device_counters:
        cmd.append("--device-counters")
    if case == CASES["warm"]:
        cmd.extend(["--read-checkpoint-mib", "4"])
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        for label, source in paths.items():
            folder = Path(tmp) / label
            folder.mkdir()
            exe, digest = private_executable(source, folder, "4k")
            if digest != hashes[label]:
                raise ValueError(f"{label} changed while preparing the run")
            deadline = args.turn_deadline or label == "deadline"
            cmd.extend(client_options(label, exe, case, args.tuned, deadline,
                                      round_progress=args.round_progress and label != "rt"))
        subprocess.run(cmd, check=True)

    rows = [json.loads(line) for line in raw.read_text().splitlines()]
    for row in rows:
        if row["client"] not in hashes or hashes[row["client"]] != row["binary_sha256"]:
            raise ValueError("Sweep used an unexpected executable")
        native = row["client"] != "rt"
        combined = native and args.round_progress
        deadline = native and (args.turn_deadline or row["client"] == "deadline")
        selective = native and (args.tuned or deadline or row["client"] == "selective")
        if (row.get("turn_round", False) is not combined or row.get("window_progress", False) is not combined
                or row.get("turn_deadline", False) is not deadline or row.get("next_turn", False) is not selective):
            raise ValueError("Unexpected wake mode or progress policy in compact comparison")
    result = report(rows, candidate, list(paths), args.repeats, [case])
    result.update(build=manifest, hashes=hashes, client_cpus=client, receiver_cpus=receiver,
                  workload=args.workload, tuned=args.tuned, turn_deadline=args.turn_deadline,
                  compare_wakes=args.compare_wakes, round_progress=args.round_progress,
                  device_counters=args.device_counters,
                  cpu_steal=args.cpu_steal)
    summary = out / "results.json"
    summary.write_text(json.dumps(result, indent=2, allow_nan=False) + "\n")
    for metric, values in result["cases"][case].items():
        medians = "  ".join(f"{k} {v:.3f}" for k, v in values["medians"].items())
        changes = "  ".join(f"vs {k} {v['median_ratio'] - 1:+.1%}"
                            for k, v in values["candidate_over"].items())
        print(f"{metric:20}  {medians}  {candidate} {changes}")
    print(f"Verified {len(rows)} transfers. Saved {summary}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("build", type=Path, help="output of build_compact_seed.py")
    parser.add_argument("--output", type=Path, required=True, help="new directory on executable storage")
    parser.add_argument("--rtorrent", type=Path, help="path to a local rTorrent executable")
    parser.add_argument("--workload", choices=CASES, default="short")
    parser.add_argument("--repeats", type=int, default=6)
    wake = parser.add_mutually_exclusive_group()
    wake.add_argument("--compare-wakes", choices=("compact", "ordinary"),
                      help="compare selective and deadline wakeups on one link")
    wake.add_argument("--turn-deadline", action="store_true",
                      help="try passing the refill deadline to the next eligible TorrentNG peer")
    wake.add_argument("--round-progress", action="store_true",
                      help="try shared refills and windowed progress on both tuned TorrentNG executables")
    parser.add_argument("--tuned", action="store_true", help="apply experimental options to both links")
    parser.add_argument("--cpu-steal", action="store_true",
                        help="record VM steal ticks on the daemon CPUs in each raw record")
    parser.add_argument("--device-counters", action="store_true", help="require a matching /proc/diskstats entry")
    args = parser.parse_args()
    if sys.platform != "linux" or not shutil.which("taskset"):
        parser.error("Linux and taskset are required")
    try:
        compare(args)
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
