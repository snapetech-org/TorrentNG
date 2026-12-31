"""Bounded BEP 3 upload listener. No peer discovery, outgoing peers or web seeds."""
import http.client
import ipaddress
import json
import os
import socket
import ssl
import struct
import threading
import time
from urllib.parse import urlencode, urlsplit

import libtorrent as lt
from sources import require

PROTOCOL = b"\x13BitTorrent protocol"


def bind_interface(sock, interface):
    if interface is None:
        return
    require(interface and hasattr(socket, "SO_BINDTODEVICE") and "\x00" not in interface
            and len(interface.encode()) < 16, "invalid or unsupported protected interface")
    require(socket.if_nametoindex(interface) > 0, "protected interface unavailable")
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_BINDTODEVICE, interface.encode() + b"\0")


def listener_socket(address, interface):
    sock = socket.socket(socket.AF_INET6 if ":" in address[0] else socket.AF_INET, socket.SOCK_STREAM)
    try:
        bind_interface(sock, interface)
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        sock.bind(address)
        return sock
    except BaseException:
        sock.close()
        raise


class Tracker:
    def __init__(self, url, cfg, peer):
        self.url = urlsplit(url)
        self.peer = peer
        self.key = bytes.fromhex(cfg["hash"])
        self.port = cfg["port"]
        self.host = self.url.hostname
        self.user_agent = cfg.get("user_agent", "TorrentNG/0.1.0")
        self.fixture = cfg.get("fixture", False)
        require(self.host == cfg["tracker_host"] and not self.url.username and
                not self.url.password and not self.url.fragment, "unapproved tracker")
        if self.fixture:
            require(self.host == cfg["listen"] == "127.0.0.1" and self.url.scheme == "http",
                    "fixture requires loopback tracker and listener")
        else:
            require(self.url.scheme == "https" and self.url.port in (None, 443), "HTTPS required")
        self.interface = os.environ.get("TORRENTNG_SEED_INTERFACE")
        self.pinned = None
        if self.interface is not None:
            # Never resolve a private tracker through the host resolver
            # while interface routing is enforced. Preserve TLS SNI.
            hosts = json.loads(os.environ.get("TORRENTNG_SEED_TRACKER_ADDRESSES", "{}"))
            require(isinstance(hosts, dict) and self.host in hosts and isinstance(hosts[self.host], str),
                    "protected tracker requires a pinned address")
            self.pinned = ipaddress.ip_address(hosts[self.host])
            require(self.pinned.is_global or self.fixture and self.pinned.is_loopback,
                    "unapproved tracker address")
            with socket.socket() as probe:
                bind_interface(probe, self.interface)
        self.interval = 1800

    def announce(self, event, uploaded):
        port = self.url.port or (80 if self.fixture else 443)
        if self.pinned is None:
            addresses = socket.getaddrinfo(self.host, port, type=socket.SOCK_STREAM)
            require(addresses and (self.fixture or all(ipaddress.ip_address(a[4][0]).is_global
                                                       for a in addresses)), "unsafe tracker address")
        conn = http.client.HTTPConnection(self.host, port, timeout=12)
        try:
            if self.pinned is None:
                conn.sock = socket.create_connection(addresses[0][4][:2], 12)
            else:
                conn.sock = socket.socket(socket.AF_INET6 if self.pinned.version == 6 else socket.AF_INET)
                bind_interface(conn.sock, self.interface)
                conn.sock.settimeout(12)
                conn.sock.connect((str(self.pinned), port))
            if not self.fixture:
                conn.sock = ssl.create_default_context().wrap_socket(conn.sock, server_hostname=self.host)
            fields = dict(info_hash=self.key, peer_id=self.peer, port=self.port, uploaded=uploaded,
                          downloaded=0, left=0, compact=1, numwant=0)
            if event:
                fields["event"] = event
            path = self.url.path or "/"
            path += "?" + (self.url.query + "&" if self.url.query else "") + urlencode(fields)
            conn.request("GET", path, headers={"User-Agent": self.user_agent})
            with conn.getresponse() as response:
                require(response.status == 200, "tracker did not confirm announce")
                data = response.read(1048577)
            require(len(data) <= 1048576, "oversized tracker response")
            result = lt.bdecode(data)
            require(isinstance(result, dict), "invalid tracker response")
            if b"failure reason" in result:
                return False
            interval = result.get(b"interval")
            require(type(interval) is int and interval > 0 and
                    (b"peers" in result or b"peers6" in result), "incomplete announce")
            self.interval = max(interval, result.get(b"min interval", 0), 60)
            return True
        finally:
            conn.close()


def receive(stream, length):
    block = stream.read(length)
    require(len(block) == length, "short peer message")
    return block


class UploadBudget:
    """Reserve payload time before a block read, shared by all hub routes."""
    def __init__(self, rate=None):
        self.rate = int(os.environ.get("TORRENTNG_SEED_UPLOAD_BPS", "0") if rate is None else rate)
        require(0 <= self.rate < 2**63, "invalid protected upload rate")
        self.lock = threading.Lock()
        self.available = 0.0

    def wait(self, size, allowed):
        require(0 < size <= 16384 and allowed(), "invalid or expired request")
        if not self.rate:
            return
        # Do not let cancelled peers reserve hours of future tokens.
        with self.lock:
            require(allowed(), "lease expired")
            due = max(self.available, time.monotonic()) + size / self.rate
            while time.monotonic() < due:
                time.sleep(max(0, min(.1, due - time.monotonic())))
                require(allowed(), "lease expired")
            self.available = time.monotonic()


class Listener:
    def __init__(self, cfg, pieces, peer, exchange):
        self.hub = cfg.get("hub")
        self.budget = self.hub.budget if self.hub else UploadBudget(cfg.get("upload_bytes_per_second"))
        self.count_lock = threading.Lock()
        if not self.hub:
            self.sock = listener_socket((cfg["listen"], cfg["port"]), os.environ.get("TORRENTNG_SEED_INTERFACE"))
            self.sock.settimeout(.4)
        self.key = bytes.fromhex(cfg["hash"])
        self.peer = peer
        self.exchange = exchange
        self.bitfield = bytearray(b"\xff" * ((pieces + 7) // 8))
        self.bitfield[-1] &= 255 << ((8 - pieces % 8) % 8)
        self.allowed_until = 0
        self.slots = threading.BoundedSemaphore(12)
        self.uploaded = 0
        self.closed = False

    def arm(self):
        if self.hub:
            self.hub.register(self)
        else:
            self.sock.listen(16)

    def renew(self):
        self.allowed_until = time.monotonic() + 5

    def close(self):
        self.closed = True
        self.allowed_until = 0
        if self.hub:
            self.hub.unregister(self)
        else:
            self.sock.close()

    def tick(self):
        if self.hub:
            time.sleep(.4)
            return
        try:
            client, _ = self.sock.accept()
        except TimeoutError:
            return
        if not self.slots.acquire(blocking=False):
            client.close()
            return
        threading.Thread(target=self.serve, args=(client,), daemon=True).start()

    def serve(self, client, hello=None):
        try:
            client.settimeout(12)
            with client, client.makefile("rb") as stream:
                hello = hello or receive(stream, 68)
                require(hello[:20] == PROTOCOL and hello[28:48] == self.key and
                        hello[48:] != self.peer, "wrong swarm")
                require(not self.closed and time.monotonic() < self.allowed_until, "lease expired")
                client.sendall(PROTOCOL + bytes(8) + self.key + self.peer +
                               struct.pack(">IB", len(self.bitfield) + 1, 5) + self.bitfield)
                interested = False
                while not self.closed and time.monotonic() < self.allowed_until:
                    size, = struct.unpack(">I", receive(stream, 4))
                    if not size:
                        continue
                    require(size <= max(13, len(self.bitfield) + 1), "oversized message")
                    frame = receive(stream, size)
                    if frame == b"\x02":
                        interested = True
                        client.sendall(b"\0\0\0\1\1")
                    elif frame == b"\x03":
                        return
                    elif frame[0] == 6 and size == 13 and interested:
                        size, = struct.unpack(">I", frame[9:13])
                        self.budget.wait(size, lambda: not self.closed and time.monotonic() < self.allowed_until)
                        reply = bytes.fromhex(self.exchange(frame.hex()))
                        require(len(reply) == size + 13 and reply[4:13] == b"\7" + frame[1:9] and not self.closed and
                                time.monotonic() < self.allowed_until, "upload no longer authorized")
                        client.settimeout(max(.001, self.allowed_until - time.monotonic()))
                        client.sendall(reply)
                        client.settimeout(12)
                        with self.count_lock:
                            self.uploaded += size
                    elif frame[0] not in (0, 1, 4, 5, 8):
                        return
        except (OSError, ValueError, RuntimeError):
            pass
        finally:
            self.slots.release()


class Hub:
    """One bounded inbound TCP port for all committed workers on a host."""
    def __init__(self, address, *, upload_bytes_per_second=None):
        self.budget = UploadBudget(upload_bytes_per_second)
        self.sock = listener_socket(address, os.environ.get("TORRENTNG_SEED_INTERFACE"))
        self.sock.listen(64)
        self.sock.settimeout(.5)
        self.routes = {}
        self.lock = threading.Lock()
        self.slots = threading.BoundedSemaphore(48)
        self.closed = False

    def register(self, listener):
        with self.lock:
            require(listener.key not in self.routes and not self.closed, "listener unavailable")
            self.routes[listener.key] = listener

    def unregister(self, listener):
        with self.lock:
            if self.routes.get(listener.key) is listener:
                del self.routes[listener.key]

    def run(self):
        while not self.closed:
            try:
                client, _ = self.sock.accept()
            except TimeoutError:
                continue
            except OSError:
                self.closed = True
                return
            if self.slots.acquire(blocking=False):
                threading.Thread(target=self.route, args=(client,), daemon=True).start()
            else:
                client.close()

    def route(self, client):
        try:
            with client:
                client.settimeout(5)
                with client.makefile("rb", buffering=0) as stream:
                    hello = bytearray()
                    while len(hello) < 68:
                        data = stream.read(68 - len(hello))
                        if not data:
                            return
                        hello.extend(data)
                if hello[:20] != PROTOCOL:
                    return
                with self.lock:
                    target = self.routes.get(bytes(hello[28:48]))
                if target and time.monotonic() < target.allowed_until and target.slots.acquire(False):
                    target.serve(client, bytes(hello))
        except OSError:
            pass
        finally:
            self.slots.release()

    def close(self):
        self.closed = True
        self.sock.close()
