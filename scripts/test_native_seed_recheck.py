import hashlib
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

import native_seed_recheck as probe


class RecheckProbeTests(unittest.TestCase):
    def test_memory_controls_are_per_native_client(self):
        arms = [("rt", "rtorrent", "r"), ("new", "torrentngd", "n")]
        probe.validate(arms, [], 0, one_arena=["new"], text_reclaim=["new"])
        for bad in (dict(text_reclaim=["rt"]), dict(text_reclaim=["missing"]),
                    dict(one_arena=["rt"]), dict(one_arena=["new"], two_arenas=["new"])):
            with self.assertRaises(ValueError):
                probe.validate(arms, [], 0, **bad)

    @unittest.skipUnless(hasattr(os, "posix_fadvise"), "requires Linux file advice")
    def test_preparation_only_drops_the_private_copy_and_preserves_bytes(self):
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / "daemon"
            source.write_bytes(bytes(range(256)) * 4097 + b"end")
            source.chmod(0o700)
            digest = hashlib.sha256(source.read_bytes()).hexdigest()
            for preparation in probe.PREPARATIONS:
                directory = Path(tmp) / preparation
                directory.mkdir()
                touched = []

                def advise(fd, offset, size, action):
                    touched.append((os.fstat(fd).st_ino, offset, size, action))

                with mock.patch.object(os, "posix_fadvise", side_effect=advise):
                    path, recorded = probe.private_executable(source, directory, preparation)
                self.assertEqual(digest, recorded)
                self.assertEqual(path.read_bytes(), source.read_bytes())
                self.assertNotEqual(path.stat().st_ino, source.stat().st_ino)
                self.assertEqual(path.stat().st_mode & 0o777, 0o700)
                expected = [(path.stat().st_ino, 0, 0, os.POSIX_FADV_DONTNEED)]
                self.assertEqual(touched, expected if preparation == "reload" else [])
                with self.assertRaises(FileExistsError):
                    probe.private_executable(source, directory, preparation)
            with self.assertRaises(ValueError):
                probe.private_executable(source, directory, "invalid")
            source.chmod(0o600)
            with self.assertRaises(ValueError):
                probe.private_executable(source, directory, "4k")

    def test_previous_seed_state_cannot_acknowledge_a_queued_recheck(self):
        ready = {"hash": "AABB", "state": "uploading", "progress": 1.0}
        self.assertFalse(probe.complete([ready], "aabb", 0, 1024))
        self.assertFalse(probe.complete([ready], "aabb", 1023, 1024))
        self.assertFalse(probe.complete([ready], "dead", 4096, 1024))
        self.assertFalse(probe.complete([{**ready, "state": "checkingUP"}], "aabb", 1024, 1024))
        self.assertFalse(probe.complete([{**ready, "progress": .99}], "aabb", 1024, 1024))
        self.assertTrue(probe.complete([ready], "aabb", 1024, 1024))

    def test_backend_bytes_must_equal_full_passes(self):
        for store in ({}, {"backend_bytes_read_total": 2047}, {"backend_bytes_read_total": 2049}):
            with self.assertRaises(RuntimeError):
                probe.verify_total(store, 1024, 2)
        probe.verify_total({"backend_bytes_read_total": 2048}, 1024, 2)

    def test_memory_only_comparison_accepts_rtorrent(self):
        clients = [("rt", "rtorrent", "r"), ("tng", "torrentngd", "t")]
        probe.validate(clients, [], 0)
        probe.validate(clients, [], 0, ["tng"], ["tng"])
        with self.assertRaises(ValueError):
            probe.validate(clients, ["tng"], 0, [], ["tng"])
        with self.assertRaises(ValueError):
            probe.validate(clients, [], 0, ["rt"])
        for controls, cycles in ((["rt"], 0), (["unknown"], 0), ([], 1)):
            with self.assertRaises(ValueError):
                probe.validate(clients, controls, cycles)

    def test_unique_local_labels(self):
        tng = ("tng", "torrentngd", "x")
        for values in ([tng], [tng, tng], [tng, ("../run", "torrentngd", "x")]):
            with self.assertRaises(ValueError):
                probe.validate(values, [], 1)
        probe.validate([tng, ("off", "torrentngd", "x")], ["off"], 1)
