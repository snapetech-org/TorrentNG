# Capped peer scheduling and memory, 16 December 2026

**Keep independent peer tasks for the compact eight-block profile.**
Across eight matched transfers per client under a shared 16 MiB/s limit,
one task per torrent used 28.5% more CPU per GiB than independent
connections on the same executable. It used less CPU in only three
pairs and more proportional memory in all eight. The experimental scheduler remains
opt-in. The ordinary service defaults are unchanged.

**The trained layout with independent tasks and a smaller glibc cache
cleared both historical median memory targets** in the
[confirmation](#test-the-trained-file-with-independent-tasks).
Peak proportional memory was 9.804 MiB warm and 10.438 MiB capped.
This configuration used less memory than rTorrent in seven of eight
pairs. Warm CPU was 28.45% lower in that comparison. Capped CPU was
still 2.73 times rTorrent's. Confidence is moderate in the memory result
on this host. Only four pairs per workload tested the final settings.

## Where the current profile stands

CPU is total payload CPU seconds divided by total verified GiB, including
expensive launches. Speed, peak memory and the slowest peer's p99 request
latency are medians. PSS apportions shared pages. RSS counts them in full.
The PSS difference is the median ratio within pairs against rTorrent.
It can differ from a ratio of medians.

| Workload | Client | CPU-s/GiB | MiB/s | Peak PSS MiB | Paired PSS change | Peak RSS MiB | Worst p99 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Shared cap | Independent | 7.026 | 16.10 | 10.662 | +1.71% | 11.559 | 184.3 |
| Shared cap | Owner requested | 9.027 | 16.09 | 11.031 | +5.35% | 11.922 | 212.0 |
| Shared cap | Previous | 7.032 | 16.10 | 10.743 | +1.95% | 11.637 | 178.3 |
| Shared cap | rTorrent | 2.321 | 15.93 | 10.524 | — | 12.469 | 999.0 |
| Warm | Independent | 3.623 | 314.28 | 9.970 | +0.38% | 10.859 | 22.7 |
| Warm | Owner requested | 1.416 | 273.44 | 10.029 | -0.44% | 10.918 | 11.8 |
| Warm | Previous | 1.511 | 311.87 | 10.198 | +1.50% | 11.088 | 25.0 |
| Warm | rTorrent | 1.908 | 309.68 | 9.935 | — | 11.809 | 13.5 |
| Evicted | Independent | 2.068 | 269.27 | 9.820 | +0.47% | 10.717 | 16.1 |
| Evicted | Owner requested | 1.489 | 436.38 | 9.854 | +0.65% | 10.748 | 15.7 |
| Evicted | Previous | 1.617 | 445.86 | 9.783 | -0.05% | 10.678 | 13.2 |
| Evicted | rTorrent | 1.928 | 415.63 | 9.779 | — | 11.682 | 24.2 |

Under the cap, rTorrent used less CPU in all eight pairs. With independent
tasks, TorrentNG consumed 3.03 times rTorrent's CPU per GiB and had
a lower worst-peer p99 in all eight pairs. Its
throughput was within about 1%. The [previous packed build](seed-grants-20261216.md)
and the new one ran in the same rotations. The independent path
changed by −0.08% in aggregate CPU and −0.23% in paired peak PSS
against the saved binary. The CPU wins split 4–4.

The [historical PSS targets](seed-baseline-20261216.md) were 10.64 MiB
capped and 9.86 MiB warm.
The new independent path exceeded those by 22 and 112 KiB respectively,
despite being within 2% of rTorrent in the median pair in each workload.
Under the cap, TorrentNG still used 3.82 MiB of anonymous memory against
2.60 MiB for rTorrent. Lower file-backed PSS offset much of that difference.
The independent path had lower RSS in all 20 pairs against rTorrent.
Only four of eight capped pairs and five of eight warm pairs stayed
within a 2% PSS allowance.

Most of the excess capped CPU was in user space. The main independent
control spent 4.29 CPU-s/GiB there against 0.50 for rTorrent. Kernel
time was 2.75 against 1.81. The user-time difference accounts for
about 81% of the 4.71 CPU-s/GiB gap. These figures use 100 Hz Linux
tick counters, so the split is approximate. In the later layout
test, the trained owner still spent 1.47 against 0.31 in user space
even when kernel time favored TorrentNG at 1.61 against 1.76.

Confidence is high that this owner should remain experimental and that
the capped CPU gap persists here. Confidence in a general uncapped
ranking is low. The host was shared. Load, memory pressure and device
traffic changed substantially during the study. Loopback measurements
cannot predict a specific NAS or Internet swarm.

## What the owner changed

The [engine change](https://github.com/snapetech-org/TorrentNG/commit/6548597e1b134858ad80cce7b92302c49890005b)
gives each eligible capped torrent one Tokio task. An atomic bit per
connection collapses duplicate wakeups. Only runnable futures are polled.
A peer that wakes itself waits until its ready siblings get a turn.
After 16 polls the owner yields to the runtime. There is no lock across a
peer poll, storage operation or socket write. The rate limiter still grants
each peer its own credit and observes live rate changes.

Admission is limited to complete v1 TCP seeds. A full owner, a partial
torrent, super-seeding, a v2 connection, uTP or a mixed outgoing policy
keeps the independent path. A connection's placement lasts until it
disconnects. Closing a peer drops its future and leases before accounting
waiters can finish. Cancellation is tied to the individual session,
so a retired waker cannot cancel a replacement in the same slot.

### Same executable, different placement

| Capped series | Independent CPU-s/GiB | Owner CPU-s/GiB | Change in total CPU | Owner CPU wins | Paired PSS change |
| --- | ---: | ---: | ---: | ---: | ---: |
| Fixture 1 | 7.057 | 6.645 | -5.85% | 2/4 | +2.13% |
| Fixture 2 | 6.995 | 11.410 | +63.10% | 1/4 | +2.70% |
| Combined | 7.026 | 9.027 | +28.48% | 3/8 | +2.58% |

The first rotation reduced total CPU 5.85% but won only two pairs.
The second increased CPU 63.10% and won one. Across the two series,
the median paired CPU increase was 10.64%. The larger aggregate increase
captures the cost of the slowest transfers.

The runtime worker grew from 6.05 to 7.59 CPU-s/GiB. Storage threads
grew from 0.96 to 1.38. Voluntary runtime switches rose from about
20,155 to 21,076 per GiB even though Linux process write counts (`syscw`) fell from
24,188 to 23,716. This counter does not cover every kind of socket I/O.
Both arms had zero worker cache misses. There were
16,166 worker hits on independent connections and 18,472 with one
owner. Moving scheduling into one task did not remove the cost of
polling each connection's protocol, rate and storage futures.

The owner's median peak PSS increased 0.37 MiB. File-backed PSS rose
from 6.82 to 7.17 MiB and anonymous memory from 3.82 to 3.85 MiB.
These are independent peaks. The compact linker's original training
did not exercise the owner. We therefore tested the executable layout
separately.

## Warm throughput and a storage outlier

| Workload | Client | CPU-s/GiB | MiB/s | Peak PSS MiB | Paired PSS change | Peak RSS MiB | Worst p99 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Warm 1 | Independent | 5.738 | 277.63 | 10.145 | +2.63% | 11.041 | 48.5 |
| Warm 1 | rTorrent | 1.637 | 356.98 | 9.890 | — | 11.805 | 11.2 |
| Warm 2 | Independent | 1.508 | 427.24 | 9.888 | -0.53% | 10.777 | 7.1 |
| Warm 2 | rTorrent | 2.179 | 250.93 | 9.963 | — | 11.811 | 29.4 |

No cap applied in either series, so the owner flag was inactive. Compare
the two new-build arms here to estimate variation. The first series
includes one unusually costly independent transfer in round three.
All 131,072 file pages were resident before it started. At the 4 MiB
checkpoint the process had recorded no new storage reads. Over the full
transfer, Linux charged the daemon 4,795,043,840 bytes of storage reads,
8.93 times the 512 MiB payload, and 284 major faults. The underlying
device reported 7,839.5 MiB of reads including other processes.
System CPU accounted for 16.58 of 17.37 CPU-s/GiB in that launch.
The counters cannot identify the files or prove an eviction cause.

The [runner now flags this condition](https://github.com/snapetech-org/TorrentNG/commit/e76ace57349b1a38af44c0f37fbe1cb8721d4a78)
and keeps every result. Replaying the check on the first 48 scored
launches identified only that row. On the second warm fixture,
independent tasks won all four CPU and throughput pairs against rTorrent.
Combining both fixtures, the independent path won six of eight CPU pairs,
but the high-cost launch drove aggregate CPU 89.9% above rTorrent.
After file-page eviction, CPU wins split 2–2. An initially warm cache
is not a guarantee of resident data throughout a transfer.

## Layout and thread-cache controls

The layout series kept the Rust source, ordinary executable and
training input byte-identical. The original function order had 7,704
entries. A second training run exercised the owner during the capped
two-peer transfer and produced 7,745 entries. Both packed links
succeeded. The linker reported that three external symbols in libgcc
and libm could not be reordered. Training samples vary, so this measures
these two specific layouts. It does not establish that future training
runs will produce the same order.

Four launches per row used the same cap and the same warm workload as
before, with new payloads. All three TorrentNG rows requested the
owner. Only capped connections qualified. The last TorrentNG row
also limited glibc's per-thread cache to one allocation per size class.

| Workload | Client | CPU-s/GiB | MiB/s | Peak PSS MiB | Paired PSS change | Peak RSS MiB | Worst p99 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Shared cap | Owner requested | 3.472 | 16.10 | 10.788 | +3.39% | 11.672 | 145.3 |
| Shared cap | Owner-trained | 3.085 | 16.10 | 10.239 | -1.72% | 11.123 | 147.3 |
| Shared cap | Owner-trained, cache 1 | 3.211 | 16.10 | 10.124 | -3.28% | 11.008 | 143.2 |
| Shared cap | rTorrent | 2.066 | 15.95 | 10.433 | — | 12.262 | 970.3 |
| Warm | Owner requested | 1.433 | 380.00 | 9.906 | -0.62% | 10.791 | 6.0 |
| Warm | Owner-trained | 1.304 | 326.29 | 9.967 | -0.01% | 10.855 | 9.6 |
| Warm | Owner-trained, cache 1 | 1.124 | 418.38 | 9.785 | -1.49% | 10.674 | 6.2 |
| Warm | rTorrent | 1.957 | 259.30 | 9.964 | — | 11.801 | 34.3 |

On the capped fixture, the new layout reduced median peak PSS by
0.549 MiB. Every pair favored the new layout. File-backed PSS fell
by 0.485 MiB. Anonymous memory fell by 0.062 MiB. The layout saved
11.17% in total CPU, winning three pairs. With the new file the
median paired PSS was 1.72% below rTorrent, but CPU was still 49%
higher. The warm test moved in the opposite direction on memory.
All four warm pairs used more PSS with the new order.

Adding the smaller cache to the new order brought median peak PSS
below both earlier targets. It beat rTorrent on PSS in all eight
comparisons, but only two warm runs beat 9.86 MiB. Relative to the
same executable with the normal cache, warm CPU fell 13.81% and
capped CPU rose 4.10% with two wins in four. These are small samples.
The capped series measured 55% more CPU than rTorrent.

### Isolate the allocator on the independent scheduler

Both rows for each workload below run the same original compact
executable, with the owner disabled. The only change is
`GLIBC_TUNABLES=glibc.malloc.tcache_count=1`. There are four pairs per
workload. The PSS change is relative to the independent control here.

| Workload | Client | CPU-s/GiB | MiB/s | Peak PSS MiB | Paired PSS change | Peak RSS MiB | Worst p99 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Shared cap | Independent | 5.400 | 16.09 | 10.521 | — | 11.408 | 154.7 |
| Shared cap | Independent, cache 1 | 6.191 | 16.10 | 10.490 | +0.98% | 11.377 | 177.0 |
| Warm | Independent | 1.285 | 341.98 | 9.928 | — | 10.812 | 7.1 |
| Warm | Independent, cache 1 | 1.438 | 319.50 | 9.855 | -1.08% | 10.740 | 9.6 |

The smaller cache saved 74 KiB of median peak PSS warm and 32 KiB
capped, with 11.89% and 14.65% more CPU respectively. Warm memory
fell in all four pairs. Under the cap it fell in just one. The
positive paired change and the lower median are both correct.
This does not justify changing the allocator default.

### Test the trained file with independent tasks

The next two tables use a new fixture for each workload. Independent
and independent with cache 1 use the **same trained executable**.
In the capped table, the third TorrentNG row also uses that file and
cache 1 but runs the shared task. The warm comparison substitutes the
original layout with independent tasks and the normal cache.

| Workload | Client | CPU-s/GiB | MiB/s | Peak PSS MiB | Paired PSS change | Peak RSS MiB | Worst p99 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Shared cap | Independent | 9.807 | 16.08 | 10.673 | +1.29% | 11.555 | 228.7 |
| Shared cap | Independent, cache 1 | 7.771 | 16.10 | 10.438 | -1.84% | 11.318 | 229.3 |
| Shared cap | Shared task, cache 1 | 10.579 | 16.05 | 10.615 | -0.45% | 11.498 | 240.1 |
| Shared cap | rTorrent | 2.842 | 16.46 | 10.587 | — | 12.420 | 1010.5 |

Trained layout, independent tasks and cache 1 beat both the 10.64 MiB
target and rTorrent on PSS in every capped round. They used 20.76%
less total CPU than the same file with its normal cache, winning three
CPU pairs. Keeping cache 1 and turning on the owner raised CPU 36.13%
in aggregate and increased PSS in all four pairs. The result supports
keeping independent tasks even with a layout trained for the owner.

The best capped TorrentNG row here still cost 2.73 times rTorrent's
CPU per GiB. It lost every CPU pair and won every worst-peer p99
comparison. Both applications had a 16 MiB/s limit. Measured from
first payload, median throughput was 16.10 versus 16.46 MiB/s.
Including connection setup reversed that small difference to 16.07
versus 15.76 MiB/s. The throughput ranking depends on the window.

| Workload | Client | CPU-s/GiB | MiB/s | Peak PSS MiB | Paired PSS change | Peak RSS MiB | Worst p99 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Warm | Independent | 1.384 | 428.07 | 10.069 | +1.35% | 10.949 | 12.6 |
| Warm | Independent, cache 1 | 1.441 | 387.25 | 9.804 | -1.33% | 10.686 | 11.4 |
| Warm | Original order | 1.535 | 334.38 | 10.003 | +1.04% | 10.883 | 9.4 |
| Warm | rTorrent | 2.014 | 235.19 | 9.900 | — | 11.717 | 26.4 |

The smaller cache on the trained build beat rTorrent on warm PSS and
CPU in three pairs each, and throughput in all four. Two of four
launches were under 9.86 MiB. Compared with the same file's normal
cache, it saved 0.265 MiB of median peak PSS and cost 4.12% in total
CPU. With the normal cache, the new layout won only one warm CPU pair
against the original layout despite a lower aggregate CPU cost.

Use this setting as a low-memory candidate for a dedicated Linux
seeder. The original compact file showed an allocator CPU penalty on
both workloads. Training the layout and enabling the experimental
scheduler are separate decisions. A broader default change needs
confirmation on another machine and more payloads.

For the measured combination, use the build from
`build_compact_seed.py --pack-relocations --train-peer-owner`, leave
`TNG_UPLOAD_PEER_OWNER` unset, and run with a clean glibc environment.

```sh
GLIBC_TUNABLES=glibc.malloc.tcache_count=1 \
  python3 scripts/run_compact_seed.py --group-blocks 8 trained
```

The layout series used seeds 1628017 and 1628012 for capped and warm.
The allocator series used 1629017 and 1629012. The confirmation used 1630017 and
1630012. The timing series used 1627017 with the shared cap. Compare CPU only within a series. The host
was much less busy for some of these later runs.

## Diagnostic CPU measurements

Four matched rounds per scheduler transferred 1 GiB per arm using an
ordinary release build with the diagnostic feature. Each owner run
admitted four peers. Every independent run admitted zero. There were
no clock errors. Each CPU timer stops before returning pending. It
includes later polls after backpressure and excludes time parked.
These timers add work. Keep the following results separate from the
compact builds above.

The driver includes the stages from receive to write. Worker CPU is
outside the driver. Process CPU includes both and other work.

| CPU seconds per GiB | Independent | Owner |
| --- | ---: | ---: |
| Daemon process | 9.681 | 10.489 |
| Peer driver | 6.259 | 6.279 |
| Receive | 0.303 | 0.364 |
| Request intake | 0.202 | 0.197 |
| Plan groups | 0.170 | 0.188 |
| Credit | 0.850 | 0.852 |
| Storage on the peer thread | 2.099 | 1.966 |
| Write, including repolls | 1.063 | 1.088 |
| Other driver work and timer overhead | 1.572 | 1.624 |
| Scatter reads on storage workers | 1.621 | 1.968 |

These costs are already included in the parent rows above.

| Parent | CPU seconds per GiB | Independent | Owner |
| --- | --- | ---: | ---: |
| Credit | First grant | 0.086 | 0.097 |
| Credit | Retry | 0.455 | 0.409 |
| Storage | Validate group | 0.005 | 0.006 |
| Storage | Reserve permits | 0.069 | 0.083 |
| Storage | Admit scatter | 0.258 | 0.273 |
| Storage | Prepare scatter job | 0.065 | 0.060 |
| Storage | Try cached reads | 1.241 | 1.058 |
| Storage | Poll backend | 0.123 | 0.153 |

| Count per GiB | Independent | Owner |
| --- | ---: | ---: |
| Peer polls | 29,977 | 30,823 |
| Plans | 16,172 | 16,162 |
| Credit polls | 44,633 | 45,085 |
| First grants attempted | 8,392 | 8,388 |
| Grant retries | 15,643 | 15,656 |
| Storage polls | 10,147 | 10,632 |
| Scatter groups | 8,252 | 8,270 |
| Worker groups | 1,277 | 1,576 |
| Write polls | 8,392 | 8,388 |
| Notifications | 8,247 | 8,251 |

Across four pairs the owner **increased peer polls by 2.8%**.
Grant retries and writes barely moved. Time inside peer polls changed
by only 0.020 CPU-s/GiB. Storage workers handled 299 additional groups
per GiB, up 23.4%. Each group averaged 1.25 ms of worker CPU with the
owner against 1.27 ms on the control. The extra worker volume accounted
for 0.347 of the 0.808 CPU-s/GiB increase in the instrumented process.
CPU outside those workers and peer polls also increased. The timers
cannot attribute that remainder to the scheduler alone. Two pairs
favored each scheduler on process CPU. Confidence is moderate that
moving the same futures to a single task leaves most work intact.

### Where to go next

The [rTorrent loop](seed-refills-20261216.md#what-rtorrent-does-differently)
retains work across incomplete writes. TorrentNG already batches
vectored writes. In this experiment one runnable task still visited
each peer's full set of futures. A smaller task count gave no reduction
in credit retries or write polls worth pursuing.

First separate the 1.57 CPU-s/GiB of other independent driver work into
time selecting ready work, checking completions, settling sent frames
and returning to request intake. Compare sampled instrumentation
against an uninstrumented build to estimate timer cost. The next
candidate is a bounded path for a fully funded group with immediately
available data and a writable socket. Try completing one such group
within the existing peer poll. Preserve partial-write state on
backpressure and return to the regular path on a miss or a pending
control message. Keep the identity checks, credit refunds, cancellation,
fairness and the existing worker fallback. Require total CPU wins on
both capped fixtures with the latency advantage and memory targets
intact. Confidence in a speedup from that change is low until measured.

## Correctness and reproduction

All 1,666 selected Rust tests passed across seven packages. Two existing
tests were ignored, a release microbenchmark and a subprocess entry point.
A separate run with the owner enabled passed all 863 engine tests.
Clippy passed with warnings denied and all 221 Python benchmark tests
passed. Building the engine test executable required smaller compilation
units under memory pressure. The release optimization profile was unchanged.

The release daemon passed 11 library and seeding checks with each of
libtorrent 2.0.11 and 2.1.3. The [ten connection scenarios](../../certification/reports/seed-owner-20261216/controls.csv)
verified every payload. Both four-peer traces admitted all four peers,
the capped stall admitted two and the unlimited stall admitted none.
Both global and per-torrent caps changed from 16 to 4 MiB/s and back.
Neither trace received late replies to its 48 cancellations. In the
four smaller refill controls, eight of 28 cancellations raced a reply.
The harness accepts late replies to explicitly discarded requests and
checks the remaining payload, split requests, serial tail and half-close.

There were **160 scored launches and 55.5 GiB of verified payload**.
The first 80 compare task placement with the saved build and rTorrent.
Another 32 isolate layout and allocator settings against a fresh
rTorrent run. Another 16 isolate the allocator with independent
connections. The final 32 compare independent tasks on the trained
layout with rTorrent and the other controls. The eight [diagnostic launches](../../certification/reports/seed-owner-20261216/phase_runs.csv)
and their [CPU counters](../../certification/reports/seed-owner-20261216/phase_totals.csv) cover another 2 GiB.
The ten connection scenarios are also separate. No scored observation
was removed for poor performance.

The comparison used Linux x86-64, rustc 1.100.0, the system allocator,
a compact link with packed relocations and rTorrent 0.16.28. The engine
used a single Tokio worker. Daemons could run on CPUs 1–4 and receivers
on 5–8. CPU 0 handled the light monitoring work. Compilation
was separate from timed transfers. Other workloads could share the
machine. CPU spans first payload to completion. Full-interval CPU and
process read counters are also recorded. A 125 ms sampling interval
can miss brief memory peaks.

Each four-arm series balanced launch positions and paired each order
with its reverse. Clients used private executable copies. Two treatments
of the same file used the same inode in separate launches. Each round
shared identical content and request seeds across clients. New rounds
changed request order. The two main series used different payloads.

- The capped workload had four peers requesting 64 MiB each at an
  offered 64 MiB/s per peer. The shared cap was 16 MiB/s, window 32.
  Seeds were 1625017 and 1626017.
- The warm workload had one peer requesting 512 MiB at 1,024 MiB/s
  with a window of 64. Seeds were 1625012 and 1626012.
- The initially evicted workload used one 96 MiB transfer, the same
  offered speed and window as warm, and seed 1625011.

Use the [memory tests](../seed-efficiency-pipeline.md#verify-the-memory-gain-with-independent-peer-tasks)
and the [replay procedure](../seed-efficiency-pipeline.md#compare-one-task-per-torrent-with-one-task-per-peer).
Review [all launches](../../certification/reports/seed-owner-20261216/runs.csv), [series totals](../../certification/reports/seed-owner-20261216/totals.csv),
[paired differences](../../certification/reports/seed-owner-20261216/pairs.csv), [binary hashes and settings](../../certification/reports/seed-owner-20261216/profiles.json)
and [build and test records](../../certification/reports/seed-owner-20261216/qualification.json). On the main comparison
`compact` maps to owner, `selective` to independent, and `reference`
to the previous packed link. The measured baseline includes explicit
compact-profile settings. It does not represent an unconfigured install.
