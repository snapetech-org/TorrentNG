# Seeding from cache without waking a worker for every group

15 December 2026

**On warm ext4, the compact TorrentNG build used less CPU than
stock rTorrent in all ten 512 MiB pairs.** Median paired CPU cost
fell 41.7%. Throughput was higher in nine pairs and worst-peer p99
was lower in nine. Both losses occurred in round nine. Peak
proportional memory use was higher in every round. This is an
experimental Linux configuration. These results do not describe
the default daemon or establish an overall win.

| 512 MiB random, one receiver | TorrentNG | rTorrent | TorrentNG wins | Median paired change | 95% interval for ratio |
| --- | ---: | ---: | ---: | ---: | ---: |
| CPU seconds per GiB | 1.47 | 2.69 | 10/10 | −41.7% | 0.340–0.870 |
| Throughput in MiB/s | 348.8 | 260.2 | 9/10 | +18.4% | 0.822–2.354 |
| Peak PSS in MiB | 10.60 | 9.56 | 0/10 | +11.1% | 1.097–1.146 |
| Worst-peer p99 in ms | 11.5 | 18.5 | 9/10 | −38.4% | 0.279–2.241 |

Confidence is **high** in the observed CPU and PSS differences on
this fixture. The simultaneous intervals for throughput and p99
include parity. Confidence is **moderate** in the direction of those
gains on this host and **low** in generalizing to other workloads.
All 20 transfers started with all 131,072 pages resident and recorded
zero backing bytes read in the payload interval.

Peak RSS went the other way, at 11.47 versus 12.35 MiB. It was lower
for TorrentNG in all ten pairs. RSS counts shared pages in full. PSS
divides their cost among processes. Anonymous memory was 3.92 versus
2.94 MiB, close to the size of the PSS gap. This makes private
allocations the next memory target. Picking RSS alone would obscure that
cost. The peak samples for individual counters can occur at different times.

Before the first receiver connected, the verified and warmed daemons
already used 10.10 and 9.16 MiB PSS respectively. Ready-state anonymous
memory was 3.63 and 2.94 MiB. Most of the PSS gap therefore existed
before payload transfer. This measurement comes after the client added
and checked the torrent. It does not describe an empty process.

TorrentNG served a median 32,355 of 32,768 blocks through cache-only
probes. Median disk-worker CPU was 0.034 seconds per GiB. Most remaining
CPU was on the runtime threads. The process counters showed 73 minor
faults for TorrentNG and 33,255 for rTorrent. The kernel CPU medians
were 0.98 and 2.32 seconds per GiB. The mapping behavior discussed in
the [earlier report](seed-drain-20261215.md) is consistent with this
difference. These counters alone cannot assign the savings to faults.

## Which memory change paid off?

The [multi-torrent probe](../../scripts/native_seed_multitorrent.py)
ran four different 32 MiB torrents with one paced receiver each.
It sampled all four active for at least 3.98 seconds and collected at
least 30 common-window samples in every run. All 64 copies verified.
Ordinary and layout-only runs used identical runtime settings.
The allocator comparison changed two things together, limiting glibc
to two arenas and using scoped anonymous verification buffers. There
was no scatter NOWAIT treatment in this test.

| Four torrents, four rounds | Ready PSS MiB | Active PSS MiB | Peak PSS MiB | Peak anonymous MiB | CPU s/GiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ordinary | 19.91 | 20.26 | 20.31 | 6.32 | 5.28 |
| Layout only | 12.58 | 12.85 | 12.98 | 6.31 | 4.31 |
| Layout plus allocator settings | 10.50 | 11.00 | 11.09 | 4.31 | 4.74 |
| rTorrent | 9.17 | 9.90 | 9.98 | 2.96 | 4.41 |

The [individual measurements](../../certification/reports/seed-handoff-20261215/multi.csv)
showed a reduction in active PSS in every pair at each step. Layout
alone reduced active PSS by a median paired 36.5%. The full combination
saved 45.8% against ordinary TorrentNG, but used 11.4% more active PSS
and 8.8% more CPU than rTorrent in the median pair. Each client delivered
about 32 MiB/s as requested. Confidence is high in the direction of the
memory change for this run and low in extrapolating the CPU numbers
to unrestricted transfers or a long-running session.

### Where the remaining memory appears

We also launched each arm four times with a single 512 MiB file and
no receivers. The [memory samples](../../certification/reports/seed-handoff-20261215/footprint_medians.csv)
cover control-interface readiness, addition and verification of the file,
and a final read to warm the file. The host sampled process memory
after each phase. TorrentNG's API and rTorrent's SCGI use different
initialization and diagnostic requests. These are observations of the
running clients under the harness.

| Median MiB | Startup PSS | Verified PSS | Warm PSS | Verified anonymous | Verified main executable code | Verified heap mapping |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Ordinary | 15.66 | 19.79 | 19.79 | 5.96 | 11.53 | 1.65 |
| Layout only | 9.33 | 12.33 | 12.33 | 5.95 | 5.25 | 1.64 |
| Layout plus allocator settings | 9.07 | 10.22 | 10.22 | 3.63 | 5.50 | 2.02 |
| rTorrent | 8.62 | 9.19 | 9.20 | 2.94 | 1.44 | 1.13 |

The layout-only change saved about 6.28 MiB of resident main code after
verification. Anonymous memory barely moved. The allocator settings
then reduced anonymous memory by 2.32 MiB. Comparing only main code
across clients is misleading because rTorrent also had 5.72 MiB of
library PSS. The compact configuration's total gap to rTorrent grew
from 0.45 MiB at startup to 1.04 MiB after file verification. A further
warm read barely moved it.

The Linux heap mapping was already about 0.95 MiB larger at startup.
After verification it was 0.89 MiB larger. Other unbacked mappings grew
from 0.43 to 0.86 MiB for this TorrentNG build and from 0.40 to 0.46 MiB
for rTorrent. These mapping groups and anonymous memory describe
overlapping sets of pages. They cannot be added together. A heap mapping
alone cannot distinguish live data from retained allocator space.

## What queue batching actually saved

The [previous experiment](seed-drain-20261215.md) found that a ready
upload can wait for a disk worker even when the file is in memory. We
measured both directions of this handoff before changing how the file
is read. Each unencrypted TCP peer can stage one scatter job until
the end of its current poll. A second job for the same queue can share
the lock and notification. Jobs keep separate capacity charges, reads,
completions and cancellation. A lone job cannot wait for another poll.
A second switch lets completions targeting the same parent share a wakeup.

On 96 MiB random tmpfs reads, queue mode paired 2,852 of 3,074 jobs
in two [diagnostic runs](../../certification/reports/seed-handoff-20261215/diagnostics.csv).
The capped four-peer test paired only 6 of 1,029 jobs. Sequential reads
submitted no scatter jobs. Wake coalescing alone forwarded 2,572 of
3,000 signals in the uncapped random case. These counts came from
instrumented transfers during compilation. None of their timings enter
the comparisons.

In four separate [timed rounds](../../certification/reports/seed-handoff-20261215/threads.csv)
on tmpfs, queue mode reduced median voluntary context switches per GiB
on the disk workers from 16,027 to 9,253. On the runtime workers they
rose from 28,512 to 38,475. The median paired CPU cost increased 21.2%
and throughput fell 8.8%. Wake coalescing alone split the throughput
wins two each and lost three CPU comparisons. Confidence is high that
the queue change can reduce disk worker switches in this case and low
that it improves overall service. Neither switch is enabled by default.

## Reading cached blocks on the peer task

On Linux, the scatter experiment tries the exact requested ranges with
`RWF_NOWAIT` after normal admission and only on an already cached file.
The path and file extent must validate, and the storage generation must
still match. A miss or short read anywhere discards the entire private
group. The regular worker then runs under the original permits. This
keeps cold I/O off the peer path by design. A cache hit can still take
time on the CPU or coincide with a scheduling pause.

On warm ext4 with a single 512 MiB file, the first version used 23.6%
less CPU than the same executable with the switch off in the median pair.
It won CPU four times but split the throughput wins evenly. Against
rTorrent it won CPU, throughput and p99 in all four pairs. The smaller
96 MiB test was different. It lost all four p99 comparisons with its
own default and three of four with rTorrent. Increasing the group limit
to eight lowered the number of writes but lost all four throughput
pairs against four blocks at 512 MiB. The median paired CPU difference
was under 1%.

The original policy sent 1,024 groups to workers after any probe took
at least 1 ms. That could sideline the cache path for 64 MiB at four
16 KiB blocks per group, even following a successful read. The first
512 MiB series recorded 1,025 to 2,201 worker preparations in this arm
despite three runs with zero failed probe blocks. We shortened the
cooldown for slow successes to 16 groups, doubling on consecutive slow
successes to 1,024. Fast hits reset the streak. Slow misses retain the
long pause. These counters distinguish attempts from all worker traffic.
The NOWAIT counters count blocks, and prepared slots count jobs.

### What changed with the shorter pause

After the change, the 512 MiB screen used a median of 201.5 worker
preparations versus 3,926 for the original scatter mode. Median
paired CPU cost fell 18.4% and throughput rose 8.3%. Both measures
improved in three of four rounds. Worst-peer p99 got worse in three.
The binary changed between revisions, so this comparison includes any
compiler and layout variation caused by the edit.

On 96 MiB the revised ordinary build needed 33 worker preparations
versus 1,025. Median paired CPU cost fell 39.3% and throughput rose
12.1%. P99 wins split evenly. The revised compact build won CPU in
three of four pairs against rTorrent but won throughput only twice
and p99 once. Confidence is moderate in fewer worker jobs and low in
a general latency or throughput benefit on small files.

| Warm ext4 | Version | Worker jobs | CPU s/GiB | MiB/s | Peak PSS MiB | Worst-peer p99 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 512 MiB | Initial scatter | 3,926 | 2.49 | 293.5 | 20.25 | 13.1 |
| 512 MiB | Revised scatter | 201.5 | 1.60 | 334.6 | 20.14 | 13.1 |
| 512 MiB | Compact with revised scatter | 161 | 1.63 | 341.8 | 10.73 | 13.2 |
| 512 MiB | rTorrent | — | 3.61 | 209.1 | 9.56 | 29.1 |
| 96 MiB | Initial scatter | 1,025 | 2.22 | 283.6 | 19.94 | 9.1 |
| 96 MiB | Revised scatter | 33 | 1.66 | 313.0 | 20.00 | 7.7 |
| 96 MiB | Compact with revised scatter | 32.5 | 1.92 | 306.0 | 10.23 | 9.8 |
| 96 MiB | rTorrent | — | 2.31 | 330.4 | 9.40 | 8.7 |

## Sequential uploads need their own policy

The scatter flag recorded zero probe blocks on the 128 MiB sequential
control. rTorrent beat that build in all four rounds on CPU,
throughput and latency. Measuring the existing sequential NOWAIT
policy on the compact executable changed the result.

| Warm sequential, four rounds | CPU s/GiB | MiB/s | Peak PSS MiB | Worst-peer p99 ms |
| --- | ---: | ---: | ---: | ---: |
| Ordinary defaults | 2.81 | 267.9 | 23.29 | 8.9 |
| Compact with allocator settings | 2.47 | 284.5 | 14.90 | 10.5 |
| Same build with sequential NOWAIT | 1.68 | 333.0 | 12.48 | 8.6 |
| rTorrent | 1.34 | 330.5 | 10.36 | 7.6 |

Sequential NOWAIT used 38.0% less CPU in the median pair against
the same compact build with the flag off. It won throughput three
times against rTorrent by a median 3.0%, but spent 26.4% more CPU
and used 20.4% more PSS. Confidence in a throughput advantage is
low. This is a separate configuration. The sequential and scatter
policies are mutually exclusive. No single run combined their benefits.

## Cold storage is the biggest throughput gap

On a different 96 MiB file with all pages evicted, the compact
scatter build delivered 87.5 MiB/s against rTorrent's 193.9 and
used 8.03 versus 4.08 CPU seconds per GiB. It lost all four throughput
comparisons. Only two blocks were served by NOWAIT in the median run.
The earlier cold series had a much higher absolute rate for both
clients, also with zero resident pages. We compare only within a series.

### Does prefetch need evidence of a slow file?

We reused exactly the same 96 MiB fixture, request seed, peers and
window on a third build with three different policies. Before transfers,
all 24,576 pages were resident for the warm series and zero for the cold
one. The new adaptive policy measures only unhinted worker range loops.
Two consecutive groups taking at least 200 µs enable up to eight
hinted groups for that open descriptor. Another slow unhinted group
renews the burst. The policy uses the same admission and file checks.
Neither NOWAIT nor ready-group writes were enabled in these two series.

| Cache | Setting | Hints | CPU s/GiB | MiB/s | Worst-peer p99 ms |
| --- | --- | ---: | ---: | ---: | ---: |
| Warm | Default | 0 | 2.65 | 300.2 | 8.5 |
| Warm | Always | 6,143 | 2.40 | 280.3 | 8.0 |
| Warm | Adaptive | 32 | 3.02 | 244.7 | 13.2 |
| Warm | rTorrent | — | 1.83 | 425.0 | 6.2 |
| Cold | Default | 0 | 7.54 | 92.5 | 38.6 |
| Cold | Always | 6,142.5 | 5.46 | 147.0 | 15.9 |
| Cold | Adaptive | 4,572 | 7.72 | 110.4 | 31.2 |
| Cold | rTorrent | — | 3.91 | 204.2 | 34.0 |

Unconditional hints improved cold throughput 42.5% in the median
paired round versus defaults and won all four throughput and p99
comparisons. Against rTorrent this arm lost all four CPU and throughput
pairs but won p99 four times. The adaptive version reduced warm hints
by more than 99% in the separate medians, yet lost three warm throughput
pairs to the default. It split the cold throughput wins against the
default and spent 42.4% more CPU in the median cold pair against
unconditional prefetch. Confidence in the adaptive threshold is low.
The medians cannot separate time spent sampling from scheduling noise.
Keep it disabled. A reliable signal of missing pages would be more
useful than further tuning wall-time thresholds on these four rounds.

## Limits, cancellation and stalled peers

With four 16 MiB transfers sharing a 16 MiB/s cap, TorrentNG's default
delivered a median 16.41 MiB/s with a worst-peer p99 of 147 ms.
rTorrent delivered 15.82 MiB/s with 1,925 ms p99. TorrentNG's default
spent 4.22 CPU seconds per GiB against 2.94 for rTorrent. Enabling
scatter NOWAIT alone yielded 159 ms p99 and 4.50 CPU seconds per GiB.
Startup bursts and differences in pacing affect these short transfers.

In [eight stall tests](../../certification/reports/seed-handoff-20261215/stall.csv)
a healthy peer finished while the other socket still had at least
3.6 MiB queued. Both peers verified in every test. We exercised queue,
wake, both, and both plus scatter NOWAIT and ready-group writes. Each
ran once uncapped and once with a 16 MiB/s cap. This checks that progress
was possible with a genuine backlog. It cannot rule out rarer races.

[Five live tests](../../certification/reports/seed-handoff-20261215/control.csv)
combined both handoffs, ready-group writes and scatter NOWAIT. All
20 receivers verified their 12 MiB copies. The cancellation case issued
192 cancels with zero late responses. A 500 ms request delay and joins
spaced by 350 ms also completed. Changing global and per-torrent limits
from 16 to 4 and back to 16 MiB/s gave 4.00 MiB/s during both low-rate
windows. The initial windows overshot at 22.00 and 18.06 MiB/s. The
final windows recovered to 15.97 and 16.01 MiB/s. These controls used
the initial scatter build before the cooldown adjustment.

## What to keep and what to test next

1. Keep the revised scatter path available for warm local reads. The
   512 MiB CPU result merits replication. Test the exact same binary with
   scatter disabled and enabled on the target host, fixed peer counts,
   fresh randomized requests, device counters and capped traffic. Hold
   layout and allocator settings constant. Confidence is moderate in
   prioritizing this trial and low in a universal default.
2. Profile live allocations and allocator retention before the first
   torrent, after verification and after removing the last torrent.
   Compare one and two arenas and verification buffers separately on
   the same ordered link. The observed startup and post-check differences
   make these higher priorities than shrinking the socket queue. Confidence
   is moderate in this direction and low in how many bytes can be recovered.
3. For cold reads, measure the first partially successful group separately
   from an entirely cold group. Test a single bounded round of range
   advice after a real cache miss on that file. Count successful prefix
   reads that are discarded, time to the first block, drive queue depth
   and p99. A slow read alone was a poor predictor. Hints issued before
   an unrelated file becomes active cannot establish benefit for it.
4. Keep submission and wake coalescing disabled. A reduction in worker
   switches that shifts more work to the peer runtime should not trigger
   a rollout. Revisit only with a different scheduling path or independent
   evidence from sustained multi-peer transfers.

## Regression coverage

The final storage library passed 413 tests. The engine passed 825 on
defaults and the same 825 with both handoff switches, ready-group writes,
scatter NOWAIT and adaptive prefetch. The measurement tools passed 118
tests, including checks for missing common payload windows and unbalanced
round counts. Formatting and Clippy passed for the checked storage and
engine libraries and tests, with seed diagnostics and seed mmap enabled
for Clippy. No timed sweep ran during compilation.

## How to read the evidence

Across 17 transfer series, 265 complete sessions delivered 408
verified copies totaling 46.234375 GiB. These comprise 212 timed
single-torrent sessions, 16 paced multi-torrent sessions, 24 diagnostic
sessions and 13 live and stall controls. The 16 additional memory-only
launches are separate. Smoke checks and training do not enter the counts.

All tests used private generated data over local TCP on one
Linux 6.18.64 x86-64 guest. Daemons used logical CPUs 1–4 and the
receivers used 5–8. We ran one daemon at a time and rotated the order
so each occupied every position equally often within a timed series.
Each series fixed the payload and request seed. The longer comparison
used a different seed from the four-round screens. Repeated rounds
measure run-to-run variability on one request order. No results are
pooled across the screens.

The receivers checked all blocks and compared each completed copy to
the fixture's SHA-256. CPU uses the daemon process clock between first
payload and final completion, divided by verified GiB. Throughput
uses the same wall-clock interval. With simultaneous receivers the
interval spans the earliest start and last finish. Peak proportional
set size (PSS) is the highest 125 ms sample or end sample. Brief peaks
can be missed. Worst-peer p99 is the maximum of the per-receiver
99th percentile request latencies. For multi-torrent tests we also
measured median PSS during the intersection of the four payload
intervals. The pacing in that test prevents a peak throughput claim.

[Session medians](../../certification/reports/seed-handoff-20261215/medians.csv)
give each client's typical result. The [pair comparisons](../../certification/reports/seed-handoff-20261215/comparisons.csv)
take the median of within-round ratios. Dividing two medians can give
a different answer. Lower ratios favor TorrentNG except on throughput.
The 95% sign intervals assume independent rounds and correct for four
metrics against the other clients for a given candidate in a series.
They do not correct for selecting a configuration across experiments.
Blank endpoints mean there are too few rounds for bounded intervals.

The [build record](../../certification/reports/seed-handoff-20261215/builds.json)
pins executable hashes, source revisions and the layout profile.
The compact build uses a function order trained on five separate cases
and packed relative relocations. Replaying the link reproduced the
original ordinary executable and training input byte for byte. All
7,697 ranked symbols matched. The compact executable requires
`GLIBC_ABI_DT_RELR`. The order and packing are one treatment here.
The matched-symbol count does not establish the location of every
function in the final executable.

| Labels in the CSV files | Build and settings |
| --- | --- |
| `prev` | Prior ordinary daemon at 97f6afe6 |
| `ctrl`, `queue`, `wake`, `both` | c50dcba9 with defaults or the named handoff |
| `main`, `inline`, `eight` | e3e96b27 on defaults, with scatter NOWAIT, or with scatter NOWAIT and up to eight blocks |
| `batch`, `hints` | e3e96b27 with ready-group writes and either both handoffs or scatter NOWAIT plus unconditional prefetch |
| `pure`, `tuned` | ad0a41e4 on defaults or with revised scatter NOWAIT |
| `layout`, `packed` | Same objects ordered and packed, first on defaults and then with two glibc arenas and scoped verification buffers |
| `compact`, `seqcache` | The `packed` controls with revised scatter NOWAIT or the existing sequential NOWAIT policy respectively |
| `native`, `always`, `adaptive` | 08d2681f on defaults, with unconditional hints or with descriptor-specific hints |
| `rt` | Stock rTorrent 0.16.28 with its matching libtorrent |

[Individual sessions](../../certification/reports/seed-handoff-20261215/sessions.csv)
include CPU splits, read and write counts, faults, backing reads, worker
preparations and cache counters. A blank counter means it was unavailable.
[Series totals and raw digests](../../certification/reports/seed-handoff-20261215/runs.csv)
include the separate diagnostic sessions and functional checks.
See the [measurement commands and policy switches](../seed-efficiency-pipeline.md).
These tests do not cover encrypted uploads, a physical storage device,
a production swarm, long-running desktop sessions or other operating systems.
