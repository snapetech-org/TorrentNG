#!/usr/bin/env python3
"""Train a fresh Linux seed layout and keep a matching ordinary daemon for comparison."""
import argparse
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile

from seed_efficiency_tools import command, sha256, source_digest
from seed_layout_pair import verify_packed

ROOT = Path(__file__).resolve().parent.parent


def training_env(env, folder, bolt, merge, cpus, packed, parts=2, train_recheck=False, train_peer_owner=False):
    # The linker accepts existing orders for other experiments. This command
    # always trains its own planner and never inherits a previous order.
    child = {k: v for k, v in env.items() if not k.startswith("TNG_LAYOUT_")}
    child.update(TNG_LAYOUT_PAIR=str(folder), TNG_LAYOUT_BOLT=bolt,
                 TNG_LAYOUT_MERGE=merge, TNG_LAYOUT_TRAIN_PARTS=str(parts),
                 TNG_LAYOUT_RELR="1" if packed else "0")
    if cpus:
        child["TNG_LAYOUT_CPUS"] = cpus
    if train_recheck:
        child["TNG_LAYOUT_TRAIN_RECHECK"] = "1"
    if train_peer_owner:
        child["TNG_LAYOUT_TRAIN_PEER_OWNER"] = "1"
    return child


def check_links(pair, packed, parts=2, train_recheck=False, train_peer_owner=False):
    record = json.loads((pair / "comparison.json").read_text())
    order = pair / "training/function-order.txt"
    profile = json.loads(order.with_suffix(".txt.manifest.json").read_text())
    chosen = "ordered-relr" if packed else "ordered"
    # Verify the final link as well as the planner and order. Never publish
    # the instrumented training binary or the emit-relocs planner.
    if (record.get("format") != "torrentng-layout-comparison-v1"
            or profile.get("format") != "torrentng-exact-layout-v1"
            or len(profile["partitions"]) != parts
            or not 0 < profile["function_count"] == record["matched"] == record["ranked"]
            or profile["function_count"] != len(order.read_bytes().splitlines())
            or not (sha256(order) == profile["order_sha256"] == record["planner_order_sha256"]
                    == record["selected_sha256"] == sha256(pair / "selected.txt"))
            or not (sha256(pair / "planner") == profile["input_binary_sha256"]
                    == record["required_planner_sha256"])
            or record[chosen + "_sha256"] != sha256(pair / chosen)
            or record["ordinary_sha256"] != sha256(pair / "ordinary")):
        raise ValueError("Incomplete or inconsistent fresh layout comparison")
    recorded = profile.get("training", [])
    if train_peer_owner:
        from native_seed_function_order import layout_workloads
        corpus = json.loads((ROOT / "certification/benchmarks/seed-rate-corpus.json").read_text())
        if recorded != layout_workloads(corpus, True):
            raise ValueError("Missing or inconsistent peer owner training workloads")
    elif any("TNG_UPLOAD_PEER_OWNER" in w.get("environment", {}) for w in recorded):
        raise ValueError("Unexpected peer owner training")
    for index, partition in enumerate(profile["partitions"]):
        if ("recheck" in partition) != train_recheck:
            raise ValueError("Unexpected recheck training profile")
        if train_recheck:
            check = partition["recheck"]
            folder = pair / "training" / f"part-{index}"
            if (check.get("native_listing") is not True or check.get("mib") != 32
                    or check.get("backend_bytes") != 32 * 2**20
                    or check.get("parent_sha256") != sha256(folder / "seed.fdata")
                    or partition.get("profile_sha256") != sha256(folder / "with-recheck.fdata")
                    or check.get("recheck_sha256") not in {sha256(p) for p in (folder / "raw").glob("*.fdata*")
                                                          if p.stat().st_size}):
                raise ValueError("Incomplete recheck training profile")
    if packed:
        verify_packed(pair / chosen)
    return chosen, record


def daemon_version(path):
    version = subprocess.check_output([str(path), "--version"], text=True, timeout=20).strip()
    if not version.startswith("torrentngd "):
        raise ValueError("Unexpected daemon version response")
    return version


def build(output, bolt, merge, cpus=None, packed=False, target=None, parts=2, train_recheck=False,
          train_peer_owner=False):
    if not 1 <= parts <= 16:
        raise ValueError("Use 1 to 16 training partitions")
    if not sys.platform.startswith("linux") or platform.machine() != "x86_64":
        raise ValueError("The seed layout trainer currently targets native Linux x86-64")
    output = output.absolute()
    if "," in str(output.resolve()):
        raise ValueError("LLD needs an output path without commas")
    for tool in [bolt, merge, "cc", "nm", "cargo", "rustc", "git", *(["readelf"] if packed else [])]:
        if not shutil.which(tool):
            raise ValueError(f"Missing build tool {tool}")
    revision = command("git", "rev-parse", "HEAD", cwd=ROOT)
    digest = source_digest(ROOT)
    output.mkdir(parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory(dir=output) as scratch:
        stage = Path(scratch)
        pair = stage / "pair"
        # Cargo does not track the linker's training variables. A unique
        # executable path forces this final link even on a warm target.
        driver = stage / "cc"
        driver.symlink_to(ROOT / "scripts/seed_layout_pair.py")
        env = training_env(os.environ, pair, bolt, merge, cpus, packed, parts, train_recheck, train_peer_owner)
        subprocess.run(["cargo", "rustc", "--locked", "--release", "--target-dir",
                        str(target.absolute() if target else ROOT / "target/seed-compact"),
                        "-p", "torrentngd", "--bin", "torrentngd", "--", "-C", f"linker={driver}"],
                       cwd=ROOT, env=env, check=True)
        chosen, record = check_links(pair, packed, parts, train_recheck, train_peer_owner)
        version = daemon_version(pair / chosen)
        if version != daemon_version(pair / "ordinary"):
            raise ValueError("Ordinary and compact versions differ")
        if digest != source_digest(ROOT):
            raise ValueError("Workspace source changed during training")
        files = {"ordinary": "ordinary", "comparison.json": "comparison.json",
                 "training/function-order.txt": "function-order.txt",
                 "training/function-order.txt.manifest.json": "function-order.txt.manifest.json"}
        for source, name in files.items():
            (pair / source).rename(output / name)
        manifest = dict(format="torrentng-compact-seed-v1", source_commit=revision,
                        workspace_digest=digest, rustc=command("rustc", "-Vv"),
                        version=version, link=chosen, sha256=record[chosen + "_sha256"],
                        ordinary_sha256=record["ordinary_sha256"], scope="Local experiment")
        if train_recheck:
            manifest["train_recheck"] = True
        if train_peer_owner:
            manifest["train_peer_owner"] = True
        (output / "manifest.json").write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
        # Publish the usable filename last, only after every check passed.
        (pair / chosen).rename(output / "torrentngd")
    return output / "torrentngd"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="New directory for the daemon, control and measurements")
    parser.add_argument("--bolt", default="llvm-bolt-20")
    parser.add_argument("--merge-fdata", default="merge-fdata-20")
    parser.add_argument("--client-cpus", help="Optional CPU list for the training daemon")
    parser.add_argument("--target-dir", type=Path, help="Reuse a local Cargo build directory")
    parser.add_argument("--parts", type=int, default=2,
                        help="Split BOLT instrumentation into 1–16 passes to reduce peak build memory")
    parser.add_argument("--pack-relocations", action="store_true",
                        help="Also use ELF RELR, requiring a compatible GNU loader on the destination")
    parser.add_argument("--train-peer-owner", action="store_true",
                        help="Use the shared peer task for capped multi-peer training only")
    parser.add_argument("--train-recheck", action="store_true",
                        help="Include a native listing and a full verified recheck in every training pass")
    args = parser.parse_args()
    try:
        binary = build(args.output, args.bolt, args.merge_fdata, args.client_cpus,
                       args.pack_relocations, args.target_dir, args.parts, args.train_recheck, args.train_peer_owner)
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        parser.exit(1, f"Compact build failed: {error}\n")
    print(binary)


if __name__ == "__main__":
    main()
