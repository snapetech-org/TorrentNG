# How rTorrent serves uploads and what TorrentNG can reuse

15 December 2026 · Linux x86-64 · isolated, verified loopback transfers

**The default now delivers a busy capped swarm with roughly half the
previous CPU cost on this host. Stock rTorrent still leads on CPU and
memory.** Its coarse timer explains most of the pauses. Changing that
timer alone left its CPU advantage largely intact. The next opportunity
is the cost of repeatedly scheduling and settling a group of requests in
the runtime. Most of the memory gap exists before an upload starts.

- [Four simultaneous receivers](#the-current-result)
- [Source-level comparison](#what-the-competing-daemon-does)
- [Timer experiment](#does-the-coarse-rtorrent-timer-explain-the-cpu-gap)
- [Joining a busy seed](#eight-receivers-and-upload-slots)
- [Fast-link risk](#when-the-upload-cap-is-practically-out-of-the-way)
- [Memory attribution](#what-occupies-memory)
- [Engineering conclusions](#engineering-conclusions)

## The current result

**High confidence in the four-receiver improvement on this host.**
The revised default used less CPU per GiB than starting TorrentNG in
all ten matched rounds. Its median paired CPU ratio was 0.514, a 48.6%
reduction, with a range of 0.282 to 0.905. The median paired throughput
ratio was 1.000. The last column below counts all-zero intervals, a
subset of the gap column.

Four receivers each requested 16 MiB from one torrent with a shared
16 MiB/s cap. The labels in parentheses identify the `confirm` series
in [live.csv](../../certification/reports/seed-turns-20261215/live.csv).
Each client occupied each position twice across ten rounds. Each result
is a median except the interval counts, which are pooled.

| Client | Session CPU s/GiB | MiB/s | Worst peer p99 ms | Gaps / intervals | Entire swarm silent |
|---|---:|---:|---:|---:|---:|
| Starting default (`old`) | 16.15 | 16.40 | 298 | 0 / 150 | 0 |
| Revised with automatic turns off (`off`) | 14.37 | 16.39 | 285 | 0 / 149 | 0 |
| **Revised default (`final`)** | **7.46** | **16.40** | **305** | **0 / 151** | **0** |
| Revised with inline buffer reuse (`resident`) | 7.97 | 16.40 | 290 | 0 / 149 | 0 |
| Stock rTorrent (`rt`) | 1.85 | 12.72 | 1,948 | 135 / 165 | 129 |

Relative to the same binary with automatic turns disabled, the default
used less CPU in nine of ten rounds. Its median paired CPU ratio was
0.572. Relative to starting TorrentNG, disk worker voluntary switches
fell from 6,249 to 506 per 64 MiB and runtime switches from 4,292 to 1,915.
Worst-peer p99 versus starting TorrentNG was mixed. It improved in four
rounds, and the highest observed p99 ratio was 1.83 times the control.

Stock rTorrent used less CPU in every round. TorrentNG needed a median
3.96 times its CPU per GiB. TorrentNG delivered a median 1.288 times
as much per second and had 0.157 times the worst-peer p99. Those are
medians of paired ratios. They describe these short capped transfers.
A longer transfer could amortize initial credit and timer phase differently.

The retained-buffer version beat the default on CPU in only five of ten
pairs. Its median paired ratio was 1.041. The additional path checks and
cache lookups have a cost. It remains an experiment, never a requirement
for the default improvement.

## What the competing daemon does

The comparison uses the locally built [rTorrent 0.16.28](https://github.com/rakshasa/rtorrent/tree/0c23d278a7838402d4cec9689bf71e051332be67)
and its matching [Rakshasa libtorrent](https://github.com/rakshasa/libtorrent/tree/392030e0fddbe4e423d059d9322382cf44aaaaf6).
Both checkouts were clean. The library is the code that runs the peer protocol.
These findings are specific to this release and the unencrypted TCP path.
Confidence is high in the source observations and moderate in how much CPU each explains.

| What happens | Source in the measured library | Consequence |
|---|---|---|
| A writable connection drains ready work in a loop, keeping its state across partial writes. | [Peer connection write loop](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/protocol/peer_connection_leech.cc#L586-L645) | A socket wakeup can advance several requests. |
| A peer retains a reference to the current piece. The same piece index reuses it. A change releases the old reference. | [Chunk acquisition](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/protocol/peer_connection_base.cc#L311-L350) and [release](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/data/chunk_list.cc#L163-L218) | Adjacent requests avoid dispatching a fresh blocking read job. Several peers can reference the same chunk. |
| File-backed chunks use shared mappings. A plain upload walks the mapped ranges and calls the stream writer. | [File ranges](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/torrent/data/file_list.cc#L591-L671), [mapping](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/data/socket_file.cc#L132-L157), [writer](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/protocol/peer_connection_base.cc#L737-L790) and [socket](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/net/socket_stream.h#L62-L67) | There is no intervening heap payload buffer on this route. The socket still uses send, and file-backed pages can incur faults. Encryption uses a separate buffer. |
| An exhausted connection removes write interest and deactivates itself. A shared throttle distributes elapsed-time credit. Its deadline is rounded up to a whole second. | [Throttle](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/net/throttle_internal.cc#L78-L91), [interval calculation](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/torrent/throttle.cc#L106-L122), [scheduler](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/torrent/system/scheduler.cc#L96-L102) and [rounding rule](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/torrent/utils/chrono.h#L27-L34) | This can amortize wakeups across a large burst. The measured gaps are consistent with that tradeoff. Whole seconds would cost interactive peers too much latency. |

A payload reaches the network through several layers of TorrentNG even on an
in-memory read. The prior worker waited in a channel receiver while holding
a second mutex. The upload scheduler could repeatedly admit one block of a
larger pending group. A cache hit could pay for queue admission, worker
wakeup, a path lookup and a return to the runtime. The regular TCP writer
already uses vectored writes. Reducing the number of complete trips through
that path is more useful than duplicating a different socket call.

## What changed

- A bounded FIFO wakes one portable disk worker per job. Idle workers wait
  without holding the dequeue mutex. Shutdown drains admitted work. The
  queue retains overload and disconnected errors. The io_uring path is unchanged.
- Limited peers on one torrent can wait in virtual service order for a fully
  funded group. A sleeping request holds no payload, worker or speculative
  credit. Current limits, outstanding debt and both buckets are checked under
  the same lock as the debit. A single block still progresses on a slow link.
- The delayed-request test revealed that a connection could accumulate a
  large lead while idle. On resumption the scheduler bounds that lead relative
  to the start of the most advanced grant. It preserves the rank of parked
  demands and leaves unsettled reservations alone.
- The Linux resident experiment takes a slice of the existing bounded
  read-ahead window, upgrades the original descriptor and validates the path,
  file extent and invalidation generation. It backs off on misses and slow
  probes. It does not attempt a speculative file data read. A miss returns
  to the worker. A same-inode truncation now invalidates a too-long cached
  response on the worker as well.

File identity and length checks do not detect every in-place rewrite of an
unchanged-length file by another process. TorrentNG still requires normal
piece verification and storage invalidation. A memory mapping can also fault
on cold storage or a concurrent truncation. The direct reuse experiment
therefore uses immutable owned bytes. It adds no new per-peer payload cache.

See the [rate tree](../../crates/rt-engine/src/transfer/rate.rs),
[network budget](../../crates/rt-engine/src/network_budget.rs),
[portable worker queue](../../crates/rt-storage/src/backend.rs),
[read scheduler](../../crates/rt-storage/src/scheduler.rs) and
[Linux read policy](../../crates/rt-storage/src/warm_read.rs).
The default automatic policy requires two or more registered peers on
a single active torrent with an 8–62.5 MiB/s global cap and capacity for
a full group. Other configurations retain ordinary admission.

## Does the coarse rTorrent timer explain the CPU gap?

**It explains most of the delivery pauses in this workload. The CPU
advantage survived when those pauses disappeared.** To test causality,
I rebuilt the competing server from the same objects. Recompiling the
unchanged throttle source and relinking reproduced both the stock executable
and shared library byte for byte. Then I changed only the scheduling call
in `ThrottleInternal::receive_tick`, keeping the quota algorithm, initial
credit, socket path and storage implementation intact. Separate executable
runpaths selected the two private test libraries. The stock binaries remained
untouched. All three library paths and hashes were checked.

Six interleaved rounds used the same four receivers and shared limit as
the final comparison. Each permutation appeared once. No patched build is
included in the stock rTorrent competitive figures.

| Quota deadline | CPU s/GiB | MiB/s | Worst peer p99 ms | All-zero quarters / total | Main voluntary switches |
|---|---:|---:|---:|---:|---:|
| Stock, rounded up | 1.44 | 12.67 | 1,955 | 83 / 104 | 393 |
| Calculated interval with no rounding | 1.52 | 18.02 | 953 | 28 / 69 | 409 |
| Fixed 100 ms | 1.65 | 16.50 | 421 | 0 / 85 | 421 |

The unrounded variant used `Scheduler::wait_for` with the existing
`calculate_interval()` result. The fixed variant used `wait_for` with a
100 ms duration. Both reduced worst-peer latency in all six pairs. At
100 ms the median paired p99 ratio to stock was 0.214 and the paired CPU
ratio was 1.144, with CPU spanning 0.843 to 1.809 times stock. The observed
18.02 MiB/s includes initial quota and the timing of a short run. The test
does not demonstrate long-run service above the configured cap.

Confidence is high in the timing effect on this build and moderate in the
CPU cost. These controls refute the idea that copying the one-second timing
would close our CPU gap. They leave rTorrent's direct path from a retained
piece to a writable socket as a strong candidate. The experiment does not
assign the residual CPU difference to any individual instruction, language,
mapping mechanism or executor.

## Effects of the queue and scheduling changes

The first eight rotated rounds used the same binding cap and request window
as the main comparison. They distinguish the storage queue from the upload
scheduler. Each value below is the median of eight sessions. Voluntary
switches are the kernel counters accumulated over the transfer, aggregated
by thread group. A switch can have many causes, so it does not count queue
notifications directly.

| Build or mode | CPU s/GiB | MiB/s | Disk worker voluntary switches | Runtime or rTorrent main voluntary switches | Worst peer p99 ms |
|---|---:|---:|---:|---:|---:|
| Starting TorrentNG | 14.90 | 16.39 | 5,720 | 4,846 | 294 |
| Queue change alone | 11.89 | 16.40 | 3,939 | 4,728 | 306 |
| Same binary with full shared turns | 5.35 | 16.38 | 512 | 2,059 | 290 |
| Stock rTorrent | 1.57 | 12.33 | — | 388 | 1,962 |

The queue change alone reduced CPU versus the starting build in five of eight rounds. Adding
full turns beat both controls in all eight. Compared to the queue control,
median disk CPU fell from 190 to 81 ms and runtime CPU from 556 to 258 ms
per 64 MiB. The median paired total CPU ratio was 0.431. Only the turn
comparison holds the executable constant. No TorrentNG run had a complete
250 ms interval with a receiver getting zero bytes while all still needed
data. Stock rTorrent had 111 such intervals out of 138.

The queue results outside the binding cap were mixed. The first ten
high-cap rounds cut the median disk voluntary switches per job from 2.00
to 1.00, but throughput was 178 versus 272 MiB/s and the paired CPU
ratio was 1.072. In three runs each, three sequential peers and one peer
requesting shuffled blocks gave paired CPU ratios of 1.063 and 1.184.
Shuffled traffic still dispatched 2,048 jobs for 2,048 blocks, with zero
cache hits. A contiguous-window optimization cannot solve that workload.

### Single receiver with a binding limit

The first ten interleaved rounds used 24 MiB, a 32-request window, 16 MiB/s
demand and a global limit of 4 MiB/s. CPU here spans first to last payload.
It cannot be compared directly with the session clock above.

| Build or mode | CPU s/GiB | MiB/s | Peak PSS MiB | Prepared jobs |
|---|---:|---:|---:|---:|
| Starting TorrentNG | 17.88 | 4.07 | 23.13 | 1,319 |
| Queue only | 16.26 | 4.07 | 23.84 | 1,354.5 |
| Queue with explicit fair turns | 10.18 | 4.07 | 20.38 | 192 |
| Same with speculative NOWAIT reads | 10.92 | 4.06 | 20.46 | 163 |
| Stock rTorrent | 2.75 | 3.99 | 11.05 | — |

A fully funded eight-block group creates 192 jobs for 1,536 blocks.
Speculative file reads removed more jobs but did not reduce the median CPU
cost. Paired CPU for explicit turns relative to the start varied from 0.31
to 4.92 times. The new default keeps single receivers on ordinary admission.
The explicit policy remains available for further tests.

File-backed PSS for fair turns versus rTorrent was 14.49 versus 8.20 MiB.
Anonymous memory was 5.91 versus 2.85 MiB. The components are independently
sampled peaks. File-backed pages include libraries and mapped data as well
as executable code. Blaming the entire PSS difference on heap buffers
would miss most of the observed gap.

Four follow-up rounds on the revised binary measured 15.97 CPU s/GiB
for the default, 10.93 with explicit fair turns, 9.88 with fair turns and
inline reuse, and 2.06 for stock rTorrent. Median PSS was 23.50, 20.19,
20.15 and 11.19 MiB respectively. Explicit turns beat ordinary admission
on CPU in all four pairs. Reuse reduced median jobs from 192 to 125, but
beat explicit turns alone on CPU in two pairs. These runs and the earlier
single-receiver variability justify keeping the two controls independent.

## Returning peers, limits and cancellation

For two receivers under an 8 MiB/s cap, both connected and were unchoked
before the start. The second made no requests for 750 ms. Unlike a late
connection it already had a place in the rate tree. The original code gave
it credit for the entire idle period in the fairness calculation. An initial
diagnostic reproduced a roughly one-second p99 for the active peer on all
three TorrentNG configurations. The fix bounds the returning sender's
advantage without moving a queued request or a refundable grant.

Three rounds per configuration used 12 MiB per receiver. The last two
columns count the 16 KiB blocks delivered in the first three complete
250 ms intervals after the second receiver started requesting. Each
column is a separate median.

| Mode | Active peer p99 ms | Returning peer p99 ms | Active blocks | Returning blocks |
|---|---:|---:|---:|---:|
| Starting default | 1,075 | 273 | 14 | 371 |
| Previous explicit turns | 1,077 | 277 | 0 | 384 |
| Revised with automatic turns off | 267 | 270 | 190 | 194 |
| Revised default | 268 | 260 | 184 | 192 |

The active peer's individual p99s on the revised default were 424, 256 and
268 ms. The gain with automatic turns disabled isolates the return-from-idle
fix from grouping. Confidence is high in the mechanism and moderate in the
size of the latency reduction beyond this trace.

Two-peer transfers changed the cap at 250 ms and restored it at 875 ms.
Global updates enabled speed-limit mode. Torrent-specific runs started
without a global ceiling. Only complete 250 ms intervals outside the API
update were counted. The middle phase had one usable interval in each
run, so these are activation checks, not sustained bandwidth tests.
The first quarter includes initial burst credit.

| Cap MiB/s | Scope | Middle phase MiB/s | After restoration MiB/s |
|---|---|---:|---:|
| 4 → 16 → 4 | Global | 16.00 | 3.99 |
| 16 → 4 → 16 | Global | 4.06 | 15.90 |
| 4 → 16 → 4 | Torrent | 16.25 | 4.02 |
| 16 → 4 → 16 | Torrent | 4.00 | 16.00 |

Four receivers at 16 MiB/s injected 160 extra request/cancel pairs for a
future block. No late replies to those cancellations were observed before
completion. Every copy verified. A separate four-receiver check at 8 MiB/s
also verified with no gaps in 11 complete shared intervals. These two
checks used different payload sizes and do not enter the matched results.

### How to reproduce the idle case

Run the following with each binary in a fresh process. Remove
`--request-lag-ms 750` and use `--peers 4 --limit 16 --mib 16` for the
main simultaneous test. Add `--rtorrent` for the competing client.
Use `--unpaced` and `--resident` on separate runs of the revised daemon.

```sh
taskset -c 5-8 python3 scripts/native_seed_trace.py "$daemon" "$scratch" \
  --client-cpus 1-4 --thread-costs --mode live --ready-together \
  --peers 2 --mib 12 --limit 8 --request-lag-ms 750 --label final
```

## Eight receivers and upload slots

The first eight-peer attempt timed out before transfer. The synchronized
harness waited for all eight peers to be unchoked before sending any
requests. TorrentNG offered four regular slots and one optimistic slot.
Nobody could finish to make room for the next connection. No timing from
this failed setup is used below.

I reran with one receiver ready and the others joining during the live
session. Each could start and finish as soon as it was unchoked. Join time
includes connection setup, peer availability and waiting to be unchoked.
Latency after issuing a request excludes that wait. Each receiver requested
6 MiB at an aggregate cap of 16 MiB/s. Three rotated rounds per client
produced these medians.

| Client | CPU s/GiB | MiB/s | Last peer ready ms | Worst peer p99 ms |
|---|---:|---:|---:|---:|
| Starting TorrentNG | 14.76 | 16.49 | 1,815 | 541 |
| Revised default | 7.31 | 16.52 | 1,857 | 383 |
| Stock rTorrent | 1.68 | 11.89 | 7 | 1,973 |

This led to a separate slot experiment. With `TNG_UPLOAD_SEED_SLOTS=auto`,
a completed torrent can have up to seven regular slots plus one optimistic
slot. The capacity calculation allows one 128 KiB group per 62.5 ms per slot
and uses the lower of the global and torrent limits. It requires the same
automatic pacing policy and an eligible global rate. Another torrent with
registered peers, downloading or disabling the experiment restores the
ordinary slot policy at the next selection. The existing byte, queue and
memory limits still apply. No setting changes the ordinary optimistic
rotation interval.

### Results with the expanded slot policy

I compared the two policies on the same executable, first with the same
6 MiB per receiver, then with 12 MiB per receiver at twice the aggregate
cap. The second series also includes stock rTorrent. The harness used a
live join for both series. This keeps the connection and slot wait visible.

| Cap MiB/s | Mode | Rounds | CPU s/GiB | MiB/s | Last peer ready ms | Worst peer p99 ms |
|---:|---|---:|---:|---:|---:|---:|
| 16 | Regular | 6 | 6.31 | 16.52 | 1,886.3 | 343 |
| 16 | Expanded | 6 | 7.79 | 16.50 | 23.9 | 562 |
| 32 | Regular | 3 | 3.49 | 33.01 | 1,792.4 | 171 |
| 32 | Expanded | 3 | 4.20 | 33.02 | 16.5 | 302 |
| 32 | Stock rTorrent | 3 | 2.41 | 23.72 | 8.1 | 1,914 |

At 16 MiB/s the expanded policy brought the last peer into service earlier
in all six pairs. Its median paired join-time ratio was 0.0125. Eight peers
then shared the same bandwidth. The median paired p99 ratio rose to 1.590
and throughput barely changed. CPU increased in five of six pairs, by a
median 22.5% across all six. Confidence is high in this admission benefit
on a small capped swarm and moderate in the size of the CPU tradeoff.
All three pairs at 32 MiB/s showed the same direction for join time and
p99. The median paired CPU increase was 15.3%, with a decrease in one
of the three rounds. The regular policy remains the default.

Three additional checks with expanded slots verified every copy. Eight
receivers could now complete the synchronized test at 16 MiB/s. A separate
eight-receiver session at that limit injected 168 cancellations with no
late replies observed before completion. Four synchronized receivers also
completed at 8 MiB/s. These checks are separate from the paired estimates.

## When the upload cap is practically out of the way

Ten interleaved rounds used one receiver, 128 MiB, a 64-request window,
1,024 MiB/s offered demand and a 1,024 MiB/s cap. This has a configured
limit and does not represent the unlimited code path.

| Client or mode | Payload CPU s/GiB | MiB/s | Peak PSS MiB | Prepared jobs |
|---|---:|---:|---:|---:|
| Starting default | 3.09 | 240.3 | 20.29 | 1,160 |
| Revised default | 2.63 | 210.4 | 20.81 | 1,159 |
| Revised with inline reuse | 2.52 | 225.0 | 20.29 | 841.5 |
| Ordered code | 2.12 | 319.0 | 18.88 | 1,083 |
| Ordered code with inline reuse | 2.51 | 238.1 | 19.94 | 1,012.5 |
| Stock rTorrent | 1.41 | 258.9 | 10.84 | — |

**There is a throughput risk here.** Compared with starting TorrentNG,
default CPU fell in seven of ten rounds, but the paired throughput ratio
was 0.877 and PSS was 1.024. Throughput ratios ranged from 0.442 to 1.582.
The earlier queue comparison also showed lower median throughput. Fewer
worker switches have not established a speed win on a fast link. Against
stock rTorrent, the revised default lost every CPU and PSS pair.

Directly reusing existing slices avoided a median 238.5 worker jobs per run,
measured as the within-run difference between storage read operations and
prepared jobs. This build had no other inline read policy enabled. Versus
the same binary on its standard path the paired CPU ratio was 0.874, with
a range of 0.635 to 3.553. It needs additional evidence before general use.

The ordered build posted the fastest individual client median. Against
stock rTorrent the paired speed ratio was only 1.043, with five wins and
five losses. It used more CPU in nine pairs and more PSS in all ten.
Combining both experiments did not yield a consistent benefit.

## What occupies memory

The placement experiment linked identical Rust objects twice, once in
the ordinary order and once with a filtered historical symbol order.
Neither build used compiler PGO. Of 6,020 candidate names from the earlier
planner, 5,453 exactly matched defined text symbols. LLD warned that it
could not order three shared symbols. Repeating the filtering on the
ordinary ELF with the new [paired linker](../../scripts/seed_layout_pair.py)
reproduced the exact selected order. It cannot certify an order trained
on a different revision for release use.

Three fresh sessions per mode used four receivers, 8 MiB each at a shared
16 MiB/s limit. Columns are median MiB of PSS. The last three columns
come from per-mapping smaps after transfer. They omit heap and other
mappings. The main code measurement alone misses rTorrent's dynamic
libtorrent. The library column includes all shared libraries.

| Client | Startup | Ready to upload | After transfer | Main code | Main non-code | Libraries |
|---|---:|---:|---:|---:|---:|---:|
| Revised default | 16.52 | 20.08 | 20.16 | 11.98 | 2.95 | 0.11 |
| Revised with inline reuse | 16.32 | 20.01 | 20.14 | 11.82 | 3.02 | 0.11 |
| Ordered code | 14.56 | 18.02 | 18.41 | 10.17 | 2.88 | 0.11 |
| Stock rTorrent | 9.23 | 9.85 | 10.21 | 1.44 | 0.40 | 6.79 |

Most of TorrentNG's active footprint was already resident at seed readiness.
The layout change reduced present executable pages from 3,066 to 2,603 after
transfer, about 1.81 MiB of 4 KiB pages. Anonymous memory changed from 5.93
to 5.89 MiB. Stock rTorrent recorded 2.89 MiB anonymous. Its mapped fixture
contributed zero PSS at the final snapshots. That says nothing about how
many pages it touched while transmitting or how much page cache the kernel
retained for either client.

At startup the largest group of symbols on TorrentNG's present code pages
was `rt_engine`. A median 2,412 KiB of these symbols overlapped present
pages in the normal binary versus 1,673 KiB with ordering. The
[page attribution](../../certification/reports/seed-turns-20261215/code-pages.csv)
uses the first crate name in a demangled symbol and retains the largest
twelve groups per phase. Pages can contain cold neighbors. The counts describe placement
without measuring execution frequency. The prior [PGO plus layout experiment](seed-rate-architecture-20261215.md#layout-and-memory) used a
different source. Its larger gain must be remeasured on a common revision.

## Engineering conclusions

1. **Keep the capped multi-peer default. High confidence in the local
   benefit.** The matched controls tie most of the improvement to funding
   work in groups. The budget is rechecked at reservation. Opening up
   unrestricted credit would also allow a single sender to consume a
   refill before the other peers could make progress.
2. **Target the runtime work next. Moderate confidence.** In the final
   four-receiver test, median CPU on TorrentNG runtime workers alone was
   357 ms per session. Disk workers used 107 ms. The entire stock rTorrent
   process used 116 ms. Eliminating all measured disk worker CPU while
   leaving runtime costs unchanged would still miss parity. Measure the
   cost of entering and settling the per-peer request queue as a group,
   retaining a validated piece window in the connection and draining on
   socket readiness. Preserve rejection and cancellation for every block,
   partial-write accounting, revalidation and explicit memory admission.
   Avoid another timer-only or disk-only rewrite.
3. **Concentrate memory work before the first request. High confidence
   in the phase, moderate in the remedy.** Repeat the same-object layout
   control with a fresh profile on the intended release. Separate startup
   from verification, then measure memory left behind by verification
   buffers on large libraries. A mapping or pooled frame is only a win if
   CPU, memory and delivery hold up together.
4. **Resolve the fast-link risk before broad deployment.** Repeat the
   queue comparison with a warm and cold filesystem, randomized requests,
   at least two independently loaded torrents and a sustained physical
   link. Include memory outside process PSS. Retain the old binary for
   that comparison. Disabling automatic pacing leaves the new worker
   queue and idle-peer fix active, so it cannot substitute for the baseline.

## Reproducing the comparisons

- The common source is [7d52fe7](https://github.com/snapetech-org/TorrentNG/tree/7d52fe707f8d7857bf0c0f16cb0fcc83292b1cb9).
  Each build used Rust 1.100.0, the locked dependencies and the default
  release profile on Linux x86-64. The starting binary already includes the
  [previous upload and download changes](seed-rate-architecture-20261215.md).
  The first candidate used the engine rate tree, network budget and portable
  backend from `ae34606`. The final build also took the storage scheduler,
  open helpers and Linux read policy. Its engine and storage files correspond
  to `d438a9b5` with the scheduler's playback maintenance code held at the
  preceding `ae34606` revision. That scheduler includes the dormant playback
  controls from `4c6cd34`. No playback was active. Concurrent UI, VPN and
  maintenance work was excluded from these release timings. These controlled
  builds isolate the transfer changes from other work on main.
- Stock rTorrent and libtorrent were built with GCC 14, optimization level
  2, debug information off and assertions disabled. All processes ran one
  client at a time on the same shared virtual host. Client CPUs were 1–4,
  receiver and harness CPUs 5–8. Each session used private loopback TCP,
  prebuilt data, a completed recheck and SHA-256 verification at each
  receiver. The fixture uses 1 MiB pieces and 16 KiB requests. The tests do
  not measure a real WAN, encrypted sessions, a cold disk, mixed torrents
  or whole-machine memory. The two clients also expose different management
  services. Absolute CPU rates varied on this host.
- The live trace starts the process CPU clock after all peers have connected
  and been unchoked. Receivers issue groups of eight requests up to a
  64-block window. Session CPU includes waiting and the final receiver
  hash checks before stopping the client clock. Hashing by the receiver
  runs outside the measured process. Initial token credit and partial
  intervals can put short-run payload rate slightly above the limit.
  Throughput is total verified payload divided by the last peer's finish
  time relative to the common start. Worst p99 means the highest peer's
  99th percentile request-to-block latency, summarized across sessions.
  A gap is a complete 250 ms interval before the first finish in which
  at least one peer got no blocks. It can include all peers being idle.
- The payload sweep uses first and last payload clocks. It samples
  proportional set size (PSS) from Linux smaps_rollup at 125 ms intervals.
  Short peaks can escape sampling. Storage jobs count prepared slot
  allocations plus reuses. Thread numbers include only stable task
  identities and carry a residual against the process clock in the CSV.
  Per-round ratios pair the same workload and round before taking a median.
  All ranges in the discussion are observed ranges. No assumption of
  independent machines or independent rounds is required to describe them.

### Checks

The integrated Rust build passed 808 engine, 381 storage, 137 native API and
20 peer-manager library tests. The six Python suites passed 88 tests.
Clippy with warnings denied passed for the three changed Rust libraries.
Workspace formatting passed. The integrated tests used the nine-file slot
change on top of `6d53bf79`. The intervening work before publication at
[`58bef2a3`](https://github.com/snapetech-org/TorrentNG/commit/58bef2a3eee5045f4378596be3191597555e9966)
did not change those three libraries. This was targeted Linux validation.

For the separate slot experiment the controlled source retained the same
six earlier file changes and applied just the five Rust file changes from
`58bef2a3`. Both the regular and expanded controls ran this new binary.
The eight-peer joining test runs without the all-unchoked barrier.

```sh
taskset -c 5-8 python3 scripts/native_seed_trace.py "$daemon" "$scratch" \
  --client-cpus 1-4 --thread-costs --mode live --peers 8 --mib 6 \
  --limit 16 --label expanded --seed-slots
```

Remove `--seed-slots` and change the label to `regular` for the same-binary
control. For the second workload set `--limit 32 --mib 12`. The
[join measurements](../../certification/reports/seed-turns-20261215/joins.csv)
identify the initial, expanded and faster-cap series separately.

### Data and controls

Across all series, 351 completed sessions delivered 969 verified
receiver copies totaling 23.3047 GiB. This includes diagnostic builds
and changes of settings during a transfer. The individual comparisons
use only matched sessions with the stated controls.

- [Executable, library and source identities](../../certification/reports/seed-turns-20261215/binaries.json)
  record the common commit and replacement Git blobs for both controlled
  builds. The two modified rTorrent variants appear only in the `tick`
  experiment. All competitive results use the unmodified stock library.
- [Live sessions](../../certification/reports/seed-turns-20261215/live.csv)
  include `live` for the first eight rounds, `confirm` for the ten final
  rounds, and `tick` for the timer intervention. Run
  `python3 scripts/seed_trace_report.py confirm.jsonl --clients old final off resident rt --repeats 10 --candidate final`
  on the raw final traces. Each group contains each label exactly once.
- [Payload sessions](../../certification/reports/seed-turns-20261215/payload.csv)
  use cases from the [rate corpus](../../certification/benchmarks/seed-rate-corpus.json).
  `base` is the starting binary. `queue` in payload results and `candidate`
  in the first live series denote the first candidate with ordinary admission.
  `fair` selects explicit pacing on the corresponding build. `warm` adds
  speculative NOWAIT, `reuse` adds inline retained-byte reuse to explicit
  pacing, `layout` selects ordered code and `packed` adds retained-byte reuse
  to that build. `confirm-fast` uses the new binaries for case 1, `lone`
  uses case 4. No series are pooled.
- [Limit changes, delayed demand and cancellation](../../certification/reports/seed-turns-20261215/changes.csv)
  separate the early diagnostics from the final `activation` and `reentry`
  runs. `previous` uses the first candidate with explicit turns.
  `previous_off` uses ordinary admission. `old` and `base` are the same
  starting build. The `rates` rows cover two earlier cancellation checks.
  Columns with slashes list successive phases.
- [Memory by phase](../../certification/reports/seed-turns-20261215/pages.csv)
  includes the main executable's present code pages, PSS, file-backed PSS,
  anonymous memory and RSS. Empty CSV fields mean unavailable.
  [Build and probe instructions](../seed-efficiency-pipeline.md) include the
  paired layout tool and isolated policy flags.
