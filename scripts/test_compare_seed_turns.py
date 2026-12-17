import json
from pathlib import Path
import tempfile
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import compare_seed_turns as turns
from seed_efficiency_tools import balanced_orders, sha256


def trial_rows(digest):
    rows = []
    for n, order in enumerate(balanced_orders(4, 4, turns.SEED + turns.CASE), 1):
        for position, index in enumerate(order, 1):
            label = turns.LABELS[index]
            deadline = label.endswith("_hint")
            # A is twice as expensive as B. A improves with the hint, B ties.
            cpu = {"a_hint": 3, "a_next": 4, "b_hint": 2, "b_next": 2}[label]
            rows.append(dict(client=label, case=turns.CASE, round=n, position=position,
                verified=True, kind="torrentngd", shared=False, workload=turns.WORKLOAD,
                binary_sha256=digest, fixture_sha256="fixture", seed=turns.SEED,
                next_turn=True, turn_deadline=deadline, one_arena=True, hybrid_nowait=True,
                verify_chunks=True, confirm_slow=True, demand_prefetch=True, overlap_refill=True,
                vary_requests=True, request_seed=turns.SEED + n - 1, scatter=16, rcvlowat=16,
                client_cpus="1-4", bytes=256*2**20, cpu_ns=cpu*250_000_000, cpu_s_gib=cpu,
                payload_s=16, mib_s=16, peak_kib=dict(Pss=8192),
                pages_before=dict(page_size=4096, total=16384, resident=16384),
                process=dict(ticks_per_second=100, syscr=1, syscw=1, user_ticks=10, system_ticks=10,
                             read_bytes=0, write_bytes=0, minor_faults=1, major_faults=0)))
    return rows


class SchedulingComparison(unittest.TestCase):
    def test_counts_each_round_once_and_weights_each_verified_byte_equally(self):
        result = turns.summarize(trial_rows("same"), "same")
        self.assertEqual(result["wins"], 4)
        self.assertAlmostEqual(result["median_cpu_ratio"], 5 / 6)
        self.assertEqual(result["median_throughput_ratio"], 1)
        self.assertEqual([t["a_ratio"] for t in result["trials"]], [.75] * 4)
        self.assertEqual([t["b_ratio"] for t in result["trials"]], [1] * 4)

    def test_combined_policy_requires_both_flags_on_each_candidate_and_neither_on_controls(self):
        rows = trial_rows("same")
        labels = dict(zip(turns.LABELS, turns.ROUND_LABELS))
        for row in rows:
            enabled = row["turn_deadline"]
            row.update(client=labels[row["client"]], turn_deadline=False, turn_round=enabled,
                       window_progress=enabled)
        result = turns.summarize(rows, "same", round_progress=True)
        self.assertAlmostEqual(result["median_cpu_ratio"], 5 / 6)
        for field in ("turn_round", "window_progress"):
            for label in ("a_pack", "b_base"):
                bad = [dict(row, **{field: not row[field]}) if row["client"] == label else row for row in rows]
                with self.assertRaises(ValueError):
                    turns.summarize(bad, "same", round_progress=True)

    def test_rejects_systematic_treatment_changes_and_order_bias(self):
        for mutation in (dict(window_progress=True), dict(turn_round=True), dict(turn_batch=True), dict(turn_pulse=True),
                         dict(turn_deadline=True), dict(text_reclaim=True), dict(binary_sha256="wrong"),
                         dict(overlap_refill=False), dict(next_turn=False)):
            rows = trial_rows("same")
            for row in rows:
                if row["client"] == "a_next":
                    row.update(mutation)
            with self.assertRaises(ValueError):
                turns.summarize(rows, "same")
        for bias in ("same-slot", "adjacent"):
            rows = trial_rows("same")
            for row in rows:
                if bias == "same-slot":
                    row["position"] = turns.LABELS.index(row["client"]) + 1
                else:
                    row["position"] = {1: 2, 2: 1}.get(row["position"], row["position"])
            with self.assertRaisesRegex(ValueError, "Unbalanced"):
                turns.summarize(rows, "same")

    @unittest.skipUnless(sys.platform == "linux", "Linux private executable copies")
    def test_runs_both_modes_on_each_distinct_copy(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            binary = root / "torrentngd"
            binary.write_bytes(b"daemon")
            binary.chmod(0o700)
            digest = sha256(binary)
            out = root / "study"

            def fake_run(command, check):
                copies = {entry.split("=")[0]: Path(entry.split(":", 1)[1]) for entry in command
                          if "=torrentngd:" in entry}
                self.assertEqual(set(copies), set(turns.LABELS))
                self.assertFalse(copies["a_hint"].samefile(copies["b_hint"]))
                for slot in ("a", "b"):
                    self.assertTrue(copies[slot + "_hint"].samefile(copies[slot + "_next"]))
                for opt, suffix in (("--next-turn", "_next"), ("--turn-deadline", "_hint")):
                    self.assertEqual(sorted(command[i + 1] for i, v in enumerate(command) if v == opt),
                                     ["a" + suffix, "b" + suffix])
                self.assertIn("--device-counters", command)
                (out / "raw.jsonl").write_text("".join(json.dumps(r) + "\n" for r in trial_rows(digest)))

            with patch("builtins.print"), patch.object(turns.os, "sched_getaffinity", return_value={1, 2}), \
                    patch.object(turns.subprocess, "run", side_effect=fake_run):
                turns.run(binary, out, True)
            self.assertEqual(set(f.name for f in out.iterdir()), {"results.json", "raw.jsonl"})
            self.assertEqual(json.loads((out / "results.json").read_text())["wins"], 4)
