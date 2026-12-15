# Cold reads, capped uploads and memory use while seeding

December 15, 2026 · Linux x86-64 · TCP over loopback · private generated fixtures

**TorrentNG used less CPU on large warm files and served capped
peers with much lower tail latency. Stock rTorrent still led on
cold throughput and capped CPU cost.** The optimized Linux build
saved 29.1% CPU in the median warm 512 MiB pair and won eight of ten.
Throughput split five to five. With four independent paced torrents,
it held the same aggregate rate on 36.0% less CPU in four exploratory
pairs. Memory remains higher.

The initial CPU savings from descriptor feedback on cold files and
selective notification under a cap both disappeared on fresh data.
The smaller middleware stacks are in the ordinary daemon. The file
read, upload wake and link layout experiments remain opt-in.

Confidence is high in the measured outcomes, moderate in the
large-file CPU saving on this host and low in extrapolating the
absolute rates to another disk or a public swarm. All reported cold
and large repeat CPU intervals include equality. The original capped
repeat excluded equality for both CPU and latency. In the new capped
repeat only the latency interval excludes equality.

| Independent repeat | CPU s/GiB | Throughput | Peak PSS | p99 |
| --- | ---: | ---: | ---: | ---: |
| Cold 96 MiB | -5.5% (7/12) | -15.0% (5/12) | +6.9% (0/12) | -52.9% (10/12) |
| Cold 96 MiB with feedback | +1.4% (6/15) | -28.0% (2/15) | +6.8% (0/15) | -47.7% (13/15) |
| Warm 512 MiB | -29.1% (8/10) | +12.8% (5/10) | +7.5% (0/10) | +7.1% (5/10) |
| Four peers at 16 MiB/s | +59.4% (0/10) | +3.7% (9/10) | +3.9% (1/10) | -92.5% (10/10) |
| Four peers with selective wake | +35.6% (2/9) | +4.0% (8/9) | +2.6% (1/9) | -92.8% (9/9) |

Cells show the median of the matched TorrentNG/rTorrent ratios as
a percentage change and the count of TorrentNG wins. Lower is better
except for throughput. The uncapped repeats use one arena, groups of
eight and an extent hint on the first miss. The second cold repeat
uses the new executable with descriptor feedback. The capped repeats
use one arena and hybrid reads with the automatic group size and no
prefetch. Only the last uses selective upload notifications. Each repeat uses
fresh content and request sequences.

This follows the [worker and file-cache comparison](seed-handoff-20261215.md).
Across 320 transfer sessions the receivers verified 651 copies totaling
42.39 GiB by SHA-256. Another 50 sessions measured startup and removal
without a peer transfer. A cold file means its pages were evicted from
this guest's cache. Device firmware, host caches and a physical NAS
may behave differently.

## Why compare the first four MiB?

In the [stock libtorrent source](seed-turns-20261215.md) used for these runs,
`PeerConnectionBase::load_up_chunk` reuses the current piece or obtains
a mapped chunk. Explicit preloading is conditional and
`MemoryManager::m_preload_type` initializes to zero. The file mapping
can still cause kernel read-ahead. Counting only the reads from the
first delivered block to the last missed 8 MiB for rTorrent in the
initial cold comparison. We added clocks starting just before the peer
handshake and sampled the sender's read bytes again after 4 MiB arrived.

Each cold test below served the same 96 MiB file in random 16 KiB blocks
with 64 requests in flight. All clients began with zero of 24,576 pages
resident. Each completed transfer read 96 MiB in the median run. The
checkpoint captures how much was read early, including outstanding work.

| Cold, five rounds | CPU s/GiB | MiB/s | p99 ms | Read at 4 MiB (MiB) | Device reads |
| --- | ---: | ---: | ---: | ---: | ---: |
| Always hint | 3.27 | 143.30 | 19.51 | 4.12 | 6,144 |
| Exact miss | 3.64 | 155.71 | 23.69 | 4.14 | 4,707 |
| 128 KiB cluster | 2.32 | 222.74 | 17.33 | 27.91 | 1,979 |
| First-miss extent | 2.03 | 300.16 | 12.71 | 35.28 | 867 |
| rTorrent | 2.30 | 273.88 | 30.31 | 95.64 | 275 |

The typical device read size grew from 20.9 KiB for exact
hints to 113.4 KiB for the first-miss extent. The estimated mean requests
in flight fell from 4.24 to 1.14. The stock client averaged 357.5 KiB
per device read in its median run. This is consistent with bigger reads
reducing per-request overhead. These device-wide counters cannot isolate
the filesystem or the drive as the sole cause.

The group counters show how often each path ran. With
exact hints, the median run saw 316 wholly cold groups and 201 mixed
groups. With extents it saw 11 wholly cold groups and 83 mixed groups.
The median counts were 691 complete worker hits, 397 hints and
5,056 blocks served inline. Individual medians need not
sum to the block count.

Compared with stock rTorrent, extents saved 11.3% CPU in the median
matched pair but lost 4.6% throughput and used 6.9% more peak PSS.
They won just two of five throughput pairs. The medians of the absolute
rates give a different impression. We use matched ratios for comparisons.
The p99 was better in all five pairs. These are exploratory screens.

## How the new reads work

A Linux worker acquires its own file lease, then attempts cache-only
reads into the final frame. It keeps complete blocks and submits
`POSIX_FADV_WILLNEED` only on EAGAIN. It fills every hole by exact read
and revalidates the file before returning the frame. A short result
cannot complete a block. An inline probe and a fresh worker lease never
share partially read data.

All four experimental policies in the cold screen use the same ordered
link, one arena, verification chunks, hybrid NOWAIT and up to eight
scattered reads. They vary only in the advice they issue. The exact
policy respects the requested block boundaries. The cluster policy
can hint 128 KiB around each missed aligned block. The extent policy
can hint up to 1 MiB for the first miss, with exact hints thereafter.
The maximum advised length is less than nine times the group's size.
Use exact hints or leave prefetch disabled for uncertain spatial locality.
One peer retrieving just the beginning of a random sequence can leave
many pages unused. No speculative bytes go on the wire.

## Returning a warm descriptor to the inline path

The original 12-round cold repeat produced 226.48 MiB/s on TorrentNG and 225.74
MiB/s on rTorrent when taking each client's median separately. The
median of the 12 within-round ratios instead gave TorrentNG a 15.0%
deficit. It won only five throughput pairs. TorrentNG delivered the first
block earlier in 11 of 12 pairs. The 4 MiB checkpoint recorded 35.4 MiB
read on TorrentNG and 96.0 MiB on rTorrent in the median run.

One cold repeat had just 32 inline hits and 5,653 complete worker
cache hits. The earlier policy could keep a descriptor on workers
for up to 2,048 scatter groups. A 96 MiB file at eight blocks per group
can finish in only 768 groups. The new feedback mode lets four fast
all-hit worker groups on that exact descriptor earn at most 16 inline
retries during a cooldown. Slow or incomplete observations cancel
the burst. The mount's backoff still applies to other files.

| Cold retry, nine rounds | CPU s/GiB | MiB/s | Peak PSS MiB | p99 ms |
| --- | ---: | ---: | ---: | ---: |
| First-miss extent | 3.45 | 191.39 | 10.12 | 17.91 |
| Extent with feedback | 2.85 | 249.62 | 10.12 | 18.31 |
| rTorrent | 2.80 | 280.09 | 9.41 | 32.54 |

| Warm control, three rounds | CPU s/GiB | MiB/s | Peak PSS MiB | p99 ms |
| --- | ---: | ---: | ---: | ---: |
| First-miss extent | 1.60 | 335.65 | 10.07 | 6.15 |
| Extent with feedback | 1.46 | 345.99 | 10.14 | 9.04 |
| rTorrent | 1.74 | 474.92 | 9.51 | 5.38 |

Versus identical settings with feedback off, feedback used 17.5% less CPU
and delivered 5.9% more per second in the median matched cold pair.
It won seven of nine comparisons on each measure. Median inline hits
rose from 4,952 to 5,144. Complete worker hits fell from 764 to 585.
The worst inline count went from zero to 4,412 for these nine rounds.
A retry still requires a complete read and a fresh identity check.

Against rTorrent the matched changes were 8.0% less CPU, 3.7% more
throughput and 7.2% higher peak PSS. The CPU and throughput intervals
span parity. The first three rTorrent samples ranged from 77 to
116 MiB/s and the other six from 263 to 367 MiB/s. Those early
observations strongly influence the comparison. We retained them
and repeated all three arms with a fresh fixture.

With warm data both TorrentNG settings issued zero hints and served a
median 6,144 blocks inline. Both lost all three throughput pairs to
rTorrent. The feedback arm used 29.3% more CPU than the extent arm
in the median matched pair despite its lower individual median. This
short control offers little evidence about the retry logic.

| Fresh cold repeat, 15 rounds | CPU s/GiB | MiB/s | Peak PSS MiB | p99 ms |
| --- | ---: | ---: | ---: | ---: |
| First-miss extent | 2.37 | 234.24 | 10.07 | 17.18 |
| Extent with feedback | 2.58 | 239.61 | 10.11 | 15.15 |
| rTorrent | 2.25 | 291.53 | 9.48 | 32.16 |

**The initial CPU and throughput gains did not repeat.** Feedback
shifted some work back to inline reads. Median inline hits rose from
4,952 to 5,088 and complete worker hits fell from 763 to 637. This
time it used 7.6% more CPU and delivered 7.0% less throughput in the
median matched pair with feedback off. It won only seven of fifteen
on each measure. Both intervals span parity. Leave this switch off
outside experiments.

Against rTorrent, feedback spent 1.4% more CPU per GiB, delivered
28.0% less throughput and used 6.8% more peak PSS in the median pair.
Only two throughput pairs favored TorrentNG. Including pre-payload
work reduced that speed deficit to 27.0%. The first response and p99
favored TorrentNG in thirteen pairs each. With feedback off the extent
arm won fourteen p99 pairs. The median device counts were 898 reads
without feedback, 912 with feedback and 275 for rTorrent. Both
TorrentNG settings had read about 35 MiB at the checkpoint, against
96 MiB for rTorrent. Merely moving cache hits to inline reads leaves
the size and timing of the underlying reads largely unchanged.

## Warm reads, sequential transfers and limits

The packed control has two glibc arenas and verification chunks. The
inline and hybrid arms change only the read policy relative to that
control. The warm 96 MiB test uses the same four treatments, fixture
and per-round request sequences as the cold screen.

| 96 MiB random, five rounds | CPU s/GiB | MiB/s | Peak PSS MiB | p99 ms |
| --- | ---: | ---: | ---: | ---: |
| Always hint | 1.76 | 321.07 | 9.99 | 6.20 |
| Exact miss | 1.15 | 320.41 | 10.02 | 6.38 |
| 128 KiB cluster | 2.00 | 263.77 | 10.02 | 14.03 |
| First-miss extent | 1.68 | 226.44 | 10.00 | 38.26 |
| rTorrent | 1.72 | 465.79 | 9.49 | 9.09 |

| 512 MiB random, four rounds | CPU s/GiB | MiB/s | Peak PSS MiB | p99 ms |
| --- | ---: | ---: | ---: | ---: |
| No inline probe | 3.05 | 256.69 | 10.58 | 23.05 |
| Scatter only | 1.58 | 255.22 | 10.51 | 18.43 |
| Two arenas, hybrid | 1.51 | 257.46 | 10.54 | 14.60 |
| rTorrent | 2.74 | 229.05 | 9.54 | 18.13 |

| 128 MiB sequential, four rounds | CPU s/GiB | MiB/s | Peak PSS MiB | p99 ms |
| --- | ---: | ---: | ---: | ---: |
| No inline probe | 2.17 | 314.72 | 13.70 | 10.81 |
| Scatter only | 1.90 | 337.49 | 13.97 | 9.92 |
| Two arenas, hybrid | 1.50 | 398.82 | 10.50 | 6.62 |
| rTorrent | 1.20 | 315.09 | 10.15 | 10.85 |

In the warm 96 MiB comparison, the three miss-triggered variants issued
zero hints. The large rate spread among them shows how noisy the short
runs can be. rTorrent won all five throughput pairs against each of the
four TorrentNG settings. Avoid choosing among the three policies using
those warm rates alone.

On the 512 MiB file, adding hybrid reads to the same packed build saved
41.0% CPU in the median pair. It beat rTorrent in all four CPU pairs
by a median 44.0% but won only two throughput pairs. Against rTorrent
the median peak PSS gap was 9.8%. In sequential transfers hybrid reads
beat the packed control on throughput in every pair, reduced median
peak memory by 22.7% in matched pairs, and still spent 17.1% more CPU
than rTorrent. Never use a sequential probe and a scatter-only probe
as if they were the same configuration. Hybrid mode has independent
backoff for each pattern.

| Four peers, four rounds | CPU s/GiB | MiB/s | Peak PSS MiB | p99 ms |
| --- | ---: | ---: | ---: | ---: |
| No inline probe | 5.40 | 16.41 | 10.82 | 148.90 |
| Two arenas, hybrid | 5.04 | 16.42 | 10.75 | 154.51 |
| One arena, hybrid | 4.05 | 16.40 | 10.42 | 138.99 |
| rTorrent | 4.02 | 15.66 | 10.43 | 1,779.11 |

Four receivers each requested a 16 MiB file with a shared 16 MiB/s
upload limit. The one-arena arm used hybrid reads and the scheduler's
normal group size. Its close median peak PSS prompted a repeat.
There was a large CPU outlier in the two-arena hybrid arm in round
two (32.21 CPU s/GiB). That observation stays in the series. These
short transfers include startup bursts. The p99 is the slowest peer's
request p99. A fast upload can exceed the nominal rate over a short
payload-only interval.

In the independent ten-round capped repeat, the absolute medians
were 144 ms for TorrentNG and 1,905 ms for rTorrent. Including the
time between connection setup and the first payload changed the
median paired throughput lead from 3.7% to 28.9%. The CPU gap
remained at 59.8% over that longer interval. This is a timing
effect on short transfers. It does not establish better sustained
rate control.

## Can we avoid waking other peers?

The [earlier grant experiment](seed-windows-20261215.md#one-wakeup-per-turn)
tested selective notification in a different binary. The rate tree
already assigns a refill deadline to the first eligible turn. Other
peers can sleep until the service order changes. A broadcast can wake
all those waiters even when only one can proceed.

We retested the shared 16 MiB/s cap with four receivers on the same
removal-trained executable. All TorrentNG arms used one arena, anonymous
verification chunks and hybrid reads. We crossed the wake policy with
the scattered read group size. The scheduler still chooses the funded
upload size in all four cases. rTorrent used the same stock build.

| Shared cap, five rounds | CPU s/GiB | MiB/s | Peak PSS MiB | p99 ms |
| --- | ---: | ---: | ---: | ---: |
| Broadcast, automatic groups | 3.79 | 16.42 | 10.45 | 133.00 |
| Selective, automatic groups | 3.55 | 16.41 | 10.39 | 134.64 |
| Broadcast, eight blocks | 3.31 | 16.41 | 10.41 | 139.99 |
| Selective, eight blocks | 3.86 | 16.41 | 10.49 | 149.79 |
| rTorrent | 3.18 | 15.63 | 10.29 | 1,916.87 |

With automatic groups, selective notification saved 9.4% CPU in the
median paired comparison with broadcast. It won three of five. The
Tokio thread group recorded a median 64,032 voluntary switches per
GiB against 67,648 for broadcast. With groups fixed at eight,
selective notification cost 3.3% more CPU and raised p99 by 7.3%.
These switches count kernel scheduling events. They do not count
rate scheduler notifications.

Automatic groups with selective notification came within 2.5% of
rTorrent's CPU and 0.4% of its peak PSS in the median matched pair.
They won only one of five on each measure. One rTorrent transfer
averaged 20.44 MiB/s against a nominal 16 MiB/s cap. We kept that
sample. The combination merited a fresh three-client comparison
against the matching broadcast control and stock rTorrent.

| Fresh shared cap, nine rounds | CPU s/GiB | MiB/s | Peak PSS MiB | p99 ms |
| --- | ---: | ---: | ---: | ---: |
| Broadcast, automatic groups | 3.50 | 16.41 | 10.51 | 137.04 |
| Selective, automatic groups | 3.26 | 16.42 | 10.49 | 137.17 |
| rTorrent | 2.64 | 15.78 | 10.20 | 1,911.80 |

**The selective CPU saving did not repeat.** Against broadcast,
selective wakes cost 0.1% more CPU in the median pair and won
four of nine comparisons. The p99 rose 2.2%. The runtime thread
group recorded 67,120 voluntary switches per GiB with selective
wakeups and 69,376 with broadcast. The switches are still over
twice the 32,480 for rTorrent's main thread. Wake only one task
as an experiment, and keep broadcast as the default.

Compared with rTorrent, selective notification used 35.6% more
CPU and 2.6% more peak PSS. Broadcast used 22.6% more CPU and 3.1%
more peak PSS. Both reduced the slowest peer's p99 in every pair,
by 92.8% and 92.9% respectively in paired medians. These percentages
use separate matched ratios. The difference between them cannot
measure the effect of replacing broadcast. The direct same-binary
comparison above does that.

## Memory that survives removal

We measured 14 settings in three rounds using one 96 MiB fixture.
These are separate startup diagnostics using the pilot builds. We
measured control readiness, verified seeding, a fully warm file and an
empty client after removal. We required the data file and original
metainfo to survive. An early trial lost the shared tied metadata
when rTorrent erased the entry. The harness now supplies a private
metadata copy and waits for the exact hash. Both incomplete trials
are excluded. The restarted series completed all 42 lifecycles.

| Pilot setting | Startup PSS MiB | Warm PSS MiB | Empty PSS MiB | Warm anonymous MiB |
| --- | ---: | ---: | ---: | ---: |
| Earlier ordinary | 15.60 | 19.58 | 19.60 | 5.93 |
| Pilot ordinary | 15.43 | 19.56 | 19.63 | 5.73 |
| Previous ordered, two arenas and chunks | 9.06 | 10.06 | 12.02 | 3.55 |
| Pilot ordered alone | 9.03 | 12.07 | 14.09 | 5.79 |
| One arena | 8.65 | 10.33 | 12.27 | 4.12 |
| Two arenas | 8.80 | 11.57 | 13.63 | 5.21 |
| Chunks only | 9.01 | 10.05 | 12.00 | 3.75 |
| Two arenas and chunks | 8.75 | 9.81 | 11.75 | 3.49 |
| One arena and chunks | 8.70 | 9.73 | 11.82 | 3.25 |
| One arena, chunks and trim | 8.75 | 9.80 | 11.66 | 3.27 |
| Same, thread cache disabled | 8.62 | 9.60 | 11.47 | 3.20 |
| rTorrent | 8.57 | 9.11 | 9.11 | 2.87 |

Median startup anonymous memory fell from 3.30 to 3.16 MiB between
the ordinary pilot builds. They differ in how they group Tower
middleware and in storage code. A trained link accounted for most of the
reduction in resident size. Using one glibc arena with anonymous verification chunks
reached 9.73 MiB warm. A one-time trim reached 9.80 MiB. Disabling the
glibc thread cache reached 9.60 MiB in this diagnostic. We have no
transfer evidence to recommend disabling that cache.

An unexpected rise after the last torrent was removed came almost
entirely from executable pages. On the transfer build we ran four
balanced pairs with the exact same linker inputs and allocator controls.
One variant added one synthetic 32 MiB verification and removal profile
per instrumented partition. The measurement used a separate 96 MiB file.

| Training | Startup PSS MiB | Warm PSS MiB | Empty PSS MiB |
| --- | ---: | ---: | ---: |
| Transfer only | 8.75 | 9.75 | 11.72 |
| Transfer and removal | 8.75 | 9.80 | 9.98 |

Executable code after removal fell from 7.26 to 5.48 MiB, while anonymous
memory stayed near 3.36 MiB. This experiment isolates layout. The
initial comparisons use the transfer-only order. The later retry tests
use a fresh build with removal training. The integrated option checks
the retained payload by hash and rejects missing, extra or empty
training profiles.

## Four independent torrents

One receiver per file requested a distinct 32 MiB file at 8 MiB/s.
The active measurement takes each process's median PSS while all
four transfers overlap. The clocks for CPU and speed cover the first
payload through the last completion. The table shows medians across
four rounds.

| Setting | Active PSS MiB | Peak PSS MiB | CPU s/GiB | MiB/s | p99 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ordinary | 20.14 | 20.20 | 4.21 | 31.96 | 104.71 |
| One arena, chunks, trim and hybrid | 10.54 | 10.59 | 2.90 | 31.95 | 96.25 |
| Two arenas and chunks | 10.71 | 10.86 | 5.21 | 31.98 | 145.61 |
| rTorrent | 9.93 | 10.08 | 4.31 | 31.96 | 116.82 |

At the same offered pace, the one-arena arm saved 36.0% CPU against
rTorrent in the median pair and won all four CPU comparisons. It
used 5.5% more active PSS and 4.7% more peak PSS in the paired
comparison. Relative to the ordinary daemon it saved 47.7% of active
PSS. The one-arena arm combines layout, a verification buffer policy,
an allocator setting, a startup trim and hybrid reads. The result does
not establish that trimming helped.

## Control checks

In four stalled-receiver tests a healthy peer finished while the stalled
socket still had over 3.6 MiB queued. Both transfers verified. The five
additional live tests covered 192 cancellations, a late start, a delayed
requester and both global and per-torrent limits changing from 16 to 4 to
16 MiB/s. No late cancellation responses arrived. The low-rate plateaus
were 4.00 and 3.94 MiB/s. Initial bursts exceeded the nominal limit.
These pilot checks used eight-way scatter and exact miss hints. They
do not qualify the wider read-around modes for all storage devices.

## Decisions and remaining work

- Keep the smaller middleware stacks. The independent daemon tests
  exercise concurrency, auth, matched route names, long URIs and the
  fallback. The optional trim alone failed to earn a default.
- For high-volume warm seeding, test hybrid reads with the local
  layout against the identical executable with NOWAIT off. Keep
  verification chunks and arena count constant. Do the same on the
  target host before publishing a profile.
- For cold, full-file transfers, the extent policy cut the number of
  device requests relative to exact hints. It still issued over three
  times as many reads as rTorrent in the last repeat. Keep the advice
  optional. Test grouping adjacent misses across already admitted
  requests, preserving response order and without expanding the byte
  budget. Include sparse transfers and early disconnects on a dedicated
  device. Measure useful bytes per read as well as first response.
- Investigate paced grants separately. In the ten capped pairs
  TorrentNG's Tokio workers consumed a median 3.15 CPU s/GiB and disk
  workers 0.08. The runtime recorded 71,480 voluntary switches per GiB,
  against 41,512 in the rTorrent main-thread class. This points toward
  wake frequency. It cannot separate grant timers from socket handling.
  Measure funded grants per wake and unsuccessful retries per peer.
  Trace socket read readiness separately from credit waits. A previous
  [timer experiment](seed-turns-20261215.md#does-the-coarse-rtorrent-timer-explain-the-cpu-gap)
  reduced rTorrent stalls without removing its CPU advantage. Any new
  batching should preserve cancellation, rate changes and bounded
  request delays.

In the rTorrent source, `ThrottleInternal::receive_tick` distributes
credit based on elapsed time and rejects intervals below 90 ms.
TorrentNG's [rate tree](../../crates/rt-engine/src/transfer/rate.rs)
and [network budget](../../crates/rt-engine/src/network_budget.rs) use
grant deadlines and change signals. These code paths offer a plausible
explanation for some of the difference in wake rates. The sources and
the measurements do not isolate causality.

## Checks completed

The local suites passed 421 storage tests, 825 engine tests, 138 native API
tests, 115 qBittorrent API tests and 44 daemon tests. The daemon lists
one ignored child entry point exercised by its parent test. The API and
daemon suites ran on the pilot changes. Engine runs include hybrid mode with
exact hints and a final pass with descriptor feedback enabled. The
later storage changes have their own focused checks. All 130 probe
tests passed. Rust formatting and focused Clippy checks passed.
There is no release or public-swarm claim.


## Reproduction and evidence

We used Linux 6.18.64 x86-64, logical CPUs 1–4 for the measured process
and 5–8 for the driver. Transfers used ext4 on a virtual block device.
[Build identities and training inputs](../../certification/reports/seed-bridge-20261215/builds.json)
include the compiler, stock rTorrent 0.16.28, libtorrent and executable
hashes. The default Cargo release uses size optimization and ThinLTO.
For the initial transfer layout, use TorrentNG source `5db08b25`, LLD, BOLT 19 and
a loader with RELR support. Use a separate scratch directory for each
comparison. The layout helper retains the ordinary executable.

```sh
work=$(mktemp -d)
ln -s "$PWD/scripts/seed_layout_pair.py" "$work/cc"
CARGO_TARGET_DIR="$work/target" TNG_LAYOUT_PAIR="$work/pair" \
TNG_LAYOUT_TRAIN_PARTS=2 TNG_LAYOUT_CPUS=1-4 TNG_LAYOUT_RELR=1 \
TNG_LAYOUT_BOLT=llvm-bolt-19 TNG_LAYOUT_MERGE=merge-fdata-19 \
cargo rustc --release --locked -p torrentngd --bin torrentngd -- \
  -C linker="$work/cc"
```

The transfer-only order matched all 7,658 ranked functions. For the
additional removal profile use `e7ea19da` or later and add
`TNG_LAYOUT_TRAIN_DETACH=1` to a fresh link. The separate pilot startup
screen used the earlier cache-only path and its own profile. Instrumented
training executables never contributed to transfer scores.

The retry and selective wake comparisons used daemon source
`52229603` with removal training and the measurement scripts at
`9a88f2d4`. Use `--feedback-prefetch tng` in place of
`--extent-prefetch tng` for the retry arm. The two policies share the
same executable, with one arena, chunks, hybrid reads and a group size of
eight. For the selective wake comparison start with the capped repeat
settings. Add `--next-turn LABEL` for next and next8. Add
`--scatter LABEL=8` for eight and next8.

Use the [sweep instructions](../seed-efficiency-pipeline.md) with
`--client-cpus 1-4 --os-counters --device-counters --thread-costs
--request-timings --vary-requests`. Use `--read-checkpoint-mib 4` in
all 96 MiB series. The first-miss treatment adds `--one-arena tng
--verify-chunks tng --hybrid-nowait tng --scatter tng=8
--extent-prefetch tng` to the named ordered TorrentNG client.
Use the first three flags alone for the capped repeat. Each round
uses the fixture seed plus the zero-based round index for request order.

| Series | Corpus case | Fixture seed | Rounds | Clients in rotation |
| --- | ---: | ---: | ---: | --- |
| Cold and warm random | 11 and 13 | 853311 | 5 each | always, exact, cluster, extent, rt |
| Warm sequential | 15 | 853314 | 4 | packed, inline, hybrid, rt |
| Large warm random | 12 | 853315 | 4 | packed, inline, hybrid, rt |
| Capped | 14 | 853316 | 4 | packed, hybrid, single, rt |
| Cold repeat | 11 | 873300 | 12 | extent, rt |
| Large warm repeat | 12 | 873315 | 10 | extent, rt |
| Capped repeat | 14 | 873316 | 10 | single, rt |
| Retry, cold | 11 | 883311 | 9 | extent, feedback, rt |
| Retry, warm | 13 | 883311 | 3 | extent, feedback, rt |
| Selective wake | 14 | 883316 | 5 | single, next, eight, next8, rt |
| Retry repeat, cold | 11 | 893311 | 15 | extent, feedback, rt |
| Selective wake repeat | 14 | 893316 | 9 | single, next, rt |

The tables use medians of individual runs. Pairwise claims use the
median of ratios within rounds. All positions are balanced within
each transfer series. Each client processes identical content for a
given workload. Samples on one guest are correlated. Short runs,
topology, scheduler noise and the synthetic request mix limit how far
these measurements generalize. The four-peer sweep includes one
large CPU outlier and no observation was trimmed.

The standard clock starts with first payload and ends with last
payload. The full clock additionally includes handshake and startup of
peer service after connect. Both exclude daemon startup, file recheck
and final receiver hashing. Peak proportional set size (PSS) is sampled
at 125 ms intervals and at completion. The p99 is the maximum of each
receiver's request p99. The device count window includes receiver
verification. The counters can also include unrelated operations on
the volume. A zero resident page count is a guest observation.

[Raw clock and counter table](../../certification/reports/seed-bridge-20261215/sessions.csv)
and [thread costs](../../certification/reports/seed-bridge-20261215/threads.csv)
feed the [medians](../../certification/reports/seed-bridge-20261215/medians.csv)
and [paired ratios](../../certification/reports/seed-bridge-20261215/comparisons.csv).
The four primary comparisons use two-sided sign intervals for the
paired median, corrected within each comparison family. Blank limits
mean the sample was too small. Interpret the intervals conditionally
on independent rounds. The full-clock comparisons are descriptive.
The [run inventory](../../certification/reports/seed-bridge-20261215/runs.csv)
records receiver counts and hashes of complete raw series.
[Lifecycle](../../certification/reports/seed-bridge-20261215/footprint.csv),
[removal](../../certification/reports/seed-bridge-20261215/detach.csv),
[four-torrent](../../certification/reports/seed-bridge-20261215/multi.csv),
[stall](../../certification/reports/seed-bridge-20261215/stall.csv)
and [control](../../certification/reports/seed-bridge-20261215/control.csv)
results use separate procedures and clocks.
