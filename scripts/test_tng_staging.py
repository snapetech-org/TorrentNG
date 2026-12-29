"""Native incomplete directory, playback and collision tests with a disposable daemon."""

import hashlib
import json
import os
import tempfile
import threading
import time
import unittest
from http.server import HTTPServer
from pathlib import Path

from practice_download import Session, Tracker, encode, wait_for


@unittest.skipUnless(os.environ.get("TORRENTNGD_BIN"), "build torrentngd first")
class StagedDownloads(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.s = Session(self.root)
        self.marker = self.root / "playing"
        self.stage = self.root / "incomplete"
        self.stage.mkdir()
        self.binary = Path(os.environ["TORRENTNGD_BIN"]).resolve(strict=True)
        self.s.config.write_text(
            self.s.config.read_text().replace(
                "[storage]",
                f"[storage]\nincomplete_dir={json.dumps(str(self.stage))}\nplayback_marker={json.dumps(str(self.marker))}",
            )
        )
        self.payload = os.urandom(16384)
        self.final = self.s.data / "video.mkv"
        self.torrent = encode(
            {
                "announce": "http://127.0.0.1:1/announce",
                "info": {
                    "name": "video.mkv",
                    "length": len(self.payload),
                    "piece length": 16384,
                    "private": 1,
                    # nosemgrep: python.lang.security.insecure-hash-algorithms.insecure-hash-algorithm-sha1 -- BEP 3 requires SHA-1 for BitTorrent v1 piece hashes or info hashes; this is protocol interoperability, not a security digest.
                    "pieces": hashlib.sha1(
                        self.payload, usedforsecurity=False
                    ).digest(),
                },
            }
        )

    def stage_and_check(self):
        self.uri = "/api/v1/torrents/" + self.s.add(self.torrent)
        folder = Path(self.s.call(self.uri)["save_path"])
        self.assertTrue(folder.is_relative_to(self.stage))
        staged = folder / self.final.name
        staged.write_bytes(self.payload)
        self.s.call(self.uri + "/recheck", "POST")
        wait_for(
            lambda: self.s.call(self.uri)["amount_left"] == 0, "local piece recheck"
        )
        self.s.call(self.uri + "/start", "POST")
        wait_for(lambda: self.s.call(self.uri)["state"] == "seeding", "seed")
        return staged

    def test_playback_restart_then_move(self):
        self.marker.touch()
        with self.s.run(self.binary):
            staged = self.stage_and_check()
            self.assertTrue(self.s.call("/api/v1/engine")["backend"]["playback_active"])
            time.sleep(5.5)
            self.assertTrue(staged.is_file())
            self.assertFalse(self.final.exists())
        with self.s.run(self.binary):
            self.assertEqual(Path(self.s.call(self.uri)["save_path"]), staged.parent)
            self.marker.unlink()
            wait_for(
                lambda: not self.s.call("/api/v1/engine")["backend"]["playback_active"],
                "playback end",
            )
            wait_for(
                lambda: (
                    self.final.exists()
                    and Path(self.s.call(self.uri)["save_path"]) == self.s.data
                ),
                "completed move",
                18,
            )
            self.assertFalse(staged.exists())
            self.assertEqual(self.final.read_bytes(), self.payload)
            wait_for(
                lambda: self.s.call(self.uri)["state"] == "seeding", "resume seeding"
            )
        with self.s.run(self.binary):
            self.assertEqual(Path(self.s.call(self.uri)["save_path"]), self.s.data)
            self.assertEqual(self.final.read_bytes(), self.payload)

    def test_live_transfer_to_separate_volume_restarts_at_destination(self):
        volume = Path(os.environ.get("TNG_TEST_OTHER_VOLUME", "/dev/shm"))
        if (
            not volume.is_dir()
            or not os.access(volume, os.W_OK)
            or volume.stat().st_dev == self.root.stat().st_dev
        ):
            self.skipTest(
                "Supply a second disposable filesystem with TNG_TEST_OTHER_VOLUME"
            )
        with (
            tempfile.TemporaryDirectory(dir=volume) as tmp,
            HTTPServer(("127.0.0.1", 0), Tracker) as tracker,
        ):
            stage = Path(tmp).resolve()
            self.s.config.write_text(
                self.s.config.read_text().replace(
                    json.dumps(str(self.stage)), json.dumps(str(stage))
                )
            )
            seed = Session(self.root / "source")
            tracker.peers = {seed.peer: [], self.s.peer: []}
            url = f"http://127.0.0.1:{tracker.server_port}/announce"
            info = {
                "name": self.final.name,
                "length": len(self.payload),
                "piece length": 16384,
                "private": 1,
                # nosemgrep: python.lang.security.insecure-hash-algorithms.insecure-hash-algorithm-sha1 -- BEP 3 requires SHA-1 for BitTorrent v1 piece hashes or info hashes; this is protocol interoperability, not a security digest.
                "pieces": hashlib.sha1(self.payload, usedforsecurity=False).digest(),
            }
            torrent = encode({"announce": url, "info": info})
            (seed.data / self.final.name).write_bytes(self.payload)
            self.marker.touch()
            thread = threading.Thread(target=tracker.serve_forever, daemon=True)
            thread.start()
            try:
                with seed.run(self.binary), self.s.run(self.binary):
                    key = seed.add(torrent)
                    uri = "/api/v1/torrents/" + key
                    seed.call(uri + "/recheck", "POST")
                    wait_for(
                        lambda: seed.call(uri)["amount_left"] == 0, "seed verification"
                    )
                    seed.call(uri + "/start", "POST")
                    wait_for(lambda: seed.call(uri)["state"] == "seeding", "ready seed")
                    self.assertEqual(self.s.add(torrent), key)
                    target = Path(self.s.call(uri)["save_path"])
                    self.assertTrue(target.is_relative_to(stage))
                    self.s.call(uri + "/start", "POST")
                    wait_for(
                        lambda: self.s.call(uri)["state"] == "seeding", "live transfer"
                    )
                    self.assertEqual(
                        (target / self.final.name).read_bytes(), self.payload
                    )
                    self.assertFalse(self.final.exists())
                    self.marker.unlink()
                    wait_for(
                        lambda: Path(self.s.call(uri)["save_path"]) == self.s.data,
                        "cross-volume move",
                        35,
                    )
                    self.assertEqual(self.final.read_bytes(), self.payload)
                    self.assertFalse((target / self.final.name).exists())
                    wait_for(
                        lambda: self.s.call(uri)["state"] == "seeding",
                        "seeding after move",
                    )
                with self.s.run(self.binary):
                    self.assertEqual(Path(self.s.call(uri)["save_path"]), self.s.data)
                    self.assertEqual(self.final.read_bytes(), self.payload)
                    self.assertEqual(self.s.call(uri)["amount_left"], 0)
            finally:
                tracker.shutdown()
                thread.join()

    def test_move_selected_file_then_expand_after_restart(self):
        with HTTPServer(("127.0.0.1", 0), Tracker) as tracker:
            seed = Session(self.root / "seed")
            tracker.peers = {seed.peer: [], self.s.peer: []}
            parts = [self.payload, os.urandom(16384)]
            home = seed.data / "Show"
            home.mkdir()
            for index, data in enumerate(parts):
                (home / f"{index}.mkv").write_bytes(data)
            torrent = encode(
                {
                    "announce": f"http://127.0.0.1:{tracker.server_port}/announce",
                    "info": {
                        "name": "Show",
                        "private": 1,
                        "piece length": 16384,
                        "files": [
                            {"length": len(data), "path": [f"{index}.mkv"]}
                            for index, data in enumerate(parts)
                        ],
                        "pieces": b"".join(
                            # nosemgrep: python.lang.security.insecure-hash-algorithms.insecure-hash-algorithm-sha1 -- BEP 3 requires SHA-1 for BitTorrent v1 piece hashes or info hashes; this is protocol interoperability, not a security digest.
                            hashlib.sha1(data, usedforsecurity=False).digest()
                            for data in parts
                        ),
                    },
                }
            )
            final = self.s.data / "Show"
            thread = threading.Thread(target=tracker.serve_forever, daemon=True)
            thread.start()
            try:
                with seed.run(self.binary):
                    key = seed.add(torrent)
                    uri = "/api/v1/torrents/" + key
                    seed.call(uri + "/recheck", "POST")
                    wait_for(lambda: seed.call(uri)["amount_left"] == 0, "seed ready")
                    seed.call(uri + "/start", "POST")
                    wait_for(lambda: seed.call(uri)["state"] == "seeding", "seed start")
                    with self.s.run(self.binary):
                        self.assertEqual(self.s.add(torrent), key)
                        staged = Path(self.s.call(uri)["save_path"])
                        self.assertTrue(staged.is_relative_to(self.stage))
                        self.s.call(
                            uri + "/files",
                            "PATCH",
                            {"files": [{"index": 1, "priority": 0}]},
                        )
                        self.s.call(uri + "/start", "POST")
                        wait_for(
                            lambda: self.s.call(uri)["amount_left"] == 0,
                            "selected download",
                        )
                        wait_for(
                            lambda: Path(self.s.call(uri)["save_path"]) == self.s.data,
                            "move selected data",
                            25,
                        )
                        self.assertEqual((final / "0.mkv").read_bytes(), parts[0])
                        self.assertFalse((final / "1.mkv").exists())
                        self.assertFalse((staged / "Show/0.mkv").exists())
                        self.assertFalse(
                            any(e[0] == "completed" for e in tracker.peers[self.s.peer])
                        )
                    with self.s.run(self.binary):
                        self.assertEqual(
                            Path(self.s.call(uri)["save_path"]), self.s.data
                        )
                        self.assertEqual(
                            [f["priority"] for f in self.s.call(uri + "/files")], [1, 0]
                        )
                        self.s.call(
                            uri + "/files",
                            "PATCH",
                            {"files": [{"index": 1, "priority": 1}]},
                        )
                        self.s.call(uri + "/start", "POST")
                        second = final / "1.mkv"
                        wait_for(
                            lambda: second.exists() and second.read_bytes() == parts[1],
                            "expanded download",
                        )
                        self.assertEqual((final / "0.mkv").read_bytes(), parts[0])
                        wait_for(
                            lambda: any(
                                e[0] == "completed" for e in tracker.peers[self.s.peer]
                            ),
                            "full completion",
                        )
                        self.assertEqual(
                            sum(
                                e[0] == "completed" for e in tracker.peers[self.s.peer]
                            ),
                            1,
                        )
            finally:
                tracker.shutdown()
                thread.join()

    def test_existing_data_uses_final_location(self):
        self.final.write_bytes(self.payload)
        with self.s.run(self.binary):
            uri = "/api/v1/torrents/" + self.s.add(self.torrent)
            self.assertEqual(Path(self.s.call(uri)["save_path"]), self.s.data)
            self.assertEqual(self.final.read_bytes(), self.payload)

    def test_collision_preserves_both_payloads(self):
        self.marker.touch()
        with self.s.run(self.binary):
            staged = self.stage_and_check()
            self.final.write_bytes(b"do not replace")
            self.marker.unlink()
            time.sleep(7)
            self.assertEqual(staged.read_bytes(), self.payload)
            self.assertEqual(self.final.read_bytes(), b"do not replace")
            self.assertEqual(Path(self.s.call(self.uri)["save_path"]), staged.parent)
