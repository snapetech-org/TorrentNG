"""Run python3 -B scripts/seed_control/test_controller.py with python-libtorrent."""
from pathlib import Path
import socket
import sqlite3
import struct
import tempfile
import threading
import unittest

import libtorrent as lt
from controller import absent, prepare, source_view
from sources import Clients
from transport import Listener, PROTOCOL, Tracker


class Controls(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.file = self.root / "test.torrent"
        self.info = {b"name": b"x", b"length": 1, b"piece length": 16384,
                     b"pieces": bytes.fromhex("11f6ad8ec52a2984abaafd7c3b516503785c2072")}
        self.file.write_bytes(lt.bencode({b"info": self.info}))
        self.url = b"https://tracker.invalid/announce"
        self.file.with_suffix(".fastresume").write_bytes(lt.bencode({b"trackers": [[self.url]]}))
        self.key = "01692ba668f0f246953995332b03d401e1052cac"
        self.cfg = dict(source="qb", hash=self.key, torrent=str(self.file),
                        payload=str(self.root), client_path=str(self.root),
                        target=str(self.root / "target.db"), port=0, listen="127.0.0.1",
                        tracker_host="tracker.invalid")

    def test_backup_sidecar_and_identity(self):
        raw, layout, url, pieces = prepare(self.cfg)
        self.assertEqual((layout, url, pieces), ([("x", 1)], self.url.decode(), 1))
        self.assertEqual(lt.bdecode(raw)[b"info"], self.info)
        with self.assertRaises(RuntimeError):
            prepare(dict(self.cfg, hash="a" * 40))
        self.file.with_suffix(".fastresume").write_bytes(lt.bencode({b"trackers": [[self.url] * 2]}))
        with self.assertRaises(RuntimeError):
            prepare(self.cfg)

    def test_existing_target(self):
        db = sqlite3.connect(self.cfg["target"])
        db.execute("create table torrents(info_hash text)")
        db.execute("insert into torrents values (?)", (self.key.upper(),))
        db.commit()
        db.close()
        with self.assertRaisesRegex(RuntimeError, "protected"):
            absent(self.cfg)

    def test_rollback_requires_original_mount(self):
        (self.root / "x").write_bytes(b"x")
        with self.assertRaisesRegex(RuntimeError, "mount view"):
            source_view(self.cfg, [("x", 1)], restore=True)

    def test_tracker_alias_requires_same_credentials(self):
        from controller import approved_tier
        cfg = dict(mirror_hosts=["a.invalid", "b.invalid"])
        first = b"https://a.invalid/announce?id=1"
        second = b"https://b.invalid/announce?id=1"
        self.assertTrue(approved_tier(cfg, [[first, second]]))
        self.assertFalse(approved_tier({}, [[first, second]]))
        self.assertFalse(approved_tier(cfg, [[first, second + b"2"]]))
        self.assertFalse(approved_tier(cfg, [[first], [second]]))
        self.assertFalse(approved_tier(cfg, [[first, b"https://c.invalid/announce?id=1"]]))

    def test_tracker_policy(self):
        for url in ("http://tracker.invalid", "https://another.invalid", "https://tracker.invalid:123"):
            with self.assertRaises(RuntimeError):
                Tracker(url, self.cfg, bytes(20))

    def test_closed_rtorrent(self):
        c = Clients(dict(self.cfg, source="rt"), self.key)
        c.state = lambda: False
        values = {"d.base_path": "", "d.directory": str(self.root), "d.is_open": 0,
                  "f.multicall": [["x", 1, 1]], "d.is_multi_file": 0, "t.multicall": [["url"]]}
        c.rt = lambda method, *_: values[method]
        (self.root / "x").write_bytes(b"x")
        c.validate(False, [("x", 1)], ["url"])
        values["d.directory"] = "/elsewhere"
        with self.assertRaises(RuntimeError):
            c.validate(False, [("x", 1)], ["url"])

    def test_peer_only_gets_verified_response(self):
        request = struct.pack(">BIII", 6, 0, 0, 1)
        reply = struct.pack(">IBII", 10, 7, 0, 0) + b"x"
        seen = []
        listener = Listener(self.cfg, 1, b"t" * 20, lambda s: seen.append(s) or reply.hex())
        self.addCleanup(listener.close)
        listener.renew()
        client, server = socket.socketpair()
        client.settimeout(2)
        listener.slots.acquire()
        thread = threading.Thread(target=listener.serve, args=(server,))
        thread.start()
        with client, client.makefile("rb") as stream:
            header = PROTOCOL + bytes(8) + bytes.fromhex(self.key)
            client.sendall(header + b"p" * 20)
            self.assertEqual(stream.read(74), header + b"t" * 20 + struct.pack(">IBB", 2, 5, 128))
            client.sendall(struct.pack(">IBI", 1, 2, 13) + request)
            self.assertEqual(stream.read(19), struct.pack(">IB", 1, 1) + reply)
        thread.join(2)
        self.assertEqual(seen, [request.hex()])
        self.assertEqual(listener.uploaded, 1)


    def test_shared_listener_routes_only_live_swarm(self):
        from transport import Hub
        hub = Hub(("127.0.0.1", 0))
        self.addCleanup(hub.close)
        thread = threading.Thread(target=hub.run, daemon=True)
        thread.start()
        listener = Listener(dict(self.cfg, hub=hub), 1, b"s" * 20, lambda _: None)
        self.addCleanup(listener.close)
        listener.arm()
        header = PROTOCOL + bytes(8) + bytes.fromhex(self.key)
        for expected in (False, True, False):
            if expected:
                listener.renew()
            with socket.create_connection(hub.sock.getsockname(), timeout=2) as peer:
                peer.sendall(header + b"p" * 20)
                with peer.makefile("rb") as stream:
                    self.assertEqual(stream.read(68), header + b"s" * 20 if expected else b"")
            if expected:
                listener.close()

    def test_paired_mapping_and_tracker(self):
        client = Clients(dict(self.cfg, paired_path="/mapped"), self.key)
        client.state = lambda: True
        values = {"d.base_path": "/mapped/x", "d.is_multi_file": 0,
                  "f.multicall": [["x", 1, 1]], "t.multicall": [["url"]]}
        client.rt = lambda method, *_: values[method]
        client.web = lambda route: ([dict(name="x", size=1, progress=1, priority=1)]
                                    if "files" in route else [dict(url="url", tier=0)])
        (self.root / "x").write_bytes(b"x")
        client.validate(True, [("x", 1)], ["url"])
        for field, bad in [("t.multicall", [["other"]]), ("d.base_path", "/elsewhere/x"),
                           ("f.multicall", [["x", 1, 0]])]:
            old = values[field]
            values[field] = bad
            with self.assertRaises(RuntimeError):
                client.validate(True, [("x", 1)], ["url"])
            values[field] = old

    def test_paired_stop(self):
        from unittest.mock import Mock, patch
        client = Clients(dict(self.cfg, paired_path="/mapped"), self.key)
        client.rt = Mock()
        client.web = Mock()
        client.rt_state = Mock(return_value=False)
        client.state = Mock(side_effect=[True, True, True, False, False])
        with self.assertRaises(RuntimeError):
            client.change(False)
        client.drain_duplicate()
        with patch("sources.time.sleep"):
            client.change(False)
        client.rt.assert_called_once_with("d.stop", self.key.upper())
        client.web.assert_called_once_with("torrents/stop", post=True)
        client.state = Mock(return_value=False)
        with self.assertRaises(RuntimeError):
            client.change(True)

    def test_paired_disagreement(self):
        from unittest.mock import Mock
        client = Clients(dict(self.cfg, paired_path="/mapped"), self.key)
        client.web = Mock(return_value=[dict(hash=self.key, infohash_v1=self.key,
            state="stoppedUP", progress=1, amount_left=0, auto_tmm=False,
            force_start=False, save_path=str(self.root))])
        client.rt_state = Mock(return_value=True)
        with self.assertRaisesRegex(RuntimeError, "paired sources disagree"):
            client.state()

    def test_interface_mode_never_falls_back_to_host_dns(self):
        from unittest.mock import patch
        with patch.dict("os.environ", {"TORRENTNG_SEED_INTERFACE": "missing",
                                       "TORRENTNG_SEED_TRACKER_ADDRESSES": "{}"}), patch("socket.getaddrinfo") as dns:
            with self.assertRaisesRegex(RuntimeError, "pinned address"):
                Tracker(self.url.decode(), self.cfg, b"p"*20)
            dns.assert_not_called()

    def test_protected_rate_and_revocation(self):
        import time
        from transport import UploadBudget
        rate = UploadBudget(10000)
        start = time.monotonic()
        rate.wait(500, lambda: True)
        rate.wait(500, lambda: True)
        self.assertGreaterEqual(time.monotonic() - start, .095)
        with self.assertRaises(RuntimeError):
            rate.wait(500, lambda: False)
        with self.assertRaises(RuntimeError):
            rate.wait(16385, lambda: True)

    def test_transient_publish_does_not_sync_durable_receipt_still_does(self):
        from unittest.mock import patch
        from batch import publish
        with patch("batch.os.fsync") as sync:
            publish(self.root / "active.json", {}, durable=False)
            sync.assert_not_called()
            publish(self.root / "receipt.json", {})
            self.assertEqual(sync.call_count, 2)

    def test_stopped_owner_never_restarted(self):
        from controller import Session
        from unittest.mock import Mock
        session = Session(dict(self.cfg, stopped_sources=["QBittorrent"]), "inspect", "a"*32)
        session.confirm = Mock()
        session.client.change = Mock()
        session.drain_sources()
        session.client.change.assert_not_called()
        session.confirm.assert_called_once_with(False)
        with self.assertRaises(RuntimeError):
            Session(dict(self.cfg, stopped_sources=["RTorrent"]), "inspect", "a"*32)

    def test_batch_capacity(self):
        from batch import check_capacity
        check_capacity(90, 89)
        for limit, used in [(30, 30), (90, 90), (257, 0), (0, 0), (True, 0)]:
            with self.assertRaises(RuntimeError):
                check_capacity(limit, used)

    def test_batch_no_implicit_order(self):
        from batch import phase, publish
        import json
        path = self.root / "status.json"
        publish(path, dict(active={}))
        self.assertEqual(json.loads(path.read_bytes()), {"active": {}})
        self.assertIsNone(phase(self.root / "absent.sqlite", "test"))

if __name__ == "__main__":
    unittest.main()
