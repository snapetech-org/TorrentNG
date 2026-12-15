import os
import sys
import tempfile
import threading
import unittest
from argparse import Namespace
from http.server import HTTPServer
from pathlib import Path

from tng_workload import Tracker, timing, trial


class Replay(unittest.TestCase):
    def test_energy_is_never_inferred_from_missing_or_reset_counters(self):
        from tng_workload import energy_delta

        self.assertIsNone(energy_delta({}, {}, 1))
        self.assertIsNone(energy_delta({"cpu": 50}, {"cpu": 5}, 1))
        self.assertIsNone(energy_delta({"a": 1}, {"b": 3}, 1))
        self.assertEqual(energy_delta({"cpu": 10}, {"cpu": 4000010}, 2)["mean_watts"], 2)

    def test_percentiles(self):
        self.assertEqual(timing([]), {"samples": 0})
        self.assertEqual(
            timing(list(range(20, 0, -1))),
            {"samples": 20, "p50_ms": 10.5, "p95_ms": 19, "p99_ms": 20, "max_ms": 20},
        )

    @unittest.skipUnless(
        sys.platform == "linux" and os.environ.get("TORRENTNGD_BIN"),
        "Set TORRENTNGD_BIN on Linux to exercise the replay",
    )
    def test_mixed_and_isolated(self):
        args = Namespace(
            daemon=Path(os.environ["TORRENTNGD_BIN"]).resolve(), timeout=60, mib=2, evict_fixtures=False
        )
        with HTTPServer(("127.0.0.1", 0), Tracker) as tracker:
            threading.Thread(target=tracker.serve_forever, daemon=True).start()
            try:
                for mixed, priority in [(True, False), (False, False), (True, True)]:
                    with self.subTest(mixed=mixed, priority=priority), tempfile.TemporaryDirectory() as tmp:
                        report = trial(args, Path(tmp), tracker, mixed, prioritize=priority)
                        self.assertEqual(report.get("playback_priority", False), priority)
                        self.assertTrue(report["verified"])
                        self.assertEqual(report["reads"]["samples"] > 0, mixed)
                        self.assertEqual("move_ms" in report, mixed)
                        self.assertGreater(report["payload_mib_per_second"], 0)
            finally:
                tracker.shutdown()
