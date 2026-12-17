#!/usr/bin/env python3
"""Compare uninterrupted, simultaneous private seed sessions in interleaved rounds."""
import argparse
import json
import math
from pathlib import Path
from statistics import median

from native_seed_trace import common_service, first_piece
from seed_sweep_report import interval, validate_counters, validate_threads


def live_metrics(row):
    peers = row["peers"]
    if (row["mode"] != "live" or row["ready_together"] is not True or row["join_ms"]
            or row.get("request_lag_ms") or row.get("torrent_limit") or row["changes"]
            or row["cancel_every"] or row["verified"] is not True
            or len(peers) < 2 or row["mib"] <= 0):
        raise ValueError("Require simultaneous verified live sessions with fixed limits")
    spread = row.get("spread_pieces", False)
    if type(spread) is not bool:
        raise ValueError("Invalid layout")
    for index, peer in enumerate(peers):
        expected = first_piece(index, len(peers), row["mib"]) if spread else 0
        if type(peer.get("start_piece", 0)) is not int or peer.get("start_piece", 0) != expected:
            raise ValueError("Receiver used the wrong starting piece")
        counts = peer["quarter_blocks"]
        if (peer["verified"] is not True or peer["blocks"] != row["mib"] * 64
                or any(type(value) is not int or value < 0 for value in counts)
                or sum(counts) != peer["blocks"]
                or any(not math.isfinite(peer[k]) or peer[k] <= 0 for k in ("seconds", "p99_ms"))
                or len(counts) != int(4 * peer["seconds"]) + 1):
            raise ValueError("Invalid peer delivery or clock")
    bins = common_service(peers)
    if not bins or bins != row["common_service"]:
        raise ValueError("Missing or inconsistent shared intervals")
    size = row["mib"] * len(peers)
    cpu = row["session_cpu_ns"]
    if type(cpu) is not int or cpu <= 0 or not math.isclose(
            row["session_cpu_s_gib"], cpu * 1e-9 * 1024 / size):
        raise ValueError("Inconsistent session CPU")
    if row.get("threads") is not None:
        validate_threads(row["threads"], cpu)
    return dict(cpu_s_gib=row["session_cpu_s_gib"], mib_s=size / max(p["seconds"] for p in peers),
                worst_peer_p99_ms=max(p["p99_ms"] for p in peers),
                median_jain=median(b["jain"] or 0 for b in bins),
                intervals=len(bins), gaps=sum(b["idle_peers"] > 0 for b in bins),
                silent_intervals=sum(b["total_blocks"] == 0 for b in bins))


def paired(samples, candidate):
    """Keep complete rounds together even when execution order rotates."""
    metrics = ("cpu_s_gib", "mib_s", "worst_peer_p99_ms")
    if candidate not in samples:
        raise ValueError("Unknown candidate")
    family = len(metrics) * (len(samples) - 1)
    comparisons = {}
    for label, rows in samples.items():
        if label == candidate:
            continue
        table = {}
        for metric in metrics:
            ratios = [a[metric] / b[metric] for a, b in zip(samples[candidate], rows, strict=True)]
            table[metric] = dict(median_ratio=median(ratios), range=[min(ratios), max(ratios)],
                                 below_one=sum(r < 1 for r in ratios),
                                 above_one=sum(r > 1 for r in ratios),
                                 simultaneous_95=interval(ratios, family))
        comparisons[label] = table
    return dict(candidate=candidate, family=family, candidate_over=comparisons)


def report(rows, labels, repeats, candidate=None):
    if (repeats <= 0 or len(set(labels)) != len(labels) or len(labels) < 2
            or len(rows) != repeats * len(labels)):
        raise ValueError("Declare complete rounds and distinct clients")
    identities, samples, context = {}, {label: [] for label in labels}, None
    for start in range(0, len(rows), len(labels)):
        group = rows[start:start + len(labels)]
        if {r["client"] for r in group} != set(labels):
            raise ValueError("Every round must include each client once")
        for row in group:
            label = row["client"]
            identity = tuple(row[k] for k in ("kind", "binary_sha256", "anon", "share", "paced", "fair"))
            turns = tuple(row.get(k, False) for k in ("turn_deadline", "turn_round", "turn_batch", "turn_pulse", "turn_cycle"))
            identity += (row.get("unpaced", False), row.get("wide", False),
                         row.get("resident", False), row.get("recent", False), row.get("seed_slots", False),
                         row.get("next_turn", False), row.get("drain", False), row.get("retained", False),
                         row.get("scatter_nowait", False), row.get("hybrid_nowait", False),
                         row.get("miss_prefetch", False), row.get("refill_wait", False),
                         row.get("overlap_refill", False), *turns, row.get("window_progress", False),
                         row.get("gather_refill", False), row.get("credit_refill", False))
            handoff = row.get("handoff")
            if handoff is not None and (handoff not in ("queue", "wake", "both") or identity[0] != "torrentngd"):
                raise ValueError("Invalid peer handoff mode")
            scatter = row.get("scatter")
            if scatter is not None and (identity[0] != "torrentngd" or type(scatter) is not int
                                        or scatter not in (0, 2, 4, 8, 16)):
                raise ValueError("Invalid trace scatter limit")
            threshold = row.get("rcvlowat")
            if threshold is not None and (type(threshold) is not int or threshold not in (4, 8, 16)
                                          or identity[0] != "torrentngd" or any(identity[4:8])
                                          or row.get("refill_wait", False)):
                raise ValueError("Invalid TCP receive threshold")
            if row.get("credit_refill", False) and (threshold is None or row.get("overlap_refill", False)
                                                    or row.get("gather_refill", False)):
                raise ValueError("Credit refill requires an exclusive receive threshold")
            if row.get("gather_refill", False) and (threshold is None or row.get("overlap_refill", False)):
                raise ValueError("Gather requires an exclusive receive threshold")
            treatment = (*identity, handoff, scatter, threshold)
            if (not identity[1] or treatment != identities.setdefault(label, treatment)
                    or any(type(flag) is not bool for flag in identity[2:]) or sum(identity[4:8]) > 1
                    or sum((identity[8], identity[9], row.get("retained", False),
                            row.get("scatter_nowait", False), row.get("hybrid_nowait", False))) > 1
                    or (row.get("refill_wait", False) and any(identity[4:8]))
                    or (row.get("overlap_refill", False) and (row.get("refill_wait", False) or any(identity[4:8])))
                    or sum(turns) > 1 or (any(turns) and not row.get("next_turn", False))
                    or (row.get("next_turn", False) and any(identity[4:8]))
                    or (row.get("seed_slots", False) and any(identity[4:7]))
                    or row["kind"] not in ("rtorrent", "torrentngd")
                    or (row["kind"] == "rtorrent" and any(identity[2:]))):
                raise ValueError("Invalid or changing client treatment")
            counters = row.get("process")
            if counters is not None:
                validate_counters(counters)
            case = (row["fixture_sha256"], row["mib"], len(row["peers"]), row["limit"],
                    row["client_cpus"], row.get("threads") is not None, row.get("pages") is not None,
                    row.get("spread_pieces", False), (counters["ticks_per_second"], "read_bytes" in counters) if counters is not None else None)
            if not case[0] or (context is not None and case != context):
                raise ValueError("Transfer workload, CPU placement or instrumentation changed")
            context = case
            samples[label].append(live_metrics(row))
    result = {}
    for label, series in samples.items():
        result[label] = {k: (sum if k in ("intervals", "gaps", "silent_intervals") else median)(r[k] for r in series)
                         for k in series[0]}
    output = dict(rounds=repeats, clients=result)
    if candidate is not None:
        output.update(paired(samples, candidate))
    return output


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", type=Path)
    parser.add_argument("--clients", nargs="+", required=True)
    parser.add_argument("--repeats", type=int, required=True)
    parser.add_argument("--candidate", help="Report paired CPU, throughput and latency ratios for this client")
    args = parser.parse_args()
    with args.input.open() as source:
        print(json.dumps(report(list(map(json.loads, source)), args.clients, args.repeats, args.candidate),
                         indent=2, allow_nan=False))
