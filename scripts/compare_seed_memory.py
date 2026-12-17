#!/usr/bin/env python3
"""Separate code layout, glibc thread caching and peer scheduling on Linux."""
import argparse
import csv
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from compare_compact_seed import (CASES, SWEEP, aggregate_cpu, baseline_memory, check_refill_order,
                                  client_options, cpu_sets, warm_read_overruns)
from native_seed_function_order import layout_workloads
from native_seed_recheck import private_executable
from run_compact_seed import check_build, require_packed, seed_profile
from seed_efficiency_tools import sha256
from seed_sweep_report import report


ROUNDS = 4
READY = {"ready-screen": 1710000, "ready-write": 1711000, "ready-turn": 1712000,
         "ready-reclaim": 1716000, "ready-image": 1718000, "ready-combined": 1719000,
         "ready-pulse": 1722000, "ready-collect": 1725000, "ready-gather": 1732000,
         "ready-split": 1736000, "ready-pair": 1741000, "ready-widths": 1743000,
         "ready-bounded": 1746000, "ready-cycle": 1763000, "ready-credit": 1768000,
         "ready-cycle-grid": 1770000, "ready-timing": 1779000, "ready-pair-grid": 1780000,
         "ready-pair-timing": 1781000, "ready-progress": 1725000}
PEAK_TARGETS = {"warm": 9.86, "capped": 10.64}
SEEDS = {"layout": 1628000, "cache": 1629000, "confirmation": 1630000, "refill-grid": 1723000, **READY}
OWNER = {"owner", "trained", "small"}
PAIR_GRID = ("pair", "pair_cycle", "pair_credit", "pair_combined")
PAIRED = {*PAIR_GRID, "bounded"}
WIDE = {*PAIRED, "split"}
SOCKET = {*WIDE, "progress", "collect", "previous", "gather", "cycle", "credit", "combined_credit"}
CYCLE = {"pair_cycle", "pair_combined", "cycle", "combined_credit"}
CREDIT = {"pair_credit", "pair_combined", "credit", "combined_credit"}
PULSE = {"pulse", "both", *SOCKET} - CYCLE
RAMP = {"ramp", "both"}
SMALL = {"small", "lean", "control", "write", "turn", "reference", "reclaim", "image", "combined", *PULSE, *RAMP, *CYCLE}


def treatments(mode, workload):
    """Values identify executable copies. Reuse the same inode for runtime changes."""
    if mode == "ready-progress":
        # Keep collect and rTorrent in their archived launch positions.
        return {"progress": "build", "pulse": "build", "collect": "build", "rt": "rt"}
    if mode == "refill-grid":
        return dict.fromkeys(("control", "pulse", "ramp", "both"), "build")
    if mode == "ready-pair-timing":
        return {"pair": "build", "pair_credit": "build", "pair_combined": "build", "rt": "rt"}
    if mode == "ready-pair-grid":
        return dict.fromkeys(PAIR_GRID, "build")
    if mode == "ready-cycle-grid":
        return dict.fromkeys(("collect", "cycle", "credit", "combined_credit"), "build")
    if mode == "ready-timing":
        return {"collect": "build", "cycle": "build", "combined_credit": "build", "rt": "rt"}
    if mode == "ready-bounded":
        return {"collect": "build", "pair": "build", "bounded": "build", "rt": "rt"}
    if mode == "ready-widths":
        return {"collect": "build", "split": "build", "pair": "build", "rt": "rt"}
    if mode == "ready-pair":
        return {"split": "build", "pair": "build", "previous": "reference", "rt": "rt"}
    if mode in ("ready-gather", "ready-split", "ready-cycle", "ready-credit"):
        candidate = mode.removeprefix("ready-")
        return {"collect": "build", candidate: "build", "previous": "reference", "rt": "rt"}
    if mode == "ready-collect":
        return {"control": "build", "pulse": "build", "collect": "build", "rt": "rt"}
    if mode == "ready-screen":
        return {"control": "build", "write": "build", "turn": "build", "rt": "rt"}
    if mode == "ready-combined":
        return {"image": "build", "combined": "build", "reference": "reference", "rt": "rt"}
    if mode in READY:
        candidate = mode.removeprefix("ready-")
        return {"control": "build", candidate: "build", "reference": "reference", "rt": "rt"}
    if mode == "cache":
        return {"selective": "build", "lean": "build"}
    if mode == "confirmation":
        extra = {"small": "trained"} if workload == "capped" else {"original": "build"}
        return {"selective": "trained", "lean": "trained", **extra, "rt": "rt"}
    if mode == "layout":
        return {"owner": "build", "trained": "trained", "small": "trained", "rt": "rt"}
    raise ValueError("Unknown comparison")


def layout(folder, owner):
    paths, manifest = check_build(folder)
    require_packed(manifest)
    record = json.loads((folder / "comparison.json").read_text())
    profile = json.loads((folder / "function-order.txt.manifest.json").read_text())
    order = sha256(folder / "function-order.txt")
    if (profile["format"] != "torrentng-exact-layout-v1"
            or record["format"] != "torrentng-layout-comparison-v1"
            or manifest.get("train_peer_owner", False) is not owner
            or manifest["ordinary_sha256"] != record["ordinary_sha256"]
            or manifest["sha256"] != record["ordered-relr_sha256"]
            or profile["input_binary_sha256"] != record["required_planner_sha256"]
            or order != profile["order_sha256"] or order != record["planner_order_sha256"]
            or order != record["selected_sha256"]):
        raise ValueError("Inconsistent compact layout provenance")
    # Normalize only the treatment. Compare the remaining training recipes exactly.
    capped = 0
    for entry in profile["training"]:
        eligible = entry["peers"] > 1 and entry.get("upload_limit", 0) > 0
        capped += int(eligible)
        env = entry.setdefault("environment", {})
        if owner and eligible:
            if env.pop("TNG_UPLOAD_PEER_OWNER", None) != "1":
                raise ValueError("Missing peer owner training")
        elif "TNG_UPLOAD_PEER_OWNER" in env:
            raise ValueError("Unexpected peer owner training")
    if not capped:
        raise ValueError("Missing capped multi-peer training")
    identity = {field: manifest[field] for field in ("workspace_digest", "ordinary_sha256", "rustc")}
    identity.update(planner=profile["input_binary_sha256"], training=profile["training"],
                    parts=[part["symbols_sha256"] for part in profile["partitions"]])
    return paths["compact"], manifest["sha256"], identity


def inputs(build, trained, rtorrent, mode, reference=None, *, ordinary=False):
    if mode in ("ready-pair-grid", "ready-pair-timing"):
        timing = mode == "ready-pair-timing"
        if trained or reference or bool(rtorrent) != timing:
            raise ValueError("Only ready-pair-timing requires --rtorrent. Neither mode takes another build")
        files = {}
        if timing:
            files["rt"] = (rtorrent.resolve(strict=True), sha256(rtorrent))
        if not ordinary:
            current, digest, _ = layout(build, True)
            return dict(files, build=(current, digest))
        binary = build.resolve(strict=True)
        if not binary.is_file() or not os.access(binary, os.X_OK):
            raise ValueError("Expected an executable daemon")
        return dict(files, build=(binary, sha256(binary)))
    if ordinary:
        raise ValueError("--ordinary requires ready-pair-grid or ready-pair-timing")
    if mode in ("refill-grid", "ready-cycle-grid"):
        if trained or rtorrent or reference:
            raise ValueError("The refill grid needs only one owner-trained compact build")
        current, digest, _ = layout(build, True)
        return {"build": (current, digest)}
    if mode in READY:
        confirm = mode not in ("ready-screen", "ready-collect", "ready-widths", "ready-bounded", "ready-timing", "ready-progress")
        if trained or not rtorrent or bool(reference) != confirm:
            raise ValueError("Ready trials need --rtorrent and only confirmations take --reference")
        current, digest, identity = layout(build, True)
        files = {"build": (current, digest), "rt": (rtorrent.resolve(strict=True), sha256(rtorrent))}
        if confirm:
            previous, prior, other = layout(reference, True)
            if (digest == prior or identity["rustc"] != other["rustc"]
                    or identity["training"] != other["training"]
                    or len(identity["parts"]) != len(other["parts"])):
                raise ValueError("Expected a distinct reference with matched compiler and training recipe")
            files["reference"] = (previous, prior)
        return files
    if reference:
        raise ValueError("--reference requires a ready confirmation")
    original, digest, identity = layout(build, False)
    files = {"build": (original, digest)}
    if mode == "cache":
        if trained or rtorrent:
            raise ValueError("The allocator control uses only the original build")
        return files
    if not trained or not rtorrent:
        raise ValueError("Pass --trained and --rtorrent for this comparison")
    alternate, packed, other = layout(trained, True)
    if identity != other or digest == packed:
        raise ValueError("Expected distinct layouts from matched code, planner and training")
    files.update(trained=(alternate, packed), rt=(rtorrent.resolve(strict=True), sha256(rtorrent)))
    return files


PULSE_ARCHIVE = Path(__file__).resolve().parents[1] / "certification/reports/seed-pulse-20261217"


def progress_origin(folder):
    """Distinguish the archived file from a rebuild of its exact source."""
    archive = json.loads((PULSE_ARCHIVE / "build.json").read_text())
    actual = json.loads((folder / "manifest.json").read_text())
    profile = json.loads((folder / "function-order.txt.manifest.json").read_text())
    corpus = json.loads((PULSE_ARCHIVE.parents[1] / "benchmarks/seed-rate-corpus.json").read_text())
    training = layout_workloads(corpus, train_peer_owner=True)
    if (profile["training"] != training
            or any(actual[key] != archive[key] for key in ("workspace_digest", "rustc"))
            or len(profile["partitions"]) != 4):
        raise ValueError("Expected the four-part pulse baseline source, training and compiler")
    return "archived" if actual["sha256"] == archive["sha256"] else "rebuilt"


def check_progress_replay(rows):
    """Progress replaces control. Retain all other launch slots."""
    with (PULSE_ARCHIVE / "runs.csv").open() as stream:
        archived = {(int(r["trial"]), r["raw_label"]): r for r in csv.DictReader(stream)
                    if r["series"] == "pulse-repeat"}
    profiles = json.loads((PULSE_ARCHIVE / "profiles.json").read_text())["runtime"]
    for row in rows:
        label = row["client"]
        if label != "rt":
            base = "collect" if label == "progress" else label
            expected = dict(profiles[base], TNG_STORAGE_BACKEND="pread")
            if label == "progress":
                expected["TNG_UPLOAD_PROGRESS"] = "window"
            if row["runtime_overrides"] != expected:
                raise ValueError("Runtime differs from the archived pulse recipe")
        previous = archived[row["round"], "control" if label == "progress" else label]
        if (row["case"] != int(previous["case"]) or row["bytes"] != int(previous["bytes"])
                or row["fixture_sha256"] != previous["fixture_sha256"]
                or row["request_seed"] != int(previous["request_seed"])
                or row["position"] != int(previous["position"])):
            raise ValueError("Workload or launch order differs from the pulse baseline")


def check_row(row, expected_hash, seed, *, paired_pread=False, progress_trial=False):
    label = row["client"]
    env = {} if label == "rt" else seed_profile(8)[1]
    if progress_trial and label != "rt":
        env["TNG_STORAGE_BACKEND"] = "pread"
        if label == "progress":
            env["TNG_UPLOAD_PROGRESS"] = "window"
        if row.get("scatter") != 8 or row.get("rcvlowat") != 8:
            raise ValueError("Expected eight-block pulse geometry")
        if not row["storage"].get("peer_read_nowait_hits_total", 0):
            raise ValueError("No cache-only reads observed on the pulse baseline")
    if paired_pread and label in PAIRED:
        env["TNG_STORAGE_BACKEND"] = "pread"
    if label in WIDE:
        env["TNG_STORAGE_SCATTER_READS"] = "16"
        if row.get("rcvlowat") != 8 or row.get("scatter") != 16:
            raise ValueError("Expected a sixteen-block read and eight-request threshold")
    elif label in {"collect", "previous", *CYCLE, *CREDIT} and (row.get("scatter") != 8 or row.get("rcvlowat") != 8):
        raise ValueError("Expected an eight-block read and eight-request threshold")
    if label in PAIRED:
        env["TNG_STORAGE_SCATTER_FRAMES"] = "pair"
    if label == "bounded":
        env["TNG_UPLOAD_WIDE_GRANTS"] = "1"
    if label in SOCKET:
        if label in CREDIT:
            env["TNG_UPLOAD_REFILL_WAIT"] = "credit"
        elif label == "gather":
            env["TNG_UPLOAD_REFILL_WAIT"] = "gather"
        else:
            del env["TNG_UPLOAD_REFILL_WAIT"]
        if row.get("overlap_refill") is not False or row.get("refill_wait") is not False:
            raise ValueError(f"Unexpected refill policy for {label}")
    if label in RAMP:
        env["TNG_STORAGE_PEER_READ_NOWAIT"] = "hybrid-ramp"
    if label in CYCLE:
        env["TNG_UPLOAD_TURN_WAKE"] = "cycle"
    if label in PULSE:
        env["TNG_UPLOAD_TURN_WAKE"] = "pulse"
    if label in OWNER:
        env["TNG_UPLOAD_PEER_OWNER"] = "1"
    if label in SMALL:
        env["GLIBC_TUNABLES"] = "glibc.malloc.tcache_count=1"
    if label == "reclaim":
        env["TNG_DAEMON_TEXT_RECLAIM"] = "seed"
    image = label in ("image", "combined")
    if image:
        env["TNG_DAEMON_TEXT_RECLAIM"] = "image"
    ready = "turn" if label == "combined" else label if label in ("turn", "write") else None
    if ready:
        env["TNG_UPLOAD_READY"] = ready
    if (row.get("window_progress", False) is not (label == "progress")
            or row.get("single_wide", False) is not (label == "bounded")
            or row.get("pair_frames", False) is not (label in PAIRED)
            or row.get("gather_refill", False) is not (label == "gather")
            or row.get("turn_cycle", False) is not (label in CYCLE)
            or row.get("credit_refill", False) is not (label in CREDIT)
            or row.get("turn_pulse", False) is not (label in PULSE)
            or row.get("ramp_slow", False) is not (label in RAMP)
            or row.get("ready_path") != ready or row.get("seed_reclaim", False) is not (label == "reclaim")
            or row.get("image_reclaim", False) is not image
            or row["binary_sha256"] != expected_hash or row["verified"] is not True
            or row["seed"] != seed or row["request_seed"] != seed + row["round"] - 1
            or row["kind"] != ("rtorrent" if label == "rt" else "torrentngd")
            or row["runtime_overrides"] != env or row["peer_owner"] is not (label in OWNER)
            or row["tcache_count"] != (1 if label in SMALL else None)
            or row["diagnostic"] or row["native_api"] or row["peer_cache_mib"] is not None):
        raise ValueError(f"Unexpected binary, seed, profile or payload for {label}")


def compare(opts):
    sources = inputs(opts.build, opts.trained, opts.rtorrent, opts.mode, opts.reference, ordinary=opts.ordinary)
    paired_pread = opts.mode in ("ready-pair-grid", "ready-pair-timing")
    mapping = treatments(opts.mode, opts.workload)
    case = CASES[opts.workload]
    seed = opts.seed if opts.seed is not None else SEEDS[opts.mode] + case
    if not 0 <= seed <= 2**64 - ROUNDS:
        raise ValueError("Choose a seed with room for four request sequences")
    progress_trial = opts.mode == "ready-progress"
    if progress_trial:
        if opts.workload != "capped" or seed != 1725017:
            raise ValueError("The pulse comparison uses capped case 17 and seed 1725017")
        origin = progress_origin(opts.build)
    client_cpus, receiver = cpu_sets(os.sched_getaffinity(0))
    out = opts.output.resolve()
    out.mkdir(parents=True, exist_ok=False, mode=0o700)
    raw = out / "raw.jsonl"
    args = ["taskset", "-c", receiver, sys.executable, str(SWEEP),
            "--output", str(raw), "--case", str(case), "--repeats", str(ROUNDS),
            "--seed", str(seed), "--client-cpus", client_cpus, "--os-counters",
            "--thread-costs", "--request-timings", "--cpu-steal", "--vary-requests",
            "--balanced-pairs"]
    if opts.device_counters:
        args.append("--device-counters")
    if opts.workload in ("warm", "evicted"):
        args.extend(["--read-checkpoint-mib", "4"])
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        arms = {}
        for slot in dict.fromkeys(mapping.values()):
            folder = Path(tmp) / slot
            folder.mkdir()
            source, digest = sources[slot]
            exe, copied = private_executable(source, folder, "4k")
            if copied != digest:
                raise ValueError("Executable changed before the comparison")
            arms[slot] = exe
        for label, slot in mapping.items():
            args.extend(client_options(label, arms[slot], case, label != "rt",
                                       group_blocks=16 if label in WIDE else 8,
                                       receive_blocks=8 if label in WIDE else None,
                                       window_progress=label == "progress",
                                       turn_pulse=label in PULSE, turn_cycle=label in CYCLE,
                                       ramp_slow=label in RAMP,
                                       socket_refill=label in SOCKET))
            if progress_trial and label != "rt":
                args.extend(["--pread", label])
            if label in PAIRED:
                args.extend(["--pair-frames", label])
                if paired_pread:
                    args.extend(["--paired-pread", label])
            if label == "bounded":
                args.extend(["--single-wide", label])
            if label in CREDIT:
                args.extend(["--credit-refill", label])
            if label == "gather":
                args.extend(["--gather-refill", label])
            if label == "reclaim":
                args.extend(["--seed-reclaim", label])
            if label in ("image", "combined"):
                args.extend(["--image-reclaim", label])
            if label == "combined":
                args.extend(["--ready-turn", label])
            if label in ("turn", "write"):
                args.extend([f"--ready-{label}", label])
            if label in OWNER:
                args.extend(["--peer-owner", label])
            if label != "rt" and opts.workload != "warm":
                args.extend(["--text-reclaim", label])
            if label in SMALL:
                args.extend(["--tcache-count", f"{label}=1"])
        subprocess.run(args, check=True)
        if any(sha256(exe) != sources[slot][1] for slot, exe in arms.items()):
            raise ValueError("Executable changed during the comparison")

    rows = [json.loads(line) for line in raw.read_text().splitlines()]
    check_refill_order(rows, list(mapping), ROUNDS, seed + case)
    for row in rows:
        check_row(row, sources[mapping[row["client"]]][1], seed, paired_pread=paired_pread,
                  progress_trial=progress_trial)
    if progress_trial:
        check_progress_replay(rows)
    candidate = "trained" if opts.mode == "layout" else "lean"
    if opts.mode == "refill-grid":
        candidate = "both"
    if opts.mode in READY:
        candidate = {"ready-screen": "turn", "ready-widths": "pair",
                     "ready-pair-grid": "pair_combined", "ready-pair-timing": "pair_credit",
                     "ready-cycle-grid": "combined_credit",
                     "ready-timing": "combined_credit"}.get(
            opts.mode, opts.mode.removeprefix("ready-"))
    result = report(rows, candidate, list(mapping), ROUNDS, [case])
    if progress_trial:
        result["pulse_origin"] = origin
    result.update(ordinary=opts.ordinary, mode=opts.mode, executables=mapping, seed=seed,
                  sha256={slot: digest for slot, (_, digest) in sources.items()},
                  aggregate_cpu_s_gib=aggregate_cpu(rows, mapping),
                  warm_read_overruns=warm_read_overruns(rows))
    if opts.mode in READY and "rt" in mapping and opts.workload in PEAK_TARGETS:
        result["memory"] = baseline_memory(
            rows, result["cases"][case], list(mapping), None if opts.ordinary else PEAK_TARGETS[opts.workload], 1.02, candidate=candidate)
    (out / "results.json").write_text(json.dumps(result, indent=2, allow_nan=False) + "\n")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("build", type=Path, help="Use --train-peer-owner for ready modes and refill-grid")
    parser.add_argument("--ordinary", action="store_true",
                        help="Use a daemon executable instead of a compact directory for ready-pair-grid or ready-pair-timing")
    parser.add_argument("--trained", type=Path, help="Matched build trained with --train-peer-owner")
    parser.add_argument("--reference", type=Path, help="Previous owner-trained build in ready confirmations")
    parser.add_argument("--rtorrent", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--workload", choices=CASES, default="capped")
    parser.add_argument("--mode", choices=SEEDS, default="layout")
    parser.add_argument("--seed", type=int)
    parser.add_argument("--device-counters", action="store_true")
    opts = parser.parse_args()
    if sys.platform != "linux":
        parser.error("This comparison requires Linux")
    try:
        result = compare(opts)
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as exc:
        parser.error(str(exc))
    print(json.dumps(result["aggregate_cpu_s_gib"], indent=2))
    if result.get("memory", {}).get("exceeded"):
        print("Exceeded memory targets", ", ".join(result["memory"]["exceeded"]))
    if result["warm_read_overruns"]:
        print("Storage reads exceeded payload in an initially warm transfer. See results.json.",
              file=sys.stderr)


if __name__ == "__main__":
    main()
