# Upload allocations, read cost and executable layout, 16 December 2026

**The experimental Linux link closes most of the memory gap. CPU
under a shared cap remains the problem.** In 12 matched warm transfers
the packed build used less CPU than rTorrent nine times, with close
median speed and memory. In four sustained capped transfers rTorrent
won CPU and memory every time. The packed build delivered much lower
request latency in those same transfers.

Function ordering alone cut post-transfer memory by 36% in a
separate four-way comparison. Confidence in the memory reduction
on this host is high. Moderate confidence that sharing a cap remains a CPU
disadvantage. Low confidence in a reproducible uncapped speed lead.
Keep the ordered, packed build opt-in. Normal Cargo builds do not
automatically get its memory savings.

The current stock build still used 64% more paired CPU and 85%
more peak PSS than rTorrent in eight short capped rounds. It served
the slowest receiver's first block in a median 20 ms versus 1,011 ms.
The default keeps both upload changes for fewer allocations. Their
CPU effect remains uncertain. The packed results below precede the
independent pure v2 compatibility fix.

## Reading the comparison

The timed comparisons cover 162 verified sessions and 45.75 GiB.
All CPU numbers count seconds of daemon CPU per GiB of verified
payload. Lower is better. Tables show separate medians. The text
compares ratios within matched rounds. These estimates can differ
when results vary across launches. PSS is peak sampled proportional
set size in MiB. Worst p99 is the largest receiver-level 99th percentile
of request latency in a session. Payload speed starts with the first
payload sample. Full speed includes connection setup. Both end when
the payload completes. Neither includes starting the daemon.

- **Original** is the daemon from the [previous study](seed-wakes-20261216.md).
- **Ordinary** includes the two upload changes and uses the normal release link.
- **Packed** is the same compiler output linked with a trained symbol order and packed relative relocations.
- **rTorrent** is the same 0.16.28 control throughout.

Within each series, all TorrentNG arms receive the same runtime settings.
The long four-peer test uses a 16-block scatter limit, a 16-frame Linux
receive threshold, overlapping refill, selective wakeups, hybrid
cache-only reads with slow-hit confirmation, demand prefetch, one
glibc arena and scoped verification buffers. The single warm file
adds a one-time attempt to release clean executable pages after startup.
The short stock series has no runtime tuning.

### Four peers sharing a 16 MiB/s limit

Each receiver requested a 64 MiB file through a 32-request window.
Each arm delivered 1 GiB in four independent launches.

| Client | CPU-s/GiB | Payload MiB/s | Full MiB/s | Peak PSS MiB | Worst p99 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Original | 3.396 | 16.10 | 16.09 | 18.01 | 142.13 |
| Ordinary | 4.427 | 16.10 | 16.09 | 18.04 | 156.19 |
| Packed | 3.176 | 16.10 | 16.09 | 10.80 | 146.31 |
| rTorrent | 2.502 | 16.42 | 15.79 | 10.42 | 974.85 |

The ordinary build regressed against the original. It used **23.6%
more paired CPU**, losing three of four rounds. With identical
compiler objects, packing and ordering reduced CPU 26.4% and peak
PSS 40.8% against the ordinary link. Both improvements occurred in
all four pairs. Compared with the original the packed link used
7.1% less CPU in the median pair and 4.1% less in total.

Against rTorrent, packed TorrentNG used **37.0% more paired CPU**
and 4.3% more peak PSS. It lost both metrics in all four rounds.
Worst p99 was 84.8% lower in the median pair. Measured speed moved
from 1.8% lower in the payload window to 2.0% higher including
connection setup. In each comparison the speed wins split two to
two. Short windows can include bursts above the configured limit.
There is no clear sustained speed advantage here.

A CPU breakdown helps explain why fewer wakeups have been
insufficient. Median user CPU was 1.26 versus 0.42 seconds per GiB,
while system CPU was 1.90 versus 2.08. The packed TorrentNG runtime
worker made about 14,836 voluntary switches per GiB against 30,534
for the rTorrent main thread. These are different thread roles, and
the comparisons use process CPU for scoring. The larger remaining
cost is user-space work.

### One uncapped receiver with a warm 512 MiB file

The window was 64 requests. Twelve matched rounds delivered 6 GiB
per client. Packing reduced peak PSS versus the ordinary build in
12/12 pairs, with a median decrease of 41.7%. The ordinary build
used 0.2% more paired CPU than the original, winning six rounds.
It used 3.8% less CPU in total.

| Client | CPU-s/GiB | Payload MiB/s | Full MiB/s | Peak PSS MiB | Worst p99 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Original | 1.324 | 391.72 | 388.47 | 17.08 | 6.45 |
| Ordinary | 1.417 | 410.88 | 407.59 | 17.04 | 6.17 |
| Packed | 1.408 | 383.32 | 380.64 | 9.98 | 6.33 |
| rTorrent | 1.638 | 384.57 | 380.79 | 10.02 | 7.19 |

Packed TorrentNG beat rTorrent on CPU in 9/12 pairs, speed in 6/12
and peak memory in 8/12. It won CPU and speed together six times
and all three in **4 of 12 rounds**. The median paired differences were
−20.0% CPU, −0.2% payload throughput, −1.2% peak PSS and −7.4% worst
p99. Total process CPU was 8.057 versus 9.568 seconds. Summed payload
durations were 15.594 versus 16.409 seconds. Individual large wins
and losses explain why these totals can point a different way from
the median pair.

The sweep's [simultaneous 95% intervals](../../certification/reports/seed-blocks-20261216/intervals.csv)
for the packed client versus rTorrent span −48.3% to +55.2% for CPU,
−50.4% to +207.6% for speed and −3.6% to +1.9% for peak PSS.
The sign intervals assume independent paired rounds and adjust for
multiple comparisons within the series. A shared host can introduce
correlation. These measurements do not establish a general lead or
equivalence. The four-round tests have too few pairs for finite
intervals under this correction.

### Four peers with stock settings

Here each receiver requests 16 MiB. The full 64 MiB is delivered
under the same shared 16 MiB/s cap. The short windows are sensitive
to startup and burst timing. Each row below compares the new
ordinary build with the original in four matched rounds on a fresh
fixture. A negative change in CPU is favorable.

| Series | Upload path | Paired CPU change | CPU wins | Change in summed CPU |
| --- | --- | ---: | ---: | ---: |
| default | Frame change only | +20.6% | 1/4 | +16.5% |
| stock | Both changes | +20.6% | 1/4 | −2.2% |
| tailstock | Both changes plus v2 fix | +35.3% | 1/4 | +33.7% |

Each candidate lost three of its four matched pairs. The v2 fix is
for a different protocol path. None of these timings isolates its
cost. Code placement, the request stream and the scheduling of the
clients can all affect the result.

To test the default decision directly, `ablate` compares two builds
with the v2 fix on the same eight new request streams. Here `before`
is [e6e3eb3](https://github.com/snapetech-org/TorrentNG/commit/e6e3eb318462ad5f53e0b56fcdbcafa56483be3c)
and `after` restores only the two v1 upload files from the original.
Both use the standard Cargo link. The rTorrent control runs in every
round.

| Upload path | CPU-s/GiB | Payload MiB/s | Full MiB/s | Peak PSS MiB | Worst p99 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Both changes | 4.687 | 16.42 | 16.37 | 19.65 | 134.82 |
| Both removed | 4.643 | 16.42 | 16.37 | 19.71 | 141.54 |
| rTorrent | 2.321 | 15.89 | 12.71 | 10.63 | 1,944.09 |

Removing both changes used **4.4% more CPU** in the median pair,
won three of eight comparisons and used 7.6% more CPU in total.
Both builds and the control had their highest CPU cost in round one.
All eight rounds count. The fresh comparison does not reproduce
the earlier apparent penalty from the two changes.

Against rTorrent, the stock daemon with both changes used 63.8%
more paired CPU, 85.1% more peak PSS and delivered 3.4% higher
payload throughput. It won only one of eight CPU comparisons.
The worst receiver p99 was 92.7% lower. Median time to the last
receiver's first block was 20 ms versus 1,011 ms.

### Does the longer tuned workload change that decision?

The `ablatewide` comparison keeps the same two binaries and uses
the four-peer tuned profile for four fresh rounds. Each binary
delivered 1 GiB. This follow-up had no rTorrent arm. Removing the
changes reduced paired CPU by 5.1% and won three rounds. One loss
was large enough to reverse the total. CPU time for equal bytes
rose from 4.089 to 4.218 seconds, a 3.2% increase. The median paired
throughput change was under 0.01%. The removal raised peak PSS by
0.4% and worst p99 by 2.2% in the median pair.

**Decision.** Keep both changes for their measured reduction in
allocation requests. Confidence in a CPU benefit is low. The short
and long comparisons disagree about the median, and removing the
changes increased summed CPU on both workloads. The archive includes
the exact two-file patch and its digest for repeating the comparison.
Ordering and packing stay opt-in. Both the original regressions and
the follow-up belong in any future decision about the default.

The [session records](../../certification/reports/seed-blocks-20261216/sessions.csv),
[separate medians](../../certification/reports/seed-blocks-20261216/medians.csv)
and [paired comparisons](../../certification/reports/seed-blocks-20261216/comparisons.csv)
include the unfavorable runs. Earlier series called `shared`, `warm`
and `default` compare only the first change against the original.
Their `after` label refers to frame preparation alone. In `paced`,
`sustained` and `stock` it refers to the ordinary prototype.

## What the allocation prototype changed

[Frame preparation](https://github.com/snapetech-org/TorrentNG/commit/a87acf8a1cd48d974847a861200d152154485626)
uses the known order of a complete group and a bounded array of rate
lengths. For TCP, the writer prepares up to 16 Piece headers and borrowed
payload slices. A filtered order still refers to the original slots.
An oversized group fails before writing its first frame. Partial sends
retain the existing settlement cursor.

[Read completion](https://github.com/snapetech-org/TorrentNG/commit/0297d45bdf851b1335840f48f326d87c99e2aa51)
keeps a wide read's existing vector of request coordinates through
settlement. It can hand the cleared vector to an immediate refill when
more than eight requests are queued and another wide read is possible.
The payload, memory lease and permits are released before refill. A
peer waiting for more work has no persistent scratch cache. Ordinary
groups keep compact inline coordinates. Tests check both sides of the
eight-block boundary, translated wire coordinates, allocation identity
and a cancellation followed by a one-block refill.

### Did this remove allocations?

Yes, most clearly for the 16-block profile. Each row compares matched
client pairs on the same fixture. Counts are summed inside the payload
windows. A request means a call to malloc, calloc or realloc through
the diagnostic counter. One GiB is 1,024 MiB.

| Series | Change | Profile | Total per arm | Calls before | Calls after | Change | Requested bytes |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| counts | Original to frame change | Tuned | 128 MiB | 6,555 | 5,511 | −15.9% | −0.4% |
| reallocation | Frame change to both | Tuned | 192 MiB | 8,010 | 6,523 | −18.6% | −41.4% |
| cumulative | Original to both | Tuned | 192 MiB | 10,246 | 6,352 | −38.0% | −15.6% |
| compactcount | Original to both | Compact | 192 MiB | 9,193 | 9,241 | +0.5% | −3.0% |
| normalcount | Original to both | Stock | 128 MiB | 7,022 | 6,441 | −8.3% | −35.5% |

The direct comparison of both changes is the one to use. The component
tests used different request seeds. Their percentages cannot be added.
In the direct tuned run, requests for 384 bytes fell from 1,445 to 10
and requests for 1,024 bytes fell from 722 to 58. Size bins include
unrelated daemon calls of the same size. The counter covers the process
and does not assign call sites, count frees or measure live bytes.
The second set of allocation diagnostics ran while build work was
active. They are directional evidence of fewer allocations in the wide
path. No allocation run contributes timing results.

### The first change alone had a cost

The first 42 timed sessions compared the frame change alone with the
original daemon and rTorrent. Its median paired CPU change versus the
original was +13.6% under the long cap, +4.5% on the single warm file
and +20.6% on the short default test. It won just 2/4, 3/6 and 1/4 CPU
pairs respectively. Single-peer speed fell 11.9% in the median pair.
Separate arm medians can give a different impression. In the short
default case the frame build had a lower median CPU value across its
four runs, yet it lost three of four matched comparisons.

## What actually made cache-only reads slow?

The [Linux probe](https://github.com/snapetech-org/TorrentNG/commit/31cbebe069d918b44325b87fab54d0754f097faa)
compares the existing wall timer to the polling thread's CPU clock.
Context switch counts come from that same thread. Samples cover the
synchronous operation, including lease lookup, frame acquisition,
positioned reads, identity checks and completion. They never cross an
await. The CPU interval is slightly wider than the wall interval.
The cost of logging comes afterwards and can affect the next group.

Both diagnostic arms use the same binary. The ordinary cooldown starts
by skipping 16 groups following a slow complete hit. Confirmation skips
one group on the first slow hit. Further consecutive slow hits can
trigger the longer cooldown in both arms. The diagnostic row names
`before` and `after` refer to these two policies only.

| Workload | Policy | Attempts | Skipped | Misses | Slow hits | CPU ≥1 ms | Switched during slow hit |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Capped, 4 peers | Ordinary | 1,873 | 200 | 1 | 12 | 12 | 1 |
| Capped, 4 peers | Confirmation | 1,960 | 108 | 2 | 14 | 13 | 3 |
| Uncapped, 1 peer | Ordinary | 8,114 | 80 | 3 | 5 | 5 | 0 |
| Uncapped, 1 peer | Confirmation | 8,189 | 4 | 1 | 4 | 4 | 0 |

Of 35 complete probes lasting at least 1 ms, 34 also consumed at least
1 ms of thread CPU. Four spanned a switch. The two categories overlap.
These are guest Linux clocks. They cannot isolate every source of host
delay. Confidence is moderate that guest scheduler pauses alone explain
little of the observed slow-hit count. A slow call can still monopolize
the polling thread even with zero physical disk reads. Keep the cooldown
and worker fallback.

Across the two capped pairs with confirmation, synchronous probes
consumed 301 ms of the 514 ms of measured storage-poll CPU. The warm
pairs used 408 ms of 578 ms. Probe CPU is included in storage CPU.
The totals exclude subsequent disk-worker work and include measurement
overhead. Always score with the diagnostic build removed. The separate
smoke pair ran while compiling and is excluded here.

## Why the memory result changed

The [previous comparison](seed-wakes-20261216.md) found that most of the
gap was in file-backed pages. We built one fresh set of release objects
and used LLD to link both the ordinary and the ordered, packed daemon.
The latter places frequently executed functions together and packs
relative relocations using ELF RELR. The comparison measures both
changes together. File size fell from 30,315,560 to 29,103,224 bytes.

Two BOLT partitions each ran the same five training fixtures. Their
merged profile covered 7,639 of 36,604 functions. The linker matched
all 7,714 selected names including aliases. BOLT warned about overlapping
unwind records and six unanalyzed relocations. LLD could not move
three shared-library symbols. The comparison uses freshly linked
binaries. Only the training daemons executed instrumented code.
The [tooling fix](https://github.com/snapetech-org/TorrentNG/commit/9c9cdd9e09d2d3deb2df882b1e0b452de2dc3b68)
covers a versioned Linux symlink that otherwise hides the instrumentation
runtime. The training run used a local path correction. An independent
small executable reproduced that failure and emitted a valid profile
through the fixed driver with the path correction removed.

### Phase samples in MiB

For each client we used three independent launches with fresh, verified
executable copies and a 64 MiB fixture. The TorrentNG links used a
single glibc arena and scoped verification buffers. Each column shows
a separate median. Sampling after serving a file says little about
memory at the busiest point in a transfer.

| Client | Startup PSS | Ready PSS | After serving PSS | Main code after | Libraries after |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ordinary | 15.24 | 17.08 | 17.25 | 11.69 | 0.09 |
| Ordered and packed | 8.66 | 9.61 | 9.72 | 5.44 | 0.09 |
| rTorrent | 9.01 | 9.65 | 9.89 | 1.50 | 6.75 |

On a separate fixture, three more launches per TorrentNG link ran
three authenticated full-file rechecks each. The harness verified
each check using the compatibility API and verified backend bytes
before requesting an upload. All 18 rechecks completed. Post-upload
PSS was 17.54 MiB for ordinary and 12.16 MiB for packed. Median CPU
for all three rechecks within a launch was 393 and 384 ms. The
corresponding elapsed times were 1,015 and 1,025 ms. With only three
pairs, the recheck results provide a functional check and weak evidence
about speed. The rTorrent arm had no repeated rechecks.

### Separate the two linker changes

A fresh 64 MiB fixture and 16 more launches isolate the two effects.
All four executables used identical compiler objects. Each appeared
in each launch position once. The table gives medians across four
rounds, with all columns in MiB of PSS. Main code and other main
mappings are sampled after serving. See the
[memory records](../../certification/reports/seed-blocks-20261216/memory.csv)
under `factor`.

| Link | Startup | Ready | After serving | Main code | Other main mappings |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ordinary | 15.18 | 16.96 | 17.16 | 11.69 | 2.88 |
| Relocation packing only | 13.92 | 15.86 | 16.05 | 11.72 | 1.72 |
| Function ordering only | 9.84 | 10.80 | 10.96 | 5.47 | 2.89 |
| Ordering and packing | 8.72 | 9.73 | 9.87 | 5.50 | 1.71 |

The median paired reduction after serving was **36.2% with ordering
alone**, 6.7% with packing alone and 42.6% together relative to ordinary.
Each saved memory in all four pairs. Ordering reduced the code pages
in use by about 6.2 MiB without changing the ordinary executable's
file size. Packing saved about 1.2 MiB in other mappings. Where the
loader cannot support RELR, the ordered link alone is worth testing.
These phase samples do not measure transfer CPU, peak usage or the
effect on larger libraries.

## Validation and reproduction

The [build record](../../certification/reports/seed-blocks-20261216/builds.json)
identifies the executables, compilers and Git revisions. We used
x86-64 Linux, local ext4, a private loopback swarm, synthetic random
requests, warm file pages, real SHA-256 receiver checks and wall and
process clocks. The daemon ran on CPUs 1–4 and the harness on 5–8.
Each timed series used one byte-verified private executable copy per
arm, prepared with 4 KiB writes. We varied request order between
rounds and matched it across arms within a round. No profiling,
compilation or concurrent benchmark ran during scoring. These tests
say little about public swarms, cold disks, network mounts or VPNs.

The stock builds used Cargo's size-optimized release profile
and the system allocator. Cargo built the ordinary and packed comparison
from the code at
[31cbebe](https://github.com/snapetech-org/TorrentNG/commit/31cbebe069d918b44325b87fab54d0754f097faa)
without the optional diagnostic feature. The earlier second-stage
allocation and control runs used the ordinary release at
[0297d45](https://github.com/snapetech-org/TorrentNG/commit/0297d45bdf851b1335840f48f326d87c99e2aa51).
The baseline executable was built at
[3b77ded](https://github.com/snapetech-org/TorrentNG/commit/3b77ded8400dca975bca5d251b3762fed2d45a18).
The intervening commit before frame preparation changed research files
only. The rTorrent and libtorrent releases were both 0.16.28, built
with GCC 14.2 at `-O2` with debug disabled.

### Functional checks

All 54 live controls passed across the frame change, both changes and
the final packed build. Each ran ten shrinking-window controls, four
stalls and four peer or rate transitions. A receiver that stopped
draining still had at least 3,801,088 bytes queued at the checkpoint
while the other receiver made progress. Both payloads were verified.
The shrinking-window tests include seven cancels per run. They
observed 25, 25 and 11 late replies out of 70 cancels respectively.
The tests permit replies already racing cancellation. This sample
cannot establish an improvement in cancellation. The two live rate
changes per build recorded zero late replies across 96 cancels.
See the [per-scenario results](../../certification/reports/seed-blocks-20261216/controls.csv).

The seven-package Rust suite covered rt-engine, rt-storage,
rt-peer-wire, rt-session, rt-db, rt-api-qbit and torrentngd. With
both upload changes it passed 1,626 tests. With the Linux diagnostics
and mapped-upload features enabled it passed 1,631. Both suites
ignored two tests. These sets overlap. Clippy with warnings denied
passed in both configurations, as did workspace formatting. We
reran the cancellation test with 16-block scatter explicitly enabled
in both configurations. The Python probe, training and reporting suite
passed 157 tests.

The v2 follow-up passed 1,627 tests in the ordinary Rust
configuration with two ignored. Formatting and Clippy passed again.

### A stalled transfer outside the timing corpus

The [follow-up](https://github.com/snapetech-org/TorrentNG/commit/e6e3eb318462ad5f53e0b56fcdbcafa56483be3c)
addresses an independent seeding failure. The local Python tool
assumed the newer file-entry API. Using Debian's libtorrent 2.0.11
file storage API made it possible to exercise the older client and
exposed a second problem in the daemon.

A disposable pure v2 torrent contained 42,000 and 3,300 bytes in two
files with 16 KiB pieces. The older receiver requested full aligned
blocks at both short file tails. A trace against the earlier packed
daemon observed 7,632 reject replies while the download stalled at
32,768 of 45,300 content bytes. The 30-second integration test timed
out with the earlier ordinary daemon as well. The new daemon served
four blocks with zero rejects in the corresponding trace, and the
receiver verified both files byte for byte. The fixture sizes and
request shape were the same, with new random content each run.
The earlier receiver log shows 4,158 rejects for piece 2 and 3,474
for piece 3. The archive includes reply events stripped of peer and
tracker identifiers. These are log counts from a bounded observation
of the retry loop. They do not measure transfer speed.

Only an aligned, full 16 KiB request starting in real data and ending
within the nominal piece can use this compatibility path in a pure
multifile v2 torrent. The daemon reads the verified prefix and
synthesizes zeros for the remaining wire bytes. The file map stays
strict. The entire reply is charged for memory and rate admission.

A direct TCP regression test failed on the old packed daemon and
passed on the fixed release. It checks both exact and padded replies,
an arbitrary overrun and a gap-only request. All 11 tests in
`test_tng_library` and `test_tng_seed` passed separately with libtorrent
2.0.11 on Python 3.13 and 2.1.3 on Python 3.12. Both use local
trackers and disposable fixtures. Reproduce with `TORRENTNGD_BIN`
set to the daemon and the selected bindings installed.

```sh
PYTHONPATH=scripts python3 -m unittest -v test_tng_library test_tng_seed
```

`tailstock`, `ablate` and `ablatewide` measure builds with the v2 fix. The earlier
head-to-head packed scores belong to the exact recorded executable.
The trained function order needs to be generated again on changed code.

The two-file removal used for `ablate` and `ablatewide` also passed
the 11 tests with each binding. Its seven-package Rust test run
passed 1,625 tests with two ignored. Formatting and Clippy passed.
This control remains a comparison patch in the archive.

The accompanying archive includes raw records, executable copy hashes,
the exact function order and manifest, and a standard-library Python
verifier. It rebuilds deterministic fixture digests, checks settings
and validates comparisons against the sweep reporter. Fifteen negative
cases exercise the checks. The logs cannot independently establish
what each receiver observed on the wire.

### Reproduce the opt-in link

To reproduce the prototype use a separate clean checkout at
[9c9cdd9](https://github.com/snapetech-org/TorrentNG/commit/9c9cdd9e09d2d3deb2df882b1e0b452de2dc3b68).
That revision has the same Rust source as the layout trial and adds
the tooling fix. Use a GNU loader supporting
`GLIBC_ABI_DT_RELR`, Rust's bundled LLD, BOLT and its instrumentation
runtime. This is a local experiment. The default build and release
workflow do not select the packed link. Training uses the five
training cases only. The lab saved the linker inputs to allow
replaying the ordinary link and verified it byte for byte. To train
and link in a single Cargo invocation, use a fresh target directory.

```sh
work=$(mktemp -d)
export CARGO_TARGET_DIR="$work/target"
TNG_LAYOUT_PAIR="$work/pair" TNG_LAYOUT_TRAIN_PARTS=2 \
TNG_LAYOUT_BOLT=llvm-bolt-19 TNG_LAYOUT_MERGE=merge-fdata-19 \
TNG_LAYOUT_CPUS=1-4 TNG_LAYOUT_RELR=1 \
cargo rustc --locked --release -p torrentngd --bin torrentngd -- \
  -C linker="$PWD/scripts/seed_layout_pair.py"
```

For the four-way memory check, keep the same pair directory. The
`ordered` output works without enabling the packed relocation option.
The following check includes both RELR outputs and requires it.

```bash
clients=()
for binary in ordinary ordered ordinary-relr ordered-relr; do
  tag="${binary//-/_}"
  clients+=(--client "$tag=torrentngd:$work/pair/$binary"
    --one-arena "$tag" --verify-chunks "$tag")
done
taskset -c 5-8 python3 scripts/native_seed_recheck.py "${clients[@]}" \
  --prepare-executable 4k --client-cpus 1-4 --mib 64 --seed 1211364 \
  --rechecks 0 --repeats 4 --output "$work/factor.jsonl"
```

To compare the two new links against rTorrent, point `RTORRENT` at
the executable and put the output on local storage. This three-arm
example omits the older baseline. The archive driver includes all
four arms and uses checked private copies of the executables.

```bash
flags=()
for label in after packed; do
  flags+=(--one-arena "$label" --verify-chunks "$label"
    --hybrid-nowait "$label" --confirm-slow "$label"
    --demand-prefetch "$label" --scatter "$label=16"
    --next-turn "$label" --overlap-refill "$label" --rcvlowat "$label=16")
done
taskset -c 5-8 python3 scripts/native_seed_sweep.py \
  --client "after=torrentngd:$work/pair/ordinary" \
  --client "packed=torrentngd:$work/pair/ordered-relr" \
  --client "rt=rtorrent:$RTORRENT" "${flags[@]}" \
  --client-cpus 1-4 --os-counters --thread-costs --device-counters \
  --request-timings --vary-requests --case 17 --repeats 4 --seed 1210817 \
  --output "$work/capped.jsonl"
```

For the warm single receiver use case 12, 12 rounds and seed 1210812.
Add `--text-reclaim after --text-reclaim packed --read-checkpoint-mib 4`.
For the default comparison use case 14, four rounds, seed 1210814 and
omit all tuning flags. The diagnostic runs use the
[scatter timing procedure](../seed-efficiency-pipeline.md#distinguishing-slow-scatter-reads-from-scheduler-delays).

## Next experiment

The largest reliable gain came from the link. Keep a reproducible
ordinary control for every ordered build. Compare both old and new
source with and without ordering in the same randomized series.
That separates changes to the upload code from sensitivity to
executable placement. Retain first-block delay and per-peer p99 so
a CPU win cannot hide slower service to a newly joined peer.

For the next CPU change, split synchronous probe cost between lease
and frame acquisition, positioned reads, identity revalidation and
completion accounting. Count expensive calls by group width and run
the same instrumentation on successful probes and misses. Preserve
identity checks, cancellation, charging and cold-worker fallback.
The observed switch counts and slow-hit CPU give little support to
extending a timer or increasing read-ahead again.
