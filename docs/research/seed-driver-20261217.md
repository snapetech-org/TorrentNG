# TCP request timing, storage width and CPU placement, 17 December 2026

**Keep the existing eight-request timing for the compact Linux seed profile.**
The conditional wait cut receive wakes by 24.7% but changed total CPU
by just −0.6% in the sustained comparison. It used 171.5 KiB more
median peak PSS than the same executable with the earlier timing.
The earlier timing cleared the 10.64 MiB capped target in the first
series and missed it by 49 KiB across both series. Wider storage reads
saved 27.5% CPU in the second comparison at a cost of 0.93 MiB.
They missed the target in every sustained trial. The daemon defaults remain unchanged.
Single-CPU pinning lost all four sustained CPU pairs against the pool.

## First comparison with four receivers sharing a 16 MiB/s upload limit

Each row covers four 256 MiB transfers. **Collect** uses the previous
timing on today's executable. **Gather** enables the conditional wait
in the same executable. **Previous** uses the exact earlier binary
with collect timing. Each round used the same fixture and request
order for all clients and each client ran in every position once.

| Client | CPU-s/GiB | MiB/s | Peak PSS MiB | Within target | Worst p99 ms | Full MiB/s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Collect | 5.266 | 16.08 | 10.625 | 3/4 | 211 | 16.07 |
| Gather | 5.233 | 16.08 | 10.793 | 1/4 | 196 | 16.06 |
| Previous | 6.320 | 16.08 | 10.633 | 2/4 | 222 | 16.07 |
| rTorrent | 2.598 | 16.45 | 11.685 | 0/4 | 969 | 15.98 |

Collect used 9.1% less median peak PSS than rTorrent and its slowest
receiver's p99 was 78% lower. It used 103% more CPU. Both clients
averaged close to the configured rate over the full measurement
window. Payload timing starts at the first byte. Full timing starts at
connection setup. Both end at payload completion and use the same
verified bytes.

**Confidence is high** that rTorrent won this capped CPU comparison.
It won all four pairs against each TorrentNG profile. **Confidence
is low** that the new timer reduces CPU. Each timing won two pairs
and the change ranged from −17.3% to +22.6% when omitting one pair
at a time. The four separate short rounds went against gather by
36.5% in total CPU, also with two wins and a sign change when
omitting one round. Keep every observation.

The previous executable measured 3.314 CPU-s/GiB and 10.338 MiB PSS in
the [earlier series](seed-pulse-20261217.md). Its higher CPU and memory
here occurred without any binary or profile change. The fixture, request
order, client mix and host conditions differed between studies.
A comparison to the historical low alone would overstate the regression.
Within this run the new executable with collect timing used 16.7% less
total CPU than previous. It won two pairs and the result depends on
one round. The difference in median peak PSS was just 8 KiB.

## What changed at the socket

The pinned libtorrent [receive loop](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/protocol/peer_connection_leech.cc#L351-L404)
lets a seeding connection fill the protocol buffer. It returns after a
short read if no partial message remains. TorrentNG already drains
complete buffered requests together. A timed receive threshold can
still expire in the middle of a run of replacement requests.

[Gather](https://github.com/snapetech-org/TorrentNG/commit/7bf98b35e552994ba5c0472a8ef8dad075873ecb)
uses one nonblocking, non-consuming TCP peek at the first deadline.
It requires a busy complete plaintext Linux seed, a raised receive
threshold, an empty decoder buffer and a ready backlog. An empty
queue or a short run of whole request-shaped frames can wait until
one millisecond after the original timer. The normal decoder still
validates coordinates and length. A partial frame, visible control
message, socket error, empty EOF or a full window gets no extension.
The second deadline cannot renew. Commands stay live, and controls
arriving after the peek can wait for the remaining interval. Timer
delivery depends on scheduler latency.

### Separate instrumented transfers

Each arm sent 256 MiB across four 64 MiB transfers. The first four
arms used the exact previous binary. The last two used the current
binary in a separate matched trial. Debug logging adds work, including
a peek on collect timeouts, so these runs are excluded from CPU scores.
Requests per poll divides all handled requests by awaited decoder polls,
including pending polls. Opportunistic drain polls are outside the count.

| Policy | Receive wakes | Decoder polls | Requests/poll | Single request runs | Final timer expirations |
| --- | ---: | ---: | ---: | ---: | ---: |
| Immediate | 14,220 | 32,762 | 0.500 | 13,427 | — |
| Fixed pause | 4,128 | 8,738 | 1.875 | 2,312 | — |
| Four requests | 9,894 | 23,835 | 0.687 | 7,863 | 286 |
| Eight requests | 5,554 | 15,871 | 1.032 | 3,944 | 681 |
| Collect | 6,550 | 18,676 | 0.877 | 4,866 | 888 |
| Gather | 4,930 | 15,324 | 1.069 | 3,128 | 743 |

Of the 888 collect timeouts, 592 had a short run of complete request
frames, 137 were empty and 159 already had a full window of bytes.
None fell in the remaining category of fragments, controls, buffered
decoder data or socket errors. A full window counts bytes without
examining frame types. These counts describe the new trial. They
cannot reconstruct the 861 expirations in the earlier study.

Gather had 961 first timeouts. Of these, 630 had short request runs,
140 were empty and 191 were full. The timer extended 446 times.
Of the extensions, 228 reached the final deadline. In the other 218
the socket or a control event ended the wait. Rate grant deadlines
rose from 617 to 655. Fewer decoder wakes can coexist with a higher
cost elsewhere in the same task.

In the scored sustained transfers, the mean driver cost rose from
4.486 to 4.580 CPU-s/GiB while the disk and storage workers fell from
0.756 to 0.634. The clients recorded no worker cache misses on this
warm fixture. Client CPU steal varied considerably. Per-thread CPU
and steal counters help locate variation. They do not establish a
cause or justify correcting the process CPU totals.

## Separate storage reads from the receive threshold

**Split** lets storage plan up to sixteen blocks while the socket still
collects eight replacement requests. It uses collect timing. On this
machine the main advantage came with fewer output calls. In the sustained
series each TorrentNG configuration had a median of 16,363.5 process
read calls per transfer. Median writes fell from 3,962.5 to 2,397.5
with split. Voluntary switches on the runtime thread rose from 4,969
to 8,089. These counters include work from the entire
process and the runtime threads.

The short screen crossed two read sizes and two timer settings on one
executable. All four treatments used the eight-request threshold.

| Timing | Maximum read blocks | CPU-s/GiB | MiB/s | Peak PSS MiB | Worst p99 ms | Idle frames KiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Collect | 8 | 4.615 | 16.40 | 10.297 | 191 | 464 |
| Collect | 16 | 3.107 | 16.40 | 10.775 | 192 | 784 |
| Gather | 8 | 3.981 | 16.32 | 10.439 | 189 | 464 |
| Gather | 16 | 3.622 | 16.41 | 10.840 | 191 | 848 |

On collect timing, wider reads saved 32.7% CPU and won all four short
pairs. On gather timing the saving was 9.0% with two wins and a
sign change when omitting a pair. We took collect timing forward.

### Second sustained comparison

| Client | CPU-s/GiB | MiB/s | Peak PSS MiB | Within target | Worst p99 ms | Idle frames KiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Collect | 6.208 | 16.07 | 10.766 | 1/4 | 224 | 640 |
| Split | 4.503 | 16.10 | 11.699 | 0/4 | 219 | 1,456 |
| Previous | 5.235 | 16.08 | 10.704 | 2/4 | 203 | 672 |
| rTorrent | 2.548 | 15.95 | 11.808 | 0/4 | 1,007 | — |

**Confidence is moderate** in the CPU saving on this workload. Split
won all four paired rounds against collect, saving 27.5% in total.
The range after omitting any paired round was 21.5–30.8% saved. The
last split launch was interrupted before a result was written. The
other fifteen launches were retained unchanged. The missing position
ran again with the same binary copies, workload, fixture digest,
request order and CPU sets. Omitting the entire fourth round still
leaves a 21.5% CPU saving. Split won only two CPU pairs against
the older binary. It used 76.7% more CPU than rTorrent.

Split had lower peak PSS, higher payload throughput and lower
worst-peer p99 than rTorrent in all four paired rounds. The median
peak PSS advantage was only 0.109 MiB. Median peak RSS was 12.535
versus 12.857 MiB. Peak PSS relative to rTorrent and the absolute
memory target answer different questions here.

**The memory cost rules out a default change.** The median peak grew
by 955.5 KiB and the pool held 816 KiB more after transfer. The
[frame pool](../../crates/rt-storage/src/frame.rs) uses separate
128 and 256 KiB size classes for eight and sixteen full blocks.
One idle class cannot satisfy a request for the other. An end-of-run
counter cannot assign ownership of the earlier memory peak. The
separate peak anonymous and file-backed measurements rose by 0.754
and 0.173 MiB. The next memory experiment should measure active and
idle bytes by size class during the transfer and test reuse of two
128 KiB frames for one wide write. Preserve the active allocation cap,
frame lifetimes and partial-write accounting.

### Repeatability of the memory baseline

Both sustained comparisons include the same three controls, eight
runs per control on two distinct fixtures. The following rows reuse
those observations. Neither experimental treatment is included.

| Client | CPU-s/GiB | MiB/s | Peak PSS MiB | Within 10.64 MiB | Worst p99 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Collect | 5.737 | 16.08 | 10.688 | 4/8 | 219 |
| Previous | 5.778 | 16.08 | 10.633 | 4/8 | 212 |
| rTorrent | 2.573 | 15.98 | 11.689 | 0/8 | 987 |

Collect missed the historical target by 49 KiB and measured 56 KiB
above the earlier file. It used 8.6% less median peak PSS than
rTorrent. Total CPU differed from previous by −0.7%, with three
wins in eight pairs. The small apparent CPU advantage over previous
in the combined data is inconclusive. rTorrent won all eight CPU
pairs. Keep the previous binary available for reproduction.

## Short transfers and single-peer controls

| Workload | Client | CPU-s/GiB | MiB/s | Peak PSS MiB | Worst p99 ms |
| --- | --- | ---: | ---: | ---: | ---: |
| Short capped | Collect | 3.183 | 16.37 | 10.408 | 166 |
| Short capped | Gather | 4.346 | 16.35 | 10.655 | 204 |
| Short capped | Previous | 4.340 | 16.30 | 10.429 | 205 |
| Short capped | rTorrent | 2.386 | 15.95 | 11.835 | 1,945 |
| Warm | Collect | 1.420 | 363.39 | 9.785 | 9.0 |
| Warm | Gather requested | 2.045 | 302.19 | 9.914 | 8.5 |
| Warm | Previous | 1.453 | 378.52 | 9.914 | 6.6 |
| Warm | rTorrent | 1.972 | 303.36 | 11.220 | 19.0 |
| Evicted | Collect | 3.189 | 272.58 | 9.594 | 21.5 |
| Evicted | Gather requested | 4.599 | 154.25 | 9.668 | 73.1 |
| Evicted | Previous | 4.335 | 199.96 | 9.959 | 18.1 |
| Evicted | rTorrent | 2.364 | 277.46 | 11.134 | 27.7 |

**Warm** used a 512 MiB file with every page resident at the start.
Collect met the 9.86 MiB historical memory target in three of four
launches. It won all four CPU pairs against rTorrent and used 28.0%
less total CPU. The median delivery rate was 19.8% higher. None of
the clients issued physical process reads in this series.

**Evicted** started with zero resident file pages. Device reads were
96.0–96.2 MiB for each 96 MiB transfer. The device counter includes
other users. Process-level attribution differed between clients.
Collect used 34.9% more CPU than rTorrent with 1.8% lower median
throughput. Two individual rounds favored each application.

Both single-peer controls were uncapped. The shared pulse and raised
threshold cannot engage on these cases. The difference between gather
requested and collect on the same file is consequently evidence of
measurement variability. Avoid attributing it to the extra timeout.

## Live peer behavior

All [26 loopback scenarios](../../certification/reports/seed-driver-20261217/controls.csv)
verified their payloads, 430 MiB per profile. Controls included 32- and
96-request windows, split refills, short frames, serial tails, TCP
half-close, a stalled peer, staggered joins, different pieces and live
global and per-torrent rate changes.

Across [127 whole 250 ms intervals](../../certification/reports/seed-driver-20261217/fairness.csv)
with four synchronized active peers, every peer received data in every
interval. After changing back to 16 MiB/s, the four live rate tests
measured 15.98–16.05 MiB/s. Each low-rate phase had only one complete
interval. At a requested 4 MiB/s, observations were 3.94–4.19 MiB/s.
The short initial 16 MiB/s intervals reached 18–19 MiB/s under burst
credit. These observations do not measure instantaneous compliance.

The separate clock and live rate controls saw zero late replies
after 352 cancels per profile. The refill scenarios deliberately raced
the response. Collect saw 10 late replies in 28 cancels and gather
saw 9 in 28. They do not identify how many bytes were already in flight.
These totals describe the configured profiles. The new extension
activated four times during the split 96-request gather control and
zero times in the other three refill controls. A one-reply difference
cannot establish that the extension changes cancellation behavior.

## CPU placement

The [placement runner](../../scripts/compare_seed_affinity.py) uses
four independent fixtures per workload. Each fixture and request
sequence is shared by four launches. Both applications run on the
four-CPU pool and on one rotating CPU from that pool. Each combination
visits every launch position once. The receivers keep CPUs 5–8. The
per-process CPU samples must match the planned masks at both
measurement endpoints. These observations stay separate from the
timing and storage comparisons.

| Workload | Placement | Client | CPU-s/GiB | MiB/s | Peak PSS MiB | Worst p99 ms |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| Short | Pool | Collect | 6.556 | 16.40 | 10.704 | 219 |
| Short | One CPU | Collect | 4.082 | 16.33 | 10.330 | 190 |
| Short | Pool | rTorrent | 2.774 | 15.90 | 11.904 | 1,945 |
| Short | One CPU | rTorrent | 1.918 | 15.87 | 11.784 | 1,944 |
| Sustained | Pool | Collect | 4.210 | 16.07 | 10.667 | 201 |
| Sustained | One CPU | Collect | 6.255 | 16.03 | 10.697 | 255 |
| Sustained | Pool | rTorrent | 2.902 | 16.40 | 11.678 | 988 |
| Sustained | One CPU | rTorrent | 3.019 | 15.97 | 11.781 | 973 |

**Do not pin the service to one CPU on these results.** In the
[short trials](../../certification/reports/seed-driver-20261217/affinity-pairs.csv)
both clients saved CPU with pinning. Collect used 37.7% less CPU,
rTorrent 30.9% less and each won three of four pairs against its
own pool runs. The [longer trial](../../certification/reports/seed-driver-20261217/affinity-long-pairs.csv)
reversed the direction. One CPU cost collect 48.6% more, lost all
four pairs and raised worst-peer p99 by 54 ms. The median CPU steal
measurement for collect rose from 0.67% to 3.36% of the allowed CPU
time. Changing the mask can affect thread counts, available capacity
and exposure to other guests. This experiment cannot isolate migration
cost. Keep the same CPU pool for both clients in future comparisons.

## Reproduction and limits

The [recorded builds](../../certification/reports/seed-driver-20261217/source.json)
use the same compiler and layout training recipe. The
[profile file](../../certification/reports/seed-driver-20261217/profiles.json)
includes the binary digests. The [engine](https://github.com/snapetech-org/TorrentNG/commit/7bf98b35e552994ba5c0472a8ef8dad075873ecb)
and previous executable used owner training with runtime ownership
disabled. Both used one allocator arena, glibc cache depth one,
hybrid-confirm storage and demand prefetch. The pinned
[rTorrent](https://github.com/rakshasa/rtorrent/commit/0c23d278a7838402d4cec9689bf71e051332be67)
and [libtorrent](https://github.com/rakshasa/libtorrent/commit/392030e0fddbe4e423d059d9322382cf44aaaaf6)
were version 0.16.28.

Use the [TCP comparison commands](../seed-efficiency-pipeline.md#check-whether-short-tcp-request-runs-benefit-from-a-longer-wait)
with the default seeds for short, capped, warm and evicted. Each launch
uses private loopback transfers with deterministic content and verified
receiver hashes. The four clients share the request order within a round
and change order between rounds. Clients used CPUs 1–4 and receivers
5–8 except in the placement trial. The four-peer tests used random
requests with a 32-block window. Short uses 16 MiB per receiver and
sustained uses 64 MiB. Single-peer tests used a 64-block window.

[CPU totals](../../certification/reports/seed-driver-20261217/summary.csv)
divide summed process CPU time by summed verified GiB. Other headline
columns are medians of launch observations, with p99 taken from the
slowest receiver in each launch. Memory is sampled peak proportional
set size. A 125 ms sampler can miss short peaks. Separate file and
anonymous peaks need not occur together. The
[matched comparisons](../../certification/reports/seed-driver-20261217/pairs.csv)
omit each paired round once for sensitivity. The ranges are descriptive
and apply to this host. Inspect [raw measurements by launch](../../certification/reports/seed-driver-20261217/runs.csv)
and [diagnostic events](../../certification/reports/seed-driver-20261217/wakes.csv)
separately. These runs cover Linux TCP seeding on one virtual machine.
They do not qualify mixed uploads and downloads, encrypted traffic,
uTP, spinning disks or a real WAN.
