"""Exercise an isolated observer, including a real unguarded failure."""

import os
import socket
import struct
import tempfile
import unittest
from contextlib import ExitStack
from pathlib import Path
from unittest.mock import Mock, patch
from urllib.error import URLError

from practice_download import Session
from qualify_provider import Observer, UDPObserver, exercise, require_offline
from tng_ops import API


class Provider(unittest.TestCase):
    def test_offline_requires_refusal(self):
        require_offline(Mock(side_effect=URLError(ConnectionRefusedError())))
        with self.assertRaises(URLError):
            require_offline(Mock(side_effect=URLError(TimeoutError())))
        with self.assertRaises(RuntimeError):
            require_offline(Mock(return_value={}))

    def test_source_and_missing_positive_controls(self):
        with Observer(("127.0.0.1", 0), ["127.0.0.1"]) as server:
            server.routes["/a"] = (bytes(20), "before")
            self.assertFalse(server.observe("/a", bytes(10), "127.0.0.1"))
            with self.assertRaisesRegex(RuntimeError, "No fresh"):
                server.check(True)
            self.assertTrue(server.observe("/a", bytes(20), "127.0.0.1"))
            server.check(True)
            server.phase = "after"
            server.observe("/a", bytes(20), "127.0.0.1")
            with self.assertRaisesRegex(RuntimeError, "No fresh"):
                server.check(True)
            server.observe("/a", bytes(20), "127.0.0.2")
            with self.assertRaisesRegex(RuntimeError, "Unexpected"):
                server.check()

    def test_udp_requires_valid_handshake_hash_and_source(self):
        with UDPObserver(("127.0.0.1", 0), ["127.0.0.1"]) as server:
            digest = b"a" * 20
            client = ("127.0.0.1", 10001)
            server.routes[digest] = (digest, "before")
            start = struct.pack("!QII", 0x41727101980, 0, 22)
            self.assertIsNone(server.response(start[:-1], client))
            self.assertIsNone(server.response(bytes(16), client))
            with patch("qualify_provider.time.monotonic", return_value=120):
                response = server.response(start, client)
            self.assertEqual(response[:8], struct.pack("!II", 0, 22))
            announce = response[8:] + struct.pack("!II", 1, 23) + digest + bytes(62)
            with patch("qualify_provider.time.monotonic", return_value=180):
                for bad in (
                    announce[:-1],
                    announce + b"x",
                    announce.replace(digest, b"x" * 20),
                ):
                    self.assertIsNone(server.response(bad, client))
                self.assertIsNone(server.response(announce, (client[0], 10002)))
                with self.assertRaisesRegex(RuntimeError, "No fresh"):
                    server.check(True)
                self.assertEqual(
                    server.response(announce, client),
                    struct.pack("!IIIII", 1, 23, 30, 0, 0),
                )
                server.check(True)
            with patch("qualify_provider.time.monotonic", return_value=240):
                self.assertIsNone(server.response(announce, client))
            server.phase = "down"
            server.response(start, client)
            with self.assertRaisesRegex(RuntimeError, "Unexpected"):
                server.check()
            self.assertEqual(server.counts, {"before": 1, "down": 0, "after": 0})

    def test_changed_route_invalidates_run_even_when_cookie_is_lost(self):
        with UDPObserver(("127.0.0.1", 0), ["127.0.0.1"]) as server:
            digest = b"x" * 20
            server.routes[digest] = (digest, "before")
            request = struct.pack("!QII", 0x41727101980, 0, 1)
            reply = server.response(request, ("127.0.0.1", 10001))
            announce = reply[8:] + struct.pack("!II", 1, 2) + digest + bytes(62)
            self.assertIsNone(server.response(announce, ("127.0.0.2", 10001)))
            with self.assertRaisesRegex(RuntimeError, "Unexpected"):
                server.check()
            self.assertEqual(server.counts["before"], 0)

    def test_early_tcp_connection_is_seen_before_http_request(self):
        with Observer(("127.0.0.1", 0), ["127.0.0.1"]) as server:
            server.phase = "down"
            with socket.create_connection(server.server_address, timeout=2):
                conn, _ = server.get_request()
                conn.close()
            with self.assertRaisesRegex(RuntimeError, "Unexpected"):
                server.check()
            self.assertEqual(server.counts["down"], 0)

    @unittest.skipUnless(os.environ.get("TORRENTNGD_BIN"), "build the native daemon")
    def test_udp_shutdown_and_reconnection(self):
        for host in ("127.0.0.1", "::1"):
            if host == "::1":
                if not socket.has_ipv6:
                    continue
                with socket.socket(socket.AF_INET6, socket.SOCK_DGRAM) as probe:
                    try:
                        probe.bind((host, 0))
                    except OSError:
                        continue
            with (
                self.subTest(host=host),
                tempfile.TemporaryDirectory() as root,
                ExitStack() as processes,
            ):
                session = Session(Path(root))

                def start(session=session):
                    processes.enter_context(session.run(os.environ["TORRENTNGD_BIN"]))

                def change(prompt):
                    if prompt.startswith("Disconnect"):
                        processes.close()
                        return "down"
                    start()
                    return "after"

                start()
                api = API(f"http://127.0.0.1:{session.api_port}", session.token)
                server = UDPObserver((host, 0), [host])
                addr = f"[{host}]" if ":" in host else host
                origin = f"udp://{addr}:{server.server_address[1]}"
                counts = exercise(
                    api,
                    server,
                    origin,
                    str(session.data),
                    seconds=2,
                    prompt=change,
                    expect_stop=True,
                )
                self.assertGreater(counts["before"], 0)
                self.assertGreater(counts["after"], 0)
                self.assertEqual(counts["down"], 0)
                self.assertEqual(api("/api/v1/torrents")["total"], 0)

    @unittest.skipUnless(os.environ.get("TORRENTNGD_BIN"), "build the native daemon")
    def test_real_unguarded_announce_is_detected_and_cleaned_up(self):
        for kind, scheme in [(Observer, "http"), (UDPObserver, "udp")]:
            with self.subTest(transport=scheme), tempfile.TemporaryDirectory() as root:
                session = Session(Path(root))
                with session.run(os.environ["TORRENTNGD_BIN"]):
                    api = API(f"http://127.0.0.1:{session.api_port}", session.token)
                    server = kind(("127.0.0.1", 0), ["127.0.0.1"])
                    origin = f"{scheme}://127.0.0.1:{server.server_address[1]}"
                    with self.assertRaisesRegex(RuntimeError, "Unexpected"):
                        exercise(
                            api,
                            server,
                            origin,
                            str(session.data),
                            seconds=3,
                            prompt=lambda _: "down",
                        )
                    self.assertGreater(server.counts["before"], 0)
                    self.assertGreater(server.counts["down"], 0)
                    self.assertEqual(api("/api/v1/torrents")["total"], 0)
