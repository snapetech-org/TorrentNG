"""Native incomplete directory, playback and collision tests with a disposable daemon."""

import hashlib
import json
import os
import tempfile
import time
import unittest
from pathlib import Path

from practice_download import Session, encode, wait_for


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
