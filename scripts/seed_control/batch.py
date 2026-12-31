"""Local supervisor for one read-only pool. Only explicit, single-use orders can stop a source."""
import contextlib
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import signal
import sqlite3
import threading
import time

from controller import Session, absent, prepare
from sources import require, rpc
from transport import Hub


def publish(path, data):
    name = path.with_suffix(".new")
    with name.open("w") as f:
        json.dump(data, f)
        f.flush()
        os.fsync(f.fileno())
    name.replace(path)
    fd = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


class Owners:
    def __init__(self, path):
        self.path = path
        self.lock = threading.Lock()
        self.expiry = 0

    def list(self):
        with self.lock:
            if time.monotonic() >= self.expiry:
                self.items = {h.lower() for h in rpc(self.path, "download_list", "", "main")}
                self.expiry = time.monotonic() + 1
            return self.items


class Managed(Session):
    def __init__(self, cfg, mode, operation, owners, status):
        super().__init__(cfg, mode, operation)
        self.owners = owners
        self.status = status
        self.ready = threading.Event()
        self.finished = threading.Event()
        self.next_full = 0
        self.failed = False

    def confirm(self, active):
        # Daemon shutdown briefly removes SQLite WAL sidecars on a read-only
        # view. Suspend the lease until a fresh database and owner check pass.
        deadline = time.monotonic() + 45
        while True:
            try:
                self.check_owners(active)
                return
            except (sqlite3.OperationalError, TimeoutError, ConnectionError):
                self.listener.allowed_until = 0
                self.next_full = 0
                if self.stopping or time.monotonic() >= deadline:
                    raise
                time.sleep(1)

    def check_owners(self, active):
        if not self.ready.is_set() or time.monotonic() >= self.next_full:
            super().confirm(active)
            self.next_full = time.monotonic() + 60
        else:
            absent(self.cfg)
            require(self.client.state() == active and (self.client.paired or self.client.key not in self.owners.list()),
                    "ownership changed")

    def heartbeat(self):
        require(not self.cfg["hub"].closed and self.announced, "tracker or listener unavailable")
        self.ready.set()

    def run(self):
        if self.client.paired:
            marker = Path(self.cfg["state"]) / (self.operation + ".pair")
            record = dict(hash=self.client.key, operation=self.operation, path=self.client.paired,
                          primary="QBittorrent", duplicate="RTorrent", originally_active=True)
            if self.mode == "handoff":
                self.confirm(True)
                require(not marker.exists() and not self.stopping, "duplicate drain cancelled")
                publish(marker, dict(record, phase="stop_duplicate"))
                self.client.drain_duplicate()
                self.confirm(True)
                publish(marker, dict(record, phase="duplicate_stopped"))
            else:
                require(self.mode == "resume" and json.loads(marker.read_bytes()) ==
                        dict(record, phase="duplicate_stopped"), "missing duplicate receipt")
                self.client.drained = True
        super().run()

    def execute(self):
        try:
            with (Path(self.cfg["state"]) / (self.client.key + ".controller")).open("a") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                self.run()
        except Exception as error:
            self.failed = True
            print("held", self.operation, str(error) if type(error) is RuntimeError else type(error).__name__, flush=True)
        finally:
            self.finished.set()
            with contextlib.suppress(Exception):
                self.close()


def phase(db, operation):
    if not db.exists():
        return None
    with contextlib.closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as conn:
        row = conn.execute("SELECT json_extract(body,'$.phase') FROM operations WHERE id=?",
                           (operation,)).fetchone()
        return row[0] if row else None


def check_capacity(limit, occupied):
    require(type(limit) is int and 1 <= limit <= 256 and occupied < limit,
            "seed session limit reached or invalid")


def run(base, scgi, address, user_agent, prefix, hosts, config_for, *, limit=30, extension=None):
    check_capacity(limit, 0)
    os.umask(0o077)
    state = base / "seed-state"
    status = base / "seed-status"
    lock = (state / "supervisor.lock").open("a")
    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    hub = Hub(address)
    threading.Thread(target=hub.run, daemon=True).start()
    owners = Owners(scgi)
    peer = prefix + secrets.token_bytes(12)
    sessions = {}
    stop = threading.Event()
    signal.signal(signal.SIGTERM, lambda *_: stop.set())
    signal.signal(signal.SIGINT, lambda *_: stop.set())
    if extension is not None:
        extension.start(hub, peer, stop)
    orders = state / "orders"
    done = state / "accepted"
    db = state / "ownership.sqlite"
    pending = []
    for path in sorted(done.glob("*.json")):
        order = json.loads(path.read_bytes())
        current = phase(db, order["operation"])
        marker = state / ("reconcile-" + order["operation"])
        if current == "Committed":
            pending.append(order)
        elif current == "Frozen" and marker.is_file():
            marker.unlink()
            pending.append(order)
    pending.sort(key=lambda o: (state / (o["operation"] + ".torrent")).stat().st_size)

    def start(order, mode):
        key, operation = order["hash"], order["operation"]
        require(re.fullmatch("[0-9a-f]{40}", key) and re.fullmatch("[0-9a-f]{32}", operation)
                and key not in sessions, "invalid or duplicate order")
        check_capacity(limit, len(sessions))
        cfg = config_for(key, scgi)
        require(cfg["tracker_host"] in hosts and cfg["source"] == "qb", "unapproved tracker or owner")
        cfg.update(hub=hub, listen=address[0], port=address[1], user_agent=user_agent, peer_id=peer)
        raw, layout, _, _ = prepare(cfg)
        if "paired_path" in order:
            require(order["paired_path"] == cfg.get("approved_pair") and order["paired_path"],
                    "unapproved paired mapping")
            cfg["paired_path"] = order["paired_path"]
        require(hashlib.sha256(raw).hexdigest() == order["sha256"] and
                cfg["payload"] == order["payload"], "changed swarm or mapping")
        require(all((Path(cfg["payload"]) / name).stat().st_ctime_ns <= order["checked_ns"]
                    for name, _ in layout), "changed file generation")
        if mode == "handoff":
            require(0 <= time.time() - order["issued"] <= 900, "expired handoff")
            require(phase(db, operation) is None, "operation already recorded")
            require(not (done / (key + ".json")).exists(), "already attempted")
            publish(done / (key + ".json"), order)
        session = Managed(cfg, mode, operation, owners, status)
        sessions[key] = session
        print(mode, operation, flush=True)
        threading.Thread(target=session.execute, daemon=True).start()

    try:
        while not stop.is_set():
            active = extension.active() if extension is not None else {}
            busy = False
            for key, session in sessions.items():
                if session.finished.is_set():
                    continue
                if not session.ready.is_set():
                    busy = True
                elif not session.listener.closed and session.listener.allowed_until > time.monotonic():
                    active[key] = session.listener.uploaded
            publish(status / "active.json", dict(at=int(time.time()), active=active))
            if not busy and not hub.closed:
                if pending:
                    order = pending.pop(0)
                    try:
                        start(order, "resume")
                    except Exception as error:
                        print("resume held", order["operation"], type(error).__name__, flush=True)
                elif not any(s.failed for s in sessions.values()):
                    for path in sorted(orders.glob("*.json")):
                        try:
                            order = json.loads(path.read_bytes())
                            require(path.stem == order["hash"], "order mismatch")
                            start(order, "handoff")
                        except Exception as error:
                            print("order held", str(error) if type(error) is RuntimeError else type(error).__name__, flush=True)
                        finally:
                            path.rename(path.with_suffix(".processed"))
                        break
            stop.wait(1)
    finally:
        stop.set()
        hub.close()
        for session in sessions.values():
            session.stopping = True
        publish(status / "active.json", dict(at=int(time.time()), active={}))
        until = time.monotonic() + 20
        for session in sessions.values():
            session.finished.wait(max(0, until - time.monotonic()))
