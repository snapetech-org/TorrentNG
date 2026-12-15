#!/usr/bin/env python3
"""Experimental Linux rustc linker for a same-object code layout comparison.

Pass with -C linker= on the final binary only. Both links use the same cc,
LLD, optimization settings and object inputs. Historical ranks are hints for
this experiment only. Output is ineligible for the PGO release workflow.
"""
import hashlib
import json
import os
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
    if (info.get("format") != "torrentng-function-order-v1"
            or info.get("order_sha256") != hashlib.sha256(raw).hexdigest()
            or len(lines) != info.get("function_count")):
        raise ValueError("Layout order differs from its training manifest")
    symbols = {parts[2] for row in table.splitlines()
               if len(parts := row.split(None, 2)) == 3 and parts[1] in {"T", "t"}}
    keep = list(dict.fromkeys(name for name in lines if name in symbols))
    if not keep:
        raise ValueError("No ranked functions match this executable")
    return keep, dict(planner_order_sha256=info["order_sha256"],
                      planner_commit=info.get("source_commit"), ranked=len(lines),
                      matched=len(keep), defined_text=len(symbols))


def link_pair(args, order, output):
    if (args.count("-o") != 1 or args[-1] == "-o"
            or any("symbol-ordering-file" in a or a.startswith("@") for a in args)):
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
        args = [*args, "-fuse-ld=lld"]
    if any(a.startswith("-fuse-ld=") and a != "-fuse-ld=lld" for a in args):
        raise ValueError("This comparison requires LLD for both outputs")
    subprocess.run([cc, *args], check=True)
    table = subprocess.check_output(["nm", "--defined-only", regular], text=True)
    ranked, record = select(order, table)
    selected = output / "selected.txt"
    selected.write_text("".join(name + "\n" for name in ranked))
    alternate = output / "ordered"
    second = args.copy()
    second[index] = str(alternate)
    subprocess.run([cc, *second, "-Wl,--symbol-ordering-file=" + str(selected)], check=True)
    # rustc may rename its ordinary output after the linker returns.
    shutil.copy2(regular, output / "ordinary")
    record.update(format="torrentng-layout-comparison-v1", selected_sha256=sha256(selected),
                  ordinary_sha256=sha256(regular), ordered_sha256=sha256(alternate),
                  scope="Exploratory same-object comparison only")
    (output / "comparison.json").write_text(json.dumps(record, indent=2) + "\n")


if __name__ == "__main__":
    link_pair(sys.argv[1:], Path(os.environ["TNG_LAYOUT_ORDER"]), Path(os.environ["TNG_LAYOUT_PAIR"]))
