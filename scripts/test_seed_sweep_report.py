import copy
import unittest

import native_seed_sweep as probe
import seed_sweep_report as sweep


def sample():
    return [dict(client=name, case=1, round=i, position=j, verified=True, binary_sha256=name,
                 kind="torrentngd", shared=False, workload={"mib": 1024, "peers": 1},
                 fixture_sha256="fixture", seed=1, client_cpus="1-4", bytes=2**30,
                 cpu_s_gib=j, cpu_ns=j * 10**9, payload_s=2, mib_s=512,
                 peak_kib={"Pss": 1024 * j})
            for i in range(1, 11) for j, name in enumerate(["new", "old"], 1)]


class SweepReport(unittest.TestCase):
    def test_crossover_balances_positions_and_both_orders(self):
        for size in (4, 6, 8):
            orders = probe.crossover_orders(size, size, 42)
            self.assertEqual(orders, probe.crossover_orders(size, size, 42))
            for slot in range(size):
                self.assertEqual({row[slot] for row in orders}, set(range(size)))
                for other in range(slot):
                    earlier = sum(row.index(slot) < row.index(other) for row in orders)
                    self.assertEqual(earlier, size // 2)
        self.assertEqual(len(probe.crossover_orders(4, 5, 3)), 5)
        plain = list(probe.run_order([5], 3, 4, 1))
        orders = probe.balanced_orders(3, 4, 6)
        self.assertEqual([i[3] for i in plain], sum(orders, []))

    def test_interleaved_limits_share_a_fixture_and_keep_pairs_together(self):
        rows = []
        for case, pair, pos, client, slot in probe.run_order([1, 5], 2, 4, 42):
            r = sample()[client]
            r.update(case=case, round=pair, position=pos, interleaved_position=slot)
            if case == 1:
                r["workload"]["upload_limit"] = 1 << 30
                r["cpu_s_gib"] *= 2
                r["cpu_ns"] *= 2
            rows.append(r)
        def compare(data):
            return sweep.report(data, "new", ["new", "old"], 4, [1, 5])
        result = compare(rows)["limit_comparison"]
        self.assertEqual(result["clients"]["new"]["cpu_s_gib"]["median_ratio"], 2)
        self.assertEqual(result["clients"]["old"]["cpu_s_gib"]["above_one"], 4)
        for field, value in (("fixture_sha256", "other"), ("client_cpus", "0"),
                             ("workload", {"mib": 1024, "peers": 1, "pattern": "other"})):
            broken = copy.deepcopy(rows)
            for r in broken:
                if r["case"] == 5:
                    r[field] = value
            with self.assertRaises(ValueError):
                compare(broken)
        with self.assertRaises(ValueError):
            compare(rows[::-1])
        del rows[1]["interleaved_position"]
        with self.assertRaises(ValueError):
            compare(rows)
        for specs in [[{}], [{}, {"upload_limit": 0}], [{"upload_limit": -1}, {}]]:
            with self.assertRaises(ValueError):
                sweep.check_limit_pair(specs)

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
