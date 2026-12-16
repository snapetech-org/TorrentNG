#!/usr/bin/env python3
"""Launch the low-memory Linux seed profile from a verified packed build."""
import argparse
import json
import os
from pathlib import Path
import sys

from seed_efficiency_tools import sha256


PROFILE = "compact-seed-v1"
OVERRIDES = {
    "MALLOC_ARENA_MAX": "1",
    "TNG_STORAGE_ANON_LARGE_FRAMES": "auto",
    "TNG_STORAGE_SCATTER_READS": "16",
    "TNG_STORAGE_SCATTER_PREFETCH": "demand",
    "TNG_STORAGE_PEER_READ_NOWAIT": "hybrid-confirm",
    "TNG_UPLOAD_RCVLOWAT": "16",
    "TNG_UPLOAD_TURN_WAKE": "next",
    "TNG_UPLOAD_REFILL_WAIT": "overlap",
    "TNG_DAEMON_TEXT_RECLAIM": "1",
}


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


def require_packed(manifest):
    if (manifest.get("link") != "ordered-relr"
            or manifest["sha256"] == manifest["ordinary_sha256"]):
        raise ValueError("The low-memory profile needs a build made with --pack-relocations")


def launch(build, argv):
    paths, manifest = check_build(build.resolve(strict=True))
    require_packed(manifest)
    # Set the allocator limit before glibc initializes. Preserve the caller's
    # environment, including configuration and network policy. No shell.
    exe = str(paths["compact"])
    os.execve(exe, [exe, *argv], {**os.environ, **OVERRIDES})


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("build", type=Path, help="output of build_compact_seed.py --pack-relocations")
    parser.add_argument("args", nargs=argparse.REMAINDER, help="arguments passed directly to torrentngd")
    args = parser.parse_args()
    if sys.platform != "linux":
        parser.error("This profile needs Linux and a GNU loader with RELR support")
    try:
        launch(args.build, args.args)
    except (OSError, ValueError, KeyError) as exc:
        parser.error(str(exc))
