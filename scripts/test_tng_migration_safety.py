"""Loopback integration tests. Use only a disposable session and local payloads."""
import hashlib
import os
import tempfile
import unittest
from pathlib import Path
from urllib.error import HTTPError

from practice_download import Session, encode, wait_for


def metainfo(contents, private=1):
    return encode({"info": {
        "name": "data.bin", "length": len(contents), "piece length": 16384,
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
