import unittest

import native_seed_recheck as probe


class RecheckProbeTests(unittest.TestCase):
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
