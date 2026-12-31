"""Bounded BEP 3 upload listener. No peer discovery, outgoing peers or web seeds."""
import http.client
import ipaddress
import socket
import ssl
import struct
import threading
import time
from urllib.parse import urlencode, urlsplit

import libtorrent as lt
from sources import require

PROTOCOL = b"\x13BitTorrent protocol"


class Tracker:
    def __init__(self, url, cfg, peer):
        self.url = urlsplit(url)
        self.peer = peer
        self.key = bytes.fromhex(cfg["hash"])
        self.port = cfg["port"]
        self.host = self.url.hostname
        self.fixture = cfg.get("fixture", False)
        require(self.host == cfg["tracker_host"] and not self.url.username and
                not self.url.password and not self.url.fragment, "unapproved tracker")
        if self.fixture:
            require(self.host == cfg["listen"] == "127.0.0.1" and self.url.scheme == "http",
                    "fixture requires loopback tracker and listener")
        else:
            require(self.url.scheme == "https" and self.url.port in (None, 443), "HTTPS required")
        self.interval = 1800

    def announce(self, event, uploaded):
        port = self.url.port or (80 if self.fixture else 443)
        addresses = socket.getaddrinfo(self.host, port, type=socket.SOCK_STREAM)
        require(addresses and (self.fixture or all(ipaddress.ip_address(a[4][0]).is_global
                                                  for a in addresses)), "unsafe tracker address")
        conn = http.client.HTTPConnection(self.host, port, timeout=12)
        try:
            conn.sock = socket.create_connection(addresses[0][4][:2], 12)
            if not self.fixture:
                conn.sock = ssl.create_default_context().wrap_socket(conn.sock, server_hostname=self.host)
            fields = dict(info_hash=self.key, peer_id=self.peer, port=self.port, uploaded=uploaded,
                          downloaded=0, left=0, compact=1, numwant=0)
            if event:
                fields["event"] = event
            path = self.url.path or "/"
            path += "?" + (self.url.query + "&" if self.url.query else "") + urlencode(fields)
            conn.request("GET", path, headers={"User-Agent": "TorrentNG/0.1.0"})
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


class Listener:
    def __init__(self, cfg, pieces, peer, exchange):
        self.sock = socket.socket()
        self.sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.sock.bind((cfg["listen"], cfg["port"]))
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
        self.sock.listen(16)

    def renew(self):
        self.allowed_until = time.monotonic() + 5

    def close(self):
        self.closed = True
        self.allowed_until = 0
        self.sock.close()

    def tick(self):
        try:
            client, _ = self.sock.accept()
        except TimeoutError:
            return
        if not self.slots.acquire(blocking=False):
            client.close()
            return
        threading.Thread(target=self.serve, args=(client,), daemon=True).start()

    def serve(self, client):
        try:
            client.settimeout(12)
            with client, client.makefile("rb") as stream:
                hello = receive(stream, 68)
                require(hello[:20] == PROTOCOL and hello[28:48] == self.key and
                        hello[48:] != self.peer, "wrong swarm")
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
                        require(time.monotonic() < self.allowed_until, "lease expired")
                        reply = bytes.fromhex(self.exchange(frame.hex()))
                        require(reply[4:13] == b"\7" + frame[1:9] and not self.closed and
                                time.monotonic() < self.allowed_until, "upload no longer authorized")
                        client.sendall(reply)
                        self.uploaded += len(reply) - 13
                    elif frame[0] not in (0, 1, 4, 5, 8):
                        return
        except (OSError, ValueError, RuntimeError):
            pass
        finally:
            self.slots.release()
