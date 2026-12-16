# Upload grants, cache reads and the memory gap, 16 December 2026

**Keep eight-block selective wakeups for the compact profile.** On
the corrected build, TorrentNG used 23% less CPU per GiB than rTorrent
on the warm file and 24% less on the initially evicted file. Under a
shared 16 MiB/s limit it used 3.96 times as much CPU. Both clients
sustained about 16 MiB/s. TorrentNG's median worst-peer p99 was
204 ms against 1,016 ms for rTorrent.

The median paired gap in peak proportional memory was under 2% for
each workload. The corrected selective profile still exceeded the
historical absolute targets by 0.259 MiB warm and 0.127 MiB capped.
The [allocator comparison](#memory-check-on-the-same-host) tests that
separately. The ordinary service defaults have not changed.

Confidence is high in the capped CPU deficit on this workload and in
the observed latency advantage. Confidence is moderate in the direction
of the warm CPU result on a similar host. The ranking after eviction is
less certain. One costly launch can flip the CPU order in four rounds.

This study covers 208 scored transfers and 64 GiB of verified payload.
The [initial study](#establish-the-memory-baseline-first) used a packed
binary that predates a reservation fix. The corrected comparisons below
use two four-round series on the same new binary. CPU is total payload
CPU seconds divided by verified GiB, including outliers. Other values
are medians. The external comparator is rTorrent 0.16.28.

## Corrected build compared with rTorrent

Each row combines eight launches of the same executable, with a new fixture
for the second four-round series. The two independent changes share a
selective control. Gradual pause changes the storage policy alone.
Batch changes the scheduler alone. Wins count pairs with lower CPU per
GiB than rTorrent. PSS change is the median within-round ratio against
rTorrent expressed as a percentage change. A ratio of medians can differ.

| Workload | Client | CPU-s/GiB | CPU wins | MiB/s | Peak PSS MiB | Paired PSS change | Peak RSS MiB | Worst peer p99 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Shared cap | Selective | 8.476 | 0/8 | 16.03 | 10.767 | +1.80% | 11.650 | 204.0 |
| Shared cap | Gradual pause | 11.385 | 0/8 | 16.01 | 10.793 | +2.51% | 11.680 | 233.7 |
| Shared cap | Batch | 9.957 | 0/8 | 16.09 | 10.628 | +1.46% | 11.514 | 231.0 |
| Shared cap | rTorrent | 2.142 | — | 15.98 | 10.540 | — | 12.385 | 1016.3 |
| Warm | Selective | 1.482 | 7/8 | 417.66 | 10.119 | +1.68% | 11.002 | 9.3 |
| Warm | Gradual pause | 1.275 | 8/8 | 420.21 | 10.071 | +1.05% | 10.957 | 7.0 |
| Warm | Batch | 1.365 | 7/8 | 357.21 | 10.124 | +1.66% | 11.010 | 9.1 |
| Warm | rTorrent | 1.920 | — | 322.05 | 9.964 | — | 11.830 | 19.4 |
| Evicted | Selective | 1.965 | 6/8 | 493.49 | 9.896 | -0.06% | 10.781 | 13.0 |
| Evicted | Gradual pause | 1.886 | 6/8 | 441.00 | 9.889 | -0.04% | 10.773 | 13.2 |
| Evicted | Batch | 3.373 | 4/8 | 295.39 | 9.919 | +0.74% | 10.805 | 18.4 |
| Evicted | rTorrent | 2.571 | — | 320.81 | 9.866 | — | 11.697 | 36.2 |

See the [corrected totals](../../certification/reports/seed-grants-20261216/corrected.csv)
and [paired comparisons](../../certification/reports/seed-grants-20261216/corrected_pairs.csv).

On the corrected selective profile the warm CPU advantage held in
seven of eight pairs and warm throughput won five. After eviction,
both the initial page-count checks and the CPU totals matter. The
first series put selective behind rTorrent at 2.672 versus 2.447
CPU-s/GiB. The repeat favored selective at 1.258 versus 2.695.
All 32 corrected evicted starts recorded zero resident payload pages.
Very fast individual transfers can still give noisy CPU estimates.

The gradual storage policy beat rTorrent on warm CPU in all eight
pairs. Its shared-cap penalty rules out a general switch. A policy
conditional on the number of active peers and whether the limiter
is binding would need to handle joins, idle peers and live changes
without clearing a pending cold-read pause.

## What the corrected runs rule out

Under the shared cap, selective used 3.96 times rTorrent's CPU per GiB
and lost all eight CPU pairs. Including the wait for first data changes
the ratio to 3.94. Throughput was within 1% on the medians and worst-peer
p99 was lower in every pair. Its median paired PSS was 1.80% above
rTorrent. Only one run met the absolute 10.64 MiB limit, and five were
at most 2% above their rTorrent partner. RSS was lower in all eight.

Neither candidate consistently improved the control.

- **Funding additional waiting peers** cut write counts by 16% in
  aggregate. It added 17.5% CPU and won three of eight CPU pairs.
  Worker CPU rose from 1.29 to 2.25 seconds per GiB. Its memory
  median met the capped target at the cost of slower responses.
- **Increasing the pause gradually** reduced the number of failed
  inline attempts from 112 to 56 blocks. Worker cache hits still rose
  from 16,535 to 28,405. CPU rose by 34.3% overall with three wins.
  No worker misses were recorded in these three capped arms. Delaying
  escalation did not prevent long periods of worker service.

A warm cache has a different cost under pacing. Look at the
[process and thread totals](../../certification/reports/seed-grants-20261216/cpu_breakdown.csv).
In the initial selective capped comparison, user time was 4.035 seconds
per GiB for TorrentNG and 0.420 for rTorrent. This accounts for
about 71% of the difference in process CPU. After the correction it
was 5.080 versus 0.365, about 74% of the difference. The rest was
predominantly system time. The split comes from lower-resolution
process ticks, including runtime and library work. It is approximate.
Thread-group and process accounting overlap.

### Next experiment

**Moderate confidence in the direction.** Profile one complete capped
turn, from a peer becoming runnable to its next actual wait. On the
same executable compare the current peer tasks to a single owner of
the ready queue for a capped torrent. Let it poll already-ready
connections in fairness order, with a fixed work limit per pass.
Retain the individual credit checks, cancellation, request ordering,
socket backpressure, worker fallback and file validation. Do not hold
the rate lock while touching storage or sockets. Account separately for
CPU spent planning each turn, checking the file, preparing frames,
and returning from socket backpressure. A change must reduce total CPU
in both rotations while preserving the latency advantage, warm throughput
and the absolute memory targets.

This tests a different property of
[rTorrent's event loop](seed-refills-20261216.md). Writable peers
can drain ready work while credit lasts, and exhausted peers leave
write polling. The batch experiment still resumes a separate owner
for each funded peer. Moving more token calculations into the rate
lock leaves those separate resumptions intact. The earlier
[probe study](seed-blocks-20261216.md) also recorded at least 1 ms
of actual thread CPU in 34 of 35 slow hits. Ignoring scheduler pauses
alone has little support.

## Memory check on the same host

The first four-way comparison below repeats the warm test on the first
packed executable, the corrected executable and rTorrent. The fourth
arm disables glibc thread caching on the corrected file. The capped
follow-up is a two-way allocator test. Each row has four observations
and uses selective wakeups for TorrentNG. Worker counts and execution
settings are in the [series summaries](../../certification/reports/seed-grants-20261216/summary.csv).

| Workload | Client | CPU-s/GiB | MiB/s | Peak PSS MiB | Anonymous MiB | File PSS MiB | Worst peer p99 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Warm | First packed binary | 2.040 | 373.99 | 9.875 | 3.449 | 6.466 | 9.6 |
| Warm | Selective | 1.026 | 453.89 | 10.065 | 3.436 | 6.595 | 5.9 |
| Warm | Selective, thread cache off | 1.245 | 457.41 | 9.874 | 3.271 | 6.635 | 5.9 |
| Warm | rTorrent | 1.763 | 382.96 | 10.035 | 2.643 | 7.393 | 11.9 |
| Shared cap | Selective | 3.535 | 16.10 | 10.585 | 3.715 | 6.775 | 142.5 |
| Shared cap | Selective, thread cache off | 5.063 | 16.10 | 10.648 | 3.664 | 6.962 | 157.8 |

The old binary itself moved from 9.791 MiB in the initial warm series
to 9.875 MiB in this repeat. That is drift without a source change.
There is also a real difference between builds. In the same four
rounds the corrected file used more PSS than the old file four times,
by a median 1.51% in the paired comparison. Its independent file-backed
PSS median rose from 6.466 to 6.595 MiB while anonymous memory went
from 3.449 to 3.436 MiB. The two builds include storage authorization
changes, the scheduler fix, the experimental storage policy and a newly
trained link order. These measurements cannot assign the difference
to any single commit.

On the corrected file, disabling glibc's thread cache saved memory
in all four warm pairs. Its 9.874 MiB median nearly matched the older
executable on the same host, and was still about 14 KiB above 9.86 MiB.
The allocator change saved 0.164 MiB of median anonymous memory.
Total CPU per GiB rose by 21.3% and it won only one warm CPU pair.

The four capped pairs reversed the warm memory result. With the thread
cache off, median anonymous memory fell by 0.051 MiB but peak PSS rose
by 0.063 MiB. All four CPU pairs lost, by 43.2% in aggregate. The
unchanged control in this series used 3.535 CPU-s/GiB and 10.585 MiB,
compared with 8.476 and 10.767 across the eight earlier capped
comparisons. There was no simultaneous rTorrent arm in this last test.
Do not compare this lower CPU value to rTorrent from a different series.
That spread is why the 10.64 MiB limit should stay in the test plan.

The combination of a faster warm profile and a slower capped profile
also argues for separate measurements. No tested configuration met
both absolute memory targets and both CPU goals consistently.

To reproduce the allocator experiment, the tested setting can
be applied to just the launcher and its daemon. This Linux glibc
example replaces any existing tunables for that invocation. Run it
with a separate test configuration and session.

```sh
GLIBC_TUNABLES=glibc.malloc.tcache_count=0 TORRENTNGD_CONFIG=/path/to/test-config.toml \
  python3 scripts/run_compact_seed.py --group-blocks 8 build
```

Keep the allocator default for general use. The exact memory effect
depends on the allocator, library mappings and workload.

## Establish the memory baseline first

In the first two rotations the existing selective policy met both
historical median targets. Individual runs varied. Five of eight warm
peaks were at most 9.86 MiB and six of eight capped peaks were at most
10.64 MiB. The comparison uses all the completed trials. CPU is total
process CPU seconds during transfer divided by total verified GiB.
Throughput, sampled process peaks and worst-peer request p99 are medians.

| Workload | Client | CPU-s/GiB | MiB/s | Peak PSS MiB | Peak RSS MiB | Worst peer p99 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Warm | Selective | 1.545 | 393.0 | 9.791 | 10.676 | 9.2 |
| Warm | Batch | 2.185 | 254.1 | 9.824 | 10.707 | 33.3 |
| Warm | Saved TorrentNG | 1.566 | 367.1 | 9.938 | 10.822 | 7.2 |
| Warm | rTorrent | 2.205 | 257.9 | 9.978 | 11.813 | 36.1 |
| Shared cap | Selective | 7.317 | 16.08 | 10.461 | 11.346 | 213.7 |
| Shared cap | Batch | 7.197 | 16.10 | 10.651 | 11.533 | 208.5 |
| Shared cap | Saved TorrentNG | 6.536 | 16.10 | 10.487 | 11.367 | 169.7 |
| Shared cap | rTorrent | 2.206 | 15.99 | 10.427 | 12.254 | 980.6 |

See [totals](../../certification/reports/seed-grants-20261216/overall.csv)
and [within-round changes](../../certification/reports/seed-grants-20261216/changes.csv).
The median paired PSS difference between selective and rTorrent was
−1.65% warm and +0.87% capped. All eight warm and seven of eight capped
observations were at most 2% above rTorrent. RSS was lower in all 16.
Compared with the saved packed TorrentNG, the median paired changes were
−1.37% warm and −1.14% capped. Capped CPU was 12% higher in aggregate
than the saved build despite winning five pairs.

**Why the apparent double-digit gap changed.** In the
[preceding study](seed-turn-width-20261216.md) warm and capped TorrentNG
PSS measured 9.847 and 10.682 MiB. They fell by 0.056 and 0.221 MiB
here. Meanwhile the same rTorrent executable moved from 8.969 and
9.518 MiB to 9.978 and 10.427 MiB. Its anonymous peaks stayed close
to 2.64 and 2.59 MiB, while its file-backed proportional share rose.
PSS assigns each process a fraction of shared pages, so changes in
other mappings can change the ratio. These independent peaks do not
add exactly. Most of the initial relative recovery came from a change in
rTorrent's measured footprint. Keep the absolute and same-run checks.
TorrentNG still used about 0.82 MiB more anonymous memory warm and
1.31 MiB more capped.

## What the scheduler experiment changed

The opt-in batch policy can fund up to two additional eligible waiting
peers immediately after a full eight-block upload grant. It checks the
next owner, peer and torrent allowance and exact group shape on each
admission. The peer owns its reservation. Cancellation and unused
credit follow the existing refund path. No file or socket I/O is done
in the rate-tree lock.

The [four diagnostic launches](../../certification/reports/seed-grants-20261216/wakes.csv)
recorded 480 follower grants. Deadline retries fell from 818 to 534
and total retries from 1,704 to 1,071. In the longer scored trials
batch reduced process write calls in all eight capped pairs, by a
median 17%. The first 4 × 256 MiB series also cut CPU by 32.2%, winning
all four pairs. On a new fixture the result reversed to 66.6% more CPU
and zero wins. Together the saving was 1.6%, with higher peak PSS in
seven pairs and only three runs meeting the cap target. The one-peer
warm test has no followers to fund. Its CPU spread is another warning
about promoting a change on a few launches.

The [short intake trials](../../certification/reports/seed-grants-20261216/summary.csv)
gave no reason to raise the receive threshold from eight to sixteen
while retaining eight-block reads. Disabling glibc's thread cache in
a separate four-pair batch trial lowered median PSS from 10.582 to
10.314 MiB. CPU wins split 2–2. This allocator result only covers that
policy and capped workload.

### Why fewer writes did little for CPU

With the saved build, four receivers paced at 4 MiB/s each delivered
the same 1 GiB in aggregate as the four-peer global cap. In the
[write probes](../../certification/reports/seed-grants-20261216/calls.csv)
the cap generated 23,858 process writes against 9,244 when the receivers
paced. Runtime eventfd writes accounted for 14,620 versus 125.
Vectored socket writes were almost flat at 8,397 versus 8,426.
The unclassified remainders were 132 and 121. The eventfd count
explains most of the write-count difference.

In [eight separate instrumented launches](../../certification/reports/seed-grants-20261216/timed_totals.csv),
direct eventfd write intervals consumed 0.40% of selective CPU and
0.36% of batch CPU. Vectored writes took 10.67% and 8.12%, and
`preadv2` took 13.73% and 15.54%. These ratios include a thread-clock
read. Empty clock pairs averaged 201 and 221 ns. Descriptor classification
was outside the timed write. Instrumentation changes scheduling and
process CPU. This probe cannot price indirect wakeups or kernel work
on other threads. No diagnostic run enters the performance table.

## Why test storage handoffs

In 24 capped TorrentNG launches, the storage counters reported 64,525
worker cache hits, zero worker misses and 348 inline fallbacks.
[Spearman correlations](../../certification/reports/seed-grants-20261216/associations.csv)
with CPU per GiB were +0.85 for worker hits and +0.17 for process write
count. Within the three policies the worker figures were +0.98, +0.81
and +0.60. Guest steal time also correlated with CPU at +0.55 in the
pooled set. A scheduling delay can contribute to both higher CPU and
more worker traffic. The correlations alone do not establish cause.

The existing confirmation path pauses inline scatter reads for one
group after a slow complete hit and 32 after the next slow hit.
A pause can grow to 1,024 groups. With eight full blocks per group
that represents 128 MiB. The previous [single-probe experiment](seed-baseline-20261216.md)
depended on a fast worker result. The new `hybrid-ramp` experiment
changes the pause directly. For successful reads taking 1 to under
4 ms it grows from 1 to 2, 4 and 8 groups, doubling up to 1,024.
Longer hits use standard escalation starting at 16. Cold misses,
network mounts, validation and sequential reads retain their policies.
The threshold is experimental.

### Correctness fix between builds

A deadline hint and an already funded wakeup could coalesce before
the owner resumed. A paused-time test reproduced an extra 20 ms wait.
The corrected batch path checks for a reservation before sleeping and
still validates it under the rate tree. The test covers both notification
orders and refund on drop. The initial scheduler and write probes predate this fix.
The corrected comparison at the top of this report uses a fresh packed
build with the fix.

## Correctness and scope

The suite covered 1,660 passing Rust tests across seven packages, with
two intentionally ignored, 212 Python tests, formatting and Clippy with
warnings denied. The independent libtorrent-rasterbar 2.0.11 and 2.1.3
bindings each passed 11 tests on the first build. On the corrected
build each passed the same 11 tests with batch and confirmation and
again with batch and a gradual pause. These tests include v1, v2,
hybrid, partial adoption and recheck behavior. See the
[qualification record](../../certification/reports/seed-grants-20261216/qualification.json).

Each build completed the same ten [peer scenarios](../../certification/reports/seed-grants-20261216/controls.csv).
Each set verified 96 cancellations with zero late replies during
global and per-torrent limit changes. The four short, single-peer
refill cases are a separate limitation. Of 28 cancels per build,
nine received late replies before the fix and seven after it.
These cases have no waiting followers. A block may already be in
flight when its cancellation arrives. The observations establish
neither cancellation-free delivery nor a causal improvement from
the grant fix.

All scored transfers used local plaintext TCP, random 16 KiB requests
and synthetic data in a Linux x86-64 ext4 guest environment. The daemon ran on
CPUs 1–4, the receivers on 5–8. Each four-round series rotated each
client through all four positions and balanced pair order. The
request seed changed each round. Within a round, all clients received
the same fixture and request seeds. Separate builds used separate
private executable copies. Runtime variants shared the same file and
ran serially in fresh processes. The initial confirmation series
overlapped some Rust test compilation pinned to CPU 0. These CPU
sets share a host. They cannot control other workloads, CPU frequency
or the hypervisor. No claim extends to encrypted transfers, large
libraries, physical NAS drives or public swarms.

- The capped test has four peers requesting 64 MiB each, windows
  of 32 requests, a shared 16 MiB/s upload cap and 64 MiB/s per-peer
  receiver ceilings. The 64 MiB short test requests 16 MiB per peer.
- Warm and evicted files have one peer, a 64-request window and a
  1,024 MiB/s receiver ceiling. All warm pages were resident at start.
  The 96 MiB evicted runs started with zero resident pages. This says
  nothing about lower storage layers. The warm file is 512 MiB.
- Process CPU spans first payload to completion. Full-interval CPU,
  request percentiles, thread groups, guest steal and independent
  125 ms memory samples are in the [per-launch table](../../certification/reports/seed-grants-20261216/transfers.csv).
  Sub-sample memory spikes can escape this measurement.
- The [profiles and hashes](../../certification/reports/seed-grants-20261216/profiles.json)
  identify both packed builds. The first used the production changes in
  `0fee224` on `9bf3485` before intervening storage path changes.
  The corrected binary was built on `180dfdb` with the changes
  subsequently committed as `7da19c1`. The packaged source matches
  the build-input digest. Both builds use Rust 1.100.0, ordered
  functions and packed relative relocations. They share the same
  eight-block settings. Comparing builds includes changes to code
  layout, so it cannot isolate the cost of a single Rust edit.
  The linker warned that three shared-library functions could not
  be placed by the order file. Both links passed the build checks
  and the corrected packed binary passed the live replay.

## Reproduce

Use the [compact seed procedure](../seed-efficiency-pipeline.md)
with a local rTorrent and the Linux kit or an equivalent packed build.
The repeatable runner includes `c9129e0`. The first capped comparison uses
1618617. The second uses this command with a fresh output directory.

```sh
python3 scripts/compare_compact_seed.py build --baseline --group-blocks 8 \
  --isolate-storage --workload capped --seed 1620617 \
  --rtorrent /usr/bin/rtorrent --output /var/tmp/tng-replay-cap \
  --cpu-steal --device-counters
```

For the warm repeat use 1620612 and for evicted pages use 1620611.
In this command's output, `selective` corresponds to `fixed`,
`compact` to `ramp` and `batch` to `batch` in the corrected tables.
Use [per-series results](../../certification/reports/seed-grants-20261216/summary.csv)
and [paired changes](../../certification/reports/seed-grants-20261216/pairs.csv)
to see both rotations independently. The initial comparison called
the batch arm `compact`. The raw receipts retain the launch labels.

**Accounting.** The main and sensitivity comparisons include 208
scored launches and 64 GiB verified by the receivers. There were
another 24 write probes, eight timed probes, four wake-counter launches
and 20 peer controls. The raw archive also retains seven excluded
receipts. A first warm history run stopped after five completions when
the next file failed the full-residency check. A workspace interruption
stopped a capped replay after two completions. Both comparisons were
restarted from their first slot. No partial round is in the scored set.
