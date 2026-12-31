"""Loopback integration tests. Use only a disposable session and local payloads."""
import hashlib
import json
import os
import re
import sqlite3
import subprocess
import tempfile
import threading
import time
import unittest
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.parse import urlencode
from urllib.request import Request

from practice_download import Session, encode, wait_for


def metainfo(contents, private=1, name="data.bin"):
    return encode({"info": {
        "name": name, "length": len(contents), "piece length": 16384,
        "pieces": hashlib.sha1(contents, usedforsecurity=False).digest(), "private": private,
    }})


@unittest.skipUnless(os.environ.get("TORRENTNGD_BIN"), "set TORRENTNGD_BIN")
class MigrationSafety(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.binary = Path(os.environ["TORRENTNGD_BIN"])
        self.session = Session(Path(temp.name))
        self.path = self.session.data / "data.bin"
        self.contents = b"verified" * 1024

    def test_verify_only_rejects_absent_and_protects_verified_payload(self):
        s = self.session
        s.config.write_text(s.config.read_text().replace("[storage]", "[storage]\nverify_only=true"))
        raw = metainfo(self.contents)
        with s.run(self.binary):
            with self.assertRaises(HTTPError):
                s.add(raw)
            self.assertFalse(self.path.exists())
            self.path.write_bytes(self.contents)
            key = s.add(raw)
            uri = "/api/v1/torrents/" + key
            s.call(uri + "/start", "POST")
            wait_for(lambda: s.call(uri)["state"] == "seeding", "verified seed")
            with self.assertRaises(HTTPError):
                s.call(uri + "?delete_files=true", "DELETE")
            self.assertEqual(self.path.read_bytes(), self.contents)
            self.assertEqual(s.call(uri)["state"], "seeding")

    def test_same_size_replacement_is_held_after_restart(self):
        s = self.session
        self.path.write_bytes(self.contents)
        with s.run(self.binary):
            key = s.add(metainfo(self.contents))
            uri = "/api/v1/torrents/" + key
            s.call(uri + "/start", "POST")
            wait_for(lambda: s.call(uri)["state"] == "seeding", "verified seed")
        original = self.path.stat()
        self.path.rename(self.path.with_suffix(".saved"))
        replacement = b"x" * len(self.contents)
        self.path.write_bytes(replacement)
        os.utime(self.path, ns=(original.st_atime_ns, original.st_mtime_ns))
        with s.run(self.binary):
            self.assertEqual(s.call(uri)["state"], "error")
            self.assertEqual(s.call(uri)["amount_left"], len(replacement))
            with self.assertRaises(HTTPError):
                s.call(uri + "?delete_files=true", "DELETE")
            self.assertEqual(self.path.read_bytes(), replacement)
            self.assertEqual(self.path.with_suffix(".saved").read_bytes(), self.contents)

    def test_verify_only_upgrade_holds_legacy_seed_without_local_proof(self):
        s = self.session
        self.path.write_bytes(self.contents)
        with s.run(self.binary):
            key = s.add(metainfo(self.contents))
            uri = "/api/v1/torrents/" + key
            s.call(uri + "/start", "POST")
            wait_for(lambda: s.call(uri)["state"] == "seeding", "verified seed")
        (s.data.parent / "state" / "payload-ownership" / (key + ".json")).unlink()
        s.config.write_text(s.config.read_text().replace("[storage]", "[storage]\nverify_only=true"))
        with s.run(self.binary):
            self.assertEqual(s.call(uri)["state"], "error")
            self.assertEqual(s.call(uri)["amount_left"], len(self.contents))
            s.call(uri + "/start", "POST")
            wait_for(lambda: s.call(uri)["state"] == "seeding", "reverified seed")
            self.assertEqual(self.path.read_bytes(), self.contents)

    def test_cli_import_locks_live_target_and_stages_unverified(self):
        s = self.session
        self.path.write_bytes(self.contents)
        source = s.data.parent / "source"
        source.mkdir()
        (source / "data.torrent").write_bytes(metainfo(self.contents))
        args = [str(self.binary), "migrate", "--source", "generic", "--from", str(source),
                "--apply", "--yes", "--default-save-path", str(s.data)]
        with s.run(self.binary):
            for _ in range(2):
                result = subprocess.run(args + ["--config", str(s.config)], timeout=15,
                                        capture_output=True, text=True)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("another process owns this library", result.stderr)
                self.assertEqual(s.call("/api/v1/torrents")["total"], 0)
        stage = s.data.parent / "staged"
        result = subprocess.run(args + ["--stage", str(stage), "--storage-root", str(s.data)],
                                timeout=15, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(any("verify_only=true" in f.read_text().replace(" ", "")
                            for f in stage.glob("*.toml")))
        with sqlite3.connect((stage / "session" / "state.db").as_uri() + "?mode=ro", uri=True) as db:
            rows = db.execute("SELECT state,amount_left FROM torrents").fetchall()
        self.assertEqual(rows, [("stopped", len(self.contents))])
        self.assertEqual(self.path.read_bytes(), self.contents)

    def test_overlapping_hash_cannot_repair_or_delete_a_shared_file(self):
        s = self.session
        self.path.write_bytes(self.contents)
        link = self.path.with_suffix(".linked")
        os.link(self.path, link)
        with s.run(self.binary):
            key = s.add(metainfo(self.contents))
            uri = "/api/v1/torrents/" + key
            s.call(uri + "/start", "POST")
            wait_for(lambda: s.call(uri)["state"] == "seeding", "first seed")
            other = s.add(metainfo(b"!" * len(self.contents)))
            uri2 = "/api/v1/torrents/" + other
            s.call(uri2 + "/start", "POST")
            wait_for(lambda: s.call(uri2)["state"] == "error", "held overlap")
            for route in (uri, uri2):
                with self.assertRaises(HTTPError):
                    s.call(route + "?delete_files=true", "DELETE")
            self.assertEqual(self.path.read_bytes(), self.contents)
            self.assertTrue(link.samefile(self.path))
            wait_for(lambda: s.call(uri)["state"] == "seeding", "original seed after refused deletion", 8)
            self.assertEqual(s.call(uri)["amount_left"], 0)

    def delete_batch(self, keys, delete_files=True):
        s = self.session
        body = urlencode(dict(hashes="|".join(keys), deleteFiles=str(delete_files).lower(), tngResults="true"))
        req = Request(f"http://127.0.0.1:{s.api_port}/api/qb/v2/torrents/delete",
                      data=body.encode(), headers={"Authorization": "Bearer " + s.token})
        try:
            response = s.http.open(req, timeout=10)
        except HTTPError as error:
            response = error
        with response:
            return response.status, json.loads(response.read())

    def test_protected_entry_stops_each_order_of_a_metadata_only_batch(self):
        s = self.session
        stage = s.data.parent / "catalog"
        stage.mkdir()
        raw = metainfo(self.contents, name="protected")
        key = hashlib.sha1(raw[len(b"d4:info"):-1], usedforsecurity=False).hexdigest()
        (stage / (key + ".torrent")).write_bytes(raw)
        row = dict(hash=key, root="/seed", category="test", bytes=len(self.contents),
                   sha256=hashlib.sha256(raw).hexdigest(), checked=10)
        (stage / "index.json").write_text(json.dumps([row]))
        with patch.dict(os.environ, TNG_SEED_STAGE=str(stage)), s.run(self.binary):
            normal = [s.add(metainfo(self.contents, name=name)) for name in ("one", "two")]
            for index in range(3):
                batch = normal[:index] + [key] + normal[index:]
                status, results = self.delete_batch(batch, delete_files=False)
                self.assertEqual(status, 409)
                self.assertEqual(results[index]["status"], "refused")
                self.assertEqual(s.call("/api/v1/torrents")["total"], 3)
            status, results = self.delete_batch(normal, delete_files=False)
            self.assertEqual(status, 200)
            self.assertEqual([row["status"] for row in results], ["removed", "removed"])
            # The native list can briefly serve its pre-mutation snapshot.
            wait_for(lambda: s.call("/api/v1/torrents")["total"] == 1, "refreshed catalog", 8)
            for removed in normal:
                with self.assertRaises(HTTPError) as missing:
                    s.call("/api/v1/torrents/" + removed)
                self.assertEqual(missing.exception.code, 404)
            self.assertIn("seed_only", s.call("/api/v1/torrents/" + key)["tags"])

    def test_batch_delete_preflights_every_owner_and_reports_the_job(self):
        s = self.session

        with s.run(self.binary):
            good = []
            for name in ("one", "two", "three"):
                (s.data / name).write_bytes(self.contents)
                key = s.add(metainfo(self.contents, name=name))
                uri = "/api/v1/torrents/" + key
                s.call(uri + "/start", "POST")
                wait_for(lambda: s.call(uri)["state"] == "seeding", "verified seed")
                good.append(key)
            self.path.write_bytes(self.contents)
            unverified = s.add(metainfo(self.contents))
            for index in range(4):
                batch = good[:index] + [unverified] + good[index:]
                status, results = self.delete_batch(batch)
                self.assertEqual(status, 409)
                self.assertEqual([r["hash"] for r in results], batch)
                self.assertTrue(all(r["status"] == "not_attempted" for r in results))
            status, results = self.delete_batch(good + ["f" * 40])
            self.assertEqual(status, 404)
            self.assertEqual(results[-1]["status"], "refused")
            self.assertEqual(s.call("/api/v1/torrents")["total"], 4)
            for name in ("one", "two", "three", "data.bin"):
                self.assertEqual((s.data / name).read_bytes(), self.contents)
            status, results = self.delete_batch([good[0], good[0]])
            self.assertEqual(status, 200)
            self.assertEqual(len(results), 1)
            self.assertEqual(results[0]["status"], "queued")
            job = "/api/v1/jobs/" + results[0]["job_id"]
            wait_for(lambda: s.call(job)["state"] == "completed", "completed removal job")
            self.assertFalse((s.data / "one").exists())
            self.assertEqual((s.data / "two").read_bytes(), self.contents)

    def test_corrupt_web_seed_stops_and_never_repairs_existing_bytes(self):
        s = self.session
        requests = []
        piece = 32768
        size = 2 * piece

        class Corrupt(BaseHTTPRequestHandler):
            def do_GET(self):
                match = re.fullmatch(r"bytes=(\d+)-(\d+)", self.headers.get("Range", ""))
                if not match:
                    self.send_error(400)
                    return
                start, end = map(int, match.groups())
                data = b"x" * (end - start + 1)
                requests.append(len(data))
                self.send_response(206)
                self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def log_message(self, *args):
                pass

        server = HTTPServer(("127.0.0.1", 0), Corrupt)
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        self.addCleanup(server.server_close)
        self.addCleanup(worker.join, 3)
        self.addCleanup(server.shutdown)
        original = b"z" * size
        self.path.write_bytes(original)
        with s.run(self.binary):
            for name in ("data.bin", "new.bin"):
                info = {"private": 1, "name": name, "length": size, "piece length": piece,
                        "pieces": hashlib.sha1(b"a" * piece, usedforsecurity=False).digest() * 2}
                raw = encode({"info": info, "url-list": f"http://127.0.0.1:{server.server_port}/{name}"})
                key = s.add(raw)
                uri = "/api/v1/torrents/" + key
                s.call(uri + "/start", "POST")
                wait_for(lambda: s.call(uri)["state"] == "error", "transfer held", 15)
                if name == "data.bin":
                    self.assertFalse(requests)
                    self.assertEqual(self.path.read_bytes(), original)
                else:
                    transferred = sum(requests)
                    self.assertGreater(transferred, 0)
                    self.assertLessEqual(transferred, 4 * piece)
                    time.sleep(1)
                    self.assertEqual(sum(requests), transferred)
                    self.assertEqual(s.call(uri)["amount_left"], size)
            self.assertEqual(self.path.read_bytes(), original)

    def test_private_only_rejects_public_and_unresolved_adds(self):
        s = self.session
        s.config.write_text(s.config.read_text().replace("[network]", "[network]\nprivate_only=true"))
        with s.run(self.binary):
            with self.assertRaises(HTTPError):
                s.add(metainfo(self.contents, private=0))
            with self.assertRaises(HTTPError):
                s.call("/api/v1/torrents", "POST", {"magnet": "magnet:?xt=urn:btih:" + "3" * 40,
                                                     "save_path": str(s.data), "start": False})
            self.assertFalse(self.path.exists())
