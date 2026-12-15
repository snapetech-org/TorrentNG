"""Exercise both auth gates through an isolated daemon and persistent session."""

import copy
import io
import json
import os
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from pathlib import Path
from unittest.mock import Mock, patch
from urllib.error import HTTPError

from practice_download import Session, wait_for
from tng_remote import bridge_check


class BridgeCheck(unittest.TestCase):
    def test_diagnoses_disconnected_client_separately_from_auth(self):
        health = {"backend": {"type": "deluge", "status": "connected"}, "cache": "ok"}
        good = Mock(
            side_effect=[health, {"total": 1, "torrents": [{"name": "private title"}]}]
        )
        report = bridge_check(good)
        self.assertTrue(report["ok"])
        self.assertNotIn("private title", json.dumps(report))
        denied = bridge_check(
            Mock(side_effect=[health, HTTPError("", 403, "", {}, None)])
        )
        self.assertFalse(denied["catalogue_read"])
        self.assertTrue(denied["connected"])
        offline = dict(health, backend={"type": "deluge", "status": "unreachable"})
        unavailable = HTTPError(
            "", 503, "", {}, io.BytesIO(json.dumps(offline).encode())
        )
        report = bridge_check(
            Mock(side_effect=[unavailable, {"total": 0, "torrents": []}])
        )
        self.assertTrue(report["catalogue_read"])
        self.assertFalse(report["connected"])
        self.assertFalse(report["ok"])


@unittest.skipUnless(os.environ.get("TORRENTNGD_BIN"), "build torrentngd first")
class Remote(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.s = Session(self.root)
        self.plan = self.root / "jobs.json"
        self.plan.write_text("{}")
        self.binary = Path(os.environ["TORRENTNGD_BIN"]).resolve(strict=True)
        change = patch.dict(
            os.environ,
            {
                "TORRENTNG_AUTOMATION_RELOAD": "1",
                "TORRENTNG_AUTOMATION_FILE": str(self.plan),
                "TORRENTNG_PAIRING": "1",
                "TORRENTNG_REMOTE_AUTOMATION": "1",
            },
        )
        change.start()
        self.addCleanup(change.stop)

    def client(self, token):
        device = copy.copy(self.s)
        device.token = token
        return device

    def denied(self, status, client, *args):
        with self.assertRaises(HTTPError) as err:
            client.call(*args)
        self.assertEqual(status, err.exception.code)

    def test_remote_playback_isolated_renewable_and_revocable(self):
        devices = "/api/v1/devices"
        endpoint = "/api/v1/playback"

        def pair(actor, role="playback"):
            pending = self.s.call(devices, "POST", {"actor": actor, "role": role})
            guest = self.client(pending["invitation"])
            return self.client(guest.call(devices + "/claim", "POST")["token"])

        def active():
            return self.s.call("/api/v1/engine")["backend"]["playback_active"]

        def send(player, seconds):
            result = player.call(endpoint, "POST", {"seconds": seconds})
            self.assertEqual(result, {"seconds": seconds})

        with self.s.run(self.binary):
            first = pair("tv")
            self.assertFalse(active())
            for path in [
                devices,
                "/api/v1/torrents",
                "/api/v1/engine",
                "/api/v1/automation/plan",
            ]:
                self.denied(403, first, path)
            self.denied(403, first, "/api/v1/torrents", "POST", {})
            self.denied(403, self.s, endpoint, "POST", {"seconds": 1})
            self.denied(403, pair("reader", "viewer"), endpoint, "POST", {"seconds": 1})
            self.denied(400, first, endpoint, "POST", {"seconds": 301})
            self.denied(422, first, endpoint, "POST", {"seconds": 20, "actor": "tv"})

            credential = self.root / "player.token"
            credential.write_text(first.token)
            credential.chmod(0o600)
            result = subprocess.check_output(
                [
                    sys.executable,
                    str(Path(__file__).with_name("tng_remote.py")),
                    "--url",
                    f"http://127.0.0.1:{self.s.api_port}",
                    "--token-file",
                    str(credential),
                    "playback",
                    "90",
                ]
            )
            self.assertEqual(json.loads(result), {"seconds": 90})
            wait_for(active, "remote playback start", 5)
            second = pair("tablet")
            send(second, 120)
            send(first, 0)
            time.sleep(1.4)
            self.assertTrue(active(), "another player is still streaming")
            self.s.call(devices + "/tablet", "DELETE")
            wait_for(lambda: not active(), "revocation", 5)
            self.denied(401, second, endpoint, "POST", {"seconds": 60})
            send(first, 3)
            wait_for(active, "renewed priority", 5)
            wait_for(lambda: not active(), "expiry", 7)
            send(first, 300)
            wait_for(active, "before restart", 5)
        with self.s.run(self.binary):
            self.assertFalse(active())
            send(first, 0)

    def test_pair_race_restart_and_revoke(self):
        path = "/api/v1/devices"
        with self.s.run(self.binary):
            self.denied(400, self.s, path, "POST", {"actor": "pc", "role": "admin"})
            invitation = self.s.call(
                path, "POST", {"actor": "laptop", "role": "operator"}
            )
            self.denied(
                409, self.s, path, "POST", {"actor": "laptop", "role": "viewer"}
            )
            guest = self.client(invitation["invitation"])
            self.denied(401, guest, "/api/v1/torrents")
            self.denied(
                401, self.client("tng-invite-" + "0" * 64), path + "/claim", "POST"
            )

            def claim(_):
                try:
                    return guest.call(path + "/claim", "POST")["token"]
                except HTTPError as exc:
                    self.assertEqual(exc.code, 401)

            with ThreadPoolExecutor(4) as workers:
                tokens = list(filter(None, workers.map(claim, range(4))))
            self.assertEqual(len(tokens), 1)
            device = self.client(tokens[0])
            self.assertEqual(device.call("/api/v1/torrents")["total"], 0)
            for uri in [
                path,
                "/api/v1/automation/plan",
                "/api/v1/auth/settings",
                "/api/v2/torrents/info",
            ]:
                self.denied(403, device, uri)
            records = self.s.call(path)
            self.assertTrue(records[0]["paired"])
            self.assertNotIn("fingerprint", json.dumps(records))
        store = self.root / "state" / "paired-devices.sqlite"
        for secret in [tokens[0], invitation["invitation"]]:
            self.assertNotIn(secret.encode(), store.read_bytes())
        with self.s.run(self.binary):
            self.assertEqual(device.call("/api/v1/torrents")["total"], 0)
            self.s.call(path + "/laptop", "DELETE")
            self.denied(401, device, "/api/v1/torrents")
            expired = self.s.call(path, "POST", {"actor": "old", "role": "viewer"})
            with closing(sqlite3.connect(store)) as db, db:
                db.execute("UPDATE devices SET expires=1")
            self.denied(
                401, self.client(expired["invitation"]), path + "/claim", "POST"
            )
            self.assertEqual(self.s.call(path), [])

    def test_automation_and_revision(self):
        base = "/api/v1/automation/"
        path = base + "plan"
        with self.s.run(self.binary):
            original = self.s.call(path)
            self.denied(422, self.s, path, "PUT", dict(original, plan={"jobs": [{}]}))
            self.assertEqual(self.plan.read_text(), "{}")
            limit = {
                "download_kib": 345,
                "upload_kib": 0,
                "expires_at": int(time.time()) + 300,
            }
            self.s.call(path, "PUT", dict(original, plan={"temporary": limit}))
            self.denied(409, self.s, path, "PUT", original)
            wait_for(
                lambda: (
                    self.s.call("/api/v1/transfer/limits")["download_limit"]
                    == 345 * 1024
                ),
                "live speed cap",
            )
            self.assertEqual(self.s.call(base + "inbox", "POST", {"query": "abc"}), [])
            with (
                closing(
                    sqlite3.connect(self.root / "state" / "automation.sqlite")
                ) as db,
                db,
            ):
                db.execute("INSERT INTO receipts VALUES ('item','a','feed','review',0)")
            self.assertEqual(
                self.s.call(base + "status")["review"][0]["receipt"], "item"
            )
            self.s.call(base + "retry/item", "POST")
            self.denied(409, self.s, base + "retry/item", "POST")

    def test_pair_cli_never_prints_secrets(self):
        admin = self.root / "admin"
        admin.write_text(self.s.token)
        admin.chmod(0o600)
        cmd = [
            sys.executable,
            Path(__file__).with_name("tng_remote.py"),
            "--url",
            f"http://127.0.0.1:{self.s.api_port}",
        ]
        invite, token = self.root / "invite", self.root / "token"
        with self.s.run(self.binary):
            first = subprocess.check_output(
                cmd + ["--token-file", admin, "invite", "tablet", "viewer", invite]
            )
            second = subprocess.check_output(cmd + ["claim", invite, token])
            self.assertNotIn(b"tng-invite-", first)
            self.assertNotIn(b"tng-device-", second)
            self.assertEqual(
                self.client(token.read_text().strip()).call("/api/v1/torrents")[
                    "total"
                ],
                0,
            )
