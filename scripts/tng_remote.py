"""Pair one service or manage a live automation plan. Never print credentials."""

import argparse
import contextlib
import json
import os
import re
import sys
from pathlib import Path
from urllib.error import HTTPError

from tng_ops import API, V1, connect, valid_endpoint
from tng_targets import profile_token


@contextlib.contextmanager
def private_output(path):
    # Reserve before spending a one-use invitation.
    fd = os.open(path, os.O_CREAT | os.O_WRONLY | os.O_EXCL, 0o600)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as stream:
            yield stream
            stream.flush()
            os.fsync(stream.fileno())
    except BaseException:
        path.unlink(missing_ok=True)
        raise


def private_json(path):
    info = path.lstat()
    if (
        path.is_symlink()
        or not path.is_file()
        or info.st_size > 2**20
        or (os.name == "posix" and info.st_mode & 0o077)
    ):
        raise ValueError("Use a private regular file")
    return json.loads(path.read_text(encoding="utf8"))


def bridge_check(api):
    # Do not report torrent names, status details from upstreams or raw errors.
    try:
        health = api("/health")
    except HTTPError as exc:
        if exc.code != 503:
            raise
        with exc:
            health = json.loads(exc.read(8192))
    backend = health["backend"]
    kind = backend["type"]
    if kind not in ("rtorrent", "qbittorrent", "transmission", "deluge", "torrentng"):
        raise ValueError("Unknown Bridge")
    connected = backend["status"] == "connected"
    cache = health["cache"] == "ok"
    read = False
    try:
        catalogue = api(V1 + "/torrents?limit=1")
        read = (
            type(catalogue.get("total")) is int
            and isinstance(catalogue.get("torrents"), list)
            and len(catalogue["torrents"]) <= 1
        )
    except HTTPError as exc:
        if exc.code not in (401, 403, 503):
            raise
        exc.close()
    return {
        "backend": kind,
        "connected": connected,
        "cache_ok": cache,
        "catalogue_read": read,
        "ok": bool(connected and cache and read),
    }


def execute(args):
    if args.desktop_config:
        if args.action != "rotate" or args.token_file:
            raise ValueError("Desktop access is only for local rotation")
        server = "desktop"
        api = connect(args)
    else:
        server = args.url.rstrip("/")
        parts = valid_endpoint(server)
        if parts.query or parts.fragment or any(c in server for c in "\\?#"):
            raise ValueError("Use an unambiguous endpoint")
    devices = V1 + "/devices"
    jobs = V1 + "/automation/"
    if args.action == "claim":
        invitation = private_json(args.input)
        if invitation["server"] != server:
            raise ValueError("Server mismatch")
        with private_output(args.output) as out:
            response = API(server, invitation["invitation"])(devices + "/claim", "POST")
            out.write(response.pop("token") + "\n")
        return response
    if not args.desktop_config:
        if args.token_file is None:
            raise ValueError("Missing token")
        api = API(
            server,
            profile_token(Path.cwd(), {"url": server, "token_file": args.token_file}),
        )
    if args.action == "bridge":
        return bridge_check(api)
    if args.action == "playback":
        if not 0 <= args.seconds <= 300:
            raise ValueError("Playback duration must be between zero and 300 seconds")
        return api(V1 + "/playback", "POST", {"seconds": args.seconds})
    if args.action == "rotate":
        body = private_json(args.input)
        if body.pop("server") != server or set(body) != {"from", "to", "hashes"}:
            raise ValueError("Check server and selection")
        if args.confirm:
            body["confirm"] = args.confirm
        try:
            return api(V1 + "/private-trackers/rotate", "POST", body)
        except HTTPError as exc:
            if exc.code == 409:
                raw = exc.read(65536)
                if raw:
                    changed = json.loads(raw)
                    print(
                        json.dumps(
                            {
                                "applied": changed["applied"],
                                "inspect": changed["inspect"],
                            }
                        ),
                        file=sys.stderr,
                    )
            raise
    if args.action == "invite":
        with private_output(args.output) as out:
            result = api(
                devices,
                "POST",
                {
                    "actor": args.name,
                    "role": args.role,
                    "destination": args.destination,
                },
            )
            json.dump(dict(result, server=server), out)
            result.pop("invitation")
        return result
    if args.action == "devices":
        return api(devices)
    if args.action in ("revoke", "retry"):
        if not re.fullmatch(r"[a-zA-Z0-9._-]{1,64}", args.name) or args.name in (
            ".",
            "..",
        ):
            raise ValueError("Invalid identifier")
        if args.action == "retry":
            return api(jobs + "retry/" + args.name, "POST")
        return api(devices + "/" + args.name, "DELETE")
    if args.action == "pull":
        with private_output(args.output) as out:
            data = api(jobs + "plan")
            json.dump(dict(data, server=server), out, indent=2, ensure_ascii=False)
        return {"revision": data["revision"]}
    if args.action == "apply":
        data = private_json(args.input)
        if data.pop("server") != server:
            raise ValueError("Server mismatch")
        return api(jobs + "plan", "PUT", data)
    if args.action == "inbox":
        return api(jobs + "inbox", "POST", {"query": args.query, "before": args.before})
    return api(jobs + "status")


def main():
    p = argparse.ArgumentParser(description=__doc__)
    target = p.add_mutually_exclusive_group(required=True)
    target.add_argument("--url")
    target.add_argument("--desktop-config", type=Path)
    p.add_argument(
        "--token-file",
        type=Path,
        help="Token for the requested role. Claim uses the invitation file.",
    )
    sub = p.add_subparsers(dest="action", required=True)
    sub.add_parser("playback").add_argument(
        "seconds",
        type=int,
        help="0 to release this player, 1–300 to prioritize playback",
    )
    rotate = sub.add_parser("rotate")
    rotate.add_argument("input", type=Path)
    rotate.add_argument("--confirm", help="receipt from a reviewed preview")
    invite = sub.add_parser("invite")
    invite.add_argument("name")
    invite.add_argument("role", choices=["viewer", "operator", "inbox", "playback"])
    invite.add_argument("output", type=Path)
    invite.add_argument("--destination", help="Required for inbox")
    claim = sub.add_parser("claim")
    claim.add_argument("input", type=Path)
    claim.add_argument("output", type=Path)
    sub.add_parser("bridge")
    sub.add_parser("devices")
    sub.add_parser("revoke").add_argument("name")
    sub.add_parser("pull").add_argument("output", type=Path)
    sub.add_parser("apply").add_argument("input", type=Path)
    sub.add_parser("status")
    inbox = sub.add_parser("inbox")
    inbox.add_argument("--query", default="")
    inbox.add_argument("--before", type=int)
    sub.add_parser("retry").add_argument("name")
    args = p.parse_args()
    result = execute(args)
    print(json.dumps(result, indent=2))
    if args.action == "bridge" and not result["ok"]:
        raise SystemExit(1)


if __name__ == "__main__":
    try:
        main()
    except HTTPError as exc:
        sys.exit(
            f"Server rejected request (HTTP {exc.code}). Check role, revision, or invitation."
        )
    except (OSError, KeyError, ValueError, TypeError):
        sys.exit(
            "Check URL, private input and a new output path. No credentials printed."
        )
