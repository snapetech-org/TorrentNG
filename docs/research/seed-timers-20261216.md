# Deferred upload timers, 16 December 2026

**Deferred timers were removed from main.** Skipping a timer for an
already runnable batch saved about 197 ns in the isolated timer-first
case. In the first uncapped daemon comparison the same candidate lost
all four CPU pairs to both earlier builds. The magnitude varied when
we repeated the comparison on fresh copies. There is no dependable
end-to-end gain to justify changing the default.

[The rollback](https://github.com/snapetech-org/TorrentNG/commit/9771c164ebc2413748a3b7385199922d73391df1)
retains cancellation of obsolete timers and preserves the separate
file priority and reclaim change. Shared refills and wider progress
reporting remain optional. The follow-up executable in the Linux kit
is retained solely for reproduction.

## What changed

The [refill study](seed-refills-20261216.md) found a possible untuned
single-peer regression. In the first implementation a peer constructed
a replacement Tokio sleep as soon as a gather or progress deadline was
set. Even if a batch was ready to send, the timer could be polled first
and then immediately cancelled.

The [revised peer loop](https://github.com/snapetech-org/TorrentNG/commit/0fc8f9c58d95949ee5c0fcb8e1447042ff5b024a)
stores the absolute deadline. It constructs a sleep on first poll,
reuses it across losing selects and drops obsolete registrations. It
skips the gather timer while dispatch is ready. A command can change
that decision before dispatch wins. The deadline stays fixed in that
case. A paused receive threshold keeps its own timeout. No rate, block
size, credit window, memory budget or progress threshold changed.

## Direct cost

The [per-cycle medians](../../certification/reports/seed-timers-20261216/timers.csv)
are Linux thread CPU nanoseconds. The probe ran on one Tokio 1.53.3
worker pinned to CPU 3. After one warmup, it rotated all six policy
orders twice. Each measured cell used 500,000 cycles in each of
12 rounds. None of the test deadlines expired.

| Scenario | Original reset | Eager creation | Deferred creation |
| --- | ---: | ---: | ---: |
| Dispatch branch first | 37.0 | 51.7 | 33.1 |
| Timer branch first, dispatch ready | 45.9 | 225.0 | 28.1 |
| Waiting, one real timer poll | 47.7 | 238.8 | 252.9 |

Against eager creation the paired reductions for an already runnable
batch were 45.3% and 88.4% respectively. Deferred creation won
all 12 pairs for each ready scenario. Waiting split six pairs each
with a 0.3% reduction in the typical pair. Reset can keep a timer
registered, and the isolated cycle excludes the cost of waking
a peer after the work finished. It also excludes sockets, storage
and the rest of the scheduler.

At one timer per 16 KiB block, even a saving of 197 ns per cycle
amounts to about 0.013 CPU-s/GiB. This scale check does not predict
the actual number of timers or indirect wakeups. Large changes in
daemon CPU need another explanation.

## Whole-client checks

The [32 launches](../../certification/reports/seed-timers-20261216/launches.csv)
used ordinary release builds and rTorrent 0.16.28 on private loopback.
All optional tuning was disabled. Each label used its own private
executable copy. Each of the four rounds placed every client in a
different position and balanced which client went first across each
pair. Every receiver verified the complete generated payload. The
two cases used separate fixtures and varied the request order each
round. The receiver used CPUs 5–8 and the daemon used CPUs 1–4
on a nine-vCPU Linux guest with local ext4. Builds and correctness
probes finished before the timed comparisons.

The [build hashes](../../certification/reports/seed-timers-20261216/builds.json)
identify the prior release executable, the one that eagerly constructed
cancellable timers and the deferred implementation. The timer-only
code was then merged with an independent priority and reclaim change.
The transfer numbers refer to the isolated timer revision.

Numbers are [per-client medians](../../certification/reports/seed-timers-20261216/medians.csv).
Changes use [within-round ratios](../../certification/reports/seed-timers-20261216/pairs.csv)
or summed CPU for equal payloads as labelled. CPU covers the interval
from first to last data. PSS is sampled peak proportional memory.
P99 is the largest of the individual receivers' p99 request times.

### Four peers under a 16 MiB/s cap

Each peer requested 16 MiB in random order from a warm file with a
32-block window and 64 MiB/s receiver ceiling. This is a short screen.
Startup credit and rTorrent's quota ticks can materially change the
observed throughput.

| Build | CPU-s/GiB | MiB/s | Peak PSS, MiB | Worst-peer p99, ms |
| --- | ---: | ---: | ---: | ---: |
| Prior | 9.043 | 16.41 | 19.69 | 154.0 |
| Eager timer | 8.470 | 16.41 | 19.69 | 187.6 |
| Deferred timer | 7.741 | 16.41 | 19.67 | 171.5 |
| rTorrent | 2.783 | 15.92 | 9.70 | 1930.9 |

The deferred version used less CPU than the eager one in three of
four rounds. It saved 33.2% in the median pair and 35.3% by summed
CPU. Against the prior build it split CPU pairs two each. Its CPU
cost exceeded rTorrent's in every pair, with lower worst-peer p99
in all four. Each TorrentNG build used about twice the sampled peak
PSS of rTorrent.

The eager build ranged from 3.25 to 29.19 CPU-s/GiB across four
identical-sized transfers. The first round was particularly expensive
for both the prior and eager builds. The deferred policy cannot
plausibly explain the whole gap through timer setup alone. All runs
remain in the comparison.

### One uncapped peer

A single peer received 512 MiB at a 1,024 MiB/s receiver ceiling with
64 requests outstanding, random order and a resident file.

| Build | CPU-s/GiB | MiB/s | Peak PSS, MiB | Worst-peer p99, ms |
| --- | ---: | ---: | ---: | ---: |
| Prior | 1.694 | 454.46 | 19.72 | 9.0 |
| Eager timer | 1.490 | 457.32 | 19.76 | 5.8 |
| Deferred timer | 3.407 | 233.00 | 19.87 | 47.8 |
| rTorrent | 2.090 | 320.07 | 9.01 | 23.3 |

The deferred version cost 121.5% more CPU per GiB in the median
pair against eager creation, and 108.7% more in total. It used more
CPU in all four rounds, delivered 49.2% less throughput in the median
pair and lost all four worst-peer p99 pairs. Its CPU was also higher in
every round against the prior executable and rTorrent. Eager creation
beat rTorrent on CPU in this short series but used substantially more
memory. Neither result establishes a general lead.

### Repeat with duplicate executables

A fresh 512 MiB fixture and [two copies of each timer build](../../certification/reports/seed-timers-20261216/duplicates.csv)
gave another 16 transfers. Each copy again visited every position once
and preceded each other copy twice. The [combined results](../../certification/reports/seed-timers-20261216/repeat.csv)
sum CPU and elapsed time per build for equal payloads, and average
memory and p99 across each build's two copies.

| Round | Deferred CPU change | Deferred throughput change |
| --- | ---: | ---: |
| 1 | −44.7% | +71.1% |
| 2 | +18.5% | −27.3% |
| 3 | +6.4% | +6.5% |
| 4 | +6.0% | +11.9% |

The median pair cost 6.2% more CPU. Summing CPU over all four rounds
gives a 7.0% saving because of the first round. Median paired throughput
improved 9.2%, reversing the earlier result. In the third round the
two identical eager binaries measured 2.25 and 1.00 CPU-s/GiB.
These results leave considerable uncertainty about the size of any
regression. They do not give repeatable evidence for the candidate.

## Checks and decision

Confidence is high in the isolated savings when dispatch was already
available, low in the magnitude of any daemon-level timer effect,
and high that a general performance win has not been demonstrated.
Further timer work should identify how often an already runnable
group takes the timer branch. The larger target in the longer capped
runs remains the cost of handing warm reads to storage workers.

The [validation record](../../certification/reports/seed-timers-20261216/qualification.json)
covers 1,640 ordinary and 1,648 seed-diagnostics plus seed-mmap tests.
These suites overlap. Each skipped two explicitly ignored cases. Both
Clippy passes treated warnings as errors. The paused-clock test for the delayed
poll advances the clock past the original deadline and requires
an immediately ready poll. The first compiler invocation needed a pinned
test future. A subsequent test compiler was killed during a concurrent
release build. The serialized retry completed successfully.

All [18 peer controls](../../certification/reports/seed-timers-20261216/controls.csv)
verified their required data. They included 166 cancellations with
19 late replies. The eight live reporting checks accounted for exactly
65,536 bytes each. Independent libtorrent 2.0.11 and 2.1.3 bindings
each passed 11 tests. The Linux kit's source patch reproduced both
changed Rust files and all four extracted-kit transfers verified.

The [merged tree](https://github.com/snapetech-org/TorrentNG/commit/fd78133cce8ba9a1744ac839822e850133b8a991)
passed all 852 engine library tests. The restored code passed all
851 engine library tests. The difference is the test specific to
the rejected timer behavior.
