# File-handle CPU and compact Linux seeding, 16 December 2026

**The ordinary link is competitive on warm single-peer uploads. The
compact link brings peak memory close to rTorrent. Neither closes
the four-peer CPU gap.** With four receivers sharing 16 MiB/s for
256 MiB of payload, ordinary TorrentNG used 52.5% more CPU per GiB
than rTorrent in the median pair. The compact build used 68.9% more.
Both finished close to the cap with much lower request latency.

Keep the file-handle simplification for its measured reduction in
lookup work. Keep compact linking and the experimental runtime
options opt-in. Confidence is high in the memory savings on this
machine, moderate in the remaining CPU disadvantage under a shared
cap, and low in a consistent warm speed lead for either link.

## Measured uploads

The comparisons cover 146 verified transfers and 46 GiB of received
payload. Measurements below are separate medians. These tables cover four of the seven scored series. The short case has
six rounds, the longer cap has four and each warm series has eight.
Ordinary and compact use the same revised Rust code. The warm repeat
adds a second copy of the compact binary that skips the startup
request to discard clean executable pages.

| Workload | Client | CPU-s/GiB | MiB/s | Peak PSS MiB | Worst p99 ms |
| --- | --- | ---: | ---: | ---: | ---: |
| Short, stock | Ordinary | 4.303 | 16.42 | 19.746 | 140.48 |
| Short, stock | Compact | 3.461 | 16.42 | 12.291 | 133.58 |
| Short, stock | rTorrent | 2.214 | 15.79 | 10.711 | 1932.52 |
| Longer cap, tuned | Ordinary | 2.838 | 16.10 | 17.670 | 138.85 |
| Longer cap, tuned | Compact | 3.051 | 16.10 | 10.639 | 143.10 |
| Longer cap, tuned | rTorrent | 1.878 | 15.97 | 10.639 | 996.34 |
| Warm, tuned | Ordinary | 1.368 | 426.54 | 17.080 | 6.25 |
| Warm, tuned | Compact | 1.467 | 332.17 | 9.860 | 8.47 |
| Warm, tuned | rTorrent | 1.601 | 405.07 | 9.996 | 8.28 |
| Warm repeat, tuned | Ordinary | 1.414 | 381.03 | 17.055 | 7.22 |
| Warm repeat, tuned | Compact | 1.313 | 439.03 | 9.850 | 6.16 |
| Warm repeat, tuned | Compact, pages kept | 1.484 | 337.80 | 10.309 | 7.62 |
| Warm repeat, tuned | rTorrent | 1.595 | 406.87 | 9.997 | 8.51 |

### Matched differences

Each percentage is the median of the ratios within rounds, minus one.
It can differ from a ratio of medians. Lower CPU cost, memory and
request latency are better. Higher speed is better. CPU wins count
rounds in which the first client spent fewer CPU seconds per GiB.

| Workload | Comparison | CPU | CPU wins | Speed | Peak PSS | Worst p99 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Short, stock | Ordinary vs rTorrent | +126.7% | 0/6 | +4.0% | +84.5% | −92.4% |
| Short, stock | Compact vs rTorrent | +70.3% | 0/6 | +4.0% | +14.6% | −93.1% |
| Short, stock | Compact vs Ordinary | −19.3% | 4/6 | <0.1% change | −37.8% | −4.7% |
| Longer cap, tuned | Ordinary vs rTorrent | +52.5% | 0/4 | +0.8% | +65.5% | −86.1% |
| Longer cap, tuned | Compact vs rTorrent | +68.9% | 0/4 | +0.8% | +1.2% | −85.6% |
| Longer cap, tuned | Compact vs Ordinary | +15.4% | 1/4 | <0.1% change | −39.8% | +3.6% |
| Warm, tuned | Ordinary vs rTorrent | −16.5% | 6/8 | +8.7% | +70.7% | −17.3% |
| Warm, tuned | Compact vs rTorrent | −3.6% | 4/8 | −17.2% | −1.7% | +10.8% |
| Warm, tuned | Compact vs Ordinary | +16.9% | 2/8 | −23.8% | −42.4% | +15.3% |
| Warm repeat, tuned | Ordinary vs rTorrent | −12.9% | 6/8 | −1.4% | +70.8% | −26.5% |
| Warm repeat, tuned | Compact vs rTorrent | −15.0% | 6/8 | +5.6% | −1.7% | −34.2% |
| Warm repeat, tuned | Compact, pages kept vs rTorrent | −14.5% | 7/8 | −8.0% | +3.2% | −12.4% |
| Warm repeat, tuned | Compact vs Ordinary | −0.1% | 4/8 | +10.4% | −42.1% | −12.5% |
| Warm repeat, tuned | Compact, pages kept vs Compact | −4.6% | 5/8 | −18.0% | +4.2% | +36.0% |

## Why the warm result needs both series

The compact build won all four measures together against rTorrent
in **five of eight rounds in the repeat and zero of eight in the
first series**. Speed was the decisive reversal. In the first series
it was slower in every pair, down 17.2% in the median pair. In the
repeat it was faster in five pairs, up 5.6%. Median paired CPU was
3.6% lower in the first series and 15.0% lower in the repeat. Peak
PSS was 1.7% lower in both, with seven wins in each. The same-round
counts are recorded in the final columns of the paired comparisons.

The repeat changed the fixture and added a fourth arm. With the same
compact executable and startup page reclaim switched off, peak PSS
rose 4.2% against reclaim in eight of eight pairs. Keeping those
pages failed to recover speed consistently. The median pair was
18.0% slower with three speed wins. The first series' loss cannot
be attributed to startup page reclaim from these results.

The ordinary link beat rTorrent on CPU in six of eight pairs in each
series. It won CPU and speed together in five pairs and then four.
Peak PSS was about 71% higher in both. All 16 compact versus ordinary
pairs favored the compact build for PSS, by 42.4% and 42.1% in the two
series. Its speed relative to the ordinary link changed from 23.8%
slower to 10.4% faster. The layout is a reliable memory optimization
here. Throughput needs independent replication on another host.

## What changed under the limit

In the short stock comparison the compact link cut peak PSS by
37.8% against the ordinary link in six of six pairs. Median CPU
per GiB fell 19.3% with four wins. On the longer capped workload the
memory savings persisted at 39.8% in all four pairs. CPU went the
other way, rising 15.4% with just one win. **Do not use the short
CPU result to predict longer seeding.**

The two clients had nearly the same separate median peak PSS under
the longer limit. The compact build used slightly less memory than
rTorrent in only one pair. Median file-backed PSS was 6.85 MiB
versus 8.04 MiB, while anonymous memory was 3.79 versus 2.59 MiB.
The per-category peaks need not coincide. Compact linking mainly
addresses file-backed residency. Further heap savings would still help.

Median request p99 at the slowest peer was 143 ms versus 996 ms.
The last peer received its first block in a median 19 ms versus
576 ms. A change that saves CPU by delaying new peers could lose much
of this advantage. Keep these measures alongside CPU and throughput.

### Where the CPU difference remains

The four longer capped pairs show a useful separation.

- The compact build spent 1.44 user CPU seconds per GiB against 0.26 for rTorrent. The matched user-time difference was positive in all four rounds. The separate system-time medians were 1.70 and 1.60 seconds per GiB.
- TorrentNG's runtime workers used a median 2.81 CPU seconds per GiB. Its disk and storage workers accounted for another 0.22. The rTorrent main thread group used 1.88. The samples include work other than the upload itself.
- TorrentNG's runtime worker group recorded 14,642 voluntary context switches per GiB versus 35,708 for the rTorrent main group. Under this tuning a smaller switch count coexisted with higher CPU. The short stock workload had the opposite switch pattern.

The 16-block diagnostic on the same capped workload placed 45.7%
of upload driver CPU inside storage polls. The timed synchronous
read itself was 24.0%. Across those two sessions the limiter also
recorded 4,083 retries on 2,106 grant requests. Credit polling took
10.9% of driver CPU. These counters describe work at different depths.
Do not add the nested measurements.

**Next engineering target, moderate confidence.** Split the remaining
storage poll time into range planning, admission, worker submission,
completion and retry handling. Count repeated per-block work on an
already validated group. Measure the cost of recurring grant polls
separately. Preserve file replacement checks, cold fallback and
cancellation. Compare the resulting change on the longer capped
workload before changing runtime defaults. Another blanket increase
in read width or delay would leave most of the measured CPU unexplained.

## Effect of the handle-cache change alone

| Workload | Comparison | CPU | CPU wins | Speed | Peak PSS | Worst p99 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Short, first | Ordinary vs Previous | +16.5% | 2/6 | −0.1% | −0.2% | +5.0% |
| Short, stock | Ordinary vs Previous | −5.9% | 4/6 | <0.1% change | −0.5% | −4.1% |
| Longer cap | Ordinary vs Previous | −26.7% | 3/4 | <0.1% change | −0.6% | −5.3% |
| Warm | Ordinary vs Previous | +5.3% | 3/6 | −3.4% | <0.1% change | −16.3% |

In the first short comparison the revised daemon used 17.442 CPU
seconds per GiB in one run. The runtime and disk workers recorded
72 involuntary switches in that sample versus one for the prior
daemon in the same round. The sample stays in the data. The total
CPU increase was 64.0% there. A fresh short run with a different
fixture instead recorded 9.6% lower total CPU. The longer tuned cap
favored the revised daemon in three of four pairs. The single
receiver split CPU wins evenly. Confidence in a consistent
end-to-end CPU improvement from this cache change alone is low.

In a separate arm of the first short comparison, enabling only the
cache-only scatter option on the revised daemon reduced median disk
worker CPU from 1.034 to 0.070 seconds per GiB. Process CPU fell
24.8% in the median pair, but remained 90.9% above rTorrent.
Moving work to the caller saves only part of the cost.

## Inside a synchronous read

The [previous study](seed-blocks-20261216.md) found that most slow
cache hits also consumed at least a millisecond of thread CPU. We
[split that measurement](https://github.com/snapetech-org/TorrentNG/commit/cf3490183967d1743dc26324756b104755822e9c)
into five consecutive stages. The four added clock reads are compiled
only with the diagnostic feature and run only with the scatter trace
enabled. Failed or decreasing clocks invalidate a record.

The following percentages use total CPU inside attempted synchronous
reads as the denominator. A blocked worker, the other parts of the
upload driver and groups skipped during cooldown are outside that
denominator. Each row combines two launches. See
[diagnostics.csv](../../certification/reports/seed-lookup-20261216/diagnostics.csv)
and [stages.csv](../../certification/reports/seed-lookup-20261216/stages.csv).

| Workload | Block limit | Attempts | Misses | Skipped | Lease | Frame | Read | Validate | Finish |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Four peers capped | 8 | 3,751 | 1 | 358 | 30.5% | 1.8% | 60.6% | 4.8% | 2.3% |
| Four peers capped | 16 | 1,795 | 0 | 279 | 29.4% | 1.4% | 66.2% | 2.0% | 1.1% |
| Single receiver | 8 | 8,159 | 8 | 35 | 16.4% | 1.0% | 75.7% | 5.5% | 1.4% |
| Single receiver | 16 | 8,161 | 1 | 33 | 19.3% | 1.2% | 71.8% | 6.1% | 1.7% |

The four-peer workload used 16 blocks in 1,753 of the 1,795 attempts
with the larger limit. The single receiver used **eight blocks in
8,157 of 8,161 attempts** at that same limit. Its request window and
read admission still bound the groups. Calling this a direct comparison
between 8 and 16 blocks on the single receiver would be misleading.

The lease interval includes range validation, catalog admission and
the initial pathname check. The read interval includes the positioned
cache-only reads. The next interval accounts for backend work and
checks the path, extent and generation on a full read. The last interval
binds the descriptor and records completion. Short or unsuccessful
attempts include cleanup through return in the last active stage.

On the two capped profiles the entire synchronous read accounted for
20.2% and 24.0% of the measured upload driver CPU. Lease acquisition
accounted for about 6.2% and 7.1% of that driver CPU. The frame pool
was under 0.4% of the driver in each profile. These are observations
with tracing and clock overhead. They do not predict an end-to-end
speedup. The archive also includes the initial 64 MiB diagnostic checks.

## Reducing work in the file-handle cache

A cache hit previously looked up the same path four times. The catalog
pinned the handle, unlocked during the filesystem identity check, then
looked up the entry again to confirm the handle and twice more to
update recency. It also removed and reinserted the newest key on every
hit.

The [revised catalog](https://github.com/snapetech-org/TorrentNG/commit/c6b02cb4e7f1a859d5d885310ab8f7a473271f91)
uses one lookup on either side of the unlocked check. A repeated hit
on the newest entry updates its idle timestamp without changing the
eviction order. An older entry moves its existing shared key to a new
position. If a different descriptor replaced the candidate while
the lock was released, the old observation cannot refresh or remove
the replacement. Path identity, generation checks and worker fallback
remain in effect.

### Isolated lookup results

Each row covers 12 paired launches pinned to one CPU. Each launch
primed the file set, warmed up for 128 iterations, then measured
8,192 operations on the calling thread using Linux scheduler accounting.
The two binaries alternated order within randomized two-round blocks.
No lookup failed across 786,432 measured operations. The first two
columns of numbers are separate medians in nanoseconds per operation.
CPU change uses the median of matched ratios. See
[lookup.csv](../../certification/reports/seed-lookup-20261216/lookup.csv).

| Path | Files | Previous ns | Revised ns | Paired CPU change | Wins |
| --- | ---: | ---: | ---: | ---: | ---: |
| Cache-only lease | 1 | 1,464 | 1,278 | −22.7% | 10/12 |
| Cache-only lease | 32 | 1,701 | 1,465 | −4.2% | 8/12 |
| Ordinary open | 1 | 1,342 | 971 | −21.0% | 12/12 |
| Ordinary open | 32 | 1,928 | 1,438 | −24.9% | 12/12 |

The ordinary operation is the public handle-cache API, including path
normalization and disposal of the caller's reference. The cache-only
operation takes an already normalized path and checks one byte of file
extent. These tests exercise lookup and lease disposal without payload
copies, networking or worker handoffs. Confidence in the ordinary
lookup improvement on this host is high. Confidence in a change of
the same magnitude for a whole transfer is low.

## What the comparisons isolate

The [compact build command](../seed-efficiency-pipeline.md#build-a-compact-local-comparison-on-linux)
links an ordinary daemon and an ordered daemon from the same compiler
objects. Packing relative relocations is optional and was explicitly
enabled here. Both daemons include the pure v2 final-block fix.
The ordinary output is byte-for-byte identical to the standalone
release build of the revised cache. The source, compiler, control
versions, layout and checksums are in [builds.json](../../certification/reports/seed-lookup-20261216/builds.json).

Two separate BOLT 19 instrumentation passes each ran five local
training workloads. None of the scored sessions were used to derive
the order. All 7,707 selected names matched the planning input.
LLD warned it could not move three shared-library symbols, `__floattidf`,
`__udivti3` and `round`. A matched name does not guarantee placement.
Only the freshly linked executables entered the comparisons. The
packed file is 29,101,376 bytes versus 30,313,720 for the ordinary
file. The resident savings are much larger than the change on disk.
The packed binary requires a GNU loader supporting `GLIBC_ABI_DT_RELR`.

### Session design

All timed runs used Linux x86-64 on local ext4. Each series copied
each executable to a private file in 4 KiB writes, synchronized it
and verified its hash. Clients ran on logical CPUs 1–4, receivers
on 5–8. Clients launched one at a time with fresh configurations.
The same generated file and randomized block order were used for
each arm of a round. The order changed between rounds. All files
were warmed before transfer. rTorrent and rakshasa/libtorrent were
both version 0.16.28. DHT was disabled.

- The short test used four receivers, 16 MiB each and 32 requests in flight per receiver. They shared a 16 MiB/s server limit.
- The longer capped test kept that setup and increased each transfer to 64 MiB.
- The single-receiver test used 512 MiB, a 64-request window and a 1,024 MiB/s receiver ceiling without a server cap.
- The tuned settings were a 16-block scatter limit, a 16-frame receive threshold, overlapping refill, selective wakeups, hybrid cache-only reads, confirmation of slow hits, demand prefetch, one glibc arena and scoped verification buffers. Single-receiver runs also requested startup text reclaim, except for the explicit pages-kept control. The two principal links received identical settings.
- The local-only test enabled just the scatter cache-only read path on the revised ordinary daemon. The other arms of that short test used stock runtime settings.

The scores count daemon CPU from first payload to completion. Peak
PSS is the largest sampled proportional set size. The request tail
is the largest of the receiver p99 values. Full-interval columns start
at connection setup and exclude daemon launch. Payload throughput
can slightly exceed the cap over these finite windows. The cap and
different initial pacing make small speed differences a poor measure
of maximum throughput. Kernel user and system ticks are coarser than
the process CPU clock. Thread groups use separate scheduler snapshots
at each boundary. A single thread group may run several different tasks.

The complete [sessions](../../certification/reports/seed-lookup-20261216/sessions.csv),
[medians](../../certification/reports/seed-lookup-20261216/medians.csv),
[paired comparisons](../../certification/reports/seed-lookup-20261216/comparisons.csv)
and [read counters](../../certification/reports/seed-lookup-20261216/reads.csv)
include every scored run. These are small matched samples from one
machine. They measure a warm local upload. Public swarms, cold storage,
many simultaneous torrents and end-user hardware may behave differently.

## Reproduction and verification

From a fresh checkout on a compatible Linux host with LLVM BOLT 19,
its training runtime and Python defusedxml 0.7.1, use a new
directory for each output. Use an installed compatible rTorrent
executable. The [comparison runner](https://github.com/snapetech-org/TorrentNG/commit/19525a7f7cdc277474f2a3b6cdbb7a81066ebbac)
checks the two link hashes. The short run below omits the historical fourth arm.
The evidence archive contains the exact historical series driver.

```sh
python3 scripts/build_compact_seed.py target/my-packed-build \
  --bolt llvm-bolt-19 --merge-fdata merge-fdata-19 --pack-relocations
python3 scripts/compare_compact_seed.py target/my-packed-build \
  --output target/tng-short --rtorrent /usr/bin/rtorrent --repeats 6
python3 scripts/compare_compact_seed.py target/my-packed-build \
  --output target/tng-cap --rtorrent /usr/bin/rtorrent --workload capped --tuned --repeats 4
python3 scripts/compare_compact_seed.py target/my-packed-build \
  --output target/tng-warm --rtorrent /usr/bin/rtorrent --workload warm --tuned --repeats 8
```

The archived measurements also enabled `--device-counters` on an
ext4 device listed in `/proc/diskstats`. These are host-level counters.
They are never attributed exclusively to the client.

The ordinary seven-package Rust run passed 1,630 tests with two
ignored. The earlier diagnostic build passed 1,633 with two ignored.
These runs overlap. Rust formatting and Clippy with warnings denied
passed. The Python measurement and build suites passed 142 tests.
The replay verifier also rejected 27 deliberately damaged observations
or groups. These negative checks are separate from the live tests.

The packed binary passed all 18 [live controls](../../certification/reports/seed-lookup-20261216/controls.csv)
covering stalled receivers, partial input, cancellation, half-close,
late joins, and changing global and torrent-specific limits. Some
refill tests recorded up to six late replies for seven cancellations.
A completed control does not imply that a request already sent can
be withdrawn. The two live rate-change tests each recorded zero
late replies for 48 cancellations.

Two separate Python environments ran the library and seeding suites
against the packed daemon. All 11 cases passed with libtorrent 2.0.11
and all 11 passed with 2.1.3, including v1, hybrid and pure v2 checks
and the final-file boundary regression. These bindings use a different
libtorrent implementation from rTorrent. A separate one-round run
from the extracted Linux comparison kit verified both daemon hashes,
a local rTorrent copy, three payloads and cleanup of the disposable
client directories. This smoke run is excluded from the scored data.
