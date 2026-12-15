# Upload backpressure and the cost of random reads

15 December 2026

**Keep the blocked-socket fix enabled.** The first candidate timed out in
seven of eight stalled-reader reproductions. The revised scheduler
completed both receivers in all eight. Confidence is high in this fix
for the reproduced failure. The revision also reduces accounting work
and avoids extra queue checks. The ready-group write, retained scatter
cache and Linux range hints remain opt-in. None delivered a consistent
gain across the tested workloads.

**TorrentNG won the larger warm ext4 transfer.** On a fresh 512 MiB
fixture, its default beat stock rTorrent on throughput in ten of ten
rounds, CPU per GiB in nine and worst-peer p99 in eight. The median
paired gain was 50.9% in throughput and the median CPU saving was 24.6%.
The simultaneous 95% ratio intervals were 1.008–2.789 for throughput
and 0.431–1.055 for CPU. The latter still includes parity. All 20
transfers started with 131,072 resident pages and recorded zero backing
reads between payload samples. This repeated the direction of the
four-round screen on another fixture.

**rTorrent still has the smaller footprint.** On the same 512 MiB
test, TorrentNG used 2.13 times as much peak PSS in the median pair.
rTorrent also led on throughput for sequential and cold random reads
in the smaller comparisons. Confidence is moderate in the warm ext4
throughput advantage on this host and low in extrapolating it to other
filesystems or remote peers. There is no overall win.

## Median results per client

These are separate client medians. The percentages in the text use
paired rounds. Each of the four capped peers received a full copy.
The two experimental rows show settings on the same refined executable.

| Workload | Client | Rounds | CPU s/GiB ↓ | MiB/s ↑ | Peak PSS MiB ↓ | Worst peer p99 ms ↓ |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 96 MiB random, tmpfs | TorrentNG | 12 | 2.21 | 354.6 | 19.93 | 7.2 |
| 96 MiB random, tmpfs | rTorrent | 12 | 2.11 | 405.7 | 9.38 | 9.3 |
| 512 MiB random, warm ext4 | TorrentNG | 10 | 2.25 | 330.2 | 20.37 | 13.3 |
| 512 MiB random, warm ext4 | rTorrent | 10 | 3.13 | 216.8 | 9.57 | 19.5 |
| 128 MiB sequential, tmpfs | TorrentNG | 4 | 2.10 | 325.2 | 21.64 | 8.2 |
| 128 MiB sequential, tmpfs | Drain + retention | 4 | 2.17 | 367.0 | 23.05 | 6.2 |
| 128 MiB sequential, tmpfs | rTorrent | 4 | 1.21 | 497.9 | 9.20 | 7.1 |
| 96 MiB random, cold ext4 | TorrentNG | 4 | 4.37 | 139.9 | 19.92 | 15.6 |
| 96 MiB random, cold ext4 | Drain + prefetch | 4 | 3.82 | 193.7 | 19.95 | 13.3 |
| 96 MiB random, cold ext4 | rTorrent | 4 | 2.28 | 319.3 | 8.43 | 30.1 |
| Four peers, 16 MiB/s cap | TorrentNG | 4 | 4.55 | 16.4 | 19.94 | 138.8 |
| Four peers, 16 MiB/s cap | rTorrent | 4 | 2.51 | 15.5 | 10.00 | 1908.2 |

## What repeated across runs

On the new 96 MiB tmpfs fixture, TorrentNG's default used 15.3% more
CPU per GiB and delivered 12.2% less in the median paired round. The
separate p99 medians look favorable. The head-to-head p99 score was
six wins each. Only the peak PSS comparison excluded parity in the
simultaneous intervals. TorrentNG used 2.12 times the memory of rTorrent
in the median round.

The four-peer limit gave a different result. With four 16 MiB copies
and randomized requests, TorrentNG delivered a lower worst-peer p99 in
all four rounds. It spent 80% more CPU per GiB in the median pair.

In a [second test](../../certification/reports/seed-drain-20261215/fairness.csv)
four peers started together and each received 12 MiB. We counted
whole 250 ms intervals before the first receiver finished. TorrentNG
delivered data to every peer in all 33 intervals across three runs.
With rTorrent, all four peers received zero complete blocks in 33 of
40 intervals. Both clients finished every copy. Median worst-peer p99
was 300 ms versus 1,945 ms. A zero fairness score during silence means
no progress by anyone. It is not evidence that the scheduler preferred
one receiver.

## Separating file size and filesystem

Each row below uses the default build against stock rTorrent. We
matched the SHA-256 of the payload and the request seed across
filesystems at each size. A win counts one paired round with higher
throughput for TorrentNG.

| File and storage | Rounds | TorrentNG MiB/s | rTorrent MiB/s | Wins | Median paired throughput change |
| --- | ---: | ---: | ---: | ---: | ---: |
| 96 MiB tmpfs | 12 | 354.6 | 405.7 | 4 | −12.2% |
| 96 MiB warm ext4 | 4 | 365.3 | 443.3 | 2 | −15.8% |
| 512 MiB tmpfs | 4 | 363.1 | 416.2 | 2 | −2.9% |
| 512 MiB warm ext4 | 10 | 330.2 | 216.8 | 10 | +50.9% |

Both clients were slower in the large warm ext4 comparison than in the
corresponding tmpfs comparison. The drop for rTorrent was larger.
On large tmpfs, rTorrent won CPU in every round even though the
throughput score was tied. On small warm ext4 both scores split evenly.
Neither file size nor filesystem alone reliably predicts a win.

The two additional controls and the ten-round ext4 test had every
payload page resident immediately before transfer and zero measured
backing reads. The 96 MiB tmpfs rematch ran without a residency probe.
In the earlier four-round ext4 screen, one or more runs fetched up to
12.2 MiB after a fully resident start. Keep that screen separate.
The two storage paths were tested at different times. These small
controls cannot distinguish the filesystem effect from changes in host
load or differences in how the two clients access a file.

## Why a slow socket could stop a second upload

An upload loop can have a group ready to write while a sibling read waits
for credit. If the socket fills up, that loop cannot poll the waiting read.
A different peer eventually reaches the fairness limit. Its turn depends
on a sender that cannot make progress until its socket recovers or times
out. The connection stays registered the entire time.

The [scheduler fix](https://github.com/snapetech-org/TorrentNG/commit/408d387db1803579274ba584f485145da4bfa7bb)
removes outstanding asynchronous upload demand on the first pending poll
of a blocked write with siblings. It notifies the affected torrent.
No reserved bytes are released. When the sender can poll again its
requests must earn fresh credit. The deterministic test starts with
two unfunded siblings and a live reservation. It verifies a ready write
leaves demand intact, the healthy peer gets credit before the blocked
write finishes, a second pending poll does not wake everyone again, and
both paused reads resume.

The first stall test passed. Another run closed the slow connection, and
six immediate repeats all passed. More detailed tracing then reproduced
the problem seven times on eight fixtures. These attempts are recorded
in [backlog.csv](../../certification/reports/seed-drain-20261215/backlog.csv)
separately from successful transfer sweeps. Each run queues 1,024 shuffled
requests, waits 650 ms, verifies the other receiver's 16 MiB file and
then tries to finish the paused receiver. The stalled socket's server
send queue held about 3.7 MiB while the other receiver was active.
A lost connection cannot count as a complete file. The pause includes
the initial delay, connection setup and the healthy receiver's hashing.

| Executable | Two verified receivers | Write timeouts | Median time until resume |
| --- | ---: | ---: | ---: |
| Original | 2/4 | 2 | 6.33 s |
| First candidate, drain off | 1/8 | 7 | 11.11 s |
| Refined default | 8/8 | 0 | 1.59 s |

The original control used the first four seeds. Both newer builds used
all eight. Each group ran at a different time, with other build or
profiling work possible. Use these as a reproduction and recovery check.
The original observations clustered around 1.59 s and 11.2 s. Their
midpoint is descriptive only. The successful first-candidate stall
with the initial seed and the next failed attempt triggered the
investigation. They are excluded from this fixed-seed table.

In the [six final stall checks](../../certification/reports/seed-drain-20261215/stall.csv),
the healthy receiver got its first payload 1.3–2.4 ms after connection
start. No connection timed out. The [other control cases](../../certification/reports/seed-drain-20261215/control.csv)
covered 192 request/cancel races with zero late replies, a peer delaying
requests by 500 ms, joins spaced 350 ms apart and live cap changes.
Both the process-wide and per-torrent changes delivered 4 MiB/s in
the temporary phase and 16.01–16.08 MiB/s after restoration. The initial
quarter includes burst allowance.

## What the first build taught us

The [instrumented sessions](../../certification/reports/seed-drain-20261215/diagnostics.csv)
log totals when each peer closes. Exclude them from CPU comparisons.
Two 96 MiB random diagnostic transfers joined 558 pairs from 3,076
funded groups. The peer issued 2,518 successful writes for 12,288 frames.
The same counter on four capped peers found five pairs among 1,060
groups. Capped turns already spend most available credit in one group.

The first six-round same-binary random comparison reduced median process
write calls from 1,992 to 1,610. The paired CPU ratio was 1.02 and
the paired throughput ratio was 0.90. Process call counts include
traffic beyond the payload writer. A smaller count alone cannot justify
changing the default.

Single-reader retained scatter runs returned zero hits and evicted
roughly 1,530 entries per 96 MiB transfer. Even four peers given the
same request permutation reused only eight blocks out of 16,384.
Timing and group boundaries still differed. The first combined arm
also cut ordinary sequential cache hits to a median 52.5 from 648.5.
The [second storage change](https://github.com/snapetech-org/TorrentNG/commit/40d115047b97cd625284ccc25965503206226e71)
skips saving groups during lookup backoff and keeps contiguous
read-ahead separate. It also updates backend totals once per group,
counting completed ranges even when a later read fails.

## Cache state changes the comparison

The natural 512 MiB trial in series `disk` recorded a median 115.6 MiB
of backing reads for the first candidate and zero for rTorrent between
first and last payload samples. Starting from the same file and letting
both clients recheck it did not equalize cache state. Keep those results
separate. For the cold run we used file-local eviction advice and
checked all 24,576 pages in each private 96 MiB copy with Linux
`mincore`. All 16 trials in `advise` started with zero pages present.
First-candidate default throughput was 127.3 MiB/s and rTorrent delivered
328.7 MiB/s. This motivated a bounded prefetch trial on the same storage.
The process I/O counters start at the first payload and can miss early
reads. Their totals need not equal the file size.

## Which settings helped

**Ready groups.** In the six-arm random screen on the refined build,
enabling drain alone reduced median process write calls from 2,056 to
1,805. Its median paired CPU cost increased 1.1% and throughput fell
10.3%. The p99 ratio improved 29.4%. Keeping the switch off is the
better default across this mix of results. The final diagnostic pass
paired 804 turns out of 3,072 funded groups in two uncapped random
uploads. With four capped peers it paired three out of 1,051.
The ability to combine writes depends on the request stream and budget.

**Retained reads.** Two fresh 96 MiB runs recorded 1,534 and 1,535
cache evictions in the original retention policy. The revised version
recorded four in each run. All four runs served no hits. With sequential
requests, the revised combined arm kept a median 535.5 cache hits versus
560.5 with the revised defaults. That removes most of the initial loss
of read-ahead. It does not establish that retaining random frames pays
for its extra work. In the two matched-request retries the original
policy served 608 and 216 cached blocks. Backoff missed those opportunities
and recorded zero in both. If this is revisited, track overlap by file
and peer group before retaining frames.

**Executable layout.** On the refined 96 MiB screen, ordering and
packing the executable with two glibc arenas reduced median peak PSS
from 19.94 to 11.92 MiB. Adding scoped verification buffers and drain
reduced that to 10.21 MiB. Stock rTorrent used 8.29 MiB. The compact
arm achieved 410.9 MiB/s against 545.3 for rTorrent. Linker and allocator
choices remain experimental.

**Cold reads.** The new worker can issue bounded hints to the Linux
kernel before blocking on the first admitted range. All sixteen
refined cold observations had zero resident pages at the start.
Prefetch alone increased median paired throughput 23.6% and CPU cost
20.5%. Adding drain increased throughput 41.1% and reduced CPU cost
7.5% against the same default in this initial four-round screen.

On the fresh 12-pair cold fixture, drain plus prefetch beat the default
in ten rounds on throughput. The median gain was 34.7%, with a
simultaneous ratio interval of 0.90–1.49. CPU cost fell 3.7% in the
median pair, with an interval of 0.64–1.25. All 24 trials started with
no resident pages. On the warm 512 MiB retry, the same combination
lost three out of four rounds on both measures. Median paired CPU
cost rose 14.1% and throughput fell 7.2%. Those trials also issued
about 32,767 hints per run despite reading zero bytes from the backing
device during the measured interval. We cannot isolate the effect of
residency here because the warm retry also used a larger file.

## Where the CPU goes

The stock libtorrent revision used by rTorrent has three relevant
behaviors. Its [write event loop](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/protocol/peer_connection_leech.cc)
can move from a completed payload directly to the next protocol state.
The [unencrypted upload path](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/protocol/peer_connection_base.cc)
reuses the current chunk for the same piece and passes chunk ranges
to the stream writer. Its [chunk list](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/data/chunk_list.cc)
clears a read-only chunk on final release. A change of piece can involve
another [file mapping](https://github.com/rakshasa/libtorrent/blob/392030e0fddbe4e423d059d9322382cf44aaaaf6/src/data/socket_file.cc).

In the six-arm 96 MiB tmpfs series the [thread measurements](../../certification/reports/seed-drain-20261215/threads.csv)
attributed median CPU costs of 0.98 s/GiB to TorrentNG's disk workers
and 1.55 s/GiB to its runtime workers. rTorrent's main thread group
used 1.63 s/GiB and its disk thread group showed zero at the recorded
resolution. Thread snapshots are approximate. They can miss work
before the first payload and on threads that exit between samples.
Medians by group need not sum to the median process clock.

In the initial 512 MiB warm trial with 32,768 shuffled requests, the
stock client recorded roughly 32,750 minor faults versus about 117 for
TorrentNG. Minor faults and bytes fetched from storage measure different
things. There were also many minor faults per GiB when rTorrent won on
tmpfs. It would take a direct intervention to assign a CPU cost to the
mapping lifecycle. The split between user and kernel time uses coarser
process ticks than the total CPU clock.

## What to try next

The smaller random rematch recorded roughly 16,200 voluntary switches
per GiB across the disk workers and 19,100 across the runtime workers.
rTorrent's main group recorded about 4,300. Scheduling and actual I/O
can both contribute. The cold default retry attributed 3.91 CPU s/GiB
to the disk workers. That figure was 0.71 in the smaller tmpfs rematch.
Neither counter is a direct estimate of the savings available.

The [portable worker](../../crates/rt-storage/src/backend.rs) already
takes another job when the queue is nonempty. Each job still takes a
separate queue lock and sends a notification. First count how often
two admitted scatter jobs are ready together before either is submitted.
If overlap is common, try submitting both under one lock and waking one
worker. Never wait for the second job. Keep the queue capacity charge,
completion, cancellation and grant independent for each job, and exclude
urgent reads. Count actual wakes, worker time and p99 on both paths.
Compare with a version that only batches completion notifications to
isolate the cost of waking the receiver. Confidence is moderate in the
choice of experiment and low in the size of any gain.

For cold storage, test file-specific read hints only after observing
expensive reads on the same file. An unconditional hint for every
16 KiB range has a measurable warm-path risk. For memory, measure
the executable layout alone over a longer run with multiple busy
torrents. The compact test changed several variables and the small
fixtures do not establish an application-wide saving.

## Regression coverage

The storage library passed 400 tests. The engine passed 825 twice,
once on defaults and once with all three new switches enabled.
The measurement tools passed 111 tests. Formatting and Clippy with
warnings denied passed for the checked configuration. The engine
coverage includes short writes, choke and cancellation handling,
separate reservation settlement and a blocked sender with other
requests waiting for credit. Full transfers exercise the real loopback
sockets and file data. Unit tests force the exact partial-write and
poll orderings that loopback cannot guarantee.

The evidence covers 308 timed transfers plus 64 diagnostic and control
sessions. In total, 372 complete sessions across 26 series delivered
624 verified copies and 60.0625 GiB. The 20 fixed-seed stall
reproductions, including the failures, are tabulated separately.

## How to reproduce and interpret the numbers

The [implementation and probe guide](../seed-efficiency-pipeline.md#blocked-senders-and-ready-groups)
describes the switches and safety checks. See [builds.json](../../certification/reports/seed-drain-20261215/builds.json)
for the compiler, source commits, stock rTorrent and libtorrent digests,
and linker comparison digests. This campaign used Linux x86-64, private v1
torrents, TCP loopback, one daemon at a time on CPUs 1–4 and receivers
on CPUs 5–8. All successful receivers checked the full SHA-256. The
workloads cover memory-backed files and a guest ext4 volume. Physical
drive latency, a network filesystem, remote TCP, uTP and the GUI remain
unmeasured here.

The [individual observations](../../certification/reports/seed-drain-20261215/sessions.csv)
are indexed by sweep, case, round and running position. In each timing sweep
every treatment occupies every position equally often. Rounds reuse the
same fixture and request seed. They measure variation in execution.
A fresh seed changes the random inputs. CPU is the process
clock delta between first payload and completion divided by all verified
GiB. Throughput uses the same interval and can exceed a nominal limit
during initial bursts. The p99 column reports the slowest receiver's
99th percentile request delay. Peak proportional set size (PSS) is the
largest sample taken every 125 ms or at the end of the transfer.
Short-lived peaks between samples may be higher. The file-backed PSS
field in Linux excludes shared-memory pages such as tmpfs executables.
It cannot identify the entire footprint of code and libraries.

[Medians](../../certification/reports/seed-drain-20261215/medians.csv)
describe individual clients. [Comparisons](../../certification/reports/seed-drain-20261215/comparisons.csv)
use within-round candidate/reference ratios, then take the median of
those ratios. These generally differ from ratios of individual medians.
Lower ratios favor the candidate except for throughput. Intervals assume
independent rounds and use exact sign intervals with a family covering four metrics against all
references for a fixed candidate in a workload. Blank endpoints mean
the sample cannot bound a 95% interval. These intervals describe a single sweep.
They do not cover selection across many experiments. There is no pooling
across series.

| Arm | Executable and settings |
| --- | --- |
| `prev` | Original release build from `a2f3ebfd` |
| `base`, `pump`, `keep`, `both` | First build from `fb93a36a`. Defaults, drain, retained groups, or both options respectively |
| `new`, `fold`, `reuse`, `joint` | Refined build from `408d387d` with the corresponding four settings |
| `hint`, `ahead` | Refined build with prefetch alone or with drain |
| `order` | Ordered and RELR-packed link of the refined objects with two glibc arenas |
| `pack` | Same link and arenas with drain and scoped anonymous verification buffers |
| `rt` | Unmodified rTorrent 0.16.28 and its stock library |

The smaller links use a split BOLT profile of the five training
workloads only. The ordinary relink matched the compiled executable
byte for byte. The packed comparisons change several settings at once.
Their results cannot identify a causal effect for one setting.
After an environment restart we excluded the entire interrupted
512 MiB warm sweep, including its seven completed observations, and
started again from round one. Those seven rows are separate in the
archive. They contribute to no statistic here.
`final-edge` keeps the local trace label `both` for the refined joint
configuration. The binary digest distinguishes the two trace sets.

For example, after building the refined binary and setting absolute
paths, the independent two-client comparison is reproducible with

```sh
taskset -c 5-8 python3 scripts/native_seed_sweep.py \
  --client "new=torrentngd:$daemon" --client "rt=rtorrent:$rtorrent" \
  --client-cpus 1-4 --request-timings --os-counters --thread-costs \
  --case 6 --repeats 12 --seed 734208 --output "$scratch/rematch.jsonl"
python3 scripts/seed_sweep_report.py "$scratch/rematch.jsonl" \
  --clients new rt --candidate new --cases 6 --repeats 12
```

[Series counts and digests](../../certification/reports/seed-drain-20261215/runs.csv)
cover complete sweeps, diagnostics and full-file stress checks. The
separate timeout reproductions, exploratory attempts and profile
training are excluded from these counts.
