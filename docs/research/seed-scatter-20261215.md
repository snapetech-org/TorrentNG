# One worker for scattered seed reads

15 December 2026 · Linux x86-64 · private loopback

**TorrentNG improved against its previous build. An overall win over
rTorrent remains unproven.** Confidence is high in the reduction in
worker submissions, moderate in the gains on this host and low in a
general CPU advantage over rTorrent.

- With four random receivers sharing a 16 MiB/s upload cap, the revised
  build used 24.1% less CPU per GiB, delivered 23.0% more throughput
  and reduced the worst peer's p99 by 57.8% in the median pair against
  the previous build. All four pairs improved on all three metrics.
- With one uncapped random receiver, CPU per GiB fell 35.4% against
  the previous build. The revised build won all eight CPU pairs and
  seven throughput pairs. Against the same executable with grouping
  disabled, CPU fell 36.8% and throughput rose 28.9% in the median pair.
- An apparent lead over stock rTorrent 0.16.28 in the first eight
  uncapped pairs did **not** hold in a separate 20-pair test. CPU
  was close, TorrentNG delivered 15.7% less throughput in the median
  pair and its peak PSS was 96.5% higher. All 20 memory comparisons
  favored rTorrent. Confidence is high in the local memory deficit.
- Limiting the receiver to two outstanding requests strongly favored
  TorrentNG even before the new code. The new grouping reduced CPU
  there but also cost throughput relative to independent reads.

The code on main uses a bounded worker operation. The automatic target
is four blocks when two reads can overlap, or eight when a rate-limited
peer gets only one turn at a time. Existing credit, file, urgency and
backend restrictions can shrink or disable the group. Ordinary contiguous
requests retain their existing path.

## What held up against rTorrent

The 20-pair follow-up used a fresh file and request order. TorrentNG
won 12 CPU pairs and six throughput pairs. The median paired CPU ratio
was 0.969. Its simultaneous interval spans 0.879 to 1.361. That leaves
a real CPU advantage uncertain. The absolute CPU medians were 2.20
and 2.01 CPU s/GiB respectively. Their order differs from the paired
estimate because a ratio of separate medians ignores which observations
ran close together. Running TorrentNG first or second also changed the
sign of the paired CPU estimate. It trailed on throughput in both orders.

The stronger near-term target is the four-peer cap. TorrentNG already
delivers the requested aggregate rate with much shorter receiver waits.
Reducing the remaining runtime cost while protecting those waits would
improve that outcome without relying on a favorable request pattern.

### Follow-up design

The first eight uncapped pairs against rTorrent favored TorrentNG on CPU
in five rounds and on throughput in six. The median paired differences
were −26.8% CPU and +22.9% throughput. The original eight-block screen
had favored rTorrent. A separate test used a different file and random
order to check whether the apparent lead would hold.

With a receiver paced to 16 MiB/s, four blocks reduced prepared jobs
from 2,048 to 512.5 in the median run. Paired CPU per GiB rose 1.6%
against the same binary with grouping off and 7.0% against the previous
build. In each comparison it won only three of eight pairs. The second
additional test isolates the group size at that receiver rate.

The sequential control also changed direction between the initial and
revised screens. A third paired test checks that control with grouping
switched on and off on the same executable.

All additional tests used the revised executable with seed 41973 and
a balanced order. For case 6 use `auto` and `rt` for 20 rounds. For
case 3 use `auto` and `eight` for 12 rounds with `--scatter eight=8`.
For case 5 use `auto` and `off` for 12 rounds with `--scatter off=0`.
Use `auto` as the report candidate for each. They are separate follow-up
tests chosen after the initial observations. Their results are reported
separately to avoid combining different fixtures or sample sizes.

| Retest | Metric | Auto | Reference | Paired change | Favorable pairs | Simultaneous 95% interval |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Uncapped vs rTorrent | CPU s/GiB | 2.20 | 2.01 | −3.1% | 12/20 | −12.1% to +36.1% |
| Uncapped vs rTorrent | MiB/s | 355.17 | 417.53 | −15.7% | 6/20 | −35.1% to +15.8% |
| Uncapped vs rTorrent | p99 ms | 9.13 | 8.67 | −7.7% | 11/20 | −49.4% to +74.9% |
| Uncapped vs rTorrent | PSS MiB | 19.85 | 10.13 | +96.5% | 0/20 | +94.7% to +100.0% |
| Paced vs fixed eight | CPU s/GiB | 7.29 | 5.77 | +16.5% | 1/12 | +8.7% to +47.9% |
| Paced vs fixed eight | MiB/s | 15.99 | 16.00 | within 0.1% | 4/12 | −0.08% to +0.02% |
| Paced vs fixed eight | p99 ms | 40.08 | 52.98 | −20.9% | 8/12 | −43.1% to +28.1% |
| Paced vs fixed eight | PSS MiB | 19.83 | 19.82 | within 0.1% | 6/12 | −1.0% to +1.1% |
| Sequential vs off | CPU s/GiB | 2.22 | 2.26 | +5.7% | 5/12 | −31.2% to +110.3% |
| Sequential vs off | MiB/s | 285.01 | 277.54 | +10.0% | 6/12 | −63.6% to +65.9% |
| Sequential vs off | p99 ms | 9.30 | 12.81 | −4.1% | 7/12 | −69.6% to +512.8% |
| Sequential vs off | PSS MiB | 20.80 | 21.95 | −5.5% | 8/12 | −13.8% to +8.3% |

Intervals use a two-sided paired sign calculation corrected across the
four metrics within each retest. They assume independent rounds. They
do not account for selecting a workload after an earlier result or for
machine load shared across rounds. A range spanning zero leaves the
direction uncertain.

**The paced-receiver tradeoff is real for this setup.** The table uses
automatic mode as the numerator. Reversing that comparison to evaluate
the override, fixed groups of eight saved 14.2% CPU per GiB in the
median pair and won 11 of 12 CPU pairs. Throughput stayed within 0.1%.
Receiver p99 rose 26.4% in the median reversed pair. Confidence is
moderate in the CPU result and low in the exact latency penalty.
Use `TNG_STORAGE_SCATTER_READS=8` to test a CPU-first deployment with
similar receiver pacing. Retain the automatic default on mixed traffic.
A single global setting cannot track changing receiver demand. A future
per-peer decision should measure refill intervals and back off when tail
latency rises. It still needs a mixed-rate test before deployment.

**Sequential throughput did not show a repeatable direction.** In the
revised four-client screen, automatic mode was 15.7% slower than off
in the median pair and used 20.0% more CPU. In the 12-pair control,
throughput split six to six with a +10.0% median change. CPU favored
automatic mode in five pairs, with a 5.7% median increase. Both
intervals span a substantial gain and a substantial loss. Confidence
is low in the size or direction of any sequential effect. The planner
leaves contiguous prefixes alone, and the initial difference is not
enough to establish a regression or to certify parity.

## Where the improvement stops

**Four peers under a shared cap.** The revised build used less CPU,
delivered more, and reduced the slowest peer's p99 in all four pairs
against the previous build. The median paired changes were −24.1%,
+23.0% and −57.8% respectively. Against stock rTorrent, CPU per GiB
was still 3.76 times as high in the median pair. rTorrent had a much
longer request tail. The median of its slowest-peer p99 was 1.91 seconds,
versus 172 ms for TorrentNG. Confidence is high in the observed gap,
moderate in how well it generalizes.

**Runtime cost.** In the same four-peer workload, median disk-worker
voluntary context switches fell from 3,923.5 in the previous build to
520.5 in the revised build. The median for Tokio workers went from
3,794.5 to 4,372.5. Stable Tokio threads accounted for a median 6.92
CPU s/GiB and disk workers 2.13 CPU s/GiB in the revised build. Thread
samples can miss short-lived tasks. They identify where to look next,
without establishing which individual functions caused the cost.

**Memory.** In the uncapped random confirmation the median ready-state
PSS was 19.61 MiB for TorrentNG and 9.76 MiB for rTorrent. Median sampled
peak PSS was 19.63 and 10.11 MiB respectively. Ready-state anonymous
memory was already 5.90 versus 2.88 MiB. Confidence is high that shrinking
the active upload buffers alone cannot close this gap in this fixture.

**Next experiment.** Record how many peer-loop polls decode a request,
submit a read or send a frame during a shared turn. Compare the current
path with coalescing redundant readiness notifications while the bounded
queue already contains work. Include cancellations, interactive traffic
and a slow peer on a separate torrent. Reject a change that trades CPU
for sustained delivery gaps. For memory, measure pages touched during
startup, resume and recheck before the first peer connects. Compare
identical objects under different code layouts, with large restored
libraries as a separate control.

**Two outstanding requests.** In the confirmation run TorrentNG used
less CPU and delivered more than rTorrent in four of four pairs.
Absolute median throughput was 94.46 versus 1.61 MiB/s. The previous
build already delivered 79.70 MiB/s here. This is an unusually shallow
request queue, and the lead predates the new feature. Against grouping
off, the revised build used 21.2% less CPU in the median pair and
delivered 25.4% less throughput. This tradeoff remains unresolved.
Confidence is high in the local observation and low outside this pattern.

**Cache coverage.** In all 112 four-client confirmation sessions,
the payload-interval change in Linux process `read_bytes` was zero.
The application still issued the reads shown above. These measurements
isolate cached work. They cannot establish lower physical disk traffic.
The backend counters are sampled across a wider interval than process
CPU. Some adjacent offsets already travel together, and cache hits
can avoid a backend read. Prepared jobs and backend reads need not
match the number of requested blocks.

## What the revised build delivered

All figures are medians within the indicated workload. Each CPU entry
is process seconds per verified GiB. The memory column gives peak sampled
proportional set size. A smaller CPU, latency or memory value is better.

| Workload | Build | CPU s/GiB | MiB/s | p99 ms | PSS MiB | Anonymous MiB |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Uncapped random | Revised | 2.84 | 290.17 | 8.93 | 19.63 | 5.91 |
| Uncapped random | Off | 4.25 | 235.55 | 16.75 | 19.95 | 5.99 |
| Uncapped random | Previous | 4.57 | 213.66 | 12.52 | 19.91 | 6.01 |
| Uncapped random | rTorrent | 3.63 | 216.09 | 48.86 | 10.11 | 2.88 |
| Paced random | Revised | 7.67 | 15.99 | 49.88 | 19.74 | 5.89 |
| Paced random | Off | 9.01 | 16.00 | 47.41 | 19.78 | 5.95 |
| Paced random | Previous | 8.30 | 15.99 | 42.43 | 19.81 | 5.94 |
| Paced random | rTorrent | 4.61 | 16.00 | 889.08 | 10.29 | 2.85 |
| Shared cap | Revised | 9.08 | 16.26 | 171.58 | 19.93 | 5.96 |
| Shared cap | Off | 12.63 | 13.72 | 438.42 | 19.99 | 6.01 |
| Shared cap | Previous | 12.27 | 13.26 | 388.50 | 19.89 | 6.00 |
| Shared cap | rTorrent | 2.47 | 15.87 | 1,907.08 | 10.70 | 2.88 |
| Two requests | Revised | 4.67 | 94.46 | 1.57 | 20.03 | 5.94 |
| Two requests | Off | 6.82 | 104.81 | 1.67 | 19.71 | 5.92 |
| Two requests | Previous | 7.19 | 79.70 | 1.90 | 20.06 | 5.94 |
| Two requests | rTorrent | 8.58 | 1.61 | 53.38 | 10.30 | 2.85 |
| Sequential | Revised | 2.60 | 287.40 | 19.88 | 21.73 | 7.96 |
| Sequential | Off | 2.68 | 299.83 | 20.11 | 23.07 | 9.10 |
| Sequential | Previous | 2.54 | 293.21 | 19.61 | 23.95 | 9.99 |
| Sequential | rTorrent | 1.79 | 302.78 | 23.78 | 10.84 | 2.89 |

### Same-round comparisons

Each entry below is the median percentage change from the named reference
to the revised build. Parentheses count favorable pairs. Ratios within a
round keep the comparison close in time and can differ from ratios of the
separate client medians. CPU savings and lower latency have minus signs.
A plus sign means more throughput in the speed column.

| Workload | Reference | CPU per GiB | Speed | p99 | Peak PSS |
| --- | --- | ---: | ---: | ---: | ---: |
| Uncapped random | Off | −36.8% (7/8) | +28.9% (6/8) | −63.3% (6/8) | −1.1% (6/8) |
| Uncapped random | Previous | −35.4% (8/8) | +34.8% (7/8) | −37.9% (6/8) | −1.1% (8/8) |
| Uncapped random | rTorrent | −26.8% (5/8) | +22.9% (6/8) | −72.1% (7/8) | +94.1% (0/8) |
| Paced random | Off | +1.6% (3/8) | within 0.1% (4/8) | −2.3% (4/8) | +0.4% (2/8) |
| Paced random | Previous | +7.0% (3/8) | −0.1% (2/8) | +5.5% (3/8) | −0.3% (4/8) |
| Paced random | rTorrent | +70.1% (0/8) | −0.1% (1/8) | −94.3% (8/8) | +93.8% (0/8) |
| Shared cap | Off | −35.5% (3/4) | +17.8% (4/4) | −57.6% (4/4) | −0.9% (3/4) |
| Shared cap | Previous | −24.1% (4/4) | +23.0% (4/4) | −57.8% (4/4) | +0.2% (1/4) |
| Shared cap | rTorrent | +275.5% (0/4) | +2.5% (3/4) | −91.1% (4/4) | +86.4% (0/4) |
| Two requests | Off | −21.2% (4/4) | −25.4% (1/4) | +11.8% (2/4) | +1.1% (1/4) |
| Two requests | Previous | −24.8% (3/4) | −0.9% (2/4) | +12.5% (2/4) | within 0.1% (2/4) |
| Two requests | rTorrent | −49.6% (4/4) | +6388.8% (4/4) | −97.2% (4/4) | +93.2% (0/4) |
| Sequential | Off | +20.0% (1/4) | −15.7% (1/4) | +19.2% (2/4) | −7.0% (3/4) |
| Sequential | Previous | +16.5% (2/4) | −3.4% (2/4) | +22.1% (2/4) | −8.4% (4/4) |
| Sequential | rTorrent | +43.1% (0/4) | +0.7% (2/4) | +0.3% (2/4) | +100.4% (0/4) |

The five four-client comparisons used fresh processes and rotated the labels through the
four execution positions. These are exploratory measurements. The
family-adjusted sign intervals in the matched report are unbounded for these four- and eight-round comparisons. Results for different workloads are never pooled.

### Where the work went

The following medians compare grouping with the same binary switched off.
The two measures of disk work count different operations. A prepared job
goes to a worker. Backend reads cover individual ranges, even when the
worker processes several at once. Voluntary context switches sum the
stable disk-worker threads during the timed interval.

| Workload | Jobs on / off | Backend reads on / off | Disk switches on / off | Write syscalls on / off |
| --- | ---: | ---: | ---: | ---: |
| Uncapped random | 1,537.5 / 6,143 | 6,143.5 / 6,143 | 1,519.5 / 3,497 | 1,988 / 6,341 |
| Paced random | 512.5 / 2,048 | 2,048 / 2,048 | 527.5 / 1,132 | 768.5 / 2,382 |
| Shared cap | 527.5 / 4,094 | 4,095.5 / 4,091.5 | 520.5 / 3,909.5 | 1,029 / 5,719.5 |
| Two requests | 1,024 / 2,048 | 2,048 / 2,046.5 | 1,023 / 2,047.5 | 2,035.5 / 3,067.5 |
| Sequential | 1,160.5 / 1,165 | 622 / 588.5 | 1,155 / 1,162.5 | 1,867 / 1,890 |

## Reading the measurements

Across 14 series the experiment recorded **328 verified process sessions,
424 receiver copies and 24 GiB of payload**. The revised confirmation
uses the new default (`auto`), the same binary with grouping disabled
(`off`), the previous TorrentNG build (`prev`) and stock rTorrent
(`rt`). All use the same fixture within a series. The eight-block
screen, four-client confirmation and two-client retests remain separate.

The "paced random" workload is paced by the receiver. This differs from
a **paced turn** inside TorrentNG, which requires competing peers under
an eligible upload limit. The distinction determines the group size.

| Case | Requests | Verified payload | Outstanding per peer | Offered per peer | Daemon cap | Automatic target |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| 6 | Uncapped random | 96 MiB | 64 | 1,024 MiB/s | None | 4 |
| 3 | Paced random | 32 MiB | 32 | 16 MiB/s | 128 MiB/s | 4 |
| 7 | Four independent random orders | 4 × 16 MiB | 32 | 64 MiB/s | 16 MiB/s total | 8 in paced turns |
| 8 | Shallow random | 32 MiB | 2 | 1,024 MiB/s | None | At most 2 available |
| 5 | Sequential control | 128 MiB | 64 | 1,024 MiB/s | None | Existing contiguous path |

CPU is measured with a process clock over the payload interval. The
interval starts with the first payload sample and ends at the last
receiver's completion sample, before final file hashing. It excludes
daemon launch and initial verification. Start-up bursts and a delayed
first sample can put a short run above its configured rate. Measured
throughput alone does not establish long-run rate compliance.

Latency is measured from sending a request to receiving its complete
response. This includes queuing and any time behind receiver pacing.
With multiple peers, each observation is the largest of the peers'
nearest-rank p99 values. Memory sampling uses Linux process accounting
every 125 ms plus a final sample. Brief peaks may be missed. PSS counts
shared mappings proportionally and excludes some system costs such as
socket buffers. Anonymous and PSS peaks are sampled independently.

## Why four or eight

The [previous trials](seed-windows-20261215.md) found a costly pattern.
A 32 MiB random transfer submitted 2,048 jobs for 2,048 requested blocks.
Contiguous batching could not help. rTorrent's [file-backed upload
path](seed-turns-20261215.md) keeps file ownership across requests.
TorrentNG now shares the scheduling overhead and descriptor for a bounded
set of offsets while retaining owned response buffers.

For each eligible v1 group, a single positioned-read worker acquires one
file lease, fills a pooled frame in request order and checks the path
identity before publishing it. The ranges keep their individual read
credits, rate grants and wire coordinates. A cancellation leaves a hole
in the list of slots to send. It does not shift later offsets. Short or
failed reads never publish partial contents. The worker reads only the
requested ranges. A single job can still issue multiple positioned reads.

The first build used up to eight full 16 KiB blocks throughout. The table
shows median changes in that build relative to disabling the feature in
the same executable. The CPU column also gives the number of favorable
rounds. A lower value helps CPU and p99. A higher value helps throughput.

| Workload | CPU per GiB | Throughput | Worst peer p99 | Prepared jobs on / off |
| --- | ---: | ---: | ---: | ---: |
| Paced random | −34.9% (7/8) | within 0.1% | −6.8% | 258 / 2,048 |
| Uncapped random | −20.4% (6/8) | −7.1% | −26.4% | 770 / 6,143 |
| Four peers sharing a cap | −52.6% (3/4) | +29.9% | −54.3% | 525.5 / 4,094 |
| Two requests outstanding | −23.5% (4/4) | −9.8% | +20.9% | 1,024 / 2,048 |
| Sequential control | −9.8% (2/4) | +11.3% | +34.2% | 1,076.5 / 1,138.5 |

The four-peer sample included a 17.41 CPU s/GiB grouped run. The other
three grouped runs used 4.35–4.72. All four remain in the results.
The sequential path has no intended change. Its spread shows the risk
of overinterpreting a short screen.

A second screen held the executable fixed and changed only the maximum
number of scattered blocks. All clients had 64 requests outstanding and
no daemon rate limit. Four rounds rotated all settings across positions.

| Group limit | CPU s/GiB | MiB/s | p99 ms | Peak PSS MiB | Prepared jobs |
| --- | ---: | ---: | ---: | ---: | ---: |
| Off | 6.09 | 165.80 | 52.89 | 19.88 | 6,143 |
| Two | 3.85 | 213.40 | 35.52 | 19.92 | 3,073.5 |
| Four | 2.54 | 233.09 | 11.37 | 19.90 | 1,538.5 |
| Eight | 5.30 | 114.63 | 54.95 | 19.58 | 770 |

Four beat eight on CPU and throughput in all four pairs. Four beat two
in two pairs on each dimension. **Confidence is moderate in leaving
room for overlap and low in any universal optimum.** A full group of
eight consumes the ordinary connection budget. Two groups of four can
overlap without adding credits. Paced scheduling permits only one group
at a time, so that path keeps eight. Ordinary contiguous reads still
use their existing limits. The revised build also counts each positioned
read in the latency histogram at the shared completion time. The first
build recorded one latency sample for the entire group. All user-visible
p99 measurements use independent receiver clocks.

## Reproduce the comparison

The [benchmark guide](../seed-efficiency-pipeline.md#nonadjacent-peer-reads)
documents the controls and exclusions. The [manifest](../../certification/reports/seed-scatter-20261215/binaries.json)
pins the rTorrent and libtorrent revisions, hashes, Rust release, source
blobs and benchmark scripts. The [measurements](../../certification/reports/seed-scatter-20261215/measurements.csv)
include individual clocks and job counts. Empty cells indicate unavailable
measurements. The accompanying TorrentNG-Scatter-Reads.zip contains replay
patches, raw traces, matched summaries and an offline comparison.

The controlled builds start from commit
`7d52fe707f8d7857bf0c0f16cb0fcc83292b1cb9`. Apply one overlay per
clean checkout. The previous, candidate and revised patches already
include the earlier optimizations. Keeping the base fixed excludes
unrelated changes on main. Performance results refer to these controlled
builds. The [integrated change](https://github.com/snapetech-org/TorrentNG/commit/c4d7270aea218119b83f79e8001164e3c2933e88)
was tested separately on main. Reapplying the published production diff
to the previous overlay reproduced all 16 revised Git blobs exactly
after excluding only the added test sections.

```sh
git apply "$archive/overlays/revised.patch"
cargo build --offline --locked --release -p torrentngd --bin torrentngd
```

Use the measurement scripts at `7111ada1` for the initial screen and
`f80f471b` for confirmation. Run the following once per case with a fresh
output name, using the previous executable for `baseline` and the selected
candidate or revised executable for `daemon`. Cases 3 and 6 have eight
rounds each. Cases 5, 7 and 8 have four each.

```sh
taskset -c 5-8 python3 scripts/native_seed_sweep.py \
  --client "prev=torrentngd:$baseline" --client "off=torrentngd:$daemon" \
  --client "auto=torrentngd:$daemon" --client "rt=rtorrent:$rtorrent" \
  --scatter off=0 --case "$case_id" --client-cpus 1-4 --repeats "$rounds" \
  --os-counters --thread-costs --request-timings --output "$output"
python3 scripts/seed_sweep_report.py "$output" --candidate auto \
  --clients prev off auto rt --cases "$case_id" --repeats "$rounds"
```

To reproduce the group-size screen use case 6 and four rounds with the
initial candidate for all four labels in order `off two four eight`.
Pass `--scatter off=0 --scatter two=2 --scatter four=4 --scatter eight=8`
and use `eight` as the report candidate. The benchmark seed for the initial screen and main confirmation is 20261215.

### Checks and limits

The integrated engine and storage library suites passed 821 and 390
tests. Coverage includes out-of-order requests, cancelled response slots
over TCP, a partially funded group, an invalid suffix, EOF, quota denial,
file replacement and device wait cancellation. All 94 benchmark-tool
tests passed. Workspace formatting and Clippy with warnings denied for
both crates passed with mapped uploads and diagnostics enabled. Early
parallel builds hit memory pressure. The optimized and test builds
completed separately before the timed transfers.

These tests use a private Linux loopback receiver, one active torrent
and warmed files. They do not cover physical rotating disks, SSD tail
latency, a busy NAS, internet peers, mixed downloads, memory pressure
during transfers or a large restored library. Known rotating media,
network mounts and other backends bypass grouping. Unknown backing
devices on selected local filesystems can qualify. Use
`TNG_STORAGE_SCATTER_READS=0` to disable grouping on a hidden slow disk.
