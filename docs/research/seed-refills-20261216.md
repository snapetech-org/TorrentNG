# Shared upload refills, 16 December 2026

**rTorrent won on CPU and peak proportional memory in every round of
the final capped comparison. TorrentNG responded sooner in every round.**
The lowest median CPU among the three TorrentNG policies was 4.51
CPU-s/GiB versus 2.35 for rTorrent. Worst-peer p99 ranged from 170
to 201 ms across the three TorrentNG medians versus 983 ms for rTorrent.

Keep the new refill and progress policies experimental. Shared refills
alone helped in three of four matched rounds but cost more CPU in total.
The combined settings saved 35.6% in a separate two-copy crossover
and then lost on the same-file retest. Those outcomes are too variable
for a default change. Confidence is high in the recorded results,
moderate in the direction of the capped latency advantage on this
workload, and low in a general CPU saving.

## What rTorrent does differently

In the [libtorrent revision used by rTorrent](https://github.com/rakshasa/libtorrent/tree/392030e0fddbe4e423d059d9322382cf44aaaaf6),
[PeerConnectionBase](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/protocol/peer_connection_base.cc)
keeps the current piece while requests stay on it. For plaintext it writes
from chunk slices backed by [file mappings](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/data/socket_file.cc).
An exhausted peer leaves write polling. A [shared quota tick](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/net/throttle_internal.cc)
distributes credit based on elapsed time, and the
[scheduler](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/torrent/system/scheduler.cc)
rounds its next tick up to a whole second. This is consistent with the
roughly one-second p99 for capped rTorrent. The timer's individual
contribution to the CPU difference has not been measured.

TorrentNG still has to approve requests, fund both rate limits, validate
file reads, send in order and account for partial transfers. Three changes
targeted the time between these operations.

- The normal peer loop drops obsolete coalescing and progress timers.
  A new timer registers only if its branch gets polled. A paused-clock
  test polls the losing branch and checks that cancellation removes its
  wakeup. A second test covers rearming.
- Experimental shared refills give one waiting peer a deadline that can
  fund up to three turns. This applies only to an eligible small swarm
  with multiple parked peers and insufficient credit for the next group.
  The added delay is capped at 31.25 ms. Each peer rechecks the live limits
  and fairness order. Cancellation, peer removal, refunds and a limit change
  can interrupt a wait.
- Experimental windowed progress keeps the per-send byte count and
  batches notifications to the torrent task. An eligible complete TCP
  seed can report at 1 MiB or 200 ms per peer. Ratio and idle limits
  request immediate accounting. A seed time limit uses the ordinary
  64 KiB or 25 ms threshold. These are scheduling thresholds.

The [reproduction commands](../seed-efficiency-pipeline.md#test-shared-refills-and-upload-progress)
cover both switches. Neither is enabled by default.

## Four peers sharing a 16 MiB/s cap

Each peer requested 64 MiB in random 16 KiB blocks with up to 32 requests
outstanding. The cap applied to the sum of the four streams. Each receiver
had a 64 MiB/s ceiling. The file was resident before transfer.

### Isolate the refill change

The final Linux kit used one private executable file for all three
TorrentNG arms. Each arm and rTorrent ran in each launch position once.
Every pair ran in both orders twice. The primary comparison kept
the ordinary progress threshold and varied only the refill policy.

| Policy | CPU-s/GiB | MiB/s | Peak PSS, MiB | Worst-peer p99, ms |
| --- | ---: | ---: | ---: | ---: |
| Selective | 4.530 | 16.101 | 11.03 | 170.1 |
| Shared refill | 4.506 | 16.102 | 11.68 | 182.2 |
| Shared refill and wider progress | 6.726 | 16.103 | 11.73 | 201.0 |
| rTorrent | 2.354 | 16.965 | 9.30 | 983.0 |

| Round | Selective CPU-s/GiB | Shared CPU-s/GiB | Combined CPU-s/GiB | rTorrent CPU-s/GiB |
| --- | ---: | ---: | ---: | ---: |
| 1 | 4.13 | 9.48 | 8.41 | 2.22 |
| 2 | 6.44 | 5.47 | 4.48 | 2.73 |
| 3 | 4.93 | 3.55 | 5.22 | 2.11 |
| 4 | 3.40 | 2.97 | 8.23 | 2.49 |

Shared refills used 13.9% less CPU in the median pair versus selective
wakeups. Summing the same four equal-sized transfers gives **13.6% more
CPU**, driven by the first round. Peak PSS rose in every pair. The
combined policy increased CPU 54.8% in the median pair and 39.4% in
total. It had worse request p99 than either individual policy in all
four rounds. This failed to reproduce the crossover win below.

Against rTorrent, shared refills used 84.4% more CPU and 24.7% more
PSS, with 81.6% lower worst-peer p99 in the median pair. rTorrent
exceeded the nominal cap over some finite measurement intervals. The
median rate including first-byte wait was 16.66 MiB/s for rTorrent
and 16.09 MiB/s for shared refills. These rate differences cannot
establish uncapped capacity.

The worker counters help explain the reversal. In the first shared
run 6,930 blocks hit the worker cache-only path. The selective run saw
1,638 such hits. Disk worker CPU was 3.36 versus 0.39 CPU-s/GiB.
All 16 daemons reported zero process read bytes from storage during
the measured interval. In the fourth shared run 3,507 worker hits
cost only 0.45 CPU-s/GiB. Worker count alone cannot predict CPU.

### Repeat on two executable copies

The [previous study](seed-turns-20261216.md) saw an apparent gain from
single-turn deadlines disappear under a crossover. Here each copy of the
same compact executable ran both the selective policy and shared refills
with windowed progress. Each label occupied every launch position once.
Each copy saw the two policies in both orders twice. The four arms used
the same request seed within each round.

| Round | CPU ratio on A | CPU ratio on B | Combined CPU ratio | Combined speed ratio |
| --- | ---: | ---: | ---: | ---: |
| 1 | 1.6980 | 0.5587 | 0.9152 | 0.9996 |
| 2 | 0.4278 | 0.2861 | 0.3441 | 1.0205 |
| 3 | 0.4052 | 0.3541 | 0.3805 | 1.0013 |
| 4 | 0.9987 | 0.8171 | 0.9083 | 0.9959 |

The combined ratios use the sum of both CPU times or the inverse of
the sum of elapsed times for equal payloads. The [paired results](../../certification/reports/seed-refills-20261216/crossover.csv)
show **35.6% lower CPU per GiB** in the median round and a 0.05%
throughput gain. Seven of eight individual comparisons used less CPU.
On the first copy in the first round the combined setting cost 69.8%
more CPU. Summing all CPU seconds gives a 45.5% reduction.

Across copies, median paired driver CPU fell 34.5% and voluntary driver
switches per GiB fell 17.5%. Average peak PSS rose 0.5% in the median
pair. Worst-peer p99 moved in opposite directions across rounds.
The [per-round costs](../../certification/reports/seed-refills-20261216/crossover_costs.csv)
show a material imbalance in **whole-device** writes. Selective runs
saw more writes in every round, including a 2,059 MiB observation.
These include unrelated writers. The compact trial also saw more
CPU steal in three rounds. All observations remain in the results.
No CPU time has been subtracted for either effect.

### Separate executable copies and links

The initial four-way comparison used a different private copy per arm.
The ordinary and compact links were built from the same runtime sources.
The compact link orders functions and packs relative relocations.

| Policy | CPU-s/GiB | MiB/s | Peak PSS, MiB | Worst-peer p99, ms |
| --- | ---: | ---: | ---: | ---: |
| Compact, selective | 7.413 | 16.102 | 11.05 | 178.5 |
| Compact, both | 3.688 | 16.103 | 11.46 | 184.1 |
| Ordinary, both | 5.526 | 16.101 | 18.32 | 191.4 |
| rTorrent | 2.534 | 15.997 | 10.58 | 1009.0 |

The combined compact arm used 37.4% less CPU per GiB than the selective
arm, with a 12.2% increase in worst-peer p99. Against rTorrent it used
39.8% more CPU and 8.3% more PSS, with 82.1% lower worst-peer p99.
Its median slowest first response was 30.6 ms versus 686.6 ms.
The small payload rate difference reflects pacing, initial credit and
measurement boundaries. The first and fourth selective runs overlapped
850.7 MiB and 125.0 MiB of device writes, respectively.

The [CPU breakdown](../../certification/reports/seed-refills-20261216/execution.csv)
averages equal payloads within this first comparison. Combined TorrentNG
spent 3.72 CPU-s/GiB, including 3.02 on the runtime driver and 0.67
on storage threads. rTorrent spent 2.63 total and 2.62 on its main
thread. Its separate disk thread used less than 0.01. Mapped reads
can still cost CPU on the main thread. Across these same transfers
the process user/system split was 1.62/2.10 versus 0.41/2.21.
Those tick-based splits are approximate and overlap the thread totals.
Eliminating disk worker CPU alone would still leave a gap here.

## Short transfers and cache behavior

The four-way ordinary-link screen used separate private copies with
16 MiB per peer and the same cap. The two policies were independently
enabled or disabled.

| Policy | CPU-s/GiB | MiB/s | Peak PSS, MiB | Worst-peer p99, ms |
| --- | ---: | ---: | ---: | ---: |
| Selective | 3.160 | 16.412 | 17.61 | 155.9 |
| Wider progress | 4.036 | 16.411 | 17.88 | 164.3 |
| Shared refill | 2.189 | 16.414 | 17.75 | 170.1 |
| Both | 2.510 | 16.419 | 17.86 | 176.5 |

For each round, sum the two CPU costs with one option enabled and
divide by the two with it disabled. These [marginal changes](../../certification/reports/seed-refills-20261216/factors.csv)
gave a median **32.4% decrease** for refill grouping, with lower CPU
in all four rounds. P99 rose in three rounds. Wider progress reporting
alone had mixed results. Holding ordinary progress fixed, shared refills
saved 41.3% CPU yet raised p99 10.6% in the median pair.

A second comparison varied what happens after the first slow, successful
cache-only scatter read. Both arms used one compact executable with
shared refills and windowed reporting. Sending just one group to
workers before retrying, instead of sixteen, reduced CPU 54.8% across
four warm pairs. Worst-peer p99 fell 23.8%. In two single-peer
file-eviction pairs it **increased** CPU by 23.0%. Both modes keep
the same response to repeated slow reads or a cold miss. Only two
eviction pairs were run, and peer count and payload size also changed.
Keep the shorter pause opt-in. See the [read counters](../../certification/reports/seed-refills-20261216/reads.csv).

## Single-peer and untuned checks

The warm test used 512 MiB, random requests, 64 outstanding blocks,
a 1,024 MiB/s receiver ceiling and no server cap. All TorrentNG arms
here requested executable page reclaim. The previous compact executable
was included as a control.

| Policy | CPU-s/GiB | MiB/s | Peak PSS, MiB | Worst-peer p99, ms |
| --- | ---: | ---: | ---: | ---: |
| Previous compact, selective | 1.959 | 349.569 | 9.85 | 14.7 |
| Compact, selective | 2.720 | 266.807 | 9.90 | 49.3 |
| Compact, both | 2.019 | 277.622 | 9.74 | 25.1 |
| rTorrent | 1.870 | 306.618 | 10.06 | 32.1 |

The combined settings used 5.7% more CPU per GiB than rTorrent in
the median pair, or 1.6% more by total CPU. They used 3.1% less PSS
and delivered 8.3% less throughput. They beat rTorrent on memory
in all four rounds and on CPU in two. The earlier four-metric win
did not reproduce reliably, even with the previous executable.
Refill grouping cannot help an unthrottled single peer. The two
compact versions differ in runtime code and layout.

In the separate 96 MiB eviction test the OS reported zero resident file
pages before every transfer. TorrentNG recorded about 96 MiB of process
reads and rTorrent about 88 MiB. Combined TorrentNG used 1.74 then
7.96 CPU-s/GiB. rTorrent used 2.54 then 2.17. Filesystem eviction
does not establish that physical storage was cold.

With all tuning disabled the current ordinary release used 26.3%
more CPU in the median short capped pair. Each executable won two
rounds. The current binary saw more CPU steal in all four pairs.
The single-peer uncapped comparison used 1.8% more CPU and ran 6.9%
slower in the median pair.

We repeated both workloads using [two fresh copies per build](../../certification/reports/seed-refills-20261216/duplicates.csv).
Each round sums CPU and elapsed time over equal payloads for a build
before comparing. The capped result changed direction. The current
build used 18.5% less CPU in the median pair and beat the previous
build in all four rounds. Two byte-identical copies of the previous
build differed by up to 148% in a single round.

The untuned single-peer repeat was less reassuring. The current build
used 14.3% more CPU and ran 6.6% slower in the median pair. It lost
three CPU pairs and two speed pairs. Identical copies of the current
executable also diverged by over 50%. Treat this as a possible
regression. The ordinary comparison includes code layout changes
and cannot isolate the timer change. Recheck on dedicated hardware
before attributing a gain to timer cancellation.

## Where the time went

Linux software task-clock samples covered user mode on the daemon's
existing threads during the receiver operation, including verification.
The period was 112,357 ns. The earlier ordinary binary ran three longer
capped transfers per configuration. Two additional short captures
checked the sampler. The [profile groups](../../certification/reports/seed-refills-20261216/profile.csv)
use first-match symbol categories and module fallbacks. Of 6,701 tuned
TorrentNG samples, 11.3% fell in upload code, 10.8% in storage, 10.3%
in rate handling, 9.5% in the runtime, 8.9% in synchronization and
4.4% in timers. Of 1,599 rTorrent samples, 58.5% were in its libtorrent.
These are approximate within-program breakdowns. They exclude kernel
time and cannot be compared as raw CPU counts.

Two short [wake counter trials](../../certification/reports/seed-refills-20261216/waits.csv)
per arm isolated the change in the source of retries.

| Policy | First requests | Retries | Deadline | Signal |
| --- | ---: | ---: | ---: | ---: |
| Selective peer | 563 | 1,034 | 512 | 522 |
| Single-turn deadline | 617 | 576 | 535 | 41 |
| Shared refill | 595 | 577 | 221 | 356 |

Shared refills had 58.7% fewer deadline retries than single-turn
deadlines. Total retries were almost identical. This distinction
matters when attributing the CPU improvement.

The [worker diagnostics](../../certification/reports/seed-refills-20261216/components.csv)
used a separate instrumented build and selective wakeups in both arms.
Each arm delivered 512 MiB across two longer capped transfers.

| Counter | Ordinary progress | Wider progress |
| --- | ---: | ---: |
| Notifications | 2,106 | 512 |
| Scatter groups | 2,106 | 2,083 |
| Cache-only hits | 1,599 | 1,501 |
| Misses | 1 | 3 |
| Skips | 506 | 579 |
| Worker calls | 507 | 582 |
| Driver CPU, ms | 3,246.98 | 3,176.17 |
| Cache probe CPU, ms | 814.95 | 917.42 |
| Backoff decision CPU, ms | 0.90 | 0.89 |
| Backend polling CPU, ms | 90.39 | 69.33 |
| Completing poll CPU, ms | 10.95 | 17.30 |
| Worker CPU, ms | 615.63 | 997.93 |

Wider progress removed 75.7% of notifications. The extra worker cost
exceeded the driver saving in this sample. Decisions are inside the
probe, completing polls are inside backend polling, and both are
inside the driver. The worker clock is separate. No clock spans a
suspended future. The decision measurement is close to timer overhead.
The [individual captures](../../certification/reports/seed-refills-20261216/diagnostics.csv)
include a shorter instrumentation check that overlapped a build.
None of these diagnostic captures contribute to the performance scores.

## Correctness and scope

All [54 protocol sessions](../../certification/reports/seed-refills-20261216/controls.csv)
verified their required payloads. They cover global and torrent limits,
late joins, stalled peers, split messages, cancellations and half-close.
Each of three builds faced 166 cancellations across these cases.
The earlier deadline build sent 14 late replies, the ordinary shared
build 19 and the compact shared build 17. Some controls cancelled a
request only after the first response, when bytes could already be queued.
The first two groups overlapped compilation and are correctness checks.

A [separate live cancellation comparison](../../certification/reports/seed-refills-20261216/churn.csv)
alternated the policies on the compact executable. The selective policy
sent three late replies for 256 cancellations. The combined policy sent
none for 256. Every required block was correct. This small test cannot
establish a zero late-reply rate.

The [16 live accounting checks](../../certification/reports/seed-refills-20261216/progress.csv)
observed exactly 65,536 bytes after four verified blocks, an idle limit
edit and removal, and either a pause or a disconnect. With windowed
reporting, an initial single block became visible after 201.7–204.3 ms
through the native API. With ordinary reporting the range was
30.2–37.1 ms. Under an idle limit the next block appeared in
0.57–0.96 ms in native detail and 750.9–755.9 ms through the cached
compatibility list. These figures include polling overhead. The latter
measures TorrentNG's qBittorrent-compatible API, not a second client.

[Qualification](../../certification/reports/seed-refills-20261216/qualification.json)
covered seven Rust packages. The ordinary configuration passed 1,639
tests. The build with seed diagnostics and seed mmap passed 1,647.
Each skipped two explicitly ignored tests. Formatting, Clippy with
warnings denied and 189 Python tests passed. Independent libtorrent
2.0.11 and 2.1.3 bindings each passed all 11 library and seeding tests
on the earlier ordinary binary and the final compact binary. The 2.1
bindings warned about deprecated file access in the library helper.
The extracted Linux kit passed checksum and three-client smoke tests.
Those three transfers are outside the study. The offline verifier
rejected 45 damaged records or groups.

The archive contains 247 verified sessions. The
[scored sessions](../../certification/reports/seed-refills-20261216/sessions.csv)
cover 146 transfers and 36,800 MiB of verified data.
Other sessions comprise 11 sampling runs, 12 instrumented transfers
and 78 controls. A workspace restart interrupted an early build.
The sampling runs, one short instrumentation check and the first
two groups of 18 controls predate the restart. All scored comparisons
used the later Linux 6.18.64 x86-64 guest with nine virtual CPUs
and local ext4. The daemon used CPUs 1–4, the harness used CPUs 5–8,
and analysis used CPU 0. The guest was shared. Compilation stayed
outside the scored trials. The tests used private loopback and
generated single-file v1 torrents. No public trackers were involved.

The [build records](../../certification/reports/seed-refills-20261216/builds.json)
identify the two links, release controls, rTorrent 0.16.28 and its
libtorrent 0.16.28. The final ordinary link matched the daemon SHA-256
from the earlier shared-refill build. All 7,687 ranked local functions
matched the compact executable. The linker reported three external
references outside that order. The tuned runs used one glibc arena,
scoped verification buffers, 16-block scatter reads, hybrid cache-only
reads, slow-hit confirmation unless varied, demand prefetch, a 16-frame
receive threshold, overlapping refills and selective or shared wakeups.
The single-peer tuned runs additionally requested executable page reclaim.
The compact binary requires a loader supporting packed relative relocations.

Each transfer used a new daemon. Request order varied by round and
matched within a round. Launch order rotated. The isolated and
duplicate trials also balanced every pair's precedence. CPU is the
daemon's process CPU during the payload interval divided by verified
GiB. PSS is sampled peak proportional set size. P99 is the largest
of the peers' separate 99th percentile request times. Full intervals
include the wait for first data. Tables use [per-client medians](../../certification/reports/seed-refills-20261216/medians.csv).
Percentages use [median within-round ratios](../../certification/reports/seed-refills-20261216/comparisons.csv)
unless explicitly labelled. A median ratio may differ from a ratio of
medians. Four rounds cannot establish a narrow confidence interval.
No result here establishes a lead on a physical NAS, a public swarm,
encrypted traffic, or many simultaneous torrents.

## Next decision

Prioritize the handoff between warm reads and the socket loop. Across
the two longer diagnostic arms, 1,085 of 1,089 worker calls followed
a skipped probe. Only four followed a failed probe. All 82 slow hits
used at least 1 ms of measured thread CPU. Merely ignoring scheduling
pauses would not have removed these observations.

Test a bounded early return to inline reads after a worker proves
that a whole group on the **same file and generation** is resident.
Earlier file feedback offered bursts of retries. Limit the new test
to a single retry after a slow success, with no extra prefetch,
no retry after an actual miss and no override for remote mounts.
Keep identity checks, per-peer grants and cancellation. Record
worker service time separately from dispatch and wake delay.

Require a repeat on a quiet physical host with the baseline duplicated,
followed by cold-file, stalled-peer and multi-torrent controls before
changing defaults. Compare total CPU as well as the typical pair.
Keep the current short response times as a separate target.
