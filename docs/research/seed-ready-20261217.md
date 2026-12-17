# Ready uploads and startup memory, 17 December 2026

**Keep independent peer tasks and the regular writer.** A direct
write can complete an entire funded group, but its CPU advantage
did not survive a second comparison. The new startup options also
stay experimental. The archived compact executable remains the
memory reference. No service default changed.

On the latest build, the regular peer loop with the clean image option
used **5.741 CPU-s/GiB against 2.722 for rTorrent** under a sustained
16 MiB/s upload limit. Delivery rates were within 1% of one another.
Median worst-peer p99 was 144 ms against 977 ms. Median peak PSS
was 10.522 MiB against 11.734 MiB. The same profile used less CPU
overall on the warm file, but won only two of the four warm CPU
comparisons. It exceeded the earlier absolute warm target by
0.216 MiB. Confidence is high that capped CPU remains the main
deficit on this workload and low in small changes between builds.

## Latest matched results

**Image** is the new build with clean read-only startup pages
released alongside executable text. **Control** is that build with
only the ordinary startup text release. **Image + turn** uses the
same image treatment and adds both experimental peer changes.
**Archive** is the exact earlier low-memory executable and profile.
The table includes all launches in each four-round comparison.

| Workload | Client | CPU-s/GiB | MiB/s | Peak PSS MiB | Worst p99 ms |
| --- | --- | ---: | ---: | ---: | ---: |
| Warm | Control | 1.948 | 277.69 | 10.118 | 9.2 |
| Warm | Image | 1.803 | 276.29 | 10.076 | 10.0 |
| Warm | Archive | 2.165 | 291.13 | 9.916 | 8.3 |
| Warm | rTorrent | 2.073 | 272.32 | 11.330 | 20.6 |
| Evicted | Control | 4.210 | 172.36 | 9.742 | 46.6 |
| Evicted | Image | 5.174 | 163.26 | 9.854 | 47.0 |
| Evicted | Archive | 4.160 | 182.32 | 9.650 | 55.5 |
| Evicted | rTorrent | 3.687 | 149.25 | 11.159 | 49.4 |
| Short | Image | 7.131 | 16.42 | 10.255 | 183.1 |
| Short | Image + turn | 7.405 | 16.41 | 10.359 | 168.2 |
| Short | Archive | 5.442 | 16.42 | 10.084 | 156.3 |
| Short | rTorrent | 3.539 | 20.49 | 11.715 | 962.0 |
| Capped | Image | 5.741 | 16.10 | 10.522 | 144.2 |
| Capped | Image + turn | 6.101 | 16.10 | 10.660 | 168.7 |
| Capped | Archive | 5.770 | 16.10 | 10.379 | 160.1 |
| Capped | rTorrent | 2.722 | 15.95 | 11.734 | 976.9 |

The sustained test compares the peer loop on two runs of the same
executable with image reclaim. The combined path used 6.3% more
total CPU, won two of four rounds and crossed the capped memory
target. The regular loop used 0.5% less CPU than the archive overall,
a small difference that changes sign under round removal. rTorrent
won all four capped CPU comparisons against both new settings.
The short capped series is a separate measurement. The combined
path cost 3.8% more total CPU than image alone in that repeat,
though median p99 improved from 183 to 168 ms.

In the warm comparison, requesting the extra page release lowered
median peak PSS by 43 KiB. The paired difference was just 0.09%,
with two wins in four. In two separate unscored inspections, startup
logs confirmed that the clean segment was released in both enabled
runs and neither control. At transfer time it still held 1,088 and
1,004 KiB of PSS against 1,016 and 1,084 KiB on the controls.
This indicates refaults. It does not establish an enduring footprint
reduction. The [mapping snapshots](../../certification/reports/seed-ready-20261217/inspection.json)
include only the main executable and omit addresses and paths.

On the initially evicted file, the image profile used 40% more
CPU per GiB than rTorrent, despite higher median throughput. The
first build had used less CPU in its own evicted series. This
reversal is another reason to retain the previous baseline.

The clearest comparison of the earlier memory regression is on the
first build. The ordinary writer and archive both peaked at a median
3.357 MiB of anonymous resident memory warm. Median file-backed PSS
rose from 6.437 to 6.664 MiB. These component peaks are sampled
independently. The change is consistent with a different resident
code footprint. It does not identify a single responsible function
or prove a heap leak.

## Independent startup checks

All four arms below use the same latest file with the ordinary
writer, startup text reclaim and the same compatibility API. Defer
builds compatibility routes on first use. Trim requests one glibc
trim at startup. This separate screen has no rTorrent arm.

| Workload | Client | CPU-s/GiB | MiB/s | Peak PSS MiB | Worst p99 ms |
| --- | --- | ---: | ---: | ---: | ---: |
| Warm | Control | 1.866 | 342.35 | 10.077 | 7.7 |
| Warm | Defer | 1.693 | 368.39 | 9.955 | 7.8 |
| Warm | Trim | 1.783 | 313.01 | 9.963 | 8.4 |
| Warm | Defer + trim | 1.731 | 360.53 | 10.053 | 12.6 |

Defer alone came closest at 9.955 MiB, about 97 KiB above target.
It used 9.3% less CPU in total and won two CPU pairs. Its PSS was
lower in two of four pairs. Dropping one matched round at a time
changes its CPU result from a 20.4% reduction to a 5.1% increase.
Neither the memory target nor a consistent CPU improvement was met.
Combining both settings also raised median p99. Keep these settings
out of the recommended profile.

## Next CPU experiment

The first and second capped studies each contain 12 TorrentNG
observations. Within each one, the Spearman rank correlation of
CPU cost with guest CPU steal was 0.86 and 0.93 respectively.
The same correlations with storage thread CPU were 0.92 and 0.90.
Thread CPU is part of process CPU, and steal is a host-load indicator.
Neither correlation proves the cause. Do not discard the expensive
rounds or use those correlations as a correction factor.

The next test should distinguish slow successful cache probes from
actual cache misses and delayed scheduling. Record elapsed time and
calling-thread CPU on a sample of slow successful probes. Try keeping
a warm group eligible after a descheduled cache hit, subject to
the existing bounded fallback. Keep real misses, stale files, slow
CPU service and remote storage on the protected path. Measure total
process CPU alongside worker volume, memory and the slowest peer.
Require repeatable gains on fresh fixtures and a quieter physical
host before promoting a policy. Confidence in that hypothesis is low.

## What changed

The [previous study](seed-owner-20261216.md) left about 1.57 CPU-s/GiB
inside the peer loop unattributed. Moving the same work under a common
owner had left most grant retries and write polls intact.

In the pinned [libtorrent write loop](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/protocol/peer_connection_leech.cc),
a peer continues processing a writable socket until it runs out of work,
quota or socket capacity. The [quota scheduler](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/net/throttle_internal.cc)
rounds the next tick up to a whole second. That is consistent with
bursty delivery at the shared limit. A comparison should keep the
worst receiver's latency visible alongside aggregate CPU and rate.

[The experiment](https://github.com/snapetech-org/TorrentNG/commit/34d481ae1a203d11b5229487126501e8e90e1cf2)
retains the existing credit rules, TCP owner and completion queues.

- **Control** uses the normal selector and writer in the new executable.
- **Write** tries one nonblocking vectored write for eight fully funded
  16 KiB blocks. A complete plaintext seed needs an intact ordered group,
  no pending control and no competing read. A short write records the
  number of complete frames and the partial header and body separately.
  The timeout-aware writer resumes at that byte. Only payload consumes
  grant credit.
- **Turn** also uses a narrower wait on alternating eligible peer polls.
  It checks commands, the periodic tick and inbound messages before
  a read completion. A coalescing or accounting deadline, an active
  receive threshold or pending dispatch keeps the full selector.
- **Previous** runs the archived low-memory TorrentNG executable. Both
  versions used a function order trained with peer ownership enabled in
  the capped multi-peer training case. All measured TorrentNG clients
  used independent peer tasks at runtime.

A change in control versus previous can include changed code layout,
compiler output and the selector refactor. Only write or turn versus
control isolates the optional runtime behavior.

## Peer loop results on the first build

The short screen changed one setting at a time on the same file.
The four runs with direct writes alone used 25.62, 2.23, 3.26 and
2.77 CPU-s/GiB. That path won three rounds and still cost **54.5%
more** in total than control. The combined turn path used 16.0% less
CPU in total, but won two of four rounds. We selected it for the
fresh-payload comparison based on lower total CPU among the two
treatments. This selection makes the screen exploratory.

| Workload | Client | CPU-s/GiB | MiB/s | Peak PSS MiB | Worst p99 ms |
| --- | --- | ---: | ---: | ---: | ---: |
| Short | Control | 5.482 | 16.40 | 10.383 | 132.0 |
| Short | Write | 8.469 | 16.42 | 10.293 | 140.2 |
| Short | Turn | 4.606 | 16.42 | 10.411 | 141.7 |
| Short | rTorrent | 2.387 | 20.15 | 11.840 | 971.0 |

In the longer capped runs, turn used less CPU than control in all
four pairs. Control's third launch used 13.34 CPU-s/GiB, with 5.06%
observed guest CPU steal and 2.50 CPU-s/GiB on storage threads.
Omitting each matched round in turn leaves a 7.1% to 39.8% CPU
saving against control. The measured advantage over the archived
binary is much smaller. It won three pairs and saved 2.5% overall.
The same sensitivity check spans an 11.0% saving to a 5.1% increase.

| Workload | Client | CPU-s/GiB | MiB/s | Peak PSS MiB | Worst p99 ms |
| --- | --- | ---: | ---: | ---: | ---: |
| Warm | Control | 1.721 | 322.52 | 10.006 | 13.9 |
| Warm | Turn | 1.536 | 306.03 | 10.012 | 11.7 |
| Warm | Archive | 1.883 | 341.67 | 9.794 | 17.0 |
| Warm | rTorrent | 1.856 | 353.94 | 11.303 | 11.7 |
| Evicted | Control | 3.677 | 176.60 | 9.771 | 37.0 |
| Evicted | Turn | 2.959 | 284.15 | 9.846 | 20.8 |
| Evicted | Archive | 4.182 | 180.82 | 9.881 | 38.6 |
| Evicted | rTorrent | 4.011 | 187.75 | 11.242 | 44.1 |
| Capped | Control | 7.387 | 16.09 | 10.457 | 175.4 |
| Capped | Turn | 5.132 | 16.10 | 10.669 | 167.0 |
| Capped | Archive | 5.263 | 16.10 | 10.459 | 160.7 |
| Capped | rTorrent | 2.847 | 16.41 | 11.787 | 973.6 |

The warm and initially evicted trials have no shared upload cap.
They are checks on the new executable. Differences among arms on
these tests cannot establish an effect from a paced write shortcut.
The first build's combined profile used 17.2% less aggregate CPU than
rTorrent warm, with lower median throughput. After eviction it used
26.2% less and won two of four CPU pairs. Confidence is low that
either magnitude will transfer to another machine.

## Why memory needed a separate test

On the first build the ordinary loop and turn measured 10.006 and
10.012 MiB warm. The archived binary measured 9.794 MiB in those
same rounds. Under the sustained cap, turn reached 10.669 MiB,
above the 10.64 MiB target. The paired gap to rTorrent looked good
because rTorrent itself used more memory than in the previous study.
These absolute misses explain why a relative comparison alone is
insufficient.

A separate warm trial used the existing second release of executable
text after seeding began. Its median peak reached **10.148 MiB**
against **9.952 MiB** for startup reclaim alone. The archived build
measured 9.881 MiB on this series. We stopped this treatment at the
warm check. The request to reclaim a mapping cannot guarantee it
will stay out of memory.

| Workload | Client | CPU-s/GiB | MiB/s | Peak PSS MiB | Worst p99 ms |
| --- | --- | ---: | ---: | ---: | ---: |
| Warm | Control | 1.828 | 339.96 | 9.952 | 7.0 |
| Warm | After seeding | 1.642 | 348.18 | 10.148 | 7.7 |
| Warm | Archive | 1.417 | 366.20 | 9.881 | 6.9 |
| Warm | rTorrent | 1.839 | 326.13 | 11.306 | 11.0 |

In four unscored inspection runs, the initial clean read-only mapping
held 1,008–1,160 KiB of PSS. A separate read-only segment contained
692 KiB of private changes. The [follow-up implementation](https://github.com/snapetech-org/TorrentNG/commit/6b5cdc1b7e2f269c8a056696a15640f9c2540c61)
leaves that later segment alone. The additional startup option
requires a private, clean, read-only file mapping at offset zero with
matching device and inode. It must include the executable's program
headers and a static string and end before executable code. Linux
can reload clean pages from the file when needed. No cache flush,
writable-memory discard or periodic reclaim is involved.

## What consumes the peer's CPU

These are 16 additional short transfers on one executable compiled
with seed diagnostics. They are excluded from the performance tables.
A quiet control used 4.429 CPU-s/GiB, versus 3.990 with clocks and
logging active. Three of four measured pairs ran faster with probes
active. The observed spread overwhelms a useful estimate of timer
overhead. Do not subtract a fixed instrumentation correction.

| CPU-s/GiB on the diagnostic build | Control | Write | Turn |
| --- | ---: | ---: | ---: |
| Receive | 0.173 | 0.184 | 0.173 |
| Intake | 0.169 | 0.194 | 0.185 |
| Plan | 0.066 | 0.090 | 0.140 |
| Credit | 0.366 | 0.592 | 0.528 |
| Storage | 0.977 | 1.398 | 1.646 |
| Polling remainder | 0.293 | 0.466 | 0.526 |
| Write | 0.581 | 0.735 | 0.969 |
| Settle | 0.099 | 0.191 | 0.282 |
| Other driver | 0.282 | 0.398 | 0.433 |
| All peer driver work | 3.005 | 4.247 | 4.883 |
| Scatter workers | 0.168 | 0.452 | 0.681 |
| Process total | 3.990 | 5.812 | 6.905 |

The polling remainder subtracts receive, credit and storage polls
from selection plus completion collection. Those three are nested.
Other driver time excludes the polling regions, intake, planning,
writes and settlement. Storage worker CPU is outside driver time.
Do not add individual probes to the inclusive process total.

Direct writes completed 2,006 groups in write and 2,002 in turn.
None of those attempts reported a short write or a blocked socket
on loopback. Turn used the narrower wait 2,241 times. Each timed
arm transferred 256 MiB. The added polling and writing shortcuts
did run, yet they showed no consistent reduction in the measured
cost of writing. The first timed turn launch alone reached 18.39
CPU-s/GiB. Storage probes in the control used 0.676 CPU-s/GiB
and could not be eliminated by changing which future was polled first.

## Test conditions

The performance tables include 160 scored transfers and 45 GiB
of verified payload. Another 16 transfers compare the probes on one
diagnostic executable. There were 24 socket controls and eight
unscored mapping checks. Four preflight transfers on the archive and
rTorrent overlapped compilation and were excluded before scoring.
No completed launch in the scored series was removed.

Linux x86-64, rustc 1.100.0, system allocator, four training partitions
and packed relative relocations. The linker could not order three
external symbols (`__udivti3`, `__floattidf`, `round`). Training and the
ordered link completed. The runner verified the order, training recipe,
compiler version and executable hashes. rTorrent 0.16.28 and libtorrent
0.16.28 were rebuilt at the pinned
[application](https://github.com/rakshasa/rtorrent/commit/0c23d278a7838402d4cec9689bf71e051332be67)
and [library](https://github.com/rakshasa/libtorrent/commit/392030e0fddbe4e423d059d9322382cf44aaaaf6)
revisions. Its binary hash changed since the previous study. Use
within-series comparisons for the relative gap.

Each series uses four launch orders balanced by position with reversed
pairs. Each round has a new request seed and the same content and
request order for every client. Clients run one at a time on CPUs 1–4,
with receivers on 5–8. The VM can experience other host load. The
runner copies each distinct executable once per series so that a
separate process using another copy cannot reduce the executable's
share of PSS.

The short and sustained capped workloads have four peers requesting
16 and 64 MiB each, respectively, a window of 32 and a shared limit
of 16 MiB/s. Warm and initially evicted tests use a single peer,
a window of 64 and payloads of 512 and 96 MiB, respectively. Each
TorrentNG arm uses eight-block scatter reads, demand prefetch,
`hybrid-confirm` cache reads, selective wakes, overlapping refills,
startup text reclaim, one malloc arena and a glibc cache depth of one.

CPU is total process CPU from first payload to completion divided by
verified GiB. Throughput, sampled peak PSS and the maximum receiver p99
are medians across runs. PSS sampling every 125 ms can miss short
peaks. A short first-payload window can report a rate above the nominal
cap because of startup credit. Full-session CPU and rate are retained
in the tables. The earlier median PSS targets are 9.86 MiB warm and
10.64 MiB under the sustained cap.

## Correctness

The final seven-package Rust suite passed 1,671 tests with two existing
ignored entries. All 867 engine tests also passed with each setting
off, write and turn. Tests cover 48 short-write boundaries including
partial headers, resumed bytes, exact credit, zero writes, errors,
backpressure, cancellation, timers, EOF and wakeups. Clippy passed
with warnings denied. The Python comparison suite passed 230 tests.

The two treatments completed 20 live controls. Global and per-torrent
changes from 16 to 4 and back to 16 MiB/s included 192 cancellations
with no late replies. Both passed stalled-reader, delayed join and
simultaneous-readiness checks. Four additional control runs repeated
the fragmented and split refill races. Of 28 speculative cancellations
per profile, late valid blocks numbered 7 on control, 6 on write and
9 on turn. A cancellation can race bytes already queued on the socket.
All required bytes verified and every serial tail and half-close
completed. These counts do not establish equal cancellation latency.

## Evidence and replay

See the [individual transfers](../../certification/reports/seed-ready-20261217/runs.csv),
[summary](../../certification/reports/seed-ready-20261217/summary.csv),
[matched differences](../../certification/reports/seed-ready-20261217/pairs.csv),
[timer controls](../../certification/reports/seed-ready-20261217/timers.csv),
[peer phases](../../certification/reports/seed-ready-20261217/phase_totals.csv),
[real socket controls](../../certification/reports/seed-ready-20261217/controls.csv),
[runtime settings and seeds](../../certification/reports/seed-ready-20261217/profiles.json)
and [build identities](../../certification/reports/seed-ready-20261217/qualification.json).
The [comparison instructions](../seed-efficiency-pipeline.md#isolating-ready-writes-from-changes-in-code-layout)
describe the settings for each comparison. The commands
below use the default seeds recorded in profiles.json. Use a new
output directory for each invocation.

```sh
python3 scripts/compare_seed_memory.py initial --mode ready-screen \
    --workload short --rtorrent /usr/bin/rtorrent --device-counters --output /var/tmp/short
for w in warm evicted capped
do
    python3 scripts/compare_seed_memory.py initial --mode ready-turn \
        --reference reference --rtorrent /usr/bin/rtorrent --device-counters \
        --workload "$w" --output "/var/tmp/turn-$w"
done
python3 scripts/compare_seed_memory.py initial --mode ready-reclaim \
    --reference reference --rtorrent /usr/bin/rtorrent --device-counters \
    --workload warm --output /var/tmp/reclaim-warm
for w in warm evicted
do
    python3 scripts/compare_seed_memory.py build --mode ready-image \
        --reference reference --rtorrent /usr/bin/rtorrent --device-counters \
        --workload "$w" --output "/var/tmp/image-$w"
done
for w in short capped
do
    python3 scripts/compare_seed_memory.py build --mode ready-combined \
        --reference reference --rtorrent /usr/bin/rtorrent --device-counters \
        --workload "$w" --output "/var/tmp/combined-$w"
done
```

For the independent startup screen use the same new build with
eight blocks, startup text reclaim and a glibc cache depth of one.
Use `--case 12 --seed 1720012 --repeats 4 --vary-requests --balanced-pairs`
in the native sweep with labels `control`, `defer`, `trim` and `both`.
Add `--lazy-qbit defer --lazy-qbit both --trim-startup trim --trim-startup both`.
The raw evidence bundle includes the exact profile and command wrapper.

Here `initial` is the peer-loop build, `build` is the subsequent
executable with the extra mapping option, and `reference` is the
[previous archive](seed-owner-20261216.md). Checkout and build
the source commits in qualification.json using the same training
recipe, or use the matching replay kit. Rebuilding does not guarantee
a byte-identical function order or identical memory use.
