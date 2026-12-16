# Upload queue cost and the remaining rTorrent gap

15 December 2026 · Linux x86-64 · Private TCP loopback on ext4

**TorrentNG is faster and cheaper on CPU for the large warm file.
It still loses on memory and sustained capped CPU.** The new queue
uses less storage and CPU in isolation. End-to-end results against the
previous daemon vary by workload. The ordinary build needs attention
under the cap.

[Measurement tables](../../certification/reports/seed-groups-20261215)
cover 215 timed launches and 44.3125 GiB of verified payload.
Comparisons below show the median paired percentage change against
rTorrent. Lower CPU, PSS and latency are better. Higher throughput is
better. The CPU and speed column counts pairs that won on both at once.
The two capped workloads have different total sizes. Compare builds
within a row's own series.

## Ordinary release

| Workload | CPU/GiB | Throughput | Peak PSS | Worst p99 | CPU and speed |
| --- | ---: | ---: | ---: | ---: | ---: |
| Warm 512 MiB | −37.7% | +73.6% | +116.4% | −43.0% | 2/3 |
| Warm 512 MiB repeat | −27.0% | +66.2% | +116.1% | −53.5% | 6/6 |
| Shared cap, 64 MiB | +222.0% | +4.1% | +100.6% | −91.6% | 0/3 |
| Shared cap, 64 MiB repeat | +73.6% | +3.3% | +105.2% | −91.9% | 0/6 |

On the six-round warm repeat, the ordinary release delivered a median
408.21 MiB/s at 2.272 CPU seconds per GiB. rTorrent delivered 241.37
MiB/s at 3.126. Peak PSS was 19.87 MiB versus 9.18 MiB. **High confidence
in the memory gap on this host. Moderate confidence in the large warm
transfer advantage.**

**Regression risk under a shared cap.** Against the previous ordinary
build, the new build used 33.9% more CPU on the first short capped test
and 7.9% more in the repeat. It lost seven of nine pairs. In the first
series, the median runtime worker time waiting to be scheduled was
0.544 s/GiB for the new binary versus 0.055 for the previous one. In the
repeat this narrowed to 0.150 versus 0.127. Waiting time is not CPU
time. This difference indicates variation in scheduling and cannot
explain the entire result. The warm CPU comparison against the previous
release changed from +8.2% in three pairs to −5.9% in six new pairs.
In the short capped repeat median user CPU actually fell from 1.92 to
1.68 s/GiB, while median kernel CPU rose from 2.00 to 2.24 s/GiB.
These are separate, coarsely sampled process tick medians. Their sum
does not reproduce a median of paired high-resolution CPU ratios.
Repeat on the intended host before claiming a default CPU improvement.

## Experimental eight-block profile

The eight-block comparison uses the same settings for each TorrentNG
build. Both use an independently trained order. The new build includes
the queue change. The table shows changes relative to rTorrent.

| Workload | CPU/GiB | Throughput | Peak PSS | Worst p99 | CPU and speed |
| --- | ---: | ---: | ---: | ---: | ---: |
| Warm 512 MiB | −54.2% | +46.2% | +6.2% | −60.5% | 6/6 |
| Warm 96 MiB | −6.8% | −24.5% | +5.6% | +88.2% | 0/6 |
| Warm 96 MiB repeat | −14.3% | −19.4% | +7.4% | −18.6% | 3/8 |
| Cold 96 MiB | +15.4% | −16.0% | +6.6% | −49.1% | 2/6 |
| Shared cap, 256 MiB | +35.9% | +0.7% | +7.2% | −85.3% | 0/6 |
| Shared cap, 256 MiB repeat | +25.0% | +1.1% | +3.4% | −84.5% | 0/5 |

The 512 MiB comparison against the prior tuned build was close.
CPU rose 0.4%, throughput fell 1.2% and the new daemon won three
of six pairs on each metric. The 96 MiB results are more concerning.
Against the prior tuned build, median paired CPU rose 14.5% and
27.6% in the first two warm 96 MiB series. Throughput fell 30.2% and 9.1%.
The new build won three of fourteen CPU pairs and four speed pairs.
These tests suggest a regression. The cost of the measured queue
operation is too small to explain these changes. Both the queue and
the layout changed. A third series below separates the layout effect.

Confirming slow reads helped the repeat at 96 MiB. It reduced CPU by
10.4% and raised throughput by 8.9% relative to the new eight-block
profile. It remained 11.7% slower than rTorrent. Using the same
confirmation option in the capped workload cost CPU.

## Sustained uploads under a shared 16 MiB/s cap

All four peers downloaded 64 MiB each. Worst-peer p99 covers a block's
request-to-response latency. A full set of 32 requests per peer represents
2 MiB of payload, or 125 ms at the nominal cap. The first series kept
the eight-block settings identical between TorrentNG builds.

| Six rounds | CPU s/GiB | MiB/s | Peak PSS MiB | Worst p99 ms |
| --- | ---: | ---: | ---: | ---: |
| Prior, tuned | 3.370 | 16.10 | 10.38 | 141.33 |
| New, tuned | 3.527 | 16.10 | 10.38 | 145.21 |
| rTorrent | 2.598 | 15.98 | 9.71 | 970.37 |

The new daemon used 35.9% more CPU than rTorrent and 9.6% more than
its predecessor in the median pair. The first series recorded median
user CPU of 1.42 s/GiB for the new daemon and 0.30 for rTorrent. Kernel
CPU was 2.14 and 2.28 s/GiB respectively. These are separate medians
from coarser process tick counters. The primary TorrentNG runtime thread
group accounted for 3.38 s/GiB. It had 62,924 voluntary context switches
per GiB compared with 35,946 for the rTorrent main thread group.

### Can fewer handoffs close the gap?

A new request sequence repeated the comparison and added two treatments.
An isolated slow, successful inline read normally sends the next 16 groups
to workers. The confirmation mode retries after a single worker group
and keeps the longer fallback on consecutive slow successes. The combined
mode also permits 16-block scattered groups, wakes the next eligible
waiter and uses an eight-request receive threshold when eligible.

| Five rounds | CPU s/GiB | MiB/s | Peak PSS MiB | Worst p99 ms | Blocks read on workers |
| --- | ---: | ---: | ---: | ---: | ---: |
| Prior, tuned | 3.492 | 16.10 | 10.36 | 159.07 | 1,408 |
| New, tuned | 3.380 | 16.10 | 10.29 | 146.15 | 1,024 |
| Confirm slow reads | 3.726 | 16.10 | 10.11 | 142.97 | 312 |
| Combined | 2.920 | 16.10 | 10.54 | 145.25 | 112 |
| rTorrent | 2.575 | 15.93 | 9.69 | 953.20 | — |

The second series reversed the sign against the old daemon. The eight-block
build used 18.2% less CPU in the median pair but won only three of five.
Across the two series the eight-block build won five of eleven CPU pairs
against its predecessor and none against rTorrent. **Low confidence in
an end-to-end CPU gain from the queue change.**

Confirmation alone cut worker reads but used 7.5% more CPU than the new
eight-block profile. Combining the settings cut CPU by 11.6% against
the eight-block profile in the median pair, with three wins out of five.
It won all five pairs against confirmation alone with a median 17.7%
reduction.
Voluntary switches fell from 64,576 to 33,216 per GiB on TorrentNG's
runtime workers. The rTorrent main thread group recorded 33,700.

Against rTorrent the combined mode used 4.4% more CPU per GiB and
8.0% more peak PSS. It delivered 1.0% higher payload throughput and
85.0% lower worst-peer p99 latency. It won one CPU pair, all five latency
pairs and no memory pairs. The 4.4% figure is a median of paired changes.
The ratio of the separate CPU medians in the table is higher.
**Moderate confidence that the combined settings merit more testing.
Low confidence in CPU parity.** No individual setting gets credit for the
whole effect. No tuning switches have been promoted to defaults.

In round order the combined mode used more CPU with each run. It ran
in a different launch position each round. Work scheduling and request
order both varied, so these measurements cannot establish why the cost
rose. The last pair matters when budgeting CPU.

| Round | Combined CPU s/GiB | rTorrent CPU s/GiB | Change | Combined blocks on workers |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 2.469 | 2.575 | −4.1% | 112 |
| 2 | 2.610 | 2.569 | +1.6% | 80 |
| 3 | 2.920 | 2.710 | +7.7% | 80 |
| 4 | 3.236 | 3.100 | +4.4% | 744 |
| 5 | 3.630 | 2.280 | +59.2% | 704 |

Over the same 1.25 GiB per client across all five transfers, combined
mode used **12.3% more total CPU** than rTorrent. Median user CPU was
1.12 versus 0.36 s/GiB and median kernel CPU was 1.84 versus 2.20 s/GiB.
User-space work per block remains the next place to look.

The experimental sweep options for the combined mode are listed below.
The label has to match a TorrentNG entry passed to `native_seed_sweep.py`.
The underlying link also used a trained function order and packed relative
relocations. See the binary identities before comparing reruns.

```sh
--one-arena joint --verify-chunks joint --hybrid-nowait joint \
--confirm-slow joint --scatter joint=16 --demand-prefetch joint \
--text-reclaim joint --next-turn joint --rcvlowat joint=8
```

Nine additional functional controls exercised the combined settings.
All verified. Eight covered ordinary and split refills at 32 and 96
requests. Each split run reached a rate-limit wait and all eight armed
the receive threshold. Ten replies arrived after cancellations. In the
ninth test the blocked socket retained 3,866,624 bytes while a second
receiver advanced. Both receivers finished. These controls do not
measure long-run fairness.

## The request queue

Previously the daemon stored waiting requests in a queue and looked up
each block in a hash table when it arrived, entered service, became
eligible to send and finished. Now one queue keeps active reads at the
front and waiting requests behind them. Starting a read advances the
boundary. A fully ordered write can retire a whole run at once. A skipped
or reordered completion falls back to finding the exact active request.

Through 64 outstanding requests, a connection that has never exceeded
that depth checks duplicates directly in the queue. The 65th admission
builds a membership index after the connection has reserved its budget.
The index stays allocated across refills, preventing repeated rebuilds
near the boundary. The memory governor's conservative charges remain
unchanged. The byte totals and rate grant still distinguish complete
frames from a partially transmitted final frame.

### What the queue alone costs

The same input drove both real Rust state machines. Timings are thread
CPU nanoseconds per block for an eight-frame group, including refill,
with 65,536 blocks per observation. Each of ten pairs alternated which
version ran first. Changes are medians of paired ratios. Heap bytes
are live requested allocation sizes for a freshly filled peer. They
exclude allocator overhead, peer buffers and the unchanged 152-byte
inline owner. Draining the queue retains storage until disconnect.

| Outstanding | Prior ns | New ns | Paired CPU change | Faster pairs | Prior heap bytes | New heap bytes |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 8 | 91.55 | 21.22 | −76.3% | 10/10 | 384 | 96 |
| 32 | 90.15 | 42.74 | −53.1% | 9/10 | 1,488 | 384 |
| 64 | 90.61 | 78.39 | −13.9% | 10/10 | 2,960 | 768 |
| 65 | 91.17 | 78.94 | −13.1% | 9/10 | 3,728 | 3,216 |
| 1,024 | 99.89 | 81.06 | −19.7% | 10/10 | 47,120 | 38,928 |
| 4,096 | 105.24 | 89.90 | −16.7% | 10/10 | 188,432 | 155,664 |

**High confidence in the smaller queue on this toolchain.** At depth 32,
the difference of 47.41 ns times 65,536 full blocks per GiB is about
0.0031 CPU seconds per GiB. Four such queues save only 4,416 bytes.
Larger changes in whole-daemon CPU or PSS cannot be attributed to these
isolated savings from these measurements. The two ordered versions also
have independent function layouts.

## Correctness and scope

The old and new implementations agreed on 1,200,000 randomized
operations across 24 Fast and legacy configurations. The replay included
135,540 completion entries, including stale entries. These are state
machine tests. They do not simulate every network race.

The live cancellation tests covered 18 sessions. Nine used 32 requests
per window and nine used 96. Each sent seven cancellations, seven
fragmented requests and 32 serial requests before closing its write side.
All 135 MiB across these tests verified. There were 23 late replies at
depth 32 and one at 96. A read already in service can complete after
cancellation. These observations cannot establish which window
produces a lower cancellation rate. The functional controls ran during test compilation.

Three additional stalled-receiver checks completed with verified payloads
for both receivers. The blocked socket retained at least 3,801,088 bytes
while the other receiver made progress. The Rust checks covered seven
packages, with 1,622 passing and two intentionally ignored. Formatting
and Clippy with warnings denied passed.

### What changed after the timed builds

A repeated CANCEL for an active read could scan the entire waiting
suffix in the first queue implementation. The revised search starts at
the front and stops at the active match. A benchmark with 16 active
reads rotated all three implementations over nine rounds of 16,384
cancellations per position. Times are median CPU nanoseconds per call.

| Depth | Target | Prior | First queue | Revised queue |
| ---: | --- | ---: | ---: | ---: |
| 32 | First active | 26.09 | 16.40 | 10.04 |
| 64 | Missing | 20.07 | 34.47 | 64.60 |
| 4,096 | First active | 23.92 | 2,612.66 | 33.44 |
| 4,096 | Last active | 23.61 | 2,613.23 | 43.19 |
| 4,096 | Missing | 20.64 | 26.85 | 27.16 |

**High confidence that the long search for active reads is fixed.**
The original map still wins on some lookups. A missing request at
depth 64 can still cost a full scan before the optional index exists.
The replay agreed with the original implementation for all 1,200,000
operations on both versions of the queue. The revised daemon also
passed the 21 live controls again in a debug build. These additional
checks are excluded from the transfer timings. Across the benchmark
scripts, 153 tests passed.

## Memory after a real restart

The earlier reload mode read back the executable to check its hash after
eviction. That remains useful for studying file placement. A new
`--executable-cycle` mode checks page residency with Linux mincore
without faulting in the file. Each cycle starts three fresh processes
using the same private executable inode, fresh session state and an
identical 24 MiB fixture. Only that private executable is evicted. Its
hash is checked after the daemon becomes ready.

The copy stage used 1 MiB writes and a full digest read. All pages were
cached before the copy and restart launches. Zero were cached before the
cold launch. The restart follows a full run including the post-ready
hash read. This tests executable caching only. It excludes reboots and
restoration of real torrent libraries. Each cell below is the median PSS
in MiB after serving the file in three balanced cycles.

| Build | Just copied | Cold | Restart | Restart anonymous RSS | Restart file PSS |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ordinary release | 20.53 | 19.89 | 19.79 | 5.73 | 14.06 |
| Ordered and packed, memory flags | 13.18 | 10.19 | 10.10 | 3.21 | 6.90 |
| rTorrent | 9.39 | 9.36 | 9.31 | 2.85 | 6.46 |

File-backed PSS accounts for approximately 7.6 MiB of the ordinary
release's 10.5 MiB restart gap. The tuned restart gap is about 0.79 MiB.
Its file-backed difference is about 0.44 MiB. The memory comparison
enabled one glibc arena, verification chunks and code reclaim on the
experimental link. It did not set the extra storage options used for
throughput. PSS of the main code mapping includes pages the kernel
brought in alongside the code that actually ran.

### Would clustering upload functions help?

We collected 12 branch profiles across two instrumented partitions.
Each partition used three pairs with either no peers or a verified
24 MiB transfer. Of 7,784 symbols in the original order, 1,647 had
more outgoing branches in every transfer than in any control.
The experimental link put those first, then the other 5,736 seen in
the controls and finally the remaining 401. Within each group the
original order was preserved. Both links used the same object files
and relocation packing.

An independent set of 27 launches repeated the three-stage cycle.
Median PSS in KiB after serving the file increased at every stage.

| Link | Just copied | Cold | Restart |
| --- | ---: | ---: | ---: |
| Original order | 13,351 | 10,263 | 10,373 |
| Grouped by phase | 13,867 | 10,323 | 10,443 |
| rTorrent | 9,522 | 9,530 | 9,514 |

This layout did not close the memory gap. File preparation had a
larger effect on TorrentNG than this change to function placement.
The experimental order stays out of the release.

### Does code placement explain the short transfer results?

A further eight rounds repeated the warm 96 MiB transfer with the same
object files in the two new layouts. Both links used exactly the same
eight-block settings. The previous tuned build and rTorrent ran in
every round. Columns below are changes against the named reference.

| Link | Reference | CPU/GiB | Speed | Worst p99 | CPU wins | Speed wins |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Original order | Prior tuned | +4.7% | +7.5% | −73.4% | 3/8 | 4/8 |
| Grouped by phase | Original order | −6.3% | −1.8% | +22.6% | 5/8 | 3/8 |
| Original order | rTorrent | −2.9% | −36.8% | +80.0% | 5/8 | 1/8 |
| Grouped by phase | rTorrent | −17.6% | −23.5% | +65.7% | 7/8 | 1/8 |

The paired speed difference against the previous tuned build reversed
sign. The original order still lost 16 of 22 CPU pairs and 14 of 22 speed
pairs against that build across the three warm 96 MiB series. Against
rTorrent it lost 18 of 22 speed pairs. The change in layout alone
did not consistently improve speed. **Moderate confidence in the
short-file throughput gap against rTorrent. Low confidence in its
precise size or the cause.**

## Disk work

In the matched cold 96 MiB case the new daemon had performed about
80.16 MiB of process reads by the 4 MiB payload checkpoint. rTorrent
had read 95.76 MiB. The device recorded a median 517 reads for the
new daemon versus 275.5 for rTorrent. Device counters are system-wide
and cannot attribute every read to the tested process.

A separate receiver sent 64 scattered, nonadjacent requests and stopped
after either one block or all 64. The process read counts below include
500 ms of observation after disconnect. They measure storage work
and can miss later reads. Every returned block was verified against
the independently generated fixture. There were four rounds per arm.
The policy labels refer to separate read-ahead experiments on the
ordered binary.

| Policy | Median KiB read for 16 KiB consumed | Median KiB read for 1 MiB consumed |
| --- | ---: | ---: |
| On a miss | 200 | 1,024 |
| Demand history | 256 | 1,024 |
| Full window | 16,384 | 65,536 |
| rTorrent | 22,056 | 96,848 |

Keep read-ahead conditional. The full-window setting fetches much more
data when the receiver stops early. For larger cold transfers measure
which ranges the peer actually reuses before expanding that budget.

## What to do next

1. Keep the per-peer memory improvement. Treat the short capped CPU
   result as open. Pin the runtime and receiver to separate physical
   cores on the intended host. Run both ordinary releases with the same
   allocator and scheduling policy. Record time running separately from
   time runnable on the scheduler queue.
2. Profile the work done per socket wake before changing the receive
   threshold again. The combination nearly equalized voluntary switches.
   Its runtime still used more user CPU than rTorrent. Track frame
   parsing, admission and rate-wait work per successful 16 KiB block.
   Include stalls and split windows when testing any coalescing change.
3. Validate ordering and relocation packing separately on the supported
   loaders. Check memory after a fresh copy, an actual cold executable
   launch and a restart. Check startup, normal transfers and control
   operations before changing packaging.

The two diagnostic gprofng samples include large unattributed libc
regions. They locate the peer loop and upload work but cannot assign
an exact percentage of CPU savings to a particular function. They are
excluded from the timing tables.

## Reproduction and limitations

Linux x86-64, private TCP loopback, local ext4. All timed clients ran
one at a time on CPUs 1–4 with the receiver on 5–8. No compilation,
debug logging of wakeups or sampling profiler ran in a scored window.
The harness rotated start positions, varied the request order each round,
checked starting file residency and verified the complete payload.
Each timed series used private copies on the same filesystem, prepared
with 4 KiB writes and verified against the source hashes. The script that
started the first series exited with a shell parse error after saving all
18 launches. The output passed the independent checks. The next series
started from new copies with matching hashes and preparation. All rounds
are retained, including the first capped round at 7.72 CPU seconds per
GiB for the prior daemon.

The [data and build identities](../../certification/reports/seed-groups-20261215)
cover two ordinary releases and three experimental links. The prior
daemon used 452d9118. The tested grouped daemon used 23e35427.
The cancellation-only refinement d78ce5f7 has separate state, timing
and socket checks. The full transfer sweeps used its immediate predecessor.
The scored traffic contains standard requests without cancellation.

Ordinary releases use Cargo release defaults. Each experimental build
uses an order based on a two-part profile and packed relative
relocations. The phase experiment varies that order on the new build.
The eight-block profile also sets one glibc arena, anonymous verification
chunks, hybrid nonblocking reads, demand-based read-ahead and one-time
code-page reclaim. The settings are experimental. No release build or
runtime defaults changed for those options.

Use scripts/native_seed_sweep.py with request timings, OS counters,
thread costs, device counters and varying requests. Select the cases
and seeds below. The letters in the table refer to the client labels in
the CSV files.

| Series | Case | Seed | Rounds | Client labels |
| --- | ---: | ---: | ---: | --- |
| long | 17 | 1092717 | 6 | old lean rt |
| warm | 12 | 1092712 | 6 | old lean rt |
| small | 13 | 1092713 | 6 | old lean rt |
| cold | 11 | 1092711 | 6 | old lean rt |
| regular | 14 | 1092814 | 3 | prior plain rt |
| release | 12 | 1092812 | 3 | prior plain rt |
| settings | 17 | 1093017 | 5 | old lean confirm joint rt |
| regular2 | 14 | 1093114 | 6 | prior plain rt |
| release2 | 12 | 1093112 | 6 | prior plain rt |
| shortrepeat | 13 | 1093013 | 8 | old lean confirm rt |
| phase96 | 13 | 1093213 | 8 | old lean phased rt |

The labels `prior` and `plain` are the ordinary releases and `old`
and `lean` the tuned builds. The `rt` reference is rTorrent 0.16.28.
Cases 11–13 use one peer, a window of 64, and a read checkpoint at
4 MiB. Cases 14 and 17 use four peers with 32 requests each, a shared
16 MiB/s cap and 16 or 64 MiB per peer. A short payload can exceed the
nominal cap during the initial burst. CPU per GiB and throughput use the
payload window. The tables also preserve clocks from connection setup.
Peak PSS is sampled proportional set size. Worst p99 is the maximum of
each peer's 99th percentile request time within that launch.

Each comparison uses the median of matched ratios. Wins count individual
rounds. Ratios of separately printed medians can differ. The sample sizes
do not yield bounded simultaneous 95% intervals under the repository's
sign test adjustment. Keep independent repeats separate. These tests
do not establish download, WAN, encrypted, multi-torrent, NAS or
qBittorrent performance.
