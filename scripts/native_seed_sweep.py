#!/usr/bin/env python3
"""Run paired private seed workloads with payload-only process clocks on Linux.

Use an output path outside the source tree. Every successful client invocation
appends one independently verifiable row. An incomplete round stays incomplete.
"""
import argparse
import json
import os
from pathlib import Path
import re
import random
import subprocess
import tempfile
import threading
import time

import native_seed_cpu_ram_probe as seed
from seed_efficiency_tools import balanced_orders
from seed_sweep_report import check_burst_pair, check_limit_pair, check_pacing_pair

MIB = 1 << 20


def memory(pid):
    raw = Path(f"/proc/{pid}/smaps_rollup").read_text()
    return {key: int(value) for key, value in re.findall(
        r"^(Pss|Pss_File|Rss|Anonymous):\s+(\d+)", raw, re.M)}


def process_counters(pid):
    """Linux process totals, including all threads and descriptors."""
    path = Path(f"/proc/{pid}")
    # The parenthesized process name can contain whitespace and ')'.
    fields = (path / "stat").read_text().rsplit(")", 1)[1].split()
    io = dict(line.split(": ", 1) for line in (path / "io").read_text().splitlines())
    return dict(user_ticks=int(fields[11]), system_ticks=int(fields[12]),
                syscr=int(io["syscr"]), syscw=int(io["syscw"]),
                read_bytes=int(io["read_bytes"]), write_bytes=int(io["write_bytes"]),
                minor_faults=int(fields[7]), major_faults=int(fields[9]))


def process_delta(before, after):
    if before.keys() != after.keys() or any(after[k] < v for k, v in before.items()):
        raise ValueError("Inconsistent process samples")
    return {k: after[k] - v for k, v in before.items()}


def device_counters(device, records):
    """Cumulative Linux diskstats for the fixture filesystem, including other users."""
    for line in records:
        fields = line.split()
        if len(fields) >= 14 and tuple(map(int, fields[:2])) == device:
            return dict(read_ios=int(fields[3]), read_bytes=int(fields[5]) * 512,
                        read_ms=int(fields[6]), write_ios=int(fields[7]),
                        write_bytes=int(fields[9]) * 512, busy_ms=int(fields[12]),
                        weighted_ms=int(fields[13]))
    raise ValueError("Fixture filesystem has no matching block device in /proc/diskstats")


def device_sample(path):
    number = path.stat().st_dev
    with Path("/proc/diskstats").open() as rows:
        return device_counters((os.major(number), os.minor(number)), rows)


def steal_counters(cpus, records):
    """Linux guest steal ticks per CPU on the daemon's effective affinity."""
    found = {}
    for row in records:
        fields = row.split()
        if not fields or not re.fullmatch(r"cpu[0-9]+", fields[0]):
            continue
        cpu = int(fields[0][3:])
        if cpu not in cpus:
            continue
        if cpu in found or len(fields) < 9 or not fields[8].isdecimal():
            raise ValueError("Invalid steal counter in /proc/stat")
        found[cpu] = int(fields[8])
    if not cpus or found.keys() != set(cpus):
        raise ValueError("Missing daemon CPU in /proc/stat")
    return found


def steal_sample(pid):
    with Path("/proc/stat").open() as records:
        values = steal_counters(os.sched_getaffinity(pid), records)
    return time.monotonic_ns(), values


def steal_delta(before, after):
    start, left = before
    end, right = after
    if end <= start or not left:
        raise ValueError("Invalid CPU steal interval")
    ticks = process_delta(left, right)
    return dict(elapsed_ns=end - start, ticks_per_second=os.sysconf("SC_CLK_TCK"),
                ticks_by_cpu=ticks)


def thread_class(name):
    # Do not persist arbitrary thread names or task IDs.
    if name.startswith("tng-disk-"):
        return "disk"
    if name.startswith("rt-storage-"):
        return "storage"
    if name in ("tokio-rt-worker", "rtorrent-main", "rtorrent-net", "rtorrent-disk"):
        return name
    return "other"


def thread_sample(pid):
    """Linux task counters at one payload boundary. Identities stay in memory."""
    start = time.monotonic_ns()
    tasks = {}
    skipped = 0
    for task in Path(f"/proc/{pid}/task").iterdir():
        try:
            stat = (task / "stat").read_text()
            name, fields = stat.rsplit(")", 1)
            # starttime is field 22, fields[0] is the state (field 3).
            identity = (task.name, int(fields.split()[19]), thread_class(name.split("(", 1)[1]))
            cpu, queued, _ = map(int, (task / "schedstat").read_text().split())
            switches = dict(re.findall(
                r"^(voluntary|nonvoluntary)_ctxt_switches:\s+(\d+)", (task / "status").read_text(), re.M))
            tasks[identity] = dict(cpu_ns=cpu, runqueue_ns=queued,
                                   voluntary=int(switches["voluntary"]),
                                   involuntary=int(switches["nonvoluntary"]))
        except (FileNotFoundError, ProcessLookupError):
            if task.exists():
                raise
            skipped += 1
    return tasks, skipped, time.monotonic_ns() - start


def thread_delta(before, after, cpu_ns):
    left, gone, start_cost = before
    right, new, end_cost = after
    common = left.keys() & right.keys()
    if not common:
        raise ValueError("No stable threads for payload measurements")
    groups = {}
    for identity in common:
        delta = process_delta(left[identity], right[identity])
        totals = groups.setdefault(identity[2], {"count": 0})
        totals["count"] += 1
        for key, value in delta.items():
            totals[key] = totals.get(key, 0) + value
    # Threads can start or exit and procfs snapshots are not atomic. Keep a
    # signed difference. The process clock remains the comparison metric.
    return dict(groups=groups, unmatched=len(left.keys() ^ right.keys()) + gone + new,
                sample_ns=start_cost + end_cost,
                residual_ns=cpu_ns - sum(group["cpu_ns"] for group in groups.values()))


def counters(path):
    return {key: int(value) for key, value in re.findall(
        r"^torrentng_storage_((?:backend|prepared|read_|peer_read|page_cache_advise_)[a-z0-9_]*_total)\s+(\d+)$",
        path.read_text(), re.M)}


def storage_delta(item):
    """Fetch after stopping the process clock. Counters must be cumulative."""
    directory = Path(item["diagnostics_dir"])
    report = seed.collect_diagnostics(item["api_port"], item["proc_pid"], directory, "after-transfer")
    if report["metrics_freshness"]["status"] != "fresh":
        raise RuntimeError("Storage counters did not refresh")
    before = counters(directory / "after-seed-recheck.metrics.prom")
    after = counters(directory / "after-transfer.metrics.prom")
    jobs = {key: after[key] - before[key] for key in sorted(before.keys() & after.keys())}
    if any(value < 0 for value in jobs.values()):
        raise ValueError("Storage counters went backwards")
    return jobs


def storage_gauges(path):
    """Values at the post-transfer metrics refresh, independent of peak PSS."""
    text = path.read_text()
    gauges = {key: int(value) for key, value in re.findall(
        r"^torrentng_storage_(frame_bytes_(?:in_use|retained|cap)|"
        r"peer_read_cache_(?:bytes|entries|global_backing_bytes|global_budget_bytes)) +([0-9]+)$",
        text, re.M)}
    for size, state, value in re.findall(
            r'^torrentng_storage_frame_class_bytes\{size="([0-9]+)",state="(active|idle|active_peak|idle_peak)"\} +([0-9]+)$',
            text, re.M):
        key = f"frame_{size}_{state}"
        if key in gauges:
            raise ValueError("Duplicate frame class gauge")
        gauges[key] = int(value)
    return gauges


def cache_limits(options, clients):
    allowed = {name for name, kind, _ in clients if kind == "torrentngd"}
    result = {}
    for option in options:
        name, sep, value = option.partition("=")
        if not sep or name not in allowed or name in result or not re.fullmatch(r"[0-9]{1,2}", value):
            raise ValueError("Use --peer-cache-mib LABEL=MiB once per named TorrentNG client")
        seed.peer_cache_line(int(value))
        result[name] = int(value)
    return result


def receive_thresholds(options, clients):
    labels = {label for label, kind, _ in clients if kind == "torrentngd"}
    result = {}
    for option in options:
        label, sep, count = option.partition("=")
        if not sep or label not in labels or label in result or count not in ("4", "8", "16"):
            raise ValueError("Use --rcvlowat LABEL=4, LABEL=8 or LABEL=16 once per named TorrentNG client")
        result[label] = int(count)
    return result


def tcache_counts(options, clients):
    """Only a numeric glibc free-list count may enter the child environment."""
    allowed = {name for name, kind, _ in clients if kind == "torrentngd"}
    counts = {}
    for option in options:
        label, sep, number = option.partition("=")
        if not sep or label not in allowed or label in counts or not re.fullmatch("[0-7]", number):
            raise ValueError("Use --tcache-count LABEL=0..7 once per named TorrentNG client")
        counts[label] = int(number)
    return counts


def scatter_limits(options, clients):
    """Keep omitted (compiled default) distinct from an explicit disable."""
    allowed = {name for name, kind, _ in clients if kind == "torrentngd"}
    result = {}
    for option in options:
        name, sep, value = option.partition("=")
        if not sep or name not in allowed or name in result or value not in ("0", "2", "4", "8", "16"):
            raise ValueError("Use --scatter LABEL=0|2|4|8|16 once per named TorrentNG client")
        result[name] = int(value)
    return result


def prepare_pages(path, policy):
    """Check Linux cache residency on this client's private file before timing."""
    import ctypes
    import mmap
    with path.open("rb") as payload:
        if policy == "drop-file-pages":
            os.fsync(payload.fileno())
            os.posix_fadvise(payload.fileno(), 0, 0, os.POSIX_FADV_DONTNEED)
        elif policy == "warm-file-pages":
            while payload.read(MIB):
                pass
        elif policy != "observe-file-pages":
            raise ValueError("Unknown file cache policy")
        # A private mapping permits from_buffer without dirtying the file.
        # Do not touch or retain the mapping across a measurement.
        with mmap.mmap(payload.fileno(), 0, access=mmap.ACCESS_COPY) as view:
            size = len(view)
            count = (size + mmap.PAGESIZE - 1) // mmap.PAGESIZE
            status = (ctypes.c_ubyte * count)()
            check = ctypes.CDLL(None, use_errno=True).mincore
            check.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.POINTER(ctypes.c_ubyte)]
            check.restype = ctypes.c_int
            if check(ctypes.addressof(ctypes.c_char.from_buffer(view)), size, status):
                error = ctypes.get_errno()
                raise OSError(error, os.strerror(error))
            present = sum(item & 1 for item in status)
            if policy == "warm-file-pages" and present != count:
                raise RuntimeError("The entire payload must be resident for a warm trial")
            return dict(page_size=mmap.PAGESIZE, total=count, resident=present)


def handoff_modes(entries, clients):
    available = {label for label, kind, _ in clients if kind == "torrentngd"}
    modes = {}
    for entry in entries:
        label, _, mode = entry.partition("=")
        if label in modes or label not in available or mode not in ("queue", "wake", "both"):
            raise ValueError("Use --handoff LABEL=queue|wake|both once per TorrentNG client")
        modes[label] = mode
    return modes


def owner_admissions(lines, enabled, peers, upload_limit):
    """The sweep connects complete v1 TCP seeds. Check real placement in diagnostic runs."""
    observed = sum("admitted capped TCP seed peer" in line for line in lines)
    expected = min(16, peers) if enabled and upload_limit > 0 else 0
    if observed != expected:
        raise ValueError(f"Expected {expected} shared seed admissions, observed {observed}")
    return observed


def upload_events(lines, name):
    target = "torrentng::upload_" + ("drain" if name in ("wake", "work") else name)
    message = "upload_" + name + "_summary"
    for line in lines:
        if message not in line:
            continue
        clean = re.sub(r"\x1b\[[0-9;]*m", "", line)
        if clean.lstrip().startswith("{"):
            event = json.loads(clean)
            if event.get("target") != target:
                continue
            values = event["fields"]
            if values.get("message") != message:
                continue
        else:
            if target not in clean:
                continue
            values = {k: int(v) for k, v in re.findall(r"\b(\w+)\s*[=:]\s*(\d+)\b", clean)}
        yield values


def handoff_totals(lines, peers, mode):
    fields = ("offered", "possible", "pairs", "signals", "forwarded")
    totals = dict.fromkeys(fields, 0)
    count = 0
    for values in upload_events(lines, "handoff"):
        if (any(type(values.get(k)) is not int or values[k] < 0 for k in fields)
                or values["pairs"] > values["possible"]
                or values["possible"] * 2 > values["offered"]
                or values["forwarded"] > values["signals"]
                or values["signals"] > values["offered"]
                or (mode not in ("wake", "both") and values["signals"])
                or (mode not in ("queue", "both") and values["pairs"])):
            raise ValueError("Invalid peer handoff counters")
        count += 1
        for key in fields:
            totals[key] += values[key]
    if count != peers:
        raise ValueError("Expected one handoff summary per receiver")
    return totals


SCATTER_STAGES = ("lease_ns", "frame_ns", "read_ns", "identity_ns", "finish_ns")


def scatter_stage_costs(row, buckets):
    """Partition one attempted group's CPU by width and the last stage reached."""
    depth = row.get("stages")
    if (type(depth) is not int or not 0 <= depth <= len(SCATTER_STAGES)
            or bool(depth) != bool(row["elapsed_ns"])
            or (depth == len(SCATTER_STAGES)) != bool(row["hit"])
            or (not row["admitted"] and depth > 1)
            or any(type(row.get(k)) is not int or row[k] < 0 for k in SCATTER_STAGES)
            or any(row[k] for k in SCATTER_STAGES[depth:])
            or sum(row[k] for k in SCATTER_STAGES) != row["cpu_ns"]):
        raise ValueError("Inconsistent scatter stage costs")
    if not depth:
        return
    outcome = "denied" if not row["admitted"] else "hit" if row["hit"] else "miss"
    key = (row["blocks"], outcome, depth)
    if key not in buckets:
        buckets[key] = dict(blocks=row["blocks"], outcome=outcome, stages=depth,
                            attempts=0, slow=0, cpu_ns=0, slow_cpu_ns=0,
                            **dict.fromkeys(SCATTER_STAGES, 0),
                            **dict.fromkeys(("slow_" + k for k in SCATTER_STAGES), 0))
    costs = buckets[key]
    costs["attempts"] += 1
    slow = row["elapsed_ns"] >= 1_000_000
    costs["slow"] += slow
    for field in ("cpu_ns", *SCATTER_STAGES):
        costs[field] += row[field]
        if slow:
            costs["slow_" + field] += row[field]


def scatter_totals(lines, frames):
    """Synchronous Linux scatter attempts, including misses and budget skips."""
    fields = ("blocks", "sequence", "ordinary", "admitted", "hit", "clock_errors",
              "elapsed_ns", "cpu_ns", "voluntary", "involuntary")
    totals = dict.fromkeys(("groups", "blocks", "skipped", "attempts", "retry", "denied",
                            "hits", "hit_blocks", "misses", "miss_blocks", "elapsed_ns", "cpu_ns",
                            "voluntary", "involuntary", "slow_hits", "slow_cpu_ge_1ms",
                            "slow_switched", "slow_preempted", "slow_elapsed_ns", "slow_cpu_ns",
                            "slow_misses", "max_elapsed_ns", "max_cpu_ns"), 0)
    seen = {}
    staged = None
    buckets = {}
    for row in upload_events(lines, "scatter"):
        if (any(type(row.get(k)) is not int or row[k] < 0 for k in fields)
                or row["clock_errors"] or not 2 <= row["blocks"] <= 16
                or not row["sequence"] or row["sequence"] in seen
                or not row["hit"] <= row["admitted"] <= 1
                or not row["ordinary"] <= row["admitted"]
                or not row["elapsed_ns"] and any(row[k] for k in
                                                ("admitted", "cpu_ns", "voluntary", "involuntary"))):
            raise ValueError("Inconsistent scatter sample")
        # Older diagnostic binaries emit no stages. A partial or mixed
        # recording would put the stage and whole-probe totals out of sync.
        present = "stages" in row or any(k in row for k in SCATTER_STAGES)
        if staged is not None and staged != present:
            raise ValueError("Mixed scatter log versions")
        staged = present
        if staged:
            scatter_stage_costs(row, buckets)
        # A skipped or denied group never observed the cache. A real miss
        # or fast completion breaks a run of slow hits. Order by the emitted
        # sequence because the logging threads may flush out of order.
        seen[row["sequence"]] = (row["elapsed_ns"] if row["hit"] else 0) if row["admitted"] else None
        totals["groups"] += 1
        totals["blocks"] += row["blocks"]
        if totals["blocks"] > frames:
            raise ValueError("More scatter blocks than payload frames")
        if not row["elapsed_ns"]:
            totals["skipped"] += 1
            continue
        totals["attempts"] += 1
        totals["retry"] += 1 - row["ordinary"]
        for k in ("elapsed_ns", "cpu_ns", "voluntary", "involuntary"):
            totals[k] += row[k]
        for k in ("elapsed_ns", "cpu_ns"):
            totals["max_" + k] = max(totals["max_" + k], row[k])
        slow = row["elapsed_ns"] >= 1_000_000
        if not row["admitted"]:
            totals["denied"] += 1
        elif not row["hit"]:
            totals["misses"] += 1
            totals["miss_blocks"] += row["blocks"]
            totals["slow_misses"] += slow
        else:
            totals["hits"] += 1
            totals["hit_blocks"] += row["blocks"]
            if slow:
                totals["slow_hits"] += 1
                totals["slow_cpu_ge_1ms"] += row["cpu_ns"] >= 1_000_000
                totals["slow_switched"] += bool(row["voluntary"] or row["involuntary"])
                totals["slow_preempted"] += bool(row["involuntary"])
                totals["slow_elapsed_ns"] += row["elapsed_ns"]
                totals["slow_cpu_ns"] += row["cpu_ns"]
    if not seen or max(seen) != len(seen) or not totals["attempts"]:
        raise ValueError("Expected consecutive Linux scatter samples from a seed-diagnostics build")
    previous_slow = False
    totals["repeat_moderate_hits"] = 0
    for sequence in range(1, len(seen) + 1):
        elapsed = seen[sequence]
        if elapsed is None:
            continue
        if previous_slow and 1_000_000 <= elapsed < 4_000_000:
            totals["repeat_moderate_hits"] += 1
        previous_slow = elapsed >= 1_000_000
    if staged:
        totals["stage_costs"] = [buckets[key] for key in sorted(buckets)]
    return totals


CREDIT_DETAIL = ("grant_first_ns", "grant_retry_ns")
READ_DETAIL = ("validate_ns", "reserve_ns", "scatter_admission_ns", "scatter_prepare_ns",
               "scatter_probe_ns", "scatter_backend_ns")
WORK_DETAIL = CREDIT_DETAIL + READ_DETAIL + (
    "grant_first_calls", "grant_retry_calls", "scatter_jobs", "scatter_backend_polls")


WORK_TURNS = ("select_ns", "select_polls", "collect_ns", "settle_ns", "paced_turns",
              "direct_full", "direct_partial", "direct_blocked")
WORK_PENDING = ("pending_credit", "pending_storage", "pending_both", "pending_write",
                "pending_select", "pending_other")
WORK_FLOW = WORK_PENDING + ("polls_finished", "polls_empty", "polls_single", "polls_multiple", "sent_groups")
WORK_SCATTER = ("scatter_decision_ns", "scatter_decisions", "scatter_ready_ns", "scatter_ready_calls",
                "scatter_worker_ns", "scatter_worker_calls")


def work_totals(lines, peers, wakes=None):
    """Per-poll CPU, including instrumentation, never wall time spent waiting."""
    stages = ("receive", "intake", "plan", "credit", "storage", "write")
    fields = ("clock_errors", "driver_polls", "driver_ns", "intake_calls", "plan_calls",
              "credit_polls", "storage_polls", "write_polls", "notifications")
    fields += tuple(stage + "_ns" for stage in stages)
    totals = dict.fromkeys(fields, 0)
    count = 0
    detailed = worker = turns = flow = None
    for row in upload_events(lines, "work"):
        has_detail = any(k in row for k in WORK_DETAIL)
        has_worker = any(k in row for k in WORK_SCATTER)
        has_turns = any(k in row for k in WORK_TURNS)
        has_flow = any(k in row for k in WORK_FLOW)
        if detailed is None:
            detailed, worker, turns, flow = has_detail, has_worker, has_turns, has_flow
            if flow:
                fields += WORK_FLOW
                totals.update(dict.fromkeys(WORK_FLOW, 0))
            if turns:
                fields += WORK_TURNS
                totals.update(dict.fromkeys(WORK_TURNS, 0))
            if worker:
                fields += WORK_SCATTER
                totals.update(dict.fromkeys(WORK_SCATTER, 0))
            if detailed:
                fields += WORK_DETAIL
                totals.update(dict.fromkeys(WORK_DETAIL, 0))
        if ((has_detail, has_worker, has_turns) != (detailed, worker, turns)
                or (worker and not detailed) or (turns and not worker)
                or flow != has_flow or (flow and not turns)):
            raise ValueError("Mixed upload CPU summary versions")
        if (any(type(row.get(k)) is not int or row[k] < 0 for k in fields)
                or row["clock_errors"] or not row["driver_ns"]
                or not all(row[k] for k in ("driver_polls", "intake_calls", "plan_calls",
                                            "credit_polls", "storage_polls", "write_polls"))
                or sum(row[stage + "_ns"] for stage in stages) > row["driver_ns"]):
            raise ValueError("Inconsistent upload CPU counters")
        if detailed:
            if (sum(row[k] for k in CREDIT_DETAIL) > row["credit_ns"]
                    or sum(row[k] for k in READ_DETAIL) > row["storage_ns"]
                    or not row["grant_first_calls"]
                    or row["scatter_jobs"] > row["grant_first_calls"]
                    or (not row["grant_retry_calls"] and row["grant_retry_ns"])
                    or (not row["scatter_backend_polls"] and row["scatter_backend_ns"])
                    or (not row["scatter_jobs"] and (row["scatter_prepare_ns"]
                                                    or row["scatter_probe_ns"]
                                                    or row["scatter_backend_polls"]))):
                raise ValueError("Inconsistent nested upload CPU counters")
        # Select includes receive and the polled read. A drain can poll
        # another read inside collect. Never bill either read twice.
        if turns:
            polls = row["select_ns"] + row["collect_ns"]
            if (not row["select_polls"] or row["paced_turns"] > row["select_polls"]
                    or row["direct_full"] + row["direct_partial"] + row["direct_blocked"] > row["write_polls"]
                    or polls < row["receive_ns"] + row["credit_ns"] + row["storage_ns"]
                    or polls + row["intake_ns"] + row["plan_ns"] + row["write_ns"] + row["settle_ns"] > row["driver_ns"]):
                raise ValueError("Inconsistent peer turn counters")
        if flow:
            # An aborted driver need not reach Ready. Each outer poll has one
            # result, even when several internal read slots returned Pending.
            if (row["polls_finished"] > 1
                    or row["polls_finished"] + sum(row[k] for k in WORK_PENDING) != row["driver_polls"]
                    or row["polls_empty"] + row["polls_single"] + row["polls_multiple"] != row["driver_polls"]
                    or row["sent_groups"] < row["polls_single"] + 2 * row["polls_multiple"]
                    or (not row["polls_multiple"] and row["sent_groups"] != row["polls_single"])
                    or row["sent_groups"] + row["pending_write"] > row["write_polls"]
                    or row["pending_credit"] + row["pending_both"] > row["credit_polls"]
                    or row["pending_storage"] + row["pending_both"] > row["storage_polls"]
                    or sum(row[k] for k in ("pending_credit", "pending_storage", "pending_both",
                                            "pending_select")) > row["select_polls"]):
                raise ValueError("Inconsistent peer driver yield counters")
        # The worker runs outside the caller and can outlive cancellation.
        # Its CPU is independent of driver time and of the final poll.
        if worker and (row["scatter_decision_ns"] > row["scatter_probe_ns"]
                       or row["scatter_ready_ns"] > row["scatter_backend_ns"]
                       or row["scatter_ready_calls"] > row["scatter_backend_polls"]
                       or max(row["scatter_decisions"], row["scatter_ready_calls"],
                              row["scatter_worker_calls"]) > row["scatter_jobs"]
                       or (not row["scatter_decisions"] and row["scatter_decision_ns"])
                       or (not row["scatter_ready_calls"] and row["scatter_ready_ns"])
                       or (not row["scatter_worker_calls"] and row["scatter_worker_ns"])):
            raise ValueError("Inconsistent scatter CPU counters")
        for k in fields:
            totals[k] += row[k]
        count += 1
    if not count or count != peers:
        raise ValueError("Expected one CPU summary per peer from a Linux seed-diagnostics build")
    if detailed and wakes is not None:
        if (totals["grant_first_calls"] != wakes["grant_requests"]
                or totals["grant_retry_calls"] != wakes["grant_retries"]):
            raise ValueError("Grant counters disagree with wake summaries")
    return totals


def wake_totals(lines, peers):
    """Keep wake diagnostics separate from payload timings and free-form logs."""
    fields = ("receive_wakes", "receive_polls", "grant_requests", "grant_waits", "grant_retries",
              "grant_deadlines", "grant_signals", "lowat_armed", "lowat_ready", "lowat_expired",
              "lowat_interrupted", "lowat_unsupported")
    totals = dict.fromkeys(fields, 0)
    count = 0
    queues = ("lowat_empty", "lowat_requests", "lowat_full", "lowat_other",
              "lowat_extended", "lowat_reexpired")
    for v in upload_events(lines, "wake"):
        # Earlier daemons omit this field. Do not imply a measured zero.
        if "grant_followers" in v:
            if not count:
                totals["grant_followers"] = 0
            if ("grant_followers" not in totals or type(v["grant_followers"]) is not int
                    or type(v.get("grant_requests")) is not int
                    or not 0 <= v["grant_followers"] <= 2 * v["grant_requests"]):
                raise ValueError("Inconsistent batched upload grant counters")
            totals["grant_followers"] += v["grant_followers"]
        elif "grant_followers" in totals:
            raise ValueError("Missing batched upload grant counters")
        if (any(type(v.get(k)) is not int or v[k] < 0 for k in fields)
                or not 0 < v["grant_requests"] or not v["receive_polls"]
                or v["grant_requests"] < v["grant_waits"]
                or v["grant_retries"] > v["grant_waits"] + v["grant_deadlines"] + v["grant_signals"]
                or v["grant_retries"] < v["grant_deadlines"] + v["grant_signals"]
                or v["lowat_unsupported"] > 1
                or v["lowat_armed"] != v["lowat_ready"] + v["lowat_expired"] + v["lowat_interrupted"]):
            raise ValueError("Inconsistent upload wake counters")
        # Old builds have no socket snapshot fields. Reject mixed schemas.
        if any(k in v for k in queues):
            if not count:
                totals.update(dict.fromkeys(queues, 0))
            if (queues[0] not in totals or any(type(v.get(k)) is not int or v[k] < 0 for k in queues)
                    or v["lowat_extended"] > v["lowat_empty"] + v["lowat_requests"]
                    or v["lowat_reexpired"] > min(v["lowat_expired"], v["lowat_extended"])
                    or sum(v[k] for k in queues[:4]) > v["lowat_armed"]
                    or sum(v[k] for k in queues[:4]) + v["lowat_reexpired"]
                    != v["lowat_expired"] + v["lowat_extended"]):
                raise ValueError("Inconsistent upload refill snapshots")
            for k in queues:
                totals[k] += v[k]
        elif queues[0] in totals:
            raise ValueError("Missing upload refill snapshots")
        for k in fields:
            totals[k] += v[k]
        count += 1
    if count != peers:
        raise ValueError("Expected one upload wake summary per receiver")
    return totals


def drain_totals(lines, peers, size):
    """Discard all free-form logs and identifiers. Require complete per-receiver totals."""
    fields = ("turns", "probes", "pending", "deferred", "paired", "control", "writes", "frames", "payload")
    totals = dict.fromkeys(fields, 0)
    count = 0
    extra = ("request_runs", "request_singles", "requests", "refill_waits")
    for values in upload_events(lines, "drain"):
        if any(k in values for k in extra):
            if (any(type(values.get(k)) is not int or values[k] < 0 for k in extra)
                    or not 0 < values["request_runs"] <= values["requests"]
                    or values["request_singles"] > values["request_runs"]
                    or values["request_runs"] * 2 - values["request_singles"] > values["requests"]
                    or type(values.get("turns")) is not int or values["refill_waits"] > values["turns"]):
                raise ValueError("Inconsistent request counters")
            if not count:
                fields += extra
                totals.update(dict.fromkeys(extra, 0))
            elif "refill_waits" not in fields:
                raise ValueError("Inconsistent request summaries")
        if (any(type(values.get(k)) is not int or values[k] < 0 for k in fields)
                or values["payload"] != size or values["frames"] * seed.BLOCK != size
                or values["probes"] != values["pending"] + values["deferred"] + values["paired"]
                or values["probes"] + values["control"] > values["turns"]
                or not values["writes"] or not values["turns"]):
            raise ValueError("Incomplete upload drain counters")
        for k in fields:
            totals[k] += values[k]
        count += 1
    if count != peers:
        raise ValueError("Expected one upload drain summary per receiver")
    return totals


def check_paired_peaks(gauges):
    if (gauges.get("frame_131072_active_peak", 0) < 262144
            or gauges.get("frame_262144_active_peak") != 0):
        raise RuntimeError(f"Expected two or more active 128 KiB frames and no 256 KiB frames, got {gauges}")


def measure(args, client, case, folder, fixture, torrent, ih, digest, request_seed):
    label, kind, binary = client
    size = case["mib"] * MIB
    peers = case["peers"]
    rate = case["mib_per_second"] * MIB
    env = {"TNG_STORAGE_SHARE_PEER_READS": "1"} if label in args.share else {}
    handoff = args.handoff.get(label)
    if handoff:
        env["TNG_UPLOAD_HANDOFF"] = handoff
    if label in args.rcvlowat:
        env["TNG_UPLOAD_RCVLOWAT"] = str(args.rcvlowat[label])
    if label in args.refill_wait:
        env["TNG_UPLOAD_REFILL_WAIT"] = "1"
    if label in args.window_progress:
        env["TNG_UPLOAD_PROGRESS"] = "window"
    if label in args.credit_refill:
        env["TNG_UPLOAD_REFILL_WAIT"] = "credit"
    if label in args.gather_refill:
        env["TNG_UPLOAD_REFILL_WAIT"] = "gather"
    if label in args.overlap_refill:
        env["TNG_UPLOAD_REFILL_WAIT"] = "overlap"
    if label in args.prefetch:
        env["TNG_STORAGE_SCATTER_PREFETCH"] = "1"
    elif label in args.adaptive_prefetch:
        env["TNG_STORAGE_SCATTER_PREFETCH"] = "adaptive"
    elif label in args.miss_prefetch:
        env["TNG_STORAGE_SCATTER_PREFETCH"] = "miss"
    elif label in args.cluster_prefetch:
        env["TNG_STORAGE_SCATTER_PREFETCH"] = "cluster"
    elif label in args.merge_prefetch:
        env["TNG_STORAGE_SCATTER_PREFETCH"] = "merge"
    elif label in args.demand_prefetch:
        env["TNG_STORAGE_SCATTER_PREFETCH"] = "demand"
    elif label in args.reuse_prefetch:
        env["TNG_STORAGE_SCATTER_PREFETCH"] = "reuse"
    elif label in args.window_prefetch:
        env["TNG_STORAGE_SCATTER_PREFETCH"] = "window"
    elif label in args.feedback_prefetch:
        env["TNG_STORAGE_SCATTER_PREFETCH"] = "feedback"
    elif label in args.extent_prefetch:
        env["TNG_STORAGE_SCATTER_PREFETCH"] = "extent"
    if label in args.drain:
        env["TNG_UPLOAD_DRAIN"] = "1"
    if label in args.retained:
        env["TNG_STORAGE_PEER_READ_NOWAIT"] = "retained"
    if (args.drain_stats or args.handoff_stats) and kind == "torrentngd":
        env["RUST_LOG"] = "warn,torrentng::upload_drain=debug"
        if args.peer_owner:
            env["RUST_LOG"] += ",torrentng::peer_owner=debug"
        if args.scatter_stats:
            env["RUST_LOG"] += ",torrentng::upload_scatter=debug"
        if args.handoff_stats:
            env["RUST_LOG"] += ",torrentng::upload_handoff=debug"
    if label in args.vector:
        env["TNG_STORAGE_ANON_LARGE_FRAMES"] = "0"
    if label in args.verify_chunks:
        env["TNG_STORAGE_ANON_LARGE_FRAMES"] = "auto"
    if label in args.two_arenas:
        env["MALLOC_ARENA_MAX"] = "2"
    if label in args.one_arena:
        env["MALLOC_ARENA_MAX"] = "1"
    if label in args.tcache_count:
        env["GLIBC_TUNABLES"] = f"glibc.malloc.tcache_count={args.tcache_count[label]}"
    if label in args.lazy_qbit:
        env["TNG_DAEMON_LAZY_QBIT"] = "1"
    if label in args.text_reclaim:
        env["TNG_DAEMON_TEXT_RECLAIM"] = ("image" if label in args.image_reclaim else
                                         "seed" if label in args.seed_reclaim else "1")
    if label in args.trim_startup:
        env["TNG_DAEMON_TRIM_STARTUP"] = "1"
    if label in args.single_wide:
        env["TNG_UPLOAD_WIDE_GRANTS"] = "1"
    if label in args.paired_pread or label in args.pread:
        env["TNG_STORAGE_BACKEND"] = "pread"
    if label in args.pair_frames:
        env["TNG_STORAGE_SCATTER_FRAMES"] = "pair"
    if label in args.scatter:
        env["TNG_STORAGE_SCATTER_READS"] = str(args.scatter[label])
    if label in args.ready_write or label in args.ready_turn:
        env["TNG_UPLOAD_READY"] = "turn" if label in args.ready_turn else "write"
    if label in args.peer_owner:
        env["TNG_UPLOAD_PEER_OWNER"] = "1"
    if label in args.next_turn:
        env["TNG_UPLOAD_TURN_WAKE"] = ("cycle" if label in args.turn_cycle else
                                       "pulse" if label in args.turn_pulse else
                                       "batch" if label in args.turn_batch else
                                       "round" if label in args.turn_round else
                                       "deadline" if label in args.turn_deadline else "next")
    if label in args.pace:
        env["TNG_UPLOAD_PACED_BATCH"] = "1"
    if label in args.recent:
        env["TNG_STORAGE_PEER_READ_NOWAIT"] = "recent"
    if label in args.resident:
        env["TNG_STORAGE_PEER_READ_NOWAIT"] = "resident"
    if label in args.scatter_nowait:
        env["TNG_STORAGE_PEER_READ_NOWAIT"] = "scatter"
    if label in args.hybrid_nowait:
        env["TNG_STORAGE_PEER_READ_NOWAIT"] = "hybrid-confirm" if label in args.confirm_slow else "hybrid"
        if label in args.retry_slow:
            env["TNG_STORAGE_PEER_READ_NOWAIT"] = "hybrid-retry"
        if label in args.ramp_slow:
            env["TNG_STORAGE_PEER_READ_NOWAIT"] = "hybrid-ramp"
    if label in args.nowait:
        env["TNG_STORAGE_PEER_READ_NOWAIT"] = "auto"
    if label in args.wide:
        env["TNG_UPLOAD_PACED_BATCH"] = "wide"
    if label in args.fair:
        env["TNG_UPLOAD_PACED_BATCH"] = "fair"
    item = seed.start_client(client, folder, fixture, torrent, ih, 30,
        env_overrides=env, client_cpus=args.client_cpus, max_peers=max(8, peers + 4),
        upload_limit=case.get("upload_limit", 0), peer_cache_mib=args.peer_cache_mib.get(label),
        native_api=label in args.native_api)
    proc, pid = item["process"], item["proc_pid"]
    samples, stop = [], threading.Event()

    def sample():
        reading = {"cpu_ns": time.clock_gettime_ns((~pid << 3) | 2), "monotonic": time.monotonic()}
        if args.os_counters:
            reading["counters"] = process_counters(pid)
        if args.thread_costs:
            reading["threads"] = thread_sample(pid)
        return reading

    def monitor():
        while not stop.is_set():
            samples.append(memory(pid))
            stop.wait(.125)

    sampler = threading.Thread(target=monitor, daemon=True)
    try:
        if proc.pid != pid or Path(f"/proc/{pid}/exe").resolve() != Path(binary).resolve():
            raise RuntimeError("Measurement requires a directly launched daemon")
        register = None
        if kind == "torrentngd":
            def register(address):
                seed.add_torrent_peer(item["api_port"], ih.hex(), address)
        time.sleep(.35)
        pages = (prepare_pages(folder / label / "download" / "payload.bin", case["cache"])
                 if case.get("cache") else None)
        idle = memory(pid)
        sampler.start()
        # Bracket the whole run once. Do not read diskstats per block or per peer.
        if args.device_counters:
            device_start = device_sample(folder / label / "download/payload.bin")
            device_time = time.monotonic()
        if args.cpu_steal:
            steal_start = steal_sample(pid)
        if peers == 1:
            result = seed.leecher(item["peer_port"], ih, size, folder / "receiver", digest,
                args.timeout, sample, register_peer=register, rate=rate, window=case["window"],
                request_pattern=case["pattern"], request_seed=request_seed, request_timings=args.request_timings,
                read_checkpoint=args.read_checkpoint_mib * MIB, request_burst=case.get("request_burst", 1))
        else:
            result = seed.concurrent_leechers(peers, item["peer_port"], ih, size, folder,
                digest, args.timeout, sample, register, rate, case["window"], case["pattern"], request_seed,
                request_timings=args.request_timings, same_order=case.get("same_order", False),
                request_burst=case.get("request_burst", 1))
        steal = steal_delta(steal_start, steal_sample(pid)) if args.cpu_steal else None
        device = None
        if args.device_counters:
            end = device_sample(folder / label / "download/payload.bin")
            device = dict(seconds=time.monotonic() - device_time, **process_delta(device_start, end))
        stop.set()
        sampler.join()
        samples.append(memory(pid))
        if not result["verified"] or result["bytes"] != peers * size or result["sha256"] != digest:
            raise RuntimeError("Receiver verification failed")
        start = result["connection_start_sample"]
        first = result["first_payload_sample"]
        last = result["payload_complete_sample"]
        elapsed = last["monotonic"] - first["monotonic"]
        cpu_ns = last["cpu_ns"] - first["cpu_ns"]
        # Include work such as file read-ahead before the first byte in a separate interval.
        full_elapsed = last["monotonic"] - start["monotonic"]
        full_cpu_ns = last["cpu_ns"] - start["cpu_ns"]
        if elapsed <= 0 or cpu_ns <= 0 or full_elapsed < elapsed or full_cpu_ns < cpu_ns:
            raise RuntimeError("Invalid measurement interval")
        jobs = storage_delta(item) if kind == "torrentngd" else {}
        gauges = (storage_gauges(Path(item["diagnostics_dir"]) / "after-transfer.metrics.prom")
                  if kind == "torrentngd" else {})
        if label in args.paired_pread:
            check_paired_peaks(gauges)
        admissions = None
        drain_stats = handoff_stats = wake_stats = work_stats = scatter_stats = None
        diagnostic = args.drain_stats or args.handoff_stats
        if diagnostic and kind == "torrentngd":
            with Path(item["log"].name).open(encoding="utf8", errors="replace") as log:
                drain_stats = drain_totals(log, peers, size)
                if args.peer_owner:
                    log.seek(0)
                    admissions = owner_admissions(log, label in args.peer_owner, peers, case.get("upload_limit", 0))
                if args.wake_stats:
                    log.seek(0)
                    wake_stats = wake_totals(log, peers)
                if args.work_stats:
                    log.seek(0)
                    work_stats = work_totals(log, peers, wake_stats)
                if args.scatter_stats:
                    log.seek(0)
                    scatter_stats = scatter_totals(log, drain_stats["frames"])
                if args.handoff_stats:
                    log.seek(0)
                    handoff_stats = handoff_totals(log, peers, handoff)
        # Only overrides constructed from the sweep's options. Never record
        # the inherited environment or the daemon's generated credentials.
        return dict(client=label, kind=kind, binary_sha256=item["binary_sha256"], runtime_overrides=env,
                    prefetch=label in args.prefetch, adaptive_prefetch=label in args.adaptive_prefetch,
                    merge_prefetch=label in args.merge_prefetch, window_prefetch=label in args.window_prefetch,
                    demand_prefetch=label in args.demand_prefetch, text_reclaim=label in args.text_reclaim,
                    seed_reclaim=label in args.seed_reclaim, image_reclaim=label in args.image_reclaim,
                    reuse_prefetch=label in args.reuse_prefetch,
                    refill_wait=label in args.refill_wait, overlap_refill=label in args.overlap_refill,
                    credit_refill=label in args.credit_refill,
                    gather_refill=label in args.gather_refill, rcvlowat=args.rcvlowat.get(label), wake_stats=wake_stats, work_stats=work_stats,
                    window_progress=label in args.window_progress,
                    next_turn=label in args.next_turn, turn_deadline=label in args.turn_deadline,
                    peer_owner=label in args.peer_owner, owner_admissions=admissions,
                    ready_path=env.get("TNG_UPLOAD_READY"),
                    turn_round=label in args.turn_round, turn_batch=label in args.turn_batch,
                    turn_pulse=label in args.turn_pulse, turn_cycle=label in args.turn_cycle,
                    feedback_prefetch=label in args.feedback_prefetch,
                    cluster_prefetch=label in args.cluster_prefetch, extent_prefetch=label in args.extent_prefetch,
                    miss_prefetch=label in args.miss_prefetch, hybrid_nowait=label in args.hybrid_nowait,
                    confirm_slow=label in args.confirm_slow,
                    retry_slow=label in args.retry_slow,
                    ramp_slow=label in args.ramp_slow,
                    one_arena=label in args.one_arena, trim_startup=label in args.trim_startup,
                    lazy_qbit=label in args.lazy_qbit, native_api=label in args.native_api,
                    tcache_count=args.tcache_count.get(label),
                    drain=label in args.drain, retained=label in args.retained,
                    handoff=handoff, handoff_stats=handoff_stats, scatter_nowait=label in args.scatter_nowait,
                    drain_stats=drain_stats, diagnostic=diagnostic, pages_before=pages,
                    scatter_stats=scatter_stats,
                    storage_after=gauges, peer_cache_mib=args.peer_cache_mib.get(label),
                    single_wide=label in args.single_wide, pair_frames=label in args.pair_frames,
                    scatter=args.scatter.get(label),
                    two_arenas=label in args.two_arenas,
                    vector=label in args.vector, verify_chunks=label in args.verify_chunks,
                    wide=label in args.wide, shared=label in args.share, paced=label in args.pace, fair=label in args.fair,
                    nowait=label in args.nowait, resident=label in args.resident, recent=label in args.recent,
                    bytes=result["bytes"], verified=True, fixture_sha256=digest,
                    full_cpu_ns=full_cpu_ns, full_s=full_elapsed, device=device, cpu_steal=steal,
                    read_checkpoint_mib=args.read_checkpoint_mib,
                    checkpoint_read_bytes=(result["checkpoint_sample"]["counters"]["read_bytes"]
                                           - start["counters"]["read_bytes"] if args.read_checkpoint_mib else None),
                    start_read_bytes=(first["counters"]["read_bytes"] - start["counters"]["read_bytes"]
                                      if args.os_counters else None),
                    cpu_ns=cpu_ns, payload_s=elapsed, cpu_s_gib=cpu_ns * 1e-9 * 2**30 / result["bytes"],
                    mib_s=peers * case["mib"] / elapsed, idle_kib=idle,
                    peak_kib={k: max(snapshot[k] for snapshot in samples) for k in idle},
                    first_ms=[row["first_payload_delay_seconds"] * 1000
                              for row in result.get("peer_transfers", [result])],
                    request_timings=([dict(blocks=row["request_count"], p99_ms=row["request_p99_ms"])
                                      for row in result.get("peer_transfers", [result])]
                                     if args.request_timings else None),
                    samples=len(samples), storage=jobs,
                    threads=(thread_delta(first["threads"], last["threads"], cpu_ns)
                             if args.thread_costs else None),
                    process=(dict(ticks_per_second=os.sysconf("SC_CLK_TCK"),
                                  **process_delta(first["counters"], last["counters"]))
                             if args.os_counters else None))
    finally:
        stop.set()
        if sampler.ident is not None:
            sampler.join()
        proc.terminate()
        try:
            proc.wait(8)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
        finally:
            item["log"].close()


def crossover_orders(count, repeats, seed):
    """Pair rotations with their reverse to balance both slot and precedence."""
    if count < 2 or count % 2 or repeats < 1:
        raise ValueError("Need paired treatments and positive repeats")
    rng = random.Random(seed)
    orders = []
    while len(orders) < repeats:
        base = list(range(count))
        rng.shuffle(base)
        shifts = list(range(0, count, 2))
        rng.shuffle(shifts)
        for shift in shifts:
            # Even shifts visit one parity. Reversal visits the other,
            # placing each treatment in each slot once per full cycle.
            order = base[shift:] + base[:shift]
            if rng.randrange(2):
                order.reverse()
            orders.extend([order, order[::-1]])
    return orders[:repeats]


def run_order(indices, client_count, repeats, seed, *, balanced_pairs=False):
    """Rotate all client/workload combinations, preserving per-case positions."""
    entries = [(index, k) for index in indices for k in range(client_count)]
    plan = crossover_orders if len(indices) > 1 or balanced_pairs else balanced_orders
    for pair, order in enumerate(plan(len(entries), repeats, seed + indices[0]), 1):
        positions = dict.fromkeys(indices, 0)
        for slot, entry in enumerate(order, 1):
            index, client = entries[entry]
            positions[index] += 1
            yield index, pair, positions[index], client, slot


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--client", action="append", type=seed.parse_client, required=True)
    p.add_argument("--peer-cache-mib", action="append", default=[],
                   help="Set a TorrentNG scheduler cache budget with LABEL=MiB (0–64)")
    p.add_argument("--vector", action="append", default=[], help="Disable anonymous frames for LABEL")
    p.add_argument("--verify-chunks", action="append", default=[],
                   help="Use scoped 1 MiB verification maps for LABEL")
    p.add_argument("--one-arena", action="append", default=[],
                   help="Set MALLOC_ARENA_MAX=1 on this TorrentNG client")
    p.add_argument("--tcache-count", action="append", default=[],
                   help="Explore glibc per-thread cache counts with LABEL=0..7 (0 disables)")
    p.add_argument("--native-api", action="append", default=[],
                   help="Use only the native v1 API to add and check this TorrentNG label")
    p.add_argument("--lazy-qbit", action="append", default=[],
                   help="Defer qBittorrent route construction until the first request for this TorrentNG label")
    p.add_argument("--trim-startup", action="append", default=[],
                   help="Return unused glibc pages once after TorrentNG route setup")
    p.add_argument("--vary-requests", action="store_true",
                   help="Use a fresh deterministic block order per round, matched across clients")
    p.add_argument("--read-checkpoint-mib", type=int, default=0,
                   help="Sample process reads after receiving this many MiB from one seed")
    p.add_argument("--cluster-prefetch", action="append", default=[],
                   help="On eligible worker misses, hint the containing 128 KiB cluster")
    p.add_argument("--merge-prefetch", action="append", default=[],
                   help="Merge overlapping hints and read adjacent misses directly into their wire slots")
    p.add_argument("--text-reclaim", action="append", default=[],
                   help="Release clean executable pages once after daemon setup on Linux")
    p.add_argument("--image-reclaim", action="append", default=[], metavar="LABEL",
                   help="also reclaim the validated clean ELF prefix at startup")
    p.add_argument("--seed-reclaim", action="append", default=[],
                   help="Allow one more text release after initial seed verification on Linux")
    p.add_argument("--demand-prefetch", action="append", default=[],
                   help="Track local region reuse only after a worker cache miss")
    p.add_argument("--reuse-prefetch", action="append", default=[],
                   help="Allow wide Linux scatter hints for LABEL after sustained region reuse")
    p.add_argument("--window-prefetch", action="append", default=[],
                   help="Merge with up to one MiB per missed region in a full eight-block scatter group")
    p.add_argument("--rcvlowat", action="append", default=[],
                   help="Linux, use a bounded receive threshold of LABEL=4, LABEL=8 or LABEL=16 request frames")
    p.add_argument("--scatter-stats", action="store_true",
                   help="Sample Linux cache-only scatter reads with seed-diagnostics, implies --work-stats")
    p.add_argument("--work-stats", action="store_true",
                   help="Collect thread CPU by upload stage on Linux with seed-diagnostics, implies --wake-stats")
    p.add_argument("--wake-stats", action="store_true",
                   help="Diagnostic only, count peer receive wakes and credit retries, implies --drain-stats")
    p.add_argument("--window-progress", action="append", default=[],
                   help="TorrentNG label to batch seed progress at 1 MiB or 200 ms per peer")
    p.add_argument("--credit-refill", action="append", default=[],
                   help="Keep one capped upload eligible during TCP intake for LABEL")
    p.add_argument("--gather-refill", action="append", default=[],
                   help="Allow one bounded extension for an empty or request-only TCP refill")
    p.add_argument("--overlap-refill", action="append", default=[],
                   help="Keep the paced read live while receiving refills in batches for this client")
    p.add_argument("--refill-wait", action="append", default=[],
                   help="Collect TCP seed refills between backlogged paced turns for a named client")
    p.add_argument("--feedback-prefetch", action="append", default=[],
                   help="First-miss extent advice with descriptor-local retries after sustained worker hits")
    p.add_argument("--extent-prefetch", action="append", default=[],
                   help="On the first eligible miss in a worker group, hint up to 1 MiB")
    p.add_argument("--miss-prefetch", action="append", default=[],
                   help="On scattered worker reads, issue hints only on confirmed cache misses")
    p.add_argument("--ramp-slow", action="append", default=[],
                   help="Increase the worker pause gradually for moderately slow full cache hits")
    p.add_argument("--retry-slow", action="append", default=[],
                   help="Permit one same-file retry after worker confirmation during a slow-hit pause")
    p.add_argument("--confirm-slow", action="append", default=[],
                   help="Recheck after one worker group on the first slow, complete hybrid scatter hit")
    p.add_argument("--hybrid-nowait", action="append", default=[],
                   help="Probe sequential and scattered warm reads independently")
    p.add_argument("--two-arenas", action="append", default=[],
                   help="Set MALLOC_ARENA_MAX=2 for a named TorrentNG client on glibc")
    p.add_argument("--handoff", action="append", default=[], help="LABEL=queue|wake|both for a TorrentNG client")
    p.add_argument("--handoff-stats", action="store_true", help="Diagnostic only, collect handoff and write totals")
    p.add_argument("--adaptive-prefetch", action="append", default=[],
                   help="Hint Linux scatter reads only after slow samples on the same descriptor for LABEL")
    p.add_argument("--prefetch", action="append", default=[], help="Hint only admitted Linux scatter ranges for LABEL")
    p.add_argument("--drain", action="append", default=[], help="Drain already-ready TCP groups for LABEL")
    p.add_argument("--retained", action="append", default=[], help="Probe retained scattered ranges for LABEL")
    p.add_argument("--drain-stats", action="store_true", help="Diagnostic run only, collect per-peer drain totals")
    p.add_argument("--client-cpus")
    p.add_argument("--request-timings", action="store_true",
                   help="Collect each peer's request-to-full-response p99, including receiver pacing")
    p.add_argument("--cpu-steal", action="store_true",
                   help="Record VM steal ticks over the client CPU set around transfer and verification")
    p.add_argument("--device-counters", action="store_true",
                   help="Bracket transfer and receiver verification with filesystem device totals on Linux")
    p.add_argument("--os-counters", action="store_true",
                   help="Sample Linux process syscall, storage byte, fault and user/system tick deltas at payload boundaries")
    p.add_argument("--thread-costs", action="store_true",
                   help="Attribute Linux task CPU and context switches between payload boundaries")
    p.add_argument("--single-wide", action="append", default=[], metavar="LABEL",
                   help="Use one outstanding wide turn with --pair-frames on an automatically paced client")
    p.add_argument("--pread", action="append", default=[], metavar="LABEL",
                   help="Select pread workers for the scatter read path")
    p.add_argument("--paired-pread", action="append", default=[], metavar="LABEL",
                   help="Require the pread backend and check paired frame class peaks")
    p.add_argument("--pair-frames", action="append", default=[], metavar="LABEL",
                   help="Use two pool frames for wide uploads with --scatter LABEL=16")
    p.add_argument("--scatter", action="append", default=[], metavar="LABEL=N",
                   help="Set a named TorrentNG client's scattered read group size to 0, 2, 4, 8 or 16")
    p.add_argument("--wide", action="append", default=[], help="Allow 16-block groups for a named TorrentNG client")
    p.add_argument("--ready-write", action="append", default=[], metavar="LABEL",
                   help="Attempt a single direct TCP write for a fully funded, paced group")
    p.add_argument("--ready-turn", action="append", default=[], metavar="LABEL",
                   help="Also poll eligible paced reads alongside input, commands and timeout")
    p.add_argument("--peer-owner", action="append", default=[],
                   help="run eligible capped TCP seed peers on one task per torrent for the named client")
    p.add_argument("--turn-cycle", action="append", default=[],
                   help="Apply the shared refill interval to direct waits as well as peer handoffs")
    p.add_argument("--turn-pulse", action="append", default=[],
                   help="Let competing automatic turns share up to 62.5 ms of refill credit")
    p.add_argument("--turn-batch", action="append", default=[],
                   help="Fund up to two parked eight-block turns in the same rate-tree pass")
    p.add_argument("--turn-round", action="append", default=[],
                   help="TorrentNG label to let up to three parked turns share one refill")
    p.add_argument("--turn-deadline", action="append", default=[],
                   help="Pass a refill deadline to the next eligible automatic upload waiter")
    p.add_argument("--next-turn", action="append", default=[],
                   help="Wake one eligible automatic upload waiter for a named TorrentNG client")
    p.add_argument("--fair", action="append", default=[], help="Enable funded turns for a named TorrentNG client")
    p.add_argument("--pace", action="append", default=[], help="Allow short pre-admission waits for a lone sender")
    p.add_argument("--recent", action="append", default=[],
                   help="Try sharing recently read ranges on eligible local Linux filesystems")
    p.add_argument("--resident", action="append", default=[],
                   help="Allow inline reuse of verified read-ahead slices only on supported Linux mounts")
    p.add_argument("--scatter-nowait", action="append", default=[],
                   help="Try cache-only Linux reads of an admitted scatter group for LABEL")
    p.add_argument("--nowait", action="append", default=[],
                   help="Allow cache-only Linux read probes on eligible mounts for a named client")
    p.add_argument("--share", action="append", default=[], help="Enable pending read sharing for a named variant")
    p.add_argument("--repeats", type=int, default=10)
    p.add_argument("--seed", type=int, default=20261215)
    p.add_argument("--timeout", type=int, default=90)
    p.add_argument("--output", type=Path, required=True)
    interleave = p.add_mutually_exclusive_group()
    interleave.add_argument("--balanced-pairs", action="store_true",
                            help="Balance launch slots and both pair orders within each case")
    interleave.add_argument("--interleave-bursts", action="store_true",
                            help="Rotate matched individual and grouped receiver requests on one fixture")
    interleave.add_argument("--interleave-limits", action="store_true",
                   help="Rotate two otherwise identical upload-limit cases in every round on one fixture")
    interleave.add_argument("--interleave-pacing", action="store_true",
                            help="Rotate a server cap and equivalent receiver pacing on one fixture")
    p.add_argument("--case", type=int, action="append", help="1-based validation workload index")
    args = p.parse_args()
    try:
        args.handoff = handoff_modes(args.handoff, args.client)
        args.scatter = scatter_limits(args.scatter, args.client)
        args.rcvlowat = receive_thresholds(args.rcvlowat, args.client)
        if args.scatter_stats:
            args.work_stats = True
        if args.work_stats:
            args.wake_stats = True
        if args.wake_stats:
            args.drain_stats = True
        args.tcache_count = tcache_counts(args.tcache_count, args.client)
        args.peer_cache_mib = cache_limits(args.peer_cache_mib, args.client)
    except ValueError as error:
        p.error(str(error))
    labels = {label for label, _, _ in args.client}
    if (not all(re.fullmatch("[a-zA-Z0-9_-]+", label) for label in labels)
            or len(labels) < 2 or len(labels) != len(args.client)):
        p.error("Specify at least two distinct safe client labels")
    read_modes = [set(mode) for mode in (args.resident, args.recent, args.nowait, args.retained,
                                        args.scatter_nowait, args.hybrid_nowait)]
    if sum(map(len, read_modes)) != len(set.union(*read_modes)):
        p.error("Choose only one of --hybrid-nowait, --scatter-nowait, --retained, --recent, --resident, --nowait per client")
    if set(args.pace) & set(args.fair) or set(args.wide) & set(args.pace + args.fair):
        p.error("--pace, --wide and --fair are mutually exclusive for the same client")
    turns = args.next_turn + args.turn_deadline + args.turn_round + args.turn_batch + args.turn_pulse + args.turn_cycle
    if len(set(turns)) != len(turns):
        p.error("Choose one of --next-turn, --turn-round, --turn-deadline, --turn-batch, --turn-pulse and --turn-cycle per client")
    args.next_turn = turns
    if set(args.next_turn) & set(args.pace + args.fair + args.wide):
        p.error("--next-turn requires automatic TorrentNG pacing")
    if set(args.paired_pread) - set(args.pair_frames):
        p.error("--paired-pread requires --pair-frames")
    if (len(set(args.pair_frames)) != len(args.pair_frames)
            or any(args.scatter.get(label) != 16 for label in args.pair_frames)):
        p.error("Use --pair-frames once per client with --scatter LABEL=16")
    if (set(args.single_wide) - set(args.pair_frames)
            or len(set(args.single_wide)) != len(args.single_wide)
            or set(args.single_wide) & set(args.pace + args.fair + args.wide)):
        p.error("Use --single-wide once with --pair-frames on an automatically paced client")
    if (set(args.credit_refill) - set(args.rcvlowat)
            or set(args.credit_refill) & set(args.gather_refill + args.overlap_refill)):
        p.error("--credit-refill needs an exclusive --rcvlowat setting")
    if (set(args.gather_refill) - set(args.rcvlowat)
            or set(args.gather_refill) & set(args.overlap_refill)):
        p.error("--gather-refill requires --rcvlowat without --overlap-refill")
    if set(args.overlap_refill) & set(args.refill_wait + args.pace + args.fair + args.wide):
        p.error("--overlap-refill requires automatic pacing without --refill-wait")
    if set(args.rcvlowat) & set(args.refill_wait + args.pace + args.fair + args.wide):
        p.error("--rcvlowat requires automatic pacing without --refill-wait")
    if set(args.refill_wait) & set(args.pace + args.fair + args.wide):
        p.error("--refill-wait trials require automatic pacing")
    if set(args.vector) & set(args.verify_chunks):
        p.error("Choose --vector or --verify-chunks for each client")
    prefetch_modes = [set(mode) for mode in (args.prefetch, args.adaptive_prefetch, args.miss_prefetch,
                                            args.cluster_prefetch, args.extent_prefetch, args.feedback_prefetch,
                                            args.merge_prefetch, args.window_prefetch, args.reuse_prefetch,
                                            args.demand_prefetch)]
    if sum(map(len, prefetch_modes)) != len(set.union(*prefetch_modes)):
        p.error("Choose only one scattered prefetch mode per client")
    if set(args.one_arena) & set(args.two_arenas):
        p.error("Choose one arena count per client")
    if args.scatter_stats and labels != set(args.scatter_nowait + args.hybrid_nowait):
        p.error("--scatter-stats requires --scatter-nowait or --hybrid-nowait on every client")
    if set(args.confirm_slow) - set(args.hybrid_nowait):
        p.error("--confirm-slow requires --hybrid-nowait on the same client")
    if set(args.ramp_slow) - (set(args.hybrid_nowait) & set(args.demand_prefetch)):
        p.error("--ramp-slow requires --hybrid-nowait and --demand-prefetch on the same client")
    if set(args.ramp_slow) & set(args.confirm_slow):
        p.error("--ramp-slow conflicts with --confirm-slow on the same client")
    if set(args.retry_slow) - (set(args.confirm_slow) & set(args.demand_prefetch)):
        p.error("--retry-slow requires --confirm-slow and --demand-prefetch on the same client")
    if any(args.scatter.get(label) in (0, 2, 4) for label in args.reuse_prefetch + args.demand_prefetch):
        p.error("Reuse and demand prefetch need groups of eight, check --scatter for that client")
    if set(args.feedback_prefetch) - set(args.hybrid_nowait + args.scatter_nowait):
        p.error("--feedback-prefetch requires --scatter-nowait or --hybrid-nowait on the same client")
    if set(args.seed_reclaim) - set(args.text_reclaim):
        p.error("--seed-reclaim requires --text-reclaim on the same client")
    if set(args.image_reclaim) - set(args.text_reclaim) or set(args.image_reclaim) & set(args.seed_reclaim):
        p.error("--image-reclaim requires --text-reclaim and excludes --seed-reclaim for that client")
    if set(args.ready_write) & set(args.ready_turn):
        p.error("Choose one ready path per client")
    controlled = (args.pread + args.pair_frames + args.ready_write + args.ready_turn + args.scatter_nowait + args.prefetch + args.adaptive_prefetch + args.drain + args.retained
                  + args.merge_prefetch + args.window_prefetch + args.reuse_prefetch + args.refill_wait + args.overlap_refill + args.gather_refill + args.credit_refill + args.window_progress
                  + args.demand_prefetch + args.text_reclaim
                  + args.cluster_prefetch + args.extent_prefetch + args.feedback_prefetch
                  + args.hybrid_nowait + args.one_arena + args.trim_startup + args.lazy_qbit + args.native_api + args.miss_prefetch
                  + args.share + args.pace + args.wide + args.fair + args.nowait + args.next_turn + args.peer_owner
                  + args.resident + args.recent + args.two_arenas + args.vector + args.verify_chunks)
    if not set(controlled) <= {label for label, kind, _ in args.client if kind == "torrentngd"}:
        p.error("Experimental storage, pacing and allocator settings require a named TorrentNG client")
    if not (1 <= args.repeats <= 100 and 0 <= args.seed < 2**64 and 1 <= args.timeout <= 3600):
        p.error("Invalid repeat count, seed or timeout")
    if args.balanced_pairs and (len(args.client) % 2 or args.repeats % len(args.client)):
        p.error("Balanced pairs need an even number of clients and complete cycles")
    path = Path(__file__).resolve().parents[1] / "certification/benchmarks/seed-rate-corpus.json"
    corpus = json.loads(path.read_text())
    cases = corpus["validation"] + corpus.get("scatter_validation", []) + corpus.get("drain_validation", [])
    # Explicit cases can opt into extra screens without lengthening older runs.
    indices = args.case or list(range(1, len(corpus["validation"]) + 1))
    if len(set(indices)) != len(indices) or any(not 1 <= i <= len(cases) for i in indices):
        p.error("Choose distinct validation cases")
    if args.read_checkpoint_mib and (not args.os_counters or any(
            cases[i - 1]["peers"] != 1 or not 0 < args.read_checkpoint_mib < cases[i - 1]["mib"] for i in indices)):
        p.error("Read checkpoints require OS counters, one receiver and a positive size below the payload")
    if any(cases[i - 1].get("cache") for i in indices) and not args.os_counters:
        p.error("Use --os-counters to measure storage reads after cache preparation")
    paired = args.interleave_limits or args.interleave_bursts or args.interleave_pacing
    if paired:
        validate = check_limit_pair if args.interleave_limits else check_burst_pair
        if args.interleave_pacing:
            validate = check_pacing_pair
        try:
            validate([cases[i - 1] for i in indices])
        except ValueError as error:
            p.error(str(error))
    schedules = [indices] if paired else [[i] for i in indices]
    with args.output.open("x", encoding="utf8") as output:
        for schedule in schedules:
            size = cases[schedule[0] - 1]["mib"] * MIB
            with tempfile.TemporaryDirectory(dir=args.output.parent) as scratch:
                root = Path(scratch)
                fixture = root / "fixture"
                _, torrent, ih, digest = seed.make_fixture(fixture, size, args.seed)
                for index, pair, position, k, slot in run_order(
                        schedule, len(args.client), args.repeats, args.seed, balanced_pairs=args.balanced_pairs):
                    case = cases[index - 1]
                    client = args.client[k]
                    print(index, pair, position, client[0], flush=True)
                    with tempfile.TemporaryDirectory(dir=root) as run:
                        request_seed = (args.seed + pair - 1) % 2**64 if args.vary_requests else args.seed
                        row = measure(args, client, case, Path(run), fixture, torrent, ih, digest, request_seed)
                    row.update(case=index, workload=case, round=pair, position=position,
                               seed=args.seed, client_cpus=args.client_cpus, vary_requests=args.vary_requests,
                               request_seed=request_seed)
                    if paired:
                        row["interleaved_position"] = slot
                    print(json.dumps(row, sort_keys=True), file=output, flush=True)


if __name__ == "__main__":
    main()
