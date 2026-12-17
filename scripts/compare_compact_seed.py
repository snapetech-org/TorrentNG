#!/usr/bin/env python3
"""Compare a compact Linux build to its ordinary link and optionally rTorrent."""
import argparse
from importlib.util import find_spec
import json
import math
import os
from pathlib import Path
import re
import shutil
from statistics import median
import subprocess
import sys
import tempfile

from native_seed_recheck import private_executable
from run_compact_seed import check_build, require_packed, seed_profile
from seed_efficiency_tools import sha256
from seed_sweep_report import report


CASES = {"short": 14, "capped": 17, "warm": 12, "evicted": 11}
SWEEP = Path(__file__).resolve().with_name("native_seed_sweep.py")


def cpu_sets(allowed):
    cpus = sorted(allowed)
    if len(cpus) < 2:
        raise ValueError("Allow at least two CPUs for separate daemon and receiver groups")
    width = min(4, len(cpus) // 2)
    return tuple(",".join(map(str, group)) for group in (cpus[-2 * width:-width], cpus[-width:]))


def check_refill_order(rows, labels, repeats, seed):
    from native_seed_sweep import crossover_orders
    orders = crossover_orders(len(labels), repeats, seed)
    expected = [(trial, pos, labels[k]) for trial, order in enumerate(orders, 1)
                for pos, k in enumerate(order, 1)]
    if [(r["round"], r["position"], r["client"]) for r in rows] != expected:
        raise ValueError("Refill trial did not follow the balanced launch order")


def client_options(label, exe, case, tuned, turn_deadline=False, *, round_progress=False,
                   turn_round=False, window_progress=False, group_blocks=16, turn_batch=False, ramp_slow=False,
                   turn_pulse=False, socket_refill=False, receive_blocks=None, turn_cycle=False):
    kind = "rtorrent" if label == "rt" else "torrentngd"
    options = ["--client", f"{label}={kind}:{exe}"]
    turn_round = turn_round or round_progress
    window_progress = window_progress or round_progress
    if (turn_round or window_progress) and (kind != "torrentngd" or turn_deadline or not tuned):
        raise ValueError("Round and progress trials require tuned TorrentNG without a single-turn deadline")
    if receive_blocks is not None and (not tuned or kind != "torrentngd" or type(receive_blocks) is not int
                                       or receive_blocks not in (4, 8, 16)):
        raise ValueError("A receive threshold requires a tuned TorrentNG client and 4, 8 or 16 requests")
    if socket_refill and (not tuned or kind != "torrentngd"):
        raise ValueError("Socket refill requires a tuned TorrentNG client")
    if ramp_slow and (not tuned or kind != "torrentngd"):
        raise ValueError("A gradual pause requires a tuned TorrentNG client")
    if turn_cycle:
        if not tuned or kind != "torrentngd" or turn_round or turn_batch or turn_deadline or turn_pulse:
            raise ValueError("Cycle needs a tuned TorrentNG client without another timing mode")
        options.extend(["--turn-cycle", label])
    elif turn_pulse:
        if not tuned or kind != "torrentngd" or turn_round or turn_batch or turn_deadline:
            raise ValueError("Pulse needs a tuned TorrentNG client without another timing mode")
        options.extend(["--turn-pulse", label])
    elif turn_batch:
        if not tuned or kind != "torrentngd" or turn_round or turn_deadline or group_blocks != 8:
            raise ValueError("Batch trials require a tuned eight-block TorrentNG control")
        options.extend(["--turn-batch", label])
    elif turn_round:
        options.extend(["--turn-round", label])
    elif turn_deadline and kind == "torrentngd":
        options.extend(["--turn-deadline", label])
    elif kind == "torrentngd" and (tuned or label == "selective"):
        options.extend(["--next-turn", label])
    if window_progress:
        options.extend(["--window-progress", label])
    if tuned and kind == "torrentngd":
        pause = "--ramp-slow" if ramp_slow else "--confirm-slow"
        for flag in ("--one-arena", "--verify-chunks", "--hybrid-nowait", pause,
                     "--demand-prefetch"):
            options.extend([flag, label])
        if not socket_refill:
            options.extend(["--overlap-refill", label])
        options.extend(["--scatter", f"{label}={group_blocks}",
                        "--rcvlowat", f"{label}={receive_blocks or group_blocks}"])
        if case == CASES["warm"]:
            options.extend(["--text-reclaim", label])
    return options


def baseline_memory(rows, metrics, labels, max_mib, max_ratio, max_build_ratio=None, *, candidate="compact"):
    """Separate a change in the daemon's footprint from a changing reference."""
    peaks = {}
    for label in labels:
        observations = [row["peak_kib"] for row in rows if row["client"] == label]
        peaks[label] = {}
        for field in ("Pss", "Rss", "Anonymous", "Pss_File"):
            values = [entry.get(field) for entry in observations]
            if not values or any(type(v) is not int or v < 0 for v in values):
                raise ValueError(f"Missing or invalid {field} for {label}")
            peaks[label][field] = median(values) / 1024
    ratio = metrics["peak_pss_mib"]["candidate_over"]["rt"]["median_ratio"]
    failures = []
    if max_mib is not None and peaks[candidate]["Pss"] > max_mib:
        failures.append(f"median {candidate} peak PSS")
    if max_ratio is not None and ratio > max_ratio:
        failures.append("paired PSS ratio to rTorrent")
    memory = dict(median_peaks_mib=peaks, paired_pss_ratio=ratio, max_pss_mib=max_mib,
                  max_pss_ratio=max_ratio, exceeded=failures)
    if "reference" in peaks:
        build_ratio = metrics["peak_pss_mib"]["candidate_over"]["reference"]["median_ratio"]
        memory.update(paired_build_ratio=build_ratio, max_build_ratio=max_build_ratio)
        if max_build_ratio is not None and build_ratio > max_build_ratio:
            failures.append("paired PSS ratio to reference build")
    return memory


def aggregate_cpu(rows, labels):
    """Include costly rounds even if most of the paired ratios improved."""
    totals = {}
    for label in labels:
        runs = [r for r in rows if r["client"] == label]
        cpu = sum(r["cpu_ns"] for r in runs)
        size = sum(r["bytes"] for r in runs)
        if cpu <= 0 or size <= 0:
            raise ValueError(f"Missing payload CPU or bytes for {label}")
        totals[label] = cpu / 1e9 * (1 << 30) / size
    return totals


def warm_read_overruns(rows):
    """Flag heavy process I/O after warm preparation, preserving every scored row."""
    found = []
    for row in rows:
        if row["workload"].get("cache") != "warm-file-pages":
            continue
        payload = row["bytes"]
        process = row.get("process") or {}
        reads = process.get("read_bytes")
        faults = process.get("major_faults")
        if (type(payload) is not int or payload <= 0 or type(reads) is not int or reads < 0
                or type(faults) is not int or faults < 0):
            raise ValueError("Invalid process counters for an initially warm transfer")
        if reads > payload:
            found.append(dict(client=row["client"], trial=row["round"], process_read_bytes=reads,
                              verified_bytes=payload, ratio=reads / payload, major_faults=faults))
    return found


def compare(args):
    if not 1 <= args.repeats <= 100:
        raise ValueError("Use 1 to 100 rounds")
    if args.round_progress and (not args.tuned or args.turn_deadline or args.compare_wakes):
        raise ValueError("--round-progress needs --tuned and its own wake mode")
    isolate = getattr(args, "isolate_refills", None)
    baseline = getattr(args, "baseline", False)
    group_blocks = getattr(args, "group_blocks", None)
    if group_blocks is not None and not baseline:
        raise ValueError("--group-blocks requires --baseline")
    if group_blocks is None:
        group_blocks = 16
    profile, overrides = seed_profile(group_blocks)
    max_mib = getattr(args, "max_pss_mib", None)
    max_ratio = getattr(args, "max_pss_ratio", None)
    reference = getattr(args, "reference_build", None)
    storage = getattr(args, "isolate_storage", False)
    if storage and (not baseline or group_blocks != 8 or reference is not None):
        raise ValueError("--isolate-storage needs --baseline --group-blocks 8 without --reference-build")
    wake = getattr(args, "candidate_wake", None)
    if wake is not None and (reference is None or wake not in ("round", "deadline", "batch", "owner")):
        raise ValueError("--candidate-wake needs --reference-build and round, deadline, batch or owner")
    if wake == "batch" and group_blocks != 8:
        raise ValueError("--candidate-wake batch requires --group-blocks 8")
    max_build_ratio = getattr(args, "max_build_ratio", None)
    if reference is not None and not baseline:
        raise ValueError("--reference-build requires --baseline")
    if max_build_ratio is not None and reference is None:
        raise ValueError("--max-build-ratio requires --reference-build")
    if any(x is not None and (not baseline or not math.isfinite(x) or x <= 0)
           for x in (max_mib, max_ratio, max_build_ratio)):
        raise ValueError("Use positive, finite PSS limits with --baseline")
    if baseline and (not args.rtorrent or args.repeats % 4 or args.tuned or isolate
                     or args.round_progress or args.compare_wakes or args.turn_deadline):
        raise ValueError("--baseline needs --rtorrent, a multiple of four rounds and no other tuning")
    if isolate and (not args.tuned or args.workload in ("warm", "evicted") or args.repeats % 4):
        raise ValueError("--isolate-refills needs --tuned, a capped workload and a multiple of four rounds")
    paths, manifest = check_build(args.build)
    hashes = {"ordinary": manifest["ordinary_sha256"], "compact": manifest["sha256"]}
    candidate = "compact"
    profiled_labels = {"compact", "ordinary"}
    if baseline:
        require_packed(manifest)
        if storage:
            # One file for all three clients. Keep the two independent
            # experiments separate, each paired with the same control.
            labels = ["selective", "compact", "batch"]
            paths = dict.fromkeys(labels, paths["compact"])
            hashes = dict.fromkeys(labels, hashes["compact"])
            profiled_labels = set(labels)
        elif reference is None:
            paths["stock"] = paths["ordinary"]
            hashes["stock"] = hashes["ordinary"]
        else:
            old, old_manifest = check_build(reference)
            require_packed(old_manifest)
            paths["reference"] = old["compact"]
            hashes["reference"] = old_manifest["sha256"]
            profiled_labels.add("reference")
            if wake:
                # One file, two wake modes. The reference always retains
                # its original selective policy, even on older builds.
                paths = {"selective": paths["compact"], "compact": paths["compact"],
                         "reference": paths["reference"]}
                hashes = {k: hashes["compact" if k == "selective" else k] for k in paths}
                profiled_labels = set(paths)
    if isolate:
        candidate = "round"
        labels = ["base", "round", "pack"] if args.rtorrent else ["base", "round", "pack", "window"]
        paths = dict.fromkeys(labels, paths[isolate])
        hashes = dict.fromkeys(labels, hashes[isolate])
    if args.compare_wakes:
        candidate = "deadline"
        paths = dict.fromkeys(("selective", candidate), paths[args.compare_wakes])
        hashes = dict.fromkeys(paths, hashes[args.compare_wakes])
    if args.rtorrent:
        if find_spec("defusedxml") is None:
            raise ValueError("Install defusedxml==0.7.1 to run the optional rTorrent client")
        paths["rt"] = args.rtorrent.resolve(strict=True)
        hashes["rt"] = sha256(paths["rt"])
    case = CASES[args.workload]
    seed = getattr(args, "seed", None)
    if seed is None:
        seed = (1618600 if storage else 1610600) + case
    if type(seed) is not int or not 0 <= seed <= 2**64 - args.repeats:
        raise ValueError("Use an unsigned 64-bit seed with room for the requested rounds")
    client, receiver = cpu_sets(os.sched_getaffinity(0))
    out = args.output.absolute()
    # The probe interpolates these paths into TOML and rTorrent commands.
    for path in (out, out.resolve()):
        if not re.fullmatch(r"[\w./+-]+", str(path)):
            raise ValueError("Choose a simple output path without spaces or configuration syntax")
    out.mkdir(mode=0o700, parents=True, exist_ok=False)
    raw = out / "raw.jsonl"
    cmd = ["taskset", "-c", receiver, sys.executable, str(SWEEP), "--output", str(raw),
           "--client-cpus", client, "--case", str(case), "--repeats", str(args.repeats),
           "--seed", str(seed), "--os-counters", "--thread-costs",
           "--request-timings", "--vary-requests"]
    if args.cpu_steal:
        cmd.append("--cpu-steal")
    if isolate or baseline:
        cmd.append("--balanced-pairs")
    if args.device_counters:
        cmd.append("--device-counters")
    if case in (CASES["warm"], CASES["evicted"]):
        cmd.extend(["--read-checkpoint-mib", "4"])
    expected_env = {k: overrides.copy() if k in profiled_labels else {} for k in paths}
    if storage:
        expected_env["compact"]["TNG_STORAGE_PEER_READ_NOWAIT"] = "hybrid-ramp"
        expected_env["batch"]["TNG_UPLOAD_TURN_WAKE"] = "batch"
    if wake == "owner":
        expected_env["compact"]["TNG_UPLOAD_PEER_OWNER"] = "1"
    elif wake:
        expected_env["compact"]["TNG_UPLOAD_TURN_WAKE"] = wake
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        prepared = {}
        for label, source in paths.items():
            slot = "shared" if (isolate or storage) and label != "rt" else label
            if wake and label == "selective":
                slot = "compact"
            if baseline and label == "stock":
                # Both ordinary treatments should see the same executable
                # page cache. Only one process runs at a time.
                slot = "ordinary"
            if slot not in prepared:
                folder = Path(tmp) / slot
                folder.mkdir()
                prepared[slot] = private_executable(source, folder, "4k")
            exe, digest = prepared[slot]
            if digest != hashes[label]:
                raise ValueError(f"{label} changed while preparing the run")
            deadline = args.turn_deadline or label == "deadline" or (label == "compact" and wake == "deadline")
            tuned = args.tuned or (baseline and label in profiled_labels)
            cmd.extend(client_options(label, exe, case, tuned, deadline,
                                      round_progress=args.round_progress and label != "rt",
                                      ramp_slow=storage and label == "compact",
                                      turn_batch=label == "batch" or (label == "compact" and wake == "batch"),
                                      turn_round=label in ("round", "pack") or (label == "compact" and wake == "round"),
                                      window_progress=label in ("window", "pack"), group_blocks=group_blocks))
            if wake == "owner" and label == "compact":
                cmd.extend(["--peer-owner", label])
            if baseline and tuned and case != CASES["warm"]:
                cmd.extend(["--text-reclaim", label])
        subprocess.run(cmd, check=True)
        if (isolate or baseline) and any(sha256(exe) != digest for exe, digest in prepared.values()):
            raise ValueError("Executable changed during the comparison")

    rows = [json.loads(line) for line in raw.read_text().splitlines()]
    for row in rows:
        if row["client"] not in hashes or hashes[row["client"]] != row["binary_sha256"]:
            raise ValueError("Sweep used an unexpected executable")
        native = row["client"] != "rt"
        combined = native and args.round_progress
        candidate_wake = wake if row["client"] == "compact" else None
        if storage and row["client"] == "batch":
            candidate_wake = "batch"
        if row.get("ramp_slow", False) is not (storage and row["client"] == "compact"):
            raise ValueError("Unexpected storage pause policy in compact comparison")
        deadline = native and (args.turn_deadline or row["client"] == "deadline" or candidate_wake == "deadline")
        profiled = baseline and row["client"] in profiled_labels
        if baseline and (row.get("runtime_overrides") != expected_env[row["client"]]
                         or row.get("native_api") or row.get("peer_cache_mib") is not None):
            raise ValueError("Sweep departed from the requested runtime profile")
        selective = native and (profiled or args.tuned or deadline or row["client"] == "selective")
        shared = combined or row["client"] in ("round", "pack") or candidate_wake == "round"
        if (row.get("turn_round", False) is not shared
                or row.get("turn_batch", False) is not (candidate_wake == "batch")
                or row.get("turn_pulse", False) is not False
                or row.get("peer_owner", False) is not (candidate_wake == "owner")
                or row.get("window_progress", False) is not (combined or row["client"] in ("window", "pack"))
                or row.get("turn_deadline", False) is not deadline or row.get("next_turn", False) is not selective):
            raise ValueError("Unexpected wake mode or progress policy in compact comparison")
    if any(row.get("seed") != seed or not row.get("vary_requests")
           or row.get("request_seed") != seed + row["round"] - 1 for row in rows):
        raise ValueError("Sweep changed the fixture or request seed")
    if isolate or baseline:
        check_refill_order(rows, list(paths), args.repeats, seed + case)
    result = report(rows, candidate, list(paths), args.repeats, [case])
    result.update(build=manifest, hashes=hashes, seed=seed, client_cpus=client, receiver_cpus=receiver,
                  workload=args.workload, tuned=args.tuned or baseline, turn_deadline=args.turn_deadline,
                  compare_wakes=args.compare_wakes, round_progress=args.round_progress, isolate_refills=isolate,
                  device_counters=args.device_counters,
                  cpu_steal=args.cpu_steal)
    if baseline:
        result.update(profile=profile, runtime_overrides=expected_env["compact"],
                      profiles={label: profile if label in profiled_labels else "stock" for label in paths})
        result["memory"] = baseline_memory(rows, result["cases"][case], paths, max_mib, max_ratio, max_build_ratio)
        result["aggregate_cpu_s_gib"] = aggregate_cpu(rows, paths)
        print("Aggregate CPU-s/GiB  " + "  ".join(f"{k} {v:.3f}" for k, v in result["aggregate_cpu_s_gib"].items()))
        if storage:
            result.update(isolate_storage=True, runtime_by_client=expected_env)
            result["profiles"].update(compact=f"{profile}+ramp", batch=f"{profile}+batch")
            result["profile"] = result["profiles"]["compact"]
            print("One packed file. Selective uses confirmation, compact uses gradual pauses, batch funds followers.")
        elif reference is not None:
            result["reference_build"] = old_manifest
            if wake:
                result.update(candidate_wake=wake, runtime_by_client=expected_env)
                result["profiles"]["compact"] = f"{profile}+{wake}"
                result["profile"] = result["profiles"]["compact"]
                print(f"{profile} on both packed builds. Only compact uses {wake}.")
            else:
                print(f"{profile} is active on both packed builds and the ordinary executable.")
        else:
            print(f"{profile} uses the packed executable. Ordinary uses the same options. Stock is untuned.")
    result["warm_read_overruns"] = warm_read_overruns(rows)
    for item in result["warm_read_overruns"]:
        print(f"Storage warning for {item['client']} in round {item['trial']}. The file started warm. "
              f"Process storage reads reached {item['ratio']:.2f} times the verified bytes. "
              "Kept this run in all totals.", file=sys.stderr)
    summary = out / "results.json"
    summary.write_text(json.dumps(result, indent=2, allow_nan=False) + "\n")
    for metric, values in result["cases"][case].items():
        medians = "  ".join(f"{k} {v:.3f}" for k, v in values["medians"].items())
        changes = "  ".join(f"vs {k} {v['median_ratio'] - 1:+.1%}"
                            for k, v in values["candidate_over"].items())
        print(f"{metric:20}  {medians}  {candidate} {changes}")
    print(f"Verified {len(rows)} transfers. Saved {summary}")
    if baseline and result["memory"]["exceeded"]:
        raise ValueError("Exceeded " + " and ".join(result["memory"]["exceeded"]))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("build", type=Path, help="output of build_compact_seed.py")
    parser.add_argument("--output", type=Path, required=True, help="new directory on executable storage")
    parser.add_argument("--rtorrent", type=Path, help="path to a local rTorrent executable")
    parser.add_argument("--workload", choices=CASES, default="short")
    parser.add_argument("--seed", type=int, help="choose a new fixture, request order and balanced launch order")
    parser.add_argument("--repeats", type=int, help="default 4 for --baseline, 6 otherwise")
    wake = parser.add_mutually_exclusive_group()
    wake.add_argument("--baseline", action="store_true",
                      help="compare the packed seed profile, tuned ordinary, stock ordinary and rTorrent")
    wake.add_argument("--isolate-refills", choices=("compact", "ordinary"),
                      help="run selective, shared and combined policies on one tuned executable plus "
                           "either rTorrent or progress alone, in blocks of four rounds")
    wake.add_argument("--compare-wakes", choices=("compact", "ordinary"),
                      help="compare selective and deadline wakeups on one link")
    wake.add_argument("--turn-deadline", action="store_true",
                      help="try passing the refill deadline to the next eligible TorrentNG peer")
    wake.add_argument("--round-progress", action="store_true",
                      help="try shared refills and windowed progress on both tuned TorrentNG executables")
    parser.add_argument("--tuned", action="store_true", help="apply experimental options to both links")
    parser.add_argument("--group-blocks", type=int, choices=(8, 16), help="storage and receive group size for --baseline")
    parser.add_argument("--isolate-storage", action="store_true",
                        help="with --baseline --group-blocks 8, run selective, gradual pauses and "
                             "batch wakeups on the same packed file alongside rTorrent")
    parser.add_argument("--reference-build", type=Path,
                        help="replace the stock arm with a saved packed build on the same --baseline profile")
    parser.add_argument("--candidate-wake", choices=("round", "deadline", "batch", "owner"),
                        help="with --baseline and --reference-build, replace ordinary with a selective "
                             "control on the same packed file and change only compact's wake mode")
    parser.add_argument("--max-build-ratio", type=float,
                        help="upper limit for median paired compact/reference PSS with --reference-build")
    parser.add_argument("--max-pss-mib", type=float, help="upper limit for median compact peak PSS with --baseline")
    parser.add_argument("--max-pss-ratio", type=float,
                        help="upper limit for median paired compact/rTorrent PSS with --baseline")
    parser.add_argument("--cpu-steal", action="store_true",
                        help="record VM steal ticks on the daemon CPUs in each raw record")
    parser.add_argument("--device-counters", action="store_true", help="require a matching /proc/diskstats entry")
    args = parser.parse_args()
    if args.repeats is None:
        args.repeats = 4 if args.baseline else 6
    if sys.platform != "linux" or not shutil.which("taskset"):
        parser.error("Linux and taskset are required")
    try:
        compare(args)
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
