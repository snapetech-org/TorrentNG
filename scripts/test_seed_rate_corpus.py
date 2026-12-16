#!/usr/bin/env python3
"""Validate the multi-rate seed profile before starting a release build."""
import json
import os
from pathlib import Path
import unittest
from unittest.mock import patch

import native_seed_pgo as pgo
from seed_efficiency_tools import seed_toolchain


class Training(unittest.TestCase):
    def test_toolchain_pin_and_override(self):
        with patch.dict(os.environ, {}, clear=True):
            self.assertEqual(seed_toolchain(), "1.97.0")
            os.environ["TNG_PGO_TOOLCHAIN"] = "1.100.0"
            self.assertEqual(seed_toolchain(), "1.100.0")
            for invalid in ("stable", "nightly", "+1.99.0", "1.99", "", "1.99.0 --help"):
                os.environ["TNG_PGO_TOOLCHAIN"] = invalid
                with self.assertRaises(ValueError):
                    seed_toolchain()

    def test_long_cap_changes_only_the_file_size_and_stays_out_of_training(self):
        path = Path(__file__).resolve().parents[1] / "certification/benchmarks/seed-rate-corpus.json"
        corpus = json.loads(path.read_text())
        cases = corpus["validation"] + corpus["scatter_validation"] + corpus["drain_validation"]
        short, long = cases[13], cases[16]
        self.assertEqual((short["mib"], short["peers"], short["upload_limit"]), (16, 4, 16 * 1048576))
        self.assertEqual(long, dict(short, mib=64))
        self.assertNotIn(pgo.workload_args(long), [pgo.workload_args(row) for row in corpus["training"]])

    def test_workload_shapes_are_disjoint_and_probe_compatible(self):
        path = Path(__file__).resolve().parents[1] / "certification/benchmarks/seed-rate-corpus.json"
        corpus = json.loads(path.read_text())
        training = pgo.training_workloads(corpus, "default")
        validation = corpus["validation"]
        self.assertTrue(training and validation)
        self.assertFalse({tuple(pgo.workload_args(row)) for row in training}
                         & {tuple(pgo.workload_args(row)) for row in validation})
        for row in training + validation:
            self.assertTrue(16 <= row["mib"] <= 4096)
            self.assertTrue(1 <= row["mib_per_second"] <= 1024)
            self.assertTrue(1 <= row["peers"] <= 32)
            self.assertTrue(1 <= row["window"] <= 256)
            self.assertEqual(row.get("upload_limit", 0) % 1024, 0)
        for rows in (training, validation):
            caps = [r.get("upload_limit", 0) for r in rows]
            self.assertIn(0, caps)
            self.assertTrue(any(r["peers"] > 1 for r in rows))
            self.assertTrue(any(0 < cap < row["mib_per_second"] * 1048576
                                for cap, row in zip(caps, rows)))
            self.assertTrue(any(cap > row["mib_per_second"] * 1048576
                                for cap, row in zip(caps, rows)))


if __name__ == "__main__":
    unittest.main()
