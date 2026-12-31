"""One explicitly selected swarm per worker. No directory or batch apply."""
import argparse
import contextlib
from concurrent.futures import ThreadPoolExecutor
import fcntl
import json
import os
from pathlib import Path
from urllib.parse import urlsplit
import secrets
import signal
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time

import libtorrent as lt
from sources import Clients, require
from transport import Listener, Tracker


def component(raw):
    s = raw.decode("utf-8")
    require(s not in ("", ".", "..") and "/" not in s and "\\" not in s, "invalid component")
    return s


def approved_tier(cfg, tiers):
    if len(tiers) != 1 or not tiers[0]:
        return False
    if len(tiers[0]) == 1:
        return True
    # Explicitly approved aliases only. Never announce to a fallback or
    # merge distinct tracker credentials into a single registration.
    if len(tiers[0]) != 2 or not cfg.get("mirror_hosts"):
        return False
    first, second = (urlsplit(raw.decode()) for raw in tiers[0])
    return (first.scheme == "https" and second.scheme in ("http", "https")
            and first.hostname != second.hostname
            and {first.hostname, second.hostname} == set(cfg["mirror_hosts"])
            and first.path == second.path and first.query == second.query
            and all(not u.username and not u.password and not u.fragment
                    and u.port in (None, 443 if u.scheme == "https" else 80)
                    for u in (first, second)))


def prepare(cfg):
    path = Path(cfg["torrent"])
    require(path.is_file() and not path.is_symlink() and path.stat().st_size <= 67108864,
            "unavailable metainfo")
    data = path.read_bytes()
    torrent = lt.bdecode(data)
    info = torrent[b"info"]
    key = str(lt.torrent_info(data).info_hashes().v1)
    require(key == cfg["hash"] and b"meta version" not in info and
            lt.bencode(torrent) == data, "require canonical v1 metainfo with matching full identity")
    require(not any(k in torrent for k in (b"url-list", b"httpseeds")), "web seeds require review")
    name = component(info[b"name"])
    layout = [(name, info[b"length"])] if b"length" in info else [
        ("/".join([name] + [component(p) for p in file[b"path"]]), file[b"length"])
        for file in info[b"files"]]
    tiers = torrent.get(b"announce-list") or ([[torrent[b"announce"]]] if torrent.get(b"announce") else [])
    if cfg["source"] == "qb" and not tiers:
        resume = path.with_suffix(".fastresume")
        require(resume.is_file() and not resume.is_symlink() and resume.stat().st_size <= 67108864,
                "missing tracker sidecar")
        tiers = lt.bdecode(resume.read_bytes())[b"trackers"]
        torrent[b"announce"] = tiers[0][0]
        torrent[b"announce-list"] = tiers
    require(approved_tier(cfg, tiers) and torrent.get(b"announce") == tiers[0][0],
            "multiple or ambiguous trackers require review")
    return lt.bencode(torrent), layout, tiers[0][0].decode(), len(info[b"pieces"]) // 20


def absent(cfg):
    if cfg.get("fixture") and "target" not in cfg:
        return
    target = Path(cfg["target"]).resolve(strict=True)
    with contextlib.closing(sqlite3.connect(target.as_uri() + "?mode=ro", uri=True)) as db:
        found = db.execute("SELECT 1 FROM torrents WHERE info_hash=? COLLATE NOCASE LIMIT 1",
                           (cfg["hash"],)).fetchone()
        require(not found, "protected destination registration")
    require(not (target.parent / "torrents" / (cfg["hash"] + ".torrent")).exists(),
            "protected destination metadata")


def source_view(cfg, layout, restore=False):
    # Resolve both views independently. Rollback is automatic only if the
    # original client also cannot write any of the files.
    for name, _ in layout:
        source = Path(cfg.get("mapped_source", cfg["client_path"])) / name
        if cfg.get("client_view"):
            source = Path(cfg["client_view"]) / source.relative_to("/")
        require(source.samefile(Path(cfg["payload"]) / name), "different physical source file")
        if restore:
            require(cfg.get("fixture") or (cfg.get("client_view") and not cfg.get("mapped_source")), "missing client mount view")
            require(os.statvfs(source).f_flag & os.ST_RDONLY, "source can repair payload")


class Session:
    def __init__(self, cfg, mode, operation):
        self.cfg = cfg
        self.mode = mode
        self.operation = operation
        self.client = Clients(cfg, cfg["hash"])
        self.originally_active = "stopped_sources" not in cfg
        if not self.originally_active:
            actual = ["QBittorrent"] if self.client.qb else ["RTorrent"]
            if self.client.paired:
                actual.insert(0, "RTorrent")
            require(cfg["stopped_sources"] == actual, "stopped owners do not match source configuration")
        self.raw, self.layout, url, pieces = prepare(cfg)
        self.trackers = [url]
        if cfg.get("mirror_hosts"):
            tiers = lt.bdecode(self.raw).get(b"announce-list")
            if tiers:
                self.trackers = [value.decode() for value in tiers[0]]
        peer = cfg.get("peer_id") or b"-TN0100-" + secrets.token_bytes(12)
        require(len(peer) == 20, "invalid peer identity")
        self.tracker = Tracker(url, cfg, peer)
        self.listener = Listener(cfg, pieces, peer, self.exchange) if mode in ("handoff", "resume") else None
        self.lock = threading.Lock()
        self.announced = False
        self.proc = None
        self.stopping = False

    def confirm(self, active):
        absent(self.cfg)
        source_view(self.cfg, self.layout)
        if self.client.paired:
            # Both path namespaces must identify precisely the reserved
            # inodes. A matching filename and tracker are not enough.
            for name, _ in self.layout:
                path = Path(self.client.paired) / name
                if self.cfg.get("paired_view"):
                    path = Path(self.cfg["paired_view"]) / path.relative_to("/")
                require(path.samefile(self.client.path / name), "different paired source file")
        self.client.validate(active, self.layout, self.trackers)

    def exchange(self, text):
        with self.lock:
            self.write(text)
            return self.read()

    def write(self, text):
        self.proc.stdin.write(text + "\n")
        self.proc.stdin.flush()

    def read(self):
        value = self.proc.stdout.readline(65536)
        require(value.endswith("\n"), "worker stopped")
        return value.strip()

    def start(self):
        cfg = self.cfg
        state = Path(cfg["state"]).resolve(strict=True)
        require(not state.is_relative_to(self.client.path) and not self.client.path.is_relative_to(state),
                "journal and payload must be separate")
        require(state.stat().st_mode & 0o077 == 0, "private journal directory required")
        source = state / (self.operation + ".torrent")
        if self.mode == "resume":
            require(source.read_bytes() == self.raw, "original metainfo changed")
        else:
            with source.open("xb") as f:
                f.write(self.raw)
                f.flush()
                os.fsync(f.fileno())
        exe = Path(__file__).resolve().with_name("tng-seed-worker")
        args = ["bwrap", "--die-with-parent", "--unshare-net", "--unshare-pid",
                "--ro-bind", "/usr", "/usr", "--symlink", "usr/lib", "/lib",
                "--symlink", "usr/lib", "/lib64", "--dev", "/dev", "--proc", "/proc",
                "--ro-bind", str(exe), "/worker", "--ro-bind", str(source), "/source.torrent",
                "--ro-bind", str(self.client.path), "/seed", "--bind", str(state), "/journal",
                "--cap-drop", "ALL", "--", "/worker"]
        self.proc = subprocess.Popen(args, text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        owner = dict(client="QBittorrent" if self.client.qb else "RTorrent", id=cfg["hash"],
                     was_active=True, forced=False, automatic=False)
        owners = [owner]
        if self.client.paired:
            owners.append(dict(owner, client="RTorrent", was_active=not self.cfg.get("legacy_drain", False)))
        if "stopped_sources" in cfg:
            clients = cfg["stopped_sources"]
            require(clients in (["RTorrent"], ["QBittorrent"], ["RTorrent", "QBittorrent"]),
                    "invalid stopped owners")
            owners = [dict(owner, client=client, was_active=False) for client in clients]
        self.write(json.dumps(dict(operation=self.operation, owners=owners, hash=cfg["hash"],
                                   resume=self.mode == "resume", verify_only=self.mode == "verify")))

    def run(self):
        self.confirm(self.originally_active and self.mode != "resume")
        if self.mode == "inspect":
            print("source and target inspection passed; no handoff")
            return
        if self.mode == "verify":
            with tempfile.TemporaryDirectory(dir=self.cfg["state"]) as work:
                self.cfg["state"] = work
                self.start()
                require(self.read() == "verified" and self.proc.wait(5) == 0, "verification failed")
                self.confirm(self.originally_active)
                print("verified without changing client state")
            return
        self.start()
        while True:
            action = self.read()
            reply = "ok"
            print(action, flush=True)
            if action == "exclusive":
                self.confirm(self.originally_active)
            elif action == "stop":
                # The worker has fully verified the payload and reserved
                # every inode and hash before requesting either stop.
                self.confirm(self.originally_active)
                require(not self.stopping, "cancelled before stop")
                self.drain_sources()
            elif action in ("absent", "inactive"):
                self.confirm(False)
            elif action == "announce":
                self.confirm(False)
                require(not self.stopping, "cancelled before announce")
                self.listener.arm()
                self.announced = self.tracker.announce("started", 0)
                if not self.announced:
                    reply = "rejected"
            elif action == "drain":
                self.listener.close()
                self.withdraw()
            elif action == "restore_safe":
                require(self.originally_active and not self.client.paired, "hold for owner reconciliation")
                self.confirm(False)
                source_view(self.cfg, self.layout, restore=True)
            elif action == "restore":
                require(self.originally_active and not self.client.paired, "hold for owner reconciliation")
                self.confirm(False)
                source_view(self.cfg, self.layout, restore=True)
                self.client.change(True)
                self.confirm(True)
            elif action == "restored":
                return
            elif action == "ready":
                return self.serve()
            else:
                raise RuntimeError("unknown worker request")
            self.write(reply)

    def drain_sources(self):
        require(not self.client.paired or self.client.drained, "paired handoff requires supervisor")
        if self.originally_active:
            self.client.change(False)
        self.confirm(False)

    def serve(self):
        # Lease renewal stays on the controller thread. Join the bounded
        # tracker task before withdrawal to prevent a late re-announce.
        with ThreadPoolExecutor(max_workers=1) as pool:
            self.serve_until_stop(pool)

    def serve_until_stop(self, pool):
        pending = None
        renew = time.monotonic() + self.tracker.interval
        check = 0
        try:
            while not self.stopping:
                now = time.monotonic()
                if now >= check:
                    self.confirm(False)
                    require(self.exchange("check") == "ok", "payload verification lost")
                    self.listener.renew()
                    self.heartbeat()
                    check = now + 2
                if pending is not None and pending.done():
                    require(pending.result(), "tracker rejected")
                    pending = None
                    renew = time.monotonic() + self.tracker.interval
                if pending is None and now >= renew:
                    pending = pool.submit(self.tracker.announce, "", self.listener.uploaded)
                if pending is not None:
                    require(now - renew < 30, "tracker renewal overdue")
                self.listener.tick()
        except Exception:
            self.listener.close()
            if self.proc.poll() is None:
                self.exchange("freeze")
            raise
        self.listener.close()
        self.write("quit")

    def heartbeat(self):
        """Optional supervisor hook after checking every lease condition."""

    def withdraw(self):
        if self.announced:
            self.announced = False
            self.tracker.announce("stopped", self.listener.uploaded)

    def close(self):
        if self.listener:
            self.listener.close()
        if self.proc:
            with contextlib.suppress(BrokenPipeError):
                self.proc.stdin.close()
            try:
                self.proc.wait(5)
            except subprocess.TimeoutExpired:
                self.proc.terminate()
                self.proc.wait()
        self.withdraw()


def main():
    os.umask(0o077)
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("config", type=Path)
    p.add_argument("--mode", choices=("inspect", "verify", "handoff", "resume"), default="inspect")
    p.add_argument("--operation")
    p.add_argument("--confirm-hash")
    args = p.parse_args()
    cfg = json.loads(args.config.read_bytes())
    require(cfg["source"] in ("qb", "rt"), "invalid source")
    require(len(cfg["hash"]) == 40 and all(c in "0123456789abcdef" for c in cfg["hash"]), "invalid hash")
    require(args.mode in ("inspect", "verify") or args.confirm_hash == cfg["hash"], "confirm exact swarm")
    require(args.mode != "resume" or args.operation, "missing operation ID")
    operation = args.operation or secrets.token_hex(16)
    require(len(operation) == 32 and all(c in "0123456789abcdef" for c in operation), "bad operation ID")
    print("operation", operation, flush=True)
    with (Path(cfg["state"]) / (cfg["hash"] + ".controller")).open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        session = Session(cfg, args.mode, operation)
        def stop(*_):
            session.stopping = True
        signal.signal(signal.SIGTERM, stop)
        try:
            session.run()
        finally:
            session.close()


if __name__ == "__main__":
    try:
        main()
    except Exception as exc:
        # Diagnostics must never print private tracker paths, passkeys or credentials.
        print("held:", str(exc) if type(exc) is RuntimeError else type(exc).__name__, file=sys.stderr)
        sys.exit(1)
