"""Rotate fictional credentials on paused, isolated library entries."""

import json
import os
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from contextlib import closing
from pathlib import Path
from urllib.error import HTTPError

from practice_download import Session, encode

OLD = "https://tracker.invalid/old-key/announce"
NEW = "https://tracker.invalid/new-key/announce"
SECOND = "https://other.invalid/other/announce"
THIRD = "https://backup.invalid/fallback"
ENDPOINT = "/api/v1/private-trackers/rotate"


@unittest.skipUnless(os.environ.get("TORRENTNGD_BIN"), "build torrentngd first")
class Rotation(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.s = Session(self.root)
        self.binary = Path(os.environ["TORRENTNGD_BIN"]).resolve(strict=True)

    def add(self, name, private=1):
        return self.s.add(
            encode(
                {
                    "announce": OLD,
                    "announce-list": [[SECOND, OLD], [THIRD]],
                    "info": {
                        "private": private,
                        "name": name,
                        "length": 16,
                        "piece length": 16384,
                        "pieces": bytes(20),
                    },
                }
            )
        )

    def rejected(self, body, status):
        with self.assertRaises(HTTPError) as raised:
            self.s.call(ENDPOINT, "POST", body)
        self.assertEqual(raised.exception.code, status)
        self.assertNotIn(b"old-key", raised.exception.read())

    def test_desktop_rotation_checks_target_and_review(self):
        with self.s.run(self.binary):
            key = self.add("test")
            cfg = self.root / "change.json"
            cmd = [
                sys.executable,
                Path(__file__).with_name("tng_remote.py"),
                "--desktop-config",
                self.s.config,
                "rotate",
                cfg,
            ]
            plan = {
                "server": "https://wrong.invalid",
                "from": OLD,
                "to": NEW,
                "hashes": [key],
            }
            cfg.write_text(json.dumps(plan))
            cfg.chmod(0o600)
            self.assertNotEqual(
                subprocess.run(cmd, capture_output=True, check=False).returncode, 0
            )
            cfg.write_text(json.dumps(dict(plan, server="desktop")))
            preview = subprocess.check_output(cmd)
            self.assertNotIn(b"old-key", preview)
            self.assertIn(OLD, self.s.call("/api/v1/torrents/" + key + "/trackers"))
            receipt = json.loads(preview)["receipt"]
            result = subprocess.check_output(cmd + ["--confirm=" + receipt])
            self.assertEqual(json.loads(result)["applied"], [key])
            self.assertIn(NEW, self.s.call("/api/v1/torrents/" + key + "/trackers"))

    def test_rotation(self):
        with self.s.run(self.binary):
            keys = [self.add("one"), self.add("two")]
            body = {"from": OLD, "to": NEW, "hashes": keys}
            self.rejected({**body, "hashes": keys + [self.add("three", 0)]}, 409)
            self.rejected({**body, "hashes": keys + keys}, 400)
            self.rejected({**body, "to": "http://tracker.invalid/announce"}, 400)
            self.rejected({**body, "to": "https://wrong.invalid/announce"}, 400)
            preview = self.s.call(ENDPOINT, "POST", body)
            self.assertNotIn("-key", json.dumps(preview))
            self.assertEqual([x["tier"] for x in preview["selection"]], [0, 0])
            self.rejected({**body, "confirm": "stale"}, 409)
            reviewed = {**body, "confirm": preview["receipt"]}
            applied = self.s.call(ENDPOINT, "POST", reviewed)
            self.assertEqual(applied["applied"], sorted(keys))
            self.rejected(reviewed, 409)
        with self.s.run(self.binary):
            for key in keys:
                self.assertCountEqual(
                    self.s.call("/api/v1/torrents/" + key + "/trackers"),
                    [SECOND, NEW, THIRD],
                )
                with (
                    closing(sqlite3.connect(self.root / "state" / "library.db")) as db,
                    db,
                ):
                    tiers = dict(
                        db.execute(
                            "SELECT url,tier FROM torrent_trackers WHERE info_hash=?",
                            (key,),
                        )
                    )
                    self.assertEqual(tiers, {SECOND: 0, NEW: 0, THIRD: 1})

    def test_changed_selection_never_silently_rewrites_first_item(self):
        with self.s.run(self.binary):
            keys = sorted([self.add("one"), self.add("two")])
            body = {"from": OLD, "to": NEW, "hashes": keys}
            preview = self.s.call(ENDPOINT, "POST", body)
            self.s.call(
                "/api/v1/torrents/" + keys[-1] + "/trackers",
                "PATCH",
                {
                    "edit": [
                        {
                            "orig_url": THIRD,
                            "new_url": "https://backup.invalid/alternate",
                        }
                    ]
                },
            )
            self.rejected({**body, "confirm": preview["receipt"]}, 409)
            for key in keys:
                self.assertIn(OLD, self.s.call("/api/v1/torrents/" + key + "/trackers"))
