"""Observe real torrent announces on an independent operator-owned test host."""

import argparse
import base64
import hashlib
import ipaddress
import secrets
import socket
import ssl
import threading
import time
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.error import HTTPError, URLError
from urllib.parse import unquote_to_bytes, urlsplit

from practice_download import encode
from tng_ops import V1, connect, connection_args


class Observer(HTTPServer):
    def __init__(self, address, expected, tls=None):
        self.expected = {ipaddress.ip_address(ip) for ip in expected}
        self.address_family = (
            socket.AF_INET6
            if ipaddress.ip_address(address[0]).version == 6
            else socket.AF_INET
        )
        if not self.expected or any(
            ip.version != ipaddress.ip_address(address[0]).version
            for ip in self.expected
        ):
            raise ValueError("Specify exact expected exit addresses for one family")
        self.tls = tls
        self.lock = threading.Lock()
        self.routes = {}
        self.phase = "before"
        self.counts = {"before": 0, "down": 0, "after": 0}
        self.unexpected = False
        super().__init__(address, Handler)

    def get_request(self):
        sock, address = super().get_request()
        sock.settimeout(4)
        if self.tls:
            try:
                sock = self.tls.wrap_socket(sock, server_side=True)
            except OSError:
                sock.close()
                raise
        return sock, address

    def handle_error(self, request, client_address):
        # Do not record IP addresses, info hashes or request URIs.
        with self.lock:
            self.unexpected = True

    def observe(self, path, info_hash, peer):
        with self.lock:
            route = self.routes.get(path)
            if not route or route[0] != info_hash:
                return False
            if ipaddress.ip_address(peer) not in self.expected or self.phase == "down":
                self.unexpected = True
            if route[1] == self.phase:
                self.counts[self.phase] += 1
            return True

    def check(self, require_contact=False):
        with self.lock:
            if self.unexpected:
                raise RuntimeError("Unexpected source or tracker traffic during outage")
            if require_contact and not self.counts[self.phase]:
                raise RuntimeError("No fresh announce from expected exit")


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        req = urlsplit(self.path)
        hashes = [
            unquote_to_bytes(item[10:].replace("+", " "))
            for item in req.query.split("&")
            if item.startswith("info_hash=")
        ]
        if len(hashes) != 1 or not self.server.observe(
            req.path, hashes[0], self.client_address[0]
        ):
            self.send_error(404)
            return
        data = encode({"interval": 30, "peers": b""})
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


@contextmanager
def listening(server):
    with server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield
        finally:
            server.shutdown()
            thread.join()


def submit(api, server, origin, folder, owned):
    nonce = secrets.token_hex(24)
    route = f"/{nonce}/announce"
    info = {
        "name": "tng-exit-" + nonce,
        "private": 1,
        "length": 16384,
        "piece length": 16384,
        "pieces": secrets.token_bytes(20),
    }
    expected = hashlib.sha1(encode(info), usedforsecurity=False).digest()
    with server.lock:
        server.routes[route] = (expected, server.phase)
    meta = encode({"announce": origin + route, "info": info})
    key = api(
        V1 + "/torrents",
        "POST",
        {
            "save_path": folder,
            "start": False,
            "torrent_b64": base64.b64encode(meta).decode(),
        },
    )["info_hash"]
    if key != expected.hex():
        raise RuntimeError("Unexpected test torrent identity")
    uri = V1 + "/torrents/" + key
    owned.append(uri)
    api(uri + "/start", "POST")


def require_offline(api):
    try:
        api("/health")
    except HTTPError:
        raise RuntimeError(
            "Unexpected reply while the daemon should be stopped"
        ) from None
    except URLError as exc:
        if isinstance(exc.reason, ConnectionRefusedError):
            return
        raise
    raise RuntimeError("Daemon still accessible during expected shutdown")


def exercise(api, server, origin, folder, seconds=30, prompt=input, expect_stop=False):
    owned = []
    with listening(server):
        if api(V1 + "/torrents?limit=1")["total"] != 0:
            raise ValueError("Requires a dedicated empty test daemon")
        try:
            for phase in ["before", "down", "after"]:
                if phase != "before":
                    action = "Disconnect" if phase == "down" else "Reconnect"
                    if (
                        prompt(
                            action
                            + " the test tunnel, then enter "
                            + phase
                            + " to confirm. "
                        )
                        != phase
                    ):
                        raise RuntimeError("Operator aborted")
                with server.lock:
                    server.phase = phase
                if phase == "down" and expect_stop:
                    require_offline(api)
                else:
                    submit(api, server, origin, folder, owned)
                deadline = time.monotonic() + seconds
                retry = time.monotonic() + 5
                while time.monotonic() < deadline:
                    time.sleep(0.2)
                    server.check()
                    if phase == "down" and time.monotonic() >= retry:
                        if expect_stop:
                            require_offline(api)
                        else:
                            api(owned[-1] + "/reannounce", "POST")
                        retry = time.monotonic() + 5
                server.check(phase != "down")
                print(phase, "completed", flush=True)
                if phase == "down":
                    # Keep watching for unexpected sources during reconnection.
                    with server.lock:
                        server.phase = "transition"
        finally:
            failures = 0
            for uri in reversed(owned):
                try:
                    api(uri + "?delete_files=false", "DELETE")
                except (OSError, ValueError):
                    failures += 1
            if failures:
                raise RuntimeError("Check the disposable session for leftover probes")
    server.check()
    return server.counts.copy()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    connection_args(parser)
    parser.add_argument("--bind", required=True, type=ipaddress.ip_address)
    parser.add_argument("--port", type=int, default=9443)
    parser.add_argument(
        "--origin",
        required=True,
        help="HTTPS tracker origin resolving directly to this host",
    )
    parser.add_argument(
        "--exit-ip", type=ipaddress.ip_address, action="append", required=True
    )
    parser.add_argument("--cert", required=True)
    parser.add_argument("--key", required=True)
    parser.add_argument("--test-folder", required=True)
    parser.add_argument(
        "--expect-stop",
        action="store_true",
        help="Require a refused direct API connection throughout the outage",
    )
    args = parser.parse_args()
    origin = urlsplit(args.origin)
    if (
        origin.scheme != "https"
        or not origin.hostname
        or origin.username is not None
        or origin.path
        or origin.query
        or origin.fragment
        or (origin.port or 443) != args.port
    ):
        parser.error(
            "Use a direct HTTPS origin on the listener port with no path or credentials"
        )
    if any(not ip.is_global or ip.is_multicast for ip in args.exit_ip):
        parser.error("Expected a public provider exit address")
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(args.cert, args.key)
    api = connect(args)
    server = Observer((str(args.bind), args.port), args.exit_ip, tls)
    counts = exercise(
        api, server, args.origin, args.test_folder, expect_stop=args.expect_stop
    )
    print(
        "PASS HTTPS tracker observations",
        "expected stop" if args.expect_stop else "active probes",
        counts,
    )


if __name__ == "__main__":
    main()
