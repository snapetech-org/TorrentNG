#!/usr/bin/env python3
"""Experimental Linux rustc linker for a same-object code layout comparison.

Pass with -C linker= on the final binary only. Both links use the same cc,
LLD, optimization settings and object inputs. Choose TNG_LAYOUT_ORDER for
an existing order or TNG_LAYOUT_TRAIN_PARTS for fresh instrumentation of
this link. TNG_LAYOUT_RELR=1 adds two GNU loader-specific comparisons.
Output is ineligible for the PGO release workflow.
"""
import hashlib
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import sys

from seed_efficiency_tools import sha256


def select(order, table):
    """Filter exact defined text names without matching by substring or offset."""
    raw = order.read_bytes()
    info = json.loads(Path(str(order) + ".manifest.json").read_text())
    lines = raw.decode().splitlines()
    exact = info.get("format") == "torrentng-exact-layout-v1"
    if ((not exact and info.get("format") != "torrentng-function-order-v1")
            or info.get("order_sha256") != hashlib.sha256(raw).hexdigest()
            or len(lines) != info.get("function_count")):
        raise ValueError("Layout order differs from its training manifest")
    symbols = {parts[2] for row in table.splitlines()
               if len(parts := row.split(None, 2)) == 3 and parts[1] in {"T", "t"}}
    keep = list(dict.fromkeys(name for name in lines if name in symbols))
    if not keep:
        raise ValueError("No ranked functions match this executable")
    if exact and (not re.fullmatch("[0-9a-f]{64}", str(info.get("input_binary_sha256")))
                  or len(keep) != len(lines)):
        raise ValueError("Exact layout requires all ranked functions and a planner digest")
    return keep, dict(planner_order_sha256=info["order_sha256"],
                      required_planner_sha256=info["input_binary_sha256"] if exact else None,
                      planner_commit=info.get("source_commit"), ranked=len(lines),
                      matched=len(keep), defined_text=len(symbols))


def verify_packed(binary):
    dynamic = subprocess.check_output(["readelf", "-W", "-d", binary], text=True)
    versions = subprocess.check_output(["readelf", "-W", "-V", binary], text=True)
    if "(RELR)" not in dynamic or "GLIBC_ABI_DT_RELR" not in versions:
        raise ValueError("Packed comparison needs RELR and the GNU loader ABI marker")


def link_pair(args, order, output, train_parts=None, packed=False, train_removal=False, train_recheck=False,
              train_peer_owner=False):
    if train_peer_owner and train_parts is None:
        raise ValueError("Peer owner profiling requires training the current link")
    if train_recheck and train_parts is None:
        raise ValueError("Recheck profiling requires training the current link")
    if train_removal and train_parts is None:
        raise ValueError("Removal profiling requires training the current link")
    if (order is None) == (train_parts is None):
        raise ValueError("Choose an existing order or train this link, exclusively")
    if (args.count("-o") != 1 or args[-1] == "-o"
            or any("symbol-ordering-file" in a or a.startswith("@") for a in args)
            or (packed and any("pack-relative-relocs" in a or "pack-dyn-relocs" in a for a in args))):
        raise ValueError("Expected an explicit output and no pre-existing layout options or response files")
    index = args.index("-o") + 1
    regular = Path(args[index]).resolve()
    output = output.resolve()
    if "," in str(output):
        raise ValueError("Use a layout output path without commas")
    # A fresh directory prevents a failed experiment ever presenting stale evidence.
    output.mkdir(parents=True, exist_ok=False)
    cc = shutil.which("cc")
    if not cc:
        raise ValueError("Missing C linker driver")
    if not any(a.startswith("-fuse-ld=") for a in args):
        # rustc may not recognize a custom linker name as the system driver.
        if not shutil.which("ld.lld") and not any(a.startswith("-B") for a in args):
            # A native Rust install can provide LLD even without a system package.
            compiler = os.environ.get("RUSTC") or "rustc"
            lib = subprocess.check_output([compiler, "--print", "target-libdir"], text=True)
            bundled = Path(lib.strip()).parent / "bin/gcc-ld"
            if not (bundled / "ld.lld").is_file():
                raise ValueError("Missing system or bundled LLD")
            args = [*args, "-B" + str(bundled)]
        args = [*args, "-fuse-ld=lld"]
    if any(a.startswith("-fuse-ld=") and a != "-fuse-ld=lld" for a in args):
        raise ValueError("This comparison requires LLD for both outputs")
    subprocess.run([cc, *args], check=True)
    # --emit-relocs changes section offsets. Produce that exact link from
    # these objects and keep it out of the ordinary executable.
    planner = output / "planner"

    def link_planner():
        probe = args.copy()
        probe[index] = str(planner)
        subprocess.run([cc, *probe, "-Wl,--emit-relocs"], check=True)

    if train_parts is not None:
        from native_seed_function_order import train_exact
        link_planner()
        order = train_exact(planner, output / "training",
                            os.environ.get("TNG_LAYOUT_BOLT", "llvm-bolt-20"),
                            os.environ.get("TNG_LAYOUT_MERGE", "merge-fdata-20"),
                            os.environ.get("TNG_LAYOUT_CPUS"), train_parts, train_removal, train_recheck,
                            train_peer_owner)
    table = subprocess.check_output(["nm", "--defined-only", regular], text=True)
    ranked, record = select(order, table)
    if record["required_planner_sha256"]:
        if train_parts is None:
            link_planner()
        if sha256(planner) != record["required_planner_sha256"]:
            raise ValueError("Different linker inputs from the exact training binary")
    selected = output / "selected.txt"
    selected.write_text("".join(name + "\n" for name in ranked))
    alternate = output / "ordered"
    second = args.copy()
    second[index] = str(alternate)
    subprocess.run([cc, *second, "-Wl,--symbol-ordering-file=" + str(selected)], check=True)
    if packed:
        # Preserve both ordinary links. Only these additional binaries
        # require a GNU loader with support for relative relocation tables.
        for name, source in (("ordinary-relr", args), ("ordered-relr", second)):
            extra = source.copy()
            destination = output / name
            extra[index] = str(destination)
            if name == "ordered-relr":
                extra.append("-Wl,--symbol-ordering-file=" + str(selected))
            subprocess.run([cc, *extra, "-Wl,-z,pack-relative-relocs"], check=True)
            verify_packed(destination)
            record[name + "_sha256"] = sha256(destination)
        record["loader_abi"] = "GLIBC_ABI_DT_RELR"
    # rustc may rename its ordinary output after the linker returns.
    shutil.copy2(regular, output / "ordinary")
    record.update(format="torrentng-layout-comparison-v1", selected_sha256=sha256(selected),
                  ordinary_sha256=sha256(regular), ordered_sha256=sha256(alternate),
                  scope="Exploratory same-object comparison only")
    (output / "comparison.json").write_text(json.dumps(record, indent=2) + "\n")


if __name__ == "__main__":
    existing = os.environ.get("TNG_LAYOUT_ORDER")
    parts = os.environ.get("TNG_LAYOUT_TRAIN_PARTS")
    link_pair(sys.argv[1:], Path(existing) if existing else None,
              Path(os.environ["TNG_LAYOUT_PAIR"]), int(parts) if parts else None,
              os.environ.get("TNG_LAYOUT_RELR") == "1", os.environ.get("TNG_LAYOUT_TRAIN_DETACH") == "1",
              os.environ.get("TNG_LAYOUT_TRAIN_RECHECK") == "1",
              os.environ.get("TNG_LAYOUT_TRAIN_PEER_OWNER") == "1")
