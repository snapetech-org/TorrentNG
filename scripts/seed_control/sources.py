"""Exact-ID client control for a single isolated handoff."""
import http.client
import json
import socket
import time
from pathlib import Path
from urllib.parse import urlencode
from xml.sax.saxutils import escape
from defusedxml import ElementTree


def require(ok, reason):
    if not ok:
        raise RuntimeError(reason)


def wait_for(check, timeout=30):
    until = time.monotonic() + timeout
    while not check():
        require(time.monotonic() < until, "client did not confirm transition")
        time.sleep(.25)


def scalar(node):
    require(len(node) == 1, "invalid RPC value")
    value = node[0]
    if value.tag in ("int", "i4", "i8", "boolean"):
        return int(value.text)
    if value.tag == "array":
        return [scalar(child) for child in value.findall("./data/value")]
    require(value.tag == "string", "unexpected RPC result")
    return value.text or ""


def rpc(path, method, *args):
    params = "".join("<param><value><string>" + escape(x) + "</string></value></param>" for x in args)
    body = ("<methodCall><methodName>" + method + "</methodName><params>" +
            params + "</params></methodCall>").encode()
    headers = b"CONTENT_LENGTH\0" + str(len(body)).encode() + b"\0SCGI\0" + (
        b"1\0REQUEST_METHOD\0POST\0REQUEST_URI\0/RPC2\0")
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(15)
        client.connect(str(path))
        client.sendall(str(len(headers)).encode() + b":" + headers + b"," + body)
        with client.makefile("rb") as stream:
            data = stream.read(32 * 1024 * 1024)
    root = ElementTree.fromstring(data.split(b"\r\n\r\n", 1)[1], forbid_dtd=True)
    result = root.find("./params/param/value")
    require(result is not None, "RPC failed for " + method)
    return scalar(result)


class Clients:
    def __init__(self, config, infohash):
        self.cfg = config
        self.key = infohash
        self.qb = config["source"] == "qb"
        self.drained = False
        self.paired = config.get("paired_path")
        require(not self.paired or self.qb and Path(self.paired).is_absolute(), "bad paired owner")
        self.path = Path(config["payload"]).resolve(strict=True)
        self.source_path = Path(config["client_path"])
        require(self.source_path.is_absolute(), "absolute source path required")

    def web(self, route, post=False):
        conn = http.client.HTTPConnection("127.0.0.1", self.cfg["qb_port"], timeout=15)
        try:
            form = urlencode(dict(hashes=self.key)) if post else None
            conn.request("POST" if post else "GET", "/api/v2/" + route, body=form,
                         headers={"Content-Type": "application/x-www-form-urlencoded"})
            with conn.getresponse() as response:
                require(response.status == 200, "qBittorrent API unavailable")
                data = response.read(32 * 1024 * 1024)
                if post:
                    require(data.strip() in (b"", b"Ok."), "qBittorrent rejected request")
                    return None
                return json.loads(data)
        finally:
            conn.close()

    def rt(self, method, *args):
        return rpc(self.cfg["scgi"], method, *args)

    def state(self):
        rows = self.web("torrents/info?hashes=" + self.key)
        if self.qb:
            require(len(rows) == 1, "ambiguous qBittorrent owner")
            row = rows[0]
            require(row["hash"] == row["infohash_v1"] == self.key and
                    not row.get("infohash_v2") and row["amount_left"] == 0 and
                    row["progress"] == 1 and not row["auto_tmm"] and not row["force_start"] and
                    Path(row["save_path"]) == self.source_path, "qBittorrent ownership changed")
            require(row["state"] in ("uploading", "stalledUP", "stoppedUP", "pausedUP"),
                    "unsafe qBittorrent state")
            active = row["state"] in ("uploading", "stalledUP")
            if self.paired:
                require((active and not self.drained) == self.rt_state(), "paired sources disagree")
            return active
        require(not rows, "qBittorrent also owns this swarm")
        return self.rt_state()

    def rt_state(self):
        key = self.key.upper()
        require(self.rt("d.hash", key).lower() == self.key and self.rt("d.complete", key) == 1
                and self.rt("d.left_bytes", key) == 0 and not self.rt("d.hashing", key),
                "unsafe rTorrent state")
        active = self.rt("d.is_active", key)
        require(active == self.rt("d.state", key), "rTorrent is transitioning")
        return bool(active)

    def validate(self, active, layout, trackers):
        require(self.state() == active, "source ownership changed")
        key = self.key.upper()
        if self.qb:
            if self.paired:
                require(len(layout) == 1 and "/" not in layout[0][0] and
                        not self.rt("d.is_multi_file", key), "paired source must be a single file")
            else:
                require(all(h.lower() != self.key for h in self.rt("download_list", "", "main")),
                        "rTorrent also owns this swarm")
            files = self.web("torrents/files?hash=" + self.key)
            require([(f["name"], f["size"]) for f in files] == layout and
                    all(f["progress"] == 1 and f["priority"] > 0 for f in files),
                    "qBittorrent file selection changed")
            current = [x["url"] for x in self.web("torrents/trackers?hash=" + self.key)
                       if x["tier"] >= 0]
            require(current == trackers, "tracker configuration changed")
        if not self.qb or self.paired:
            base = Path(self.rt("d.base_path", key))
            expected = Path(self.paired or self.source_path) / Path(layout[0][0]).parts[0]
            if base == Path(".") and (not active or self.drained) and not self.rt("d.is_open", key):
                directory = Path(self.rt("d.directory", key))
                base = directory if self.rt("d.is_multi_file", key) else directory / expected.name
            require(base == expected, "rTorrent base path changed")
            files = self.rt("f.multicall", key, "", "f.path=", "f.size_bytes=", "f.priority=")
            prefix = base.name + "/" if self.rt("d.is_multi_file", key) else ""
            require([(prefix + name, length) for name, length, _ in files] == layout and
                    all(priority > 0 for _, _, priority in files), "rTorrent layout changed")
            current = [t[0] for t in self.rt("t.multicall", key, "", "t.url=")]
        require(current == trackers, "tracker configuration changed")
        for name, length in layout:
            file = self.path / name
            require(file.resolve(strict=True) == file and file.is_file() and
                    file.stat().st_size == length, "payload mapping mismatch")

    def drain_duplicate(self):
        require(self.paired and not self.drained and self.state(), "expected two active owners")
        self.rt("d.stop", self.key.upper())
        wait_for(lambda: not self.rt_state())
        self.drained = True
        require(self.state(), "primary source changed")

    def change(self, start):
        require(not self.paired or (self.drained and not start), "paired stop needs confirmed drain")
        require(self.state() != start, "unexpected source state")
        if self.qb:
            self.web("torrents/" + ("start" if start else "stop"), post=True)
        else:
            self.rt("d.start" if start else "d.stop", self.key.upper())
        wait_for(lambda: self.state() == start)
        time.sleep(.5)
        require(self.state() == start, "source state did not stabilize")
