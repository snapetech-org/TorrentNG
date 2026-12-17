#!/usr/bin/env python3
"""Reject incomplete client sweeps and compare matched medians without pooling cases."""
import argparse
import json
import math
from pathlib import Path
from statistics import median


def interval(values, family):
    """Two-sided sign interval for an independent paired-median ratio.

    Correct the comparisons together by Bonferroni. An unbounded interval
    from a small sample is represented by null, never by its sample range.
    """
    n = len(values)
    if not n or family < 1:
        raise ValueError("Empty family or sample")
    tail, found = 0, None
    ordered = sorted(values)
    for k in range((n + 1) // 2):
        tail += math.comb(n, k)
        if 40 * family * tail > 2**n:
            break
        found = [ordered[k], ordered[-1 - k]]
    return found


def peak_pss_mib(peak):
    # Older sweeps recorded PSS alone. Peaks may occur at different
    # samples, so only pointwise upper bounds survive aggregation.
    if (not isinstance(peak, dict) or type(peak.get("Pss")) is not int or peak["Pss"] <= 0
            or any(type(peak[k]) is not int or peak[k] < 0
                   for k in ("Rss", "Anonymous", "Pss_File") if k in peak)
            or peak.get("Pss_File", 0) > peak["Pss"]
            or ("Rss" in peak and max(peak["Pss"], peak.get("Anonymous", 0)) > peak["Rss"])):
        raise ValueError("Invalid memory peaks")
    return peak["Pss"] / 1024


def validate_counters(counters):
    fields = {"ticks_per_second", "user_ticks", "system_ticks", "syscr", "syscw",
              "minor_faults", "major_faults"}
    # Older traces captured syscall counts only. A comparison cannot mix
    # instruments, or report a missing storage byte count as a measured zero.
    if (not isinstance(counters, dict)
            or set(counters) not in (fields, fields | {"read_bytes", "write_bytes"})
            or any(type(v) is not int or v < 0 for v in counters.values())
            or not counters["ticks_per_second"]):
        raise ValueError("Invalid process counters")


def validate_transfer_window(row, counters):
    # Older sweeps have only payload clocks. Keep those comparable to each
    # other, but reject partially collected new clocks or mixed instruments.
    full = "full_cpu_ns" in row or "full_s" in row
    start = row.get("start_read_bytes")
    if full:
        if (type(row.get("full_cpu_ns")) is not int or row["full_cpu_ns"] < row["cpu_ns"]
                or type(row.get("full_s")) not in (int, float) or not math.isfinite(row["full_s"])
                or row["full_s"] < row["payload_s"]):
            raise ValueError("Invalid connection-to-payload interval")
        if counters is not None and "read_bytes" in counters:
            if type(start) is not int or start < 0:
                raise ValueError("Missing pre-payload process read count")
        elif start is not None:
            raise ValueError("No matching payload read count")
    elif start is not None:
        raise ValueError("Missing connection sample")
    device = row.get("device")
    if device is not None:
        fields = {"read_ios", "read_bytes", "read_ms", "write_ios", "write_bytes", "busy_ms", "weighted_ms"}
        if (not full or not isinstance(device, dict) or set(device) != fields | {"seconds"}
                or any(type(device[k]) is not int or device[k] < 0 for k in fields)
                or type(device["seconds"]) not in (int, float) or not math.isfinite(device["seconds"])
                or device["seconds"] < row["full_s"]):
            raise ValueError("Invalid device counters or interval")
    steal = row.get("cpu_steal")
    coverage = None
    if steal is not None:
        if (not full or not isinstance(steal, dict)
                or set(steal) != {"ticks_by_cpu", "elapsed_ns", "ticks_per_second"}
                or type(steal["elapsed_ns"]) is not int or steal["elapsed_ns"] < row["full_s"] * 1e9
                or type(steal["ticks_per_second"]) is not int or steal["ticks_per_second"] <= 0
                or (counters is not None and steal["ticks_per_second"] != counters["ticks_per_second"])):
            raise ValueError("Invalid CPU steal interval or tick frequency")
        by_cpu = steal["ticks_by_cpu"]
        if (not isinstance(by_cpu, dict) or not by_cpu
                or any(type(v) is not int or v < 0 for v in by_cpu.values())
                or any(not str(cpu).isascii() or not str(cpu).isdecimal()
                       or str(cpu) != str(int(cpu)) for cpu in by_cpu)
                or len(set(map(int, by_cpu))) != len(by_cpu)):
            raise ValueError("Invalid per-CPU steal ticks")
        # CPU indices are integers in memory and strings after JSON round-trip.
        coverage = steal["ticks_per_second"], tuple(sorted(map(int, by_cpu)))
    return full, device is not None, coverage


def validate_threads(threads, cpu_ns):
    keys = {"count", "cpu_ns", "runqueue_ns", "voluntary", "involuntary"}
    if (not isinstance(threads, dict) or set(threads) != {"groups", "sample_ns", "residual_ns", "unmatched"}
            or not isinstance(threads["groups"], dict) or not threads["groups"]
            or any(type(threads[k]) is not int for k in ("sample_ns", "unmatched", "residual_ns"))
            or min(threads["sample_ns"], threads["unmatched"]) < 0):
        raise ValueError("Invalid thread snapshot")
    for group in threads["groups"].values():
        if (not isinstance(group, dict) or set(group) != keys or not group["count"]
                or any(type(v) is not int or v < 0 for v in group.values())):
            raise ValueError("Invalid thread counters")
    if sum(g["cpu_ns"] for g in threads["groups"].values()) + threads["residual_ns"] != cpu_ns:
        raise ValueError("Thread CPU does not reconcile with process clock")


def check_limit_pair(specs):
    if len(specs) != 2:
        raise ValueError("Choose exactly two upload-limit cases")
    first, second = (dict(spec) for spec in specs)
    values = (first.pop("upload_limit", 0), second.pop("upload_limit", 0))
    if first != second or values[0] == values[1] or any(type(v) is not int or v < 0 for v in values):
        raise ValueError("Only the upload limit may differ between the selected cases")


def check_pacing_pair(specs):
    """Move the nominal bottleneck between one server cap and equal peer rates."""
    if len(specs) != 2:
        raise ValueError("Choose exactly two pacing cases")
    cases = [dict(spec) for spec in specs]
    limits = [case.pop("upload_limit", 0) for case in cases]
    rates = [case.pop("mib_per_second", None) for case in cases]
    peers = cases[0].get("peers")
    if (cases[0] != cases[1] or any(type(n) is not int or n <= 0 for n in [peers, *rates])
            or any(type(n) is not int or n < 0 for n in limits) or limits.count(0) != 1):
        raise ValueError("Pacing cases need one server cap and otherwise identical workloads")
    slow = limits.index(0)
    fast = 1 - slow
    if rates[fast] <= rates[slow] or limits[fast] != peers * rates[slow] * (1 << 20):
        raise ValueError("Receiver rates must add up to the other case's server limit")


def check_burst_pair(specs):
    if len(specs) != 2:
        raise ValueError("Choose exactly two receiver burst cases")
    first, second = (dict(spec) for spec in specs)
    values = (first.pop("request_burst", 1), second.pop("request_burst", 1))
    window = first.get("window")
    if (first != second or any(type(v) is not int for v in values) or set(values) != {1, 8}
            or type(window) is not int or window < 8):
        raise ValueError("Only the receiver request burst may differ, with sizes 1 and 8")


def compare_workloads(config, groups, labels, cases, repeats):
    a, b = cases
    if config[a][0] != config[b][0] or config[a][2:] != config[b][2:]:
        raise ValueError("Interleaved cases require identical fixtures and probes")
    ratios = {}
    for label in labels:
        ratios[label] = {}
        for metric in groups[a, 1][label][1]:
            values = [groups[a, i][label][1][metric] / groups[b, i][label][1][metric]
                      for i in range(1, repeats + 1)]
            ratios[label][metric] = dict(median_ratio=median(values), below_one=sum(v < 1 for v in values),
                                        above_one=sum(v > 1 for v in values), range=[min(values), max(values)])
    return dict(numerator_case=a, denominator_case=b, clients=ratios)


def paired_outcomes(pairs):
    """Count same-round results. Never combine wins from different runs.

    A side dominates when it is at least as good on every measured
    dimension and strictly better on one. An exact tie is a separate
    outcome. The CPU and throughput count requires two strict wins.
    """
    result = dict(candidate_dominates=0, reference_dominates=0, tradeoffs=0, ties=0,
                  lower_cpu_and_faster=0)
    for current, reference in pairs:
        if current.keys() != reference.keys():
            raise ValueError("Paired measurements have different dimensions")
        faster = current["mib_s"] > reference["mib_s"]
        if faster and current["cpu_s_gib"] < reference["cpu_s_gib"]:
            result["lower_cpu_and_faster"] += 1
        better = worse = False
        for key, actual in current.items():
            other = reference[key]
            if actual == other:
                continue
            improved = actual > other if key == "mib_s" else actual < other
            if improved:
                better = True
            else:
                worse = True
        if better and worse:
            result["tradeoffs"] += 1
        elif better:
            result["candidate_dominates"] += 1
        elif worse:
            result["reference_dominates"] += 1
        else:
            result["ties"] += 1
    return result


def cpu_sensitivity(pairs):
    """Compare equal-payload CPU totals with each matched round omitted once."""
    current, other = zip(*pairs)
    a, b = sum(current), sum(other)
    # Work in process nanoseconds. Removing a costly run from a rounded
    # floating-point total can hide or even erase the remaining small runs.
    without = [(a - x) / (b - y) for x, y in zip(current, other)] if len(current) > 1 else []
    return dict(total_ratio=a / b, lower_rounds=sum(x < y for x, y in zip(current, other)),
                leave_one_out_ratios=without,
                leave_one_out_range=[min(without), max(without)] if without else None)


def report(rows, candidate, labels, repeats, cases):
    if len(labels) != len(set(labels)) or len(labels) < 2 or candidate not in labels:
        raise ValueError("Declare all distinct clients including the candidate")
    if repeats not in range(1, 101) or not cases or len(cases) != len(set(cases)):
        raise ValueError("Declare distinct cases and a valid round count")
    by_client, config, groups = {}, {}, {}
    cpu_times = {}
    interleaved = None
    last_slot = 0
    case_positions = {}
    for row in rows:
        label, case, pair = row["client"], row["case"], row["round"]
        key = case, pair
        indexed = "interleaved_position" in row
        if interleaved is None:
            interleaved = indexed
        if interleaved != indexed:
            raise ValueError("Missing interleaved comparison position")
        if indexed:
            width = len(labels) * len(cases)
            slot = row["interleaved_position"]
            case_positions[key] = case_positions.get(key, 0) + 1
            if (type(slot) is not int or slot != last_slot % width + 1
                    or pair != last_slot // width + 1 or row["position"] != case_positions[key]):
                raise ValueError("Inconsistent interleaved order")
            last_slot += 1
        if label not in labels or case not in cases or pair not in range(1, repeats + 1):
            raise ValueError("Unexpected treatment, case or round")
        if row["verified"] is not True or label in groups.setdefault(key, {}):
            raise ValueError("Unverified or duplicate observation")
        identity = (row["binary_sha256"], row["kind"], row["shared"], row.get("paced", False),
                    row.get("fair", False), row.get("wide", False),
                    row.get("nowait", False), row.get("resident", False), row.get("recent", False),
                    row.get("scatter_nowait", False), row.get("hybrid_nowait", False))
        if (any(type(flag) is not bool for flag in identity[2:])
                or sum(identity[3:6]) > 1 or sum(identity[6:]) > 1
                or (identity[1] != "torrentngd" and any(identity[2:]))):
            raise ValueError("Invalid experimental treatment")
        if (row.get("diagnostic", False) is not False or row.get("drain_stats") is not None
                or row.get("handoff_stats") is not None or row.get("wake_stats") is not None
                or row.get("work_stats") is not None or row.get("scatter_stats") is not None
                or row.get("allocation_requests") is not None):
            raise ValueError("Upload diagnostics must stay separate from timing comparisons")
        drain, retained = row.get("drain", False), row.get("retained", False)
        if (type(drain) is not bool or type(retained) is not bool
                or (retained and any(identity[6:]))
                or ((drain or retained) and identity[1] != "torrentngd")):
            raise ValueError("Invalid upload drain or retained-read treatment")
        prefetch = row.get("prefetch", False)
        adaptive = row.get("adaptive_prefetch", False)
        modes = (prefetch, adaptive, row.get("miss_prefetch", False),
                 row.get("cluster_prefetch", False), row.get("extent_prefetch", False),
                 row.get("merge_prefetch", False), row.get("window_prefetch", False),
                 row.get("reuse_prefetch", False), row.get("demand_prefetch", False),
                 row.get("feedback_prefetch", False))
        if (any(type(mode) is not bool for mode in modes) or sum(modes) > 1
                or (modes[-1] and not (row.get("hybrid_nowait") or row.get("scatter_nowait")))
                or (any(modes) and identity[1] != "torrentngd")):
            raise ValueError("Invalid prefetch treatment")
        handoff = row.get("handoff")
        if handoff is not None and (handoff not in ("queue", "wake", "both") or identity[1] != "torrentngd"):
            raise ValueError("Invalid peer handoff mode")
        next_turn = row.get("next_turn", False)
        turn_deadline = row.get("turn_deadline", False)
        turn_round = row.get("turn_round", False)
        turn_batch = row.get("turn_batch", False)
        turn_cycle = row.get("turn_cycle", False)
        turn_pulse = row.get("turn_pulse", False)
        ready_path = row.get("ready_path")
        if ready_path is not None and (ready_path not in ("write", "turn") or identity[1] != "torrentngd"):
            raise ValueError("Invalid ready upload path")
        if ready_path != (row.get("runtime_overrides") or {}).get("TNG_UPLOAD_READY"):
            raise ValueError("Ready upload setting differs from launch environment")
        peer_owner = row.get("peer_owner", False)
        if type(peer_owner) is not bool or (peer_owner and identity[1] != "torrentngd"):
            raise ValueError("Invalid TorrentNG peer owner policy")
        turn_modes = (turn_deadline, turn_round, turn_batch, turn_pulse, turn_cycle)
        if (type(next_turn) is not bool or any(type(mode) is not bool for mode in turn_modes)
                or sum(turn_modes) > 1 or (any(turn_modes) and not next_turn)
                or (next_turn and (identity[1] != "torrentngd" or any(identity[3:6])))):
            raise ValueError("Selective turn wake requires automatic TorrentNG pacing")
        if turn_cycle != ((row.get("runtime_overrides") or {}).get("TNG_UPLOAD_TURN_WAKE") == "cycle"):
            raise ValueError("Cycle setting differs from launch environment")
        if turn_pulse != ((row.get("runtime_overrides") or {}).get("TNG_UPLOAD_TURN_WAKE") == "pulse"):
            raise ValueError("Pulse setting differs from launch environment")
        refill_wait = row.get("refill_wait", False)
        overlap = row.get("overlap_refill", False)
        if (type(refill_wait) is not bool or type(overlap) is not bool or (refill_wait and overlap)
                or ((refill_wait or overlap) and (identity[1] != "torrentngd" or any(identity[3:6])))):
            raise ValueError("Refill trials require automatic TorrentNG pacing")
        threshold = row.get("rcvlowat")
        gather = row.get("gather_refill", False)
        credit = row.get("credit_refill", False)
        if (type(credit) is not bool or (credit and (threshold is None or overlap or refill_wait or gather))
                or credit != ((row.get("runtime_overrides") or {}).get("TNG_UPLOAD_REFILL_WAIT") == "credit")):
            raise ValueError("Credit refill needs an exclusive TCP threshold and matching launch setting")
        if (type(gather) is not bool or (gather and (threshold is None or overlap or refill_wait))
                or gather != ((row.get("runtime_overrides") or {}).get("TNG_UPLOAD_REFILL_WAIT") == "gather")):
            raise ValueError("Gather requires an exclusive TCP threshold and matching launch setting")
        if threshold is not None and (type(threshold) is not int or threshold not in (4, 8, 16)
                                      or identity[1] != "torrentngd" or any(identity[3:6]) or refill_wait):
            raise ValueError("Invalid TCP receive threshold")
        window_progress = row.get("window_progress", False)
        if type(window_progress) is not bool or (window_progress and identity[1] != "torrentngd"):
            raise ValueError("Invalid TorrentNG upload progress policy")
        identity += (drain, retained, *modes, handoff, next_turn, turn_deadline, refill_wait, overlap, threshold, window_progress, turn_round, turn_batch, peer_owner, ready_path, turn_pulse, gather, turn_cycle, credit)
        scatter = row.get("scatter")
        paired = row.get("pair_frames", False)
        single_wide = row.get("single_wide", False)
        wide_setting = (row.get("runtime_overrides") or {}).get("TNG_UPLOAD_WIDE_GRANTS")
        if (type(single_wide) is not bool or wide_setting != ("1" if single_wide else None)
                or (single_wide and (not paired or any(identity[3:6])))):
            raise ValueError("The single-wide setting requires paired frames and automatic pacing")
        frames = (row.get("runtime_overrides") or {}).get("TNG_STORAGE_SCATTER_FRAMES")
        if (type(paired) is not bool or frames != ("pair" if paired else None)
                or (paired and (scatter != 16 or identity[1] != "torrentngd"))):
            raise ValueError("Paired frames require an explicit sixteen-block TorrentNG read")
        if scatter is not None and (type(scatter) is not int or scatter not in (0, 2, 4, 8, 16)
                                    or identity[1] != "torrentngd"):
            raise ValueError("Invalid scattered read setting")
        if (row.get("reuse_prefetch") or row.get("demand_prefetch")) and scatter in (0, 2, 4):
            raise ValueError("Reuse and demand prefetch require groups of eight")
        allocator = (row.get("two_arenas", False), row.get("one_arena", False), row.get("vector", False),
                     row.get("verify_chunks", False), row.get("trim_startup", False))
        if (any(type(flag) is not bool for flag in allocator) or all(allocator[:2]) or all(allocator[2:4])
                or (any(allocator) and identity[1] != "torrentngd")):
            raise ValueError("Invalid allocator treatment")
        cache = row.get("peer_cache_mib")
        if cache is not None and (type(cache) is not int or not 0 <= cache <= 64 or identity[1] != "torrentngd"):
            raise ValueError("Invalid peer cache budget")
        tcache = row.get("tcache_count")
        if tcache is not None and (type(tcache) is not int or not 0 <= tcache <= 7 or identity[1] != "torrentngd"):
            raise ValueError("Invalid glibc per-thread cache count")
        text_reclaim = row.get("text_reclaim", False)
        if type(text_reclaim) is not bool or (text_reclaim and identity[1] != "torrentngd"):
            raise ValueError("Invalid executable page reclaim treatment")
        seed_reclaim = row.get("seed_reclaim", False)
        if type(seed_reclaim) is not bool or (seed_reclaim and not text_reclaim):
            raise ValueError("Seed reclaim requires startup text reclaim")
        image_reclaim = row.get("image_reclaim", False)
        if (type(image_reclaim) is not bool or (image_reclaim and (not text_reclaim or seed_reclaim))
                or image_reclaim != ((row.get("runtime_overrides") or {}).get("TNG_DAEMON_TEXT_RECLAIM") == "image")):
            raise ValueError("Invalid image reclaim setting")
        lazy_qbit = row.get("lazy_qbit", False)
        if type(lazy_qbit) is not bool or (lazy_qbit and identity[1] != "torrentngd"):
            raise ValueError("Invalid deferred qBittorrent route setting")
        native_api = row.get("native_api", False)
        if type(native_api) is not bool or (native_api and identity[1] != "torrentngd"):
            raise ValueError("Invalid native API setup setting")
        confirm_slow = row.get("confirm_slow", False)
        if type(confirm_slow) is not bool or (confirm_slow and not row.get("hybrid_nowait")):
            raise ValueError("Slow hit confirmation requires hybrid scatter reads")
        retry_slow = row.get("retry_slow", False)
        if type(retry_slow) is not bool or (retry_slow and not (confirm_slow and row.get("demand_prefetch"))):
            raise ValueError("Slow hit retry requires confirmation and demand prefetch")
        ramp_slow = row.get("ramp_slow", False)
        if (type(ramp_slow) is not bool or
                (ramp_slow and (confirm_slow or not row.get("hybrid_nowait") or not row.get("demand_prefetch")))):
            raise ValueError("Slow hit ramp requires hybrid demand reads without confirmation")
        identity += (scatter, paired, single_wide, *allocator, cache, tcache, lazy_qbit, native_api,
                     confirm_slow, text_reclaim, seed_reclaim, retry_slow, ramp_slow, image_reclaim)
        if not identity[0] or identity != by_client.setdefault(label, identity):
            raise ValueError("Client changed during sweep")
        spec = row["workload"]
        if "request_burst" in spec:
            burst, window_size = spec["request_burst"], spec.get("window")
            if (type(burst) is not int or burst not in (1, 8) or type(window_size) is not int
                    or window_size < burst):
                raise ValueError("Invalid receiver request burst")
        counters = row.get("process")
        if counters is not None:
            validate_counters(counters)
        pages = row.get("pages_before")
        if spec.get("cache"):
            if (spec["cache"] not in ("warm-file-pages", "drop-file-pages")
                    or counters is None or "read_bytes" not in counters
                    or not isinstance(pages, dict) or set(pages) != {"page_size", "total", "resident"}
                    or any(type(v) is not int for v in pages.values())
                    or pages["page_size"] <= 0 or pages["total"] * pages["page_size"] != spec["mib"] * 2**20
                    or not 0 <= pages["resident"] <= pages["total"]
                    or (spec["cache"] == "warm-file-pages" and pages["resident"] != pages["total"])):
                raise ValueError("Incomplete file cache evidence")
        elif pages is not None:
            raise ValueError("Unexpected file cache treatment")
        threads = row.get("threads")
        if threads is not None:
            validate_threads(threads, row["cpu_ns"])
        timings = row.get("request_timings")
        window = validate_transfer_window(row, counters)
        checkpoint = row.get("read_checkpoint_mib", 0)
        measured = row.get("checkpoint_read_bytes")
        if (type(checkpoint) is not int or not 0 <= checkpoint < spec["mib"]
                or (not checkpoint and measured is not None)
                or (checkpoint and (spec["peers"] != 1 or type(measured) is not int
                                     or type(row.get("start_read_bytes")) is not int
                                     or not counters or "read_bytes" not in counters
                                     or not 0 <= row["start_read_bytes"] <= measured
                                     <= row["start_read_bytes"] + counters["read_bytes"]))):
            raise ValueError("Invalid read checkpoint")
        vary = row.get("vary_requests", False)
        request_seed = row.get("request_seed", row["seed"])
        if (type(vary) is not bool or type(request_seed) is not int or (vary and "request_seed" not in row)
                or request_seed != ((row["seed"] + pair - 1) % 2**64 if vary else row["seed"])):
            raise ValueError("Unmatched request order")
        context = (threads is not None, spec, row["fixture_sha256"], row["seed"], row["client_cpus"],
                   (counters["ticks_per_second"], "read_bytes" in counters) if counters is not None else None,
                   checkpoint, window, vary, timings is not None)
        if not row["fixture_sha256"] or context != config.setdefault(case, context):
            raise ValueError("Different fixture or workload in the same case")
        if row["bytes"] != spec["mib"] * 2**20 * spec["peers"]:
            raise ValueError("Wrong verified byte count")
        if type(row.get("cpu_ns")) is not int or row["cpu_ns"] <= 0:
            raise ValueError("Expected positive integer CPU nanoseconds")
        cpu_times[case, pair, label] = row["cpu_ns"]
        metrics = {"cpu_s_gib": row["cpu_s_gib"], "peak_pss_mib": peak_pss_mib(row.get("peak_kib")),
                   "mib_s": row["mib_s"]}
        if timings is not None:
            if (not isinstance(timings, list) or not timings or len(timings) != spec["peers"]
                    or any(not isinstance(t, dict) or type(t.get("blocks")) is not int
                           or t["blocks"] != spec["mib"] * 64
                           or type(t.get("p99_ms")) not in (float, int)
                           or not math.isfinite(t["p99_ms"]) or t["p99_ms"] <= 0 for t in timings)):
                raise ValueError("Invalid per-peer request timings")
            metrics["worst_peer_p99_ms"] = max(t["p99_ms"] for t in timings)
        if any(not math.isfinite(v) or v <= 0 for v in metrics.values()):
            raise ValueError("Invalid rate or resource measurement")
        if not (math.isclose(metrics["cpu_s_gib"] * row["bytes"], row["cpu_ns"] * 1e-9 * 2**30)
                and math.isclose(metrics["mib_s"] * row["payload_s"], row["bytes"] / 2**20)):
            raise ValueError("Derived metrics do not match raw clocks")
        groups[key][label] = row["position"], metrics
    positions = set(range(1, len(labels) + 1))
    order = list(range(1, repeats + 1))
    result = {}
    family = (len(labels) - 1) * (3 * len(cases) + sum(ctx[-1] for ctx in config.values()))
    for case in cases:
        for i in order:
            pair = groups.get((case, i), {})
            if set(pair) != set(labels) or {p for p, _ in pair.values()} != positions:
                raise ValueError(f"Incomplete round or invalid order in case {case}, round {i}")
        metrics = groups[case, 1][candidate][1]
        by_metric = {}
        for metric in metrics:
            series = {label: [groups[case, i][label][1][metric] for i in order] for label in labels}
            contrasts = {}
            for label in labels:
                if label == candidate:
                    continue
                ratios = [a / b for a, b in zip(series[candidate], series[label])]
                contrasts[label] = dict(median_ratio=median(ratios), range=[min(ratios), max(ratios)],
                                        simultaneous_95=interval(ratios, family))
            by_metric[metric] = dict(medians={k: median(v) for k, v in series.items()},
                                     candidate_over=contrasts)
        result[case] = by_metric
    outcomes = {
        case: {
            label: paired_outcomes((groups[case, i][candidate][1], groups[case, i][label][1]) for i in order)
            for label in labels if label != candidate
        } for case in cases
    }
    sensitivity = {
        case: {
            label: cpu_sensitivity((cpu_times[case, i, candidate], cpu_times[case, i, label]) for i in order)
            for label in labels if label != candidate
        } for case in cases
    }
    output = dict(candidate=candidate, rounds=repeats, family=family, cases=result,
                  paired_outcomes=outcomes, cpu_sensitivity=sensitivity)
    if interleaved:
        specs = [config[k][1] for k in cases]
        grouped = len({spec.get("request_burst", 1) for spec in specs}) > 1
        if grouped:
            check_burst_pair(specs)
            key = "burst_comparison"
        elif len({spec.get("mib_per_second") for spec in specs}) > 1:
            check_pacing_pair(specs)
            key = "pacing_comparison"
        else:
            check_limit_pair(specs)
            key = "limit_comparison"
        output[key] = compare_workloads(config, groups, labels, cases, repeats)
    return output


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("file", type=Path)
    parser.add_argument("--candidate", required=True)
    parser.add_argument("--clients", nargs="+", required=True)
    parser.add_argument("--cases", type=int, nargs="+", required=True)
    parser.add_argument("--repeats", type=int, required=True)
    args = parser.parse_args()
    with args.file.open() as source:
        data = report(map(json.loads, source), args.candidate, args.clients, args.repeats, args.cases)
    print(json.dumps(data, indent=2, allow_nan=False))


if __name__ == "__main__":
    main()
