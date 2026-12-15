# TorrentNG transfer architecture and rTorrent comparison

15 December 2026 · Linux x86-64 · native headless processes · private loopback fixtures

**High confidence in the high-cap batching improvement on this host. TorrentNG has not beaten rTorrent on resource efficiency.** In ten high-cap rounds the revised default daemon used less CPU and delivered more payload than our initial binary every time. It used more CPU and more sampled PSS than rTorrent every time. The biggest remaining deficit was a genuinely binding cap.

The v1 download fix also stopped unnecessary repeat requests in the tested cases. All 63 completed downloads on queue-corrected builds used exactly the expected number of requests. The best measured lead over rTorrent was smoother delivery to four capped receivers. TorrentNG spent substantially more CPU for it.

## Matched seed results

Values are per-client medians. Columns within each cell follow the order **starting TorrentNG / revised TorrentNG / rTorrent**. A MiB is 1,048,576 bytes. CPU is process seconds per GiB of verified payload. The last column uses the median of the per-round ratios, so it can differ from a division of column medians.

| Workload | Rounds | CPU s/GiB | Peak PSS MiB | Payload MiB/s | Revised CPU vs starting |
|---|---:|---:|---:|---:|---:|
| 128 MiB, one peer, 1,024 MiB/s cap | 10 | 5.06 / 2.43 / 1.19 | 21.52 / 21.58 / 10.47 | 39.1 / 329.3 / 365.8 | 0.448× |
| Three peers, 32 MiB each, 16 MiB/s demand each, 128 MiB/s cap | 4 | 7.00 / 4.81 / 2.05 | 20.41 / 20.14 / 11.18 | 47.73 / 47.90 / 47.78 | 0.700× |
| Shuffled, 32 MiB, 16 MiB/s demand, 128 MiB/s cap | 3 | 15.34 / 11.32 / 6.11 | 19.80 / 19.92 / 9.52 | 16.00 / 16.00 / 16.00 | 0.950× |
| 24 MiB, 16 MiB/s demand, 4 MiB/s cap | 3 | 24.64 / 16.27 / 2.17 | 19.69 / 22.62 / 10.45 | 4.07 / 4.07 / 4.00 | 0.863× |
| 128 MiB, one peer, unlimited | 3 | 2.31 / 2.67 / 1.16 | 20.46 / 20.86 / 10.46 | 329.5 / 226.2 / 412.9 | 1.154× |

The ten-round high-cap run reduced prepared storage jobs from 8,192 to a median 1,150. The paired CPU ratio to starting TorrentNG ranged from 0.337 to 0.776 and throughput from 4.37× to 14.24×. Against rTorrent, revised CPU ranged from 1.52× to 2.80×, PSS from 1.81× to 2.22× and throughput from 0.64× to 1.39×. These ranges are also conservative simultaneous sign bounds at 95% for the six comparisons in this run if rounds are independent. This was one shared virtual host on one day. The absolute rate in the fast cases is sensitive to short intervals and host contention.

**Moderate confidence in the remaining direction of work.** With a 4 MiB/s cap, job count fell from 1,536 to 1,285 but all three PSS ratios worsened, by a median 14.9%. Median peak anonymous memory rose from 5.94 to 8.47 MiB. At unlimited speed the throughput ratio spanned 0.53× to 2.60×. There is no reliable unlimited improvement. The shuffled case still made 2,048 prepared jobs for 2,048 blocks. Do not generalize the fast sequential result to those workloads.

For three receivers, pending read sharing joined a median one eligible read. Relative to the same binary with sharing off, its median paired CPU ratio was 1.175, with a range of 0.738 to 1.546. The sampled PSS ratio increased in all four pairs. The evidence supports leaving this experimental path off.

## What happens when bandwidth is scarce

The high-cap benchmark never forces the link to stay at the cap. Its result says how much the previous implementation lost just by turning on the limiter. Test actual contention separately.

In the synchronized test four receivers each requested 16 MiB under one 16 MiB/s cap. Four sessions per client started after all four peers were unchoked. Count every complete 250 ms interval before the first receiver finished.

| Metric | Revised TorrentNG | rTorrent |
|---|---:|---:|
| Intervals with no delivery to any peer | 0 of 60 | 53 of 71 |
| Intervals with at least one idle peer | 0 of 60 | 55 of 71 |
| Median of the worst peer's p99 block latency per session | 298 ms | 1,960 ms |
| Median group payload rate | 16.36 MiB/s | 13.01 MiB/s |
| Median session CPU s/GiB | 14.97 | 1.51 |

**Moderate confidence in a latency advantage for this fixture.** In this test, smoothing delivery cost about ten times as much CPU. A short transfer can consume initial burst credit. Neither client was evaluated for long-term rate accuracy here. The count of empty periods is essential because a fairness index is undefined when all four peers receive nothing.

Two fixed-clock tests changed the cap from 128 to 16 to 128 MiB/s, at the global and torrent levels respectively. A second peer joined 100 ms late. Each sent a cancellation every fourth burst. All four payloads verified. Live joins without a start barrier also completed with four and sixteen peers and pending read sharing enabled. Requiring **sixteen simultaneous unchokes** before sending any demand timed out in a separate test. That admission case remains open.

## Can a short credit wait fix the tight cap?

The first variant gives a single registered sender up to two opportunities to collect credit for adjacent blocks. Each requested sleep is at most 15.625 ms before scheduling delays. No storage worker, reservation or data frame is held during that wait. Cancellation, a peer arriving or a cap change wakes the scheduler. Admission still checks current credit under the rate-tree lock.

With this variant, median prepared jobs fell from 1,256 to 982 at 4 MiB/s. Paired CPU/GiB ranged from 0.50 to 1.41 times the unpaced build over six rounds, with a median of 0.94. The noisy first pair used 122.85 and 61.65 CPU s/GiB respectively. Both are in the evidence. Three further rounds at a high cap and with three peers put the median CPU ratios at 0.71 and 1.33 respectively. These measurements overlapped an independent catalogue import and did not establish a consistent advantage.

The follow-up restricts eligible senders to a single pending group. The group holds at most 1/64 second of full-size blocks and never exceeds eight. A cap too low to support two full blocks in that time keeps ordinary one-block progress. A fast link where a full group takes under 2 ms retains parallel reads. Independent rate changes and any additional registered peer disable the single-group decision as appropriate.

### Binding-cap follow-up

Eight balanced rounds repeated the 24 MiB transfer at 4 MiB/s, without the compiler or catalogue import. The control and one-group arms used the same executable. The first pacing arm used the earlier build. Every run verified its payload. The table reports per-arm medians.

| Arm | CPU s/GiB | Peak PSS MiB | MiB/s | Prepared jobs | Process read calls | Process write calls |
|---|---:|---:|---:|---:|---:|---:|
| Pacing off | 23.04 | 22.16 | 4.06 | 1,247 | 878.5 | 2,520.5 |
| First pacing variant | 22.26 | 21.29 | 4.07 | 1,009 | 687.5 | 1,944.5 |
| One pending group | 22.69 | 20.11 | 4.06 | 384 | 49.5 | 780 |
| rTorrent | 3.16 | 11.05 | 4.00 | — | — | — |

Linux process I/O counters cover all descriptors. Some socket and memory-mapped access paths do not appear as comparable read and write counts, so the table omits the competitor's counts. Use the precise process CPU clock and receiver-verified bytes for the comparison.

Against the same build with pacing disabled, the one-group median paired CPU ratio was 0.874 (range 0.436–4.241). Against the first variant, the one-group median paired CPU ratio was 1.001 (range 0.611–1.881). Against rTorrent, the one-group median paired CPU ratio was 9.384 (range 3.366–11.889). The sample is too small for a finite simultaneous 95% interval across all nine comparisons.

**High confidence in the reduction in storage jobs. Moderate confidence in the memory improvement. Low confidence in a CPU improvement.** The one-group policy lowered PSS in all eight pairs against the same build with pacing off, with a median paired ratio of 0.904. It lowered CPU in five pairs and raised it as much as 4.24 times in another. Median throughput stayed within 0.1% in paired comparisons. The one-group policy stays behind `TNG_UPLOAD_PACED_BATCH=1`. None of the three TorrentNG treatments reached rTorrent's CPU efficiency.

Three additional live and clock-controlled traces on the one-group executable completed with five verified receiver payloads. They covered cancellations and a peer joining 100 ms later. **Correction** — the global 4 → 16 → 4 MiB/s trace checked the stored value without enabling global speed-limit mode. It cannot substantiate a change in delivered rate. The per-torrent 128 → 4 → 128 MiB/s trace also retained a global 128 MiB/s ceiling. Treat the original rate-change rows as integrity checks only. The corrected probe activates global overrides and isolates per-torrent changes from the global cap.

### Where the groups split

Two development builds logged events for identical 12 MiB private transfers. Each single receiver needed 768 blocks. These logs are useful for counting work. Logging changes timing.

| Build | Cap MiB/s | Pacing | Sent groups | One-block groups | Unfunded block occurrences |
|---|---:|---|---:|---:|---:|
| First | 128 | Off | 96 | 0 | 0 |
| First | 4 | Off | 668 | 646 | 405 |
| First | 4 | On | 670 | 640 | 400 |
| Revised | 128 | Off | 96 | 0 | 0 |
| Revised | 4 | Off | 736 | 729 | 485 |
| Revised | 4 | On | 192 | 0 | 0 |

Unfunded requests can be put back in the pending queue. They are counted at each admission attempt. This is distinct from a receiver sending a duplicate network request.

The result is specific to a single sender with one registered peer. In the two-peer diagnostic with a cap change and cancellations, 1,425 of 1,458 sent groups on the revised build still contained one block. The greatest remaining opportunity is to preserve a small amount of prepared work across competing turns without weakening fairness. CPU attribution is required before treating fewer calls as a win.

## Fixing the v1 receiver

The first window change helped v2. On v1, the network could outrun storage. With assembly disabled the receiver wrote each block separately. At 64 active jobs the earlier actor could remove a delivered block from its inbox while unable to start its write. A good final hash could conceal hundreds of repeated requests.

The first fix stopped consuming deliveries when the queue filled. It also fed the instantaneous queue depth into the network window. That second measure consistently slowed long-delay downloads in this fixture. We kept the hard admission limit and removed the extra reduction. The window still responds to actual device backlog.

The following 64 MiB downloads used 4,096 distinct blocks, direct writes, a single private peer and an advertised 512-request queue. Each delay ran twice per executable in opposite orders, without a local compiler. Values are medians. The private seed enforces a minimum response time. Real WAN conditions vary.

| Delay | Starting MiB/s | Queue limit plus window reduction | Final controller MiB/s | Extra requests, start | Extra requests, final |
|---:|---:|---:|---:|---:|---:|
| 20 ms | 30.89 | 31.15 | 30.64 | 63, 711 | 0, 0 |
| 50 ms | 19.60 | 14.65 | 22.03 | 75, 615 | 0, 0 |
| 100 ms | 10.17 | 7.05 | 12.43 | 456, 193 | 0, 0 |

At 100 ms, CPU from start through verification fell from 31.82 to 19.35 s/GiB. At 50 ms, it rose from 15.93 to 17.75. At 20 ms the speed difference was small. **High confidence that these repeated transfers were eliminated here. Moderate confidence in higher throughput at long delay.** Across all 63 completed downloads after the queue fix the peer sent exactly the required number of blocks. All ten runs of the final controller in this group verified with zero excess requests, including the 1 ms, 32-request, hybrid and v2 cases. Five further checks on the binary with optional pacing compiled in also passed without repeats.

For v2, the earlier 32 MiB screen at 1, 20, 50 and 100 ms rose from 83.76, 17.40, 7.58 and 4.06 MiB/s to 93.66, 25.70, 11.45 and 5.66. These individual runs overlapped a build. A 50 ms repeat without a compiler went from 8.20 to 12.05 MiB/s, with the observed maximum increasing from 32 to 101 pending requests. The final controller achieved 12.17 in its 50 ms check. A remote limit of 32 was respected.

### Separate assembly experiment

Three rotated runs at each cap used the first admission fix, 64 MiB of v1 payload and 50 ms minimum delay. A concurrent build makes timing provisional.

| Assembly budget | Median MiB/s | Median CPU s/GiB through completion |
|---:|---:|---:|
| 0 MiB | 17.4 | 21.4 |
| 4 MiB | 21.5 | 10.5 |
| 16 MiB | 22.4 | 8.1 |

All nine hashes matched without extra requests. The 16 MiB budget is promising for machines with spare RAM. Those grants can displace other buffers and real disks may behave differently. The default stays at zero.

## Layout and memory

Four balanced rounds per workload compared ordinary code, profile-guided optimization (PGO), PGO with an instrumented function order, and rTorrent. Each cell shows median CPU s/GiB followed by median sampled peak PSS in MiB.

| Workload | Ordinary | PGO | PGO plus order | rTorrent |
|---|---:|---:|---:|---:|
| High cap, one peer | 2.41 / 20.95 | 2.39 / 18.15 | 2.17 / 13.46 | 0.97 / 10.98 |
| Three peers | 5.23 / 19.78 | 4.94 / 16.29 | 4.52 / 13.41 | 2.28 / 11.14 |

The ordered build used less PSS than ordinary code in all eight pairs. At one peer the paired PSS ratio ranged from 0.587 to 0.695. At three it ranged from 0.664 to 0.684. CPU varied in both directions. Both workloads still exceeded rTorrent on CPU and PSS in every pair. This comparison predates the v1 queue correction. It does not isolate order without PGO.

Ten fresh processes per build sampled the following median PSS in MiB. The PGO planning binary retained relocations. Its identity differs from the PGO speed candidate.

| Phase | Ordinary | PGO planning | Ordered | Ordered anonymous |
|---|---:|---:|---:|---:|
| Startup | 15.34 | 12.60 | 9.79 | 3.29 |
| Seed ready | 19.50 | 16.62 | 12.98 | 5.85 |
| After transfer | 19.59 | 17.00 | 13.19 | 5.85 |

The largest gain came from file-backed pages. At startup the median number of present pages for the main binary fell from 2,520.5 to 1,059. After transfer, anonymous memory was still 5.85 MiB versus 5.91 in the regular build. A separate five-pair screen of the ordered build with anonymous verification frames lowered median PSS from 12.94 to 11.38 MiB at readiness and 13.13 to 12.46 after transfer. These small runs overlapped a build. They do not establish the cost of repeated allocation and release.

Training used Rust 1.100.0 and LLVM 23 profile data. LLVM BOLT 19 supplied function counts for the link order. After resolving a missing local runtime and retrying a resource-exhausted build with two BOLT threads, 5,982 functions had profiles. The linker ignored three external symbols. The same workload corpus defined the five training shapes and distinct validation shapes. Profiles must be rebuilt after engine changes. No local binary or profile was promoted into packaging.

## Mixed use and file layout

Two transfer-only runs and two mixed runs per build used a disposable ext4 volume. The mixed replay adds local reads, a recheck and a move. SHA-256 verified all eight transfers. With the mixed load, the starting and revised builds delivered 11.57 and 12.10 MiB/s. The respective medians of per-run API p99 were 19.42 and 24.53 ms. Read p99 rose from 1.59 to 2.99 ms. One revised read missed the 10 ms target. Each API sample set was small. **Low confidence in any mixed-use improvement.** The evidence does not support claiming a win for a media server.

A separate 64 MiB fixture split across 31 files and a 756 MiB warm tmpfs fixture verified on both clients. They overlapped a build. The large transfer reached 27.96 MiB sampled PSS on TorrentNG and 11.13 on rTorrent. Do not promote the single-run speed ranking. Investigate the multi-file path, which used 5.66 versus 1.26 CPU s/GiB in this diagnostic.

## Restoring a large library

A separate release-binary probe created a fresh private library at each size. It added a single 16 KiB piece per torrent, restarted the daemon, checked the native count, compared every info hash in a full compatibility sync, verified payloads locally and started up to eight seeds. No receivers connected. Each phase waited one second before measuring five idle seconds. Memory is end-of-window process PSS. CPU is percent of a single core. The compatibility sync includes receiving and decoding the response.

| Rows | Active seeds in last phase | Paused / after sync / seeding PSS MiB | Paused / after sync / seeding CPU % | Full sync ms |
|---:|---:|---:|---:|---:|
| 1 | 1 | 16.52 / 17.01 / 18.28 | 0.017 / 0.059 / 0.053 | 3.7 |
| 1,000 | 8 | 22.85 / 24.03 / 25.86 | 0.020 / 0.115 / 0.174 | 37.0 |
| 50,000 | 8 | 192.79 / 188.29 / 201.06 | 0.016 / 0.265 / 0.489 | 2,823.5 |

At 50,000 rows the health endpoint responded after 2.65 s and the native count matched after 4.13 s. Anonymous memory was 182.43 MiB while paused and 189.86 MiB with eight local seeds. The net increase from 1,000 to 50,000 paused entries was about 3.62 KiB of anonymous memory per additional entry. This is an observed slope over those two endpoints. It is not a prediction for torrents with large metadata or active peer sets.

All three counts and sync responses reconciled. **Moderate confidence in the memory diagnosis. Low confidence in timing.** One process was measured per size with separate compiler activity. Shared file residency changed during the run, so a smaller PSS after sync cannot establish that heap usage fell. No competitor underwent this library test.

## What would change the decision

1. **Reduce CPU at a binding rate.** Use the batch counters to separate storage dispatch from wakeups and socket writes. Next test one independently charged, bounded backing range with per-slice grant, cancellation and refund while multiple peers compete. Preserve the current credit-before-read path as the control. Reject a change that increases starvation or p99 delay, or makes credit exceed the live burst budget.
2. **Reduce memory in two different places.** For a small seed, retest ordered builds with and without PGO on the revised engine. Include time to first API response, recheck and first transfer. For large libraries, measure retained allocations by row type, indexes, file paths, warm API state and pending work before changing ownership. Profile-backed code placement cannot remove most of the observed large-library footprint.
3. **Qualify real storage.** Repeat direct and assembled downloads with disk throttling, a 500 ms event stall, slow receivers, short writes, corruption and restarts. Use a disposable test volume on the target LVM/ext4 pool, an NVMe drive and NAS storage. Add physical I/O, seek pressure and playback misses. The current CPU and payload checks do not establish durability after a power loss.
4. **Make the comparison product-wide.** Repeat the mixed replay and many-torrent workload on rTorrent and qBittorrent with the same active subset, caps, encryption, peers and latency. Include several slower peers, a real network and congestion. Collect complete paired runs on two independent hosts and keep every predeclared endpoint and failure. Never multiply separate build and batching percentages to predict an overall result.

Remaining experiments include a matched four-way test of batching and warm reads in the same build, a separate order-only build, a full heap attribution study, and testing file layout and credit limits on physical media. The probes distinguish batch size, admission, sent bytes, process system calls and storage submissions. They cannot yet identify every executor wake, name the precise per-request window constraint, or time every hash and durable write. No multi-GiB sustained run, full hardware qualification or updated qBittorrent comparison was completed in this round.

For a sustained efficiency win, require simultaneous 95% upper bounds below one for both CPU/GiB and peak PSS relative to rTorrent. Require a lower throughput bound of at least 0.98, an upper p99 latency ratio of at most 1.05, and no new stalls, verification errors, rate violations or durability failures. For a speed win require a throughput lower bound above one under unconstrained demand. These are proposed engineering thresholds. When only latency wins, describe it as a latency result.

## What changed

1. The sender now prices the next consecutive requests using their actual wire lengths. It checks the global and torrent buckets, preserves existing waiters and caps the time represented by a grant. Only the first block may borrow credit. It prepares only the funded portion, with a one-block progress path when credit is exhausted. Cancellation and partial writes settle each request independently. One 128 KiB upload group fits its own frame-pool size class.
2. On Linux, an optional warm-cache read can fall back to the storage worker. A separate switch can share the result of an exact read already running on a worker. The table is bounded to 64 keys and 16 followers per key. A path, generation or file identity mismatch prevents reuse. Neither experiment is enabled by default.
3. Download windows can exceed the earlier 128-block v1 and 32-block v2 ceilings after two delivery samples, measured response delay, an explicit remote queue advertisement and a healthy backlog. The absolute per-peer ceiling is 512 blocks. Memory, rate, piece availability and the shared ledger remain authoritative.
4. At 64 active completion jobs, the v1 actor leaves incoming work in the bounded channel or webseed task. It can still select storage completions, commands, disconnects and timers. Network demand still responds to the device backlog. An exceptionally slow disk can still encounter the existing 500 ms peer-event timeout. Exercise that case on real disks before changing the timeout.
5. PGO and link-order training accept an explicit exact Rust version. The new [corpus](../../certification/benchmarks/seed-rate-corpus.json) separates five training and five validation configurations. Neither a local profile nor a reordered binary is shipped as a default.

## Early screening and failed runs

The 51 early verified seed sessions were a development screen. They used an intermediate upload build, a virtual host with concurrent build activity, and two to four paired rounds per configuration. A 128 MiB receiver offered 4,096 MiB/s under a 1,024 MiB/s cap. The buffered candidate used a median 0.410 times starting CPU/GiB and reduced median prepared jobs from 8,192 to 1,041.5. That was a reason to continue testing batching. At three peers, adding cache-only reads to the new buffered path raised the median paired CPU ratio to 1.153. A favorable single-peer result did not transfer reliably. Buffered reads remain the default.

The delayed seed first stopped serving after sending every distinct block once. One early test closed the socket too soon. Another timed out after the receiver needed additional data. Both failures prompted changes to the probe. It now stays connected and serves repeats until verified completion. With direct writes, an early 64 MiB v1 trial requested 4,789 blocks for 4,096 unique blocks. A subsequent run needed three requests even after all distinct blocks had been sent. Supplying a 16 MiB assembly budget avoided repeats in two diagnostic runs. This exposed the direct-write saturation path and motivated a fix that also works with assembly disabled. The default assembly cap remains unchanged. One candidate failed setup when the tracker and API selected the same port. The probe now excludes occupied fixture ports, and the replacement run is recorded separately in `window-confirm`. A failed setup contributes no scored row.

## Reading the results

- Each row of the seed sweep starts a fresh headless process. The common private fixture uses 1 MiB pieces and 16 KiB blocks. Every receiver checks SHA-256. Randomized rotations balance execution position over full blocks. Active process CPU is the Linux process CPU clock from the first received piece block to the last payload sample across all peers, divided by verified GiB. Payload rate includes receiver pacing. Startup, recheck and receiver hashing are outside that interval.
- Memory is process PSS sampled every 125 ms plus a final sample. It includes shared pages in proportion to their sharing. A short peak can escape sampling. Anonymous memory is shown separately. Neither measurement covers the whole machine, socket buffers or every page-cache charge. Storage jobs count prepared-slot allocations plus reuses from fresh metric snapshots. Backend reads and physical I/O are separate quantities.
- The download fixture imposes a **minimum delay per request** on a private loopback seed. Responses can arrive in bursts. Full-send repeats, the peer's observed queue, completion time and the final hash are measured. Hybrid runs use the v1 identity. Download CPU runs from start through observed verification and its high-water mark is RSS. Those values cannot be directly compared with active seed CPU or PSS.
- The fixed-clock replay records lateness when the 64-request window is occupied. It never discards late work to improve the result. Rate changes are confirmed by reading the setting back. That does not prove conformance over every wire interval. A separate live mode replenishes requests on completion.
- Resident-page snapshots read only present bits for the main executable. File offsets are matched against symbols in the exact binary. A page may contain unused code due to prefetch or fault-around. Phase snapshots do not capture all transient allocations.

## Reproduction and scope

This evidence covers local Linux tests. Release qualification is separate. The comparison host was an Intel Xeon Platinum 8370C virtual machine, 9 logical CPUs, Linux 6.18.64, with a disposable ext4 workspace. The paired sweeps allocated CPUs 1–4 to each daemon in turn and 5–8 to the receiver and sampler. The competitor was native rTorrent 0.16.28 with rakshasa/libtorrent 0.16.28 built at `-O2`. TorrentNG used its compact Rust release settings. The default sweeps used no custom allocator, warm-cache override, in-flight sharing or experimental pacing. The CPU ratios are specific to these clients, compiler flags and host.

Use the [pipeline commands](../seed-efficiency-pipeline.md) with the [held-out cases](../../certification/benchmarks/seed-rate-corpus.json). The sweep seed was 20261215. Each client ran once in each paired round. The case numbers correspond to the validation array in order. The 73 main observations comprise 30 one-peer runs, 16 three-peer runs including a fourth sharing arm, and 27 runs across the three other shapes. The separate profile sweep used 32 observations. The two-row syscall check was a harness pilot during compilation. The catalogue, diagnostics and later paced comparisons are separate. The first pacing comparisons ran during an independent library import on CPUs 7–8. The eight-round follow-up began after the import, tests and compilation had ended. That import can slow the receiver even though it runs off the daemon cores. Keep those measurements separate from the earlier comparisons.

| Identifier in the evidence | Source or configuration |
|---|---|
| `baseline` or `start` | [Starting daemon](https://github.com/snapetech-org/TorrentNG/commit/df2aa5a1881b86580eaaf1f1b87a0f69c031933f) |
| `upload` | Intermediate development screen of credit and cache policy. Excluded from the primary comparison. |
| `final` | [First integrated engine](https://github.com/snapetech-org/TorrentNG/commit/a379ce2c0d3bc3c12b7c1ebe5328c7c14ac27262) before the download queue fix. The name predates the additional iterations. |
| `optimized`, `pgo`, `layout` | PGO speed executable, PGO planning executable, and ordered PGO from the same engine source as `final`, respectively. The profile sweep calls the speed executable `pgo`. |
| `drain` or `current` | [First completion queue fix](https://github.com/snapetech-org/TorrentNG/commit/ee0d46b8ff57b0e93d17660982d73c5ea0e0f509). Used in the primary 73-session comparison, including the extra `shared` arm. |
| `refill` | [Final download controller](https://github.com/snapetech-org/TorrentNG/commit/04b0c6d87cf9ed824c1734d4c7ffe6684e98d7fd). Used for the catalogue and the last controller comparison. |
| `paced` | [Optional short refill wait](https://github.com/snapetech-org/TorrentNG/commit/97e830259e8ce657ccc3b41512663a88af4cf601). The plain and paced arms of the first pacing comparison use this same executable. |
| `single` | [Second pacing experiment](https://github.com/snapetech-org/TorrentNG/commit/dc98b61105f6577e186e866d21d2d8aaf31a0e1f). The later sweep labels the earlier paced executable `prior`. |
| `debug` | Development executable with [batch diagnostics](https://github.com/snapetech-org/TorrentNG/commit/af3448657447d53451798e07e39d7fb27b73ee98). The `diagnosed` binary adds one-group pacing. Use counts only. |
| `rt` | Native rTorrent. |

These links identify the corresponding engine revisions. Release candidates were built in isolated trees while unrelated work was being published. For `drain`, `refill` and `paced`, source hashes matched the named commits for the engine, storage and native API. The daemon used the earlier [automation module](https://github.com/snapetech-org/TorrentNG/blob/cfee685bcddea46cb995aca55b5576017617bb00/crates/torrentngd/src/automation.rs). No recurring jobs were configured in the private fixtures. The single-group release experiment applied the pacing change in isolation on top of the earlier paced build. Its source predates the additional batch tracing. The instrumented development builds tested the integration with that tracing. The executable SHA-256 values in the evidence identify precisely what ran. Rebuild and repeat before attributing the numbers to a future release.

### Checks on the changes

On the integrated revision, 795 engine, 374 storage and 137 native API library tests passed. The six Python test suites passed 79 tests. Workspace formatting and engine Clippy with batch diagnostics and warnings denied passed. The earlier diagnostic engine passed 794 tests with instrumentation enabled. Eight private diagnostic runs checked emitted events against verified payloads across both instrumented builds. These checks cover the local engine and tools. Desktop packages, full CI, public swarms and other operating systems were outside this test run.

### Inspect the measurements

- [Executable identities](../../certification/reports/seed-rate-20261215/binaries.json) and [per-run process clocks, memory, payload and storage jobs](../../certification/reports/seed-rate-20261215/seed-results.csv)
- [Receiver trials, excess requests, queue peaks and verified digests](../../certification/reports/seed-rate-20261215/downloads.csv)
- [Synchronized service gaps](../../certification/reports/seed-rate-20261215/fairness.csv) and [per-peer trace results](../../certification/reports/seed-rate-20261215/trace-results.csv)
- [Residency by phase](../../certification/reports/seed-rate-20261215/phase-memory.csv) and [restored libraries](../../certification/reports/seed-rate-20261215/catalogue.csv)
- [Mixed maintenance](../../certification/reports/seed-rate-20261215/mixed-results.csv) and [additional layouts](../../certification/reports/seed-rate-20261215/smoke.csv)
- [Dispatch, credit, preparation and socket group sizes](../../certification/reports/seed-rate-20261215/batch-distribution.csv)

Columns named `peak_pss`, `peak_anon` and `ready_pss` in the seed table use MiB. A blank cell means that measurement was unavailable in that run. Earlier probe versions predate some fields. In the download table `extra` subtracts the number of distinct 16 KiB blocks from all requests. In the timing table, session-wide fields are repeated for each peer. In the batch distribution, the number in each `groups_N` column counts groups of N blocks at that stage. The extra counters apply to the whole session and must not be added across its four stages.
