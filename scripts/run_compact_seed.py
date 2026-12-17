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


def seed_profile(group_blocks):
    if group_blocks == 16:
        return PROFILE, OVERRIDES.copy()
    if group_blocks == 8:
        return "compact-seed-8-v1", {**OVERRIDES, "TNG_STORAGE_SCATTER_READS": "8", "TNG_UPLOAD_RCVLOWAT": "8"}
    raise ValueError("Choose 8 or 16 blocks per read group")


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


def launch(build, argv, group_blocks=16, *, turn_batch=False, ramp_slow=False, peer_owner=False, ready=None,
           tcache_count=None, seed_reclaim=False, image_reclaim=False, turn_pulse=False, turn_cycle=False,
           socket_refill=False, gather_refill=False, credit_refill=False,
           receive_blocks=None, pair_frames=False, single_wide=False):
    if single_wide and not pair_frames:
        raise ValueError("--single-wide requires --pair-frames")
    if pair_frames and group_blocks != 16:
        raise ValueError("--pair-frames requires --group-blocks 16")
    if receive_blocks is not None and (type(receive_blocks) is not int or receive_blocks not in (4, 8, 16)):
        raise ValueError("Choose 4, 8 or 16 requests for TCP receive batching")
    if sum((socket_refill, gather_refill, credit_refill)) > 1:
        raise ValueError("Choose one TCP refill mode")
    if sum((turn_batch, turn_pulse, turn_cycle)) > 1:
        raise ValueError("Choose only one upload timing mode")
    if turn_batch and group_blocks != 8:
        raise ValueError("--turn-batch requires --group-blocks 8")
    paths, manifest = check_build(build.resolve(strict=True))
    require_packed(manifest)
    # Set the allocator limit before glibc initializes. Preserve the caller's
    # environment, including configuration and network policy. No shell.
    exe = str(paths["compact"])
    _, overrides = seed_profile(group_blocks)
    if receive_blocks is not None:
        overrides["TNG_UPLOAD_RCVLOWAT"] = str(receive_blocks)
    if turn_cycle:
        overrides["TNG_UPLOAD_TURN_WAKE"] = "cycle"
    if turn_pulse:
        overrides["TNG_UPLOAD_TURN_WAKE"] = "pulse"
    if turn_batch:
        overrides["TNG_UPLOAD_TURN_WAKE"] = "batch"
    if ready is not None:
        if ready not in ("turn", "write"):
            raise ValueError("Unknown ready upload path")
        overrides["TNG_UPLOAD_READY"] = ready
    if image_reclaim and seed_reclaim:
        raise ValueError("Choose one executable page reclaim setting")
    if image_reclaim:
        overrides["TNG_DAEMON_TEXT_RECLAIM"] = "image"
    if seed_reclaim:
        overrides["TNG_DAEMON_TEXT_RECLAIM"] = "seed"
    if tcache_count is not None:
        if type(tcache_count) is not int or not 0 <= tcache_count <= 7:
            raise ValueError("Choose a glibc tcache count from 0 through 7")
        key = "glibc.malloc.tcache_count"
        tunables = [item for item in os.environ.get("GLIBC_TUNABLES", "").split(":")
                    if item and item.partition("=")[0] != key]
        overrides["GLIBC_TUNABLES"] = ":".join([*tunables, f"{key}={tcache_count}"])
    if peer_owner:
        overrides["TNG_UPLOAD_PEER_OWNER"] = "1"
    if ramp_slow:
        overrides["TNG_STORAGE_PEER_READ_NOWAIT"] = "hybrid-ramp"
    if credit_refill:
        overrides["TNG_UPLOAD_REFILL_WAIT"] = "credit"
    if gather_refill:
        overrides["TNG_UPLOAD_REFILL_WAIT"] = "gather"
    env = {**os.environ, **overrides}
    if single_wide:
        env["TNG_UPLOAD_WIDE_GRANTS"] = "1"
    else:
        env.pop("TNG_UPLOAD_WIDE_GRANTS", None)
    if pair_frames:
        # The io_uring backend bypasses grouped scatter reads entirely.
        # Keep explicit backend choices, including a forced io_uring control.
        if env.get("TNG_STORAGE_BACKEND", "auto").strip().lower() in ("", "auto"):
            env["TNG_STORAGE_BACKEND"] = "pread"
        env["TNG_STORAGE_SCATTER_FRAMES"] = "pair"
    else:
        env.pop("TNG_STORAGE_SCATTER_FRAMES", None)
    if socket_refill:
        # Drop an inherited overlap request as well as the profile default.
        env.pop("TNG_UPLOAD_REFILL_WAIT", None)
    os.execve(exe, [exe, *argv], env)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--receive-blocks", type=int, choices=(4, 8, 16),
                        help="override the socket threshold independently of the storage group")
    parser.add_argument("--group-blocks", type=int, choices=(8, 16), default=16,
                        help="set the scatter group limit and receive threshold together")
    reclaim = parser.add_mutually_exclusive_group()
    reclaim.add_argument("--image-reclaim", action="store_true",
                         help="reclaim the validated clean read-only ELF prefix with startup text")
    reclaim.add_argument("--seed-reclaim", action="store_true",
                        help="allow one more release of clean executable pages after the first seed")
    parser.add_argument("--tcache-count", type=int, choices=range(8),
                        help="set the glibc per-thread cache depth per size class")
    parser.add_argument("--ready", choices=("write", "turn"),
                        help="test direct paced writes or the combined paced peer loop")
    parser.add_argument("--peer-owner", action="store_true",
                        help="share one task per torrent among eligible capped TCP seed peers")
    parser.add_argument("--single-wide", action="store_true",
                        help="limit expansion while a wide automatic turn is outstanding")
    parser.add_argument("--pair-frames", action="store_true",
                        help="use two pooled frames and select pread when the backend is automatic")
    refills = parser.add_mutually_exclusive_group()
    refills.add_argument("--credit-refill", action="store_true",
                         help="allow one more credit-checked send during TCP refill")
    refills.add_argument("--gather-refill", action="store_true",
                         help="allow one extra millisecond on empty or request-only TCP refills")
    refills.add_argument("--socket-refill", action="store_true",
                        help="let the bounded TCP receive threshold finish before starting another read")
    turns = parser.add_mutually_exclusive_group()
    turns.add_argument("--turn-cycle", action="store_true",
                       help="apply a shared refill deadline to direct waits and handoffs")
    turns.add_argument("--turn-pulse", action="store_true",
                       help="let competing automatic turns share up to 62.5 ms of refill credit")
    turns.add_argument("--turn-batch", action="store_true",
                       help="try bounded upload admission with an eight-block build profile")
    parser.add_argument("--ramp-slow", action="store_true",
                        help="use gradual worker pauses after moderately slow complete scatter reads")
    parser.add_argument("build", type=Path, help="output of build_compact_seed.py --pack-relocations")
    parser.add_argument("args", nargs=argparse.REMAINDER, help="arguments passed directly to torrentngd")
    args = parser.parse_args()
    if sys.platform != "linux":
        parser.error("This profile needs Linux and a GNU loader with RELR support")
    try:
        launch(args.build, args.args, args.group_blocks, turn_batch=args.turn_batch, turn_pulse=args.turn_pulse,
               turn_cycle=args.turn_cycle, credit_refill=args.credit_refill,
               ramp_slow=args.ramp_slow, peer_owner=args.peer_owner, ready=args.ready,
               pair_frames=args.pair_frames, single_wide=args.single_wide,
               socket_refill=args.socket_refill, gather_refill=args.gather_refill, receive_blocks=args.receive_blocks,
               tcache_count=args.tcache_count, seed_reclaim=args.seed_reclaim, image_reclaim=args.image_reclaim)
    except (OSError, ValueError, KeyError) as exc:
        parser.error(str(exc))
