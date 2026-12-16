# Performance research

This index separates measured results from hypotheses and keeps the exact
build/configuration links close to each claim. Lower CPU and memory are better.
No tested configuration has established CPU and RAM parity with rTorrent.

## December transfer measurements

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

The [worker handoff and cache tests](seed-handoff-20261215.md) found
a narrower CPU win with a smaller memory gap. On one warm ext4
512 MiB file, the experimental compact build beat rTorrent in all ten
CPU pairs and nine throughput pairs. Median paired CPU cost fell 41.7%
while peak PSS remained 11.1% higher. Cold reads still favor rTorrent.
Queue batching cut worker switches without a repeatable throughput
benefit. Linker, allocator, NOWAIT and prefetch options remain experimental.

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
