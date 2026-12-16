# What makes seeding cheaper on a warm file, and what costs more when peers leave?

December 15, 2026 · Linux x86-64 · local ext4 · private loopback traffic

**The strongest result was on a warm 512 MiB file.** In six matched
pairs the experimental TorrentNG build used 42.1% less CPU per GiB and
delivered 18.2% more throughput than stock rTorrent in the median pair.
It won all six CPU comparisons and five of six throughput comparisons.
Peak proportional set size (PSS) was 8.8% higher. The throughput advantage
did not extend to the 96 MiB warm workload.

For a cold file the wider read policy nearly closed the median gap on the
fresh repeat, but rTorrent still delivered the file faster in nine of
twelve rounds. A short delay before handling replacement requests failed
to cut CPU reliably under a shared cap. **Both changes remain opt-in.**
The defaults in the production data path are unchanged.

Confidence is high in these observed comparisons, moderate in the
large-file CPU benefit on this host given [earlier measurements](seed-bridge-20261215.md)
and low in extrapolating to a NAS or public swarm. No single configuration
won on throughput, latency, CPU and memory across the workloads.

## Main comparisons

Each cell gives the median of paired TorrentNG/rTorrent percentage
differences and the number of TorrentNG wins. Lower is better except for
throughput. Each row uses the same two executables. Workloads and
TorrentNG options vary.

| Workload and TorrentNG settings | CPU s/GiB | MiB/s | Peak PSS | Worst peer p99 |
| --- | ---: | ---: | ---: | ---: |
| Warm 512 MiB, worker only | -24.6% (6/6) | +26.2% (6/6) | +6.9% (0/6) | -13.4% (5/6) |
| Warm 512 MiB, hybrid | -42.1% (6/6) | +18.2% (5/6) | +8.8% (0/6) | -25.6% (5/6) |
| Warm 96 MiB, hybrid with window | -16.7% (3/4) | -21.3% (0/4) | +6.6% (0/4) | +5.1% (2/4) |
| Cold 96 MiB repeat, extent | +17.7% (3/12) | -18.8% (2/12) | +7.5% (0/12) | -51.9% (10/12) |
| Cold 96 MiB repeat, window | -4.2% (7/12) | -3.9% (3/12) | +7.8% (0/12) | -31.0% (8/12) |
| Four peers, 16 MiB/s, automatic pacing | +61.1% (1/9) | +3.0% (7/9) | +2.7% (0/9) | -93.0% (9/9) |
| Same cap, refill pause | +60.2% (0/9) | +2.7% (7/9) | +4.2% (1/9) | -92.9% (9/9) |

The [paired intervals](../../certification/reports/seed-refills-20261215/comparisons.csv)
use the repository's two-sided sign calculation with Bonferroni correction
for four metrics and the other clients within each workload. Blank limits
mean the sample was too small for a bounded interval. The cold repeat's
window/stock CPU ratio ranged from 0.57 to 1.47 by that method. Throughput
ranged from 0.48 to 1.30. Only memory excluded equality for this pair.

## Where the CPU saving came from

The two large-file TorrentNG settings used the same layout, allocator,
anonymous verification chunks and eight-block scatter groups. Both left
prefetch disabled. The `plain` label adds hybrid Linux cache reads to
`worker`. A full inline hit avoids submitting the read to the disk worker.
A miss or unsupported operation uses the ordinary storage path.

| Warm 512 MiB medians | Prepared jobs | Inline hits | CPU s/GiB | MiB/s | Peak PSS MiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| Worker | 4,098 | 0 | 2.53 | 228.81 | 10.23 |
| Hybrid | 128 | 31,744 | 1.84 | 234.48 | 10.36 |
| rTorrent | — | — | 3.20 | 184.81 | 9.53 |

Relative to the worker-only arm, hybrid saved 28.9% CPU in the median
pair (5/6 wins), gained 2.4% throughput (4/6) and used 1.3% more peak
PSS (0/6). First response took 25.7% longer in the median pair. Different
pairings can rank the throughput medians differently. All ratios come
from the individual pairs. The worker-only arm already held a CPU lead
over stock, so the full gap cannot be credited to inline reads.

## Cold coverage and a peer that leaves early

The [Linux scatter worker](../../crates/rt-storage/src/scheduler/scatter.rs)
can now merge overlapping or adjacent cache advice and read contiguous
misses into their original slots with `preadv`. Short vector reads fall
back to exact reads. Only a real cache miss can earn advice. The narrow
`merge` policy keeps the existing `extent` byte budget. The wider `window`
policy can advise eight separate aligned MiB for a full 128 KiB group.

The first four cold pairs put `window` 62.1% ahead of stock on throughput
and 39.5% lower on CPU. Even `extent` led on that file. The fresh twelve
rounds used different data and request sequences and reversed the speed
result. We use the repeat for the headline. In the first four rounds
`merge` beat `extent` on cold speed in all four pairs (+14.1% median).
It lost all four warm CPU comparisons (+20.4%). Those short comparisons
are exploratory.

| Fresh cold 96 MiB medians | Sender reads at 4 MiB delivered | Device read operations | KiB per device read | CPU s/GiB | MiB/s |
| --- | ---: | ---: | ---: | ---: | ---: |
| Extent | 35.32 MiB | 910.5 | 108 | 2.31 | 287.53 |
| Window | 90.13 MiB | 389.5 | 252 | 2.12 | 285.35 |
| rTorrent | 96.00 MiB | 258.5 | 380 | 2.25 | 307.04 |

All three read a median 96 MiB from the device. Compared directly with
`extent`, `window` saved 16.7% CPU in 10/12 wins and improved paired
throughput 7.7% in 8/12. Its p99 rose 27.6%. The handshake-inclusive
CPU and throughput changes were -17.4% and +8.6% against `extent`,
and -4.4% and -2.6% against rTorrent.

## What happens when peers leave?

A [new sparse receiver](../../scripts/native_seed_sparse.py) sends 64
requests at once, each for one 16 KiB block from a distinct 1 MiB piece
on a private cold file. It compares replies to the source and closes after
either 64 or eight responses. The sender may have put additional bytes
on the wire. The denominator is what the peer actually consumed.
Per-process and block-device reads agreed at the medians below.

| Policy, four rotations | Read for 1 MiB consumed | Read for 128 KiB consumed | Bytes read per byte consumed on early close |
| --- | ---: | ---: | ---: |
| Extent | 8.88 MiB | 2.22 MiB | 17.75 |
| Merge | 8.88 MiB | 2.22 MiB | 17.75 |
| Window | 64.00 MiB | 16.00 MiB | 128.00 |
| rTorrent | 95.34 MiB | 54.99 MiB | 439.94 |

The [partial records](../../certification/reports/seed-refills-20261215/sparse.csv)
include a 500 ms observation period after disconnect. Later activity can
be missed. The narrow choices spent much less disk bandwidth for this
peer behavior. The wider policy consumed over seven times as much disk
traffic as the existing extent policy for the same number of verified
bytes. We exclude these partial transfers from speed comparisons.

## Capped upload cost

Each of four peers requested 16 MiB in random order with a window of
32. The clients shared a 16 MiB/s cap across their peers. The `single`
control uses automatic pacing and hybrid reads. `refill` adds a one
millisecond timer after a funded group of eight when at least eight
requests remain queued and no other read, buffered message or download
is pending. Actual delay can exceed the timer. An engine command can
interrupt the wait. There is no outstanding storage job or reserved
payload for the next turn during the pause.

| Nine rounds | CPU s/GiB | MiB/s | Peak PSS MiB | p99 ms | Voluntary switches/GiB on runtime or main thread |
| --- | ---: | ---: | ---: | ---: | ---: |
| Single | 3.20 | 16.42 | 10.51 | 134.8 | 69,920 |
| Refill | 3.68 | 16.41 | 10.42 | 137.8 | 72,224 |
| rTorrent | 2.19 | 15.93 | 10.13 | 1,910.6 | 34,432 |

The [diagnostic runs](../../certification/reports/seed-refills-20261215/intake.csv)
recorded 3,594 and 3,616 groups for 4,096 incoming requests. With
264 and 261 pauses the same work arrived in 2,080 and 2,021 groups.
Write counts stayed close. The timed runs excluded this logging.
Against `single` the median paired CPU change was -0.5% (5/9) and
p99 rose 5.0% (3/9 wins). Voluntary switches remained high. Simply
giving requests time to accumulate does not solve the scheduling cost.

All four [blocked receiver tests](../../certification/reports/seed-refills-20261215/stall.csv)
verified both files with at least 32 KiB still queued at each backlog
check. Both capped tests exercised the pause, while both uncapped tests
recorded zero pauses. The [live controls](../../certification/reports/seed-refills-20261215/control.csv)
verified every receiver with a late join, lag, global and torrent cap
changes, and 192 cancels with zero late replies. The global limit change
from 16 to 4 to 16 MiB/s delivered 22.0, 3.94 and 16.06 MiB/s over
the sampled phases. Per-torrent delivery was 18.75, 4.00 and 16.00
MiB/s. The short first phases include startup credit. The tests check
recovery and responsiveness. They cannot establish instantaneous rate compliance.

### A stronger test changed the receiver

We added a second version of the capped workload to isolate the request
schedule. Case 14 sends replacement requests one at a time. Case 16
waits for eight free slots and sends a group of eight in one socket
write. Both allow 32 outstanding requests and use identical content,
request order and rate limits. Both senders use their control settings.
The four combinations took every position once across four rounds.

| Sender | CPU s/GiB, individual | CPU s/GiB, grouped | Paired CPU change | Paired throughput change | Voluntary switches/GiB, individual to grouped |
| --- | ---: | ---: | ---: | ---: | ---: |
| TorrentNG | 3.97 | 2.32 | -39.6% | -0.02% | 69,136 to 23,720 |
| rTorrent | 2.16 | 1.76 | -19.2% | +0.22% | 40,432 to 7,168 |

Grouping reduced CPU in every pair for both applications. TorrentNG's
paired CPU premium over rTorrent fell from 92.0% to 34.0% on this
fixture. The [receiver comparison](../../certification/reports/seed-refills-20261215/cadence.csv)
is separate from the nine-round cap result above. The workload changes
the arrival pattern, socket writes and actual depth of the queue. It
does not isolate a particular syscall. Request p99 starts at submission,
which omits time spent forming a group. The sender has no control over
when outside peers issue requests.

**Next experiment, moderate confidence.** Count socket readiness events
and grant retries separately with the individual-request receiver. Test
whether a bounded receive threshold during an already scheduled
credit wait can prevent redundant wakeups. Restore immediate reads
before handling a control event or when the deadline expires. Include
a peer that sends only a single cancel, short message fragments,
half-close, an abrupt switch to one request in flight and a live rate
change. Reject any candidate that leaves a short message waiting for
more data. A second timer after each response has already failed this
cost comparison.

## Allocator experiment

The [earlier memory work](seed-bridge-20261215.md#memory-that-survives-removal)
screened the glibc thread cache without timing a transfer. Here the
`plain` control kept the normal thread cache. The `one` and `zero`
labels set `glibc.malloc.tcache_count` to one and zero respectively.
All three used a single arena, hybrid reads, anonymous verification
chunks, eight-block scatter groups and no explicit prefetch.

| Warm 96 MiB, four rounds | CPU s/GiB | MiB/s | Peak PSS MiB | Peak anonymous MiB |
| --- | ---: | ---: | ---: | ---: |
| Plain | 1.52 | 298.92 | 10.11 | 3.38 |
| One | 1.81 | 326.42 | 9.94 | 3.26 |
| Zero | 1.42 | 371.91 | 9.96 | 3.21 |
| rTorrent | 1.63 | 488.54 | 9.32 | 2.87 |

Both thread cache limits reduced peak PSS in all four pairs against
`plain`. Disabling the cache increased throughput 25.5% in this first
comparison. We repeated it on new content with nine fresh request
sequences.

In [the repeat](../../certification/reports/seed-refills-20261215/comparisons.csv)
the median paired changes for zero versus plain were -10.6% CPU (6/9
wins), +23.1% throughput (7/9), -1.3% peak PSS (8/9) and -40.4% p99
(5/9). All adjusted intervals included equality. Absolute median peak
PSS went from 10.11 to 9.98 MiB. Stock used 9.48 MiB. Compared with
stock, zero used 17.6% less CPU, delivered 24.4% less throughput and
used 5.4% more peak PSS in the median pair. Keep glibc defaults until
a larger transfer and a long-running, multi-torrent workload establish
whether the small memory saving survives allocator contention.

## What to keep

- Use the hybrid option as the leading candidate for large files on
  verified local, warm storage. Repeat on the target machine before
  changing its system-wide configuration.
- Keep narrow advice for partial requests. A future adaptive policy
  should earn wider reads with useful bytes delivered over time. One
  full group of eight was too weak a signal. Test sparse and early
  departures alongside each full download.
- Keep the pause disabled. Use the interleaved individual and grouped
  cases to measure changes to the actual socket path. Count timer,
  notification and socket behavior separately before assigning blame.

## Checks

All 825 engine tests passed with the experiments enabled. One older
storage test expected a worker to create a second read-ahead window
even when a Linux inline read satisfied the request. We made that
fixture explicitly use a worker and added a separate Linux inline
test for the same overlap, including unsupported-kernel fallback.
All 426 storage tests passed in both ordinary and experimental
configurations. The initial full-residency probe failed under build
load. It passed when isolated and the final suite passed all 138
probe tests with the residency checks intact. Targeted Clippy with
warnings denied and workspace Rust formatting passed.

Across 217 sessions, 172 were scored transfers. The balance comprised
four diagnostics, nine live or stall checks and 32 sparse sessions.
Receivers verified 345 complete copies plus 18 MiB of partial replies,
22.72 GiB in total. The partial reply hashes were independently checked
against regenerated fixture bytes. We recalculated 384 paired median
ratios and win counts directly from the raw observations, along with
the separate per-client cadence comparisons.

## Reproduction and limits

The [build manifest](../../certification/reports/seed-refills-20261215/builds.json)
identifies both binaries. We used the release daemon sources through
`7ffe2a38` with stock rTorrent 0.16.28. Use the probes at `3355bf59`.
The link used LLD, two training partitions, removal training, BOLT 19
and packed relative relocations. All 7,755 ranked functions matched.
The scored daemon had no BOLT instrumentation. The normal daemon uses
a different link. This was an experimental comparison against stock.

```sh
work=$(mktemp -d)
ln -s "$PWD/scripts/seed_layout_pair.py" "$work/cc"
CARGO_TARGET_DIR="$work/target" TNG_LAYOUT_PAIR="$work/pair" \
TNG_LAYOUT_TRAIN_PARTS=2 TNG_LAYOUT_CPUS=1-4 TNG_LAYOUT_RELR=1 \
TNG_LAYOUT_TRAIN_DETACH=1 TNG_LAYOUT_BOLT=llvm-bolt-19 \
TNG_LAYOUT_MERGE=merge-fdata-19 cargo rustc --release --locked \
  -p torrentngd --bin torrentngd -- -C linker="$work/cc"
```

Use an empty ext4 scratch directory with Linux device statistics.
The client ran on logical CPUs 1–4 and the driver on 5–8. Each timed
invocation of [the sweep](../../scripts/native_seed_sweep.py) used
`--request-timings --os-counters --device-counters --thread-costs
--vary-requests --client-cpus 1-4`. Every timed TorrentNG label used
`--one-arena` and `--verify-chunks`. All except `worker` used
`--hybrid-nowait`. The 96 MiB cases used `--read-checkpoint-mib 4`.
All single-peer cases used `--scatter LABEL=8`. Only `extent`,
`merge` and `window` set the corresponding prefetch flag. Only
`refill` used `--refill-wait`. See the [probe guide](../seed-efficiency-pipeline.md)
for partial reads, allocator settings and receiver cadence.

| Series | Seed | Case | Rounds | Labels in CLI order |
| --- | ---: | --- | ---: | --- |
| intake, diagnostic only | 921314 | 14 with `--drain-stats` | 2 | single, refill |
| cold | 921311 | 11 | 4 | extent, merge, window, rt |
| cap | 921315 | 14 | 9 | single, refill, rt |
| warm | 921311 | 13 | 4 | extent, merge, window, rt |
| repeatCold | 931311 | 11 | 12 | extent, window, rt |
| large | 931317 | 12 | 6 | worker, plain, rt |
| sparse64, sparse8 | 941321 | 64 and 8 replies | 4 each | extent, merge, window, rt |
| memory | 941323 | 13 | 4 | plain, one, zero, rt |
| cadence | 941332 | 16 and 14, `--interleave-bursts` | 4 | single, rt |
| repeatMemory | 951323 | 13 | 9 | plain, zero, rt |

The [per-session data](../../certification/reports/seed-refills-20261215/sessions.csv)
show actual rotation, verification and byte counts. CPU uses the
sender's process clock between first and last payload samples and is
normalized by total delivered GiB. The full columns start near the
peer handshake. Throughput uses delivered bytes and elapsed time.
Peak PSS is sampled and can miss short spikes. Device statistics can
include unrelated traffic. A cold fixture had zero resident pages
in this guest. A warm fixture was fully resident before timing.
Neither condition describes data in the host or drive cache. The
[thread table](../../certification/reports/seed-refills-20261215/threads.csv)
groups observed runtime and disk workers. It includes unmatched
samples and the residual against the process clock.

The [medians](../../certification/reports/seed-refills-20261215/medians.csv)
are descriptive and cannot be divided to reconstruct paired ratios.
The [run index](../../certification/reports/seed-refills-20261215/runs.csv)
records the raw file hashes. The separate evidence archive includes
the raw records, link inputs, reproduction commands, independent ratio
checks and the program that regenerates the CSV files.
