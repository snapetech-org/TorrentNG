import hashlib
import os
from pathlib import Path
import tempfile
import unittest
from types import SimpleNamespace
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

    def test_restart_cycle_uses_one_private_inode_and_fresh_sessions(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            source = root / "daemon"
            source.write_bytes(b"executable")
            source.chmod(0o700)
            sha = hashlib.sha256(source.read_bytes()).hexdigest()
            calls = []

            def check_pages(path, policy):
                self.assertNotEqual(path.stat().st_ino, source.stat().st_ino)
                calls.append((policy, path.stat().st_ino))
                return dict(total=1, resident=int(policy == "observe-file-pages"))

            with mock.patch.object(probe.sweep, "prepare_pages", side_effect=check_pages), \
                    mock.patch.object(probe, "measure", side_effect=lambda *a: dict(binary_sha256=sha)) as launch:
                rows = probe.executable_cycle(SimpleNamespace(prepare_executable=None),
                                              ("old", "rtorrent", source), root, None, None, None, None)
            self.assertEqual([row["executable_preparation"] for row in rows], ["copied", "cold", "restart"])
            self.assertEqual([mode for mode, _ in calls], ["observe-file-pages", "drop-file-pages",
                                                           "observe-file-pages"])
            self.assertEqual(len({inode for _, inode in calls}), 1)
            self.assertEqual(len({c.args[2] for c in launch.call_args_list}), 3)
            self.assertEqual({Path(c.args[1][2]) for c in launch.call_args_list}, {root / "executable" / "daemon"})

    def test_restart_cycle_refuses_partial_eviction_or_changed_binary(self):
        for mismatch in (False, True):
            with self.subTest(mismatch=mismatch), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                source = root / "daemon"
                source.write_bytes(b"executable")
                source.chmod(0o700)
                sha = hashlib.sha256(source.read_bytes()).hexdigest()
                with mock.patch.object(probe.sweep, "prepare_pages", return_value=dict(total=2, resident=2)), \
                        mock.patch.object(probe, "measure", return_value=dict(binary_sha256="other" if mismatch else sha)) as launch:
                    with self.assertRaisesRegex(RuntimeError, "differs" if mismatch else "residency"):
                        probe.executable_cycle(SimpleNamespace(prepare_executable=None),
                                               ("old", "rtorrent", source), root, None, None, None, None)
                self.assertEqual(launch.call_count, 1)

    def test_recheck_commands_use_the_same_hash_and_loopback_api(self):
        ih = bytes.fromhex("de" * 20)
        for qbit in (False, True):
            req = probe.recheck_request(8123, ih, qbit)
            path = "/api/qb/v2/torrents/recheck" if qbit else f"/api/v1/torrents/{ih.hex()}/recheck"
            self.assertEqual(req.full_url, "http://127.0.0.1:8123" + path)
            self.assertEqual(req.get_method(), "POST")
            self.assertEqual(req.data, b"hashes=" + ih.hex().encode() if qbit else b"")
            self.assertTrue(req.has_header("Authorization"))

    def test_native_list_must_contain_the_ready_fixture(self):
        item = dict(info_hash="ABCD", state="seeding", amount_left=0, total_length=8192)
        with mock.patch.object(probe.seed, "api_json", return_value={"torrents": [item]}) as listing:
            probe.prime_native(8123, bytes.fromhex("abcd"))
            listing.assert_called_once_with(8123, "/api/v1/torrents")
            with self.assertRaises(RuntimeError):
                probe.prime_native(8123, bytes.fromhex("aabb"))
            item["amount_left"] = 1
            with self.assertRaises(RuntimeError):
                probe.prime_native(8123, bytes.fromhex("abcd"))

    def test_api_controls_are_only_for_participating_daemons(self):
        clients = [("a", "torrentngd", "a"), ("b", "torrentngd", "b")]
        probe.validate(clients, [], 1, qbit_recheck=["b"], prime_native=["a", "b"])
        with self.assertRaisesRegex(ValueError, "at least one"):
            probe.validate(clients, [], 0, qbit_recheck=["a"])
        with self.assertRaises(ValueError):
            probe.validate(clients, [], 1, qbit_recheck=["typo"])
        with self.assertRaises(ValueError):
            probe.validate(clients + [("rt", "rtorrent", "rt")], [], 0, prime_native=["rt"])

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
