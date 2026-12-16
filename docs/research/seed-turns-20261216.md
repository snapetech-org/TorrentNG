# Device admission and capped upload scheduling, 16 December 2026

**The tuned compact binary beat rTorrent on CPU, throughput, peak
memory and worst-peer p99 together in four of six warm single-peer
rounds. Under the sustained four-peer cap, rTorrent still used less
CPU.** The ordinary link with the experimental deadline policy
used 34.0% more CPU per GiB than rTorrent in the median capped pair.
The apparent 21.6% CPU saving from passing deadlines did not
hold up when both policies ran on each executable copy. The median
change in that check was +2.3%.

Keep the device queue optimization in the ordinary path. Keep the
deadline strategy and the compact link experimental. Confidence is
high in the measured reduction in retries and the compact link's
memory savings against the ordinary build on this host. Confidence
is moderate in the remaining CPU gap under the cap and low in a
repeatable CPU saving from passing deadlines.

## What changed

The [previous comparison](seed-lookup-20261216.md) found a large
gap in user CPU under a shared limit. The next two changes address
different parts of that gap.

- [Device queue](https://github.com/snapetech-org/TorrentNG/commit/1872c430733f161e496d1cd73036397a161ed56f) skips a scan of 32 priority slots when the pending count is zero. It constructs the storage root label only when a request must wait or the queue is full. This applies by default. Contended operations still follow the priority and mount queues.
- [Upload deadline](https://github.com/snapetech-org/TorrentNG/commit/e30c3bab313947880f96da269b7c1f08d3e80644) lets a grant pass one eligible waiter the earliest time that both rate buckets can fund its next full group. The receiver can skip an immediate retry that would only register another timer. It still has to obtain a fresh grant. The hint reserves no credit. Cancellation, refunds, membership or policy changes can wake it early. A short or mixed group, an ambiguous waiter or an expired hint follows the existing path.

The deadline is opt-in with `TNG_UPLOAD_TURN_WAKE=deadline`.
The existing `next` setting selects one waiter without a time hint.
The new behavior applies only to eligible automatically paced groups
with two to four peers. It leaves the burst limit and fairness
rules unchanged.

## Sustained transfers

The measurements cover 107 scored client launches and 22.25 GiB of
verified payload. The [individual sessions](../../certification/reports/seed-turns-20261216/sessions.csv)
include 25 longer capped launches and 18 uncapped launches. Another
48 cover the two short stock comparisons. The remaining 16 cross
the two scheduling policies on both copies of the same build. Each peer requests
a random order of 16 KiB blocks from a fully resident file on Linux.
Each round varies the request order and matches it across clients.

- The longer cap has four receivers, 64 MiB each, with 32 requests in flight per receiver. All four share a 16 MiB/s server limit. Five rounds rotate all five clients.
- The warm control has one 512 MiB receiver with 64 requests in flight, no server cap and a receiver ceiling of 1,024 MiB/s. Six rounds exercise the same code without any shared upload turns.
- Previous is the earlier ordinary daemon with selective wakeups. Selective and Deadline are byte-identical copies of the new ordinary executable. Compact deadline uses the same Rust objects with function ordering and packed relative relocations. The warm control has no opportunity to defer a shared turn.

The tuned rows use one glibc arena, scoped verification buffers,
16-block scattered reads, hybrid cache-only reads, slow-hit
confirmation, demand prefetch, overlapping refill and a receive
threshold of 16 request frames. Both warm TorrentNG arms also request
one startup release of clean executable pages. These switches apply
only to TorrentNG. The rTorrent reference uses the same transfer
limits, file, receiver settings and CPU set.

These are [separate medians](../../certification/reports/seed-turns-20261216/medians.csv).
CPU is process seconds per GiB between first and last payload.
Peak PSS is the largest sampled proportional set size. Worst p99
takes the largest of the peers' 99th-percentile request times
in each trial before taking the median.

| Workload | Client | CPU-s/GiB | MiB/s | Peak PSS MiB | Worst p99 ms |
| --- | --- | ---: | ---: | ---: | ---: |
| Longer cap | Previous | 3.458 | 16.10 | 17.934 | 147.62 |
| Longer cap | Selective | 3.828 | 16.10 | 17.869 | 147.29 |
| Longer cap | Deadline | 3.134 | 16.10 | 17.615 | 148.84 |
| Longer cap | Compact deadline | 3.700 | 16.10 | 10.967 | 153.51 |
| Longer cap | rTorrent | 2.319 | 15.99 | 10.396 | 1076.11 |
| Warm | Deadline | 1.498 | 433.75 | 17.043 | 7.12 |
| Warm | Compact deadline | 1.247 | 499.22 | 9.766 | 6.36 |
| Warm | rTorrent | 1.556 | 438.14 | 10.070 | 8.02 |

### Paired changes

Percentages are the median of ratios within rounds minus one. They
can differ from the ratio of separate medians. Lower is better for
CPU, PSS and latency. Higher is better for speed. The final column
requires all four improvements in the same round. The
[full table](../../certification/reports/seed-turns-20261216/comparisons.csv)
includes connection-to-completion metrics, total CPU changes and
two- and three-metric wins.

| Workload | Comparison | CPU | CPU wins | Speed | Peak PSS | Worst p99 | All four wins |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Longer cap | Selective vs Previous | +15.6% | 2/5 | <0.1% change | +0.7% | −1.5% | 1/5 |
| Longer cap | Deadline vs Selective | −21.6% | 5/5 | <0.1% change | −1.4% | −1.2% | 2/5 |
| Longer cap | Deadline vs Previous | −10.9% | 4/5 | <0.1% change | −0.7% | −0.3% | 3/5 |
| Longer cap | Compact deadline vs Deadline | +3.4% | 1/5 | <0.1% change | −38.2% | +10.5% | 0/5 |
| Longer cap | Selective vs rTorrent | +70.9% | 0/5 | +0.7% | +71.9% | −85.4% | 0/5 |
| Longer cap | Deadline vs rTorrent | +34.0% | 1/5 | +0.7% | +69.5% | −86.8% | 0/5 |
| Longer cap | Compact deadline vs rTorrent | +57.8% | 0/5 | +0.7% | +5.5% | −85.5% | 0/5 |
| Warm | Deadline vs rTorrent | +6.4% | 2/6 | −8.4% | +69.6% | −10.4% | 0/6 |
| Warm | Compact deadline vs rTorrent | −14.3% | 6/6 | +4.3% | −2.4% | −21.3% | 4/6 |
| Warm | Compact deadline vs Deadline | −19.9% | 5/6 | +18.2% | −42.6% | −6.3% | 3/6 |

In the initial five rounds, Deadline used **21.6% less CPU in the median pair** against
Selective on the same executable, winning five of five. Its total
CPU over those five transfers was 26.0% lower. Against the earlier
tuned daemon the improvement was 10.9% paired and 12.8% in total.
This distinction matters because Selective itself ran 15.6% above
the earlier daemon in the median pair.

Against rTorrent the ordinary Deadline arm still used **34.0% more
CPU** in the median pair and 32.7% more in total. Counting from
connection start leaves a 32.4% paired CPU gap. Its median worst-peer
p99 was 149 ms against 1,076 ms. The small speed edge at a binding
cap reflects delivery timing and initial credit. It cannot establish
a higher uncapped ceiling.

Compact linking saved 38.2% of peak PSS against ordinary Deadline,
mostly in file-backed pages. It brought peak PSS to within 5.5% of
rTorrent, while increasing the paired CPU gap to 57.8%. No current
configuration won all four metrics against rTorrent in a sustained
capped round.

With one uncapped receiver the compact link had lower CPU cost,
peak PSS and worst-peer p99 than rTorrent in **six of six** rounds.
It delivered more MiB/s in four of six. Across all six transfers it
used 17.3% less total CPU. The median paired throughput advantage
was 4.3%, with individual changes ranging from a loss of about 22%
to a gain of about 120%. The earlier study also found that warm
throughput changed substantially between series. The common
deadline setting cannot explain the single-peer difference.

### Where the CPU went

The first pair of columns splits process CPU by execution mode.
The last two group stable threads using Linux scheduler counters.
All four use seconds per GiB. The two breakdowns overlap and their
medians are independent. Tick resolution, changes to the thread set
and boundary sampling can leave a residual. Disk work can also run
on the main runtime thread.

| Client under the longer cap | User CPU | System CPU | Runtime or main threads | Disk threads |
| --- | ---: | ---: | ---: | ---: |
| Previous | 1.68 | 1.76 | 3.22 | 0.24 |
| Selective | 2.08 | 1.80 | 3.45 | 0.35 |
| Deadline | 1.52 | 1.64 | 3.02 | 0.13 |
| Compact deadline | 1.48 | 1.96 | 3.19 | 0.47 |
| rTorrent | 0.36 | 2.04 | 2.32 | 0.00 |

Ordinary Deadline used more user CPU than rTorrent in every pair.
Its system CPU was lower in every pair. Deadline's median
[cache-only hit fraction](../../certification/reports/seed-turns-20261216/reads.csv)
was 93.35%, versus 89.36% with Selective. The largest same-binary
CPU difference was in round two. Selective recorded 71.70% hits
and 1.22 disk-worker CPU-s/GiB, compared with 93.35% and 0.21 for
Deadline. The deadline switch only changes scheduling. The hit rate
can also vary with host load and slow-read backoff. Assigning the
entire CPU difference to fewer grant retries would overstate the
evidence.

## Default settings and run-to-run variation

Each short launch sends 16 MiB to each of four receivers, with the
same limit and request window as the longer test. The first four
rounds compare earlier code, the device optimization by itself,
the new daemon with the deadline option off, and rTorrent.
The first comparison showed a **27.9% paired CPU increase** for Current
against Previous and two wins in four. The two slowest Current
runs used 8.33 and 7.81 CPU-s/GiB, versus 3.05 and 3.59 in the other
two. All four remain in the data.

For the eight-round repeat, a second byte-identical copy of Current
replaced the intermediate queue build. Each copy uses its own
private executable and session. Both have the same settings. This
is a control for the spread of repeated measurements.

| Workload | Client | CPU-s/GiB | MiB/s | Peak PSS MiB | Worst p99 ms |
| --- | --- | ---: | ---: | ---: | ---: |
| Short | Previous | 4.375 | 16.42 | 19.749 | 141.48 |
| Short | Queue only | 3.796 | 16.41 | 19.736 | 134.83 |
| Short | Current | 5.703 | 16.41 | 19.711 | 147.05 |
| Short | rTorrent | 2.163 | 15.90 | 10.534 | 1937.27 |
| Short repeat | Previous | 3.756 | 16.42 | 19.732 | 133.90 |
| Short repeat | Current | 3.664 | 16.42 | 19.582 | 137.35 |
| Short repeat | Current copy | 3.237 | 16.42 | 19.643 | 135.30 |
| Short repeat | rTorrent | 1.933 | 15.80 | 10.596 | 1950.29 |

| Workload | Comparison | CPU | CPU wins | Speed | Peak PSS | Worst p99 | All four wins |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Short | Queue only vs Previous | −1.5% | 2/4 | <0.1% change | <0.1% change | −2.3% | 0/4 |
| Short | Current vs Previous | +27.9% | 2/4 | <0.1% change | −0.2% | +5.3% | 0/4 |
| Short | Current vs rTorrent | +172.3% | 0/4 | +3.2% | +86.8% | −92.5% | 0/4 |
| Short repeat | Current vs Previous | +1.0% | 3/8 | <0.1% change | −0.5% | +2.7% | 1/8 |
| Short repeat | Current copy vs Previous | −13.3% | 6/8 | <0.1% change | −0.6% | +1.0% | 0/8 |
| Short repeat | Current copy vs Current | −11.1% | 8/8 | <0.1% change | +0.6% | −0.4% | 0/8 |
| Short repeat | Current vs rTorrent | +101.1% | 0/8 | +4.0% | +84.7% | −92.7% | 0/8 |
| Short repeat | Current copy vs rTorrent | +80.3% | 0/8 | +3.9% | +86.8% | −92.9% | 0/8 |

The [same-binary CPU gap](../../certification/reports/seed-turns-20261216/variation.csv)
is the higher of the two Current scores divided by the lower, minus
one. Its median was 12.6% and the maximum was 40.8%. Counting
each round once, the arithmetic mean of both Current copies changed
CPU by −7.6% against Previous in the median pair and by −7.0%
across all repeat bytes. The mean beat Previous in 6/8 rounds
and rTorrent in 0/8, with a median change of +91.2%
against rTorrent.

The [guest steal counters](../../certification/reports/seed-turns-20261216/host.csv)
cover the client CPU set over each transfer and verification window.
The fraction of CPU time withheld by the hypervisor ranged from
0.10% to 0.70% across the repeat. It includes unrelated activity on these
CPUs and does not identify the cause of an individual slow run.
No observations were corrected or dropped.

Current copy used less CPU than Current in **eight of eight** rounds
despite the same executable hash, runtime options, CPU set and
balanced launch positions. The labels and private files stayed fixed.
The two series disagree about the stock comparison. There is no
reliable evidence of an end-to-end improvement or regression from
the default change on this host.

## Crossover check on the longer cap

A [second test](../../certification/reports/seed-turns-20261216/cross.csv)
assigns both policies to each of two byte-identical ordinary
executables. The four labels have equal length. Each label runs
once in each position and each physical copy runs Deadline first
twice and Selective first twice. The request seed is shared across
all four launches in a round and changes for the next round. The
fixture seed differs from the first series. There is no rTorrent
arm here.

The CPU ratio compares the sum of the two Deadline CPU costs with
the sum of the two Selective costs in the same round. Both policies
deliver 512 MiB per round. The throughput comparison uses combined
bytes divided by combined elapsed time. The two copies contribute
one paired result per round.

| Round | Copy A CPU | Copy B CPU | Combined CPU | Combined speed |
| --- | ---: | ---: | ---: | ---: |
| 1 | +15.0% | +68.4% | +38.3% | <0.1% change |
| 2 | −2.0% | +2.7% | +0.3% | <0.1% change |
| 3 | −24.0% | +24.1% | −3.4% | <0.1% change |
| 4 | +20.4% | −9.5% | +4.3% | <0.1% change |

The median paired CPU change was **+2.3%**, with lower CPU
in 1/4 combined rounds and 3/8 individual copy comparisons.
Throughput changed by less than 0.1%. Across the same
number of bytes under each policy, the total CPU change was
+9.6%. The first round accounts for much of that difference.

The new policy avoided real retries in the wake diagnostic. The
crossover did not reproduce the 21.6% saving in the first series.
The trials differ in fixture seed, time of execution and control
layout. They cannot isolate which factor changed the result.
Keep the deadline policy off by default. A repeat on dedicated
hardware should include both strategies on each executable file.

Run this check from the repository with the ordinary daemon supplied
in the kit or a local build with deadline support. The checked-in
[comparison tool](https://github.com/snapetech-org/TorrentNG/blob/e7151bd78863a98420a509b72136fc4cbb3db9ef/scripts/compare_seed_turns.py)
also verifies the archived results.

```sh
python3 scripts/compare_seed_turns.py target/my-packed-build/ordinary \
  --output target/crossed-wakes
```

## Separate measurements of the mechanism

### Device permits

An [isolated release benchmark](../../certification/reports/seed-turns-20261216/queue.csv)
acquired and released one uncontended peer-read device permit at
a time. Each launch warmed up with 1,024 operations and then ran
131,072 measured operations on a current-thread runtime on CPU 2.
The clock was the running thread's scheduler CPU counter. The two
builds used the same source except for the scheduler revision.
The benchmark wrapper exists only in a temporary checkout.

The median fell from **448.75 to 109.17 ns**. The revised code used
less CPU in all 16 pairs, with a median paired reduction of 75.8%.
Both orders were used equally across 32 launches and 4,194,304
measured operations. Most of the transfer cost is outside this
operation. As a scale check, 2,084 scatter groups at a saving of
340 ns each represent about 0.7 ms. The corresponding instrumented
driver ran for 1,324 ms of CPU. This multiplication is illustrative
and cannot predict end-to-end savings.

### Retry and storage costs

The 18 [instrumented sessions](../../certification/reports/seed-turns-20261216/diagnostics.csv)
carried 4,480 MiB outside the scored transfers. The first 14 use the
[CPU diagnostics build](https://github.com/snapetech-org/TorrentNG/commit/85354c75fdcdcc683940e3213277b87ca896de1a)
from before the queue change. The four final sessions count wakes
on the new ordinary binary. Retry counts reflect re-entry to the
grant decision. A signal followed by an uninterrupted hinted sleep
counts as one timer retry.

| Two launches per arm | Wake policy | Grant requests | Retries | Timer retries | Other retries |
| --- | --- | ---: | ---: | ---: | ---: |
| Longer cap, stock settings | Broadcast | 4,147 | 15,996 | 3,988 | 12,008 |
| Longer cap, stock settings | Selective | 4,147 | 7,858 | 3,876 | 3,982 |
| Longer cap, tuned | Broadcast | 2,178 | 7,981 | 2,024 | 5,957 |
| Longer cap, tuned | Selective | 2,099 | 4,080 | 2,029 | 2,051 |
| Short cap, tuned | Selective | 606 | 955 | 468 | 487 |
| Short cap, tuned | Deadline | 567 | 553 | 497 | 56 |

Deadline reduced retries by **42.1% in aggregate** for equal payload.
The two individual pairs fell from 452 to 276 and from 503 to 277.
Request counts changed too. Retries per grant request fell from
1.58 to 0.98. The single-peer diagnostic control recorded zero
retries in both arms.

In the tuned longer-cap Selective measurements, the [component totals](../../certification/reports/seed-turns-20261216/components.csv)
give these shares of the upload driver's polling-thread CPU.

| Component | Driver CPU | Included work |
| --- | ---: | --- |
| Storage | 40.2% | Admission, reads, fallback polling and other storage work |
| Cache-only probe inside storage | 29.4% | Includes positioned reads and cleanup |
| Scheduler admission inside storage | 4.2% | Class, mount submission and device admission |
| Upload read reservation inside storage | 1.2% | Shared upload read budget |
| Worker handoff inside storage | 0.8% | Caller polls only |
| Socket writes | 20.0% | Upload write polls |
| Rate credit | 11.3% | All grant polling |
| Repeated decisions inside rate credit | 5.9% | Rate tree, locking, decision and notification |
| First decisions inside rate credit | 0.7% | First attempt at each grant |

Each nested share is already contained in its parent. These timings
include instrumentation and exclude suspended time and CPU used
on separate workers. In the stock longer-cap diagnostic, changing
only broadcast to selective cut retries by 50.9%, yet summed driver
CPU rose from 1,871 to 2,750 ms. Retry count alone is a poor proxy
for process CPU.

## Reproduction and checks

Use the [Linux comparison commands](../seed-efficiency-pipeline.md#test-upload-turn-deadlines)
with the [build identities and hashes](../../certification/reports/seed-turns-20261216/builds.json).
The new daemon is from `e30c3bab`. The earlier control is from
`c6b02cb4`. The reference is rTorrent and rakshasa/libtorrent 0.16.28.
The machine ran x86-64 Linux on ext4. Clients used CPUs 1–4 and
receivers used 5–8. Private executable copies had matching hashes
and identical preparation. Scored runs used process clocks with
thread, OS and device counters. Device activity may include other
work on the same volume.

The ordinary and compact links used the same compiler objects. The
layout metadata matched 7,688 ranked names. The linker warned that
three references in shared libraries could not be ordered
(`__udivti3`, `__floattidf` and `round`). The compact build needs a
loader with `GLIBC_ABI_DT_RELR`. These are development binaries.

The [test record](../../certification/reports/seed-turns-20261216/qualification.json)
covers seven Rust packages. The standard configuration passed 1,635
tests. The build with diagnostics and mapped reads passed 1,642. Two
tests were ignored in each run, a manual benchmark and a subprocess
entry point. The runs overlap. Formatting and both Clippy runs with
warnings denied passed. The measurement tools passed 176 Python tests.

All 18 [live controls](../../certification/reports/seed-turns-20261216/controls.csv)
passed on the compact link, including changes to both types of rate
limit, late joins, a stalled receiver, split refills, fragmented
requests and half-close. The two rate-change controls recorded zero
late replies across 96 cancellations. In the refill controls a peer
cancelled a speculative request after the first response. Up to six
out of seven cancelled requests received late replies. The receiver
checked these replies and still verified every required block. These
tests do not prove that already queued bytes can be recalled.

The independent libtorrent 2.0.11 and 2.1.3 bindings each passed
11 library and seeding cases, including pure v2 file boundaries,
hybrid downloads and rejection of changed content. The 2.1 binding
reported deprecation warnings for the library tool's `files()` calls.
These bindings are separate from the library used by rTorrent.

The extracted Linux kit passed two separate smoke tests. One
compared both policies on the ordinary executable and a private
rTorrent reference. The other compared both TorrentNG links with
the deadline switch. All five payloads verified. Temporary client
directories were removed. These checks are excluded from the scores.
The offline verifier rejected 33 damaged records or groups.

These are small samples on one virtual machine with warm local data.
They do not establish performance with cold or remote storage,
large public swarms, multiple active torrents or long-running sessions.

## Next experiment

Profile user CPU during the steady portion of the longer capped
case on a second machine. Keep the two deadline policies on the
same binary and include a duplicate control. Record the time spent
on each cache-only hit, on the slow-read backoff decision, and on
resuming a worker result, including the worker's own CPU. Then
compare a change to that decision at a fixed request order with
cold-file and stalled-peer controls. The key question is whether
the daemon can retain warm hits without stalling unrelated peers
when storage is actually slow. Keep rate enforcement, per-block
validation and cancellation in both arms.
