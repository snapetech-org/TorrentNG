# Reusing upload buffers across group sizes, 17 December 2026

**Keep the eight-block profile as the memory reference.** Pairing buffers
reduced idle memory but left up to 1 MiB of 128 KiB frames checked out
at once. On two sustained fixtures pair used 18.7% more aggregate CPU
than split. Neither wide treatment met the historical 10.64 MiB ceiling
in any of the eight rounds. Both settings remain opt-in.

## Sustained random requests

Four peers each verified 64 MiB under a shared 16 MiB/s cap. Each arm
has four runs per fixture. The combined rows reuse the common arms
across fixtures and add no launches. These are the
[summary statistics](../../certification/reports/seed-frames-20261217/summary.csv)
from 80 scored transfers across all workloads, totaling 18.5 GiB.

| Fixture | Arm | CPU-s/GiB | MiB/s | Peak PSS MiB | Worst p99 ms | Idle KiB |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| First | Split | 13.624 | 15.85 | 11.625 | 327.2 | 1712 |
| First | Pair | 13.817 | 15.69 | 11.361 | 359.2 | 1224 |
| First | Previous | 12.331 | 15.67 | 10.799 | 315.1 | 712 |
| First | rTorrent | 4.240 | 15.98 | 11.726 | 1083.0 | — |
| Second | Collect | 9.809 | 15.99 | 10.653 | 265.2 | 680 |
| Second | Split | 5.689 | 16.10 | 11.443 | 210.5 | 1456 |
| Second | Pair | 9.114 | 15.92 | 11.289 | 250.2 | 1144 |
| Second | rTorrent | 2.376 | 16.47 | 11.779 | 975.1 | — |
| Both | Split | 9.656 | 15.95 | 11.554 | 279.4 | 1568 |
| Both | Pair | 11.465 | 15.78 | 11.361 | 300.8 | 1184 |
| Both | rTorrent | 3.308 | 15.99 | 11.752 | 985.0 | — |

On the second fixture, limiting the current build to eight scattered
blocks brought median peak PSS to 10.653 MiB, about 14 KiB above target.
Two of the four launches cleared it. The new collect and previous
results come from different fixtures. Their difference is not a paired
estimate of a build change.

Comparing the same executable, split reduced CPU by 42.0% versus collect
on the second fixture. Split won three of four rounds. Its median peak
PSS rose by 809 KiB. Split also saw less VM CPU steal, a median 1.61%
versus 4.63%. The experiment cannot isolate the CPU effect of wider
reads from host variability to that precision.

Across both fixtures, pair reduced median idle buffers by 384 KiB
and median peak PSS by 197 KiB versus split. The
[matched data](../../certification/reports/seed-frames-20261217/pairs.csv)
show a lower peak in six of eight rounds and lower CPU in two. Dropping
any one paired round leaves a CPU increase of 3.7% to 39.9%. Median
steal was higher during pair runs. The evidence is strong enough to
keep the setting off, with lower confidence in the exact CPU penalty.

Pair used less peak PSS and delivered lower worst-peer p99 than rTorrent
in all eight rounds. rTorrent used less CPU in all eight. Nearly equal
throughput under a configured limit does not establish equal maximum
capacity.

## Why the memory saving stopped

The [per-class observations](../../certification/reports/seed-frames-20261217/classes.csv)
show that the new collect profile never checked out more than 512 KiB
of 128 KiB buffers in the four sustained runs. Pair removed the separate
256 KiB class from those scattered transfers but checked out up to
1,024 KiB in the 128 KiB class. Four simultaneously funded sixteen-block
groups need twice the live payload of four eight-block groups. Pool
reuse can prevent stranded idle allocations. It cannot shrink live data.

The next test should limit simultaneous expansion during automatic
rate admission. When more than eight full blocks are already outstanding
on a peer, leave the other peers eligible for eight blocks. Track the
resulting funded widths, throughput, latency and class peaks as well
as CPU and PSS. A backed-up peer must not prevent service to others.

## Short and single-peer controls

Short used four receivers of 16 MiB each at the same cap. Warm used
a 512 MiB fully resident file. Evicted started with no pages resident
for a 96 MiB file. Both single-peer cases were uncapped.

| Fixture | Arm | CPU-s/GiB | MiB/s | Peak PSS MiB | Worst p99 ms | Idle KiB |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Short | Split | 12.737 | 15.60 | 11.111 | 417.6 | 1240 |
| Short | Pair | 10.544 | 15.39 | 10.973 | 482.0 | 1024 |
| Short | Previous | 7.193 | 16.31 | 10.466 | 185.3 | 464 |
| Short | rTorrent | 3.678 | 20.32 | 11.934 | 959.2 | — |
| Warm | Split | 1.737 | 358.99 | 10.041 | 7.9 | 192 |
| Warm | Pair | 1.963 | 304.00 | 10.138 | 17.7 | 192 |
| Warm | Previous | 1.704 | 347.46 | 10.005 | 6.5 | 192 |
| Warm | rTorrent | 1.873 | 339.13 | 11.205 | 7.9 | — |
| Evicted | Split | 2.043 | 383.66 | 9.783 | 16.7 | 160 |
| Evicted | Pair | 3.392 | 319.67 | 9.742 | 20.4 | 160 |
| Evicted | Previous | 4.035 | 267.18 | 10.002 | 19.6 | 160 |
| Evicted | rTorrent | 2.492 | 238.03 | 11.158 | 35.6 | — |

## Interpreting the variation

The previous eight-block binary used 3.27 to 20.11 CPU-s/GiB across
the first four sustained rounds. The same rTorrent binary ranged from
2.90 to 7.47. Pair had lower CPU than split in all four short rounds,
yet won just one sustained CPU pair on that first fixture. Removing
one sustained round at a time changes the estimate from 12.2% less
CPU to 27.8% more. No observations were removed from the main result.

The single-peer controls provide another check. Neither single-peer
setting checked out two 128 KiB frames simultaneously in the warm
comparison. Both ran the same file with the same available frame
sizes, yet aggregate CPU differed by 13%. Differences between these
two arms on a single peer cannot establish a benefit from pairing.
The median warm peak missed the historical 9.86 MiB target on both
arms and on the previous executable.

## Live peer checks

All [13 scenarios](../../certification/reports/seed-frames-20261217/controls.csv)
verified 430 MiB. A standalone cancel after response delivery began
raced 11 of 28 speculative replies. All other requested blocks
remained valid, including seven different cuts through a fragmented
message, a one-request window and half-close. There were no late
replies among the other 352 cancellations during scripted global
and torrent rate changes.

In [66 common 250 ms intervals](../../certification/reports/seed-frames-20261217/fairness.csv)
every peer received payload. Median Jain fairness was 0.990, with
a minimum of 0.707. These checks cover local TCP peers and controlled
stalls. They do not establish behavior on a live swarm or with a
large idle torrent library.

## What changed

The [previous comparison](seed-driver-20261217.md) found a CPU improvement
when the maximum scattered read grew from eight to sixteen full blocks.
That trial also increased median peak proportional set size (PSS) by
955.5 KiB. This experiment separates the benefit of wider reads from
the cost of retaining two different sizes of storage buffer.

The [two-frame path](../../crates/rt-storage/src/scheduler/scatter.rs)
holds a single group of offsets through rate admission, file identity
checks, the optional cache probe, worker fallback, read completion
and socket settlement. A 16-block group may draw two 128 KiB frames
from the same class used by an eight-block group. For 9–15 funded
blocks only the tail needs a second reservation. Its charge follows
the existing size classes. Failure to reserve that second frame drops
the first. Short reads and a failed last block never publish a prefix.

The writer indexes the original slots in both buffers. An omitted
request does not shift later data. Existing contiguous callers and
retained cache entries keep a single backing. No extra worker job,
second file lookup or payload copy is required for the second half.
The feature is opt-in.

The [pool counters](../../crates/rt-storage/src/frame.rs) measure
checked-out and idle vector capacity in each size class under the
existing free-list lock. The independent high-water marks cover the
process lifetime, including preparation. Do not add them to estimate
simultaneous usage. The end-of-transfer idle count, the maximum
capacity checked out, and sampled process PSS measure different
things. Anonymous mappings, registered storage and allocations
outside the pooled classes are outside the class counters.

## Test design

Each arm used a fresh process. All transfers used deterministic private
loopback peers, including randomized requests and receiver verification.
Each four-round crossover put every arm in every launch position once.
Request sequences changed each round and were shared within a round.

| Arm | Executable | Max scattered blocks | Frame policy |
| --- | --- | ---: | --- |
| Previous | Earlier compact build | 8 | Single |
| Collect | Current compact build | 8 | Single |
| Split | Current compact build | 16 | Single |
| Pair | Current compact build | 16 | Two when funded above 8 |
| rTorrent | Pinned native build | — | Native |

The four original comparisons used previous as a regression control.
The second sustained fixture replaced it with collect to hold the
executable constant for all TorrentNG arms. The receiver threshold
was eight requests. Other requested settings included a shared
refill deadline, no overlapping dispatch at refill, one glibc arena,
thread cache depth one, demand prefetch, hybrid-confirm reads, and
startup text reclaim. Owner training was enabled and runtime owner
scheduling was disabled.

CPU is summed process time per verified GiB. The other headline
figures are medians of per-launch measurements, including each
launch's worst receiver p99. The payload window runs from the first payload sample
to payload completion. Short bursts can exceed a configured rate over
that window. The [run table](../../certification/reports/seed-frames-20261217/runs.csv)
also includes work between the initial sample and the first payload.

The [source record](../../certification/reports/seed-frames-20261217/source.json)
and [runtime profiles](../../certification/reports/seed-frames-20261217/profiles.json)
identify the exact inputs. Both compact builds used the same training
recipe and compiler. The pinned
[rTorrent](https://github.com/rakshasa/rtorrent/commit/0c23d278a7838402d4cec9689bf71e051332be67)
and [libtorrent](https://github.com/rakshasa/libtorrent/commit/392030e0fddbe4e423d059d9322382cf44aaaaf6)
sources were version 0.16.28. See the [reproduction commands](../seed-efficiency-pipeline.md#measure-frame-reuse-within-one-wide-upload).
