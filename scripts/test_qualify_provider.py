"""Exercise an isolated observer, including a real unguarded failure."""

import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock
from urllib.error import URLError

from practice_download import Session
from qualify_provider import Observer, exercise, require_offline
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

    @unittest.skipUnless(os.environ.get("TORRENTNGD_BIN"), "build the native daemon")
    def test_real_unguarded_announce_is_detected_and_cleaned_up(self):
        with tempfile.TemporaryDirectory() as root:
            session = Session(Path(root))
            with session.run(os.environ["TORRENTNGD_BIN"]):
                api = API(f"http://127.0.0.1:{session.api_port}", session.token)
                server = Observer(("127.0.0.1", 0), ["127.0.0.1"])
                origin = f"http://127.0.0.1:{server.server_port}"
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
