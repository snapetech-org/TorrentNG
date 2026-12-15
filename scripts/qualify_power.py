"""Two-phase, isolated power interruption test. Never operates a power switch."""

import argparse
import hashlib
import json
import os
import secrets
import sqlite3
import time
import tomllib
from pathlib import Path
from urllib import request

from practice_download import Session, encode, wait_for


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


def arm(binary, root, share):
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
    data = secrets.token_bytes(4 * 1024 * 1024)
    file = target / "verified.bin"
    synced(file, data)
    piece = 16384
    info = {
        "name": file.name,
        "private": 1,
        "piece length": piece,
        "length": len(data),
        "pieces": b"".join(
            hashlib.sha1(data[i : i + piece], usedforsecurity=False).digest()
            for i in range(0, len(data), piece)
        ),
    }
    torrent = encode({"announce": "http://127.0.0.1:1/announce", "info": info})
    with session.run(binary):
        key = session.add(torrent)
        uri = "/api/v1/torrents/" + key
        verify(session, uri)
        synced(
            root / "checkpoint.json",
            json.dumps(
                {"name": name, "hash": key, "payload": hashlib.sha256(data).hexdigest()}
            ).encode(),
        )
        os.sync()
        with (target / "uncommitted.bin").open("xb", buffering=0) as work:
            end = time.monotonic() + 300
            while time.monotonic() < end:
                work.seek(0)
                work.write(data[:262144])
                if not (root / "ready").exists():
                    synced(root / "ready", b"armed")
                    print("TNG_POWER_READY", flush=True)
                time.sleep(0.1)
        raise RuntimeError("No interruption observed before deadline")


def recover(binary, root, share):
    if not (root / "ready").is_file():
        raise RuntimeError("Incomplete setup")
    record = json.loads((root / "checkpoint.json").read_text())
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
    parser.add_argument("phase", choices=("arm", "recover"))
    parser.add_argument("daemon", type=Path)
    parser.add_argument(
        "local", type=Path, help="New private non-network session directory"
    )
    parser.add_argument("share", type=Path, help="Existing disposable NFS or SMB mount")
    args = parser.parse_args()
    if not os.path.ismount(args.share) or args.share.resolve() == Path("/"):
        parser.error("Expected a separate mounted test volume")
    if os.stat(args.local.resolve().parent).st_dev == os.stat(args.share).st_dev:
        parser.error("Keep the test session on a different filesystem")
    os.umask(0o077)
    (arm if args.phase == "arm" else recover)(
        args.daemon.resolve(strict=True),
        args.local.resolve(),
        args.share.resolve(strict=True),
    )
