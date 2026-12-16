# Upload deadlines, code layout and the Linux memory baseline, 16 December 2026

**Keep the transfer-only compact build with eight-block selective wakeups.**
It beat rTorrent on CPU and throughput in all eight warm pairs.
Enforcing the shared cap still took 3.58 times as much CPU per GiB.
The recheck-trained layout saved roughly 1–2.3 MiB after rechecks.
It cost memory during ordinary warm transfers. Both the layout and
the new wake timing remain opt-in.

These are the [combined headline measurements](../../certification/reports/seed-turn-width-20261216/baseline.csv).
Each workload has two four-round comparisons of the same TorrentNG and
rTorrent binaries. The second comparison repeats the same four request seeds,
with a different mix of accompanying treatments. The rows are repeated
observations on one VM. CPU cost is total payload CPU divided by total
verified GiB. The other figures are medians. PSS change is the median
of paired differences in percent.

| Workload | Client | CPU-s/GiB | MiB/s | Peak PSS MiB | Peak RSS MiB | PSS vs rTorrent | Worst peer p99 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Warm | TorrentNG | 1.154 | 479.5 | 9.847 | 10.740 | +9.9% | 5.7 |
| Warm | rTorrent | 2.218 | 223.4 | 8.969 | 11.799 | — | 18.5 |
| Shared cap | TorrentNG | 9.156 | 15.99 | 10.682 | 11.566 | +9.8% | 277.7 |
| Shared cap | rTorrent | 2.559 | 15.95 | 9.518 | 12.305 | — | 1,000.6 |

Against the [earlier absolute targets](seed-baseline-20261216.md),
warm PSS finished 13 KiB below 9.86 MiB and capped PSS finished
43 KiB above 10.64 MiB. Four of eight individual runs met each
target. The first capped series met the threshold at 10.604 MiB.
The second missed it at 10.682 MiB. Only one of the sixteen warm
and capped PSS observations came within 2% of rTorrent. RSS favored
TorrentNG in all sixteen.

For this comparison, run `python3 scripts/run_compact_seed.py --group-blocks 8 build`
using the transfer-only packed directory. The ordinary service defaults
and the launcher's selective wake policy are unchanged. The
[comparison instructions](../seed-efficiency-pipeline.md) cover both
the saved build and the same executable under two policies.

## First rotation against the saved binary

The current control and saved build use the same launch settings.
The first rotation also includes the evicted-file workload.
Each entry below is the median of four sampled process peaks in MiB.
The last columns use the median of within-round ratios, which can
differ from ratios of column medians.

| Workload | Current PSS | Saved PSS | rTorrent PSS | Current RSS | rTorrent RSS | PSS vs saved | PSS vs rTorrent |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Warm | 9.847 | 9.664 | 8.950 | 10.740 | 11.789 | +1.9% | +9.8% |
| Shared cap | 10.604 | 10.431 | 9.518 | 11.496 | 12.340 | −0.7% | +9.2% |
| Evicted | 9.789 | 9.608 | 8.888 | 10.682 | 11.713 | +1.7% | +9.9% |

In this first rotation all three paired PSS medians were within 2% of the saved build.
None of the twelve individual PSS pairs came within 2% of rTorrent.
RSS favored TorrentNG in all twelve. PSS accounts for each process's
share of shared pages. RSS includes all those resident pages. Report
both values and keep an absolute target as well as the [paired comparisons](../../certification/reports/seed-turn-width-20261216/memory.csv).

For the shared cap, peak anonymous memory was 3.865 MiB against
rTorrent's 2.594. File-backed PSS was 6.742 MiB against 6.924.
For warm transfers the anonymous figures were 3.428 and 2.645,
and file-backed PSS was 6.421 and 6.306. The peaks are sampled
independently. Further code placement work alone would have to save
almost a MiB to offset the anonymous-memory difference.

## Why the eight-block handoff missed

The automatic rate scheduler can plan a turn of sixteen 16 KiB
blocks. The small storage profile splits it after eight. The waiting
peer discarded a funding time that required sixteen requests and
immediately retried the rate tree. Another retry followed when credit
arrived. The [earlier shared-refill study](seed-refills-20261216.md) used a wider group.

[The change](https://github.com/snapetech-org/TorrentNG/commit/762f8ec8777408751de9ca4a68518b65ce164b46)
calculates both deadlines under the same rate-tree lock, after charging
the preceding peer. Only a group of exactly eight full blocks can use
the shorter time when the scheduler expects a wider group. Short tails
and mixed lengths still ask the tree immediately. The deadline never
reserves bytes. The peer checks both rate limits again before sending.
The paused-clock tests exercise both widths with cancellation, refunds,
peer removal and a live limit change.

Each cell below sums four instrumented 64 MiB transfers. Each row
uses one physical executable for both settings. The last two columns
divide retries by waits. They distinguish a cheaper wait from a change
in the number of groups served.

| Build and width | Selective retries | Shared retries | Selective per wait | Shared per wait |
| --- | ---: | ---: | ---: | ---: |
| Saved, 8 | 4,043 | 4,062 | 2.00 | 2.00 |
| Current, 8 | 3,761 | 2,061 | 1.95 | 1.03 |
| Saved, 16 | 2,127 | 1,096 | 1.97 | 1.05 |
| Current, 16 | 2,088 | 1,100 | 1.98 | 1.07 |

Confidence is high in the retry reduction in these
[diagnostics](../../certification/reports/seed-turn-width-20261216/wake_totals.csv).
The following scored tests disable diagnostic logging.

## What happened to CPU and throughput

Aggregate CPU divides all payload CPU seconds by all delivered GiB.
The other columns use medians. The p99 column takes the highest
per-peer request p99 within a run. Lower values are better for CPU,
memory and latency. Small differences around the cap reflect the
measurement window and initial credit.

| Workload and policy | CPU-s/GiB | Aggregate CPU-s/GiB | MiB/s | Peak PSS MiB | Worst peer p99 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Warm, selective | 1.131 | 1.132 | 505.16 | 9.847 | 5.8 |
| Warm, shared | 1.607 | 1.724 | 373.28 | 9.892 | 23.0 |
| Warm, saved | 1.175 | 1.115 | 417.92 | 9.664 | 7.5 |
| Warm, rTorrent | 2.495 | 2.345 | 217.25 | 8.950 | 30.4 |
| Capped, selective | 7.568 | 7.450 | 16.01 | 10.604 | 249.6 |
| Capped, shared | 8.411 | 7.925 | 16.10 | 10.788 | 220.1 |
| Capped, saved | 5.101 | 7.289 | 16.10 | 10.431 | 191.5 |
| Capped, rTorrent | 2.159 | 2.289 | 15.96 | 9.518 | 979.7 |
| Evicted, selective | 2.599 | 2.911 | 275.09 | 9.789 | 19.5 |
| Evicted, shared | 2.275 | 3.291 | 333.13 | 9.710 | 16.2 |
| Evicted, saved | 1.461 | 1.765 | 461.99 | 9.608 | 12.9 |
| Evicted, rTorrent | 1.860 | 2.487 | 404.39 | 8.888 | 33.8 |

The two current policies used the same file. The saved build is a
separate executable. Under the cap, shared refills reduced voluntary
runtime-worker context switches from 20,297 to 16,368 per GiB.
Yet [runtime CPU](../../certification/reports/seed-turn-width-20261216/threads.csv)
rose from 6.112 to 6.395 s/GiB, and disk-worker CPU from 1.313 to
1.481. Storage workers handled [11,678 cached blocks](../../certification/reports/seed-turn-width-20261216/reads.csv)
with shared refills versus 6,138 with selective wakeups. Neither
recorded a worker miss. One dispatch can cover multiple blocks.
The counters show where the work ran. They cannot establish what caused the shift.

In this first rotation the shared mode cost 6.4% more aggregate CPU under the cap, with two
wins in four pairs. It exceeded both absolute PSS targets. Leave it
experimental. In the two uncapped tests the shared rate path cannot
explain the differences between the same-file launches. Those
differences measure how much spread to expect when reading these results.

## Repeatability and receiver pacing

Two shorter 64 MiB tests disagree on shared refills. In the first,
two private copies each ran both policies. Across the eight
[same-file pairs](../../certification/reports/seed-turn-width-20261216/repeats.csv)
shared refills used 22.7% less aggregate CPU. The median paired CPU
change on the first copy was +14.3% and on the second it was −36.1%.
Shared refills won four of eight CPU pairs and only one PSS pair.
In the second test, all policies used one executable.

| Short trial | Aggregate CPU-s/GiB | Median peak PSS MiB | Median worst-peer p99 ms |
| --- | ---: | ---: | ---: |
| Selective | 7.839 | 10.205 | 172.5 |
| Single deadline | 8.470 | 10.311 | 191.1 |
| Shared | 15.059 | 10.596 | 263.9 |
| rTorrent | 2.485 | 9.402 | 1,964.9 |

Shared refills lost all four CPU and PSS pairs to selective wakeups
here. Single deadlines won one CPU pair. The reversal is a reason
to avoid predicting CPU savings from retry counts. It also rules
out treating the best run on either copy as a stable baseline.

The stronger clue came from moving the rate limit. We used the same
eight-block selective binary for TorrentNG throughout. With the cap
on the server, four peers could each accept up to 64 MiB/s. With the
cap off, each receiver paced itself at 4 MiB/s. Both arrangements
target 16 MiB/s in total. Each round interleaved both clients under
both conditions with the same warm fixture and request seed.

The two CPU columns give aggregate **daemon CPU-s/GiB** under each
arrangement. The change column compares server-limited to receiver-paced
CPU within each client. The final two columns give medians in the same
order, server first. Full speed includes connection setup. P99 uses the
worst peer. The longer run checks sensitivity to initial quota and
first-byte timing.

| Total payload | Client | Server CPU | Receiver-paced CPU | Paired server CPU change | Server CPU lower | Full MiB/s | Worst peer p99 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 64 MiB | TorrentNG | 6.145 | 5.001 | +21.1% | 0/4 | 16.39 / 15.92 | 233 / 144 |
| 64 MiB | rTorrent | 2.070 | 5.175 | −56.4% | 4/4 | 13.89 / 15.94 | 1945 / 155 |
| 256 MiB | TorrentNG | 10.863 | 9.409 | +37.5% | 1/4 | 15.88 / 15.97 | 296 / 243 |
| 256 MiB | rTorrent | 2.829 | 8.276 | −62.7% | 4/4 | 15.27 / 15.98 | 1050 / 318 |

In the short trial, rTorrent's first server-limited payload run
reached 20.64 MiB/s. The full-window median was 13.89 MiB/s. With
256 MiB the full-window medians were 15.27 MiB/s for rTorrent and
15.88 for TorrentNG under the server cap, and 15.98 and 15.97 with
the receivers setting the pace.

Across the two trials, rTorrent used less CPU with its own throttle
in all eight pairs. TorrentNG used more in seven of eight. For the
longer trial the server-capped to receiver-paced CPU ratio ranged from
0.34 to 1.84 for TorrentNG and 0.24 to 0.45 for rTorrent. The longer
receiver-paced test put TorrentNG 13.7% above rTorrent in total CPU,
with two CPU wins each. The shorter one put it 3.4% below on aggregate,
with only one CPU win. The two clients were much closer when the
receivers set the pace. The [per-round results](../../certification/reports/seed-turn-width-20261216/pacing_pairs.csv)
include both directions and all four rounds.

Changing who sets the pace also changes request arrivals, credit bursts,
backpressure and socket readiness. The result does not identify a single
function as the cause. In the longer trial, TorrentNG's runtime worker
made 20,472 voluntary context switches per GiB with the server cap and
57,930 when the peers limited themselves. Its CPU cost nevertheless
rose from 7.56 to 8.72 s/GiB under the server cap. Counting wakeups
alone is a poor way to predict total CPU.

One [process counter](../../certification/reports/seed-turn-width-20261216/pacing.csv)
moved consistently. In the short trial, Linux charged TorrentNG 23,892
write calls per GiB under the server cap and 9,288 under receiver
pacing. In the longer trial it recorded 24,246 and 10,257 while read
calls were 65,369 in both. These are process-wide `syscw` and `syscr`
counts. Some socket operations bypass them. rTorrent recorded zeros
despite delivering the entire payload. The host denied system-call
tracing, so we checked TorrentNG's own frame and write events separately.

In the [logged write trials](../../certification/reports/seed-turn-width-20261216/write_probes.csv),
two labels launched the same executable twice under each policy for
four observations per policy. Both delivered 256 MiB in total.

| Delivery | Ready groups | Full eight-block groups | Vectored write attempts | Rate waits | Grant retries | Receive wakes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Server cap | 2,110 | 2,024 | 2,110 | 1,998 | 3,960 | 2,845 |
| Receiver pacing | 2,069 | 2,021 | 2,069 | 0 | 0 | 15,334 |

The logged attempts differed by 2%. Each ready group completed with
one recorded attempt. The instrumented launches exclude other process
writes from that count. They also change scheduling and cannot be
subtracted directly from the uninstrumented process counters. There
is little evidence here for spending another iteration merging payload
writes. The destination of the extra process writes remains unknown.

### Next CPU experiment

**Moderate confidence in this direction.** On a host with per-thread
system-call accounting, split writes between peer sockets, runtime
notifications, diagnostics and other descriptors. Record total thread
CPU alongside the counts and repeat cases 17 and 19. This separates
the cost of a notification from how often it occurs.

The [rTorrent source comparison](seed-turns-20261215.md) shows a
writable peer draining ready work until it runs out of quota. Moving
rTorrent's throttle tick to 100 ms in that study raised median paired
CPU by 14.4%. Timer cadence explains only part of the difference.
An experiment worth running is to let one scheduler distribute funded
work to ready peers in a bounded pass. Today each peer can wake, check
credit again, schedule storage and re-enter the socket loop separately.
The new deadline removes one check but still leaves those transitions.

Keep the same eight-block memory budget. Preserve per-peer fairness,
rate changes, cancellation and refunds for unsent data. Reject the
candidate if it only shifts CPU onto disk threads, if it loses the
warm advantage or if it buys throughput by stretching peer latency to
rTorrent's level. Compare aggregate CPU and paired CPU on the sustained
case, and hold a separate limit on absolute and relative PSS.

## Training the executable on a native listing and recheck

The preceding study found that a first API call and a recheck bring
additional executable pages into memory. [The new training option](https://github.com/snapetech-org/TorrentNG/commit/3ffcd92683927ebe18725a6c900337441db95ff1)
adds a native list and a verified 32 MiB recheck in each training pass.
The extra process must leave the original payload intact, return to
seeding and account for exactly 32 MiB of backend reads. The training
tool checks for a single fresh nonempty profile and verifies the hashes
before keeping the new executable. No extra work runs in the daemon.

The Rust build inputs, ordinary binaries and input planners matched
by SHA-256. The two independently collected orders contain 7,687 and
8,036 functions. The second adds 353 names and omits four. The transfer
profiles were collected anew. These trials test the two resulting
layouts. Rebuilding again may produce another order.

To measure first use, each daemon loaded a fresh 64 MiB fixture via
the compatibility API. We optionally listed the seed through the
native API, triggered a full recheck, verified exactly 64 MiB of
backend reads and checked the complete upload against the fixture hash.
Both layouts used one glibc arena, scoped anonymous verification
buffers and startup text release. The phase driver uses its normal
upload settings. This test measures resident pages at named phases,
separately from the peak samples in the transfer benchmarks.

| Recheck API | Listed first | PSS after recheck, base → trained | PSS after upload, base → trained | Median paired change after upload | Lower in |
| --- | --- | ---: | ---: | ---: | ---: |
| Native | No | 11.56 → 9.41 MiB | 11.70 → 9.63 MiB | −2.04 MiB | 4/4 |
| Native | Yes | 11.89 → 9.51 MiB | 12.08 → 9.76 MiB | −2.31 MiB | 4/4 |
| qBittorrent-compatible | No | 10.74 → 9.66 MiB | 10.87 → 9.88 MiB | −1.00 MiB | 4/4 |
| qBittorrent-compatible | Yes | 11.79 → 9.63 MiB | 11.98 → 9.88 MiB | −2.10 MiB | 4/4 |

In all sixteen [initial pairs](../../certification/reports/seed-turn-width-20261216/path_pairs.csv),
the saving survived the upload. The paired changes in the main
executable mapping alone were −2.00, −2.31, −1.00 and −2.09 MiB
respectively. Before either operation, the transfer-only build
usually used less memory. This is a tradeoff in when pages are used.

After a native listing, three native rechecks took 818–829 ms. Two
used the trained executable and one used the original. Those three
observations put the medians at 450 and 81 ms respectively. We
repeated the same sequence on the extracted binaries with a new
fixture and eight pairs. Median PSS after upload fell from 12.06 to 9.81 MiB,
with lower PSS in all eight pairs. Median recheck CPU went from
70 to 69 ms. Median elapsed time went from 81 to 82 ms.
The trained build finished sooner in four of eight pairs. See the
[individual observations](../../certification/reports/seed-turn-width-20261216/paths.csv).

### Does the layout improve an ordinary upload?

The two layouts used the same eight-block selective profile. Each
series also includes the earlier saved build and rTorrent. These tests
start without an explicit recheck. The short cap uses one quarter of
the data per receiver in the longer headline test.

| Workload | Layout or control | CPU-s/GiB | Aggregate CPU-s/GiB | MiB/s | Peak PSS MiB | Worst peer p99 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Warm | Transfer only | 0.986 | 1.175 | 467.41 | 9.844 | 5.7 |
| Warm | With recheck | 1.369 | 1.537 | 453.49 | 10.032 | 6.2 |
| Warm | Saved | 1.201 | 1.178 | 503.63 | 9.851 | 5.3 |
| Warm | rTorrent | 2.136 | 2.091 | 235.25 | 8.980 | 15.3 |
| Short cap | Transfer only | 11.931 | 12.177 | 16.19 | 10.501 | 295.8 |
| Short cap | With recheck | 13.530 | 12.996 | 16.40 | 10.524 | 198.8 |
| Short cap | Saved | 10.759 | 11.339 | 16.39 | 10.597 | 302.4 |
| Short cap | rTorrent | 2.470 | 2.633 | 15.93 | 9.198 | 1925.0 |
| Evicted | Transfer only | 2.080 | 2.107 | 275.94 | 9.843 | 16.1 |
| Evicted | With recheck | 2.490 | 3.660 | 251.07 | 9.724 | 17.9 |
| Evicted | Saved | 5.685 | 5.975 | 152.54 | 9.827 | 83.1 |
| Evicted | rTorrent | 2.013 | 2.765 | 274.50 | 8.902 | 28.2 |

Keep the recheck-trained layout optional. It used 2.47% more PSS
in the median warm pair against the transfer-only layout and lost all
four warm memory pairs. It lost three of four CPU pairs on each of
the three workloads. Aggregate CPU also went up in all three. The
short capped PSS difference was under 0.1%. Its post-recheck memory
saving is large enough to pursue, but making it the default would
undo the warm memory baseline the test was designed to preserve.

The transfer-only layout used less CPU and delivered higher throughput
than rTorrent in **eight of eight** warm pairs across the two series.
Confidence is high in the outcome for those measured transfers and
moderate in the direction on another host. Confidence is low for the
evicted-file ranking. Its median throughput was 275 and 276 MiB/s
on the two runs. The same saved binary went from 462 to 153 MiB/s,
and rTorrent went from 404 to 275 MiB/s. The initial apparent loss to
the saved build reversed. Do not infer a stable regression or a win
from those evicted trials.

The next layout test should hold the transfer-only function order
fixed and append the additional recheck functions together. Measure
both the single-purpose transfer peaks and the resident pages left
behind in a mixed session. Code alignment and link order may still
affect the ordinary path, so the warm and capped checks remain
independent of the recheck outcome.

## Method, provenance and checks

Each scored arm starts a fresh Linux process. The guest used Linux
6.18.64 x86-64. Clients ran sequentially on logical CPUs 1–4.
Receivers used CPUs 5–8 and verified deterministic payload hashes.
The comparisons used the same locally built rTorrent and Rakshasa
libtorrent 0.16.28 as the [previous study](seed-baseline-20261216.md).
The independent peer checks use the separate libtorrent-rasterbar project.

- Warm uses a 512 MiB resident file and a single receiver with 64
  outstanding requests. Evicted starts with none of the 96 MiB file's
  pages resident. Both use the same 1,024 MiB/s receiver ceiling.
- The shared cap is 16 MiB/s across four peers. Each has 32 requests
  in flight and receives 64 MiB in the longer trial or 16 MiB in the
  short trial. All issue individual requests in randomized order.
- Each scored comparison has four rounds of four launches with each arm
  appearing in every slot and preceding each other arm twice. The
  pacing comparisons rotate the four client and workload combinations
  together. Request seeds change between rounds. The separate API
  controls balance launch positions using randomized rotations.
- The benchmark copies private executables in 4 KiB writes and checks
  SHA-256. Current selective and shared arms share a file in the main
  comparisons. Distinct copies in the repeat are labeled A and B.
  Warm and evicted runs record file reads after 4 MiB of payload.
- Payload CPU and speed cover the first through last payload samples.
  Full columns include connection setup. PSS and RSS are sampled every
  125 ms and at completion. They cover the daemon process. Receivers,
  kernel socket buffers, system file cache and shorter unsampled peaks
  are outside those measurements.

The [build identities](../../certification/reports/seed-turn-width-20261216/builds.csv)
include the saved executable from [e1b996b](https://github.com/snapetech-org/TorrentNG/tree/e1b996b2e143b33fb5385791e3e47545c38977bb)
and two new compact links. Rust 1.100.0 built the locked release targets.
Each new link used four LLVM BOLT 19 instrumentation partitions and
packed relative relocations. The linker warned about three external
symbols, `__floattidf`, `__udivti3` and `round`. Only local definitions
are eligible for ordering. See [profiles.json](../../certification/reports/seed-turn-width-20261216/profiles.json)
for the seeds, digests, labels and launch settings.

The scored comparisons cover 160 daemon launches and 31 GiB of
verified payload, including the two interleaved pacing studies.
The [individual runs](../../certification/reports/seed-turn-width-20261216/launches.csv)
and [pacing runs](../../certification/reports/seed-turn-width-20261216/pacing_launches.csv)
are disjoint. See the [medians](../../certification/reports/seed-turn-width-20261216/medians.csv),
[paired changes](../../certification/reports/seed-turn-width-20261216/comparisons.csv)
and [aggregate costs](../../certification/reports/seed-turn-width-20261216/aggregate.csv).
The 32 retry diagnostics, eight logged write probes, 48 recheck probes and ten
[peer controls](../../certification/reports/seed-turn-width-20261216/controls.csv)
are separate. The peer controls cover fragmented and single requests,
half-close, stalls, simultaneous starts and late joins. The live global
and torrent limit changes each included 48 cancellations with no late
replies. The refill cases saw six late replies among 28 cancels.
Cancellations can race a response already in flight.

[Local verification](../../certification/reports/seed-turn-width-20261216/qualification.json)
included 1,648 Rust tests across seven packages, two intentional skips,
206 Python tests, formatting and Clippy with warnings denied. The current
compact binary with shared refills passed 11 tests with each of libtorrent 2.0.11 and
2.1.3. These runs use local unencrypted TCP. Physical storage, many
torrents, WAN traffic and encrypted peers require separate qualification.
