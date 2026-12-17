# Limiting concurrent wide uploads, 17 December 2026

**Keep both wide settings opt-in.** Limiting outstanding credit brought
the peak use of 128 KiB frames down by 37.5% in all four rounds.
Median process PSS fell by 238 KiB versus unrestricted pairing, at a
cost of 13.7% more CPU. The eight-block control remains the best of
these three settings for memory. The faster wide settings still cost
more CPU than rTorrent.

## Four receivers sharing 16 MiB/s

All 16 launches verified their payloads, totaling 4 GiB. Collect limits
scattered reads to eight blocks. Pair allows sixteen using two pooled
frames. Bounded adds the new credit check to pair. The
[summary](../../certification/reports/seed-bounded-20261217/summary.csv)
covers four launches per setting. Idle KiB measures pooled capacity
left over at the end. Worst p99 is the slowest receiver's 99th
percentile request latency in each launch, summarized by its median.

| Profile | CPU-s/GiB | MiB/s | Peak PSS MiB | At or below 10.64 MiB | Worst p99 ms | Idle KiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Collect | 7.083 | 15.98 | 10.638 | 2/4 | 287.3 | 656 |
| Pair | 5.706 | 16.03 | 11.362 | 0/4 | 233.0 | 1184 |
| Bounded | 6.490 | 16.07 | 11.130 | 0/4 | 254.6 | 824 |
| rTorrent | 3.144 | 15.93 | 11.940 | 0/4 | 963.8 | — |

The eight-block setting had a median peak of 10,893 KiB, about 2 KiB
below the [historical target](seed-baseline-20261216.md). Only two
of the four launches met the target. The earlier
[10.438 MiB confirmation](seed-owner-20261216.md) is still about
205 KiB lower. That comparison spans different builds and fixtures.
Treat the difference as a remaining gap in the measurements.
It cannot identify a particular change as the cause.

All three TorrentNG profiles used less peak PSS and had lower
worst-peer p99 than rTorrent in every round. rTorrent used less CPU
in every round. Even the cheapest TorrentNG profile on aggregate CPU,
pair, used 81.5% more CPU per GiB. The 16 MiB/s cap limits what this
says about maximum throughput.

Bounded used 8.4% less CPU than collect overall, winning three rounds.
Dropping one matched round at a time gives a range from 25.5% less to
13.8% more. The corresponding change against pair stays unfavorable,
from 5.8% to 28.9% more. Collect itself varied from 4.66 to 11.53
CPU-s/GiB. Median VM CPU steal ranged from 0.77% to 1.64% across the
four profiles. Keep all runs and treat exact CPU differences between
TorrentNG settings as uncertain.

## Where the memory went

The 128 KiB class peaked at 1,024 KiB for pair and 640 KiB for bounded
in every round. Collect peaked at 512 KiB three times and 384 KiB once.
The bounded setting held 360 KiB less idle capacity than pair at
the median. It still cost 504 KiB more peak PSS than collect.

The [memory table](../../certification/reports/seed-bounded-20261217/pages.csv)
separates measurements taken before the receivers connect from the
peak of each metric during transfer. All figures below are medians
in KiB. Peak values can occur at different times, and medians of
components need not sum to the median total.

| Profile | Pre-transfer file PSS | Peak file PSS | Pre-transfer anonymous | Peak anonymous | Peak PSS |
| --- | ---: | ---: | ---: | ---: | ---: |
| Collect | 6367 | 6943 | 3146 | 3890 | 10893 |
| Pair | 6329 | 7257 | 3152 | 4354 | 11635 |
| Bounded | 6603 | 7463 | 3148 | 4004 | 11397 |
| rTorrent | 8294.5 | 9268.5 | 2918 | 2958 | 12226.5 |

Against pair, the limited setting saved 350 KiB of median peak
anonymous memory. Its median peak file-backed PSS was 206 KiB higher.
A 274 KiB difference in file-backed PSS was already present before
the receivers connected. This explains why counting saved buffers
overstates the observed reduction in process memory. File PSS includes
all mapped files. The measurements cannot attribute the difference
to any one function, library or type of mapping.

## Where to look for CPU next

The bounded profile spent 5.121 CPU-s/GiB on Tokio worker threads
and 1.339 on disk and storage threads. Pair spent 4.769 and 0.910.
Even the Tokio threads alone used more CPU than rTorrent's entire
process at 3.144. This limits the benefit of optimizing disk workers
alone. The fixtures started resident and no client recorded physical
file reads during the payload window.

In the pinned libtorrent source, the
[peer write handler](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/protocol/peer_connection_leech.cc#L586-L635)
moves from a message header to payload and back to the next message
while progress is possible. Its
[chunk path](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/protocol/peer_connection_base.cc#L737-L789)
sends unencrypted data from a chunk iterator, accounts for actual
bytes and suspends writable polling at zero quota. Its
[socket helper](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/net/socket_stream.h#L60-L66)
calls send. A zero process syscw counter for rTorrent cannot mean
it avoided all send calls.

The [peer loop](../../crates/rt-engine/src/torrent_task.rs) already
starts some refills immediately and can join ready writes. Measure
how often an eight-block send actually returns control to Tokio,
which futures first return pending and how much CPU belongs to
intake, grant, storage and completion. If the next fully authorized
group frequently becomes ready in the same poll, test continuing
directly through one more group after dropping the first buffer.
Keep per-group fairness and cancel checks, and yield on cold reads
or socket pressure. Compare polls per verified GiB, peak live capacity
and tail latency against collect. Separately sample executable
mappings to distinguish changes in resident code from other files.

## What the receivers saw

The [grant histograms](../../certification/reports/seed-bounded-20261217/grants.csv)
come from six additional transfers using a separate
[diagnostic build](../../certification/reports/seed-bounded-20261217/diagnostic.json).
The four receivers in each run requested sequential bursts on different
starting pieces. That allows sixteen contiguous blocks even under the
eight-block limit on scattered reads. Each setting ran twice and
delivered 6,144 verified blocks, or 96 MiB.

| Setting | Eight-block grants | Sixteen-block grants | Vectored write attempts |
| --- | ---: | ---: | ---: |
| Collect | 16 | 376 | 392 |
| Pair | 16 | 376 | 392 |
| Bounded | 220 | 274 | 494 |

The limit caused 792 requested blocks to wait for a later grant
across the two runs. Both runs delivered exactly the funded payload.
No write failed. The bounded profile made 26% more write attempts for
the same payload. These sequential traces demonstrate the scheduling
effect. They cannot measure its CPU cost in the random workload.

The [13 live controls](../../certification/reports/seed-bounded-20261217/controls.csv)
verified 430 MiB including a stalled receiver, split requests, late
joins, half-close and changes in the global and per-torrent limits.
A standalone cancellation raced 12 of 28 speculative replies,
compared with 11 in the earlier experiment. There were no late
replies among the other 352 cancellations. Every peer received data
in all [62 shared 250 ms intervals](../../certification/reports/seed-bounded-20261217/fairness.csv).
Median Jain fairness was 0.990 and the minimum was 0.890.

## Checks on the measured revision

The selected Rust tests passed 1,817 cases across eight test binaries.
The two ignored entries were a local encoder timing test and a subprocess
entry point. All 242 Python tests passed. Formatting and Clippy with
warnings denied passed on the checked targets, including the diagnostics
build. The compact link succeeded with a warning about ordering three
external symbols (`__udivti3`, `__floattidf` and `round`). All three
TorrentNG settings used the same linked image.

## How the scheduler works

The earlier [frame experiment](seed-frames-20261217.md) removed the
256 KiB buffer class for wide scattered uploads. Four concurrent
sixteen-block groups could still check out 1 MiB from the 128 KiB
class. This test changes which requests receive credit before any
new storage buffers are acquired.

The [rate scheduler](../../crates/rt-engine/src/transfer/rate.rs)
checks its existing unsettled credit when sizing an automatic upload.
If any peer already holds more than 128 KiB, the next automatic turn
can still fund eight 16 KiB blocks. Without that pressure a turn can
fund sixteen under the usual size, rate and fairness rules. The
scheduler checks again when granting a previously planned request.
It consults the ordered peer index only for eligible small swarms of
at most four peers. There is no new timer, waiting queue or lock.

With four simultaneously pending sixteen-block plans and full buckets,
the deterministic test grants 16, 8, 8 and 8 blocks. That is 640 KiB
of credit versus 1,024 KiB with the limit off. A parked peer holds
no credit. Refund, settlement, peer removal and limit changes continue
to use the same ledger. This bounds expansion based on credit. It
does not impose a hard limit on process memory or outstanding frames.

## Reproduction

All three TorrentNG settings used a single copy of the
[optimized executable](../../certification/reports/seed-bounded-20261217/build.json).
The [build record](../../certification/reports/seed-bounded-20261217/source.json)
and [profile file](../../certification/reports/seed-bounded-20261217/profiles.json)
pin the source, compiler inputs and runtime settings. The reference
was the same native rTorrent and libtorrent 0.16.28 combination as
in the earlier frame experiment.

Use the [bounded comparison](../seed-efficiency-pipeline.md#limit-overlapping-wide-grants)
with the default seed 1746017. The workload has four receivers, 64 MiB
per receiver, random requests, a 32-request window and a shared cap of
16 MiB/s. Each arm runs in each position once across four rounds.
Private loopback and a warm file isolate this application workload.
No long-running or public-swarm result is implied.

CPU-s/GiB divides total process CPU time by total verified GiB.
Throughput, sampled peak PSS and the worst receiver p99 are medians
over launches. See the [individual runs](../../certification/reports/seed-bounded-20261217/runs.csv),
[paired sensitivity](../../certification/reports/seed-bounded-20261217/pairs.csv)
and [class observations](../../certification/reports/seed-bounded-20261217/classes.csv).
High-water marks for different classes need not coincide. Idle bytes
are measured after payload completion.
