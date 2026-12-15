# Reducing seed memory without hiding upload stalls

15 December 2026 · Linux x86-64 · private TCP loopback

**rTorrent still leads on CPU and throughput in the direct random-read
tests.** Confidence is high that placement and relocation packing cut
TorrentNG's process memory on this machine. Confidence is low in
a general resource advantage over rTorrent.

The lowest-memory random rematch arm came within 1.1% of rTorrent on median
paired peak proportional set size (PSS) during random transfers. It
used 17.1% more CPU per GiB and delivered 12.3% less throughput.
It combined a new linker order, packed relative relocations, two
glibc arenas and scoped anonymous verification buffers.

**The final policy keeps vector buffers by default.** The initial
candidate enabled scoped verification mappings on Linux. They reduced
memory in every repeated same-binary random pair, but the follow-up
found longer p99 waits in 13 of 16 pairs. The scope-limited path is now
opt-in. The linker and allocator options also remain experiments.
No published release or system allocator settings were changed.

## The verification buffer experiment

The [storage change](https://github.com/snapetech-org/TorrentNG/commit/403086c33db30def4e31e98de7bf9f55aa4271be) applies to
1 MiB scheduled recheck reads while a verifier is active. The existing
pool keeps at most two idle anonymous mappings across all verifiers,
charges them to the same frame cap and evicts them under pressure. The
last verification scope drops idle mappings. A read still owned by
another task or a byte slice stays valid until its last owner releases it.

Smaller pieces, short final chunks, writes, uploads, moves and non-Linux
builds keep the previous backing. If an automatic allocation cannot map
exactly, the vector fallback reuses the existing reservation.
`TNG_STORAGE_ANON_LARGE_FRAMES=0` restores vector backing. The legacy
`1` still selects the broader experimental mode. Only `auto` selects
the new scoped policy on current main. The scratch mappings are
private and anonymous. They never map the payload file.

### A repeated recheck test

Nine randomized rotations used three arms. Each of the 27 fresh
processes loaded a 96 MiB torrent with 1 MiB pieces, performed five
additional full rechecks and served the file in random request order.
All 135 commanded rechecks accounted for exactly 480 MiB in 480
backend reads per process. All 27 final payload hashes matched.

| Median per process | Previous | Vectors | Scoped |
|---|---:|---:|---:|
| Ready PSS (MiB) | 19.82 | 19.77 | 17.72 |
| PSS after five rechecks (MiB) | 20.13 | 20.14 | 18.11 |
| PSS after upload (MiB) | 20.34 | 20.39 | 18.47 |
| Anonymous after upload (MiB) | 6.18 | 6.19 | 4.34 |
| Minor faults per recheck | 9.6 | 10.0 | 265.8 |
| CPU ms per recheck | 205.7 | 224.9 | 200.7 |
| Wall ms per recheck | 390.5 | 405.9 | 389.6 |

**Confidence is high in the memory saving here.** In the same executable
the median paired saving was 2.03 MiB at readiness, 1.98 MiB after five
rechecks and 1.88 MiB after upload. All nine pairs improved at each
measurement. The first writes to the next anonymous mapping incur minor
page faults. The extra 256 minor faults per pass are roughly one 1 MiB
buffer on this 4 KiB page host.

**Confidence is low in a speed difference.** The scoped arm used 6.4%
less CPU per recheck in the median same-binary pair. It won six CPU
pairs and five wall-time pairs. Individual two-sided 95% sign intervals
for the ratios spanned 0.71–1.28 and 0.59–1.51 respectively. Each round
uses the mean of its five passes. The 135 passes are not independent
trials. Status publication and local API polling contribute to both costs.

The [probe](../../scripts/native_seed_recheck.py) excludes fixture creation
and initial add from these recheck clocks. A queued recheck can initially
return the old seeding state. The probe waits for process read activity
at least as large as the file, checks the matching hash, completion and
seeding state, and independently verifies the cumulative backend byte
increase before uploading. The process activity includes unrelated reads.
The backend check is the separate control for that ambiguity.

## Shrinking the pages needed to serve a peer

This comparison used the same optimized objects for every new layout.
There was no compiler PGO. A separate relocation-bearing link supplied
the input to LLVM BOLT 19. Its full instrumentation exceeded the memory
available in the lab. Splitting the function list by address let two
instrumented binaries run all five training cases each. Their function
descriptor counts were 17,635 and 17,622, matching the 35,257 reported
by the unfinished full run in aggregate. This count cannot establish
identical dynamic behavior. Partitioning can change timing and call
information.

The merged profile covered 7,610 of 36,523 functions. BOLT generated
a CDSort order. LLD matched 7,683 ranked symbol names, including aliases.
It also warned that it could not order three shared symbols. BOLT
reported six unanalyzed relocations and overlapping unwind records in
assembly. These are limitations on profiling coverage. The comparison
executables are fresh linker outputs. No BOLT rewrite is installed.

The [paired linker](../../scripts/seed_layout_pair.py) now verifies the
relocation-link hash and all ranked names before accepting an exact
order. Its separate format is rejected by the PGO validation path.
Replaying the saved objects reproduced the ordinary, planner, ordered
and both packed ELF hashes. All use the same compiler flags.

| Median PSS (MiB) | Startup | Ready | After upload | Main code after upload |
|---|---:|---:|---:|---:|
| Previous default | 15.72 | 19.94 | 20.10 | 11.82 |
| Scoped | 15.72 | 17.74 | 18.09 | 11.72 |
| Ordered | 10.33 | 11.35 | 11.66 | 5.29 |
| rTorrent | 9.30 | 9.85 | 10.18 | 1.44 |

These four rotations used 64 MiB files. rTorrent also had about
6.8 MiB in shared libraries. Comparing just the main executables
would miss most of its footprint. The ordered link saved 6.35 MiB
of process PSS after upload in the median pair against the scoped arm.

### Packing the relative relocations

The ordered executable still had 1,224,480 bytes of dynamic RELA
entries. The GNU linker option `-z pack-relative-relocs` reduced
this to 4,152 bytes of RELA and 11,696 bytes of RELR, with a
1,208,248-byte reduction in total executable size. Adding safe
identical-code folding produced a byte-identical packed binary.

A separate four-round trial used a new file and order. These
results keep the executable change separate from the glibc setting.

| Median PSS (MiB) | Startup | Ready | After upload |
|---|---:|---:|---:|
| Ordered | 10.34 | 11.38 | 11.81 |
| Ordered with RELR | 9.21 | 10.16 | 10.46 |
| Ordered with RELR and two glibc arenas | 8.95 | 9.87 | 9.99 |
| rTorrent | 9.26 | 9.83 | 10.10 |

The last TorrentNG arm used less PSS after upload than rTorrent in
four of four rounds. Its anonymous memory still exceeded rTorrent's
by about 0.73 MiB. A post-transfer snapshot cannot establish peak
memory, CPU efficiency or speed.

## What happened during transfers

The table gives medians for separate process measurements. The
worst-peer p99 is the largest per-receiver request-to-completion
p99 in each session and includes receiver pacing. Throughput is
verified MiB divided by payload time. A short rate-limited transfer
can start with burst credit.

| Workload | Client | CPU s/GiB | MiB/s | Worst p99 ms | Peak PSS MiB |
|---|---|---:|---:|---:|---:|
| Random, 12 rounds | Previous | 2.35 | 300 | 10.43 | 19.98 |
| | Scoped | 2.49 | 285 | 12.25 | 18.13 |
| | Ordered | 2.49 | 270 | 9.61 | 11.76 |
| | rTorrent | 1.74 | 427 | 6.21 | 10.22 |
| Random rematch, 12 rounds | Ordered | 2.03 | 342 | 9.85 | 11.65 |
| | Ordered with RELR | 2.16 | 316 | 11.68 | 10.43 |
| | Ordered with RELR and two arenas | 2.03 | 333 | 7.46 | 10.08 |
| | rTorrent | 1.86 | 412 | 8.51 | 10.17 |
| Sequential, 8 rounds | Previous | 2.21 | 291 | 11.01 | 20.52 |
| | Scoped | 2.10 | 382 | 9.08 | 22.60 |
| | Ordered | 2.11 | 373 | 6.97 | 15.68 |
| | rTorrent | 1.23 | 440 | 5.93 | 10.75 |
| Four receivers at 16 MiB/s, 4 rounds | Previous | 4.63 | 16.39 | 141 | 19.92 |
| | Scoped | 5.63 | 16.40 | 150 | 18.63 |
| | Ordered | 5.72 | 16.39 | 147 | 12.23 |
| | rTorrent | 2.42 | 15.85 | 1,927 | 10.73 |

**The random rematch did not establish a win.** The packed, two-arena
arm won five memory pairs and two CPU pairs against rTorrent. The
paired median peak PSS ratio was 1.011, even though the ratio of
separate medians favors TorrentNG. The pairing keeps runs with nearby
host conditions together. The corresponding CPU ratio was 1.171 and
the throughput ratio 0.877. Simultaneous 95% sign intervals were
0.956–1.166 for PSS, 0.889–1.362 for CPU and 0.505–1.108 for
throughput. These intervals allow losses and gains. They cannot
establish equivalence.

The same ordered arm's paired CPU premium against rTorrent moved
from 32.4% in the first random screen to 6.0% in the rematch.
Keep the two screens separate. The four-receiver cap showed a
91.7% shorter worst-peer p99 in the median ordered pair but 153.4%
more CPU per GiB. The cap screen is small. Its rate and latency
tradeoff is worth preserving when testing cheaper wakeups.

## Checking for regressions

A separate same-binary control compared scoped verification frames
with vectors, changing only the frame policy. The first 12 random
pairs showed 9.0% lower median paired peak PSS, 12.7% lower CPU,
9.3% less throughput and a 52.4% longer worst-peer p99. On a new
fixture, the following 16 pairs showed 9.5% lower peak PSS, 2.3% lower
CPU, 5.7% less throughput and a 78.8% longer p99. The median absolute
p99 difference was 6.60 ms. The individual 95% sign interval for
the p99 ratio was 1.05–3.13. The four-metric simultaneous interval
was 0.96–3.37. The risk repeated but its size remains uncertain.

The latency risk and absence of a stable CPU win outweigh the memory
benefit for an unconditional default. Use `TNG_STORAGE_ANON_LARGE_FRAMES=auto`
only for a deliberate trial. Set `0` to compare against vectors even
on the intermediate candidate. Unset restores the final default.

### Sequential cache pressure

The first sequential screen gained memory before the first request but
the peak was 9.6% higher in the median candidate pair against the
previous build. A fresh seven-arm test reversed that peak comparison
to 5.3% lower. Compared with vectors in the same executable the
candidate used 2.4% less median paired peak PSS but delivered 26.6%
less throughput. The cost of a transfer depends on what the cache
still owns as well as what the allocator retains.

The seven-arm test also varied `storage.peer_read_cache_bytes` between
the existing 8 MiB budget and 1 MiB. At the final refresh on the
ordinary scoped build, median global cache backing fell from 1.50 MiB
to 0.0625 MiB. Independently the frame pool retained 1.625 MiB in both
arms. A single snapshot after serving the file cannot reconstruct the
time of the peak.

On that build the lower budget used less CPU in all seven pairs,
down 28.0% in the median pair. Throughput rose 25.3% and peak PSS
fell 3.9%. Applying the same limit to the packed, two-arena variant
lowered PSS 9.0% but throughput also fell 9.3%. The smaller budget
is not a generally validated replacement.

**The CPU gain failed replication.** A new 12-pair two-arm comparison
used the ordinary scoped build throughout. The 1 MiB budget now used
13.2% more CPU per GiB, delivered 2.9% less throughput and had 59.4%
longer p99 in the median pair. It saved 2.49 MiB of peak PSS in the
median pair. The final median payload still in the cache was 0.25 MiB
versus 2.50 MiB. These results support keeping the 8 MiB default.
There is no basis here for promising a speedup from shrinking the cache.

## Final comparison with the restored vector policy

The last eight random-read rotations forced vectors in every
TorrentNG arm and left glibc arenas untouched. These arms share the
same optimized objects. These results isolate link placement and
packing from the latency risk of scoped frames.

| Client | CPU s/GiB | MiB/s | Worst p99 ms | Peak PSS MiB |
|---|---:|---:|---:|---:|
| Ordinary | 2.70 | 313.71 | 7.91 | 19.84 |
| RELR only | 3.05 | 286.96 | 9.43 | 18.78 |
| Ordered with RELR | 2.85 | 290.69 | 8.45 | 12.21 |
| rTorrent | 2.29 | 378.86 | 6.17 | 8.32 |

Relative to ordinary linking, the ordered RELR build used less peak
PSS in 8 of 8 pairs. The median paired changes were -38.4% for
peak PSS, -6.1% for CPU per GiB, -3.0% for throughput and
+8.0% for p99. RELR alone changed peak PSS by -5.5%.
Against rTorrent in these same rounds, ordered RELR changed PSS
by +46.6%, CPU per GiB by +0.7% and throughput by -19.7%.

PSS apportions shared code among the processes mapping it. The
rTorrent PSS baseline moved between screens on this shared host.
Only use the rTorrent measurements paired within each screen.
The apparent near-tie on CPU is fragile. Each client won four CPU
pairs. Restricting the comparison to rounds with zero process storage
reads moves the paired CPU premium against rTorrent from 0.7% to
16.5%. It leaves the peak PSS reduction against ordinary linking at
38.3%. The memory result held up. The timing result did not.

These are opt-in build experiments. They do not change the default
build command or the minimum loader requirements of ordinary binaries.

## Where to look next

On the packed random rematch the two-arena process spent a median
1.44 CPU s/GiB on Tokio workers and 0.59 on disk workers. It submitted
16,400 prepared jobs per GiB and recorded 39,589 voluntary context
switches per GiB. rTorrent recorded 8,245. On the capped workload
the scoped TorrentNG build used 4.34 CPU s/GiB on runtime workers
alone. rTorrent's entire process used 2.42. Thread totals are separate
medians and task sampling can miss threads that exit.

**Moderate confidence in the next experiment.** Reduce handoffs between
the upload task and storage workers. Compare one completion notification
per ready group against the current path, keeping the same admission,
per-peer cancellation and first-response deadlines. Track voluntary
switches, queued time, runtime CPU, aggregate delivery and worst-peer
p99 together. The counts suggest a possible cost. Only a matched experiment
can quantify how much CPU a different notification policy saves.

## Reproduction

The measured source revisions were
[the previous build](https://github.com/snapetech-org/TorrentNG/commit/0fe6f64d577e63c979b9edcfba4da01341b6e24c)
and [the scoped candidate](https://github.com/snapetech-org/TorrentNG/commit/403086c33db30def4e31e98de7bf9f55aa4271be).
The [final policy](https://github.com/snapetech-org/TorrentNG/commit/691b6641087d1c22edae552bd53f3ba269dc07ad) restores the original default.
The vector arm explicitly set `0` in that same measured candidate
and exercised the restored policy. These timings do not identify a
separate release built from the later policy-selection commit.

In all, 376 measured sessions delivered 37.03125 GiB of SHA-256
verified payloads. This excludes the 135 extra verification passes,
the ten instrumented training runs and exploratory setup checks.
The final policy passed 394 storage library tests, 106 Python probe
tests, workspace formatting and storage Clippy with the optional
seed-mmap feature and warnings denied.

The lab used rustc 1.100.0, release size optimization, one codegen
unit, thin LTO, default features, LLD, glibc 2.41, a shared virtual
Xeon Platinum 8370C host and stock rTorrent 0.16.28. Driver and peers
ran on CPUs 5–8 and each measured client ran alone on CPUs 1–4.
Both clients used the same private v1 fixture and 16 KiB requests
within each comparison. The fixtures were prepared warm. Two of 317 timed transfers
recorded nonzero process storage reads during the payload window.
The narrow arm in budget round 4 recorded 1,048,576 bytes and
the ordered arm in compatible round 8 recorded 3,473,408 bytes.
These totals include all descriptors. All rounds remain in the
primary results. Excluding budget round 4 leaves an 11.8% paired
CPU increase for the smaller cache. Results do not cover
physical storage latency, WAN peers, long soaks or the GUI.

The compiler produced one set of optimized objects for the new build.
The lab saved the objects, completed compilation, collected the exact
order, then used the paired linker to verify hashes and relink.
For a single Cargo invocation on a machine with space for the compiler
and profiler, the equivalent workflow is below. Use an empty Cargo
target directory for a fresh link. Set the BOLT tools for the local
installation. Omit `TNG_LAYOUT_RELR` for systems without the GNU loader
ABI marker. The packed links are separate artifacts. Cargo's normal
output still uses the ordinary link.

```bash
work=$(mktemp -d)
export CARGO_TARGET_DIR="$work/target"
TNG_LAYOUT_PAIR="$work/pair" TNG_LAYOUT_TRAIN_PARTS=2 \
TNG_LAYOUT_BOLT=llvm-bolt-19 TNG_LAYOUT_MERGE=merge-fdata-19 \
TNG_LAYOUT_CPUS=1-4 TNG_LAYOUT_RELR=1 \
cargo rustc --locked --release -p torrentngd --bin torrentngd -- \
  -C linker="$PWD/scripts/seed_layout_pair.py"
```

The [training corpus](../../certification/benchmarks/seed-rate-corpus.json)
contains five workloads. Every instrumentation partition runs each
once. Only the training portion of the corpus supplies the order.
The comparison uses validation case 6 for 96 MiB random transfers,
case 5 for 128 MiB sequential transfers and case 7 for four random
receivers each downloading 16 MiB under a shared 16 MiB/s cap.

The [run index](../../certification/reports/seed-residency-20261215/runs.csv)
identifies every seed, repeat count, byte count and raw file digest.
The [build record](../../certification/reports/seed-residency-20261215/builds.json)
binds the order, tools, profiles, libraries and binaries. To repeat
the packed rematch, set `RTORRENT` to the stock executable and use
the generated comparison directory.

```bash
taskset -c 5-8 python3 scripts/native_seed_sweep.py \
  --client "layout=torrentngd:$work/pair/ordered" \
  --client "relr=torrentngd:$work/pair/ordered-relr" \
  --client "limited=torrentngd:$work/pair/ordered-relr" \
  --client "rt=rtorrent:$RTORRENT" --two-arenas limited \
  --verify-chunks layout --verify-chunks relr --verify-chunks limited \
  --client-cpus 1-4 --os-counters --thread-costs --request-timings \
  --case 6 --seed 99883 --repeats 12 --output "$work/packed-random.jsonl"

python3 scripts/seed_sweep_report.py "$work/packed-random.jsonl" \
  --clients layout relr limited rt --candidate limited --cases 6 --repeats 12
```

The [phase medians](../../certification/reports/seed-residency-20261215/phases.csv)
include `rechecks` with five rechecks and 96 MiB per process, and
`phases` and `compact` with zero commanded rechecks and 64 MiB.
Use `scripts/native_seed_recheck.py` with the corresponding
`--rechecks`, `--mib`, `--client`, `--client-cpus`, `--seed`,
`--repeats` and a new `--output` path. Memory columns are MiB.
The read count column gives MiB read across rechecks. The short
`med_` columns give medians within a process before summarizing
processes. The main CPU and wall columns use within-process means.

In the [transfer medians](../../certification/reports/seed-residency-20261215/transfer.csv)
and [paired results](../../certification/reports/seed-residency-20261215/paired.csv),
`prev` is the older release build, `auto` the scoped candidate,
`off` that same executable with `--vector off`, and `rt` stock
rTorrent. On current main, pass `--verify-chunks LABEL` to reproduce any scoped
arm, including `auto`, `narrow`, `layout`, `relr`, `limited` and
`lean`. The measured intermediate build used this behavior when unset.
The other arms follow the packed command above. `narrow`
adds `--peer-cache-mib narrow=1` to the scoped candidate. `lean` adds
`--two-arenas lean --peer-cache-mib lean=1` to the ordered RELR
link. The final `compatible` sweep uses `--vector` for every TorrentNG arm,
with `tables` for `ordinary-relr` and `ordered` for `ordered-relr`.
Blank readings are unavailable. A zero is a measured value.

The `vector` and `confirm` files compare frame policies on random
reads. The `cache` and `budget` files cover sequential reads.
`compatible` compares the final vector policy with the two additional
link configurations. In every case `ordered` is the same executable as
`relr`. The allocator settings and frame policy distinguish the runs.

Percentages compare the median of per-round ratios. A ratio of the
two arm medians in a table can differ and can even reverse a small
difference. Use the paired results for comparison.

The transfer clock runs from first payload to last payload.
PSS counts a proportional share of shared resident pages. The peak
is the largest 125 ms sample or final snapshot, so shorter spikes can
escape measurement. Kernel page cache and socket memory are outside
process PSS. Post-transfer gauges are independent snapshots. The
`smaller` column counts pairs with a lower candidate value. For
throughput, larger is better. Individual and simultaneous intervals
use a two-sided sign calculation. The simultaneous correction covers
the candidate's comparisons and four metrics within a sweep. Small
samples can leave one or both bounds unavailable. No interval
accounts for choosing experiments after observing earlier results.
