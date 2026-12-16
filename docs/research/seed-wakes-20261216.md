# Upload CPU, memory and socket wakeups, 16 December 2026

**Keep the new options experimental.** The combined settings lowered
CPU versus default TorrentNG in both short capped comparisons. With
four receivers and a longer transfer they still used 57–75% more CPU
than rTorrent. The same runs delivered comparable throughput and much
lower worst-peer p99 latency. High confidence in the direction of
the sustained CPU and memory gaps on this host. Low confidence in
their exact size on a different machine.

The first warm comparison favored tuned TorrentNG for all four pairs.
That result did not hold up. On a fresh 512 MiB fixture over 12 pairs
the tuned client won both CPU and speed four times. CPU totals were
almost equal. Peak PSS was higher in every pair. There is no evidence
here for a general performance lead or a default rollout.

The main comparisons use several configurations of the same ordinary
release. `normal` is the unmodified runtime default. `opt` combines
bounded request collection and a 16-frame receive threshold with
selective waiter wakeups, 16-block reads, hybrid cache-only probing
and allocator settings. `compact` adds one startup attempt to
release unused executable pages. `steady` isolates the effect of
switching off the hybrid policy. No custom linker settings are used.

## Matched results

The nine series include 196 timed sessions and 44.19 GiB of verified payload.
All changes below compare TorrentNG with rTorrent in the same round.
Lower CPU, peak proportional set size (PSS) and latency are better.
The final column counts rounds with both less CPU and higher throughput.
The two four-peer sizes share a 16 MiB/s upload cap and a window of 32.
One receiver has a window of 64 and no upload cap.

| Series | Total MiB | Peers | Settings | CPU/GiB | Throughput | Peak PSS | Worst p99 | Both wins |
| --- | ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: |
| resident | 512 | 1 | normal | +33.3% | −13.6% | +97.5% | +73.5% | 0/4 |
| resident | 512 | 1 | opt | −34.5% | +22.9% | +73.6% | −56.8% | 4/4 |
| resident | 512 | 1 | compact | −36.9% | +30.9% | +69.3% | −58.3% | 4/4 |
| holdout | 512 | 1 | compact | +14.1% | −1.1% | +69.9% | −35.0% | 4/12 |
| linux | 64 | 4 | normal | +90.8% | +3.9% | +107.8% | −93.1% | 0/6 |
| linux | 64 | 4 | opt | +32.8% | +4.0% | +85.0% | −92.5% | 0/6 |
| reclaim | 64 | 4 | opt | +60.7% | +2.8% | +66.6% | −92.7% | 1/4 |
| reclaim | 64 | 4 | compact | +51.9% | +2.8% | +63.7% | −92.4% | 0/4 |
| long | 256 | 4 | normal | +77.7% | +0.8% | +88.2% | −86.3% | 0/4 |
| long | 256 | 4 | opt | +74.6% | +0.8% | +70.4% | −85.2% | 0/4 |
| workers | 256 | 4 | normal | +120.2% | +0.8% | +88.4% | −85.4% | 0/4 |
| workers | 256 | 4 | opt | +57.2% | +0.8% | +70.8% | −85.1% | 0/4 |
| workers | 256 | 4 | steady | +62.4% | +0.8% | +73.3% | −85.6% | 0/4 |

### Independent 512 MiB repeat

We chose the compact settings after the four-pair warm comparison,
then fixed those settings and used a fresh fixture for 12 pairs.
The two middle columns are arm medians. The change and interval
use within-pair ratios. Each interval runs from the second to the
eleventh ordered ratio, with Bonferroni correction for these four
metrics. The nominal simultaneous coverage of at least 95% assumes
independent pairs. Host scheduling can correlate neighboring runs.
The other series are too short for bounded simultaneous intervals.

| Metric | Compact | rTorrent | Paired change | 95% interval | Wins |
| --- | ---: | ---: | ---: | ---: | ---: |
| CPU-s/GiB | 1.813 | 1.789 | +14.1% | −39.1% to +44.1% | 4/12 |
| MiB/s | 367.747 | 355.791 | −1.1% | −38.1% to +40.4% | 6/12 |
| Peak PSS, MiB | 17.094 | 10.072 | +69.9% | +67.2% to +71.7% | 0/12 |
| Request p99, ms | 7.600 | 11.004 | −35.0% | −64.7% to +79.7% | 9/12 |

Total payload CPU across 6 GiB per client was **10.1374 seconds for
TorrentNG and 10.1436 seconds for rTorrent**, a difference of 0.06%.
The transfer windows summed to 18.17 and 17.01 seconds respectively.
The median CPU ratio gives each pair the same weight and was 14.1%
higher for TorrentNG. Several larger wins offset more frequent losses
in the sum. The intervals span both a CPU win and a loss. This is
insufficient evidence for equivalence.

The memory result is much clearer. The difference between median
sampled peaks was 7.02 MiB. File-backed PSS differed by 6.21 MiB
(13.64 versus 7.43 MiB), and anonymous memory differed by 0.80 MiB.
Those maxima can occur at different times. File-backed PSS includes
libraries and data mappings as well as executable pages. Counting
only the heap would miss most of the observed difference.

### Memory and the duration of each transfer

The compact comparison isolates one attempt to release clean executable
pages after constructing the API routes. Peak PSS fell in four out of
four pairs for each workload, by a paired 2.9% on a warm 512 MiB
transfer and 2.1% under the short shared cap. The size of that effect
is small relative to the gap with rTorrent. In the capped repeat,
compact used 4.7% less median paired CPU than the same settings
without reclaim but 4.7% more total CPU. There is no reliable CPU
gain attributable to reclaim.

The combined settings reduced CPU relative to default TorrentNG in
six of six short capped pairs (32.2% median improvement) and four of
four in the short repeat (14.2%). The first 256 MiB series showed a
6.7% improvement with only two wins in four. The slowest peer's
request p99 rose 7.7% in the first short comparison and 8.6% in the
first longer one. Confidence is moderate that the combination reduces
CPU in the short capped test and low that the same reduction persists.

The longer sessions also change where reads run. On the first 256 MiB
series the combined daemon counted 608 to 2,176 worker hits per session.
It recorded zero cache-only read fallbacks and Linux charged zero
physical read bytes in those four sessions. The median ratio of fast
read hits to backend operations fell from about 99% on the first
64 MiB series to 90% at 256 MiB. The existing hybrid policy can pause
probes after a complete hit takes at least 1 ms of elapsed time.
Scheduling delay can contribute to that elapsed time. These counters
alone cannot tell whether the policy reacted to time spent running or
waiting for a CPU.

We repeated the 256 MiB case with only the hybrid policy disabled
on one arm. The worker-only arm won the first two CPU pairs against
hybrid and lost the last two. It used 8.8% more median paired CPU
and 10.8% more total CPU, while its median disk-thread cost rose from
0.25 to 1.48 CPU-s/GiB. Its runtime worker cost fell from 3.64 to
3.04 CPU-s/GiB. Moving more reads onto workers shifted the cost and
failed to close the gap. The combined arm used 25.9% less CPU than
default TorrentNG in the repeat, yet 57.2% more than rTorrent.

## Separating the effects

The first build with overlap disabled split the default comparisons
on CPU against the starting commit. It used 1.4% more in the short
capped test, 6.1% more at 96 MiB uncapped, and 0.9% less at 512 MiB
uncapped. It won three, two and three of the respective six pairs.
Against rTorrent the two uncapped CPU gaps were 38.0% and 26.4%.
The earlier warm advantage did not reproduce with default settings.

In that first capped screen, overlap alone used 5.7% less CPU than
the same binary with it off, winning four of six. Voluntary worker
switches rose 11.8%. Adding 16-block scatter and selective wakeups
brought the CPU decrease against default to 16.3% with five wins.
The isolated comparison against scatter and selective wakeups without
overlap gave 19.9% lower median paired CPU but **5.6% higher total
CPU**. One overlap run cost 9.18 CPU-s/GiB. No rows were dropped.

The second 64 MiB comparison used the final ordinary release. These
are separate medians for each column. Relative percentages elsewhere
use ratios within matched rounds. P99 is the slowest receiver's
99th-percentile request time in each session.

| Arm | CPU-s/GiB | MiB/s | Peak PSS MiB | P99 ms | Voluntary worker switches/GiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| Default | 3.921 | 16.416 | 19.73 | 134 | 76,192 |
| Overlap, scatter 16, next waiter | 2.735 | 16.417 | 19.75 | 140 | 74,304 |
| Same plus 16-frame threshold | 3.004 | 16.417 | 19.75 | 157 | 19,576 |
| Previous runtime options | 3.943 | 16.420 | 17.64 | 152 | 38,736 |
| Combined options | 2.700 | 16.419 | 17.58 | 147 | 14,936 |
| rTorrent | 2.020 | 15.787 | 9.50 | 1,950 | 34,656 |

Compared with the previous runtime options, combining overlap with
the higher threshold cut median paired CPU 23.4% in this short series
with five wins. The advantage shrank to 0.9% in the first 256 MiB
series with two wins out of four. In that series, the combined arm
used 6.1% less total CPU than the default and 69.8% more than rTorrent.
All four sustained pairs improved p99 over rTorrent, and all four
worsened it against the TorrentNG default. Neither short-transfer
throughput above the configured cap nor a single faster launch
establishes superior sustained performance.

## What changed

In [0b6f422](https://github.com/snapetech-org/TorrentNG/commit/0b6f4222b177f7323d79f1cc1eb39763b5bd731b)
the Linux diagnostic build gained per-poll thread CPU measurements.
Each sample ends before a future returns pending. Another thread may
resume it later. This keeps time waiting for credit, storage or socket
readiness out of the CPU measurements. The sweep rejects failed
clocks, missing peer summaries and overlapping totals. Instrumented
rows are excluded from the performance comparisons.

[7765a38](https://github.com/snapetech-org/TorrentNG/commit/7765a38218304a2ee1d56fdc331d3d62315ca94a)
lets a busy plaintext v1 seed begin the next rate-limited read while
replacement requests accumulate. The queue has to cover the next
group. Controls already in the receive buffer bypass the delay.
A local command or completed read can end the wait early. Three
milliseconds is a timer target. Scheduling can delay actual service.

[3b77ded](https://github.com/snapetech-org/TorrentNG/commit/3b77ded8400dca975bca5d251b3762fed2d45a18)
adds a 16-frame Linux receive threshold and allows the threshold
to be combined with overlap. The socket returns to its original
low-water mark on input, timeout, command, read completion or exit
from pacing. A failed restore closes the peer. The original fixed
pause remains a separate mode. No release or runtime default changed.

## Why the CPU gap persists

The [tested libtorrent peer loop](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/protocol/peer_connection_base.cc)
keeps the current chunk across requests for the same piece. On the
plaintext path it hands the chunk iterator's data to the
[socket send operation](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/net/socket_stream.h).
When the quota is exhausted it removes write interest and deactivates
the throttle node. A granted turn re-enables writing. The kernel
still has work to do. This design avoids an intermediate application
buffer and a new worker handoff for each chunk hit.

Our four-peer, 64 MiB experiments show two different costs.

- The default daemon spent a median 1.02 CPU-s/GiB on its disk and
  storage threads. The combined settings reduced this to 0.013.
  Some work moved onto runtime workers, including cache-only reads.
- Runtime workers in the combined arm still cost 2.69 CPU-s/GiB.
  rTorrent's main thread cost 2.02. The corresponding voluntary
  switch counts were 14,936 and 34,656 per GiB. User CPU was
  approximately 1.52 versus 0.16 s/GiB, while system CPU was
  1.36 versus 1.92. Those coarse process ticks have a resolution of
  0.16 s/GiB in a 64 MiB sample. Thread roles differ across programs.

Reducing wakeups alone cannot explain the remaining gap. In the
direct threshold comparison, median paired worker switches fell
73.9% but CPU rose 6.1%. Total CPU across those six pairs fell only
1.4%. Confidence in a CPU benefit from that threshold alone is low.

### Separate diagnostic runs

One 4,096-block run per arm, with counters enabled. A request run
counts consecutive requests handled together. The eight-frame and
sixteen-frame rows both use overlap and selective wakeups.

| Configuration | Receive wakeups | Single-request runs | Credit retries | Threshold armed | Threshold expired |
| --- | ---: | ---: | ---: | ---: | ---: |
| Default | 3,920 | 3,841 | 2,003 | 0 | 0 |
| Overlap, scatter 16, next waiter | 573 | 292 | 535 | 0 | 0 |
| Same plus eight frames | 2,253 | 1,994 | 530 | 248 | 8 |
| Same plus sixteen frames | 424 | 160 | 530 | 242 | 26 |
| Previous runtime options | 2,189 | 1,961 | 527 | 249 | 25 |
| Combined options | 434 | 173 | 513 | 241 | 31 |

The eight-frame threshold allowed input before a full group
accumulated. Enabling a threshold keeps the socket in the receive
selection while the next rate-limited read is pending. Overlap alone
defers that receive poll. Either approach can be interrupted.

For a separate two-round diagnostic on the earlier metered build,
the following are median microseconds of peer-driver CPU per verified
16 KiB block. The driver total includes all the other columns.
Storage here measures polling the storage future on the peer thread.
It excludes work done by a separate disk thread.

| Metered configuration | Driver | Receive | Intake | Plan | Credit | Storage | Write | Remaining |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Default | 28.06 | 4.08 | 1.59 | 0.68 | 3.92 | 4.37 | 7.54 | 5.88 |
| Next waiter only | 37.51 | 5.47 | 1.72 | 0.97 | 5.67 | 6.20 | 10.21 | 7.28 |
| Previous runtime options | 34.70 | 2.83 | 2.27 | 0.58 | 3.68 | 12.61 | 7.64 | 5.08 |

Driver polls fell from a median 6,406.5 to 2,776.5 with the previous
options. Polls became more expensive. The timer calls themselves add
work. The table helps select where to measure next. It cannot predict
a release gain or partition CPU on the later overlap build.

## Repeating the warm experiment

For an isolated Linux trial with the ordinary release, these are the
environment overrides behind `compact`. Apply them to a single process
in a disposable test setup. They are not a recommendation for a
mixed workload. The benchmark flags and per-arm definitions are below.

```sh
export MALLOC_ARENA_MAX=1
export TNG_STORAGE_ANON_LARGE_FRAMES=auto
export TNG_STORAGE_PEER_READ_NOWAIT=hybrid-confirm
export TNG_STORAGE_SCATTER_PREFETCH=demand
export TNG_STORAGE_SCATTER_READS=16
export TNG_DAEMON_TEXT_RECLAIM=1
export TNG_UPLOAD_TURN_WAKE=next
export TNG_UPLOAD_REFILL_WAIT=overlap
export TNG_UPLOAD_RCVLOWAT=16
```

The last three settings target shared pacing. A single uncapped peer
does not enter the paced refill path. The warm test measures the whole
configuration, including existing storage and memory settings. It
cannot show that the new socket or refill changes caused the warm gain.
Page reclaim is a best-effort startup request. The performance sampler
measures the resulting memory, without verifying successful reclaim
from daemon logs.

For a paired repeat, use a fresh shell without those overrides.
The sweep sets them only on the specified candidate. Point `TNG`
and `RT` at private executable copies on the same filesystem, set
`OUT` to a fresh results directory and load the matching libtorrent.
Adjust both CPU sets together on hosts with a different topology.

```sh
taskset -c 5-8 python3 scripts/native_seed_sweep.py \
  --client "compact=torrentngd:$TNG" \
  --text-reclaim compact --next-turn compact --scatter compact=16 \
  --one-arena compact --hybrid-nowait compact --confirm-slow compact \
  --verify-chunks compact --demand-prefetch compact --overlap-refill compact \
  --rcvlowat compact=16 --client "rt=rtorrent:$RT" \
  --read-checkpoint-mib 4 --case 12 --client-cpus 1-4 \
  --request-timings --os-counters --thread-costs --device-counters \
  --vary-requests --repeats 12 --seed 1201612 --output "$OUT/holdout.jsonl"
python3 scripts/seed_sweep_report.py "$OUT/holdout.jsonl" \
  --candidate compact --clients compact rt --cases 12 --repeats 12
```

## Correctness and coverage

The 34 completed functional trials verified 615 MiB separately from
the throughput sweeps. Sixteen used the overlap build and 18 the final
build. The refill probe sets hybrid reads. Its settings differ from
the fully tuned performance arm.

- Each build passed eight shrinking-window tests. They combined
  32 and 96 requests, full and split bursts, and default or selective
  wakeups. Each included seven cancellations, fragment delivery,
  completion at a single outstanding request and a TCP half-close.
  Each entered the bounded wait at least once. The final eight also
  armed the eight-frame threshold. The receiver still saw 15 replies
  after cancellation on the overlap build and 14 on the final build
  across the 56 cancellations in each set. An in-flight frame can
  arrive after a cancellation. The test verifies the data and rejects
  other unsolicited blocks.
- With 16-block scatter, the 96-request control armed the 16-frame
  threshold 11 times. A separate 32-request attempt never armed that
  threshold. The coverage check rejected the attempt. Repeating with
  an eight-frame threshold produced eight activations. Those two
  completed extra tests saw seven late replies in 14 cancellations.
  The four-peer 32-request diagnostic did exercise the 16-frame path.
  There is no guarantee that every 32-request burst will trigger it.
- Four stall tests per build left 3,801,088 bytes or more queued
  for a paused peer when the healthy peer completed. Both payloads
  verified afterward. The uncapped control recorded no delayed refill
  or threshold activation.
- On each build the global and torrent-specific rate controls moved
  from 16 to 4 and back to 16 MiB/s with a second peer joining 100 ms
  late. All four trials completed with 48 cancellations apiece and no
  late replies. Separate four-peer trials covered a late join and a
  50 ms request delay. The trace harness records settings and outcomes.
  It does not count threshold activations.

The Rust socket test independently sends one cancellation below
272 bytes, restores the socket on read completion and reads that
message. The probe checks that the watermark is restored to one byte
on that socket.

## Reproduction

See the [build identities and tables](../../certification/reports/seed-wakes-20261216)
and [previous study](seed-groups-20261215.md). This host runs Linux
6.18.64 on x86-64 with ext4. The harness uses private loopback TCP,
one daemon at a time on logical CPUs 1–4 and receivers on 5–8. Virtual
CPU placement and host load can vary. The daemon executables were
copied in 4 KiB writes to the same filesystem and verified by SHA-256.
Each sweep used fresh processes, rotated launch order and the same
random requests for each arm within a round. Files were resident before
the transfers. No profiler, wake logging or compilation ran during
scored sessions.

The ordinary daemon builds used Rust 1.100.0, Cargo release defaults,
size optimization, ThinLTO, one code generation unit and the system
allocator. rTorrent and rakshasa libtorrent were built unmodified from
v0.16.28 with GCC 14.2, `-O2 -g0`, `--disable-debug` and
`--disable-static`, using tinyxml2 for XML-RPC. The competitor binary,
host and linking differ from earlier studies. A cross-day difference
does not isolate a regression. This comparison covers rTorrent only.

Run `scripts/native_seed_sweep.py` with `--client-cpus 1-4`,
`--vary-requests`, `--request-timings`, `--os-counters`,
`--thread-costs` and `--device-counters`. Pin the harness to CPUs 5–8.
Add `--read-checkpoint-mib 4` on cases 12 and 13. Use the listed seed,
case and number of repeats. Each series is independent.

| Series | Case | Rounds | Seed | Arms in launch definition order |
| --- | ---: | ---: | ---: | --- |
| screen | 14 | 6 | 1200314 | old new open wide mix rt |
| short | 13 | 6 | 1200313 | old new rt |
| warm | 12 | 6 | 1200312 | old new rt |
| linux | 14 | 6 | 1201314 | normal kernel final prev opt rt |
| long | 17 | 4 | 1201317 | normal prev opt rt |
| resident | 12 | 4 | 1201412 | normal opt compact rt |
| reclaim | 14 | 4 | 1201414 | normal opt compact rt |
| workers | 17 | 4 | 1201517 | normal opt steady rt |
| holdout | 12 | 12 | 1201612 | compact rt |

The short sweep's outer shell encountered a parse error after writing
its 18 rows when the launcher changed during execution. All labels,
rounds, hashes, timings and verified byte counts passed independent
validation. Later runs read the launcher into memory before execution.

### Names and options

- `old` is the default at 16b638d. `new` is 7765a38 with experimental
  flags off. `open` adds `--overlap-refill` alone. `wide` uses
  `--scatter=16` and `--next-turn`. `mix` combines those three flags.
- The remaining TorrentNG performance arms use 3b77ded. `normal`
  is the default. `kernel` repeats the three `mix` options without
  a socket threshold. `final` adds `--rcvlowat=16`. The diagnostic
  `half` adds `--rcvlowat=8` to `kernel`.
- `prev` uses the previous runtime options `--one-arena`,
  `--verify-chunks`, `--hybrid-nowait`, `--confirm-slow`,
  `--demand-prefetch`, `--scatter=16`, `--next-turn` and
  `--rcvlowat=8`. It uses the ordinary link with no code reclaim.
- `opt` combines the previous options with `--overlap-refill` and
  changes the threshold to 16. `compact` additionally requests
  `--text-reclaim` at startup. All three use the same file. There
  is no trained function order or custom relocation packing here.
- `steady` repeats `opt` with its hybrid read policy switched off.
  It omits `--hybrid-nowait` and the matching `--confirm-slow` flag.
  Both switches configure one daemon variable. The remaining settings
  and binary match within each round.
- `rt` uses rTorrent. In the early diagnostic build `plain` is the
  default, `signal` uses `--next-turn`, and `joint` uses the `prev`
  options. The work counters used two repeats each of cases 14 and
  13 with seeds 1201114 and 1201113. The separate wake counters
  used one case 14 round with seed 1201214. Exploratory diagnostic
  runs taken during compilation were excluded.

Flag names above are shorthand. Each switch takes the arm label,
such as `--overlap-refill opt --scatter opt=16 --rcvlowat opt=16`.
The new daemon setting is `TNG_UPLOAD_REFILL_WAIT=overlap`. On Linux,
`TNG_UPLOAD_RCVLOWAT=16` requests the new threshold. These are
experiments, with no automatic selection based on the benchmark.

## Validation

The seven-package Rust run covered rt-engine, rt-storage, rt-peer-wire,
rt-session, rt-db, rt-api-qbit and torrentngd. The ordinary build passed
1,624 tests with two ignored. The run with seed diagnostics passed
1,625 with two ignored. The sets overlap. Clippy with warnings denied
passed for both configurations, as did workspace formatting and 155
Python tests covering the probes and reporting. The test counts cover
these selected packages and scripts only.

The archive verifier rebuilds the SHA-256 digest of each deterministic
fixture, checks each timed executable against its private copy, and
runs the sweep validator for every numerator. It verifies that the
recomputed paired ratios match those reported by the validator.
Nine negative checks rejected missing and duplicate trials, changed
request order, altered binary identity, instrumentation in a timed
row, inconsistent CPU arithmetic, a short payload, a mislabeled
configuration across every round and a failed receiver verification.
Receiver-side payload verification ran during transfer. Logs alone
cannot independently prove what was on the wire. The checks omit
public swarms, rotating disks, network filesystems, VPNs, power loss
and long-lived mixed workloads.

## Next experiment

Separate read cost from scheduling delay on the same final daemon.
Measure thread CPU and wall time inside each cache-only group and
record why the next group moved to a worker. Keep slow calls and
misses on the existing fallback path. Compare the same request stream
with the new counters disabled for scoring. The sustained runs leave
a larger user CPU gap than a switch-count gap, so count work per
delivered block through admission, read completion and socket writes
before adding another receive threshold.

For memory, compare startup and active file-backed PSS using the same
final binary, load order and shared libraries on the intended host.
The earlier ordered link and packed relocations require their own
comparison. Keep startup, recheck, cancellation and API checks in that
experiment. The evidence here gives no reason to enlarge read-ahead
on mixed storage.
