"""Two-phase, isolated power interruption test. Never operates a power switch."""

import argparse
import hashlib
import json
import os
import re
import secrets
import sqlite3
import threading
import time
import tomllib
from http.server import HTTPServer
from pathlib import Path
from urllib import request

from practice_download import Session, Tracker, encode, wait_for


def synced(path, data):
    with path.open("xb") as output:
        output.write(data)
        output.flush()
        os.fsync(output.fileno())
    directory = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(directory)
    finally:
        os.close(directory)


def verify(session, uri):
    session.call(uri + "/recheck", "POST")

    def complete():
        row = session.call(uri)
        if row["amount_left"] or row["state"] == "checking":
            return False
        files = session.call(uri + "/files")
        return len(files) == 1 and files[0]["verified_bytes"] == 4 * 1024 * 1024

    wait_for(complete, "piece verification", 90)


def scratch(root, target, data, live):
    ready = root / "ready"
    restored = root / "restored"
    end = time.monotonic() + 300
    # Only a lab controller that has observed the outage and the subsequent
    # server boot may create the local restoration marker.
    if restored.exists():
        raise RuntimeError("Unexpected restoration marker")
    try:
        with (target / "uncommitted.bin").open("xb", buffering=0) as work:
            while time.monotonic() < end:
                if live and ready.is_file() and restored.is_file():
                    break
                work.seek(0)
                if work.write(data[:262144]) != 262144:
                    raise RuntimeError("Short scratch write")
                if not ready.exists():
                    synced(ready, b"armed")
                    print("TNG_POWER_READY", flush=True)
                if live:
                    # A hard mount can block here until the server returns.
                    os.fsync(work.fileno())
                time.sleep(0.1)
    except OSError as error:
        if not live or not ready.is_file():
            raise
        # A stale scratch handle is allowed. No errors are tolerated on the
        # durable payload, post-restore write, or daemon checks.
        print(f"Interrupted scratch I/O errno={error.errno}", flush=True)
        while not restored.is_file() and time.monotonic() < end:
            time.sleep(0.2)
    if not live or not restored.is_file():
        raise RuntimeError("No confirmed restoration before deadline")


def fresh_session(root, share):
    root.mkdir(mode=0o700)
    session = Session(root)
    name = "tng-power-" + secrets.token_hex(12)
    target = share / name
    target.mkdir(mode=0o700)
    session.config.write_text(
        session.config.read_text().replace(
            json.dumps(str(session.data)), json.dumps(str(target))
        )
    )
    session.data = target
    return session, name, target


def torrent_for(data, announce):
    piece = 16384
    info = {
        "name": "verified.bin",
        "private": 1,
        "piece length": piece,
        "length": len(data),
        "pieces": b"".join(
            # nosemgrep: python.lang.security.insecure-hash-algorithms.insecure-hash-algorithm-sha1 -- BEP 3 requires SHA-1 for BitTorrent v1 piece hashes or info hashes; this is protocol interoperability, not a security digest.
            hashlib.sha1(data[i : i + piece], usedforsecurity=False).digest()
            for i in range(0, len(data), piece)
        ),
    }
    return encode({"announce": announce, "info": info})


def checkpoint(root, name, key, data):
    synced(
        root / "checkpoint.json",
        json.dumps(
            {"name": name, "hash": key, "payload": hashlib.sha256(data).hexdigest()}
        ).encode(),
    )


def transfer(binary, root, share):
    session, name, target = fresh_session(root, share)
    seed = Session(root / "seed")
    if len({seed.peer, seed.api_port, session.peer, session.api_port}) != 4:
        raise RuntimeError("Local test port collision")
    data = secrets.token_bytes(4 * 1024 * 1024)
    synced(seed.data / "verified.bin", data)
    restored = root / "restored"
    with HTTPServer(("127.0.0.1", 0), Tracker) as tracker:
        tracker.peers = {seed.peer: [], session.peer: []}
        torrent = torrent_for(data, f"http://127.0.0.1:{tracker.server_port}/announce")
        thread = threading.Thread(target=tracker.serve_forever, daemon=True)
        thread.start()
        try:
            with seed.run(binary), session.run(binary):
                key = seed.add(torrent)
                uri = "/api/v1/torrents/" + key
                verify(seed, uri)
                seed.call(
                    "/api/v1/transfer/limits", "PUT", {"upload_limit": 128 * 1024}
                )
                seed.call(uri + "/start", "POST")
                wait_for(lambda: seed.call(uri)["state"] == "seeding", "seed", 60)
                if session.add(torrent) != key:
                    raise RuntimeError("Mismatched transfer")
                checkpoint(root, name, key, data)
                session.call(uri + "/start", "POST")

                def partial():
                    verified = session.call(uri + "/files")[0]["verified_bytes"]
                    if verified >= len(data):
                        raise RuntimeError(
                            "Download already complete, no interruption tested"
                        )
                    return verified if verified >= 65536 else False

                verified = wait_for(partial, "in-progress download", 90)
                if restored.exists() or not (target / "verified.bin").is_file():
                    raise RuntimeError("Expected a live partial file on the share")
                synced(root / "ready", b"transferring")
                print(
                    f"TNG_POWER_READY verified={verified} total={len(data)}", flush=True
                )
                wait_for(restored.is_file, "external restoration confirmation", 300)
                wait_for(
                    lambda: session.call(uri)["state"] == "seeding", "live resume", 210
                )
                if (target / "verified.bin").read_bytes() != data:
                    raise RuntimeError("Payload differs after outage")
                if Path(session.call(uri)["save_path"]) != target:
                    raise RuntimeError("Live session changed destination")
                wait_for(
                    lambda: any(
                        e[0] == "completed" for e in tracker.peers[session.peer]
                    ),
                    "confirmed completion",
                    60,
                )
                completed = [
                    e[1] for e in tracker.peers[session.peer] if e[0] == "completed"
                ]
                if completed != [0]:
                    raise RuntimeError("Duplicate or premature completion")
                print(
                    "PASS live peer download resumed with one complete announce",
                    flush=True,
                )
            recover(binary, root, share)
        finally:
            tracker.shutdown()
            thread.join()


def arm(binary, root, share, live=False):
    session, name, target = fresh_session(root, share)
    data = secrets.token_bytes(4 * 1024 * 1024)
    file = target / "verified.bin"
    synced(file, data)
    torrent = torrent_for(data, "http://127.0.0.1:1/announce")
    with session.run(binary):
        key = session.add(torrent)
        uri = "/api/v1/torrents/" + key
        verify(session, uri)
        checkpoint(root, name, key, data)
        os.sync()
        scratch(root, target, data, live)
        # Prove the share accepts a fresh write, not just a cached read.
        marker = target / ("after-" + secrets.token_hex(12))
        challenge = secrets.token_bytes(4096)
        synced(marker, challenge)
        if marker.read_bytes() != challenge or file.read_bytes() != data:
            raise RuntimeError("Restored volume differs")
        if (
            session.call("/api/v1/torrents")["total"] != 1
            or Path(session.call(uri)["save_path"]) != target
        ):
            raise RuntimeError("Live session changed during outage")
        verify(session, uri)
        print("PASS live volume write, payload, session and recheck", flush=True)
    recover(binary, root, share)


def recover(binary, root, share):
    if not (root / "ready").is_file():
        raise RuntimeError("Incomplete setup")
    record = json.loads((root / "checkpoint.json").read_text())
    if not isinstance(record, dict) or not all(
        isinstance(record.get(field), str) and re.fullmatch(pattern, record[field])
        for field, pattern in (
            ("name", r"tng-power-[a-f0-9]{24}"),
            ("hash", r"[a-f0-9]{40}"),
            ("payload", r"[a-f0-9]{64}"),
        )
    ):
        raise RuntimeError("Invalid checkpoint")
    target = share / record["name"]
    if (
        target.parent != share
        or target.is_symlink()
        or not target.is_dir()
        or (target / "verified.bin").is_symlink()
    ):
        raise RuntimeError("Unexpected share")
    digest = hashlib.sha256((target / "verified.bin").read_bytes()).hexdigest()
    if digest != record["payload"]:
        raise RuntimeError("Durable payload changed")
    config = root / "test.toml"
    cfg = tomllib.loads(config.read_text())
    if cfg["storage"]["download_dir"] != str(target) or not cfg["daemon"][
        "api_bind"
    ].startswith("127.0.0.1:"):
        raise RuntimeError("Wrong mount or test configuration")
    session = Session.__new__(Session)
    session.config = config
    session.api_port = int(cfg["daemon"]["api_bind"].split(":")[1])
    session.token = cfg["auth"]["api_tokens"][0]
    session.http = request.build_opener(request.ProxyHandler({}))
    database = (root / "state" / "library.db").resolve(strict=True)
    if str(database) != cfg["db"]["path"] or database.parent != root / "state":
        raise RuntimeError("Unexpected session database")
    with sqlite3.connect(database) as db:
        if db.execute("PRAGMA integrity_check").fetchall() != [("ok",)]:
            raise RuntimeError("Session database did not recover")
    db.close()
    with session.run(binary):
        uri = "/api/v1/torrents/" + record["hash"]
        if (
            session.call("/api/v1/torrents")["total"] != 1
            or Path(session.call(uri)["save_path"]) != target
        ):
            raise RuntimeError("Missing, duplicate or redirected session")
        verify(session, uri)
    print(
        "PASS restored session, SQLite integrity, payload digest and full piece recheck",
        flush=True,
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase", choices=("arm", "recover", "transfer"))
    parser.add_argument("daemon", type=Path)
    parser.add_argument(
        "local", type=Path, help="New private non-network session directory"
    )
    parser.add_argument("share", type=Path, help="Existing disposable NFS or SMB mount")
    parser.add_argument(
        "--live",
        action="store_true",
        help="Keep the client running. Create LOCAL/restored only after the lab server returns.",
    )
    args = parser.parse_args()
    if args.live and args.phase != "arm":
        parser.error("--live is only valid during arm")
    if not os.path.ismount(args.share) or args.share.resolve() == Path("/"):
        parser.error("Expected a separate mounted test volume")
    if os.stat(args.local.resolve().parent).st_dev == os.stat(args.share).st_dev:
        parser.error("Keep the test session on a different filesystem")
    os.umask(0o077)
    arguments = (
        args.daemon.resolve(strict=True),
        args.local.resolve(),
        args.share.resolve(strict=True),
    )
    if args.phase == "arm":
        arm(*arguments, live=args.live)
    elif args.phase == "transfer":
        transfer(*arguments)
    else:
        recover(*arguments)
