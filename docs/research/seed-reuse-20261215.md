# Seeding under sustained and sparse demand

15 December 2026 · Linux x86-64 · private loopback · ext4 payloads

**On a resident 512 MiB file with both executables on the same ext4
volume, tuned TorrentNG used 49.1% less CPU per GiB than rTorrent in
the median pair. It also used 32.8% more peak proportional resident
memory.** The original comparison understated the memory gap because
the TorrentNG executable ran from tmpfs. Use the matched placement
results here for the large warm workload.

| Same-volume repeat | TorrentNG | rTorrent | Paired change | Ratio interval | TorrentNG wins |
| --- | ---: | ---: | ---: | ---: | ---: |
| CPU s/GiB | 1.364 | 3.084 | −49.1% | 0.379–0.612 | 12/12 |
| Throughput MiB/s | 356.76 | 245.94 | +54.1% | 0.960–1.920 | 10/12 |
| Peak PSS MiB | 12.70 | 9.58 | +32.8% | 1.291–1.342 | 0/12 |
| Worst peer p99 ms | 12.43 | 16.38 | −17.1% | 0.385–1.956 | 8/12 |

**High confidence in the direction of CPU and memory on this host.**
The adjusted throughput and latency intervals include parity. Including
connection setup gives a 49.2% CPU saving and 54.7% higher throughput
in the median pair. Both 512 MiB comparisons used the same fixture
and request seeds. They are separate executions of the same workload.

Before the peer connected, median PSS was already 12.51 MiB versus
9.23 MiB. File-backed PSS accounted for approximately 2.95 MiB of
the 3.28 MiB difference. Anonymous RSS differed by 340 KiB. These
figures cover broad categories of mapping. Individual libraries were
not separated. Profiling startup mappings is a higher priority than shrinking the
in-flight block window.

Conditional read-ahead combined a narrow initial budget with wider
hints after a peer returned to the same file regions. A receiver that
read 64 scattered 16 KiB blocks caused TorrentNG to read a median
1 MiB from disk, against 94.5 MiB for rTorrent. On a full cold file,
rTorrent retained a throughput advantage in the fresh paired repeat.
On a shared upload cap, TorrentNG served requests much sooner but spent
more CPU per GiB. The new policy remains **opt-in**.

## Why executable placement changed the memory result

The original trials kept the executable for TorrentNG on tmpfs, the
rTorrent executable on ext4 and the payloads on a separate ext4 volume.
Linux accounts for tmpfs pages separately from ordinary file pages.
The process sampler captured total PSS, anonymous RSS and file PSS.
Its file PSS column alone cannot compare the memory occupied by those
two executables.

A six-round control ran two byte-identical copies of TorrentNG in the
same rotation as rTorrent. All used the cold 96 MiB workload. Both
TorrentNG copies used the conditional policy. Only the executable
location differed between them.

| Executable | PSS before transfer MiB | Peak PSS MiB | Anonymous RSS before transfer KiB |
| --- | ---: | ---: | ---: |
| TorrentNG on tmpfs | 9.84 | 10.16 | 3,258 |
| TorrentNG on ext4 | 12.30 | 12.40 | 3,260 |
| rTorrent on ext4 | 9.12 | 9.39 | 2,944 |

Moving TorrentNG to ext4 raised peak PSS in all six pairs. Median
paired PSS increased 22.0% compared with tmpfs and was 31.2% higher
than rTorrent. Anonymous memory before transfer barely changed.
The difference is already visible before the receiver connects. The
control establishes a placement effect on this machine. It does not
isolate the exact mechanism, such as how many neighboring executable
pages were mapped on a fault.

Use the same-volume results at the top for an installed executable
comparison. The tmpfs results below remain useful for isolating read
policies within one binary.

## Paired repeats with the TorrentNG executable on tmpfs

**Cold CPU wins split six apiece.** On a second fixture, with
new block orders and only two clients, conditional hints used 1.0% more
CPU in the median pair. Throughput fell 16.3% relative to rTorrent,
compared with 0.9% on the first fixture. Including connection setup
gives a 15.1% deficit. TorrentNG won five of twelve speed comparisons.
The CPU and throughput intervals span parity.

Request p99 was 34.8% lower in the median pair and favored TorrentNG in
eleven rounds. Its adjusted ratio interval was 0.385–0.905. PSS was
8.3% higher and lost all twelve comparisons. Median PSS before the
first connection was already 9.90 MiB versus 9.13 MiB. Within a run,
median growth to peak was 0.28 MiB for both. The memory gap in this
case is present before the transfer begins.

The device recorded 506 reads for TorrentNG and 275 for rTorrent.
Process reads by the 4 MiB checkpoint were 85.18 and 96 MiB
respectively. Both ultimately read 96 MiB. The faster first response
and the reduction in disk traffic when a peer leaves early come with
a risk of lower full-file throughput.

| Workload | Client | CPU s/GiB | MiB/s | Peak PSS MiB | Worst peer p99 ms |
| --- | --- | ---: | ---: | ---: | ---: |
| Cold 96 MiB | Conditional | 2.379 | 261.57 | 10.17 | 16.84 |
| | rTorrent | 2.367 | 304.95 | 9.40 | 30.22 |
| Warm 512 MiB | Conditional | 1.248 | 391.43 | 10.40 | 8.59 |
| | rTorrent | 2.831 | 255.18 | 9.54 | 20.33 |
| Shared 16 MiB/s cap | Conditional | 3.645 | 16.10 | 10.61 | 152.45 |
| | rTorrent | 2.414 | 15.98 | 10.06 | 968.49 |

### Large warm file

**High confidence for this workload.** On the resident 512 MiB file the
same executable used 55.8% less CPU per GiB, delivered 46.5% higher
throughput and cut p99 by 44.5% in the median matched round. PSS was
8.8% higher. All four adjusted intervals exclude parity. The throughput
lead was 46.9% when measured from connection setup.

| Metric | Median ratio to rTorrent | Adjusted interval | TorrentNG wins |
| --- | ---: | ---: | ---: |
| CPU s/GiB | 0.442 | 0.291–0.703 | 12/12 |
| Throughput | 1.465 | 1.029–2.020 | 11/12 |
| Peak PSS | 1.088 | 1.077–1.100 | 0/12 |
| Worst peer p99 | 0.555 | 0.278–0.781 | 12/12 |

The large warm case had no device reads at the median. The speed
advantage cannot be attributed to wider cold-file hints. The
[preceding warm repeat](seed-costs-20261215.md#warm-random-reads-from-a-512-mib-file)
also showed a CPU advantage without this policy. The cold-file and
small warm-file controls are reasons to avoid generalizing the
512 MiB result to all seed workloads.

### Four peers sharing a cap

All four pairs favored TorrentNG on p99 and rTorrent on CPU. Median
paired p99 fell 84.6%, CPU rose 41.4% and PSS rose 6.1%. The 0.8%
difference in payload throughput says little about capacity under a cap.
The slowest peer received its first block after a median 35 ms on
TorrentNG and 958 ms on rTorrent. Include the first response when
evaluating how responsive the transfer feels.

Tokio runtime workers used a median 3.44 CPU s/GiB while the disk
workers used 0.20. Process user time was 1.42 CPU s/GiB for TorrentNG
and 0.44 for rTorrent. Kernel time was 2.16 and 1.96 respectively.
These are separately sampled medians. Even eliminating disk worker
CPU entirely would leave substantial work in the runtime.

## Disk cost when a receiver leaves

Each receiver asked for 64 blocks from 64 different pieces, then closed
after [one response](../../certification/reports/seed-reuse-20261215/reuse-1.csv)
or [all 64](../../certification/reports/seed-reuse-20261215/reuse-64.csv).
Each cell is the median process read count across four rotations. We
verified the bytes in each reply.

| Client | 16 KiB consumed | 1 MiB consumed |
| --- | ---: | ---: |
| Exact on miss | 256 KiB | 1,024 KiB |
| Conditional | 256 KiB | 1,024 KiB |
| Fixed wide | 16,384 KiB | 65,536 KiB |
| rTorrent | 18,528 KiB | 96,760 KiB |

The conditional policy used fewer disk bytes than rTorrent and the
fixed wide setting in all eight comparisons against each. With 1 MiB
consumed the process read 1 MiB in three rounds and 1,072 KiB in one.
After a single response it read between 144 KiB and 384 KiB. The peer
had already asked for a full MiB. Concurrent work on other valid requests
and kernel read-ahead can both increase the total beyond one block.

**High confidence on these two patterns.** These sparse probes cannot
measure waste if a previously busy peer disconnects immediately after it
qualifies for a wide read. They provide no evidence for a global cap on
unused reads or for behavior on a spinning disk or NAS.

## Cold file with four clients in rotation

The first twelve rounds used the same TorrentNG executable on tmpfs
for each policy, with stock rTorrent in the rotation. Each client read 96 MiB in total.
The checkpoint counts data read by the sender when the receiver had obtained
4 MiB. Read counts are for the device and can include other activity.

| Client | CPU s/GiB | MiB/s | Peak PSS MiB | p99 ms | First block ms | At checkpoint MiB | Device reads |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Exact on miss | 3.294 | 173.57 | 10.13 | 19.87 | 4.14 | 4.13 | 4,713.5 |
| Conditional | 1.907 | 310.66 | 10.19 | 16.46 | 5.05 | 82.46 | 478 |
| Fixed wide | 1.751 | 393.30 | 10.18 | 12.85 | 6.64 | 90.01 | 363.5 |
| rTorrent | 2.204 | 344.78 | 9.40 | 25.25 | 7.43 | 96.00 | 222.5 |

Against exact miss hints the conditional policy raised median paired
throughput by 71.1% (11 wins) and cut CPU by 25.6% (10 wins). Median
device operations fell by 89.9%. The first block took 28.5% longer in
the median pair. The fixed wide policy still won nine CPU and nine
throughput comparisons against conditional hints. Starting cautiously
has a measurable opportunity cost on a full transfer.

The aggregate medians above obscure some of the round-to-round variation.
Compared directly with rTorrent in the same round, conditional hints used
0.4% more CPU and delivered 0.9% less throughput in the median pair.
Each client won six rounds on each metric. Including the connection
setup, conditional throughput was 0.5% higher. The first block arrived
sooner in eleven rounds. PSS was higher in all twelve. The adjusted
intervals for the CPU, throughput and p99 ratios all span parity.
This is insufficient evidence to declare the two clients equivalent.

### Warm control at the same size

With the whole 96 MiB file resident, no client needed device reads. The
conditional logic still tracked completed frames. In four rounds it lost
all four throughput pairs against rTorrent and three of four CPU pairs
against exact hints. The paired CPU overhead versus exact hints was
26.6%, with throughput down 7.5% and p99 up 49.6%. The sample is too
small to isolate tracking overhead from host scheduling and worker
activity. There is no basis for using the new setting on every warm peer.

| Client | CPU s/GiB | MiB/s | Peak PSS MiB | p99 ms |
| --- | ---: | ---: | ---: | ---: |
| Exact on miss | 1.575 | 363.09 | 10.03 | 5.74 |
| Conditional | 1.883 | 334.33 | 10.17 | 7.75 |
| Fixed wide | 1.254 | 370.97 | 10.21 | 5.61 |
| rTorrent | 1.533 | 540.10 | 9.42 | 4.50 |

## Decision

Keep the new policy opt-in. A receiver leaving early needs a narrow
initial budget. A sustained cold upload benefits from larger reads.
There is no case here for tracking every completed frame of a fully
resident peer. The next experiment should start tracking on the first
confirmed worker cache miss for that peer and file, and reuse the
already resolved spans of completed writes. That avoids repeating the
file map lookup on a hot socket. Compare that change against the same
binary with tracking active from the start.

On the capped path, measure how often the runtime wakes per funded write
and how much user time goes to peer accounting. Preserve the short
first-response time and exercise cancellation and a stalled receiver
under the cap.

For memory, measure file mappings separately for the main executable,
shared libraries and loaded database pages before the first peer connects.
Test a more compact startup code layout on ext4 and check instruction
faults, CPU, first response and peak PSS together. The earlier
[allocation tests](seed-allocations-20261215.md)
separate reductions in heap calls from changes in live process memory.

## Evidence

All three TorrentNG arms used one executable. The new campaigns add
162 verified full transfers carrying 35.9375 GiB and 32 separate partial
transfers. The previous [cost comparison](seed-costs-20261215.md) has
its own data. The executable and request streams changed between studies.
Use the paired arms within each series to judge a setting.

- [All timed sessions](../../certification/reports/seed-reuse-20261215/sessions.csv)
- [Per-client medians](../../certification/reports/seed-reuse-20261215/medians.csv)
- [Matched ratios, win counts and intervals](../../certification/reports/seed-reuse-20261215/comparisons.csv)
- [Thread CPU and context switches](../../certification/reports/seed-reuse-20261215/threads.csv)

The tables show each client's median. Percentage comparisons use the
median of ratios in matched rounds. These quantities need not agree.
The sign intervals target 95% family coverage for four metrics against
the other clients in that series. They assume independent pairs. Four
rounds give no adjusted interval. The tests ran on one host, with one
local device and a synthetic receiver. No part of the trial measures
downloading, torrent startup at scale or public swarm behavior.

## What the policy actually sees

The [peer loop](../../crates/rt-engine/src/torrent_task.rs) records complete
frames accepted by the TCP socket. It cannot prove that the remote
application consumed them. Queueing, partial writes and disk completions
alone cannot qualify a peer.

The opt-in [history](../../crates/rt-engine/src/torrent_task/read_ahead.rs)
holds the last 64 aligned 16 KiB file offsets for a single peer and file.
Each new block counts as a return if another block from the same 1 MiB
region is in that history and the exact block is absent. The slot for
that result expires after 64 more writes. A wide read requires all of
the following at dispatch.

- At least 64 complete full-size blocks for the same file.
- At least eight returns in the last 64 writes and two in the last 16.
- A gap shorter than 250 ms since the previous write.
- An eligible eight-block group after rate admission.

A file change, invalid span, short or unaligned frame, cancellation,
choke or expired idle interval clears the evidence for future groups.
An already scheduled group retains its dispatch decision. The detector
estimates local demand. It cannot identify which page a prior kernel
hint brought into cache.

The [storage worker](../../crates/rt-storage/src/scheduler/scatter.rs)
checks each admitted range with a cache-only read. In the absence of
evidence it advises the requested ranges on actual cache misses.
With evidence it can advise up to 1 MiB per missed aligned region for
that group, merging adjacent and overlapping ranges. It still reads
the exact requested bytes into the admitted frame and checks file
identity. The setting does not increase request, memory or rate limits.

The history is allocated only for eligible v1 TCP peers under
`TNG_STORAGE_SCATTER_PREFETCH=reuse`. The existing mount, worker
and urgency restrictions apply. A peer with no qualifying history
stays on narrow hints. The setting remains experimental.

## Reproduce the comparison

The [build manifest](../../certification/reports/seed-reuse-20261215/builds.json)
includes the measured revisions, executable hashes and layout training.
Use the binary named `reuse` for all three TorrentNG labels. The
[method and host settings](seed-costs-20261215.md#reproduction-and-scope)
match the earlier trial, with a fixed group width added here. Use the
same SHA-256 receiver and stock rTorrent 0.16.28. The older executable
labelled `final` in that trial predates this policy.

| Label | Extra sweep options |
| --- | --- |
| miss | `--scatter miss=8 --miss-prefetch miss` |
| reuse | `--scatter reuse=8 --reuse-prefetch reuse` |
| window | `--scatter window=8 --window-prefetch window` |
| rt | Stock rTorrent |

In [native_seed_sweep.py](../../scripts/native_seed_sweep.py), pass labels
in table order, with `--verify-chunks`, `--one-arena` and `--hybrid-nowait`
for every TorrentNG label. Include `--read-checkpoint-mib 4`. Use case 11
with seed 1052211 and twelve rounds for cold random reads. Use case 13
with seed 1052213 and four rounds for the warm control. Each trial uses
one 96 MiB file on local ext4 and a single receiver on loopback with a
64-request window. Clients rotate through all positions and receive the
same data and order within each round. Both the cold and warm starting
states were checked.

Run [native_seed_sparse.py](../../scripts/native_seed_sparse.py) with
`--compare-reuse --client-cpus 1-4 --repeats 4 --seed 1052248`. Run it
once with `--take 1` and again with `--take 64`. Both use the same 64
requests to separate pieces of a cold 96 MiB file. Include 500 ms after
disconnect in read counters. Later work may be missed.

A second comparison used only `reuse` and `rt` in that order, balancing
first position on fresh fixtures. It repeated cold case 11 with seed
1062211 for twelve rounds and warm case 12 with seed 1062212 for twelve
rounds. The warm file is 512 MiB. Finally it ran four rounds of case 17
with seed 1062217 and no read checkpoint. Four peers each requested 64 MiB
in random order using windows of 32 blocks under a shared 16 MiB/s cap.
The latency number for this case is the worst of the four p99s. Repeats
use the exact same candidate executable and options as the four-client
screen.

The placement check, `pair-placement`, uses case 11, seed 1072211,
six rounds and labels `reuse disk rt`. The disk arm has exactly the
same settings and executable bytes as reuse. It runs from the ext4
payload volume. The final `pair-ext4` check repeats case 12, seed
1062212 and the twelve two-client rounds of `pair-large`. This time
the reuse binary is on the same ext4 volume as rTorrent. The payload
volume stays fixed. All other runs used the TorrentNG executable on
tmpfs. rTorrent always ran from ext4.

The training copy of the program reported six relocation analysis
warnings per BOLT pass, also seen for the preceding two builds. The
ordinary linker matched all 7,781 ranked functions when applying the
order to the uninstrumented executable. Each scored run checked
executable identity, payload and initial file residency. The fixture
checker separately regenerated file contents and sparse response hashes
from the recorded seeds.

The seven Rust suites passed 1,615 tests. The two ignored entries are
described in the [previous checks](seed-costs-20261215.md#correctness-checks).
The Python probes passed 144 tests. Formatting and Clippy with warnings
denied passed.
