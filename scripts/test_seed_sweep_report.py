import copy
import unittest

import seed_sweep_report as sweep


def sample():
    return [dict(client=name, case=1, round=i, position=j, verified=True, binary_sha256=name,
                 kind="torrentngd", shared=False, workload={"mib": 1024, "peers": 1},
                 fixture_sha256="fixture", seed=1, client_cpus="1-4", bytes=2**30,
                 cpu_s_gib=j, cpu_ns=j * 10**9, payload_s=2, mib_s=512,
                 peak_kib={"Pss": 1024 * j})
            for i in range(1, 11) for j, name in enumerate(["new", "old"], 1)]


class SweepReport(unittest.TestCase):
    def test_intervals_use_full_family(self):
        self.assertEqual(sweep.interval(range(10), 1), [1, 8])
        self.assertEqual(sweep.interval(range(10), 6), [0, 9])
        self.assertIsNone(sweep.interval(range(4), 1))
        self.assertIsNone(sweep.interval(range(10), 30))

    def test_matching(self):
        result = sweep.report(sample(), "new", ["old", "new"], 10, [1])
        self.assertEqual(result["cases"][1]["cpu_s_gib"]["candidate_over"]["old"]["median_ratio"], .5)

    def test_thread_attribution_requires_matching_probes_and_reconciled_clocks(self):
        rows = sample()
        for r in rows:
            counters = dict(count=1, cpu_ns=r["cpu_ns"] + 2, runqueue_ns=0, voluntary=3, involuntary=1)
            r["threads"] = dict(groups={"other": counters}, residual_ns=-2, sample_ns=200, unmatched=0)
        sweep.report(rows, "new", ["old", "new"], 10, [1])
        for patch in ({"residual_ns": 1}, {"groups": {}}, {"sample_ns": -1}, {"unmatched": 0.5}):
            broken = copy.deepcopy(rows)
            broken[0]["threads"].update(patch)
            with self.assertRaises(ValueError):
                sweep.report(broken, "new", ["old", "new"], 10, [1])
        rows[0].pop("threads")
        with self.assertRaises(ValueError):
            sweep.report(rows, "new", ["old", "new"], 10, [1])

    def test_missing_repeated_or_unmatched_evidence_fails(self):
        rows = sample()
        for broken in (rows[:-1], rows[:-2], rows + rows[:1], []):
            with self.assertRaises(ValueError):
                sweep.report(broken, "new", ["old", "new"], 10, [1])
        for update in (dict(verified=False), dict(position=2), dict(shared=True), dict(paced=True), dict(wide=True), dict(fair=True),
                       dict(nowait=True), dict(recent=True), dict(resident=True), dict(process={}),
                       dict(binary_sha256="x"),
                       dict(fixture_sha256="x"), dict(bytes=1), dict(seed=2), dict(cpu_ns=0),
                       dict(payload_s=100), dict(mib_s=float("nan")), dict(client_cpus="2")):
            broken = copy.deepcopy(rows)
            broken[0].update(update)
            with self.assertRaises(ValueError):
                sweep.report(broken, "new", ["old", "new"], 10, [1])


if __name__ == "__main__":
    unittest.main()
