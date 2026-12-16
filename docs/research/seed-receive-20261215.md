# What does it cost to wake a seeding peer?

December 15, 2026 · Linux x86-64 · local ext4 · private loopback TCP

**The larger read group and receive threshold together saved 12.6% CPU
per GiB in the median pair against the same TorrentNG build with both
options off.** They won five of six comparisons on the longer transfer.
Peak proportional set size (PSS) rose 3.6%. Against stock rTorrent,
TorrentNG still used 25.8% more CPU and 10.1% more peak PSS. The slowest
peer's p99 request latency was 84.9% lower, with a win in every round.

| Four peers, 64 MiB each, one 16 MiB/s cap | CPU s/GiB | MiB/s | Peak PSS MiB | Worst peer p99 ms |
| --- | ---: | ---: | ---: | ---: |
| TorrentNG control | 4.17 | 16.10 | 10.81 | 146.47 |
| TorrentNG with both options | 3.83 | 16.10 | 11.01 | 141.96 |
| rTorrent 0.16.28 | 3.08 | 15.97 | 9.99 | 943.42 |

The two [feedback variants](#does-the-short-run-cpu-lead-survive-a-longer-transfer)
beat rTorrent on median CPU in a shorter comparison. In an independent
256 MiB repeat, both lost all six CPU and PSS comparisons to rTorrent.

The table shows column medians. Percentages use each round's matched
ratio. The control shares the experimental link, allocator and cache
read policy with the candidate. These are **opt-in experiments**.
Keep normal receive readiness and automatic group sizes as defaults.
CPU cost varied widely on short transfers. The stronger
[large warm-file result](seed-refills-20261215.md) used one uncapped
receiver and a different executable.

Confidence is high in the measured reduction in wakeups, moderate in
the observed CPU saving on the longer workload and low in generalizing
to other hardware, cold files or public swarms.

## Receiving requests under a shared cap

A warm 16 MiB file was sent to four receivers under one 16 MiB/s
upload limit. Each receiver requested 32 random blocks at a time
and sent one replacement request per reply. Each round verified
four full copies, 4,096 blocks in all. Two expenses looked similar
in earlier [scheduler](seed-bridge-20261215.md) and
[request grouping](seed-refills-20261215.md) measurements. We can
now observe them separately.

### Counting work

The receiver probe records calls to a waker around the async decoder.
Those include cooperative wakes. It does not measure kernel interrupts.
The admission probe counts initial requests separately from retries.
Retries include the first recheck after a failed probe, timer expiries
and signals. Signals include policy and demand changes. Each run below
enabled logging and is excluded from the timing comparisons.

| Socket setting, 3 runs each | Receive wakes | Decoder polls | Single-request runs | Grant retries | Writes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ordinary | 3,610 | 9,788 | 3,397 | 2,498 | 545 |
| Four requests | 2,263 | 7,015 | 1,705 | 2,486 | 543 |
| Eight requests | 746 | 4,444 | 243 | 2,478 | 557 |

Linux can wait for 68 or 136 bytes before reporting readability on
a TCP stream. These are multiples of the 17-byte request length.
TorrentNG sets the threshold just before a funded write when a complete
plaintext v1 seed has enough work queued and no competing reads,
outstanding downloads, buffered frames or pending commands. A command,
socket input or the fallback timer restores the previous threshold.
The timer is set for 1 ms. Scheduling and work already in progress
can make the observed delay longer. No additional rate or storage
reservation is held for the pause.

With eight requests, a median 452 of 490 activations ended on a receive
and 38 by timeout. There were zero activations in four uncapped runs.
In a separate two-round diagnostic on the eight-request setting,
selective notification cut median grant signals from 1,467.5 to 502.5
and retries from 2,492 to 1,499. The number of deadlines remained close
to 500. The [diagnostic rows](../../certification/reports/seed-receive-20261215/diagnostics.csv)
explain why waking fewer tasks alone has limited reach. Each daemon
still paid for roughly the same number of funded writes.

### Measuring CPU with logging off

The first four pairs gave mixed results. Eight requests cost
10.3% more CPU than ordinary reception in the median pair and won
just once. We repeated with a fresh fixture and rotated all five
clients through each position twice.

| Ten rounds, first executable | CPU s/GiB | MiB/s | Peak PSS MiB | Worst peer p99 ms | CPU versus stock, paired |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ordinary | 3.12 | 16.42 | 10.49 | 139.05 | +49.9% (1/10 wins) |
| Eight requests | 2.81 | 16.42 | 10.64 | 136.89 | +24.2% (2/10) |
| Selective notification | 3.14 | 16.42 | 10.60 | 140.74 | +67.3% (0/10) |
| Eight and selective | 3.03 | 16.42 | 10.60 | 135.74 | +39.9% (2/10) |
| rTorrent | 2.10 | 15.76 | 10.04 | 1,915.65 | Reference |

Eight requests saved 20.9% CPU versus ordinary reception in the
median pair, winning eight of ten. The corrected ratio interval
was 0.47 to 1.30. Median voluntary context switches in the Tokio
thread group dropped from 68,224 to 26,912 per GiB. Against stock,
the paired CPU ratio interval was 0.93 to 2.05. Peak PSS was 6.3%
higher, with one win. Throughput was 4.2% higher, with seven wins.
Worst-peer p99 fell 92.3% with ten wins and a ratio interval of
0.068 to 0.169. Including the wait for first payload changed the
throughput advantage to 21.6% and the CPU penalty to 24.6%. Startup
bursts can push short payload rates over the nominal limit.

Adding selective notification to eight requests cost 6.5% CPU in
the median pair and won three of ten. In a separate four-round test
disabling the glibc thread cache saved 1.7% peak PSS with three wins,
cost 2.7% CPU and raised p99 14.3%. Those comparisons use the
eight-request setting as their reference.

A separate four-round screen used receivers that already sent requests
in batches of eight. Adding the threshold then saved just 4.6% CPU in
the median pair versus ordinary reception (3/4). It still cost 44.7%
more CPU than rTorrent (0/4). Receiver behavior matters. Neither
comparison predicts a swarm with mixed client implementations.

## Can a funded turn use the whole storage group?

The rate limit can fund 16 blocks in this workload. Automatic scattered
reads stop at eight, even on a fully cached file. The second executable
permits up to 16 on an eligible local mount with
`TNG_STORAGE_SCATTER_READS=16`. The queue limit stays at 16. Every block
still consumes its own rate credit, read slot and memory budget. Fixed
eight and automatic modes retain the eight-block ceiling. The worker
uses a 16-bit completion mask so that a miss in one half cannot hide a
short read in the other half. The widest hint remains 1 MiB.

| Three diagnostic rounds | Funded writes | Grant retries | Deadlines | Receive wakes |
| --- | ---: | ---: | ---: | ---: |
| Ordinary | 536 | 2,487 | 504 | 3,689 |
| Up to 16 blocks | 278 | 1,254 | 252 | 3,552 |
| Up to 16 and eight-request reception | 296 | 1,272 | 261 | 2,097 |

The extra socket setting gathered a smaller share of the replacement
requests with wider writes. Eight requests can now fill only half a
turn. That is consistent with more receive activity. The counters do
not establish a causal link to CPU time.

| Five rounds, second executable | CPU s/GiB | MiB/s | Peak PSS MiB | Worst peer p99 ms | CPU versus stock, paired |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ordinary | 3.84 | 16.41 | 10.46 | 134.67 | +69.4% (0/5 wins) |
| Up to 16 blocks | 2.87 | 16.42 | 10.78 | 143.59 | +16.2% (1/5) |
| Plus eight-request reception | 4.78 | 16.41 | 11.37 | 188.38 | +71.2% (0/5) |
| Both plus glibc thread cache off | 2.76 | 16.42 | 10.71 | 145.97 | +9.9% (1/5) |
| rTorrent | 2.27 | 15.82 | 10.26 | 1,923.41 | Reference |

Wider reads alone saved 31.4% CPU versus ordinary reception and automatic
grouping in the median pair (3/5). One transfer cost 10.55 CPU s/GiB.
That run included 164 prepared disk jobs and 1,627 inline block hits.
The same option in round three cost 2.87 CPU s/GiB with 16 prepared jobs
and 3,839 inline hits. Neither run recorded any physical reads. In both
cases there were zero counted inline miss fallbacks. A
[slow cache hit](../../crates/rt-storage/src/warm_read.rs)
can suppress later probes even when the file remains resident. The
counters do not distinguish the reason for every skipped probe.

Disabling glibc's thread cache alongside the two options saved 24.4%
CPU against the same-build ordinary control, winning five of five.
Median paired peak PSS was 0.2% higher. Worst-peer p99 was 7.1% higher.
Against rTorrent the remaining peak PSS penalty was 4.3% with zero wins.
The [follow-up](#longer-transfers-and-worker-feedback) checks whether
those short-run results travel to a new fixture.

## Longer transfers and worker feedback

The longer comparison above was scheduled before selecting a winner
from the five-round screen. It tests the joint change with the ordinary
glibc thread cache. Each round transfers 256 MiB, four times the short
test volume. Both TorrentNG options together beat rTorrent once on CPU,
four times on throughput and never on peak PSS in six rounds. The
median paired throughput difference was 0.8%. Counting time from the
handshake increased this lead to 4.4% and the CPU penalty to 26.2%.
Neither rate proves a sustained capacity advantage at a fixed cap.

Two observations narrow down what to investigate next.

- User-space process ticks imply 1.60 CPU s/GiB for the combined build
  versus 0.54 for rTorrent. Kernel ticks imply 2.16 versus 2.54. These
  are separate, coarsely sampled medians. The independent process clock
  supplies the headline CPU figures. Profile the request decoder, queue
  and per-frame accounting during the 256 MiB case with worker activity
  recorded separately.
- Before connecting, median PSS was 9.79 MiB versus 9.05 MiB. The
  gap was already 0.74 MiB before any payload, compared with 1.02 MiB
  at the sampled peak. Separate retained heap pages from executable and
  library mappings after verification. A smaller in-flight window alone
  cannot address allocations already present at idle.

The last short comparison used a fresh fixture to vary two things
independently. One was glibc's per-thread allocation cache. The other
was [descriptor feedback](seed-bridge-20261215.md), which can retry an
inline cache read during backoff when workers have just observed fast
hits on that same file. All four TorrentNG settings kept the larger
read group and eight-request reception.

| Five fresh short rounds | Prepared jobs | CPU s/GiB | MiB/s | Peak PSS MiB | Worst peer p99 ms | CPU versus stock, paired |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Larger groups and reception | 48 | 4.31 | 16.42 | 10.74 | 158.14 | +37.1% (1/5 wins) |
| Thread cache off | 16 | 3.67 | 16.41 | 10.70 | 146.98 | −3.2% (3/5) |
| Feedback | 13 | 3.48 | 16.42 | 10.74 | 164.14 | −9.6% (3/5) |
| Feedback and thread cache off | 28 | 3.32 | 16.41 | 10.57 | 143.61 | −5.5% (3/5) |
| rTorrent | — | 4.28 | 15.94 | 10.25 | 1,860.15 | Reference |

With the thread cache unchanged, feedback saved 9.8% CPU and won five
of five against the joint change without feedback. With feedback off,
disabling the thread cache saved 10.6% and also won five of five.
Enabling both saved 18.4% with four wins and cut peak PSS 1.7% with
five wins against the same reference. The two effects interact.
Relative to feedback alone, switching off the thread cache raised CPU
by 2.8% in the median pair, despite a lower column median.

The rTorrent median moved from 2.27 to 4.28 CPU s/GiB between the two
short screens. Keep every round, including high observations on either
client. Compare clients within each rotation. Crossing parity on the
short screen is a reason to repeat, with low confidence in a general
lead.

### Does the short-run CPU lead survive a longer transfer?

**No.** In six new rounds on the longer case, rTorrent beat both
feedback variants every time on CPU and peak PSS. Both TorrentNG
variants won all six latency comparisons. Each won five of six on
throughput by a median paired margin of only 0.9% under the cap.

| Six fresh rounds, 256 MiB | CPU s/GiB | MiB/s | Peak PSS MiB | Worst peer p99 ms | CPU versus stock, paired |
| --- | ---: | ---: | ---: | ---: | ---: |
| Feedback | 3.02 | 16.10 | 11.02 | 148.70 | +31.6% |
| Feedback and thread cache off | 3.01 | 16.10 | 10.98 | 147.41 | +38.1% |
| rTorrent | 2.45 | 15.96 | 9.98 | 971.17 | Reference |

Feedback alone used 9.7% more peak PSS and reduced p99 by 85.3%
in the median pair versus rTorrent. Disabling the thread cache too
gave a 10.0% PSS penalty and an 84.7% p99 reduction. The same pattern
appears when timing from connection setup, with CPU penalties of
32.0% and 38.2%. The earlier long test used a different seed and
rotation. The two long series do not isolate the incremental effect
of feedback from run-to-run variation.

The release decision remains the same. Leave these options off by
default. The short and long rankings changed materially. Tuning against
the lowest single column median would have hidden both the variance
and the memory penalty. The next controlled change should reduce the
per-request user-space work while retaining the observed latency
advantage. Keep the 256 MiB cap case and the sparse cold-file test in
the acceptance set.

For a local reproduction of the combined version, the two experimental
knobs are `TNG_STORAGE_SCATTER_READS=16` and `TNG_UPLOAD_RCVLOWAT=8`.
The feedback label also sets `TNG_STORAGE_SCATTER_PREFETCH=feedback`.
The tuned label additionally sets `GLIBC_TUNABLES=glibc.malloc.tcache_count=0`.
The [probe guide](../seed-efficiency-pipeline.md) documents the eligibility
limits and diagnostic logging. These settings are specific to the tests
below. Do not infer a benefit on every local disk from the filesystem type.

## Edge cases and limits

The [short-message control](../../scripts/native_seed_refill_control.py)
started with a full request window and a second connected peer. It sent
one cancel on its own, split a request across two TCP writes with a 5 ms
gap, repeated at seven different byte boundaries, then switched to 32
serial requests and half-closed the socket. All six 4 MiB outputs matched
the independently regenerated source. Of 14 cancellations per setting,
three replies arrived after cancellation on ordinary reception, four at
four requests and zero at eight. A peer may have already sent the block.
One serial response at eight took 53.46 ms. The other five session maxima
were below 1 ms. These two trials per setting establish neither a delay
bound nor a reliable difference in cancellation rates.

The [six additional paired trials](../../certification/reports/seed-receive-20261215/serial.csv)
used the first executable and alternated which client went first.
The slowest of 192 serial replies at eight took 2.43 ms versus 0.48 ms
for ordinary reception. Nine of 42 cancelled replies arrived at eight
versus six of 42 on ordinary reception. The original outlier did not
recur. The zero late replies in the first two threshold runs did not
generalize either.

Both executables also handled a late peer, a 500 ms request delay,
a stalled receiver and global and per-torrent cap changes. The two
four-peer cancellation runs each recorded 192 cancellations and no
late replies. In all four rate transitions the middle interval delivered
4.0 MiB/s. The final intervals ranged from 15.94 to 16.09 MiB/s.
All eight stall checks held queued data behind a blocked socket while
a healthy peer finished. No uncapped stall run activated the threshold.

## Coverage and checks

The run index includes 184 timed sessions, 26 instrumented sweeps and
36 protocol controls. All 902 copies were verified by SHA-256, covering
20.79 GiB of delivered payload. The independent checker recomputed 648
median ratios and win counts from raw clocks, memory and receiver
latencies. The build checks matched all 7,754 ranked functions in the
first executable and all 7,763 in the second.

Local validation passed 428 storage library tests, 831 engine library
tests under ordinary settings and the same 831 with 16-block groups,
hybrid reads and eight-request reception. The 141 Python benchmark
tests, Rust formatting and Clippy for both libraries and their tests
also passed. These are targeted Linux checks. They do not qualify a
release, a physical NAS or a multi-torrent workload.

## How to reproduce the comparison

These are local Linux x86-64 experiments with a resident file on ext4,
private loopback TCP and pinned CPUs. The driver used 5–8, each client
1–4. The two TorrentNG builds use the Cargo release profile, ThinLTO,
two-part BOLT 19 training with the removal workload and a RELR link.
The measured binaries have no training instrumentation. Each comparison
uses one TorrentNG executable for all its options. Stock rTorrent 0.16.28
and its libtorrent library are identical throughout. The
[build manifest](../../certification/reports/seed-receive-20261215/builds.json)
records source revisions, hashes and order coverage.

All timed TorrentNG labels use one glibc arena, automatic anonymous
verification chunks, automatic upload pacing and hybrid cache-only
Linux reads. The daemon's shipped configuration differs. For each
label pass `--verify-chunks LABEL --one-arena LABEL --hybrid-nowait LABEL`
to [native_seed_sweep.py](../../scripts/native_seed_sweep.py). Use
`--client-cpus 1-4 --request-timings --os-counters --thread-costs
--device-counters --vary-requests`. The request seed advances once
per matched round. Content and request order match across clients
in each round, with positions balanced over the series.

| Label | Additional per-client flags |
| --- | --- |
| base, rt | None. The TorrentNG options above apply only to base. |
| four, eight | `--rcvlowat LABEL=4` or `--rcvlowat LABEL=8` |
| turn | `--next-turn LABEL` |
| next | Eight plus `--next-turn LABEL` |
| lean, both | Eight or next respectively plus `--tcache-count LABEL=0` |
| wide | `--scatter LABEL=16` |
| combo | Wide plus `--rcvlowat LABEL=8` |
| slim | Combo plus `--tcache-count LABEL=0` |
| feedback, tuned | Combo or slim respectively plus `--feedback-prefetch LABEL` |

| Series | Case | Seed | Rounds | Labels in registration order |
| --- | ---: | ---: | ---: | --- |
| wake, diagnostic | 14 | 971211 | 3 | base four eight |
| cap | 14 | 971212 | 4 | base four eight rt |
| grants, diagnostic | 14 | 971214 | 2 | eight next |
| mix | 14 | 971215 | 4 | eight next lean both |
| free, diagnostic | 13 | 971216 | 2 | base eight |
| repeat | 14 | 981212 | 10 | base eight turn next rt |
| grouped | 16 | 981216 | 4 | base eight next rt |
| diag16, diagnostic | 14 | 991211 | 3 | base wide combo |
| width | 14 | 991212 | 5 | base wide combo slim rt |
| confirm | 17 | 1001212 | 6 | base combo rt |
| recovery | 14 | 1011212 | 5 | combo slim feedback tuned rt |
| sustained | 17 | 1021212 | 6 | feedback tuned rt |

Diagnostic series add `--wake-stats`. The uncapped case also sets
`--read-checkpoint-mib 4`. Short-message runs used seeds 971221 and
971222 with three settings. The follow-up alternated ordinary and
eight-request reception in paired runs using seeds 991231–991236.
Each stall series enabled hybrid reads and eight-request reception
with drain off and on at both 16 MiB/s and unlimited. The seeds were
971213 and 991213 for the two binaries. Each live series used four
peers downloading 12 MiB apiece and the same five changes. See
[control results](../../certification/reports/seed-receive-20261215/control.csv)
and [stall observations](../../certification/reports/seed-receive-20261215/stall.csv).

The [run index](../../certification/reports/seed-receive-20261215/runs.csv)
records the file hashes. [Timed sessions](../../certification/reports/seed-receive-20261215/sessions.csv)
use sender process CPU between the first and last payload samples.
Full-window columns start near the handshake. PSS is sampled and
can miss short peaks. Latency is the largest individual receiver's
request p99. The [paired results](../../certification/reports/seed-receive-20261215/comparisons.csv)
give the median of within-round ratios, which can differ from the ratio
of [column medians](../../certification/reports/seed-receive-20261215/medians.csv).
Intervals use the repository's two-sided sign method with Bonferroni
correction across four metrics and the other clients within each
workload. Blank bounds mean there were too few rounds. Series represent
separate experiments. No correction covers the entire search over
configurations. The evidence archive includes the raw records, both
link orders, reproduction scripts and independent checks.
