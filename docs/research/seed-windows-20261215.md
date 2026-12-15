# Serving more upload requests per disk job

15 December 2026 · Linux x86-64 · private loopback seeds

**TorrentNG still needs more CPU and memory than rTorrent.** Its
strongest result was capped delivery to multiple peers. In the two-peer
test it used 33.5% less CPU per GiB than our previous build at the same
throughput. With four simultaneous peers the improvement was inconsistent.
The latest uncapped test lost to rTorrent on throughput in five of six
pairs. Stock rTorrent used about half the measured process memory.

| Decision | Evidence | Confidence |
|---|---|---|
| Keep the automatic 16-block window narrowly scoped | It halved worker submissions under the tested caps. CPU improved most clearly with two peers. Four-peer p99 rose. | High for the work reduction, moderate for the benefit |
| Keep selective wakeups opt-in | The same binary won seven of eight CPU pairs. One run regressed by 38%. | Moderate |
| Keep recent-read sharing opt-in | Cache hits ranged from 1 to 210 with identical starts. The CPU result split four to four. | High |
| Treat the fast single-peer path as unresolved | The first uncapped lead reversed in the final crossover test. | High |

## Which changes paid off

The [source and timer comparison](seed-turns-20261215.md) showed that
rTorrent drains ready messages on a writable connection and keeps a
reference to its current file-backed piece. This experiment separates
amortizing the protocol work from retaining the payload. The comparison
build includes the previous round's optimizations. Its optional slot
expansion stayed off unless a test explicitly requested it.

1. **Drain ready requests together.** V1 accepts a bounded run of requests
   with one connection lock per phase. It stops at control traffic and
   preserves order, duplicate handling and individual obligations. A
   completed group can settle in one lock acquisition and signal once.
   The first screen won three of four capped CPU pairs and five of six
   high-cap pairs. One capped run took 1.70 times the control CPU. The
   four-run absolute median was worse despite the paired wins.
2. **Keep a single TCP write cursor.** Temporary vectors describe the
   remaining header and payload slices. A short write advances the cursor.
   Timeout and error paths still account for complete and partial payloads.
   Tests force one-byte writes across the entire group. With an eight-block
   target the combined changes cost 7.2% more median paired CPU than the
   previous build in the capped screen. Reducing lock traffic alone did
   not settle the question.
3. **Spend existing credit on a larger contiguous read.** For one torrent
   with two through four registered peers the automatic policy can fund
   16 blocks together. Both limits must permit 256 KiB within 15.625 ms.
   A connection may exceed eight live jobs only for one such group while
   otherwise empty. Each block consumes admission. The 64-job process
   ceiling, byte limits and outstanding-request bound stay in force.
   Slow or unbounded links, one peer, multiple active torrents and
   insufficient credit cannot trigger that automatic expansion.
4. **Try short-lived read reuse separately.** Existing verified file
   data can serve another receiver for up to 125 ms on eligible Linux
   filesystems. The retained frame remains charged. Path, handle, extent,
   modification and change times, and the invalidation generation must
   match. A miss uses the regular worker. This mode remains opt-in.

### First isolate the size of a group

Eight balanced rounds used four receivers, 16 MiB each, at a shared
16 MiB/s limit. `double` and `wide` used the **same executable**.
Only `wide` enabled the wider policy. Every client occupied every
position twice. Counts and costs below are independent medians per run.

| Capped screen | CPU s/GiB | MiB/s | Worst peer p99 ms | Prepared jobs | Disk voluntary switches | Runtime voluntary switches |
|---|---:|---:|---:|---:|---:|---:|
| Previous (`prev`) | 4.05 | 16.40 | 266 | 512 | 510 | 2,165 |
| Eight (`double`) | 5.07 | 16.39 | 283 | 512 | 511 | 1,853 |
| Sixteen (`wide`) | 3.51 | 16.39 | 309 | 259.5 | 259 | 1,196 |
| rTorrent (`rt`) | 1.82 | 12.55 | 1,954 | — | — | — |

Sixteen beat eight on CPU in **all eight pairs**, with a median 25.9%
reduction at unchanged delivery. Paired p99 rose 7.9%. Against the previous
build the CPU win count was five of eight. Paired p99 rose 13.7% and
worsened in every pair. Prepared jobs count frame slot allocations plus
reuses. A worker can satisfy a job from read-ahead. Backend operations,
work submissions and context switches measure different things.

For one fast receiver forcing the larger group reduced paired CPU by 22.1%
against `prev` but cost 12.2% of throughput. That is why the default keeps
ordinary admission on that path. See `capped` and `high` in the row files.

## Automatic policy against the previous daemon and rTorrent

In `synced`, eight new rounds repeated the four-peer workload with all
receivers starting at piece zero. In `offset`, four rounds started them at
0, 4, 8 and 12 MiB. Each wrapped around and verified the entire 16 MiB.
`control` is the new default. `recent` is the same binary with the
short-lived cache enabled. PSS is proportional set size after transfer.
Gaps count complete 250 ms intervals with at least one peer receiving
no payload, restricted to the time all peers were active.

| Series | Client | CPU s/GiB | MiB/s | Worst peer p99 ms | PSS MiB | Gaps / intervals |
|---|---|---:|---:|---:|---:|---:|
| Same start | Previous | 3.99 | 16.40 | 269 | 19.95 | 0 / 120 |
| Same start | **New default** | **3.53** | **16.40** | **296** | **19.91** | **0 / 119** |
| Same start | Recent reads | 3.23 | 16.38 | 286 | 20.14 | 0 / 120 |
| Same start | rTorrent | 2.17 | 12.71 | 1,955 | 10.16 | 111 / 133 |
| Different starts | Previous | 5.88 | 16.40 | 289 | 19.93 | 0 / 60 |
| Different starts | **New default** | **4.32** | **16.38** | **307** | **20.24** | **0 / 60** |
| Different starts | Recent reads | 3.35 | 16.39 | 304 | 19.90 | 0 / 59 |
| Different starts | rTorrent | 2.25 | 12.48 | 1,936 | 10.12 | 52 / 64 |

**Why the paired result matters.** With identical starts the default
prepared 260 jobs instead of 512. Median disk voluntary switches fell
from 510 to 259 and runtime voluntary switches from 2,151 to 1,252.
Yet CPU improved in only four pairs out of eight. The median paired
ratio was 1.004, ranging from 0.56 to 1.57. Dividing the overall medians
would imply an 11.6% win. The matched rounds do not support that claim.
Paired p99 rose 14.1%. With different starts, the new default won three
CPU pairs of four, with a median 26.2% reduction and 8.0% higher p99.

Against rTorrent, the new default delivered 29.0% more per second in
the median matched same-start pair, with 84.9% lower worst-peer p99.
It needed **1.77 times the CPU per GiB and 1.96 times the PSS**. All
111 rTorrent gap intervals were silent for every peer in that series.
Initial burst credit and timer phase matter on these short runs. This
is a delivery result under one cap. It says little about maximum speed.

### Did sharing cached bytes help?

With identical starts the eight shared-hit counts were 183, 9, 210,
199, 59, 171, 1 and 137. Median prepared jobs fell to 114. CPU beat
the default in four pairs, for a median ratio of 0.961. With staggered
starts there were **zero shared hits across all four sessions** and yet
the cache variant won all four CPU pairs. Retention changes other cache
behavior and the machine varied across runs. Hit counts alone cannot
explain that result. Keep the cache disabled by default.

### Where the memory gap remains

Median same-start PSS in MiB. Each column uses a separate median.
Library mappings include rTorrent's dynamically linked libtorrent.

| Client | Startup | Ready | After | Anonymous after | Main code | Main non-code | Libraries |
|---|---:|---:|---:|---:|---:|---:|---:|
| Previous | 16.09 | 19.86 | 19.95 | 5.94 | 11.72 | 2.87 | 0.15 |
| New default | 15.51 | 19.68 | 19.91 | 5.94 | 11.61 | 2.87 | 0.15 |
| Recent reads | 15.59 | 19.73 | 20.14 | 6.05 | 11.68 | 2.90 | 0.15 |
| rTorrent | 9.27 | 9.81 | 10.16 | 2.89 | 1.44 | 0.43 | 6.76 |

Almost the whole gap exists before the first payload. The after-transfer
difference in main binary plus library PSS is about 6 MiB. The anonymous
difference is another 3 MiB. The next memory experiment should isolate
startup code and verification allocations before further buffer tuning.

### Two peers at a higher limit

Six `pair32` rounds used two 32 MiB receivers starting 16 MiB apart and
sharing a 32 MiB/s cap. The default beat the previous build on CPU
in all six pairs. Median paired CPU fell **33.5%**. Delivery was unchanged
and paired p99 rose 1.7%. The median preparation count dropped from 512
to 265.5 jobs. The comparison with rTorrent still required 1.55 times
its CPU per GiB and 2.00 times its after-transfer PSS while delivering
1.546 times as many bytes per second in the median pair.

| Client | CPU s/GiB | MiB/s | Worst peer p99 ms | After PSS MiB | Silent intervals / total |
|---|---:|---:|---:|---:|---:|
| Previous | 4.06 | 33.64 | 107 | 19.89 | 0 / 42 |
| New default | 2.53 | 33.63 | 97 | 20.19 | 0 / 42 |
| rTorrent | 1.51 | 21.74 | 1,923 | 10.14 | 60 / 67 |

This answers the question for one faster cap and a different peer count
together. It cannot identify which one drove the larger improvement.

## Single-receiver performance

Six rounds each used the same sequential 128 MiB file with a 64-request
window and 1,024 MiB/s receiver demand. The high cap was 1,024 MiB/s.
The uncapped case omitted the limit. The random series used four rounds,
a 32 MiB file, 32 requests in flight, 16 MiB/s receiver demand and a
128 MiB/s cap. Figures use the payload-only clock.

| Series | Client | CPU s/GiB | MiB/s | Sampled peak PSS MiB | Prepared jobs |
|---|---|---:|---:|---:|---:|
| High cap | Previous | 2.70 | 244.70 | 22.12 | 1,156 |
| High cap | New default | 3.17 | 251.17 | 21.25 | 1,160 |
| High cap | rTorrent | 1.21 | 373.58 | 10.84 | — |
| Uncapped | Previous | 2.46 | 305.57 | 21.62 | 1,093.5 |
| Uncapped | New default | 2.01 | 394.28 | 23.73 | 1,171 |
| Uncapped | rTorrent | 1.32 | 374.47 | 11.01 | — |
| Random | Previous | 6.47 | 15.98 | 20.06 | 2,048 |
| Random | New default | 6.97 | 16.00 | 19.73 | 2,048 |
| Random | rTorrent | 5.09 | 15.96 | 10.22 | — |

- **Uncapped.** The default beat the previous build on throughput
  in six of six pairs and rTorrent in five of six. Median paired
  throughput was 23.8% and 9.1% higher respectively. CPU was 18.5%
  below the previous build but 59.3% above rTorrent. Sampled peak
  PSS was 2.18 times rTorrent's in the median pair.
- **High cap.** The default used 20.0% more paired CPU than the previous
  build for 1.6% more throughput. It lost every CPU and throughput pair
  to rTorrent. Its throughput ranged from 154 to 334 MiB/s. These
  series ran sequentially. The [crossover test](#crossover-test-for-the-single-receiver-discrepancy)
  below compares the settings within rounds on the final binary.
- **Random.** Every 16 KiB block still required its own worker submission.
  The default used 17.2% more paired CPU than the previous build and
  29.3% more than rTorrent. Receiver demand bounded throughput. This case
  needs a path for noncontiguous blocks. Increasing the contiguous
  window cannot help it.

## Checks under a changing workload

For both the default and recent-read variant, four peers transferred
8 MiB each while the global or torrent limit changed at 250 ms and
returned at 875 ms. Torrent-only tests had no global ceiling. Each
middle phase contained one complete 250 ms interval outside the API
calls. These are short activation checks. All units are MiB/s.

| Scope and limit | Default middle | Default restored | Recent middle | Recent restored |
|---|---:|---:|---:|---:|
| Global 4 → 16 → 4 | 16.00 | 4.03 | 16.00 | 4.00 |
| Torrent 4 → 16 → 4 | 16.00 | 4.00 | 15.94 | 4.00 |
| Global 16 → 4 → 16 | 4.00 | 16.00 | 4.00 | 16.11 |
| Torrent 16 → 4 → 16 | 4.00 | 15.99 | 4.00 | 16.00 |

The default and recent modes each verified a four-peer session with 84
extra request/cancel pairs and no late response observed before completion.
They also verified eight receivers with automatic seed slots enabled and
a two-peer run with one preconnected receiver waiting 750 ms before
requesting. In the latter the worst p99 was 281 ms for the default and
266 ms for recent reads. Each of these checks ran once per mode. They
do not establish rates of rare failures.

## One wakeup per turn

The last build keeps the rate indexes intact when a retry has the same
deadline or another owner's change leaves the indexed state unchanged.
The earliest deadline and the existence of an event-only wait still
update independently. A deterministic test repeats these transitions
and retires the owners in a different order.

The scheduling experiment compares this executable in its ordinary
broadcast mode (`plain`) and with `TNG_UPLOAD_TURN_WAKE=next` (`next`).
A funded grant can wake the first eligible request when every remaining
peer is waiting only for a change in service order and each has exactly
one asynchronous owner. The target has a unique request ID. A missing
listener, ambiguous ownership or a timer retains the normal broadcast.
Cancellation, refunds and policy changes keep their existing wakeups.
A regression test observes the waiting tasks directly, verifies which
one received a wakeup, then cancels it and checks the queue drains.

Four rounds per series use the same 16 MiB per peer and shared 16 MiB/s
limit as above. Compare `next` to `plain` to isolate the wake policy.
Together the index change and the added ability to select a listener
change the binary. Comparing separate builds cannot isolate the index
change.

| Series | Client | CPU s/GiB | MiB/s | Worst peer p99 ms | Runtime voluntary switches | After PSS MiB | Gaps / intervals |
|---|---|---:|---:|---:|---:|---:|---:|
| Same start | prev | 5.25 | 16.39 | 271 | 2,014.5 | 19.89 | 0 / 60 |
| Same start | plain | 4.72 | 16.39 | 306 | 1,187.0 | 19.91 | 0 / 60 |
| Same start | next | 3.56 | 16.39 | 295 | 1,203.5 | 20.21 | 0 / 60 |
| Same start | rt | 1.43 | 12.71 | 1,974 | — | 10.08 | 52 / 63 |
| Different starts | plain | 5.73 | 16.40 | 295 | 1,215.5 | 19.82 | 0 / 60 |
| Different starts | next | 3.78 | 16.38 | 293 | 1,242.5 | 20.09 | 0 / 60 |

The selective signal won all four same-start pairs and three of four
different-start pairs on CPU. The median paired reduction was **21.0%**
and **31.7%** respectively. Median paired throughput ratios were 1.001
and 0.998. Worst-peer p99 ratios were 0.968 and 1.010. Runtime thread CPU
fell in seven pairs, although voluntary switches increased slightly in
both medians. Waking fewer tasks need not change the number of times
the underlying runtime thread sleeps.

**Keep this opt-in.** The highest different-start CPU ratio was 1.381.
Paired PSS rose by 0.8% with identical starts and by 1.7% with different
starts. There are only four observations per comparison. Confidence is
moderate in a benefit here and low in its size on a busy host. The
experiment has not established a general gain over the previous daemon.

In this last same-start series the default (`plain`) used **3.51 times**
rTorrent's CPU per GiB in the median matched pair. The selective mode
used **2.94 times**. Both delivered about 29% more per second. The
competitor's median CPU cost also changed substantially between series.
Keep these comparisons separate from `synced`. There is no stable
single multiplier for all hosts or even for successive groups on this host.

Additional `next` sessions followed the 16 → 4 → 16 MiB/s global
limit change, delivering 4.00 and then 16.14 MiB/s in complete intervals.
All four copies verified after 84 additional request/cancel pairs with
no observed late replies. A separate four-peer trace delayed the last
receiver's first request by 750 ms. Worst-peer p99 was 265 ms.

## Crossover test for the single-receiver discrepancy

The last test uses **one fixture for both settings in every round**.
It compares the previous build (`prev`), the last default build
(`plain`) and stock rTorrent. Every combination of client and cap
occupies every execution position once. Pairing orders with their
reverse balances which member of each pair runs first. CPU and speed
ratios below divide high cap by uncapped **on the same client**.
The high ceiling is 1,024 MiB/s. Each run uses a fresh process, one
128 MiB transfer, a 64-request window and first-to-last payload timing.

| Client | High cap CPU s/GiB | Uncapped CPU s/GiB | Paired CPU ratio | High cap MiB/s | Uncapped MiB/s | Paired speed ratio |
|---|---:|---:|---:|---:|---:|---:|
| prev | 2.36 | 2.25 | 1.062 | 286.21 | 311.03 | 0.970 |
| plain | 2.15 | 2.18 | 0.956 | 243.28 | 286.05 | 0.917 |
| rt | 1.24 | 1.21 | 1.094 | 269.44 | 336.68 | 0.886 |

The earlier unlimited advantage **did not repeat**. Against stock rTorrent,
the last default was 15.2% slower uncapped in the median pair and lost
five of six throughput pairs. It used 1.94 times the CPU per GiB and
1.88 times the sampled peak PSS. With the high ceiling the default
delivered 5.5% more per second in the median pair but used 1.80 times
the CPU and 2.03 times the sampled peak PSS. Relative speed at the high
ceiling ranged from 0.663 to 1.087 times rTorrent.

Against the previous build the last default used 14.0% less paired CPU
with the high ceiling at a 14.1% throughput cost. Uncapped it used 5.0%
more CPU for 4.3% less throughput. Sampled peak PSS improved in 11 of
the 12 pairs. The high-ceiling to uncapped throughput ratio on the last
default ranged from 0.56 to 1.49 and went in each direction three times.
The data do not establish a consistent limiter penalty or a fast-link win.
Confidence is high in the remaining resource gap. Confidence in small
speed differences is low.

Across all series the archive contains **275 verified process sessions,
684 receiver copies and 23.546875 GiB**. Each count includes the initial
screens and individual stress checks. Only the matched rounds in each
series contribute to its performance comparison.

## Priorities after this run

1. **Amortize scattered reads. High confidence in the problem.** In the
   random workload there were 2,048 jobs for 2,048 blocks. Prototype
   dispatching a bounded list of validated ranges to one worker on an
   already-open file. Reuse a single file lease while preserving the
   exact reads, order, cancellation and credit of each block. Measure
   borrowed memory, physical reads and tail latency on SSD and rotating
   media. Avoid reading entire gaps between distant requests.
2. **Reduce the resident executable and startup allocations. High
   confidence in the attribution.** Repeat same-object code placement
   with a fresh profile built for the shipping revision. Separate
   post-verification anonymous pages from file-backed code and confirm
   restored large libraries still start quickly.
3. **Protect latency. Moderate confidence.** The wider group pays off
   most clearly with two capped receivers. Compare a lower target after
   a long wait against fixed eight and sixteen on one binary. Include
   mixed rates, peer churn, independent torrents and a real network.
   Keep CPU per GiB, delivery gaps, request p99 and PSS in the same
   decision. A faster short burst alone is insufficient.

## How to inspect or repeat the comparison

- [Build fingerprints](../../certification/reports/seed-windows-20261215/binaries.json)
- [Live sessions](../../certification/reports/seed-windows-20261215/live.csv)
- [First-to-last payload sweeps](../../certification/reports/seed-windows-20261215/payload.csv)
- [Limit, cancellation, slot and delayed-request checks](../../certification/reports/seed-windows-20261215/checks.csv)
- [Runtime settings and opt-outs](../seed-efficiency-pipeline.md)

The binaries share source baseline `7d52fe70` with the same locked
release toolchain and only the overlays listed in the fingerprints.
The previous binary matches the earlier `slot_trial` SHA-256. The
competitor was stock rTorrent 0.16.28 with the same Rakshasa libtorrent
as the [timer study](seed-turns-20261215.md). This isolates the transfer
changes from concurrent work on other parts of main. Integrated Rust
tests used the project working tree. Timing results belong to the
recorded binaries. They are not certification results for a shipping build.

The benchmark started fresh processes and kept the client on CPUs 1–4
and the receivers on 5–8. Live fixtures used tmpfs. Payload-only sweep
fixtures used the workspace volume. CPU is Linux process CPU normalized
by verified receiver bytes. Live timing begins before launching receiver
work after the initial connections and ends when the jobs finish.
Live throughput divides delivered bytes by the slowest receiver time.
Worst-peer p99 takes the maximum of individual request p99 values.
Payload sweeps time the first through last payload with 125 ms memory
sampling. Keep these clocks and memory definitions separate. PSS does
not include all kernel page cache, socket buffers or system memory cost.

Compare clients **within** series and round. Table entries are medians
of individual runs. Relative effects are medians of round-by-round
ratios. Each position was rotated. Short runs and CPU noise limit
inference. Raw process `syscr` and `syscw` counters cover Linux-accounted
read/write calls. A zero counter does not rule out socket activity.
An early invocation rejected `--os-counters` during a checkout update
before a transfer started. All completed timed observations were retained.
The later comparisons ran from frozen script copies.

For the main live case, set `daemon` and `scratch` to absolute paths.
Use `--rtorrent` with the competing executable. Use separate invocations
for `--recent` and `--spread-pieces`. Apply the layout option to all
clients in that comparison. Substitute `--peers 2 --mib 32 --limit 32`
and `--spread-pieces` for `pair32`.

```sh
taskset -c 5-8 python3 scripts/native_seed_trace.py "$daemon" "$scratch" \
  --client-cpus 1-4 --thread-costs --mode live --ready-together \
  --os-counters --pages --peers 4 --mib 16 --limit 16 --label control

taskset -c 5-8 python3 scripts/native_seed_sweep.py \
  --client "prev=torrentngd:$previous" --client "plain=torrentngd:$latest" \
  --client "rt=rtorrent:$rtorrent" --case 1 --case 5 --interleave-limits --repeats 6 \
  --client-cpus 1-4 --thread-costs --os-counters --output fast.jsonl
```

For the final crossover, set `latest` to the last measured daemon. To
repeat the separate sweeps, omit `--interleave-limits` and use the
`control` binary. Use `--case 3 --repeats 4` for the random screen. To
repeat the wakeup experiment use the live command on `latest` with
`--next-turn` on the `next` label only.

For reproducible inputs, the raw evidence archive `TorrentNG-Seed-Windows.zip`
contains one complete source overlay per measured TorrentNG binary,
raw JSON lines, checked comparison summaries and SHA-256 checksums.
Each overlay applies independently to the common source commit.

The integrated run passed 138 native API, 816 engine, 20 peer-manager
and 384 storage tests. The final scheduler run passed all 820 engine
tests, including four new checks. Two feature-specific mapped-upload
checks and all 91 measurement-tool tests passed. Formatting and Clippy
with warnings denied passed for the checked sources, including the
engine's mapped-storage and diagnostic feature combination. One initial
test tried to observe a notification with a newly created listener.
The corrected test registers independent task wakers before the grant.
