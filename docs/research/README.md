# Performance research

This index separates measured results from hypotheses and keeps the exact
build/configuration links close to each claim. Lower CPU and memory are better.
No tested configuration consistently matches rTorrent on both CPU and RAM
across the capped and uncapped workloads.

## Where TorrentNG leads and where it is close

In the latest four-receiver sustained test, four clients shared a 16 MiB/s
loopback upload cap. The eight-block Collect profile used 10.638 MiB median
peak PSS versus 11.940 MiB for rTorrent, and its worst-peer p99 latency was
287 ms versus 964 ms. Paired buffers lowered p99 to 233 ms and used 11.362
MiB. Thus the tested TorrentNG profiles used less peak memory and served
requests with lower p99 latency than rTorrent in this workload.

CPU is still behind. The paired profile was the most efficient TorrentNG
configuration at 5.706 CPU-s/GiB, 81% above rTorrent's 3.144. Collect used
7.083 CPU-s/GiB. Collect's median PSS was about 11% lower than rTorrent's,
while paired buffers were about 5% lower. The 10.438 MiB historical TorrentNG
result remains about 205 KiB below Collect's latest median. Treat the memory
advantage as demonstrated for this comparison, with the best prior result
still ahead. These loopback results do not establish performance on other
hosts, storage devices, or workloads. The release build at
`main-20261217-3` includes later source changes and has not been benchmarked
against rTorrent, so this comparison describes the tested research revision.

See the [grant comparison](seed-bounded-20261217.md) for all profiles,
per-round evidence, and measurement limits.

## December 17 compact baseline replay

Use [Collect from the pulse study](seed-pulse-20261217.md) as the
historical reference for four receivers sharing 16 MiB/s. It combined
3.314 CPU-s/GiB, 10.338 MiB median peak PSS and 179 ms worst p99.
[Replaying that source and fixture](seed-pulse-progress-20261217.md)
found no consistent CPU benefit from batching progress notifications.
The rebuild missed the memory target. Keep ordinary releases and
retrained binaries separate from the archived measurement.

## December 17 paired upload timing

[Credit overlap](seed-pair-timing-20261217.md) reduced CPU by 9.8%
versus paired buffers alone in four capped rounds. This ordinary Linux
build retained a latency advantage. rTorrent used less CPU and memory.
The paired launcher now selects pread when backend choice is automatic.

## December 17 concurrent upload credit

The [grant comparison](seed-bounded-20261217.md) found that limiting
wide grants reduced peak use of 128 KiB buffers from 1,024 to 640 KiB.
Median peak PSS fell by 238 KiB versus unrestricted pairing while
aggregate CPU rose 13.7%. The eight-block control reached 10.638 MiB
versus 11.940 MiB for rTorrent at similar capped throughput. It used
7.083 CPU-s/GiB against 3.144 for rTorrent. Neither wide profile met
the historical 10.64 MiB target. Both remain opt-in.

## December 17 pooled upload buffers

The [frame comparison](seed-frames-20261217.md) covers 80 scored
transfers and 13 live controls. Using two reusable frames for a
sixteen-block group reduced median peak PSS by 197 KiB across eight
sustained rounds. Aggregate CPU rose 18.7% versus the single wide
buffer. The eight-block control reached 10.653 MiB on the second
fixture, 14 KiB above the historical target. The
[grant comparison](seed-bounded-20261217.md) tests the proposed
limit on overlapping wide uploads.

## December 17 peer driver, read size and CPU placement

The [peer driver comparison](seed-driver-20261217.md) found that
conditionally extending TCP collection reduced receive wakes by
24.7% but left CPU effectively unchanged. Keeping the socket threshold
at eight requests while allowing sixteen storage blocks saved 27.5%
CPU in four sustained pairs. It raised peak PSS from 10.766 to
11.699 MiB, so keep the eight-block profile as the memory control.
Across eight sustained runs the control averaged 5.737 CPU-s/GiB
against 2.573 for rTorrent and had median peak PSS of 10.688 versus
11.689 MiB. The control missed the absolute target by 49 KiB.
[Reproduction commands](../seed-efficiency-pipeline.md#vary-the-read-size-without-changing-tcp-batching)
cover read grouping, timer settings and CPU placement.

## December 17 shared upload deadlines and socket timing

The [shared refill study](seed-pulse-20261217.md) found that one
bounded deadline reduced CPU by 21.7% across eight sustained pairs.
Letting the TCP receive threshold finish before another read used
3.314 CPU-s/GiB against 4.908 for ordinary selective scheduling and
2.394 for rTorrent in the second series. The combined profile cleared
the 10.64 MiB capped memory target in all four trials. The additional
CPU advantage over the deadline alone was sensitive to a single round.
Both settings remain opt-in.

## December 17 ready writes and startup pages

The [ready upload study](seed-ready-20261217.md) found no repeatable
gain from narrower polling and a single immediate vectored write.
The combined path used 30.5% less CPU than the first control under
a sustained cap, then 6.3% more in the repeat with a second layout
and startup policy. On the latest file with image reclaim, the regular
writer used 5.74 CPU-s/GiB against 2.72 for rTorrent. Worst-peer p99
was 144 versus 977 ms. Median peak PSS was 10.522 MiB under the cap
and 10.076 MiB warm. The earlier warm target remains 9.86 MiB.
The comparison retains the original low-memory file in every
confirmation series. All new runtime behaviors remain opt-in.

## December 16 capped peer scheduling and memory

The [160-transfer study](seed-owner-20261216.md) confirmed a profile
below both historical median memory targets. Independent tasks on the
owner-trained compact executable with a smaller glibc cache used
9.804 MiB warm and 10.438 MiB capped, below rTorrent in seven of eight
pairs. Warm CPU was 28.5% lower in that confirmation. Capped CPU was
still 2.73 times rTorrent's at much lower request latency. The
per-torrent task raised aggregate CPU in both same-file comparisons.
Keep it opt-in. The [comparison commands](../seed-efficiency-pipeline.md#verify-the-memory-gain-with-independent-peer-tasks)
isolate the executable order, cache and scheduler.

## December 16 upload grant and memory retest

The [corrected comparison](seed-grants-20261216.md) found 23% lower
aggregate CPU per GiB than rTorrent on the warm file and 24% lower
after eviction. The shared cap still required 3.96 times as much CPU
at similar throughput. Median paired peak PSS was within 2% of
rTorrent on all three workloads. Absolute PSS still exceeded the
older targets with the standard compact settings. Batch grants and
gradual storage pauses remain opt-in. The
[procedure](../seed-efficiency-pipeline.md) reproduces the separate
arms on one packed file with selectable fixture and request seeds.

## December 16 upload deadlines and recheck layout

The [upload and memory study](seed-turn-width-20261216.md) found that
the compact eight-block profile won CPU and speed in eight warm pairs
but cost 3.58 times rTorrent's CPU under the four-peer cap. Median PSS
was within 0.05 MiB of each earlier absolute target, about 10% above
rTorrent on paired PSS. Fixing the timing of eight-block wakeups nearly
halved retries. Total CPU rose in the longer comparison. The optional
recheck layout saved 1–2.3 MiB after rechecks and cost 2.47% more PSS
in warm transfers. Keep the transfer-only layout and selective policy
as the control. The [procedure](../seed-efficiency-pipeline.md) now
includes matched receiver pacing and an optional recheck profile.

## December 16 memory baseline and storage recovery

The [224-transfer comparison](seed-baseline-20261216.md) reran the
archived compact executable alongside current TorrentNG and rTorrent.
With eight-block reads and an eight-frame threshold the latest
packed daemon came within 1.18% of the archive's warm PSS. It used
9.9% more PSS and 9.0% less RSS than rTorrent in that series. The
shared cap remains the largest CPU gap. Keep single-probe recovery
and the extra text release off. The [comparison procedure](../seed-efficiency-pipeline.md)
can check absolute memory, the prior build and rTorrent independently.

## December 16 deferred timer retest

The [timer follow-up](seed-timers-20261216.md) compared three ordinary
TorrentNG builds and rTorrent, followed by duplicate runs on two fresh
copies per policy. Skipping timer creation helped an isolated ready
dispatch but lost all four uncapped CPU pairs to the earlier build
in the first comparison. We reverted that candidate. The earlier
cancellation fix remains in place.

## December 16 shared refills and progress reporting

The [247-session study](seed-refills-20261216.md) found a 35.6% CPU
saving from combining shared refills and wider progress reports on
two executable copies. The same-file retest reversed that result.
Shared refills alone won three of four CPU pairs against selective
wakeups but used 13.6% more total CPU. Keep both switches experimental.
rTorrent won CPU and peak PSS in every final capped round. TorrentNG
had lower worst-peer p99 in every round, with medians of 170–201 ms
versus 983 ms. Worker handoffs after slow cache hits merit further tests.

## December 16 queue admission and upload deadlines

The [107-session comparison](seed-turns-20261216.md) found 42.1%
fewer retries when the next eligible peer received a refill deadline.
The first longer capped comparison showed 21.6% lower CPU. A second
comparison running both policies on each executable copy showed
2.3% higher CPU. The option stays off by default. The ordinary
deadline build still used 34.0% more CPU than rTorrent under the cap.
The compact link beat rTorrent on CPU, speed, peak PSS and worst-peer
p99 together in four of six uncapped single-peer rounds.

## December 16 file-handle lookup and compact Linux comparison

The [146-session study](seed-lookup-20261216.md) splits cache-only
read CPU into five stages and measures a simpler file-handle lookup.
It also compares the revised daemon with its compact build and
rTorrent. Under the longer four-peer cap the compact build reduced
peak PSS 39.8% against the ordinary link and came within 1.2% of
rTorrent, but used 68.9% more CPU than rTorrent. Two 512 MiB
single-peer comparisons show why the layout stays opt-in.

## December 16 upload allocations and executable layout

The [162-session study](seed-blocks-20261216.md) finds that carrying
wide plans through settlement and simplifying frame preparation cut
allocation requests by 38% in the tuned four-peer test. The ordinary
build lost CPU against the baseline under the sustained cap. Two
follow-up comparisons gave mixed results for removing the changes.
Ordering and packing that same code cut peak PSS by 41% on both
workloads. The packed build used less CPU than rTorrent in nine of
twelve warm rounds, but 37% more in the median sustained capped pair.
Ordering alone reduced post-transfer PSS by 36% in a separate
four-way comparison. A pure v2 interoperability fix ended a file-tail
retry loop with libtorrent 2.0.11.

## December 16 upload wakeups and sustained CPU

The [196-session comparison](seed-wakes-20261216.md) tests overlapping
replacement requests with the next paced read. Combined options cut
CPU 32.2% and 14.2% versus default TorrentNG in two short capped
series. They still used 57–75% more CPU than rTorrent in two longer
four-peer comparisons. With one uncapped receiver and a warm 512 MiB
file, a separate 12-pair repeat yielded almost equal total CPU.
Tuned TorrentNG won both CPU and speed in four pairs and used 69.9%
more peak PSS. The study includes per-stage CPU, read-path counters,
34 functional controls and commands to reproduce the warm comparison.

## December 15 grouped upload requests

In the [queue, capped upload and restart study](seed-groups-20261215.md),
the new queue cut heap use per peer from 1,488 to 384 bytes with 32
requests outstanding. The ordinary release beat rTorrent on CPU and
speed in all six large warm repeat pairs. It used 73.6% more CPU under
the short shared cap in the repeat. Combining experimental settings
left a 4.4% median paired CPU gap with only one win in five. Total
CPU across those five transfers was 12.3% higher than rTorrent's.
The restart study measured executable residency before each launch.

## December 15 capped uploads and executable memory

The [matched seeding study](seed-gaps-20261215.md) covers the ordinary
release, the experimental link and the prior tuned build. The tuned
daemon beat rTorrent jointly on CPU and speed in all 12 large warm-file
pairs. It still used more memory and lost all four sustained capped CPU
pairs. Byte-identical executable copies showed large differences in
resident memory depending on file preparation.

## December 15 conditional read-ahead

The [follow-up with matched executable placement](seed-reuse-20261215.md)
compares two copies of the same TorrentNG executable and then runs both
clients from one ext4 volume. The earlier tmpfs measurements understated
the memory gap. This study also compares conditional and fixed read-ahead
for sustained transfers and peers that disconnect early.

## December 15 repeated comparisons with rTorrent

The [125-transfer study](seed-costs-20261215.md) includes a 12-round
warm repeat. Tuned TorrentNG used less CPU in all twelve pairs and
more memory in all twelve. rTorrent retained the CPU lead under the
shared cap and the speed lead on cold storage. The study also measures
disk reads when a receiver leaves after a single block.

## December 15 allocation measurements

The [allocation breakdown](seed-allocations-20261215.md) covers the
bounded session journal, SQLite queue checks, TCP request decoding,
file path handling and first-use API routing. It separates allocation
counts, live heap and sampled process memory.

## December 15 warm-cache seeding

The compact experimental Linux build was tested against stock rTorrent
0.16.28 in ten paired randomized seeding runs using one fully resident
512 MiB ext4 file and one receiver. Values are medians. CPU savings use
within-pair ratios, which differ from dividing the column medians.

| Metric | TorrentNG | rTorrent | TorrentNG wins |
| --- | ---: | ---: | ---: |
| CPU seconds/GiB ↓ | **1.47** | 2.69 | 10/10 |
| Throughput ↑ | **348.8 MiB/s** | 260.2 MiB/s | 9/10 |
| Worst-peer p99 latency ↓ | **11.5 ms** | 18.5 ms | 9/10 |
| Peak RSS ↓ | **11.47 MiB** | 12.35 MiB | 10/10 |
| Peak PSS ↓ | 10.60 MiB | **9.56 MiB** | 0/10 |

Median paired CPU savings were **41.7%**. Confidence is high for the CPU
and PSS differences on this fixture. Throughput and p99 confidence
intervals include parity. All copies were hash-verified.

- Cache-only scattered reads served warm ranges without a disk worker.
  Slow probes triggered an adaptive cooldown. Read prefetch was evaluated
  separately and remains opt-in.
- Executable layout and allocator tuning reduced active PSS by **45.8%**
  versus ordinary TorrentNG in a separate four-torrent experiment.
- Cold throughput remains a priority. On the evicted 96 MiB fixture,
  TorrentNG delivered 87.5 MiB/s against rTorrent's 193.9 MiB/s.
- The sequential NOWAIT configuration reached 333.0 MiB/s against
  rTorrent's 330.5 MiB/s, with 26.4% higher median paired CPU cost.
- The warm random-seeding PSS gap was about 1 MiB. Most was already
  present after verification and before the first receiver connected.
  The next research priorities are cold-read parallelism and finding
  what accounts for startup heap retention.

The handoff recorded 265 transfer sessions and 408 verified copies.
It also recorded 413 storage tests, 825 engine tests on each of the default and
experimental configurations, and 118 benchmark-tool tests. The measured
configuration remains experimental and opt-in. The report pins the build,
settings, and raw evidence. [Full research report](seed-handoff-20261215.md) ·
[Measurement data](../../certification/reports/seed-handoff-20261215/) ·
[Release evidence](../RELEASE_EVIDENCE.md#main-20261215-1)

## December transfer measurements

The [receive and storage comparison](seed-receive-20261215.md) isolates
socket wakeups from rate-limit retries. On a four-peer, 256 MiB transfer
with one 16 MiB/s limit, the two experimental options together saved
12.6% CPU per GiB against the same-build control in the median pair
(5/6). Relative to rTorrent, CPU was 25.8% higher and peak PSS was
10.1% higher. Worst-peer p99 was 84.9% lower (6/6). Two variants beat
stock on median CPU in a short test. Neither won a CPU comparison
in the longer repeat. The options remain off by default.

The [request grouping and sparse peer comparison](seed-refills-20261215.md)
isolated a 28.9% CPU saving from hybrid reads on a warm 512 MiB file.
This experimental build used 42.1% less CPU than rTorrent in six
matched pairs by the median ratio. Peak PSS remained 8.8% higher.
Wider read-ahead saved CPU against the narrow policy on a fresh cold
file, but read over seven times as much for sparse peers. A timer
changed request grouping without closing the capped CPU gap.
Grouping at the receiver produced a much larger reduction for both
clients. All timing changes in this comparison remain optional.

The [file-cache and memory comparison](seed-bridge-20261215.md) varies
request order in each round. The experimental Linux configuration
saved 29.1% CPU in the median warm 512 MiB pair, with throughput
wins split five to five. The four-peer capped repeat used 59.4% more
CPU and cut worst-peer request p99 by 92.5%. Training the removal
path reduced post-removal PSS from 11.72 to 9.98 MiB in a separate
same-object comparison. A promising cold result reversed in a fresh
15-round comparison. The descriptor feedback policy remains opt-in.

The [upload backpressure and storage tests](seed-drain-20261215.md)
reproduced a blocked peer delaying another upload. The fix completed
both receivers in all eight retries. TorrentNG led rTorrent in all ten
warm 512 MiB ext4 throughput comparisons. The median paired gain was
50.9%, while peak PSS was 2.13 times as high. Smaller random and
sequential comparisons still favored rTorrent on throughput.
Ready-group writes, retained scatter reads and prefetch remain opt-in.

The [seed memory and latency experiments](seed-residency-20261215.md)
compare scoped recheck buffers, fresh linker ordering, packed relative
relocations, glibc arenas and read-ahead budgets. The lowest-memory
experimental configuration came within 1.1% of rTorrent's median
paired peak PSS on warm random reads. It used 17.1% more CPU per GiB
and delivered 12.3% less throughput. With the original vectors,
ordering and packing reduced peak PSS 38.4% against ordinary linking.
Keep verification maps opt-in.
Their p99 latency risk repeated on an independent file, and the CPU
gain from a smaller cache failed to repeat.

The [scattered-read measurements](seed-scatter-20261215.md) cover
nonadjacent v1 seed requests. The revised default used 35.4% less
paired CPU per GiB than the previous build with one uncapped random
receiver. With four peers sharing a 16 MiB/s cap it used 24.1% less
CPU and delivered 23.0% more. An initial throughput lead over rTorrent
reversed in a separate 20-pair test. TorrentNG still used almost twice
the sampled process memory.

The [upload window and wakeup experiments](seed-windows-20261215.md)
test bounded request handling, 256 KiB reads, cache reuse, and selective
notifications. Two receivers under a shared 32 MiB/s cap used 33.5% less
paired CPU per GiB than the previous build in the median round. Four
receivers starting together produced no reliable CPU gain against that
build. Stock rTorrent still led on resource efficiency. The report
includes a separate crossover test of the fast single-receiver path.

The [rTorrent code and quota experiment](seed-turns-20261215.md) isolates
the competitor's timer, tracks code and library PSS, and tests newly
funded upload groups. With four simultaneous receivers under a shared
16 MiB/s cap, the revised default used less CPU per GiB than the previous
TorrentNG build in all ten pairs. The median paired reduction was 48.6%.
Stock rTorrent still used much less CPU. Fast single-peer throughput
remains a regression risk. See the report for the exact workload and
a separate eight-receiver slot experiment.

The [15 December architecture comparison](seed-rate-architecture-20261215.md)
includes ten paired rounds against rTorrent under a high upload cap,
a separate binding-cap test, measured download windows, a direct-write
queue correction, profile-guided code placement and library restoration.
The revised sender cut median paired CPU per GiB by 55% in the high-cap
comparison. rTorrent remained more efficient on CPU and PSS.

## Earlier benchmark evidence

| Evidence and configuration | TorrentNG result | Comparator result | Finding and links |
|---|---|---|---|
| **Latest five-client release-default screen** — 2026-10-24, three randomized 64 MiB local-seed rounds; system allocator, defaults, no PGO or seed-mmap | 4.17 CPU-s/GiB whole-window; 3.18 active; 7.2 MiB peak cgroup anonymous; 16.5 MiB median PSS when sampled | rTorrent 0.16.26: 1.12 whole-window; 0.85 active; 3.1 MiB anonymous; 18.7 MiB PSS. qBittorrent: 2.04 CPU / 6.4 MiB anon. Transmission: 2.09 / 17.5. Deluge: 3.22 / 82.8. | All 15 transfers verified. Small shared-host screen; substantial I/O pressure. [Current comparison](current-client-comparison.md), [exact run config](../../certification/reports/TorrentNG-current-client-comparison-20261024/run-config.md), [raw evidence](../../certification/reports/TorrentNG-current-client-comparison-20261024/README.md) |
| **Best repeated scoped PGO candidate against rTorrent** — 2026-10-23, ten balanced paired rounds, 50 verified transfers; scoped ordered PGO with buffered file reads | 3.409 CPU-s/GiB; 11.525 MiB peak PSS; 4.271 MiB anonymous | rTorrent 0.16.25: 2.439 CPU-s/GiB; 10.533 MiB PSS; 2.590 MiB anonymous | Paired median ratios: CPU 1.480 [1.356, 1.536], PSS 1.092 [1.076, 1.119]. Joint parity gate failed on both. PGO remains opt-in. [Frozen config](../../certification/reports/TorrentNG-seed-execution-20261023/selected-candidate.json), [qualification plan](../../certification/reports/TorrentNG-seed-execution-20261023/qualification-plan.json), [paired evidence and limitations](../../certification/reports/TorrentNG-seed-execution-20261023/README.md), [independent review](../../certification/reports/TorrentNG-seed-execution-20261023/independent-final-review.md), [Astra architecture review](../reviews/2026-10-23-astra-architecture-review.md) |
| **Mapped PGO secondary** — same ten-round qualification and source | 3.530 CPU-s/GiB; 11.105 MiB peak PSS; 3.438 MiB anonymous | Same rTorrent comparator: 2.439 CPU-s/GiB; 10.533 MiB PSS; 2.590 MiB anonymous | Paired ratios 1.409 CPU and 1.052 PSS; also failed parity. Mapped backing is an opt-in alternative, not the selected candidate. [Config and paired results](../../certification/reports/TorrentNG-seed-execution-20261023/README.md) |
| **Earlier compact release-default comparison** — 2026-10-22, different fixture, source, and measurement window | 1.90 CPU-seconds and 19.82 MiB PSS | rTorrent 0.16.25: 0.73 CPU-seconds and 10.74 MiB PSS | PSS improved 18.3% against the earlier TorrentNG configuration; CPU did not. Historical result, not directly comparable with the current per-GiB screens. [Summary](../../certification/reports/TorrentNG-CPU-RAM-final-summary-20261022.md), [full measurements](../../certification/reports/TorrentNG-native-cpu-ram-20261022.md) |

The current five-client table reports cgroup anonymous memory for every
client. Its PSS column is secondary and available only for TorrentNG and
rTorrent. Anonymous memory, RSS, PSS, file cache, and total cgroup memory are
different categories and should remain separate.

## Retained improvements and trade-offs

- The latest retained release-default upload batching result uses a 32 ms
  coalescing window and eight-block batches. Its randomized three-round
  comparison reduced CPU 22.2%, PSS 1.5%, and anonymous peak 7.5% versus the
  8 ms baseline. [Exact experiment and artifacts](../../certification/reports/TorrentNG-seed-performance-experiments-20261022/README.md#current-main-improvement-bounded-eight-block-reads).
- The October 23 architecture and ownership work lowered the paired ten-round
  CPU median by 6.6% without PGO and 25.0% with PGO against its previous-main
  controls, while lowering PSS by 5.8% and 22.3% respectively. Those are
  within-TorrentNG improvements, not rTorrent parity. See the
  [qualification report](../../certification/reports/TorrentNG-seed-execution-20261023/README.md)
  and [independent runtime review](../../certification/reports/TorrentNG-seed-execution-20261023/independent-runtime-review.md).
- The Linux file-range/sendfile seed prototype lowered anonymous peak but
  raised CPU materially; it was reverted. Its CPU loss and memory gain are
  preserved in the [candidate report](../../certification/reports/TorrentNG-native-download-efa3a607/comparison/round3-sendfile-e9727943/README.md).
- One storage worker, allocator arena caps, smaller read-ahead windows, mapped
  backing, and other candidates have mixed or workload-specific results.
  Their gains and regressions remain in the
  [experiment ledger](performance-history.md) and
  [detailed benchmark archive](client-performance-benchmark-archive.md).
- A Linux `preadv2(RWF_NOWAIT)` seed-read candidate cut instructions by about
  35%/GiB in one 1 GiB comparison and one 4 GiB screen, with lower measured
  CPU and anonymous memory. It remains opt-in: each setting ran once, the 4 GiB
  host load differed, TorrentNG's thread set changed during perf captures, and
  syscall totals remain unmeasured. TorrentNG still used about 2× rTorrent's
  whole-window CPU and more memory in the 4 GiB screen. See the
  [experiment, tradeoffs, configs, and raw evidence](../../certification/reports/TorrentNG-nowait-seed-screen-20261024/README.md).

## Methods and reviews

- [How to run the client benchmark](../CLIENT_PERFORMANCE_BENCHMARK.md)
- [Historical performance ledger moved out of the root README](performance-history.md)
- [Archived detailed benchmark measurements](client-performance-benchmark-archive.md)
- [Backend performance claims and measurement audit](../BACKEND_PERFORMANCE_BENCHMARKS.md)
- [Performance scale-claims audit](../PERFORMANCE_SCALE_CLAIMS_AUDIT.md)
- [Refactoring performance notes](../REFACTORING_PERFORMANCE.md)
- [Astra architecture review](../reviews/2026-10-23-astra-architecture-review.md)
- [Storage-read feedback assessment and proposed diagnostic sequence](../reviews/2026-10-23-storage-read-feedback-assessment.md)
- [PR #233: measured native-engine work](https://github.com/snapetech-org/TorrentNG/pull/233)
- [PR #235: comparison harness and results](https://github.com/snapetech-org/TorrentNG/pull/235)

The archived reports preserve rejected candidates and reversions so later
work can reuse their measured gains without repeating known losses.
