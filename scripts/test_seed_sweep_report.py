import copy
import json
from pathlib import Path
import tempfile
import sys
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
    def test_paired_sweep_requires_both_frame_class_peaks(self):
        good = dict(frame_131072_active_peak=262144, frame_262144_active_peak=0)
        probe.check_paired_peaks(good)
        for gauges in ({}, dict(frame_131072_active_peak=262144),
                       dict(good, frame_131072_active_peak=131072),
                       dict(good, frame_262144_active_peak=262144)):
            with self.assertRaises(RuntimeError):
                probe.check_paired_peaks(gauges)

    def test_memory_peaks_are_validated_without_adding_unrelated_maxima(self):
        rows = sample()
        baseline = dict(Pss=1024, Rss=1250, Pss_File=980, Anonymous=480)
        rows[0]["peak_kib"] = baseline
        sweep.report(rows, "new", ["new", "old"], 10, [1])
        for change in (dict(Rss=-1), dict(Rss=1023), dict(Pss_File=1025), dict(Anonymous=1251),
                       dict(Pss=True), dict(Rss=1250.5), dict(Anonymous=None), dict(Pss_File=-1)):
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, "memory peaks"):
                rows[0]["peak_kib"] = {**baseline, **change}
                sweep.report(rows, "new", ["new", "old"], 10, [1])

    def test_image_reclaim_must_be_declared_and_constant(self):
        rows = sample()
        for row in rows:
            if row["client"] == "new":
                row.update(text_reclaim=True, image_reclaim=True, runtime_overrides={"TNG_DAEMON_TEXT_RECLAIM": "image"})
        sweep.report(rows, "new", ["new", "old"], 10, [1])
        for change in (dict(image_reclaim=False), dict(seed_reclaim=True), dict(text_reclaim=False),
                       dict(runtime_overrides={}), dict(image_reclaim=False, runtime_overrides={})):
            with self.subTest(change=change), self.assertRaises(ValueError):
                modified = copy.deepcopy(rows)
                modified[0].update(change)
                sweep.report(modified, "new", ["new", "old"], 10, [1])

    def test_cpu_sensitivity_omits_one_matched_round_by_number(self):
        rows = sample()[:6]
        for row in rows:
            cpu = ([1, 2, 10] if row["client"] == "new" else [2, 4, 3])[row["round"] - 1]
            row.update(cpu_ns=cpu * 10**9, cpu_s_gib=cpu)
        result = sweep.report(reversed(rows), "new", ["old", "new"], 3, [1])
        self.assertEqual(result["cpu_sensitivity"][1]["old"], dict(
            total_ratio=13 / 9, lower_rounds=2, leave_one_out_ratios=[12 / 7, 11 / 5, 3 / 6],
            leave_one_out_range=[3 / 6, 11 / 5]))
        single = sweep.report(rows[:2], "new", ["old", "new"], 1, [1])
        self.assertEqual(single["cpu_sensitivity"][1]["old"], dict(
            total_ratio=.5, lower_rounds=1, leave_one_out_ratios=[], leave_one_out_range=None))
        with self.assertRaisesRegex(ValueError, "integer CPU"):
            sweep.report([dict(rows[0], cpu_ns=1e9), rows[1]], "new", ["old", "new"], 1, [1])

    def test_paired_dominance_respects_ties_and_latency(self):
        rows = sample()
        for row in rows:
            current = row["client"] == "new"
            row["request_timings"] = [dict(blocks=65536, p99_ms=3 if current and row["round"] <= 4 else 2)]
        result = sweep.report(rows, "new", ["new", "old"], 10, [1])
        self.assertEqual(result["paired_outcomes"][1]["old"], dict(
            candidate_dominates=6, reference_dominates=0, tradeoffs=4, ties=0, lower_cpu_and_faster=0))
        reversed_result = sweep.report(rows, "old", ["new", "old"], 10, [1])
        self.assertEqual(reversed_result["paired_outcomes"][1]["new"]["reference_dominates"], 6)

    def test_paired_outcomes_require_lower_cpu_and_higher_speed_in_same_round(self):
        base = dict(cpu_s_gib=2, mib_s=10, peak_pss_mib=8)
        rows = [base, dict(base, cpu_s_gib=1, mib_s=9), dict(base, cpu_s_gib=3, mib_s=12),
                dict(base, cpu_s_gib=1, mib_s=12, peak_pss_mib=9)]
        result = sweep.paired_outcomes((row, base) for row in rows)
        self.assertEqual(result, dict(candidate_dominates=0, reference_dominates=0,
                                      tradeoffs=3, ties=1, lower_cpu_and_faster=1))
        with self.assertRaises(ValueError):
            sweep.paired_outcomes([(base, dict(base, worst_peer_p99_ms=1))])

    def test_tcache_count_is_numeric_native_and_stable_including_zero(self):
        clients = [("new", "torrentngd", "x"), ("rt", "rtorrent", "y")]
        self.assertEqual(probe.tcache_counts([], clients), {})
        self.assertEqual(probe.tcache_counts(["new=0"], clients), {"new": 0})
        for invalid in (["new=0", "new=0"], ["new=8"], ["new=-1"], ["new=0:x=y"], ["rt=0"]):
            with self.assertRaises(ValueError):
                probe.tcache_counts(invalid, clients)
        rows = sample()
        for row in rows:
            if row["client"] == "new":
                row["tcache_count"] = 0
        sweep.report(rows, "new", ["old", "new"], 10, [1])
        for value in (None, 1, "0", True, False, 8, -1):
            broken = copy.deepcopy(rows)
            broken[0]["tcache_count"] = value
            with self.assertRaises(ValueError):
                sweep.report(broken, "new", ["old", "new"], 10, [1])
        for row in rows:
            if row["client"] == "new":
                row["kind"] = "rtorrent"
        with self.assertRaises(ValueError):
            sweep.report(rows, "new", ["old", "new"], 10, [1])

    def test_handoff_requires_distinct_native_labels_and_stable_modes(self):
        clients = [("new", "torrentngd", "x"), ("rt", "rtorrent", "y")]
        for mode in ("queue", "wake", "both"):
            self.assertEqual(probe.handoff_modes(["new=" + mode], clients), {"new": mode})
        for options in (["new"], ["new=on"], ["unknown=both"], ["rt=wake"], ["new=both", "new=queue"]):
            with self.assertRaises(ValueError):
                probe.handoff_modes(options, clients)
        rows = sample()
        for row in rows:
            if row["client"] == "new":
                row["handoff"] = "queue"
        sweep.report(rows, "new", ["old", "new"], 10, [1])
        for change in (dict(handoff="both"), dict(handoff=True), dict(handoff_stats={}), dict(kind="rtorrent")):
            broken = copy.deepcopy(rows)
            broken[0].update(change)
            with self.assertRaises(ValueError):
                sweep.report(broken, "new", ["old", "new"], 10, [1])

    def test_scatter_nowait_is_independent_of_the_older_sequential_probe(self):
        rows = sample()
        for row in rows:
            if row["client"] == "new":
                row["scatter_nowait"] = True
        sweep.report(rows, "new", ["old", "new"], 10, [1])
        for change in (dict(scatter_nowait=False), dict(scatter_nowait=1), dict(nowait=True),
                       dict(retained=True), dict(recent=True), dict(resident=True), dict(kind="rtorrent")):
            broken = copy.deepcopy(rows)
            broken[0].update(change)
            with self.assertRaises(ValueError):
                sweep.report(broken, "new", ["old", "new"], 10, [1])

    def test_handoff_summaries_check_counts_without_keeping_logs(self):
        event = dict(message="upload_handoff_summary", offered=7, possible=3, pairs=2, signals=6, forwarded=5)
        def line(**changed):
            return json.dumps(dict(fields=dict(event, **changed), target="torrentng::upload_handoff"))
        pretty = "torrentng::upload_handoff: upload_handoff_summary " + ", ".join(
            f"{k}: {v}" for k, v in event.items() if k != "message")
        totals = probe.handoff_totals([pretty, line()], 2, "both")
        self.assertEqual(totals, dict(offered=14, possible=6, pairs=4, signals=12, forwarded=10))
        for bad in ([], [line(), line()], [line(pairs=4)], [line(possible=4)], [line(offered=False)],
                    [line(signals=8)], [line(forwarded=7)], [line(pairs=-1)], [line().replace("torrentng", "other")]):
            with self.assertRaises(ValueError):
                probe.handoff_totals(bad, 1, "both")
        for mode in ("queue", "wake", None):
            with self.assertRaises(ValueError):
                probe.handoff_totals([line()], 1, mode)

    @unittest.skipUnless(sys.platform.startswith("linux"), "Linux mincore probe")
    def test_residency_observes_partial_final_page_without_changing_data(self):
        with tempfile.TemporaryDirectory() as scratch:
            path = Path(scratch) / "fixture"
            expected = b"private" * 65537
            path.write_bytes(expected)
            cold = probe.prepare_pages(path, "drop-file-pages")
            self.assertEqual(probe.prepare_pages(path, "observe-file-pages"), cold)
            warm = probe.prepare_pages(path, "warm-file-pages")
            self.assertEqual(probe.prepare_pages(path, "observe-file-pages"), warm)
            self.assertEqual(warm["total"], (len(expected) - 1) // warm["page_size"] + 1)
            self.assertEqual(warm["resident"], warm["total"])
            self.assertLessEqual(cold["resident"], cold["total"])
            self.assertEqual(path.read_bytes(), expected)

    def test_adjusted_cache_requires_residency_and_process_bytes(self):
        rows = sample()
        for row in rows:
            row["workload"].update(cache="warm-file-pages")
            row.update(pages_before=dict(page_size=4096, total=262144, resident=262144),
                       process=dict(ticks_per_second=100, user_ticks=1, system_ticks=1, syscr=3,
                                    syscw=2, minor_faults=5, major_faults=1, read_bytes=0, write_bytes=0))
        def report():
            return sweep.report(rows, "new", ["new", "old"], 10, [1])
        report()
        for patch in (dict(total=0), dict(page_size=1), dict(resident=262143), dict(resident=True)):
            saved = rows[0]["pages_before"]
            rows[0]["pages_before"] = dict(saved, **patch)
            with self.assertRaises(ValueError):
                report()
            rows[0]["pages_before"] = saved
        rows[0].pop("pages_before")
        with self.assertRaises(ValueError):
            report()

    def test_drain_statistics_require_complete_balanced_counters(self):
        fields = dict(message="upload_drain_summary", turns=4, probes=3, paired=1, pending=1,
                      deferred=1, control=1, frames=8, payload=131072, writes=5)
        event = json.dumps(dict(fields=fields, target="torrentng::upload_drain"))
        pretty = "torrentng::upload_drain: upload_drain_summary " + ", ".join(
            f"{k}: {v}" for k, v in fields.items() if k != "message")
        result = probe.drain_totals([event, pretty], 2, 131072)
        self.assertEqual((result["writes"], result["paired"], result["frames"]), (10, 2, 16))
        self.assertNotIn("message", result)
        for bad in ([], [event, pretty], [pretty.replace("paired: 1", "paired: 2")],
                    [event.replace("131072", "1")], [event.replace("torrentng::", "unrelated::")]):
            with self.assertRaises(ValueError):
                probe.drain_totals(bad, 1, 131072)

    def test_drain_and_retained_may_combine_but_diagnostics_cannot_be_timed(self):
        rows = sample()
        for row in rows:
            if row["client"] == "new":
                row.update(drain=True, retained=True)
        sweep.report(rows, "new", ["old", "new"], 10, [1])
        for change in (dict(prefetch=True), dict(prefetch=1), dict(drain=False), dict(retained=False), dict(resident=True),
                       dict(recent=True), dict(nowait=True), dict(kind="rtorrent"),
                       dict(drain=1), dict(retained="1"), dict(drain_stats={}), dict(work_stats={}),
                       dict(scatter_stats={}), dict(allocation_requests={}), dict(diagnostic=True)):
            broken = copy.deepcopy(rows)
            broken[0].update(change)
            with self.assertRaises(ValueError):
                sweep.report(broken, "new", ["old", "new"], 10, [1])

    def test_adaptive_prefetch_is_stable_exclusive_and_native_only(self):
        rows = sample()
        for row in rows:
            if row["client"] == "new":
                row["adaptive_prefetch"] = True
        sweep.report(rows, "new", ["old", "new"], 10, [1])
        for change in (dict(prefetch=True), dict(adaptive_prefetch=False), dict(adaptive_prefetch=1)):
            broken = copy.deepcopy(rows)
            broken[0].update(change)
            with self.assertRaises(ValueError):
                sweep.report(broken, "new", ["old", "new"], 10, [1])
        for row in rows:
            if row["client"] == "new":
                row["kind"] = "rtorrent"
        with self.assertRaises(ValueError):
            sweep.report(rows, "new", ["old", "new"], 10, [1])

    def test_slow_hit_confirmation_requires_hybrid_reads(self):
        rows = sample()
        for row in rows:
            if row["client"] == "new":
                row["confirm_slow"] = True
        with self.assertRaisesRegex(ValueError, "hybrid"):
            sweep.report(rows, "new", ["old", "new"], 10, [1])

    def test_hybrid_misses_and_startup_options_are_separate_native_treatments(self):
        rows = sample()
        options = dict(hybrid_nowait=True, miss_prefetch=True, one_arena=True, trim_startup=True,
                       lazy_qbit=True, native_api=True, confirm_slow=True, text_reclaim=True)
        for row in rows:
            if row["client"] == "new":
                row.update(options)
        sweep.report(rows, "new", ["old", "new"], 10, [1])
        for flag in (*options, "scatter_nowait", "nowait", "retained", "adaptive_prefetch", "prefetch",
                     "cluster_prefetch", "extent_prefetch", "feedback_prefetch", "two_arenas"):
            broken = copy.deepcopy(rows)
            broken[0][flag] = flag not in options
            with self.assertRaises(ValueError, msg=flag):
                sweep.report(broken, "new", ["old", "new"], 10, [1])
        for flag in options:
            for invalid in (dict(kind="rtorrent"), {flag: 1}):
                broken = sample()
                for row in broken:
                    if row["client"] == "new":
                        row[flag] = True
                        row.update(invalid)
                with self.assertRaises(ValueError, msg=flag):
                    sweep.report(broken, "new", ["old", "new"], 10, [1])

    def test_selective_turn_wake_is_fixed_per_automatic_native_client(self):
        rows = sample()
        for row in rows:
            if row["client"] == "new":
                row["next_turn"] = True
        sweep.report(rows, "new", ["old", "new"], 10, [1])
        for change in (dict(next_turn=1), dict(kind="rtorrent"), dict(paced=True),
                       dict(wide=True), dict(fair=True)):
            broken = copy.deepcopy(rows)
            for row in broken:
                if row["client"] == "new":
                    row.update(change)
            with self.assertRaisesRegex(ValueError, "Selective turn"):
                sweep.report(broken, "new", ["old", "new"], 10, [1])
        del rows[-2]["next_turn"]
        with self.assertRaisesRegex(ValueError, "Client changed"):
            sweep.report(rows, "new", ["old", "new"], 10, [1])

    def test_window_progress_is_native_boolean_and_fixed_across_rounds(self):
        rows = sample()
        for r in rows:
            if r["client"] == "new":
                r["window_progress"] = True
        sweep.report(rows, "new", ["old", "new"], 10, [1])
        for patch in (dict(window_progress=1), dict(kind="rtorrent")):
            broken = copy.deepcopy(rows)
            for r in broken:
                if r["client"] == "new":
                    r.update(patch)
            with self.assertRaisesRegex(ValueError, "upload progress policy"):
                sweep.report(broken, "new", ["old", "new"], 10, [1])
        del next(r for r in rows if r["client"] == "new")["window_progress"]
        with self.assertRaisesRegex(ValueError, "Client changed"):
            sweep.report(rows, "new", ["old", "new"], 10, [1])

    def test_ramp_requires_a_consistent_independent_hybrid_demand_policy(self):
        rows = sample()
        clients = [r for r in rows if r["client"] == "new"]
        for row in clients:
            row.update(hybrid_nowait=True, demand_prefetch=True, ramp_slow=True)
        sweep.report(rows, "new", ["old", "new"], 10, [1])
        for flag, invalid in (("confirm_slow", True), ("demand_prefetch", False),
                              ("ramp_slow", 1), ("hybrid_nowait", False)):
            original = clients[0].copy()
            clients[0][flag] = invalid
            with self.assertRaisesRegex(ValueError, "ramp"):
                sweep.report(rows, "new", ["old", "new"], 10, [1])
            clients[0].clear()
            clients[0].update(original)
        del clients[0]["ramp_slow"]
        with self.assertRaisesRegex(ValueError, "Client changed"):
            sweep.report(rows, "new", ["old", "new"], 10, [1])

    def test_single_retry_requires_hybrid_confirmation_and_demand_throughout(self):
        rows = sample()
        clients = [r for r in rows if r["client"] == "new"]
        for r in clients:
            r.update(hybrid_nowait=True, confirm_slow=True, demand_prefetch=True, retry_slow=True)
        sweep.report(rows, "new", ["old", "new"], 10, [1])
        for flag, invalid in (("confirm_slow", False), ("demand_prefetch", False), ("retry_slow", 1)):
            clients[0][flag] = invalid
            with self.assertRaisesRegex(ValueError, "retry"):
                sweep.report(rows, "new", ["old", "new"], 10, [1])
            clients[0][flag] = True
        del clients[0]["retry_slow"]
        with self.assertRaisesRegex(ValueError, "Client changed"):
            sweep.report(rows, "new", ["old", "new"], 10, [1])

    def test_seed_reclaim_requires_startup_reclaim_throughout(self):
        rows = sample()
        clients = [r for r in rows if r["client"] == "new"]
        for r in clients:
            r.update(text_reclaim=True, seed_reclaim=True)
        sweep.report(rows, "new", ["old", "new"], 10, [1])
        for change in (dict(text_reclaim=False), dict(seed_reclaim=1)):
            clients[0].update(text_reclaim=True, seed_reclaim=True)
            clients[0].update(change)
            with self.assertRaisesRegex(ValueError, "Seed reclaim"):
                sweep.report(rows, "new", ["old", "new"], 10, [1])
        del clients[0]["seed_reclaim"]
        with self.assertRaisesRegex(ValueError, "Client changed"):
            sweep.report(rows, "new", ["old", "new"], 10, [1])

    def test_owner_admissions_require_the_expected_number_of_actual_placements(self):
        line = "DEBUG torrentng::peer_owner admitted capped TCP seed peer"
        self.assertEqual(probe.owner_admissions([line] * 4, True, 4, 1024), 4)
        self.assertEqual(probe.owner_admissions([line] * 16, True, 24, 1024), 16)
        self.assertEqual(probe.owner_admissions(["unrelated"], True, 4, 0), 0)
        for enabled, cap, count in ((True, 1024, 3), (False, 1024, 1), (True, 0, 1)):
            with self.assertRaisesRegex(ValueError, "seed admissions"):
                probe.owner_admissions([line] * count, enabled, 4, cap)

    def test_ready_path_must_match_the_same_activation_for_every_round(self):
        rows = sample()
        peers = [r for r in rows if r["client"] == "new"]
        for made in ("write", "turn"):
            for row in peers:
                row.update(ready_path=made, runtime_overrides={"TNG_UPLOAD_READY": made})
            sweep.report(rows, "new", ["old", "new"], 10, [1])
            peers[0]["ready_path"] = None
            with self.assertRaisesRegex(ValueError, "launch environment"):
                sweep.report(rows, "new", ["old", "new"], 10, [1])
            peers[0]["runtime_overrides"] = {}
            with self.assertRaisesRegex(ValueError, "Client changed"):
                sweep.report(rows, "new", ["old", "new"], 10, [1])
            peers[0]["ready_path"] = True
            with self.assertRaisesRegex(ValueError, "Invalid ready"):
                sweep.report(rows, "new", ["old", "new"], 10, [1])

    def test_peer_owner_is_distinct_from_rate_wake_mode(self):
        rows = sample()
        peers = [r for r in rows if r["client"] == "new"]
        for row in peers:
            row.update(next_turn=True, peer_owner=True)
        sweep.report(rows, "new", ["old", "new"], 10, [1])
        peers[0]["peer_owner"] = 1
        with self.assertRaisesRegex(ValueError, "peer owner"):
            sweep.report(rows, "new", ["old", "new"], 10, [1])
        del peers[0]["peer_owner"]
        with self.assertRaisesRegex(ValueError, "Client changed"):
            sweep.report(rows, "new", ["old", "new"], 10, [1])

    def test_pulse_requires_matching_environment_and_exclusive_automatic_timing(self):
        rows = sample()
        for r in rows:
            if r["client"] == "new":
                r.update(next_turn=True, turn_pulse=True, runtime_overrides={"TNG_UPLOAD_TURN_WAKE": "pulse"})
        sweep.report(rows, "new", ["old", "new"], 10, [1])
        for change in (dict(turn_pulse=1), dict(next_turn=False), dict(turn_round=True), dict(turn_batch=True),
                       dict(turn_deadline=True), dict(paced=True), dict(kind="rtorrent"), dict(runtime_overrides={}),
                       dict(turn_pulse=False), dict(turn_pulse=False, runtime_overrides={})):
            broken = copy.deepcopy(rows)
            next(r for r in broken if r["client"] == "new").update(change)
            with self.subTest(change=change), self.assertRaises(ValueError):
                sweep.report(broken, "new", ["old", "new"], 10, [1])

    def test_turn_batch_is_distinct_from_single_turn_deadlines(self):
        rows = sample()
        for r in rows:
            if r["client"] == "new":
                r.update(next_turn=True, turn_batch=True)
        sweep.report(rows, "new", ["old", "new"], 10, [1])
        for change in (dict(next_turn=False), dict(turn_batch=1), dict(turn_deadline=True), dict(turn_round=True),
                       dict(kind="rtorrent"), dict(paced=True)):
            broken = copy.deepcopy(rows)
            for r in broken:
                if r["client"] == "new":
                    r.update(change)
            with self.assertRaisesRegex(ValueError, "Selective turn"):
                sweep.report(broken, "new", ["old", "new"], 10, [1])
        del next(r for r in rows if r["client"] == "new")["turn_batch"]
        with self.assertRaisesRegex(ValueError, "Client changed"):
            sweep.report(rows, "new", ["old", "new"], 10, [1])

    def test_turn_round_is_distinct_from_single_turn_deadlines(self):
        rows = sample()
        for r in rows:
            if r["client"] == "new":
                r.update(next_turn=True, turn_round=True)
        sweep.report(rows, "new", ["old", "new"], 10, [1])
        for change in (dict(next_turn=False), dict(turn_round=1), dict(turn_deadline=True),
                       dict(kind="rtorrent"), dict(paced=True)):
            broken = copy.deepcopy(rows)
            for r in broken:
                if r["client"] == "new":
                    r.update(change)
            with self.assertRaisesRegex(ValueError, "Selective turn"):
                sweep.report(broken, "new", ["old", "new"], 10, [1])
        del next(r for r in rows if r["client"] == "new")["turn_round"]
        with self.assertRaisesRegex(ValueError, "Client changed"):
            sweep.report(rows, "new", ["old", "new"], 10, [1])

    def test_turn_deadline_requires_a_stable_selective_native_waiter(self):
        rows = sample()
        for r in rows:
            if r["client"] == "new":
                r.update(next_turn=True, turn_deadline=True)
        sweep.report(rows, "new", ["old", "new"], 10, [1])
        for change in (dict(next_turn=False), dict(turn_deadline=1), dict(kind="rtorrent"),
                       dict(wide=True), dict(fair=True), dict(paced=True)):
            broken = copy.deepcopy(rows)
            for r in broken:
                if r["client"] == "new":
                    r.update(change)
            with self.assertRaisesRegex(ValueError, "Selective turn"):
                sweep.report(broken, "new", ["old", "new"], 10, [1])
        del next(r for r in rows if r["client"] == "new")["turn_deadline"]
        with self.assertRaisesRegex(ValueError, "Client changed"):
            sweep.report(rows, "new", ["old", "new"], 10, [1])

    def test_threshold_is_native_automatic_numeric_and_fixed_across_rounds(self):
        clients = [("new", "torrentngd", "x"), ("old", "rtorrent", "y")]
        self.assertEqual(probe.receive_thresholds(["new=8"], clients), {"new": 8})
        self.assertEqual(probe.receive_thresholds(["new=16"], clients), {"new": 16})
        for bad in (["new=1"], ["other=4"], ["old=8"], ["new=4", "new=8"], ["new=04"]):
            with self.assertRaises(ValueError):
                probe.receive_thresholds(bad, clients)
        rows = sample()
        for r in rows:
            if r["client"] == "new":
                r["rcvlowat"] = 4
        sweep.report(rows, "new", ["new", "old"], 10, [1])
        mixed = copy.deepcopy(rows)
        mixed[0]["rcvlowat"] = 8
        with self.assertRaises(ValueError):
            sweep.report(mixed, "new", ["new", "old"], 10, [1])
        for change in (dict(rcvlowat=4.0), dict(rcvlowat=True), dict(rcvlowat=17), dict(kind="rtorrent"),
                       dict(refill_wait=True), dict(paced=True), dict(wide=True), dict(wake_stats={})):
            broken = copy.deepcopy(rows)
            for row in broken:
                if row["client"] == "new":
                    row.update(change)
            with self.assertRaises(ValueError, msg=change):
                sweep.report(broken, "new", ["new", "old"], 10, [1])

    def test_scatter_samples_separate_clock_time_switches_and_budget_skips(self):
        import json
        base = dict(sequence=1, blocks=16, ordinary=1, admitted=1, hit=1, clock_errors=0,
                    cpu_ns=79_000, elapsed_ns=1_000_000, voluntary=0, involuntary=1)

        def sample(**change):
            return json.dumps(dict(fields=dict(base, message="upload_scatter_summary", **change),
                                   target="torrentng::upload_scatter"))

        text = "torrentng::upload_scatter: upload_scatter_summary " + " ".join(
            f"{key}={value}" for key, value in base.items())
        skipped = sample(sequence=3, ordinary=0, admitted=0, hit=0, cpu_ns=0, elapsed_ns=0, involuntary=0)
        # Two polling threads can log their sequence numbers in reverse order.
        result = probe.scatter_totals([sample(sequence=2, hit=0, blocks=2), text, skipped,
                                       sample(sequence=4, ordinary=0, admitted=0, hit=0),
                                       sample(sequence=5, cpu_ns=1_010_000, involuntary=0)], 66)
        self.assertEqual(result["attempts"], 4)
        self.assertEqual(result["skipped"], 1)
        self.assertEqual((result["denied"], result["retry"]), (1, 1))
        self.assertEqual((result["hit_blocks"], result["miss_blocks"]), (32, 2))
        self.assertEqual((result["slow_hits"], result["slow_misses"]), (2, 1))
        self.assertEqual((result["slow_cpu_ge_1ms"], result["slow_preempted"]), (1, 1))
        self.assertEqual(result["slow_cpu_ns"], 1_089_000)
        self.assertEqual(result["repeat_moderate_hits"], 0)
        # The third probe is skipped. A late second log line still belongs
        # before it. Do not break a streak until another read ran.
        for middle, expected in (({}, 1), (dict(ordinary=0, admitted=0, hit=0), 1),
                                 (dict(hit=0), 0), (dict(elapsed_ns=999_999), 0)):
            for elapsed in (1_000_000, 3_999_999, 4_000_000):
                lines = [sample(sequence=4, elapsed_ns=elapsed), skipped, sample(sequence=2, **middle),
                         sample(elapsed_ns=4_000_000)]
                # A successful slow second hit counts in its own right.
                count = int(not middle) + expected * (elapsed < 4_000_000)
                self.assertEqual(probe.scatter_totals(lines, 64)["repeat_moderate_hits"], count)
        for bad in (dict(clock_errors=1), dict(hit=True), dict(elapsed_ns=0), dict(blocks=17),
                    dict(blocks=1), dict(cpu_ns=-1), dict(admitted=0), dict(sequence=0)):
            with self.assertRaises(ValueError, msg=bad):
                probe.scatter_totals([sample(**bad)], 16)
        for rows in ([], [text, text], [sample(sequence=2)], [sample(), skipped],
                     [sample(ordinary=0, admitted=0, hit=0, cpu_ns=0, elapsed_ns=0, involuntary=0)]):
            with self.assertRaises(ValueError):
                probe.scatter_totals(rows, 64)
        with self.assertRaises(ValueError):
            probe.scatter_totals([text], 15)

    def test_scatter_stages_reconcile_by_width_outcome_and_early_return(self):
        import json
        base = dict(sequence=1, blocks=16, ordinary=1, admitted=1, hit=1, clock_errors=0,
                    cpu_ns=100, elapsed_ns=1000000, voluntary=0, involuntary=0, stages=5,
                    lease_ns=4, frame_ns=6, read_ns=60, identity_ns=20, finish_ns=10)

        def sample(**change):
            return json.dumps(dict(fields=dict(base, message="upload_scatter_summary", **change),
                                   target="torrentng::upload_scatter"))

        miss = sample(sequence=3, blocks=8, hit=0, stages=2, cpu_ns=10,
                      read_ns=0, identity_ns=0, finish_ns=0)
        early = dict(ordinary=0, admitted=0, hit=0, frame_ns=0,
                     read_ns=0, identity_ns=0, finish_ns=0)
        rows = [sample(), sample(sequence=2, elapsed_ns=80), miss,
                sample(sequence=4, cpu_ns=4, stages=1, **early),
                sample(sequence=5, cpu_ns=0, elapsed_ns=0, stages=0, lease_ns=0, **early)]
        report = probe.scatter_totals(rows, 72)
        costs = report["stage_costs"]
        self.assertEqual([(c["blocks"], c["outcome"], c["stages"]) for c in costs],
                         [(8, "miss", 2), (16, "denied", 1), (16, "hit", 5)])
        self.assertEqual(sum(c["cpu_ns"] for c in costs), report["cpu_ns"])
        self.assertEqual(sum(c["attempts"] for c in costs), report["attempts"])
        self.assertEqual((costs[2]["read_ns"], costs[2]["slow_read_ns"]), (120, 60))
        self.assertEqual(costs[2]["slow_cpu_ns"], report["slow_cpu_ns"])
        for bad in (dict(stages=6), dict(stages=4), dict(lease_ns=True), dict(frame_ns=-1),
                    dict(read_ns=61), dict(hit=0), dict(stages=True), dict(lease_ns=None)):
            with self.assertRaises(ValueError, msg=bad):
                probe.scatter_totals([sample(**bad)], 16)
        old = json.loads(sample(sequence=2))
        for k in ("stages", *probe.SCATTER_STAGES):
            old["fields"].pop(k)
        with self.assertRaises(ValueError):
            probe.scatter_totals([sample(), json.dumps(old)], 32)
        with self.assertRaises(ValueError):
            probe.scatter_totals([sample(stages=2, hit=0)], 16)

    def test_work_summaries_are_complete_disjoint_and_diagnostic_only(self):
        import json
        fields = dict(clock_errors=0, driver_ns=100, driver_polls=7,
                      receive_ns=10, intake_ns=6, plan_ns=8, credit_ns=12, storage_ns=34,
                      write_ns=14, notifications=3, intake_calls=7, plan_calls=4,
                      credit_polls=9, storage_polls=5, write_polls=4)

        def row(**change):
            return json.dumps(dict(fields=dict(fields, message="upload_work_summary", **change),
                                   target="torrentng::upload_drain"))

        text = "torrentng::upload_drain: upload_work_summary " + " ".join(
            f"{key}={value}" for key, value in fields.items())
        self.assertEqual(probe.work_totals([text, row()], 2)["storage_ns"], 68)
        self.assertEqual(probe.work_totals([row()], 1), fields)
        for bad in (dict(driver_ns=83), dict(clock_errors=1), dict(plan_calls=0),
                    dict(intake_ns=-1), dict(credit_polls=True)):
            with self.assertRaises(ValueError):
                probe.work_totals([row(**bad)], 1)
        for bad in ([], [row(), row()], [text.replace("receive_ns", "other")],
                    [text.replace("upload_drain", "upload_other")]):
            with self.assertRaises(ValueError):
                probe.work_totals(bad, 1)

    def test_grant_and_scatter_costs_reconcile_by_parent_and_version(self):
        import json
        parent = dict(clock_errors=0, driver_ns=100, driver_polls=7, receive_ns=10,
                      intake_ns=6, plan_ns=8, credit_ns=12, storage_ns=34, write_ns=14,
                      notifications=3, intake_calls=7, plan_calls=4, credit_polls=9,
                      storage_polls=5, write_polls=4)
        detail = dict(grant_first_ns=4, grant_retry_ns=6, validate_ns=3, reserve_ns=2,
                      scatter_admission_ns=5, scatter_prepare_ns=1, scatter_probe_ns=19,
                      scatter_backend_ns=4, grant_first_calls=4, grant_retry_calls=5,
                      scatter_jobs=3, scatter_backend_polls=2)

        def row(data):
            return json.dumps(dict(fields=dict(parent, message="upload_work_summary", **data),
                                   target="torrentng::upload_drain"))

        valid = row(detail)
        worker = dict(scatter_worker_ns=300, scatter_worker_calls=1, scatter_decisions=3,
                      scatter_decision_ns=2, scatter_ready_ns=3, scatter_ready_calls=1)
        extended = row({**detail, **worker})
        turns = dict(select_ns=58, select_polls=17, collect_ns=4, settle_ns=6, paced_turns=4,
                     direct_full=1, direct_partial=1, direct_blocked=1)
        complete = {**detail, **worker, **turns}
        self.assertEqual(probe.work_totals([row(complete)] * 2, 2)["direct_full"], 2)
        flow = dict(pending_credit=2, pending_storage=1, pending_both=1, pending_write=1,
                    pending_select=1, pending_other=0, polls_finished=1, polls_empty=5,
                    polls_single=1, polls_multiple=1, sent_groups=3)
        full = {**complete, **flow}
        self.assertEqual(probe.work_totals([row(full)] * 2, 2)["sent_groups"], 6)
        for bad in (dict(pending_credit=1), dict(polls_single=2), dict(polls_multiple=False),
                    dict(sent_groups=2), dict(sent_groups=4), dict(polls_finished=2, pending_both=0),
                    dict(polls_empty=6, polls_multiple=0), dict(pending_storage=-1, pending_select=3)):
            with self.assertRaises(ValueError):
                probe.work_totals([row({**full, **bad})], 1)
        for bad in ([row(full), row(complete)], [row(complete), row(full)],
                    [row({**complete, "sent_groups": 1})], [row({**detail, **flow})]):
            with self.assertRaises(ValueError):
                probe.work_totals(bad, len(bad))
        for bad in (dict(select_ns=51), dict(settle_ns=15), dict(paced_turns=20),
                    dict(direct_full=4), dict(direct_blocked=False), dict(select_polls=0)):
            with self.assertRaises(ValueError):
                probe.work_totals([row({**complete, **bad})], 1)
        for bad in ([row(complete), extended], [extended, row(complete)],
                    [row({**worker, **detail, "direct_full": 1})]):
            with self.assertRaises(ValueError):
                probe.work_totals(bad, len(bad))
        extra = probe.work_totals([extended, extended], 2)
        self.assertEqual(extra["scatter_worker_ns"], 600)
        self.assertEqual(extra["driver_ns"], 200)
        for bad in (dict(scatter_worker_calls=0), dict(scatter_worker_calls=4),
                    dict(scatter_ready_calls=3), dict(scatter_decisions=4),
                    dict(scatter_decision_ns=20), dict(scatter_ready_ns=5),
                    dict(scatter_worker_ns=-1), dict(scatter_worker_calls=True)):
            with self.assertRaises(ValueError):
                probe.work_totals([row({**detail, **worker, **bad})], 1)
        for bad in ([extended, valid], [valid, extended], [row(worker)],
                    [row({**detail, "scatter_worker_ns": 0})]):
            with self.assertRaises(ValueError):
                probe.work_totals(bad, len(bad))
        both = probe.work_totals([valid, valid], 2, dict(grant_requests=8, grant_retries=10))
        self.assertEqual(both["scatter_probe_ns"], 38)
        self.assertEqual(both["grant_retry_calls"], 10)
        self.assertEqual(probe.work_totals([row({})], 1), parent)
        for bad in [dict(grant_retry_ns=9), dict(scatter_probe_ns=20), dict(validate_ns=True),
                    dict(scatter_jobs=5), dict(grant_first_calls=0), dict(grant_retry_calls=0),
                    dict(scatter_backend_polls=0), dict(scatter_jobs=0), dict(reserve_ns=-1)]:
            with self.assertRaises(ValueError):
                probe.work_totals([row({**detail, **bad})], 1)
        for bad in ([row({}), valid], [valid, row({})], [row(dict(scatter_jobs=1))]):
            with self.assertRaises(ValueError):
                probe.work_totals(bad, len(bad))
        for bad in [dict(grant_requests=3, grant_retries=5), dict(grant_requests=4, grant_retries=6)]:
            with self.assertRaises(ValueError):
                probe.work_totals([valid], 1, bad)

    def test_receive_and_credit_traces_require_complete_balanced_summaries(self):
        import json
        fields = dict(message="upload_wake_summary", receive_wakes=10, receive_polls=20,
                      grant_requests=3, grant_waits=2, grant_retries=5, grant_deadlines=1,
                      grant_signals=2, lowat_armed=3, lowat_ready=1, lowat_expired=1,
                      lowat_interrupted=1, lowat_unsupported=0)
        def event(**change):
            return json.dumps(dict(fields=dict(fields, **change), target="torrentng::upload_drain"))
        row = event()
        self.assertEqual(probe.wake_totals([row, row], 2)["grant_waits"], 4)
        text = "torrentng::upload_drain: upload_wake_summary " + " ".join(
            f"{k}={v}" for k, v in fields.items() if k != "message")
        self.assertEqual(probe.wake_totals([text], 1), probe.wake_totals([row], 1))
        batch = event(grant_followers=2)
        self.assertEqual(probe.wake_totals([batch, batch], 2)["grant_followers"], 4)
        self.assertNotIn("grant_followers", probe.wake_totals([row], 1))
        for sequence in ([row, batch], [batch, row], [event(grant_followers=True)],
                         [event(grant_followers=-1)], [event(grant_followers=7)]):
            with self.assertRaises(ValueError):
                probe.wake_totals(sequence, len(sequence))
        for bad in (dict(receive_wakes=-1), dict(grant_waits=4), dict(grant_retries=2),
                    dict(grant_retries=6), dict(lowat_ready=True), dict(lowat_expired=0),
                    dict(receive_polls=0), dict(lowat_unsupported=2), dict(message="upload_drain_summary")):
            with self.assertRaises(ValueError, msg=bad):
                probe.wake_totals([event(**bad)], 1)
        for bad in ([], [row, row], [row.replace("upload_drain", "upload_other")]):
            with self.assertRaises(ValueError):
                probe.wake_totals(bad, 1)

        ext = dict(lowat_empty=1, lowat_requests=1, lowat_full=0, lowat_other=0,
                   lowat_extended=1, lowat_reexpired=0)
        first = event(**ext)
        second = event(**dict(ext, lowat_empty=0, lowat_reexpired=1))
        stats = probe.wake_totals([first, second], 2)
        self.assertEqual((stats["lowat_extended"], stats["lowat_reexpired"]), (2, 1))
        for patch in (dict(lowat_other=-1), dict(lowat_requests=False), dict(lowat_full=1),
                      dict(lowat_empty=0, lowat_requests=0, lowat_full=2),
                      dict(lowat_reexpired=2, lowat_extended=3), dict(lowat_extended=0)):
            with self.assertRaises(ValueError):
                probe.wake_totals([event(**{**ext, **patch})], 1)
        for entries in ([first, row], [row, first], [event(lowat_empty=1)]):
            with self.assertRaises(ValueError):
                probe.wake_totals(entries, len(entries))

    def test_paired_frames_require_a_matching_wide_read_and_launch_setting(self):
        rows = sample()
        for row in rows:
            if row["client"] == "new":
                row.update(pair_frames=True, scatter=16, runtime_overrides={"TNG_STORAGE_SCATTER_FRAMES": "pair"})
        sweep.report(rows, "new", ["new", "old"], 10, [1])
        for patch in (dict(pair_frames=1), dict(pair_frames=False), dict(scatter=8),
                      dict(runtime_overrides={}), dict(runtime_overrides={"TNG_STORAGE_SCATTER_FRAMES": "bad"})):
            with self.assertRaises(ValueError):
                sweep.report([dict(r, **patch) if r["client"] == "new" else r for r in rows],
                             "new", ["new", "old"], 10, [1])

    def test_single_wide_requires_paired_frames_and_an_explicit_limit(self):
        rows = sample()
        opts = {"TNG_STORAGE_SCATTER_FRAMES": "pair", "TNG_UPLOAD_WIDE_GRANTS": "1"}
        for row in rows:
            if row["client"] == "new":
                row.update(scatter=16, pair_frames=True, single_wide=True, runtime_overrides=opts)
        sweep.report(rows, "new", ["new", "old"], 10, [1])
        for patch in (dict(single_wide=1), dict(single_wide=False), dict(pair_frames=False),
                      dict(runtime_overrides={"TNG_STORAGE_SCATTER_FRAMES": "pair"})):
            with self.assertRaises(ValueError):
                sweep.report([dict(r, **patch) if r["client"] == "new" else r for r in rows],
                             "new", ["new", "old"], 10, [1])

    def test_class_peak_counters_are_distinct_from_retained_bytes(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "metrics"
            path.write_text('torrentng_storage_frame_class_bytes{size="131072",state="active_peak"} 524288\n'
                            'torrentng_storage_frame_class_bytes{size="262144",state="idle"} 0\n')
            self.assertEqual(probe.storage_gauges(path), {"frame_131072_active_peak": 524288,
                                                        "frame_262144_idle": 0})
            path.write_text(path.read_text() * 2)
            with self.assertRaises(ValueError):
                probe.storage_gauges(path)

    def test_cycle_and_credit_require_independent_launch_evidence(self):
        rows = sample()
        for row in rows:
            if row["client"] == "new":
                row.update(next_turn=True, turn_cycle=True, credit_refill=True, rcvlowat=8,
                           runtime_overrides={"TNG_UPLOAD_REFILL_WAIT": "credit", "TNG_UPLOAD_TURN_WAKE": "cycle"})
        sweep.report(rows, "new", ["new", "old"], 10, [1])
        for patch in (dict(credit_refill=1), dict(credit_refill=False), dict(rcvlowat=None),
                      dict(overlap_refill=True), dict(gather_refill=True), dict(runtime_overrides={}),
                      dict(turn_pulse=True), dict(turn_cycle=False), dict(next_turn=False)):
            with self.assertRaises(ValueError):
                sweep.report([dict(r, **patch) if r["client"] == "new" else r for r in rows],
                             "new", ["new", "old"], 10, [1])

    def test_gather_is_exclusive_and_matches_launch_environment(self):
        rows = sample()
        for r in rows:
            if r["client"] == "new":
                r.update(gather_refill=True, rcvlowat=8, runtime_overrides={"TNG_UPLOAD_REFILL_WAIT": "gather"})
        sweep.report(rows, "new", ["new", "old"], 10, [1])
        for patch in (dict(gather_refill=1), dict(gather_refill=False), dict(rcvlowat=None),
                      dict(overlap_refill=True), dict(refill_wait=True), dict(runtime_overrides={})):
            with self.assertRaises(ValueError):
                sweep.report([dict(r, **patch) if r["client"] == "new" else r for r in rows],
                             "new", ["new", "old"], 10, [1])

    def test_overlap_cannot_hide_a_changed_or_conflicting_receive_policy(self):
        rows = sample()
        changed = [r for r in rows if r["client"] == "new"]
        for r in changed:
            r["overlap_refill"] = True
        sweep.report(rows, "new", ["new", "old"], 10, [1])
        for patch in (dict(overlap_refill=1), dict(refill_wait=True), dict(rcvlowat=9),
                      dict(kind="rtorrent"), dict(wide=True), dict(paced=True)):
            with self.subTest(patch=patch), self.assertRaises(ValueError):
                bad = [dict(r, **patch) if r["client"] == "new" else r for r in rows]
                sweep.report(bad, "new", ["new", "old"], 10, [1])
        for r in changed:
            r["rcvlowat"] = 16
        sweep.report(rows, "new", ["new", "old"], 10, [1])
        changed[0]["overlap_refill"] = False
        with self.assertRaises(ValueError):
            sweep.report(rows, "new", ["new", "old"], 10, [1])

    def test_grouped_and_window_advice_and_refill_wait_remain_separate(self):
        for mode in ("window_prefetch", "merge_prefetch", "reuse_prefetch", "demand_prefetch"):
            rows = sample()
            for row in rows:
                if row["client"] == "new":
                    row.update({mode: True, "refill_wait": True})
            sweep.report(rows, "new", ["old", "new"], 10, [1])
            for change in ({mode: False}, dict(refill_wait=False)):
                bad = copy.deepcopy(rows)
                bad[0].update(change)
                with self.assertRaisesRegex(ValueError, "Client changed"):
                    sweep.report(bad, "new", ["old", "new"], 10, [1])
            for change in ({mode: 1}, dict(kind="rtorrent"), dict(merge_prefetch=True, window_prefetch=True),
                           dict(cluster_prefetch=True), dict(wide=True), dict(refill_wait=1)):
                bad = copy.deepcopy(rows)
                for row in bad:
                    if row["client"] == "new":
                        row.update(change)
                with self.assertRaises(ValueError):
                    sweep.report(bad, "new", ["old", "new"], 10, [1])

    def test_history_needs_an_attainable_eight_block_group(self):
        for mode in ("reuse_prefetch", "demand_prefetch"):
            for width in (0, 2, 4, 8, 16):
                with self.subTest(mode=mode, width=width):
                    self.check_history_group(mode, width)

    def check_history_group(self, mode, width):
        rows = sample()
        for row in rows:
            if row["client"] == "new":
                row.update({mode: True, "scatter": width})
        if width >= 8:
            sweep.report(rows, "new", ["old", "new"], 10, [1])
        else:
            with self.assertRaisesRegex(ValueError, "groups of eight"):
                sweep.report(rows, "new", ["old", "new"], 10, [1])

    def test_intake_diagnostics_are_complete_or_absent_per_daemon(self):
        fields = dict(message="upload_drain_summary", turns=2, probes=0, paired=0, pending=0,
                      deferred=0, control=0, frames=16, payload=262144, writes=2)
        def event(**kwargs):
            return json.dumps(dict(fields=dict(fields, **kwargs), target="torrentng::upload_drain"))
        new = dict(request_runs=5, request_singles=2, requests=16, refill_waits=1)
        valid = event(**new)
        totals = probe.drain_totals([valid, valid], 2, 262144)
        self.assertEqual((totals["request_runs"], totals["requests"], totals["refill_waits"]), (10, 32, 2))
        for patch in (dict(request_runs=1), dict(requests=7), dict(refill_waits=3), dict(request_singles=True)):
            with self.assertRaises(ValueError):
                probe.drain_totals([event(**dict(new, **patch))], 1, 262144)
        for bad in ([event(),valid], [valid,event()], [event(requests=1),valid]):
            with self.assertRaises(ValueError):
                probe.drain_totals(bad, 2, 262144)

    def test_worker_feedback_is_always_paired_with_cache_only_reads(self):
        rows = sample()
        for row in rows:
            if row["client"] == "new":
                row["feedback_prefetch"] = True
        with self.assertRaises(ValueError):
            sweep.report(rows, "new", ["old", "new"], 10, [1])
        for row in rows:
            row["hybrid_nowait"] = row["client"] == "new"
        sweep.report(rows, "new", ["old", "new"], 10, [1])

    def test_peer_cache_treatment_and_post_transfer_gauges(self):
        clients = [("seed", "torrentngd", "x"), ("rt", "rtorrent", "y")]
        self.assertEqual(probe.seed.peer_cache_line(None), "")
        self.assertEqual(probe.seed.peer_cache_line(1), "peer_read_cache_bytes = 1048576\n")
        self.assertEqual(probe.cache_limits(["seed=0"], clients), {"seed": 0})
        for options in (["seed=1", "seed=2"], ["seed=65"], ["rt=8"], ["seed=-1"], ["bad=1"]):
            with self.assertRaises(ValueError):
                probe.cache_limits(options, clients)
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "data"
            path.write_text("torrentng_storage_peer_read_cache_bytes 100\n"
                            "torrentng_storage_peer_read_cache_hits_total 2\n"
                            "torrentng_storage_frame_bytes_retained 2048\n")
            self.assertEqual(probe.storage_gauges(path), {"peer_read_cache_bytes": 100,
                                                        "frame_bytes_retained": 2048})
        rows = sample()
        rows[0]["peer_cache_mib"] = 0
        with self.assertRaisesRegex(ValueError, "changed"):
            sweep.report(rows, "new", ["new", "old"], 10, [1])

    def test_allocator_choice_is_pinned_per_client(self):
        rows = sample()
        for row in rows:
            row["two_arenas"] = row["client"] == "new"
        sweep.report(rows, "new", ["new", "old"], 10, [1])
        for value in (False, 1, "true", None):
            rows[0]["two_arenas"] = value
            with self.assertRaises(ValueError):
                sweep.report(rows, "new", ["new", "old"], 10, [1])
        rows[0].update(two_arenas=True, vector=True)
        with self.assertRaises(ValueError):
            sweep.report(rows, "new", ["new", "old"], 10, [1])
        rows[0].update(verify_chunks=True)
        with self.assertRaisesRegex(ValueError, "allocator"):
            sweep.report(rows, "new", ["new", "old"], 10, [1])
        rows[0].update(two_arenas=True, verify_chunks=False, kind="rtorrent")
        with self.assertRaisesRegex(ValueError, "allocator"):
            sweep.report(rows, "new", ["new", "old"], 10, [1])

    def test_steal_ticks_pin_affinity_and_frequency_without_changing_metrics(self):
        rows = sample()
        for row in rows:
            row.update(full_s=3, full_cpu_ns=row["cpu_ns"])
        baseline = sweep.report(rows, "new", ["new", "old"], 10, [1])
        for n, row in enumerate(rows):
            row["cpu_steal"] = dict(ticks_per_second=100, elapsed_ns=3_200_000_000,
                                    ticks_by_cpu={1: 0, 2: n})
        rows[1] = json.loads(json.dumps(rows[1]))
        self.assertEqual(sweep.report(rows, "new", ["new", "old"], 10, [1]), baseline)
        valid = rows[0]["cpu_steal"]
        for bad in (None, {}, dict(valid, ticks_per_second=200), dict(valid, elapsed_ns=2_999_999_999),
                    dict(valid, ticks_by_cpu={}), dict(valid, ticks_by_cpu={1: 2, 3: 3}),
                    dict(valid, ticks_by_cpu={1: False, 2: 1}), dict(valid, ticks_by_cpu={1: -1, 2: 0}),
                    dict(valid, ticks_by_cpu={"01": 0, "2": 0}), dict(valid, ticks_by_cpu={1: 0, "1": 0})):
            rows[0]["cpu_steal"] = bad
            with self.assertRaises(ValueError):
                sweep.report(rows, "new", ["new", "old"], 10, [1])

    def test_device_and_connection_windows_must_contain_the_entire_payload(self):
        rows = sample()
        for row in rows:
            row.update(full_s=3, full_cpu_ns=row["cpu_ns"],
                       device=dict(seconds=3.1, read_ios=1, read_bytes=512, read_ms=1,
                                   write_ios=1, write_bytes=512, busy_ms=1, weighted_ms=2))
        sweep.report(rows, "new", ["new", "old"], 10, [1])
        for change in (dict(full_s=1), dict(full_cpu_ns=1), dict(full_s=float("nan")),
                       dict(start_read_bytes=1), dict(device=None),
                       dict(device=dict(rows[0]["device"], seconds=2.9)),
                       dict(device=dict(rows[0]["device"], read_ios=-1))):
            broken = copy.deepcopy(rows)
            broken[0].update(change)
            with self.assertRaises(ValueError):
                sweep.report(broken, "new", ["new", "old"], 10, [1])
        for key in ("device", "full_s", "full_cpu_ns"):
            del rows[0][key]
        with self.assertRaises(ValueError):
            sweep.report(rows, "new", ["new", "old"], 10, [1])

    def test_request_order_may_change_by_round_but_never_by_client(self):
        rows = sample()
        for row in rows:
            row.update(seed=2**64 - 1, request_seed=(row["round"] - 2) % 2**64, vary_requests=True)
        sweep.report(rows, "new", ["old", "new"], 10, [1])
        for change in (dict(request_seed=5), dict(vary_requests=False), dict(vary_requests=1)):
            broken = copy.deepcopy(rows)
            broken[0].update(change)
            with self.assertRaises(ValueError):
                sweep.report(broken, "new", ["old", "new"], 10, [1])

    def test_all_clients_must_sample_reads_at_the_same_payload_offset(self):
        rows = sample()
        for row in rows:
            row.update(full_s=3, full_cpu_ns=row["cpu_ns"] + 1, start_read_bytes=15,
                       checkpoint_read_bytes=31, read_checkpoint_mib=4,
                       process=dict(ticks_per_second=100, user_ticks=12, system_ticks=10, syscr=10, syscw=4,
                                    minor_faults=1, major_faults=0, read_bytes=16, write_bytes=0))
        sweep.report(rows, "new", ["old", "new"], 10, [1])
        for change in (dict(read_checkpoint_mib=8), dict(checkpoint_read_bytes=14),
                       dict(checkpoint_read_bytes=32), dict(start_read_bytes=None), dict(device={})):
            broken = copy.deepcopy(rows)
            broken[0].update(change)
            with self.assertRaises(ValueError):
                sweep.report(broken, "new", ["old", "new"], 10, [1])

    def test_diskstats_use_fixture_device_and_ignore_non_cumulative_inflight(self):
        rows = ["8 0 sda 10 0 5 0 0 0 0 0 0 0 0", "8 1 sda1 32 1 7 9 8 1 3 2 77 10 14 0 0 0 0"]
        self.assertEqual(probe.device_counters((8, 1), rows),
                         dict(read_ios=32, read_bytes=3584, read_ms=9, write_ios=8,
                              write_bytes=1536, busy_ms=10, weighted_ms=14))
        with self.assertRaises(ValueError):
            probe.device_counters((0, 2), rows)

    def test_storage_bytes_require_consistent_process_counters(self):
        rows = sample()
        def report():
            return sweep.report(rows, "new", ["new", "old"], 10, [1])
        for row in rows:
            row["process"] = dict(ticks_per_second=100, user_ticks=12, system_ticks=10,
                                  syscr=10, syscw=4, minor_faults=1, major_faults=0)
        report()  # Legacy observations are still comparable to one another.
        rows[0]["process"].update(read_bytes=0, write_bytes=34)
        with self.assertRaises(ValueError):
            report()
        for row in rows:
            row["process"].update(read_bytes=0, write_bytes=34)
        report()
        rows[0]["process"]["read_bytes"] = -1
        with self.assertRaises(ValueError):
            report()
        del rows[0]["process"]["read_bytes"]
        with self.assertRaises(ValueError):
            report()

    def test_request_latency_includes_every_block_and_reports_the_slowest_peer(self):
        self.assertEqual(probe.seed.request_latency(list(range(100, 0, -1)), 100)["request_p99_ms"], 99)
        self.assertEqual(probe.seed.request_latency([4, 3], 2)["request_p99_ms"], 4)
        with self.assertRaises(ValueError):
            probe.seed.request_latency([1], 2)
        rows = sample()
        for row in rows:
            row.update(workload=dict(mib=512, peers=2),
                       request_timings=[dict(blocks=32768, p99_ms=n) for n in (5, 3)])
        def report():
            return sweep.report(rows, "new", ["new", "old"], 10, [1])
        self.assertEqual(report()["family"], 4)
        self.assertEqual(report()["cases"][1]["worst_peer_p99_ms"]["medians"]["new"], 5)
        for bad in (None, [], [None, None], [dict(blocks=1, p99_ms=2)] * 2,
                    [dict(blocks=32768, p99_ms=float("nan"))] * 2):
            rows[-1]["request_timings"] = bad
            with self.assertRaises(ValueError):
                report()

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

    def test_single_case_pair_order_keeps_each_arm_in_each_position_once(self):
        rows = list(probe.run_order([17], 4, 8, 1, balanced_pairs=True))
        self.assertEqual([r[3] for r in rows], sum(probe.crossover_orders(4, 8, 18), []))
        for offset in (0, 16):
            cycle = rows[offset:offset + 16]
            for arm in range(4):
                self.assertEqual(sorted(r[2] for r in cycle if r[3] == arm), [1, 2, 3, 4])
            for case, _, position, _, slot in cycle:
                self.assertEqual((case, position), (17, slot))

    def test_capped_receiver_cases_use_the_same_warm_fixture(self):
        import json
        corpus = json.loads((Path(__file__).resolve().parents[1] /
                             "certification/benchmarks/seed-rate-corpus.json").read_text())
        cases = corpus["validation"] + corpus["scatter_validation"] + corpus["drain_validation"]
        sweep.check_burst_pair([cases[15], cases[13]])
        sweep.check_pacing_pair([cases[13], cases[17]])
        sweep.check_pacing_pair([cases[16], cases[18]])
        self.assertEqual(cases[18], dict(cases[17], mib=64))
        with self.assertRaisesRegex(ValueError, "identical workloads"):
            sweep.check_pacing_pair([cases[13], cases[18]])
        self.assertEqual(cases[17]["mib_per_second"], 4)
        self.assertEqual(cases[15]["cache"], "warm-file-pages")
        self.assertEqual(cases[15]["request_burst"], 8)

    def test_interleaved_bursts_change_only_the_request_schedule(self):
        rows = []
        for case, pair, pos, client, slot in probe.run_order([16, 14], 2, 4, 42):
            r = sample()[client]
            r.update(case=case, round=pair, position=pos, interleaved_position=slot)
            r["workload"].update(window=32, upload_limit=16 << 20)
            if case == 16:
                r["workload"]["request_burst"] = 8
                r["cpu_s_gib"] /= 2
                r["cpu_ns"] //= 2
            rows.append(r)
        out = sweep.report(rows, "new", ["new", "old"], 4, [16, 14])
        self.assertNotIn("limit_comparison", out)
        self.assertEqual(out["burst_comparison"]["clients"]["new"]["cpu_s_gib"]["median_ratio"], .5)
        for extra in ({"upload_limit": 0}, {"window": 31}, {"request_burst": 1},
                      {"request_burst": 9}, {"request_burst": True}):
            broken = copy.deepcopy(rows)
            for r in broken:
                if r["case"] == 16:
                    r["workload"].update(extra)
            with self.assertRaises(ValueError):
                sweep.report(broken, "new", ["new", "old"], 4, [16, 14])
        with self.assertRaises(ValueError):
            sweep.check_burst_pair([dict(window=4), dict(window=4, request_burst=8)])

    def test_interleaved_pacing_keeps_nominal_aggregate_rate_and_peer_shape(self):
        rows = []
        for case, pair, pos, client, slot in probe.run_order([14, 18], 2, 4, 42):
            r = sample()[client]
            r.update(case=case, round=pair, position=pos, interleaved_position=slot)
            r["workload"]["mib_per_second"] = 4
            if case == 14:
                r["workload"].update(mib_per_second=64, upload_limit=4 << 20)
                r["cpu_s_gib"] *= 2
                r["cpu_ns"] *= 2
            rows.append(r)
        result = sweep.report(rows, "new", ["new", "old"], 4, [14, 18])
        self.assertNotIn("limit_comparison", result)
        self.assertEqual(result["pacing_comparison"]["clients"]["new"]["cpu_s_gib"]["median_ratio"], 2)
        server = dict(peers=4, mib_per_second=64, upload_limit=16 << 20)
        receivers = dict(peers=4, mib_per_second=4)
        sweep.check_pacing_pair([receivers, server])
        for change in (dict(peers=2), dict(window=32), dict(mib_per_second=True),
                       dict(mib_per_second=3), dict(upload_limit=1), dict(mib_per_second=64)):
            with self.assertRaises(ValueError):
                sweep.check_pacing_pair([server, {**receivers, **change}])
        with self.assertRaises(ValueError):
            sweep.check_pacing_pair([receivers, dict(server, mib_per_second=3)])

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

    def test_scatter_family_separates_default_from_disabled_and_rejects_mixed_runs(self):
        clients = [("old", "torrentngd", "a"), ("new", "torrentngd", "b"), ("rt", "rtorrent", "c")]
        self.assertEqual(probe.scatter_limits(["old=0", "new=8"], clients), {"old": 0, "new": 8})
        self.assertEqual(probe.scatter_limits(["new=16"], clients), {"new": 16})
        for args in (["rt=2"], ["missing=4"], ["old=1"], ["new=17"], ["new=8", "new=4"], ["new"]):
            with self.assertRaises(ValueError):
                probe.scatter_limits(args, clients)
        for value in (0, 2, 4, 8, 16):
            rows = sample()
            for row in rows:
                if row["client"] == "new":
                    row["scatter"] = value
            sweep.report(rows, "new", ["new", "old"], 10, [1])
            del rows[0]["scatter"]
            with self.assertRaises(ValueError):
                sweep.report(rows, "new", ["new", "old"], 10, [1])
        for invalid in (True, -1, 1, 3, 9, "4"):
            rows = sample()
            for row in rows:
                row["scatter"] = invalid
            with self.assertRaises(ValueError):
                sweep.report(rows, "new", ["new", "old"], 10, [1])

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
