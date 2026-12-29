"""Daemon recurrence, restart, RSS and override tests with isolated storage."""

import hashlib
import json
import os
import sqlite3
import subprocess
import tempfile
import threading
import time
import unittest
from contextlib import closing
from datetime import UTC, datetime, timedelta
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from unittest.mock import patch

from practice_download import Session, encode, wait_for

LIMITS = "/api/v1/transfer/limits"


class Feed(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        self.server.auth.append(self.headers.get("Authorization"))
        self.send_response(200)
        self.end_headers()
        if self.path == "/search":
            self.wfile.write(
                ('<feed xmlns="http://www.w3.org/2005/Atom"><entry><title>Practice ÉTÉ</title>'
                 '<link href="magnet:?xt=urn:btih:' + "2" * 40 + '&amp;dn=Example"/></entry>'
                 '<entry><title>Ignored</title><link href="https://example.invalid/"/></entry>'
                 '</feed>').encode()
            )
            return
        self.wfile.write(
            b"<rss><channel><item><title>Practice</title><link>magnet:?xt=urn:btih:"
            + b"1" * 40
            + b"&amp;dn=Example</link></item></channel></rss>"
        )


@unittest.skipUnless(os.environ.get("TORRENTNGD_BIN"), "set TORRENTNGD_BIN")
class Automation(unittest.TestCase):
    def test_live_reload_deadline_and_invalid_configuration(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            session = Session(root / "client")
            config = root / "automation.json"
            binary = Path(os.environ["TORRENTNGD_BIN"])

            def publish(value):
                pending = root / "pending"
                pending.write_text(json.dumps(value))
                pending.replace(config)

            def temporary(limit, duration):
                publish(
                    {
                        "temporary": {
                            "download_kib": limit,
                            "upload_kib": 0,
                            "expires_at": int(time.time()) + duration,
                        }
                    }
                )

            publish({})
            env = {"TORRENTNG_AUTOMATION_FILE": str(config), "TORRENTNG_AUTOMATION_RELOAD": "1"}
            with patch.dict(os.environ, env):
                with session.run(binary):
                    before = session.call(LIMITS)
                    temporary(72, 120)
                    wait_for(lambda: session.call(LIMITS)["download_limit"] == 72 * 1024, "live cap")
                    publish({"bad_field": "private"})
                    time.sleep(3)
                    self.assertEqual(session.call(LIMITS)["download_limit"], 72 * 1024)
                    temporary(21, 8)
                    wait_for(lambda: session.call(LIMITS)["download_limit"] == 21 * 1024, "replacement")
                with session.run(binary):
                    wait_for(lambda: session.call(LIMITS) == before, "expiry through restart")
                    with closing(
                        sqlite3.connect(session.config.parent / "state/automation.sqlite")
                    ) as ledger:
                        wait_for(
                            lambda: not ledger.execute("SELECT 1 FROM quiet").fetchall(),
                            "expiry acknowledged in ledger",
                            1,
                        )
                    temporary(80, 120)
                    wait_for(lambda: session.call(LIMITS)["download_limit"] == 80 * 1024, "second cap")
                    session.call(LIMITS, "PUT", {"download_limit": 50000})
                    publish({})
                    time.sleep(3)
                    self.assertEqual(session.call(LIMITS)["download_limit"], 50000)

    def test_restart_and_manual_override(self):
        with tempfile.TemporaryDirectory() as temp, HTTPServer(("127.0.0.1", 0), Feed) as server:
            server.auth = []
            threading.Thread(target=server.serve_forever, daemon=True).start()
            try:
                self.exercise(Path(temp), server)
            finally:
                server.shutdown()

    def exercise(self, root, server):
        binary = Path(os.environ["TORRENTNGD_BIN"])
        session = Session(root / "instance")
        inbox = root / "inbox"
        inbox.mkdir()
        marker = root / "busy"
        marker.touch()
        config = root / "jobs.json"
        db = session.config.parent / "state/automation.sqlite"

        def query(sql):
            with closing(sqlite3.connect(db)) as conn:
                return conn.execute(sql).fetchall()

        info = {
            "name": "example",
            "length": 1,
            "piece length": 16384,
            "private": 1,
            # nosemgrep: python.lang.security.insecure-hash-algorithms.insecure-hash-algorithm-sha1 -- BEP 3 requires SHA-1 for BitTorrent v1 piece hashes or info hashes; this is protocol interoperability, not a security digest.
            "pieces": hashlib.sha1(b"a", usedforsecurity=False).digest(),
        }
        raw = encode({"info": info})
        (inbox / "practice.torrent").write_bytes(raw)
        (inbox / "bad.torrent").write_bytes(b"broken")
        jobs = [
            {
                "id": "inbox",
                "every_seconds": 5,
                "task": {
                    "kind": "watch",
                    "directory": str(inbox),
                    "save_path": str(session.data),
                    "category": "incoming",
                },
            },
            {
                "id": "news",
                "every_seconds": 5,
                "task": {
                    "kind": "feed",
                    "url": f"http://127.0.0.1:{server.server_port}/",
                    "save_results": True,
                },
            },
            {
                "id": "search",
                "every_seconds": 5,
                "task": {
                    "kind": "feed",
                    "url": f"http://127.0.0.1:{server.server_port}/search",
                    "save_results": True,
                    "inbox_only": True,
                },
            },
            {"id": "sort", "every_seconds": 5, "task": {"kind": "workflow", "rule": "sort"}},
        ]
        now = datetime.now(UTC)
        quiet = {
            "timezone": "UTC",
            "days": list(range(1, 8)),
            "start": (now - timedelta(hours=1)).strftime("%H:%M"),
            "end": (now + timedelta(hours=1)).strftime("%H:%M"),
            "download_kib": 100,
            "upload_kib": 20,
            "when_present": [str(marker)],
        }
        config.write_text(json.dumps({"quiet": quiet, "jobs": jobs}))
        with session.run(binary):
            original = session.call(LIMITS)
            session.call(
                "/api/v1/workflows",
                "POST",
                {
                    "id": "sort",
                    "category": "incoming",
                    "action": "set_category",
                    "target_category": "sorted",
                },
            )
            session.call(
                "/api/v1/rss-rules",
                "POST",
                {
                    "id": "practice",
                    "contains": "Practice",
                    "category": "feeds",
                    "start": False,
                    "save_path": str(session.data),
                },
            )
        env = {"TORRENTNG_AUTOMATION_FILE": str(config), "TORRENTNGD_CONFIG": str(session.config)}

        def items():
            return session.call("/api/v2/torrents/info")

        with patch.dict(os.environ, env):
            with session.run(binary):
                wait_for(lambda: session.call(LIMITS)["download_limit"] == 102400, "quiet hours")
                wait_for(
                    lambda: {r["category"] for r in items()} == {"sorted", "feeds"},
                    "automatic actions",
                    40,
                )
                self.assertTrue(
                    all(r["state"] in ("pausedDL", "stoppedDL", "metaDL", "stoppedUP") for r in items())
                )
                self.assertEqual(set(server.auth), {None})
                saved = subprocess.check_output([binary, "automation", "inbox", "prac"], text=True)
                self.assertNotIn("magnet:", saved)
                self.assertNotIn(session.token, saved)
                self.assertEqual(
                    {json.loads(row)["hash"] for row in saved.splitlines()}, {"1" * 40, "2" * 40}
                )
                atom = subprocess.check_output(
                    [binary, "automation", "inbox-stdin"], input="été".encode()
                )
                self.assertEqual(json.loads(atom)["hash"], "2" * 40)
                self.assertFalse(query("SELECT key FROM receipts WHERE job='search'"))
                runs = session.call("/api/v1/workflow-runs")
                applied = next(r for r in runs if r["applied_total"] and r["rule_id"] == "sort")
                self.assertEqual(
                    (applied["actor"], applied["reason"], applied["job"]), ("daemon", "schedule", "sort")
                )
                evidence = subprocess.check_output(
                    [binary, "automation", "actions", applied["correlation_id"]], text=True
                )
                self.assertIn("applied", evidence)
                self.assertEqual(
                    query(
                        "select count(*) from receipts where status='applied' and kind in ('watch','feed')"
                    ),
                    [(2,)],
                )
                [(key,)] = query("select key from receipts where status='unconfirmed'")
            marker.unlink()
            with session.run(binary):
                wait_for(lambda: session.call(LIMITS) == original, "restore after restart")
                wait_for(lambda: not query("select * from quiet"), "prior schedule close")
                marker.touch()
                wait_for(lambda: session.call(LIMITS)["download_limit"] == 102400, "second quiet period")
                session.call(LIMITS, "PUT", {"download_limit": 50000})
                wait_for(
                    lambda: query("select value from quiet where value like '%\"manual\":true%'"),
                    "manual override",
                )
                marker.unlink()
                wait_for(lambda: not query("select * from quiet"), "release manual override")
                self.assertEqual(session.call(LIMITS)["download_limit"], 50000)
                self.assertEqual(len(items()), 2)
                receipts = subprocess.check_output([binary, "automation"], text=True)
                self.assertIn(key, receipts)
                self.assertNotIn(session.token, receipts)
                from tng_state import lease

                with lease(db.parent / ".automation-submit.lock"):
                    self.assertNotEqual(
                        subprocess.run(
                            [binary, "automation", "retry", key], capture_output=True, check=False
                        ).returncode,
                        0,
                    )
                self.assertIn(key, subprocess.check_output([binary, "automation", "review"], text=True))
                subprocess.run([binary, "automation", "retry", key], check=True, capture_output=True)
                wait_for(
                    lambda: query("select key from receipts where status='unconfirmed'") == [(key,)],
                    "explicit retry",
                )
                self.assertEqual(
                    query("select count(*) from receipts where kind in ('watch','feed')"), [(3,)]
                )


if __name__ == "__main__":
    unittest.main()
