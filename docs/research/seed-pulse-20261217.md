# Shared upload deadlines and TCP receive timing, 17 December 2026

**The best sustained result was 3.314 CPU-s/GiB for TorrentNG and
2.394 for rTorrent.** With four simultaneous receivers and a shared
16 MiB/s limit, the new combination used 32.5% less CPU than ordinary
selective scheduling on the same compact executable. It still cost
38.4% more CPU than rTorrent. Median peak proportional memory was
10.338 versus 11.683 MiB, and the median slowest receiver p99 was
179 versus 964 ms. rTorrent also delivered 5.4% more payload per
second in this comparison.

Keep the new options experimental. The combination won all four
CPU pairs against ordinary scheduling and met the 10.64 MiB capped
memory target in all four runs. Its own p99 rose by 33 ms against
ordinary scheduling. The extra CPU saving over the shared deadline
alone was sensitive to one round. No service defaults changed.

**Confidence is high** in the remaining capped CPU gap on these
fixtures, **moderate** in the benefit of the shared deadline on
this host and **low** in a further CPU advantage from the socket
change alone. Across both sustained series the shared deadline used
21.7% less CPU than the ordinary selective policy and won six of
eight pairs. The two-series median PSS of 10.654 MiB was slightly
over the absolute target.

## Sustained four-peer results

**Control** uses the earlier selective wake and overlapping storage reads.
**Pulse** adds the bounded shared deadline. **Collect** uses that
deadline and lets the TCP receive threshold finish before dispatching
another group. **Archive** is the exact earlier compact low-memory
file under its original settings. The first and second trials used
different payloads and four fresh request seeds each.

| Series | Client | CPU-s/GiB | MiB/s | Peak PSS MiB | Worst p99 ms | Full CPU-s/GiB | Full MiB/s |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| First | Control | 4.467 | 16.10 | 10.309 | 148.5 | 4.478 | 16.09 |
| First | Pulse | 3.766 | 16.09 | 10.718 | 180.4 | 3.774 | 16.07 |
| First | Archive | 4.777 | 16.10 | 10.489 | 165.3 | 4.791 | 16.09 |
| First | rTorrent | 2.656 | 16.07 | 11.685 | 970.4 | 2.676 | 15.70 |
| Second | Control | 4.908 | 16.10 | 10.531 | 146.0 | 4.917 | 16.09 |
| Second | Pulse | 3.577 | 16.10 | 10.512 | 178.1 | 3.587 | 16.09 |
| Second | Collect | 3.314 | 16.09 | 10.338 | 179.4 | 3.321 | 16.08 |
| Second | rTorrent | 2.394 | 16.96 | 11.683 | 963.6 | 2.403 | 16.44 |

The full columns start with the receiver connections. Timing around
rTorrent's quota tick can change the effective short-run payload rate.
Neither interval establishes long-run cap accuracy.

| CPU comparison | Total change | Wins | Range after removing one round |
| --- | ---: | ---: | ---: |
| First, Pulse vs Control | -15.7% | 3/4 | -21.4% to -9.4% |
| First, Pulse vs Archive | -21.2% | 3/4 | -32.2% to -7.3% |
| First, Pulse vs rTorrent | +41.8% | 1/4 | +32.5% to +59.1% |
| Second, Pulse vs Control | -27.1% | 3/4 | -36.0% to -15.3% |
| Second, Pulse vs rTorrent | +49.4% | 0/4 | +33.3% to +57.1% |
| Second, Collect vs Control | -32.5% | 4/4 | -37.0% to -24.3% |
| Second, Collect vs Pulse | -7.4% | 2/4 | -12.9% to +3.1% |
| Second, Collect vs rTorrent | +38.4% | 0/4 | +36.9% to +41.8% |
| Both, Pulse vs Control | -21.7% | 6/8 | -25.0% to -15.5% |
| Both, Pulse vs rTorrent | +45.4% | 1/8 | +38.3% to +53.7% |

In the first comparison pulse reduced median process write calls from
6,042 to 3,314 per transfer. Median voluntary switches on the runtime
thread rose from 4,615 to 10,299. Median idle frame retention after
transfer rose from 464 to 632 KiB. Median file-backed peak PSS rose
from 6.716 to 6.954 MiB. These counters suggest where the extra
memory went, but they are measured at different times and do not
add up to a precise attribution of peak PSS.

## When the scheduler waits

The pinned rTorrent build uses libtorrent's
[elapsed-time quota calculation](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/net/throttle_internal.cc#L78-L91)
and [list of waiting connections](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/net/throttle_list.cc#L71-L102).
It rounds the next scheduled tick up to a whole second.
[Earlier tests with shorter rTorrent deadlines](seed-turns-20261215.md)
showed the cost in tail latency and left much of its CPU advantage
intact.

[Pulse](https://github.com/snapetech-org/TorrentNG/commit/77dd28e1091a7281bae627dbdaac645890a59123)
keeps the existing selective wakeup. It changes the deadline only
when the next complete turn lacks credit and at least two peers are
waiting for a grant to clear the way. It targets 1/16 second of the
lower active rate, including remaining credit. At 16 MiB/s, that
is 1 MiB, enough for eight normal 128 KiB groups. It leaves room
inside the existing 100 ms burst ceiling.

One peer gets a deadline. Each actual transfer still requires a fresh
grant under the usual limits and fairness order. A previously funded
eight-block group stays immediate even if a sixteen-block group would
have to wait. Short tails and mixed requests ignore the hint. Changes
of peer membership, rate, cancellation or refunded credit can interrupt
the wait. The ordinary path remains active for ambiguous ownership,
multiple globally competing torrents and more than four peers.

## Why we kept the cold-read rules

Four pairs used an earlier diagnostic build on the sustained workload
before changing the scheduler. The instrumented and quiet processes
used 7.131 and 8.401 CPU-s/GiB respectively. They are excluded from
all scored comparisons. The reversed cost of instrumentation is one
reason to avoid treating a small CPU difference as repeatable.

Of 8,211 scatter groups, 775 skipped the probe and 7,436 tried a read.
There were 7,434 complete hits. All 93 hits taking at least 1 ms of
wall time also took at least 1 ms of measured thread CPU. Nineteen
reported a context switch. The counters do not support descheduling
alone as the explanation for these delays.

Across successful probes, reads took 59.2% of measured CPU and lease
lookup took 33.2%. Among the 93 slow hits those figures were 44.4%
and 45.3%. File identity checks before and after reading remain in
place. The [probe breakdown](../../certification/reports/seed-pulse-20261217/probe-stages.csv)
shows each transfer.

There were 20 hits between 1 ms inclusive and 4 ms exclusive immediately
after another slow hit in the sequence of admitted probes. Counting
skips as probes would incorrectly report zero. The new counter orders
events by the emitted sequence within each transfer. A fast completion
or a real miss breaks a run. This describes the observed sequence on
one mount. It does not infer the exact state of a concurrent budget
across several mounts.

## What caused the extra receive work

A first instrumented comparison counted fewer timer retries with
pulse. It also counted five times as many receive wakeups. A pending
storage read could finish before the socket had collected a useful
batch of replacement requests. That interrupted the raised TCP receive
threshold in 965 of 1,009 attempts. In the control it happened four
times in 1,972 attempts.

A second comparison kept pulse on for both clients. **Collect** clears
`TNG_UPLOAD_REFILL_WAIT` while retaining the eight-request TCP receive
threshold. For eligible sends, the decoder can resume on a sufficiently
large read, a control event or a bounded one-millisecond timeout. The
regular overlapping profile uses a three-millisecond timeout and can
resume earlier on a completed read. Both keep cancellation and short
request handling.

| Instrumented comparison | Grant timers | Receive wakes | Receive polls | Interrupted thresholds | Expired thresholds |
| --- | ---: | ---: | ---: | ---: | ---: |
| First control | 2,039 | 2,699 | 11,467 | 4 | 77 |
| First pulse | 340 | 13,546 | 31,371 | 965 | 19 |
| Second pulse | 339 | 13,440 | 31,420 | 931 | 22 |
| Second collect | 664 | 6,116 | 17,403 | 0 | 861 |

These are totals across four 64 MiB transfers per row, with wake
counters enabled. Collect reduced receive wakeups by 54.5% against
the matched pulse profile. More thresholds expired and more grants
needed timers. The [wake records](../../certification/reports/seed-pulse-20261217/wakes.csv)
separate scheduler events from process-wide system calls. Linux
`syscw` includes writes outside the peer socket and does not cover
every way of transmitting data.

## Storage and allocator checks

The shorter capped trial held the executable constant, varying the
rate timer and the existing Linux storage pause independently.
`hybrid-confirm` pauses one group after an isolated slow hit.
`hybrid-ramp` replaces the next 32-group pause with two groups on a
second moderately slow hit. On an isolated hit of at least 4 ms it
increases the first pause to 16 groups. A real slow miss still
backs off for 1,024 groups.

| Short workload | CPU-s/GiB | MiB/s | Peak PSS MiB | Worst p99 ms |
| --- | ---: | ---: | ---: | ---: |
| Control | 4.587 | 16.42 | 10.146 | 158.7 |
| Pulse | 2.999 | 16.42 | 10.333 | 181.7 |
| Ramp | 3.766 | 16.41 | 10.183 | 144.8 |
| Pulse with ramp | 3.660 | 16.41 | 10.253 | 176.6 |

Ramp saved 17.9% total CPU under ordinary timing but cost 22.1%
under pulse. The combined change lost three of four CPU pairs to
pulse alone. Keep confirmation for the sustained comparison.

The allocator check used the warm 512 MiB case and the same per-thread
glibc cache depth of one throughout. **Map** sets
`MALLOC_MMAP_THRESHOLD_=32768`. **Trim** sets
`MALLOC_TRIM_THRESHOLD_=32768` and `MALLOC_TOP_PAD_=0`. These
[glibc parameters](https://sourceware.org/glibc/manual/latest/html_node/Memory-Allocation-Tunables.html)
control mapping decisions, when to return free space at the top of an
arena and how much headroom to keep.

| Warm allocator check | CPU-s/GiB | MiB/s | Peak PSS MiB | Anonymous MiB |
| --- | ---: | ---: | ---: | ---: |
| Existing | 1.681 | 323.79 | 9.892 | 3.287 |
| Map | 1.700 | 313.75 | 10.046 | 3.346 |
| Trim | 1.919 | 300.13 | 9.886 | 3.334 |
| Map and trim | 1.405 | 348.02 | 9.956 | 3.359 |

None recovered the 9.86 MiB target. Trimming saved about 6 KiB of
median peak PSS and cost 14.2% CPU. Map and trim together used less
CPU in three pairs but raised median PSS. No allocator default changed.

## Single-peer results

Shared refill timing cannot engage with one receiver. The two new
profiles here use the same executable. Their spread is a check on
how much the results can vary without an active timing difference.

| Workload | Profile | CPU-s/GiB | MiB/s | Peak PSS MiB | Worst p99 ms |
| --- | --- | ---: | ---: | ---: | ---: |
| Warm | Control | 1.575 | 389.86 | 9.843 | 10.5 |
| Warm | Pulse requested | 1.421 | 381.52 | 10.003 | 10.2 |
| Warm | Archive | 1.848 | 351.54 | 9.809 | 13.5 |
| Warm | rTorrent | 1.693 | 419.80 | 11.215 | 7.9 |
| Evicted | Control | 2.707 | 323.25 | 9.754 | 36.7 |
| Evicted | Pulse requested | 2.949 | 259.15 | 9.883 | 27.3 |
| Evicted | Archive | 4.348 | 141.70 | 9.693 | 94.3 |
| Evicted | rTorrent | 3.069 | 210.28 | 11.111 | 36.0 |

Under ordinary scheduling the latest build used 6.9% less total CPU
than rTorrent warm while delivering 7.1% lower median throughput.
It won three warm CPU pairs. The evicted CPU advantage of 11.8%
changes sign if one round is removed. The peak PSS medians for
both warm runs with ordinary scheduling on this build were 9.843
and 9.892 MiB. Only the first cleared the 9.86 MiB target.

## Live request handling

The [26 loopback checks](../../certification/reports/seed-pulse-20261217/controls.csv)
covered split requests, shrinking request windows, TCP half-close,
stalled receivers, staggered joins, changes to global and per-torrent
limits, cancellations and four receivers reading different pieces.
All requested payloads verified. These are checks of the full profile.
Two-peer and torrent-only cases can use ordinary scheduling.

Across [126 complete 250 ms intervals](../../certification/reports/seed-pulse-20261217/fairness.csv)
with four synchronized receivers, every receiver got data in every
interval. Each live rate-change test captured just one complete
interval at 4 MiB/s. All four measured 4 MiB/s in that interval.
After the limit returned to 16 MiB/s the measured rates were
15.99–16.12 MiB/s.

The 32- and 96-request refill checks deliberately raced a cancellation
against a spare response. Pulse delivered 8 late replies out of 28.
Collect delivered 10 out of 28. Both finished the remaining requests
and the serial tail. The separate clock and live rate-change checks
saw zero late replies in 352 cancellations per profile. The refill
races leave open how much data was already in flight.

## Where to look next

In the second series, collecting requests before starting the next
read cut the median number of voluntary switches on the runtime
thread from 10,307 to 5,045 per transfer. The median write count
rose from 3,312 to 3,908. The lower CPU total was split between
the driver and disk workers.

The next target is the peer driver. During the best capped trial
the TorrentNG driver consumed 3.182 CPU-s/GiB alone, against 2.392
for rTorrent's main thread. That 0.790 difference accounts for
86% of the observed 0.920 process gap. The two clients divide work
differently, so this is a way to prioritize measurements. Eliminating
the measured TorrentNG disk worker time of 0.115 CPU-s/GiB would
still leave most of the gap.

Test an earlier return to request collection when a full turn is
already funded. Compare it against both pulse and collect with the
same request order. Count newly arrived requests per decoder poll
and measure how many of the 861 expired receive thresholds already
had a partial frame. Keep the current hard deadline for a lone
cancel, short tail or stalled peer. Check for lost service in each
quarter-second interval before considering any new default.

## Method and reproduction

The [summary](../../certification/reports/seed-pulse-20261217/summary.csv)
covers 96 scored transfers and 26.5 GiB of verified payload. The
pooled capped rows reuse the two sustained series. There were 24
additional diagnostic transfers and two sets of 13 live controls.
Every completed scored launch is included. Raw observations include
both the payload interval and the connection-to-completion interval.
The [per-launch records](../../certification/reports/seed-pulse-20261217/runs.csv)
and [paired comparisons](../../certification/reports/seed-pulse-20261217/pairs.csv)
keep them separate.

Each series rotated four clients through four launch positions.
Each round used a distinct request seed shared by its four clients.
The benchmark checked receiver SHA-256, executable hashes and recorded
settings. For each comparison, all runtime variants shared the same
private executable file. Only one daemon ran at a time. Daemons used
CPUs 1–4 and receivers 5–8. Loopback traffic, a Linux x86-64 guest
and an ext4 scratch filesystem limit how far these numbers travel.

CPU is total process time from the first to last payload byte divided
by total verified GiB. Rates, sampled peak proportional set size (PSS)
and slowest receiver p99 are medians over launches. The 125 ms memory
sampler can miss short peaks. Component peaks occur independently.
Omitting a round means removing the same request seed from both arms.
The resulting range shows sensitivity to individual launches.

The sustained workload used four random readers of 64 MiB each with
a 32-request window and a shared 16 MiB/s limit. Short uses 16 MiB
per reader. Initial credit can raise short transfer rates above the
nominal cap. The warm and evicted tests used one random reader, a
64-request window and 512 and 96 MiB respectively. The runner
checked page residency before serving and recorded physical reads.

The [profile manifest](../../certification/reports/seed-pulse-20261217/profiles.json)
identifies the builds. TorrentNG used rustc 1.100.0, glibc 2.41,
four training partitions and packed relative relocations. The linker
could not order three external symbols, `__udivti3`, `__floattidf`
and `round`. Both links and all four training passes completed.
The [new daemon](https://github.com/snapetech-org/TorrentNG/commit/77dd28e1091a7281bae627dbdaac645890a59123)
and archived executable both used owner training with runtime owner
scheduling disabled. Stock [rTorrent](https://github.com/rakshasa/rtorrent/commit/0c23d278a7838402d4cec9689bf71e051332be67)
and [libtorrent](https://github.com/rakshasa/libtorrent/commit/392030e0fddbe4e423d059d9322382cf44aaaaf6)
were version 0.16.28. All three executables retained the same hashes
between comparisons.

[Run the matched comparisons](../seed-efficiency-pipeline.md#separate-shared-upload-timing-from-storage-pauses)
with the default seeds. Use `ready-pulse` for capped, warm and evicted,
`refill-grid` for short and `ready-collect` for the second capped run.
The standalone evidence archive adds raw diagnostic events, allocator
commands and an offline verifier. The three regular profiles use eight
blocks, one glibc arena, cache depth one, ordinary writer, startup
text reclaim and the standard peer cache configuration.

The focused rate tests passed 75 cases. The wider run passed 1,672
Rust tests in seven packages with two ignored entries, the local
encoding benchmark and a subprocess-only test entry point. The two
counts overlap. Formatting, Clippy with warnings denied and the 234
Python measurement tests passed.
