# Seeding CPU, memory and latency against rTorrent

15 December 2026 · Linux x86-64 · ext4 · private loopback

**TorrentNG used 48.9% less CPU per GiB than rTorrent in the median
warm pair.** It lost every memory comparison in the 12-round repeat.
With a shared upload cap it served requests much sooner, at higher CPU
cost. On a cold file, rTorrent issued much larger reads and finished
faster. These tests cover tuned Linux executables and one stock
rTorrent build. They do not justify changing the release defaults.

**Update on executable placement.** The payloads were on ext4 for
both clients. The TorrentNG executable ran from tmpfs while rTorrent
ran from ext4. A [same-volume follow-up](seed-reuse-20261215.md)
measured a larger memory gap. Use its results for comparisons between
installed executables. This study remains the record of the original
builds and conditions.

We checked **125 timed transfers carrying 42.4375 GiB** across seven
series. The [sessions](../../certification/reports/seed-costs-20261215/sessions.csv),
[client medians](../../certification/reports/seed-costs-20261215/medians.csv)
and [matched pairs](../../certification/reports/seed-costs-20261215/comparisons.csv)
include both early screens and repeats. An independent pass reproduced
360 ratios and their win counts from the original clocks, memory samples
and request timings.

The [allocation breakdown](seed-allocations-20261215.md) measures
the effects of the journal, decoder, database and path changes.
Those reductions in allocation traffic did not establish a corresponding
reduction in process CPU or peak memory against the previous build.

## Warm random reads from a 512 MiB file

**High confidence in the CPU advantage on this machine.** All twelve
paired rounds used fewer process CPU seconds per GiB than stock rTorrent.
The earlier build already had a substantial lead on this workload.
The final version beat previous TorrentNG in five CPU comparisons and
eight throughput comparisons. A general improvement over the earlier
version remains unproven.

| Client | CPU s/GiB | MiB/s | Peak PSS MiB | Request p99 ms | Prepared storage jobs |
| --- | ---: | ---: | ---: | ---: | ---: |
| Previous TorrentNG | 1.490 | 309.91 | 10.39 | 11.49 | 88 |
| Final TorrentNG | 1.486 | 320.67 | 10.43 | 10.01 | 64 |
| Final with shorter cooldown | 1.520 | 322.19 | 10.38 | 9.96 | 9.5 |
| rTorrent | 2.837 | 214.38 | 9.50 | 16.55 | — |

The rows above are medians by client. The ratios below match each run
to its counterpart in the same round. Intervals use a two-sided sign
method with a 95% family confidence target and Bonferroni correction for
four metrics and three comparisons per candidate. They assume independent
pairs. Host conditions can change during a rotation.

| Final vs rTorrent | Paired median ratio | Interval | TorrentNG wins |
| --- | ---: | ---: | ---: |
| CPU s/GiB | 0.511 | 0.394–0.908 | 12/12 |
| MiB/s | 1.441 | 0.893–1.793 | 10/12 |
| Peak PSS | 1.097 | 1.078–1.110 | 0/12 |
| Request p99 | 0.518 | 0.416–1.760 | 11/12 |

The CPU lead held when timed from connection setup. The paired median
throughput advantage in that window was 43.1%. The timing advantage
comes with substantial variation. The throughput and latency intervals
include parity. Memory was consistently higher.

Against previous TorrentNG, median paired CPU increased 4.2%, throughput
rose 4.7%, PSS rose 0.1% and p99 fell 21.5%. All four intervals span
parity. The result reverses the throughput direction from the first screen.
We cannot claim that the allocation changes themselves made transfers faster.

The shorter cooldown sent fewer jobs to workers and beat rTorrent on
both throughput and CPU in all twelve rounds. Its paired throughput ratio
was 1.413 with an interval of 1.007–1.917. Comparing the two settings of
the **same** executable gives a much weaker result. CPU wins split 6–6
and the paired throughput ratio was 1.051 with an interval of
0.740–1.195. Reducing worker handoffs alone did not demonstrate a clear
CPU benefit.

### Where the remaining memory gap starts

Before the peer connected, median PSS was already 10.00 MiB for final
TorrentNG and 9.15 MiB for rTorrent. The median within-run increase to
peak was 0.39 and 0.36 MiB respectively. The precursors to investigate
are the pages touched during startup and verification, including native
and compatibility API initialization. Shrinking the request window would
miss most of the observed gap.

The operating system attributed approximately 0.48 user and 1.00 kernel
CPU s/GiB to final TorrentNG, versus 0.52 and 2.36 for rTorrent. These
are separate medians of coarse process ticks. The higher-resolution
process clocks give the headline ratios. The warm advantage is largely
in kernel time. It cannot be extrapolated to cold storage or a busy
rate-limited swarm.

## Shared upload cap and cold storage

**Moderate confidence in the remaining gaps.** These repeats have
three rounds each. Both screens favor rTorrent for CPU and memory.
The table reports each client's median.

| Workload | Client | CPU s/GiB | MiB/s | Peak PSS MiB | Worst peer p99 ms |
| --- | --- | ---: | ---: | ---: | ---: |
| Four peers, 16 MiB/s shared | Final | 3.560 | 16.10 | 10.65 | 139.29 |
| | Shorter cooldown | 3.610 | 16.10 | 10.50 | 141.36 |
| | rTorrent | 2.428 | 15.94 | 10.02 | 969.76 |
| Cold 96 MiB | Final | 3.729 | 140.77 | 10.29 | 13.82 |
| | Shorter cooldown | 4.596 | 105.95 | 10.21 | 35.30 |
| | rTorrent | 2.165 | 322.74 | 9.48 | 25.17 |

### Rate-limited CPU

In the median matched round, TorrentNG used 27.2% more CPU and 6.4%
more PSS while cutting worst-peer p99 by 85.8%. All three comparisons
had the same direction for each of those metrics. The 1.0% difference
in payload rate is small at the configured cap.

The [thread breakdown](../../certification/reports/seed-costs-20261215/threads.csv)
attributes 3.46 CPU s/GiB to Tokio runtime workers and 0.10 to disk
workers. Reducing the first cooldown cut median prepared jobs from 112
to 40. Disk CPU fell to 0.04, while runtime CPU was 3.52 and total CPU
was 1.4% higher in the median pair. Both settings recorded zero median
cache-only read fallbacks. Keep the shorter cooldown opt-in.

User time was 1.24 CPU s/GiB versus 0.48 for rTorrent. Kernel time was
2.24 versus 2.08. Runtime threads recorded 72,748 voluntary switches
per GiB, versus 40,000 for rTorrent's main thread group. The next
comparison should count peer reads, cancellations and admitted requests
per wake on the same capped trace. Record the time from each funded
grant to its write. The thread totals alone cannot distinguish
readiness wakeups from rate timer wakeups or per-request accounting.
Keep the stalled-peer check and tail latency as constraints.

### Cold disk cost

For the cold file, median paired CPU rose 72.2%, PSS rose 8.4%, throughput
fell 49.3% and p99 fell 41.7% versus rTorrent. TorrentNG lost all three
throughput comparisons even when timing from connection setup. With
the shorter cooldown, cold throughput fell another 29.6% in paired
measurements against the same executable.

The device recorded a median 4,596 reads averaging 21.4 KiB for TorrentNG
and 275 reads averaging 357.5 KiB for rTorrent. Both read 96 MiB by the
end. By the 4 MiB payload checkpoint, the process read counters showed
4.08 MiB for TorrentNG and **96 MiB for rTorrent**. This suggests testing
larger reads once sustained demand is clear. The measured device counters
are system-wide. They cannot establish exact per-client attribution.

### When only one block is consumed

The [sparse receiver](../../scripts/native_seed_sparse.py) requested 64
nonadjacent blocks from a cold file, verified the first 16 KiB and closed.
The following process read counts include a 500 ms observation period
after disconnect. Later reads may be missed. The first revision used
eight-block groups with each of the named prefetch modes. The full-file
results above used the common settings without those extra hints. These
are different tests.

| Client | First median KiB | Repeat median KiB | Repeat bytes read per byte consumed |
| --- | ---: | ---: | ---: |
| Extent | 2,272 | 2,272 | 142 |
| Merge | 2,272 | 1,712 | 107 |
| Window | 16,384 | 12,296 | 768.5 |
| rTorrent | 19,968 | 19,968 | 1,248 |

The scratch driver reported a shell parse error after saving all 16
[first observations](../../certification/reports/seed-costs-20261215/sparse-first.csv).
We checked the records and reran the full matrix cleanly with the
same seeds. Both matrices passed validation. The
[repeat](../../certification/reports/seed-costs-20261215/sparse.csv)
is the primary control.

Keep speculative reads narrow for a new peer. The
[earlier window experiment](seed-refills-20261215.md) also showed that
a single full group can trigger excessive read-ahead. A more promising
test is to expand the budget only after the peer has consumed several
batches and later requests have actually used prefetched data. Reduce
it again on misses outside those ranges, cancellations or stalls. Track
unused bytes and the first-block delay alongside full-file speed.

## Correctness checks

The first revision completed two
[stalled receiver tests](../../certification/reports/seed-costs-20261215/stall.csv),
one uncapped and one sharing 16 MiB/s. In each, a healthy peer finished
first and both peers verified 16 MiB each. In three
[control runs](../../certification/reports/seed-costs-20261215/controls.csv)
the peer exercised 21 cancellations, 21 fragments, 96 serial requests
and three half-closes. Two replies arrived after cancellation. All
three 4 MiB payloads verified.

Across seven Rust packages, 1,612 tests passed. The two ignored entries
were a local encoding benchmark and a panic-hook subprocess entrypoint
exercised by its parent. The measurement tools passed 143 Python tests.
Workspace formatting and Clippy with warnings denied passed. After
the fixed-size frame cleanup, the wire suite passed again.

## First transfer screen

| Workload | Client | CPU s/GiB | MiB/s | Peak PSS MiB | Worst peer p99 ms |
| --- | --- | ---: | ---: | ---: | ---: |
| Warm 512 MiB, 6 rounds | Previous | 1.55 | 319.58 | 10.26 | 12.61 |
| | First revision | 1.82 | 292.92 | 10.35 | 13.66 |
| | rTorrent | 2.95 | 243.26 | 9.55 | 20.43 |
| Shared cap 256 MiB, 4 rounds | Previous | 4.92 | 16.09 | 10.93 | 160.80 |
| | First revision | 4.90 | 16.10 | 10.81 | 154.14 |
| | Deferred routes | 3.71 | 16.10 | 10.57 | 143.91 |
| | rTorrent | 2.99 | 15.95 | 10.06 | 953.01 |
| Cold 96 MiB, 3 rounds | Previous | 4.75 | 120.24 | 10.22 | 21.08 |
| | First revision | 4.09 | 131.25 | 10.19 | 17.98 |
| | rTorrent | 2.92 | 246.92 | 9.42 | 33.75 |

The first revision used less CPU than rTorrent in every warm 512 MiB
round. Against previous TorrentNG the CPU wins split 3–3. Median paired
throughput was 8.3% lower and p99 rose 27.0%. That justified a fresh
warm repeat. On the shared cap, the same build beat rTorrent on p99 in
all four rounds and lost all four CPU and PSS comparisons. Enabling
route deferral changed little in the payload path, yet the CPU medians
moved materially. These short samples are sensitive to host scheduling.

The first capped screen recorded a median 200 prepared storage jobs with
the new build and zero reported inline read fallbacks. A successful
inline group taking at least 1 ms sends the next 16 groups to workers,
even if the delay included a scheduling pause. The final screen tests
`TNG_STORAGE_PEER_READ_NOWAIT=hybrid-confirm`. On the first isolated
slow success a worker handles one group before retry. A second consecutive
slow success still sends 32 groups to workers. Cold misses, sequential
reads, unsupported filesystems and network mounts retain the existing
rules. No result here identifies a scheduler pause as the sole cause of
a slow read.

## Reproduction and scope

These are synthetic, private Linux loopback sessions on ext4. Each client
ran alone on CPUs 1–4 with the driver on 5–8. No public transfers, peer
discovery or production data were used. Each round checked the complete
payload against SHA-256. Clients within a round received the same request
order and payload. Positions were balanced across each series. A different
request order was used each round. The driver validated the starting file
residency and sampled the whole process, including its storage workers.
For short transfers use the full-connection columns.
The headline payload interval excludes the initial handshake.

**This is a tuned Linux comparison.** All TorrentNG clients used automatic
anonymous verification chunks, one glibc arena, automatic pacing and local
hybrid cache-only reads. The equivalent sweep options are
`--verify-chunks LABEL --one-arena LABEL --hybrid-nowait LABEL`.
Default packaged settings differ. The stock rTorrent 0.16.28 and
libtorrent binaries were identical throughout. The
[build manifest](../../certification/reports/seed-costs-20261215/builds.json)
records the compiler, hashes, full revisions, two-part BOLT training and
RELR layout for each new release executable. Training included removal.
No profiling instrumentation ran inside a scored transfer.

The earlier [receive and storage study](seed-receive-20261215.md)
supplied the unchanged `old` binary. The `current` executable in the
first screen includes the cached queue probe, path changes, new parser
and routing selection. The `final` executable adds the refined SQLite
queries, journal changes and optional slow-hit experiment. The later
fixed-size iterator cleanup in `263f7434` was checked separately.
Its executable was not used for the reported transfer measurements.

| Label | Change to the applicable build |
| --- | --- |
| old, current, final | Common tuned settings |
| lazy | Current with `--lazy-qbit LABEL` |
| native | Current with `--native-api LABEL` |
| deferred | Current with both API flags |
| confirm | Final with `--confirm-slow LABEL` |
| rt | Stock rTorrent, no TorrentNG settings |

Use [native_seed_sweep.py](../../scripts/native_seed_sweep.py) with
`--client-cpus 1-4 --request-timings --os-counters --thread-costs --device-counters --vary-requests`.
The 512 and 96 MiB runs add `--read-checkpoint-mib 4`.
The case numbers refer to the repository's
[seed corpus](../../certification/benchmarks/seed-rate-corpus.json).

| Series | Case | Seed | Rounds | Labels in command order |
| --- | ---: | ---: | ---: | --- |
| routes | 13 | 1032213 | 4 | current lazy native deferred |
| uncapped | 12 | 1032212 | 6 | old current rt |
| long | 17 | 1032217 | 4 | old current lazy rt |
| cold | 11 | 1032211 | 3 | old current rt |
| repeat | 12 | 1042212 | 12 | old final confirm rt |
| verify | 17 | 1042217 | 3 | final confirm rt |
| recold | 11 | 1042211 | 3 | final confirm rt |

The large warm and cold scenarios have a single receiver, a window of 64
and no sender cap. The synthetic receiver has a 1,024 MiB/s ceiling. The
capped scenario has four receivers requesting 64 MiB each, windows of 32
and a shared sender cap of 16 MiB/s. All three request random 16 KiB blocks.
The p99 metric is the slowest receiver's request-latency p99 within a run.
PSS is sampled proportional resident memory. It does not include every
unmapped file-cache page. Short spikes may escape sampling.

The comparison rows describe these trials only.
Ratios use the median of same-round client ratios. A ratio of
column medians is generally different. Blank interval bounds indicate
insufficient rounds for the multiple comparisons. Small differences
during capped transfers cannot establish maximum upload capacity.
