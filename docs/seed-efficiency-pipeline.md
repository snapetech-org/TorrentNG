# Seed CPU and memory implementation

The October 23 review identified repeated upload ownership, active-seed indexes,
and build attribution as opportunities to combine the earlier CPU and RAM work.
This implementation covers all seven concrete workstreams. It does not establish
rTorrent parity: performance promotion still requires the joint qualification
described below.

| Review workstream | Implementation |
| --- | --- |
| One owner across an upload batch | A contiguous batch owns its backing, memory charge, aggregate read permit, and rate grant through socket settlement. Frame descriptors borrow ranges; completed frames advance one settlement cursor. |
| Reusable prepared storage work | Typed jobs reuse bounded completion records instead of allocating a closure, oneshot, and cancellation owner for every read. Generation checks reject stale queued work after cancellation/reuse. Filesystem validation stays on disk workers. |
| Credit before payload | Acquire a bounded grant before materializing data. A limited sender admits the funded prefix using actual wire lengths and both rate buckets. A single unfunded head can wait for credit. Existing competing waiters keep priority. Cancellation, timeout, and partial completion refund unused credit, including across live rate epochs. Hybrid accounting uses wire lengths. |
| Compact seed state and code layout | Availability has explicit seed/download variants. Complete seeds release candidate/rarity indexes and empty partial-piece tables while preserving swarm counts. Uniform flags need no bit-vector allocation. A failed recheck lazily rebuilds download indexes. Upload preparation/writes are extracted from lifecycle/control code; infrequent handshake/have-state operations are marked cold. |
| Separate representation and scheduling bounds | Inline storage, intake messages, read groups, and wire frames have independent constants. The existing eight-block/128 KiB read limit and 32 ms collection policy remain. Per-peer future allocations are reused, retaining only the two common idle slots. |
| Narrow mapped-range experiment | The optional Linux `seed-mmap` build uses a tagged batch backing, identity/generation checks, shared cache admission, 256 KiB windows, and at most 512 KiB per scheduler. Only requested pages are populated and locked on workers. No Rust reference is formed over externally mutable file mappings. |
| Worker/allocation attribution before tuning | Export completion allocations/reuses, active jobs, cumulative queue/run times, and mapped cache bytes alongside existing storage counters. Diagnostic snapshots include per-thread CPU/scheduler counters and process maps. Keep two storage workers and the system allocator. |

The conservative piece-index governor reservation remains available for a later
return to downloading. Releasing actual seed allocations does not let a recheck
silently bypass admission. Existing tracker, super-seed, BEP 6, metadata, padding,
hybrid, uTP, verification, and durability paths remain in the product.

The follow-up future-state refactor removes redundant async forwarding and
captures connection inputs directly. Upload-read completion coordinates are
projected after the awaited read, while the original request specifications
retain ownership throughout cancellation and error handling. With Rust 1.97.0
on x86_64, compiler layout diagnostics show incoming/outgoing connection futures
shrinking by 1,872 bytes and reusable upload-read futures by 744 bytes per
allocated slot. These object sizes are not whole-process RAM measurements.
No new protocol fork, task, queue, or per-batch allocation is introduced.

## Mapping ownership and fallback

Build with `cargo build --release --locked -p torrentngd --features seed-mmap` and
set `TNG_SEED_MMAP=1` on that daemon to exercise the experiment. Both choices are
required; normal builds contain neither its backing variant nor its larger
preparation future. The runtime defaults remain portable buffered reads.

Mapped bytes share the existing global peer-read-cache budget and resource
governor. Buffered read-ahead is disabled while mapping is enabled, including for
fallback reads, so the experiment does not silently retain two caches. Live
batches pin their window; pressure can reclaim only idle windows. Cache entries
do not retain descriptor leases. A live batch does. Window charges round up to
whole pages even for tiny files; at most eight cache entries are retained.

Linux `mmap`, `mlock`, `sendmsg`, and `munmap` are isolated in the storage
module, with range checks and ownership comments at every unsafe boundary. This
follows the repository's existing narrow native-syscall boundary; it is not a
general allowance for unsafe application memory access. Requested pages must be
resident and locked before the peer can send them. Ordinary `mlock` populates
and locks pages in one operation; no separate `MADV_POPULATE_READ` walk is needed.
Denied memory-lock admission, exhausted budgets, unsupported backends, uTP, hybrid, and
cross-file requests use the buffered path. External truncation becomes a syscall
error/short write, rather than a Rust load from an invalid mapping. File mutation
still cannot make an entire transfer an atomic content snapshot; checksum
verification remains necessary, as with buffered file reads.

`munmap` releases both mappings and page locks when the final owner drops.
Locked bytes count against the same conservative window charge. Do not raise the
host's memory-lock limit automatically to make an experiment pass.

## Build attribution and paired analysis

Create a manifest immediately after each build, while its source is unchanged:

```sh
python3 scripts/seed_efficiency_tools.py manifest \
  --binary /absolute/path/torrentngd --repo . --require-clean \
  --output /absolute/path/torrentngd.manifest.json
```

The manifest records commit, dirty status/diff hash, hashes of workspace source
and Cargo.lock, compiler/Cargo versions, feature label, Rust flags, optional PGO
profile hash, executable hash, and shared-library hashes. Set `--features` to the
actual Cargo feature selection for an experimental build. A manifest identifies
inputs and an artifact; it is not a reproducible-build attestation. Keep the build
log with it. The probe checks the executable against its manifest before running.

The probe now accepts `--peers`, `--rate`, `--window`, `--request-pattern`,
`--fixture-files`, `--upload-limit`, `--cache-policy`, `--client-cpus`, and
`--client-manifest LABEL=JSON`. Each peer verifies the full payload. CPU per GiB
uses the total verified transferred bytes, including concurrent peers. Multi-file
fixtures deliberately cross block boundaries. `drop-file-pages` issues a
file-specific eviction hint after recheck; it does not claim a globally cold disk.

Rounds use randomized balanced rotations. Record the host's affinity, SMT siblings,
pressure, VM/swap counters, and cgroup memory/CPU state. Reserve physical cores
outside the tool and keep leechers on other cores. These snapshots reveal noise;
they do not make a shared host isolated. Detailed profiler runs are separate from
scored runs. Use the existing transfer-rebuild and API-load harnesses for mixed
download/recheck/API and many-torrent qualification.

Diagnostic metrics now carry snapshot generation and age measured from
collection start. The probe waits for a snapshot whose collection began after
the diagnostic boundary, outside scored windows. Old binaries are explicitly
marked `unsupported`; a timeout is not treated as fresh data. Frame-pool gauges
observe the shared pool even when only MountScheduler is initialized, without
creating the older global storage runtime. Archived single-scrape counter
snapshots may describe an earlier phase; OS CPU/PSS scores are independent.

```sh
python3 scripts/seed_efficiency_tools.py analyze \
  --summary /path/probe/summary.json --control baseline --candidate candidate \
  --minimum-rounds 10 --tolerance 0.02 --output /path/paired.json
```

The default practical tolerance is declared before measurement: 2%, with at least
ten complete matched rounds and clean artifact provenance. Report the median of
paired ratios, wins, and bootstrap intervals. CPU and PSS are co-primary; the two
intervals use Bonferroni adjustment for a joint 95% coverage target. Either resource
can veto promotion. Short, noisy, incomplete, instrumented, or mixed-artifact
results cannot qualify a release. Goodput, latency, correctness, idle costs,
resident stacks, allocator retention, socket memory, and separately attributable
file-cache costs still require review. Never add overlapping process/cgroup peaks.

## Representative PGO and held-out matrix

```sh
python3 scripts/native_seed_pgo.py train --output /absolute/path/training
scripts/build_native_pgo_release.sh /absolute/path/training/seed.profdata /absolute/path/pgo-build
```

Training uses the pinned Rust 1.97.0 compiler and its matching LLVM tools. It
includes startup, recheck, API work, paced/fast traffic, concurrent peers, random
requests, and cross-file transfers. Only daemon raw profiles are merged; build
script profiles are excluded. The profile sidecar pins source, compiler, training
corpus, and hashes. A profile cannot be silently reused after source or compiler
changes. Older archived profiles without that provenance need fresh training;
they are historical evidence, not qualified inputs to the new build script.

Train the baseline from its own clean source as well, without copying these
tools into that checkout:

```sh
python3 scripts/native_seed_pgo.py train --repo /absolute/path/baseline \
  --output /absolute/path/baseline-training
scripts/build_native_pgo_release.sh /absolute/path/baseline-training/seed.profdata \
  /absolute/path/baseline-pgo-build /absolute/path/baseline
```

Produce the four named cells
`baseline`, `baseline-pgo`, `candidate`, and `candidate-pgo`, each with a clean
manifest. Pass all four `--client LABEL=torrentngd:/path/binary` and matching
`--client-manifest LABEL=/path/manifest.json` arguments to:

```sh
python3 scripts/native_seed_pgo.py matrix --output /absolute/path/held-out \
  --repeats 10 [four client and manifest arguments]
```

The matrix checks matching source within each PGO pair, runs the held-out corpus
in `certification/benchmarks/seed-efficiency-corpus.json`, and writes separate
paired structural and PGO comparisons. Supply an independently pinned rTorrent
artifact as an additional comparator. Do not multiply gains from unrelated
experiments or interpret the four cells as additive effects.

Build manifests now retain `source_tree` alongside the commit and hashes of actual
build inputs. Publishing through the GitHub Git-data API can change commit
metadata while preserving the entire tree. Tree equality reconciles that case;
it does not excuse dirty files or replace the input hashes. The earlier training
commit `f8772ff26b28e919431ff7dd73cd1917e3121f2d` and published commit
`a826610742469278cd0d3a77aa897dd934e09bd8` both identify tree
`91051f264644241d37150143ef95d00babfd3ea2`; all 258 training input hashes match
the published tree. The original evidence manifest remains unchanged.

For a native rTorrent comparator, record its separately built libtorrent source
in addition to the executable and all linked-library hashes:

```sh
python3 scripts/seed_efficiency_tools.py manifest --kind rtorrent \
  --binary /absolute/path/rtorrent --repo /absolute/path/rtorrent-source \
  --dependency-repo libtorrent=/absolute/path/libtorrent-source \
  --require-clean --output /absolute/path/rtorrent.manifest.json
```

Any dirty dependency makes the combined manifest dirty. The probe verifies that
recorded shared libraries still match before measuring, so replacing a library
without replacing its manifest fails attribution. Record compiler/configure flags
and compare clients on the same host; an older rTorrent score is not a control.

## Experimental PGO function ordering

### Build a compact local comparison on Linux

On x86-64 Linux the following command trains a fresh function order on
the checked-out daemon, links it and keeps the matching ordinary build.
Use the repository's Rust toolchain, Python, Git, a C compiler, binutils,
LLD and LLVM BOLT with its instrumentation runtime and `merge-fdata`.
The command defaults to the versioned LLVM 20 tool names. Use the two
tool options below for LLVM 19 or specify your own matching executables.

```sh
python3 scripts/build_compact_seed.py target/my-seed-build
```

The output directory must be new. The command reuses Cargo dependencies
under `target/seed-compact` and forces a fresh final link on every run.
The training uses only the local training fixtures in the seed corpus.
It instruments two partitions by default. If BOLT exhausts memory,
try `--parts 4`. The smaller passes trade extra time and temporary disk
space for lower peak build memory. The count must be between 1 and 16.
The command removes the temporary planners and instrumented executables
afterwards. It does not install, start or replace a service.

- `torrentngd` is the ordered daemon. `ordinary` uses the same compiler
  objects and the normal link order.
- `manifest.json` records their hashes, the Rust version, the Git revision
  and a digest of workspace inputs. Local edits can differ from the
  recorded commit. Use the digest to distinguish those builds.
- `comparison.json`, `function-order.txt` and its manifest bind the
  trained order to the exact planner used for these objects.

For GNU loaders supporting `GLIBC_ABI_DT_RELR`, opt in to packing the
relative relocations as well. The command verifies the ELF marker and
runs both version checks on the build host. A different target loader
may lack that support.

```sh
python3 scripts/build_compact_seed.py target/my-packed-build \
  --bolt llvm-bolt-19 --merge-fdata merge-fdata-19 --pack-relocations
```

These local builds retain the daemon's normal runtime defaults. The
command leaves existing installation, release and PGO workflows alone.
Use the normal link as a control when measuring CPU, peak PSS and
transfer speed. Retrain whenever the code or toolchain changes.

Compare the two links on loopback with Python 3.11+, Linux procfs,
`taskset` and at least two available CPUs. Choose a new output directory
without spaces on a filesystem that permits executable files. To include
a third client using a disposable configuration, install `defusedxml==0.7.1`
in the Python environment and supply the optional rTorrent path.

```sh
python3 scripts/compare_compact_seed.py target/my-packed-build --output /var/tmp/seed-short
python3 scripts/compare_compact_seed.py target/my-packed-build --output /var/tmp/seed-capped \
  --workload capped --rtorrent /usr/bin/rtorrent --repeats 4 --tuned
```

The default is six rounds of four receivers with 16 MiB each and a
shared 16 MiB/s limit. `capped` uses 64 MiB each at the same limit.
`warm` uses one uncapped receiver with 512 MiB and randomized requests.
`--tuned` applies the experimental upload options to both TorrentNG links
and adds text reclaim for the warm run. Add `--device-counters` only
when the output filesystem has an entry in `/proc/diskstats`.

The runner checks both executable hashes before launching private
copies, uses separate CPU sets for clients and receivers and preserves
completed records in `raw.jsonl`. Only a complete, verified set produces
`results.json`. Inspect the paired ratios and win counts as well as the
individual medians. A ratio below one favors the compact build for CPU,
peak PSS and request latency. Higher throughput is better.

### Train the layout on a native listing and a full recheck

For an optional memory experiment, repeat the compact build with
`--train-recheck` in a separate output directory. Use the same compiler,
source, partition count and packing options. Compare the ordinary and
planner hashes across builds before attributing any change to layout.

Each partition gets one extra instrumented daemon and a fresh 32 MiB
fixture. After import, the trainer requests the native list, issues a
native recheck, waits for seeding, verifies the exact backend read count
and checks the payload hash. It requires one new nonempty BOLT profile.
The per-partition `recheck` record in `function-order.txt.manifest.json`
identifies the prior transfer profile and the added sample. The compact
builder verifies the profile hashes before publishing the new executable.

Use the [recheck procedure](#separate-recheck-commands-and-the-first-native-listing)
to measure both layouts on independent data. Compare first-use memory,
memory after serving the file and the ordinary warm and capped workloads.
The option changes the link order and adds no recheck to the running service.

### Keep the low-memory seeding baseline comparable

Use the same packed profile for the warm and capped headline comparisons.
An experiment on a stock binary answers a separate question. Keep its
memory numbers alongside the baseline. Include the build hashes, payload
size, receiver count, cap and paired rTorrent result in each comparison.

```sh
python3 scripts/run_compact_seed.py target/my-packed-build --version
python3 scripts/compare_compact_seed.py target/my-packed-build --baseline \
  --workload warm --rtorrent /usr/bin/rtorrent --output /var/tmp/seed-baseline-warm
python3 scripts/compare_compact_seed.py target/my-packed-build --baseline \
  --workload capped --rtorrent /usr/bin/rtorrent --output /var/tmp/seed-baseline-cap
```

The launcher checks both hashes, requires the packed link and replaces
itself with the daemon. Replace `--version` with the usual daemon arguments.
It sets the nine options in
[the profile](../scripts/run_compact_seed.py) before glibc starts.
Other caller settings remain in effect. Use a clean environment for
comparisons. The launcher leaves the installed service unchanged.

To reduce the size of each group of random reads, set both the read
limit and the socket receive threshold to eight blocks. The launcher
takes this option before the build directory. The comparison records
the choice as `compact-seed-8-v1`. Omitting the option keeps both
values at 16 and retains the original `compact-seed-v1` profile.

```sh
python3 scripts/run_compact_seed.py --group-blocks 8 target/my-packed-build --version
python3 scripts/compare_compact_seed.py target/my-packed-build --baseline --group-blocks 8 \
  --workload capped --rtorrent /usr/bin/rtorrent --output /var/tmp/seed-baseline-eight
```

To try the experimental scheduler on a build that supports it, use
`python3 scripts/run_compact_seed.py --group-blocks 8 --turn-batch target/my-packed-build`.
Both switches go before the directory. Omit `--turn-batch` to return to
single-peer notifications on the same executable. An older executable
may silently ignore the new setting. The [comparison below](#compare-upload-wake-timing-at-a-fixed-memory-profile)
explains how to check for funded followers.

The benchmark runs four clients, one at a time, in balanced blocks
of four rounds. `compact` and `ordinary` get the same profile. `stock` is
the same private executable file as `ordinary`, with no tuning.
`rt` uses a private copy of the supplied
rTorrent. The runner checks the actual overrides against the launcher's
settings, including one startup request to discard clean executable pages
for both workloads. The older `--tuned` switch only requests that on
`warm`. Use `--baseline` alone for this comparison. It requires rTorrent.

To check for regressions on the same host, add `--max-pss-mib 10.64`
and `--max-pss-ratio 1.02` to the capped command. Choose limits appropriate
to the workload. The first checks the median sampled peak in MiB.
The second checks the median of paired ratios to rTorrent. Either
limit works independently. The command saves the results before
returning a nonzero status for any exceeded limit. The `memory` section
includes peak RSS, anonymous memory and file-backed PSS so changes
in shared pages are visible. Each peak is sampled independently.

Keep the full earlier packed build directory to separate a change in
TorrentNG from drift in rTorrent or the host. For example, run the
original warm profile on both builds with an independent two percent
limit against each reference.

```sh
python3 scripts/compare_compact_seed.py target/my-packed-build --baseline \
  --reference-build target/saved-packed-build --workload warm --group-blocks 16 \
  --rtorrent /usr/bin/rtorrent --output /var/tmp/seed-history-warm \
  --max-pss-mib 9.86 --max-pss-ratio 1.02 --max-build-ratio 1.02
```

`--reference-build` replaces the stock arm with a separate verified
copy of the prior packed daemon. Both packed executables and the current
ordinary link receive exactly the selected settings. Use builds that
support the selected profile. The result records both manifests and
the median of the current/previous peak PSS ratios paired by round.
The optional `--max-build-ratio` checks only that ratio. It can fail
even when the limit against rTorrent passes, or vice versa.

### Compare upload wake timing at a fixed memory profile

To test a change in wake timing, keep the saved executable and run
the current packed file twice per round. The two processes run in
separate slots in the balanced launch order. Only the wake mode changes.
The saved build and rTorrent each run once per round.

```sh
python3 scripts/compare_compact_seed.py target/my-packed-build --baseline \
  --reference-build target/saved-packed-build --workload capped --group-blocks 8 \
  --candidate-wake round --rtorrent /usr/bin/rtorrent --output /var/tmp/seed-wake \
  --cpu-steal --device-counters --max-pss-mib 10.64 --max-pss-ratio 1.02 --max-build-ratio 1.02
```

Here `selective` and `reference` use `next`. The memory checks apply
to `compact`. Use `--candidate-wake round` for a shared refill,
`--candidate-wake deadline` for a single refill deadline or
`--candidate-wake batch --group-blocks 8` for immediate admission of
eligible followers. The runner checks the binary hash and process
settings. It cannot detect a daemon ignoring a flag. In a separate
`--wake-stats` run, check that `grant_followers` is positive for a
busy capped batch trial. Older daemons omit this counter.
The `runtime_by_client` field records each launch profile. Compare both
paired CPU ratios and `aggregate_cpu_s_gib`, which divides total payload
CPU by total delivered GiB and includes costly outliers. Repeat with
`--workload warm` and `--workload evicted` in fresh output directories
to check the uncapped path. Adjust or omit the absolute limit for
those workloads. The evicted test drops payload file pages before
each transfer and records residency at the 4 MiB checkpoint.

An initially warm file can lose resident pages during the transfer.
`warm_read_overruns` lists trials in which Linux charged the client
more storage read bytes than the entire verified payload. These totals
can include executable and database reads. They cannot identify which
file was read. Use the major fault count, device counters and checkpoint
alongside them. The runner warns and retains the trial in all scores.
Repeat on fresh content to assess whether the effect persists.

### Compare one task per torrent with one task per peer

Keep the compact profile and the selective rate wake policy fixed. Use
a packed build that includes the peer owner and a previously measured
packed build as an independent reference.

```sh
python3 scripts/compare_compact_seed.py target/my-packed-build --baseline \
  --group-blocks 8 --candidate-wake owner --reference-build target/saved-packed-build \
  --rtorrent /usr/bin/rtorrent --workload capped --seed 1625017 \
  --cpu-steal --device-counters --output /var/tmp/owner-cap1
```

The `compact` and `selective` arms share one executable. Both use
`TNG_UPLOAD_TURN_WAKE=next`. Only `compact` requests the owner. Compare
those arms to measure placement. Compare `selective` against `reference`
to check build drift, then compare both against `rt`. Use fresh output
directories and a second seed such as 1626017. The uncapped `warm` and
`evicted` cases should leave both arms on independent peer tasks.

Check actual placement in a separate diagnostic sweep. Give two labels
the same TorrentNG binary and profile, add `--peer-owner LABEL` for one
of them and request `--wake-stats`. The harness counts admission logs for
both arms, checks the expected number against the case's live cap and
peer count, and records `owner_admissions`. For the four-peer capped case
the owner must admit four peers and the control must admit zero. The
uncapped case must report zero in both arms. Use `--work-stats` with a
`seed-diagnostics` build for the per-stage CPU breakdown. Keep these
logged measurements separate from scored comparisons.

Run the experiment outside a sweep with
`python3 scripts/run_compact_seed.py --group-blocks 8 --peer-owner target/my-packed-build`.
Omit `--peer-owner` and unset `TNG_UPLOAD_PEER_OWNER` to disable it.

To measure executable page locality, repeat the original
`build_compact_seed.py` command in a fresh directory with
`--train-peer-owner`. Only capped training transfers with multiple
peers get the experimental setting. The build checks those workloads
against the training manifest. Compare the ordinary executable hashes,
planner hashes and source digests before attributing differences to
layout. The flag changes training and leaves the daemon's default
scheduler unchanged. Enable `--peer-owner` explicitly for both
executables when measuring the effect of the new order.

### Verify the memory gain with independent peer tasks

`compare_seed_memory.py` checks the two packed executables against
their build and training records. The two inputs must share the Rust
source digest, ordinary executable, compiler, planner, symbol partitions
and training recipe apart from peer ownership. Use a new output directory
for each command. All cases use groups of eight blocks, four balanced
rounds and the same file for all treatments of each executable.

```sh
python3 scripts/compare_seed_memory.py build --trained trained --mode layout \
    --rtorrent /usr/bin/rtorrent --workload capped --device-counters \
    --output /var/tmp/seed-layout-cap
python3 scripts/compare_seed_memory.py build --mode cache --workload warm \
    --device-counters --output /var/tmp/seed-cache-warm
python3 scripts/compare_seed_memory.py build --trained trained --mode confirmation \
    --rtorrent /usr/bin/rtorrent --workload capped --device-counters \
    --output /var/tmp/seed-confirm-cap
```

Repeat with the other workload and a fresh path. The default seeds are
1628000, 1629000 and 1630000 plus 17 for capped or 12 for warm. Use
`--seed` for a new fixture. Review the raw observations in `raw.jsonl`
and the aggregate CPU costs and read warnings in `results.json`.

- In `layout`, compare `owner` on the original layout with `trained` on
  the new layout. Both request the owner. The third arm, `small`, uses
  the same new file and limits the glibc thread cache to one allocation
  per size class.
- In `cache`, `selective` and `lean` both use independent tasks and the
  original layout. Only `lean` limits the cache. This is a two-arm test.
- In `confirmation`, repeat that pair on the new layout alongside
  rTorrent. The fourth arm is `small` under a cap or the original
  layout with independent tasks and the normal cache when warm.
  Compare `lean` with `small` to isolate scheduling under the cap.
  Compare `selective` with `original` to isolate layout when warm.

### Test a gradual pause after successful cache reads

Use `--hybrid-nowait LABEL --demand-prefetch LABEL --ramp-slow LABEL`
on an eight-block arm of `native_seed_sweep.py`. Use
`--confirm-slow LABEL` in place of `--ramp-slow LABEL` on the control.
Both arms should use the same packed binary and the same wake policy.
The daemon setting for the experiment is
`TNG_STORAGE_PEER_READ_NOWAIT=hybrid-ramp`. The compact launcher
continues to use `hybrid-confirm`.

On local ext4, XFS and Btrfs, a complete cache-only scatter read
taking at least 1 ms but under 4 ms sends the next group to workers.
Consecutive delays increase the pause to 2, 4, 8 and eventually
1,024 groups. The confirmation control jumps from 1 to 32 groups.
A complete read taking 4 ms or longer uses the standard escalation
starting at 16 groups. A fast hit clears the streak. This policy
never shortens a pending miss pause. The miss and sequential read
paths keep their existing rules. A network filesystem is ineligible.

Compare worker hits and misses alongside CPU per GiB, memory and
worst-peer p99 latency. Repeat with evicted pages to detect cold
read regressions. Elapsed read time can include CPU scheduling
delays. A worker cache hit alone cannot explain a slow transfer.

To isolate the storage policy, run four arms on one fixture. This
command prepares a single private copy of the packed executable,
uses the same settings for the three TorrentNG launches except
for one option at a time, and runs rTorrent in the fourth slot.

```sh
python3 scripts/compare_compact_seed.py build --baseline --group-blocks 8 \
  --isolate-storage --workload capped --rtorrent /usr/bin/rtorrent \
  --cpu-steal --device-counters --output /var/tmp/tng-storage-capped
```

The control is `selective`. The `compact` candidate selects gradual
storage pauses with the same selective wakeups. The `batch` arm
uses confirmation with batch wakeups. All arms use fresh processes
and balance both position and pair order over four rounds.
For a repeat with different data and request seeds, supply
`--seed 1620617` and a fresh output path. The default seed for this
capped comparison is 1618617. The driver checks the fixture seed and
per-round request seeds in the receipts.
The memory gates apply to `compact`. The JSON includes
`runtime_by_client` and `aggregate_cpu_s_gib`. Repeat with
`--workload warm` and `--workload evicted` and new output directories.
For the daemon alone, use
`python3 scripts/run_compact_seed.py --group-blocks 8 --ramp-slow build`.
The launcher uses confirmation unless the option is supplied.

### Try a single probe during a slow read pause

For an experimental Linux arm, combine `--retry-slow LABEL` with
`--hybrid-nowait LABEL --confirm-slow LABEL --demand-prefetch LABEL`
in the native sweep. The daemon uses `TNG_STORAGE_PEER_READ_NOWAIT=hybrid-retry`
with `TNG_STORAGE_SCATTER_PREFETCH=demand`. The compact launcher keeps
`hybrid-confirm`. Compare settings on the same executable.

On local ext4, XFS or Btrfs a second slow but complete cache hit can
pause inline reads for 32 groups or more. During that pause an entire
worker group must pass the cache-only reads and final path check in
under 200 microseconds on the same descriptor. One subsequent group
can try the existing cache-only path on that descriptor and generation.
A complete hit under 1 ms ends that specific pause. A later ordinary
decision supersedes it. No additional prefetch or payload retention is
involved. For a separate diagnostic run, enable
`RUST_LOG=warn,torrentng::upload_recovery=debug` to count attempts and
resumptions. Leave this logging off during timed comparisons.

### Separate recheck commands and the first native listing

The [recheck driver](../scripts/native_seed_recheck.py) imports the test
fixture and polls completion through the qBittorrent-compatible API.
By default it requests the recheck through the native API. Use
`--qbit-recheck LABEL` to keep that command on the compatibility API.
`--prime-native LABEL` verifies the same seeding fixture through a native
listing and samples memory immediately after the response. It leaves
the recheck command and the completion criteria unchanged.

```bash
args=()
for arm in native qbit listed_native listed_qbit; do
  args+=(--client "$arm=torrentngd:$PWD/target/my-packed-build/torrentngd"
         --one-arena "$arm" --verify-chunks "$arm" --text-reclaim "$arm")
done
python3 scripts/native_seed_recheck.py "${args[@]}" \
  --prime-native listed_native --prime-native listed_qbit \
  --qbit-recheck qbit --qbit-recheck listed_qbit \
  --rechecks 1 --mib 64 --prepare-executable 4k --seed 1619610 \
  --repeats 4 --output /var/tmp/seed-recheck-routes.jsonl
```

Read `ready`, optional `listed`, `rechecked` and `served` in order. The
driver checks the complete backend byte count, return to seeding and
final receiver hash. Keep these point samples separate from transfer
peaks. A page mapped by a request can include code the request never ran.

### Isolate code used for the initial import

On Linux, `TNG_DAEMON_TEXT_RECLAIM=seed` includes the initial release
from `=1` and allows one further release after the first seed becomes
ready. For a controlled comparison pass `--text-reclaim old --text-reclaim new
--seed-reclaim new` to `native_seed_sweep.py` with both labels pointing
at the same build. Include a separate measurement during verification.
The peak during transfer excludes earlier setup.

Sessions already seeding at startup skip the additional work. A new
session watches aggregate counters for at most 30 seconds and 64
observations. When a seed is ready and checking has finished, any active
download or pending metadata cancels the attempt. A blocking worker
rechecks the existing Linux safeguards before asking the kernel to drop
clean private executable pages. Rechecks and later torrents cannot
rearm it. Future use of that code may incur page faults.

### Separate shared upload timing from storage pauses

Try `TNG_UPLOAD_TURN_WAKE=pulse` only on a daemon that supports it
([engine change](https://github.com/snapetech-org/TorrentNG/commit/77dd28e1091a7281bae627dbdaac645890a59123)).
Older versions can silently ignore it. The compact launcher accepts
`--turn-pulse`. The sweep accepts `--turn-pulse LABEL`, and the live,
stall and refill controls accept `--turn-pulse`. Use automatic pacing.

With at most four peers on one eligible torrent, the current sender
can pass a deadline to a single waiting peer. If at least two peers
are waiting only for progress and the next group lacks credit, the
target is 1/16 second of the lower rate. Existing credit counts
toward that target. The longer wait leaves headroom in the 100 ms
bucket for late timers. Already funded groups, single waiters,
short tails and mixed sizes get no extra wait. The hint never
reserves bytes, admits extra peers, or changes the burst ceiling.
Cancellation, refunds and rate changes can interrupt it.

Build with `--pack-relocations --parts 4 --train-peer-owner`. Use
the same compiler and training recipe for the reference. Runtime
owner scheduling stays off. Choose fresh output directories.

```sh
python3 scripts/compare_seed_memory.py target/current \
  --mode ready-pulse --reference target/previous \
  --rtorrent /usr/bin/rtorrent --device-counters \
  --workload capped --output target/pulse-capped
python3 scripts/compare_seed_memory.py target/current \
  --mode refill-grid --device-counters \
  --workload short --output target/refill-grid
```

The first command compares timing settings on one executable alongside
the archived build and rTorrent. The second runs four settings on one
file. Compare pulse against control and both against ramp to isolate
timing. Compare ramp against control and both against pulse to isolate
the storage pause. Ramp shortens the pause for repeated moderately slow
hits and lengthens it for an isolated hit of 4 ms or more. Check the
worst receiver's p99, throughput and CPU per GiB together. A reduction
in wakeups alone does not establish a CPU improvement.

A second trial keeps the ordinary and pulse arms, adds rTorrent and
replaces the archive with `collect`. This uses the same pulse deadline
and eight-request receive threshold, with `TNG_UPLOAD_REFILL_WAIT`
unset. On an eligible plaintext seed this lets the socket threshold
complete, expire or yield to a control message before starting another
read. Compare collect directly with pulse. Both use one executable.

```sh
python3 scripts/compare_seed_memory.py target/current \
  --mode ready-collect --rtorrent /usr/bin/rtorrent --device-counters \
  --workload capped --output target/pulse-collect
python3 scripts/run_compact_seed.py --group-blocks 8 --tcache-count 1 \
  --turn-pulse --socket-refill target/current --version
```

The sweep report includes `cpu_sensitivity` for each workload and
comparison. `total_ratio` divides the candidate's total process CPU
nanoseconds by the comparison client's total for the same payload.
`leave_one_out_ratios` omits each matched round once in round-number
order. A range that crosses 1 means one round can change the winner.
It does not estimate a confidence interval. For a single round the
list is empty and the range is null.

### Check whether short TCP request runs benefit from a longer wait

The Linux experiment uses the same eight-block group and shared grant
deadline as `collect`. It adds a single nonblocking TCP peek if the
threshold reaches its first timer with an empty decoder buffer.
An empty socket or a short run of complete, request-shaped frames can
continue until the original deadline plus one millisecond. The decoder
still validates every request. A partial frame, control message, EOF
with no remaining bytes, failed peek or full threshold ends the wait.
Peer commands stay live. The second timeout always resumes the ordinary
path. The timer budget excludes scheduler delay. Control bytes arriving
during the extension may wait for the remaining interval.

~~~sh
python3 scripts/compare_seed_memory.py target/current \
  --mode ready-gather --reference target/prior-pulse \
  --rtorrent /usr/bin/rtorrent --device-counters \
  --workload capped --output target/gather-capped
python3 scripts/run_compact_seed.py --group-blocks 8 --tcache-count 1 \
  --turn-pulse --gather-refill target/current --version
~~~

Use an owner-trained compact reference with pulse support. The previous
binary uses collect timing. The current file runs once with collect and
once with gather in every round. Compare the latter two to isolate timing.
Compare collect to previous to check for a change in the binary. Use warm
and evicted single-peer controls to check the inactive path.

For diagnostics, give a named client both `--rcvlowat LABEL=8` and
`--gather-refill LABEL` in the native sweep and enable `--wake-stats`.
Run the same file with the threshold alone to capture the control.
First timeouts are split into empty, short request run, full, and other.
Other includes partial data, control messages, decoder leftovers, EOF
and socket errors. The full category counts bytes regardless of type.
The sum of first timeouts plus repeat expirations equals final deadline
restorations plus extensions. Earlier daemons omit these counters.
The ordinary collect path pays for a peek only when diagnostics are on.

### Vary the read size without changing TCP batching

The split treatment requests up to sixteen blocks from storage while
keeping the TCP threshold at eight frames. A short or heavily loaded
queue can produce a smaller read. Compare split to collect on the same
executable and keep the earlier pulse binary in the previous arm.
All TorrentNG arms use the pulse deadline and collect timing.

~~~sh
python3 scripts/compare_seed_memory.py target/current \
  --mode ready-split --reference target/prior-pulse \
  --rtorrent /usr/bin/rtorrent --device-counters \
  --workload capped --output target/split-capped
python3 scripts/run_compact_seed.py --group-blocks 16 --receive-blocks 8 \
  --turn-pulse --socket-refill --tcache-count 1 target/current --version
~~~

When the receive override is absent, the launcher uses the storage
size for both settings. Check the PSS and latency columns before
adopting a larger group. The retained-frame gauge follows completion
and measures a different instant from peak PSS.

### Measure frame reuse within one wide upload

The experimental `TNG_STORAGE_SCATTER_FRAMES=pair` policy keeps a
single grant, storage operation and wire group. For scattered reads of
nine to sixteen full blocks it draws eight blocks from one frame and the
funded remainder from another. Reads that need contiguous storage or
retained cache backing still use a single allocation. An unfunded tail
does not acquire a frame. The usual size, device and pacing limits apply.

Use `ready-pair` to include the previous eight-block executable as a
regression control. Use `ready-widths` to compare all three layouts on
one executable. Both include rTorrent. Use distinct output directories.

~~~sh
python3 scripts/compare_seed_memory.py target/current \
  --mode ready-pair --reference target/prior-driver \
  --rtorrent /usr/bin/rtorrent --device-counters \
  --workload capped --output target/frames-capped
python3 scripts/compare_seed_memory.py target/current \
  --mode ready-widths --rtorrent /usr/bin/rtorrent --device-counters \
  --workload capped --output target/widths-capped
python3 scripts/run_compact_seed.py --group-blocks 16 --receive-blocks 8 \
  --turn-pulse --socket-refill --pair-frames --tcache-count 1 target/current --version
~~~

For a custom sweep, pair `--pair-frames LABEL` with `--scatter LABEL=16`.
The `torrentng_storage_frame_class_bytes` gauges record active and idle
pooled vector charges by class size in bytes, plus independent lifetime
peaks. The sweep records these as `frame_SIZE_STATE` under `storage_after`.
The peaks can occur at different times. Use the process PSS samples for
the total memory comparison. Missing gauges on older builds are unknown.

### Limit overlapping wide grants

The opt-in `TNG_UPLOAD_WIDE_GRANTS=1` policy consults the existing
automatic rate scheduler. While a peer in a small swarm has more than
eight full blocks of unsettled credit, new automatic turns can still
receive up to eight blocks. A waiting peer holds no credit. The
scheduler checks the ledger again at grant time, preserving the
unfunded tail for later service. Smaller rates, unpaced connections and
explicit wide pacing retain their own rules.

The `ready-bounded` comparison runs eight-block, paired and bounded
paired modes on one executable and includes rTorrent. The launcher
and sweep require `--pair-frames` for the bounded treatment.

~~~sh
python3 scripts/compare_seed_memory.py target/current \
  --mode ready-bounded --rtorrent /usr/bin/rtorrent --device-counters \
  --workload capped --output target/bounded-capped
python3 scripts/run_compact_seed.py --group-blocks 16 --receive-blocks 8 \
  --turn-pulse --socket-refill --pair-frames --single-wide \
  --tcache-count 1 target/current --version
~~~

The limit applies to live credit. Frame lifetimes can extend past
settlement and the pool has other users. Inspect class peaks and PSS
separately before drawing a conclusion about memory.

### Separate automatic rate deadlines from overlapping TCP sends

The existing eight-block collect profile uses `--turn-pulse --socket-refill`.
In `--turn-cycle`, a direct wait for a full automatic group can share
the same refill interval as a handoff. An eligible underfunded turn
targets 1/16 second of credit at the lower applicable rate. The additional
delay is bounded by 62.5 ms. This changes a wake time only. Every grant
still goes through the rate tree and a limit change interrupts the sleep.

The separate `--credit-refill` option lets a second group compete for credit
after the previous payload is released. It uses an eight-millisecond
TCP intake deadline. A completion inside the window cannot renew that
timer. At most one additional group can start before the input path gets
another turn. A busy or partially filled socket may behave differently
from an empty one. Keep cancellation and shrinking-window checks alongside
the CPU results.

Use the same training partition count and compiler for both builds. The
examples use an owner-trained compact image, an earlier image with the
same recipe and a separate diagnostic daemon built with `seed-diagnostics`.
The timing trials never enable the diagnostic counters.

~~~sh
python3 scripts/compare_seed_memory.py target/current \
  --mode ready-cycle --workload capped --reference target/previous \
  --rtorrent /usr/bin/rtorrent --output target/cycle-capped
python3 scripts/compare_seed_memory.py target/current \
  --mode ready-cycle-grid --workload short --output target/cycle-grid
python3 scripts/compare_seed_memory.py target/current \
  --mode ready-timing --workload capped --rtorrent /usr/bin/rtorrent \
  --output target/timing-capped
python3 scripts/native_seed_refill_control.py target/diagnostic/torrentngd /tmp \
  --active-peers 4 --scatter 8 --rcvlowat 8 --turn-cycle --credit-refill \
  --window 96 --split-refill
~~~

The grid uses four policies on the same executable. The timing comparison
replaces credit alone with rTorrent. Use `ready-credit` in place of
`ready-cycle` to compare overlap alone against both binaries and rTorrent.
For the control probe, one active receiver retains a registered idle peer.
Two or four active receivers exercise simultaneous independent request
streams. Inspect the individual digests, late replies, fragments, serial
requests and half-closes in addition to the aggregate result. A correct
late block is counted separately from an unsolicited or duplicate reply.

### Separate CPU placement from changes in the peer loop

Use a Linux host with at least eight allowed logical CPUs. Give the
receivers the last four and reserve the preceding four for the clients.

~~~sh
python3 scripts/compare_seed_affinity.py target/current \
  --rtorrent /usr/bin/rtorrent --workload short --device-counters \
  --output target/affinity-short
~~~

The runner compares collect timing with rTorrent. Each client runs with
the whole pool and again on the same single CPU as its competitor.
Each round uses a different fixture and request order, shared by all
four launches. The single CPU rotates, each treatment visits each
position once, and the client pair runs in both orders. The per-CPU
samples must match the requested mask. The output keeps the mask and
the full four-launch block number alongside each two-client trial.

Compare placements within each block before comparing clients. A narrower
mask can change the number of threads, scheduling and available CPU time.
This test cannot identify the separate cost of migrations. Use a fresh
output directory and seed for a sustained repeat with `--workload capped`.

### Test upload turn deadlines

Add `--turn-deadline` to the local comparison command to try
`TNG_UPLOAD_TURN_WAKE=deadline` on both TorrentNG links. It can run on
its own or replace the selective wake in `--tuned`. Use a build with
deadline support. Older daemons ignore the setting.

In a small, automatically paced swarm, a grant can pass the earliest
time that the two rate buckets could fund another complete group to
the next waiting peer. The hint holds no credit or file handle. Both
`deadline` and `round` account for storage splitting a wide 16-block
turn into eight full blocks. The scheduler calculates both funding
times from the same remaining credit. Short tails, mixed block sizes,
ambiguous waiters, a changed policy and expired deadlines use normal
admission. A refund, peer change, limit update or cancellation
can interrupt the wait. The next peer must still obtain a fresh grant
for its actual requests.

To isolate the effect on one binary, use two private copies of the
ordinary or compact link. The example compares both wake strategies
under the cap. Omit `--tuned` to leave other upload settings at their
defaults. Add `--rtorrent /usr/bin/rtorrent` for a third control.

```sh
python3 scripts/compare_compact_seed.py target/my-packed-build \
  --output target/wakes --workload capped --tuned --compare-wakes ordinary
```

If identical copies give different results, cross the two policies on
both files. This fixed four-round test uses the tuned longer cap and
balances launch positions and policy order within each copy. Use a
daemon built with deadline support. The output keeps the raw records,
each copy's CPU ratio, and a combined CPU and throughput ratio for
each round. Each round has equal payload under each policy. Only one
paired result per round contributes to the medians.

```sh
python3 scripts/compare_seed_turns.py target/my-packed-build/ordinary \
  --output target/crossed-wakes
```

For a custom sweep on the same binary, pass `--next-turn first`
and `--turn-deadline second` to `native_seed_sweep.py` with two labels.
Keep every other option identical. Use `--wake-stats` in a separate
diagnostic run to count actual retries. A turn notification followed
by an uninterrupted deadline counts as one timer retry. The Linux
`seed-diagnostics` build with `--work-stats` also reports CPU for first
and repeated grant decisions, request validation, global read
reservation, scatter admission, preparation, cache probing and
polling the worker backend. These are nested inside credit and storage
totals. On Linux the diagnostic build also measures three smaller
operations. The time spent recording a cache hit or miss is inside
`scatter_probe_ns`. The completing poll is inside `scatter_backend_ns`.
The disk thread measures `scatter_worker_ns` from entry to exit of its
synchronous scatter read. This excludes queue delay and runs outside
the peer driver's CPU budget. An abandoned job can finish after the
peer summary. Use `--thread-costs` to see the whole disk thread,
including other work. Keep all instrumented transfers out of scoring.

### Test shared refills and upload progress

The following trials are off by default. Use a daemon built with the
corresponding switches. The sweep records the requested environment
and digest, so an older daemon that ignores a switch is unsuitable.

- `--turn-round LABEL` selects `TNG_UPLOAD_TURN_WAKE=round`. Under automatic pacing, a grant can pass the next full-size waiter a later funding time when at least two peers are parked. Up to three turns share a refill. The hint adds at most 31.25 ms to the single-turn deadline and leaves funded work alone. The handoff still requires at most four registered peers, per-peer fairness, cancellation and both rate checks. This changes when to wake, with no advance reservation of tokens or payload.
- `--turn-batch LABEL` selects `TNG_UPLOAD_TURN_WAKE=batch`. It shares the refill deadline above. Once a full eight-block grant succeeds, the scheduler may fund up to two more requests under the same rate-tree lock. Each must be the next eligible parked owner of exactly eight full blocks. Outstanding timers, mixed ownership or a short request stop this pass. Each peer keeps its own reservation. Cancellation before collection returns unused credit. Peer removal invalidates that reservation. This mode changes no defaults. The stall, trace and refill controls accept `--turn-batch` without a label.
- `--window-progress LABEL` selects `TNG_UPLOAD_PROGRESS=window`. Complete plaintext v1 TCP seeds can report at 1 MiB or 200 ms per peer. Incomplete, encrypted and other connections retain 64 KiB or 25 ms. A time limit keeps the original threshold. Ratio and idle limits require immediate accounting. Each send updates the pending counter, and the task drains pending bytes on limit changes and disconnects. A scheduled reporting deadline can still be delayed by a busy runtime.

For the combined comparison, run the same four rounds on each of two
private copies. Every control uses selective wakeups with normal
progress. Both candidate switches must be present together. Each
policy sees both launch orders on each copy.

```sh
python3 scripts/compare_seed_turns.py target/my-packed-build/torrentngd \
  --round-progress --device-counters --output target/crossed-refills
```

For a head-to-head comparison with the two links and a local
rTorrent control, run the following in a fresh output directory.

```sh
python3 scripts/compare_compact_seed.py target/my-packed-build \
  --rtorrent /usr/bin/rtorrent --workload capped --tuned --round-progress \
  --output target/refill-comparison --repeats 6
```

To isolate the changes, use four client labels in
`scripts/native_seed_sweep.py`. Pass `--next-turn base --next-turn window`,
`--turn-round round --turn-round both` and
`--window-progress window --window-progress both` with otherwise
identical tuning. The live refill, stall and trace scripts take
`--turn-round` and `--window-progress` without labels. Use a fixed
request seed and compare worst-peer p99 as well as rate, CPU per GiB
and sampled peak proportional memory.

### Separate refill timing from progress reporting

Run all TorrentNG arms on a single private copy. The `round` candidate
changes only the refill deadline relative to `base`. The `pack` arm
also changes progress reporting. The fourth arm runs rTorrent if
supplied, or uses windowed reporting alone. Each block of four rounds
places every arm in every launch position once and balances which
arm runs first in each pair. Use a fresh output directory.

```sh
python3 scripts/compare_compact_seed.py target/my-packed-build \
  --isolate-refills compact --workload capped --tuned --repeats 4 \
  --cpu-steal --device-counters --rtorrent /usr/bin/rtorrent \
  --output target/refill-only
```

### Check live seed accounting

Run the following twice, adding `--qbit-snapshot` on the second run
to check the compatibility API. Use an empty scratch location on
executable storage. Every case uses a new private daemon and fixture.

```sh
mkdir -p target/accounting
python3 scripts/native_seed_progress_control.py target/my-packed-build/torrentngd target/accounting
```

The peer requests one verified block at a time. The probe waits for
an initial notification, adds an idle limit, removes it and checks
the exact total after a disconnect or a zero-minute seed limit.
Timers and request scheduling can add latency to either observation.
Only native torrent detail reads the live registry. The compatibility
list can reuse its snapshot for 750 ms, so it can report a later time
even if the actor has already processed the bytes. The probe does
not infer ratio enforcement for an imported seed with zero downloads.

### PGO and code placement

The code-placement experiment uses LLVM BOLT to learn a function order and LLD
to apply it during the normal Rust PGO link. It does not execute BOLT's rewritten
planner output. Full BOLT rewriting and regular-page rewriting remain rejected
configurations in the [layout report](../certification/reports/TorrentNG-seed-bolt-screen-20261023/README.md).
The same report records the separate link-order qualification, its exact binary
identities, and the remaining rTorrent gap. Do not infer CPU improvement from a
smaller resident executable or promote a new build from the archived scores.

On Linux with LLVM BOLT 20 and `merge-fdata-20`, train the layout against a clean
source checkout and its already validated PGO profile:

```sh
python3 scripts/native_seed_function_order.py train \
  --repo /absolute/path/source --pgo-profile /absolute/path/training/seed.profdata \
  --output /absolute/path/layout-training --client-cpus 0-1
scripts/build_native_pgo_release.sh /absolute/path/training/seed.profdata \
  /absolute/path/ordered-build /absolute/path/source \
  /absolute/path/layout-training/function-order.txt
```

Training builds a PGO input with relocations, freezes that executable, instruments
it, runs the four-shape corpus, and merges only its daemon profiles. The input,
instrumentation, corpus, tools, merged profile and generated order are recorded.
The `generate` subcommand also accepts an existing pinned input binary and BOLT
profile with their manifests, avoiding unnecessary retraining during analysis.

The fourth build argument is optional. Without it the PGO build path is unchanged.
With it, the build checks order contents, source digest, compiler, PGO profile and
selected feature identity before linking, and records the order in the output
manifest. Changed inputs require retraining. No application release setting,
worker count, allocator or storage policy is changed by this option. Every output
artifact needs independent paired CPU/PSS validation and functional coverage;
the helper does not declare a performance pass.

To isolate placement on Linux x86-64, run the following experiment from a
clean checkout with GNU nm, a C compiler driver and LLD. Use a fresh scratch
path each time. The unique linker path also makes Cargo rerun the final link
when only the training order changes.

```sh
experiment=$(mktemp -d)
ln -s "$PWD/scripts/seed_layout_pair.py" "$experiment/cc"
TNG_LAYOUT_ORDER=/absolute/path/layout-training/function-order.txt \
TNG_LAYOUT_PAIR="$experiment/results" \
cargo rustc --locked --release -p torrentngd --bin torrentngd -- \
  -C linker="$experiment/cc"
```

To include the code used when the last torrent is removed, train the
[current executable](research/seed-residency-20261215.md) with
`TNG_LAYOUT_TRAIN_PARTS=2 TNG_LAYOUT_TRAIN_DETACH=1` in place of
`TNG_LAYOUT_ORDER` above. Configure `TNG_LAYOUT_BOLT` and
`TNG_LAYOUT_MERGE` for the matching LLVM tools. The equivalent
`train-exact` command accepts `--train-detach`. Each partition starts
one additional private daemon with a synthetic 32 MiB fixture. It
checks the exact info hash and seed state, removes only the test entry,
waits for the list to become empty, and hashes the retained file. The
trainer requires a clean shutdown and exactly one new nonempty profile.
The per-partition manifest records both profile inputs. Use independent
transfer runs to check CPU and latency. No user torrents or live
service endpoints participate in training.

The helper links twice while rustc still has all the same input objects.
It checks the training manifest's order hash and count and selects exact
text symbols defined by the regular executable. Compare `ordinary` and
`ordered` under `results` with the same sweep. Check `comparison.json` for
the matching fraction and binary hashes. Save the linker warnings alongside
the results. The linker can ignore shared symbols even when they have a
matching local name. A historical planner can be useful for a controlled
experiment across revisions. This output is separate from release
qualification and does not satisfy the PGO build manifest checks.

Pass `--features seed-mmap` to both training commands and `seed-mmap` as the fifth
build argument (an empty fourth argument selects no function order). Training
then exercises mapped activation and buffered fallback in separate processes
using the same feature-enabled executable. Additional workload environment
settings in the corpus are preserved. Default-feature profiles are rejected for
feature-enabled builds, and vice versa.

The build helper and layout trainer stage profiles under content-hashed paths;
the helper also stages linker-order files by content hash. Cargo fingerprints
compiler arguments, so replacing profile/order contents at one unchanged path
must not silently reuse an older optimized artifact. Keep frozen measured
executables and their manifests separate from reusable target directories.

Unset `CARGO_ENCODED_RUSTFLAGS` even when its value is empty. Cargo gives it
[precedence over `RUSTFLAGS`](https://doc.rust-lang.org/cargo/reference/config.html#buildrustflags),
so accepting an empty override could silently omit the intended PGO flags.

Direct ready-range hits, duplicate-miss coalescing, and worker activation hysteresis
were conditional research suggestions, not established improvements. The typed
storage lifecycle and diagnostics implement their prerequisites. They deliberately
retain worker-side path validation and the two-worker default until operation
counts justify more policy. Arena-one, one-worker, opt-z, and blended PGO profiles
were rejected tradeoffs in the review and are not promoted by this implementation.

## Explicit compiler optimization experiments

Release defaults remain `opt-level = "s"`. PGO training/validation and function-order
training/validation accept `--opt-level s|3`, defaulting to `s`. The release helper
accepts the same selection as its optional sixth argument:

```sh
python3 scripts/native_seed_pgo.py train --repo /path/to/frozen-source --output /path/to/pgo-opt3 --features seed-mmap --opt-level 3
python3 scripts/native_seed_function_order.py train --repo /path/to/frozen-source --pgo-profile /path/to/pgo-opt3/seed.profdata --output /path/to/layout-opt3 --features seed-mmap --opt-level 3
scripts/build_native_pgo_release.sh /path/to/pgo-opt3/seed.profdata /path/to/target /path/to/frozen-source /path/to/layout-opt3/function-order.txt seed-mmap 3
```

Only `3` adds `-Copt-level=3`; `s` retains the workspace flags unchanged. Compiler
and inherited Cargo profile overrides remain rejected, even when they agree with
the requested level. PGO, BOLT input/training, function-order and build manifests
record `optimization_level`; validation rejects mixed levels. An absent legacy
field means `s`, never `3`. Separate training is required for each level. Changing
levels changes Cargo's compiler flags, while content-hashed profile/order paths
continue to invalidate stale inputs in reused target directories.

This enables a controlled combination of opt-level 3, PGO and function ordering;
it does not establish that layout offsets opt-level 3's earlier memory regression.
Qualify CPU and PSS together with matched source, features, workloads and build
provenance, including API activation and held-out transfer shapes.

## Historical evidence corrections

The [matched rTorrent follow-up](../certification/reports/TorrentNG-seed-poll-boundary-20261023/README.md)
ran both normal and PGO builds before and after an explicit peer polling
boundary, plus the pinned native rTorrent/libtorrent comparator. That boundary
reduced PGO code size but failed the joint CPU/PSS qualification gate and was
reverted. The complete evidence is retained. Current main PGO still exceeded
rTorrent's CPU and PSS in the matched workload; previous PGO gains do not imply
client parity.

The earlier preflush-removal executable with SHA-256
`b13f157809d98bdc052017f83bd2369685f7221116d8269837120f6af07cd263`
was an unpromoted experiment. Later worker, arena, decoder, obligation-lock,
batch-16, and compiler-profile controls that reused it are comparisons against
that artifact, not an established clean-main baseline. Their same-binary
configuration comparisons remain usable within that scope. This change retains
the preflush and starts its control at clean commit
`e01511ef30ba6983d5337d43d6cb8e03f52298df`.

The historical compact-release CPU values 1.90 and 0.73 are seconds per 256 MiB
transfer, equivalent to 7.60 and 2.92 CPU seconds/GiB. The worker report's GiB labels
were incorrect. Keep those older host results separate from October 22–23 screens.
This erratum preserves original evidence rather than rewriting recorded results.

Implementation tests, release transfer checks, and the local ten-round comparison
are recorded in the [validation report](../certification/reports/TorrentNG-owned-seed-pipeline-20261023/README.md).

## Rate, storage and window experiments

The standard upload path uses workers and checks available credit before
preparing a group. A complete eight-block upload uses the 128 KiB pool
class. Each grant keeps cancellation, settlement and refund accounting. A
connection returning from idle gets a bounded lead in virtual service order.
Queued demands and unsettled grants keep their existing positions.

The default `TNG_UPLOAD_PACED_BATCH=auto` applies funded turns only when
multiple registered peers share one torrent, the global cap is between 8
and 62.5 MiB/s inclusive, and both limits allow a full eight-block group
within the shared time budget. With two to four registered peers, including
idle peers, the target rises to 16 contiguous blocks (256 KiB) if both
limits allow that much in 15.625 ms. That requires at least 16 MiB/s.
The rate tree checks eligibility again before granting credit. A smaller
request prefix can still proceed. The rotation budget stays at 62.5 ms
of payload. These budgets do not guarantee a wall-clock latency.

A connection can exceed eight outstanding jobs only for one group admitted
with no other payload in flight on that connection. The global limits of
64 jobs and 16 MiB still apply, with one job charged per block. Faster,
slower, uncapped, single-peer and cross-torrent transfers use ordinary
admission. Set `TNG_UPLOAD_PACED_BATCH=0` or use `--unpaced` in a trace to
force ordinary admission. The following alternatives are opt-in.

- `TNG_UPLOAD_PEER_OWNER=1` groups up to 16 complete v1 TCP seed
  connections on one task per capped torrent. Admission checks the
  global and torrent limits at connection setup. Super-seeding, partial
  content, v2 connections, uTP, mixed outgoing transport policies and
  overflow keep independent tasks. Connections keep their placement
  during live limit changes. The rate tree rechecks limits at each grant.
  The owner polls one snapshot of ready connections at a time. A peer
  that wakes itself waits for the other ready connections in that
  snapshot. The owner yields after at most 16 polls and shuts down when
  the last peer leaves. Socket reads, writes and file validation remain
  in each connection's existing protocol loop.
- `TNG_UPLOAD_TURN_WAKE=next` lets an automatic grant wake just the
  next connection when every remaining wait belongs to a single async
  request per peer, the peers are waiting for a change in service order,
  and up to four peers share one eligible torrent. The target is the
  demand at the head of the rate scheduler. Ambiguous ownership, timed
  waits and missing listeners keep the ordinary broadcast. Limits,
  refunds, cancellation and membership changes still wake all affected
  waiters. Omit this variable for the default broadcast. Use `--next-turn`
  in live traces or `--next-turn LABEL` in a sweep. Use automatic pacing
  for that client. Both reports check that the mode stays fixed per label.

- `TNG_UPLOAD_REFILL_WAIT=1` is an experiment for a complete plaintext
  TCP v1 seed. After sending at least eight frames with at least eight
  more requests queued under a suitable cap, it can wait one millisecond
  on the existing intake timer. It holds no upload grant, frame or active
  read across the wait. An already buffered message, in-flight download,
  pending dispatch or active read rules it out. Commands interrupt the
  wait. On expiry the decoder gets its ordinary bounded intake before
  new work is dispatched. A message arriving on the wire during this
  pause can be delayed by the timer and by scheduling latency.
  Use `--refill-wait LABEL` for sweeps or `--refill-wait` in a live trace
  or stalled-peer test with automatic pacing. In a separate diagnostic
  sweep, `--drain-stats` records the number of consecutive requests
  admitted for processing in one pass (`requests` across `request_runs`),
  single-request passes (`request_singles`) and waits armed
  (`refill_waits`). These are application counts. Measure kernel context
  switches independently with `--thread-costs`.

- `TNG_UPLOAD_SEED_SLOTS=auto` lets a completed torrent use up to seven
  regular upload slots plus the optimistic slot. Only automatic pacing in
  a single active swarm with an eligible global limit can expand capacity.
  For each full 2 MiB/s of the lower effective limit, the policy can fund
  one 128 KiB turn per 62.5 ms. The normal four regular slots plus one
  optimistic slot remain the floor. Each selection round recalculates
  capacity and preserves rotation history. Rate and storage admission are
  still mandatory. Compare `--seed-slots` in a live trace without
  `--ready-together` when the ordinary control has fewer slots than peers.
  Omit the environment variable to retain the regular slot count.

- `TNG_UPLOAD_PACED_BATCH=wide` lets a connection use its entire pending
  window for a contiguous group of up to 16 blocks (256 KiB). It allows
  16 in-flight jobs per connection. Each block consumes a job, with the
  same global 64-job limit and global byte and memory admission. Automatic
  turns still require a single eligible swarm. A 16-block turn needs enough
  credit at both levels within 15.625 ms, with a rotation in 62.5 ms.
  Otherwise a funded turn can use eight. With ordinary admission the actor
  can assemble 16 requests and serve only the funded prefix. A short grant
  reduces the next group size. The V1 intake stops at the first non-request
  or its message bound. Use `--wide` in a live trace or `--wide LABEL` in
  a sweep. It may be combined with automatic seed slots.
- `TNG_UPLOAD_PACED_BATCH=fair` lets the least-served waiting connection on a
  torrent accumulate enough credit for a turn. The scheduler checks both
  buckets and the previous debt before reading. Another peer's progress, a
  cancellation or a policy change can move the turn. No payload is prepared
  while waiting. One block still has the normal borrowing rule. At most eight
  adjacent blocks qualify. The maximum target is 31.25 ms of payload for a
  lone peer and 15.625 ms per turn for shared peers, reduced to keep a
  rotation within 62.5 ms of payload. These are byte bounds, not wall-clock
  guarantees. Slower caps that cannot fit two blocks, caps above 62.5 MiB/s
  and global limits spanning multiple active torrents keep regular admission.
  The test tools accept `--fair LABEL` for a sweep or `--fair` for a trace.
- `TNG_UPLOAD_PACED_BATCH=1` allows a single registered upload peer to wait
  for sufficient credit to combine adjacent requests. The target fits in
  1/64 second at the slower of the two rates. At most two short sleeps are
  requested per admission, each at most 15.625 ms before timer granularity and
  scheduling delays. A peer or limit change interrupts the extra wait.
  It holds no credit or disk job. Normal rate waits still apply. Use
  `--pace LABEL` in the sweep or `--pace` in a TorrentNG trace to test it.
  Record latency and CPU together. With multiple registered peers this
  optimization does not wait for a larger group. At an effective cap
  between 2 MiB/s and 62.5 MiB/s inclusive, one registered peer with
  no rate waiters keeps only one group pending. It targets as many
  16 KiB blocks as fit within 1/64 second, up to eight. Another
  registered peer or a faster rate restores normal read concurrency.
  Short blocks still settle against their actual payload bytes.

- `TNG_STORAGE_PEER_READ_NOWAIT=recent` also allows reuse of exact
  completed reads across connections on eligible local Linux mounts.
  The fixed 125 ms window begins with the pre-read metadata sample.
  A hit requires the original handle to be alive, a cached path lookup
  without symlinks, matching device, inode, size, modification and change
  times, and the same invalidation generation. An unavailable check or a
  miss sends the read to a worker. This experiment shares the existing
  read cache and admission budget. Each insertion limits the cache to
  four entries and 512 KiB, subject to tighter existing limits. Expiry
  prevents reuse. Eviction or reclamation frees retained storage.
  Compare `--recent LABEL` in a sweep or `--recent` in a trace. For the
  latter, use `--spread-pieces` on all clients to stagger each receiver's
  starting piece while checking the full payload. Shared hits also count
  as cache hits.

- `TNG_STORAGE_PEER_READ_NOWAIT=resident` tries to reuse an immutable slice
  from the bounded read-ahead cache on eligible local Linux mounts. The
  original source must still be live. The current non-symlink path, file
  identity, extent and invalidation generation must agree. Contended
  admission, a cache miss or unavailable path validation returns to the
  worker. The mode does not issue a speculative data read. Compare it with
  `--resident LABEL` in a sweep or `--resident` in a trace. The read-ahead
  cache hit counter includes these hits. The NOWAIT data-read counter
  records only actual file reads.

- `TNG_STORAGE_PEER_READ_NOWAIT=auto` tries cache-only reads on supported local
  filesystems with scheduler headroom. A miss, slow operation or unavailable
  identity check falls back to a worker. Explicit `1` requests the probe on
  other eligible local filesystems. Use `0` for the standard path.
  The sweep option `--nowait LABEL` sets `auto` for a named treatment.
- `TNG_STORAGE_SHARE_PEER_READS=1` lets eligible buffered reads join an
  identical dispatched read through a bounded table. Each caller keeps its own
  deadline, cancellation and transfer accounting. Track
  `torrentng_storage_peer_read_shared_hits_total` alongside backend operations,
  cache hits, queue times and CPU. Never infer physical reads from worker jobs.

The adaptive download controller can exceed its ordinary per-peer ceiling
only with sustained delivery samples, a measured delay, a larger peer queue,
and a healthy device backlog. The upper bound is 512 blocks. Credit,
availability, outstanding work and memory can reduce it. When all 64 v1
completion slots are occupied, the actor stops taking more block deliveries
until a slot becomes available. A momentary burst alone does not shrink
the measured network window.

Run the following examples with an existing empty scratch directory and a
release binary. They use disposable data and loopback peers. The daemon's
listener policy still applies. The trace's session CPU clock includes control
work, join delays and receiver verification. Keep it separate from the
payload-only measurement in the native seed benchmark.

```sh
python3 scripts/native_download_window_probe.py "$daemon" "$scratch" --protocol v2 --delay-ms 50 --reqq 512
python3 scripts/native_seed_trace.py "$daemon" "$scratch" --mode clock --peers 2 --join-ms 100 --cancel-every 4 --change 16
python3 scripts/native_seed_trace.py "$daemon" "$scratch" --mode live --pages
```

- The download probe uses a deterministic single file and a response delay
  per request. The hybrid case addresses the v1 hash. No WAN loss or uplink
  bandwidth model is applied.
- The clock trace schedules bursts of eight blocks, caps ordinary outstanding
  work at 64, and records departures from the intended schedule. A request
  followed immediately by its cancel can race a reply. The final file must
  still match SHA-256. A slow run can miss its deadlines. Live mode refills
  whenever eight slots become available. A late peer's scheduled join includes
  that peer's registration and handshake.
- `--rtorrent` uses the rTorrent executable and its local SCGI endpoint.
  `--change` sets a temporary global cap and checks readback on both clients.
  `--torrent-limit` targets the TorrentNG torrent instead.
- Linux `--pages` samples the main executable's present page-table entries,
  grouping consecutive file offsets by observed phase membership. It does
  not read physical page numbers. A page may be resident due to fault-around
  or prefetch. The three snapshots cannot establish instruction execution,
  first-touch time or transient peaks. The additional `mapping_pss_kib`
  table uses smaps to separate the executable's code and remaining mappings,
  shared libraries (including rTorrent's libtorrent), the single-file
  fixture, other files, the heap and other mappings without inodes. File
  mappings can include private pages. Compare like groups between clients.
  Process PSS and anonymous memory use a separate smaps_rollup read.
  Per-mapping rounding and sample timing can cause small differences.
  The output keeps no filenames, addresses or physical page numbers.

To retrain, use `certification/benchmarks/seed-rate-corpus.json` with
`scripts/native_seed_pgo.py train` and `scripts/native_seed_function_order.py train`.
Use the same exact Rust release for all steps. Set `TNG_PGO_TOOLCHAIN` to
override the default version for a controlled experiment. Preserve the
manifest and validate the profile against the source, features and toolchain
before linking. Keep the validation workloads out of training.

### Nonadjacent peer reads

On the positioned-read worker backend, TorrentNG can dispatch multiple
nonadjacent v1 requests to one worker. Each request must describe a full
16 KiB block on the same file with matching wire and storage coordinates.
The first two offsets must be physically nonadjacent. Sequential prefixes
stay on their existing path. Padding, cross-file requests, urgent reads
and v2 translations retain their existing handling.

Each block still needs its own read credit and upload allowance. The
worker uses one file handle, one device permit and one bounded frame.
It reads only the requested ranges in order. A failed read or a changed
file identity discards the entire frame. Cancelled blocks keep their
original slots and are omitted from the response. The scheduler counts
each positioned read, with a shared completion time for all blocks.
Prepared job counters count the single dispatch.

`TNG_STORAGE_SCATTER_READS` is read when the mount scheduler is created.

| Setting | Maximum group size |
| --- | --- |
| Unset or `auto` | Four when the connection can overlap two reads. Eight for a single paced turn. |
| `2`, `4`, `8` | Fixed upper bound for controlled comparisons on an eligible backend. |
| `16` | Experimental 256 KiB ceiling on a backend eligible for automatic grouping. Requires existing read and rate credit for every block. |
| `0` or an invalid value | Independent reads for nonadjacent blocks. |

Automatic grouping applies to SSD and NVMe profiles and to unidentified
devices on ext4, XFS, Btrfs or tmpfs. A known HDD or network profile on
either the mount or its detected device always disables it, including
with a fixed override. A filesystem type alone cannot tell whether a
hidden backing device rotates. Use `0` to opt out when that matters.
A fixed size through eight can test an otherwise unidentified device. Rate limits,
available work and the existing admission bounds can shorten any group.

The 16-block option lets a single eligible turn cover the full 256 KiB
already allowed for contiguous requests. It leaves connection limits,
fairness, rate accounting and queue depth unchanged. A reduced grant can
still split the group. With `window` advice, groups larger than eight can
widen only the first miss, up to 1 MiB. Compare on a local test mount
with `--scatter LABEL=16` and watch the slowest peer's p99.

### Blocked senders and ready groups

A peer can have a completed upload and another read awaiting credit.
If its write returns `Pending`, that peer cannot poll the waiting read.
The scheduler removes the peer's unfunded upload demands from the
fairness queue on the first pending write poll and wakes the affected
torrent. Outstanding reservations, partial writes, virtual finish time,
and download demand keep their owners. The suspended reads ask for
credit again once the peer can poll them. This behavior is automatic.

Three opt-in settings isolate different costs. Each is off by default.

| Setting | Scope | Effect |
| --- | --- | --- |
| `TNG_UPLOAD_DRAIN=1` | Plain v1 TCP peer | Poll a started sibling once without waiting. Two live, fully funded groups can share one vectored write of at most eight frames. Each frame keeps its own coordinates and each group keeps its own grant. |
| `TNG_STORAGE_PEER_READ_NOWAIT=retained` | Eligible local Linux mounts | A cache lookup can serve a group from one versioned backing, including reordered offsets. Check file identity, size, modification and change times, generation and age. A miss follows normal admission. Saving backs off with lookups. |
| `TNG_STORAGE_SCATTER_PREFETCH=1` | Eligible Linux ext4, XFS or Btrfs scatter jobs | Hint each already admitted range with `POSIX_FADV_WILLNEED` on the worker before the first blocking read. Every range still requires an exact read. |

The drain path yields to queued controls and buffered input. It excludes
mapped and individual fallbacks. A pending sibling never delays the
first group. A completed sibling that cannot join is kept for ordinary
settlement. Write progress charges payload bytes across grant boundaries,
including any partially written frame. Only whole frames retire requests.
Retained groups share the existing cache and resource limits. A packed
entry describes independent offsets, expires after 125 ms and never
makes the gap between two blocks eligible.

Use `--drain LABEL`, `--retained LABEL` and `--prefetch LABEL` in
`native_seed_sweep.py`. Use `--drain-stats` in a separate run with
instrumented TorrentNG builds. This records connection totals, without
per-request log traffic. The report rejects those diagnostic rows.
Cases 9–15 extend the validation corpus without changing the default set.

| Case | Receiver workload | Starting state |
| --- | --- | --- |
| 9 | Four peers request the same shuffled sequence under 16 MiB/s | Each peer verifies 16 MiB independently. Arrival times can differ. |
| 10 | One shuffled 512 MiB transfer | Use the natural cache state after recheck. Check process backing reads. |
| 11 | One shuffled 96 MiB transfer | Sync and advise eviction only on the private client copy. Inspect `pages_before` before calling it cold. |
| 12 | One shuffled 512 MiB transfer | Read the private copy and require full page residency before starting. |
| 13 | One shuffled 96 MiB transfer | Same residency check as case 12, matching the size of cases 6 and 11. |
| 14 | Four shuffled 16 MiB copies sharing 16 MiB/s | Same residency check, matching case 7. |
| 15 | One sequential 128 MiB transfer | Same residency check, matching case 5. |

Use a disk-backed output directory and `--os-counters` for the storage
cases. `mincore` checks the starting state in cases 11–13. Page
residency can change during the transfer. Cache state below the guest
is outside the measurement. For a filesystem comparison, run the same
warm case and seed with a tmpfs output directory as a separate series.

The separate stall probe fills a TCP send queue, keeps its receiver
paused through the other receiver's download and verifies both files
after recovery. It requires the Linux IPv4 loopback socket table.

```sh
taskset -c 5-8 python3 scripts/native_seed_stall.py "$daemon" "$scratch" \
  --client-cpus 1-4 --limit 16 --seed 734072
```

Use `--no-stats` with an older daemon that lacks drain counters.
Repeat with `--limit 0` and add `--drain` or `--retained` to test the
experimental policies. Compare the entire pause and first-payload wait
alongside the interval between first and last payload. A healthy receiver
that only starts after another connection times out fails this check.

### Disk submissions and cache-only scatter reads

The handoff experiment affects scattered peer reads for plaintext v1
TCP connections. The default submits each job independently. Use
`TNG_UPLOAD_HANDOFF=queue` to stage at most one job for the duration of
the current synchronous poll. If a second job reaches the same queue,
publish two independent FIFO entries under one lock and notify one
worker. A single job is submitted before the poll returns. No wait or
timer is added. Each job must already hold its own funding, device,
mount, byte and read admission. A queue with one free entry accepts
the first job and rejects the second. Cancellation and deferred errors
are checked against the slot generation.

`TNG_UPLOAD_HANDOFF=wake` tests the other direction. Only scattered
read completions with the same parent waker can share a wakeup. The
peer re-arms that signal before polling its slots. Other controls
and timeouts retain independent wakers. `both` combines the two tests.
Use `--handoff LABEL=queue`, `--handoff LABEL=wake` or
`--handoff LABEL=both` in the sweep. The trace and stall tools take
`--handoff MODE` for their single client.

Use `--handoff-stats` separately. Per-peer summaries report the number
of scatter submissions (`offered`), the sum of available pairs within
each poll (`possible`), actual double enqueues (`pairs`), completion
signals reaching the coalescer (`signals`) and calls through to the
parent (`forwarded`). Queue notifications, calls to a waker and actual
context switches are different quantities. Keep the latter in timed
runs with `--thread-costs`. Never pool the instrumented rows with them.

On eligible local Linux ext4, XFS and Btrfs mounts, set
`TNG_STORAGE_PEER_READ_NOWAIT=scatter` to try each already admitted
range with `preadv2(RWF_NOWAIT)` in wire order. This mode does not
change sequential read policy. The descriptor must already be cached.
Both path checks use cache-only resolution. A short read, cold page,
unsupported operation, contended descriptor, changed path or invalidated
generation discards the whole probe and runs the usual worker with the
same permits. A successful scatter probe taking at least 1 ms sends
the next 16 groups to workers. Repeated slow successes double that
pause up to 1,024 groups. A fast hit resets the streak. A slow miss
still skips at least 1,024 groups and repeated misses back off as
before. Sequential policies are unchanged.

The NOWAIT counters count requested blocks, and backend totals include
successful ranges discarded on a later miss. Use `--scatter-nowait LABEL`
in the sweep or `--scatter-nowait` for the trace and stall tools.
This mode is mutually exclusive with the earlier NOWAIT and retained
read settings. It is off by default.

On the same eligible filesystems, `TNG_STORAGE_SCATTER_PREFETCH=adaptive`
or `--adaptive-prefetch LABEL` measures the unhinted worker read loop
on each open descriptor. Two consecutive groups taking at least 200 µs
allow up to eight groups of hints for that descriptor. Another unhinted
sample must be slow to renew the burst. A fast sample clears the streak.
Time spent waiting for admission, opening the file and acquiring a
frame is excluded. A scheduling pause during the loop can still count.
Only successful groups passing the identity check train this policy.
Hints stay within admitted nonurgent ranges, and successful NOWAIT
probes never use them. Reopening a file starts with no history.
This is a separate opt-in from unconditional prefetch (`1`).

### Separate warm reads from cold misses

On local Linux ext4, XFS and Btrfs, `TNG_STORAGE_PEER_READ_NOWAIT=hybrid`
applies the existing sequential and scattered policies together. They
have independent backoff counters. A burst of cold scatter misses cannot
disable a sequential hit. Select `--hybrid-nowait LABEL` in the sweep.
The trace and stall probes take `--hybrid-nowait` without a label.

`TNG_STORAGE_SCATTER_PREFETCH` also accepts these experimental values
for nonurgent worker reads. All are opt-in. A worker probes the funded
ranges into its own frame with a single file lease. It retains complete
blocks, submits advice on EAGAIN and finishes every remaining range with
an exact read. A short result or other error stops probing. Path and file
identity checks still apply. A failed inline probe contributes no data
to the worker frame.

| Setting | Sweep argument | Cache advice after a miss |
| --- | --- | --- |
| `miss` | `--miss-prefetch LABEL` | Only the requested block. |
| `cluster` | `--cluster-prefetch LABEL` | The aligned 128 KiB region containing each full, aligned 16 KiB miss. |
| `extent` | `--extent-prefetch LABEL` | The first miss can cover 256 KiB for 2–3 blocks, 512 KiB for 4–7 or 1 MiB for 8–16. Later misses get exact hints. |

For a separate retry trial set `TNG_STORAGE_SCATTER_PREFETCH=feedback`
with `TNG_STORAGE_PEER_READ_NOWAIT=hybrid` or `scatter`. In the sweep
select `--feedback-prefetch LABEL` and the matching NOWAIT mode. This
uses the same first-miss extent advice. During scatter backoff the
descriptor must earn retries. Four consecutive worker groups must each
complete every block with NOWAIT and finish the measured worker interval
in under 200 µs. At most 16 groups can then try inline during that pause.
A slow or incomplete worker observation resets the count. A short or
failed retry goes back through the exact worker path. Reopening a file
starts with no credits. A retry never shortens another file's cooldown.
The ordinary path and all earlier prefetch choices remain available.

Short and unaligned blocks get exact hints. The two wider modes may
populate adjacent file pages in the kernel cache. They never return
unrequested bytes to a peer. The total advised length is below nine
times the group's bytes. This bounds the hints. Kernel read-ahead,
device requests and physical reads can differ. Sparse access, peers
that disconnect early and shared disks can make the extra I/O costly.
Use the exact mode as a control. Trace and stall accept `--miss-prefetch`
and `--scatter 8` to exercise the worker path with larger groups.

### Grouping worker misses

The following two Linux modes are off by default. Set
`TNG_STORAGE_SCATTER_PREFETCH` on the daemon or use the sweep flags.

| Mode | Sweep flag | Maximum hint policy |
| --- | --- | --- |
| `merge` | `--merge-prefetch LABEL` | The same group budget as `extent`. Merge overlapping and adjoining advice within one MiB. |
| `window` | `--window-prefetch LABEL` | Like `merge`, except a full group of eight can hint one aligned MiB per distinct missed region for full aligned 16 KiB blocks. |

Use `--scatter LABEL=8` to allow full groups. Both modes first probe the
admitted requests on the worker. Only a would-block result earns advice.
Groups stay within one leased descriptor and one set of device permits.
Advice never bridges a gap between selected regions. The worker orders
unfilled offsets and can issue one `preadv` for adjacent blocks directly
into their original response slots. A short or failed vector leaves
the entire run for exact reads. The worker validates the file again
before returning the frame. Overlapping or repeated requests can make
the number of hints lower than the number of misses.

The wider `window` setting can advise eight MiB for a single 128 KiB
group. This can be expensive for partial downloads or shared storage.
Use a cold-file checkpoint and capture device bytes as well as device
request counts. File advice limits do not bound filesystem read-ahead.
Keep the ordinary mode or `merge` as a separate control.

Compare `peer_read_worker_hits`, `peer_read_worker_misses`,
`peer_read_worker_cold_groups` and `peer_read_worker_mixed_groups` in the
storage metrics. Hits and misses count blocks. Cold groups missed every
block. Mixed groups had both a hit and a miss. Incomplete probes can
contribute to neither group count. Inline hit and fallback counts stay
separate.

### Match the work before the first byte

The sweep retains the first-to-last-payload score. The additional
`full_cpu_ns` and `full_s` cover the interval from the connected
receiver's handshake through the final payload. With several peers this
runs from the earliest start to the latest completion. `--os-counters`
also records bytes read before the first payload sample.

Use `--vary-requests` for a fresh, shared order in each round. The fixture
stays constant. With one receiver and OS counters, `--read-checkpoint-mib 4`
records cumulative process read bytes after 4 MiB arrives. Outstanding
requests and kernel read-ahead can put reads ahead of delivery. The
probe still verifies the full payload. For a block-backed filesystem,
`--device-counters` brackets transfer and receiver verification with
Linux diskstats for the fixture device. The totals include other activity
on that device. Weighted I/O milliseconds divided by elapsed milliseconds
estimate average requests in flight, including writes. Do not use these
device totals as per-daemon attribution.

On a Linux VM, add `--cpu-steal` to the sweep or compact comparison
to capture steal ticks for the daemon's effective CPU set from
`/proc/stat` before the transfer and after receiver verification.
The raw `cpu_steal` record includes ticks per CPU, ticks per second
and elapsed nanoseconds. Divide the sum by the tick frequency, elapsed
seconds and CPU count for the fraction of available CPU time withheld
by the hypervisor. Zero may also mean the host exposes no steal time.
Use these readings alongside the process and thread counters. They
cannot attribute a delay to an individual process, correct CPU scores
or justify dropping slow rounds.

### Measuring memory with several active torrents

For a Linux comparison of executable layout and allocator settings, run
the same-object pair against stock rTorrent with four **different** private
32 MiB torrents. Use an output path on the volume being measured. The
script generates and verifies each file separately. Each torrent has one
receiver offering 8 MiB/s with randomized requests and a window of 32.
This is a paced memory comparison. It cannot establish maximum throughput.

```sh
taskset -c 5-8 python3 scripts/native_seed_multitorrent.py \
  --ordinary "$experiment/results/ordinary" \
  --ordered "$experiment/results/ordered-relr" \
  --rtorrent /absolute/path/to/rtorrent --client-cpus 1-4 \
  --repeats 4 /absolute/path/to/new-multi.jsonl
```

The optional `--lean` switch substitutes one glibc arena, verification
chunks, a startup trim and hybrid reads for the untreated layout arm.
In the single-torrent sweep, use `--one-arena LABEL` or `--two-arenas LABEL`
and optionally `--trim-startup LABEL` to isolate those settings.
`TNG_DAEMON_TRIM_STARTUP=1` asks glibc to release free pages once after
building the router on Linux GNU system-allocator builds. The daemon
does no periodic trimming.

Use a compatible glibc loader for RELR. The `pure` and `layout` arms
use identical runtime controls. The `packed` arm uses the same ordered
binary with two glibc arenas and scoped verification buffers. The `rt`
arm measures rTorrent. The script balances positions every four rounds.
`active_pss_kib` is median PSS during the overlap of all four payload
intervals. `peak_kib` includes the ramp and completion samples. The
process CPU clock spans the first payload through the last completion.
Every run needs a sample with all four transfers active.

### Comparing held-out workloads

Run the five validation cases against directly launched executables. The
example pins the daemons to four logical CPUs and the receivers to four
others. Change both CPU sets to match the test machine.

```sh
taskset -c 5-8 python3 scripts/native_seed_sweep.py \
  --client "start=torrentngd:$baseline" --client "current=torrentngd:$daemon" \
  --client "rt=rtorrent:$rtorrent" --client-cpus 1-4 --repeats 10 \
  --output "$scratch/paired.jsonl"
```

For scattered reads, specify cases explicitly. Case 3 uses one receiver
paced at 16 MiB/s. Case 6 removes the daemon cap and offers 1 GiB/s with
64 requests outstanding. Case 7 uses four independent random orders with a
shared 16 MiB/s cap. Case 8 cuts the window to two requests on an uncapped
daemon. Cases 6–8 are opt-in. Case 5 is a sequential control.

```sh
taskset -c 5-8 python3 scripts/native_seed_sweep.py \
  --client "prev=torrentngd:$baseline" --client "off=torrentngd:$daemon" \
  --client "auto=torrentngd:$daemon" --client "rt=rtorrent:$rtorrent" \
  --scatter off=0 --case 3 --case 6 --client-cpus 1-4 --repeats 8 \
  --request-timings --os-counters --thread-costs --output "$scratch/random.jsonl"
python3 scripts/seed_sweep_report.py "$scratch/random.jsonl" \
  --clients prev off auto rt --candidate auto --cases 3 6 --repeats 8
```

Use `--scatter LABEL=N` to test a group limit of 2, 4, 8 or 16 on a TorrentNG
label, or 0 to disable grouping. Omit it for the build default. Compare
labels using the same executable to separate the runtime switch from changes
in code generation. `--request-timings` measures each request from send to
full response at the receiver. This includes any pacing delay while the
response waits in the socket. The report takes the largest per-peer
nearest-rank p99 for each run. It rejects partial timing coverage.

With `--os-counters`, `process.read_bytes` and `process.write_bytes` give
the change in the corresponding Linux `/proc/<pid>/io` fields during
measurement. Keep these separate from the application's positioned reads
and worker dispatches. Cached transfers can issue thousands of reads
without charging any storage bytes to the process during that interval.
Legacy files without both fields remain comparable to each other.

To isolate the high cap from the uncapped case, add
`--case 1 --case 5 --interleave-limits` and set `--repeats 6` with
three clients. Use a fresh output path. Both cases use the same fixture
and must differ only in upload limit. A full cycle takes twice as many
rounds as clients. Each client and cap combination occupies each position
once. Pairing each order with its reverse balances which one runs first.
Keep the output in execution order and pass `--cases 1 5 --repeats 6`
to the report. The additional `limit_comparison` divides the first
declared case by the second for the same client in each round. Its range
and counts are descriptive.

Each line includes the binary and fixture hashes, placement, round, workload,
payload CPU time, elapsed time, verified bytes, per-peer first payload timing
and memory samples. The sampler reads Linux process PSS every 125 ms. Brief
peaks may be missed. Monitor the whole system separately when comparing
kernel, cache, socket or desktop costs. For pending read sharing, add
`--client "shared=torrentngd:$daemon" --share shared --case 2`. Run externally
controlled tests with no co-located builds before drawing conclusions.

For a single `--pages` trace, use
`python3 scripts/seed_phase_symbols.py "$daemon" "$scratch/trace.json"`.
The tool matches the binary hash, reads executable ELF load segments, resolves
symbols through GNU binutils and attributes overlapping bytes once. It groups
generic instantiations by the first crate path. An attribution means code
occupies space in an observed page and is only an aid for layout experiments.

The delayed download probe supports `--assembly-mib 0` for direct writes and
`--assembly-mib 16` for an in-memory assembly comparison. Keep serving repeated
requests after sending each distinct block until the receiver verifies the
file. Use `--require-single-pass` on a reliable, lossless local link to fail on
any repeated request. The probe also reports receiver CPU from start through
the completion observation and Linux process lifetime RSS high water.

### Comparing service under a shared cap

```sh
python3 scripts/native_seed_trace.py "$daemon" "$scratch" --mode live \
  --ready-together --peers 4 --mib 16 --limit 16
```

Add `--rtorrent` for the corresponding rTorrent command. The probe waits for
every peer to be unchoked before starting this measurement. A daemon that
cannot admit that many peers together can time out at this barrier. Report that
separately from the ordinary join test. A staggered join and this barrier are
mutually exclusive. `common_service` covers only whole 250 ms intervals before
the first receiver finishes. Each contains total received blocks, the number of
peers with zero service, and Jain's fairness index. An interval with zero total
service has no defined index. Count those intervals separately. Never average
them away when comparing latency or smoothness.

### Checking paired results

Declare the intended cases, all client names and the number of complete rounds.
This lets the reader reject a missing final client or even an entire missing
round. The calculation checks derived metrics against the raw clocks and
rejects changed binaries, workload shape, placement or fixture identity.

```sh
python3 scripts/seed_sweep_report.py "$scratch/paired.jsonl" \
  --clients start current rt --candidate current --cases 1 2 3 4 5 --repeats 10
```

Compare like cases using candidate divided by control within the same round.
For CPU and PSS, smaller ratios are better. For throughput, larger ratios are
better. The report uses two-sided sign intervals for the median and corrects
across all three metrics, controls and cases declared for that sweep. These
bounds require independent paired rounds. A null interval means the sample
cannot support a finite bound at this coverage. The observed range is always
descriptive. Do not narrow the comparison family after seeing the data.


### Measuring a restored library

```sh
python3 scripts/native_catalogue_probe.py "$daemon" "$scratch" \
  --rows 1 1000 50000 --active 8 --seconds 5
```

Each size uses a new disposable library of paused private, single-piece
torrents. After restart the probe checks the native row count, samples
idle process CPU and PSS, validates every hash in a full compatibility sync,
then verifies and starts up to eight local seeds. It repeats the idle
measurement after each phase, without polling during the measured interval.
The seeds have no receivers. The health and row-count times start at process
launch and include polling delay. The sync time includes reading and decoding
the body. Loading 50,000 rows can take many minutes.

### Following a batch from dispatch to socket

Use a separate build for detailed traces. Logging can change the cost and
timing of every dispatch. Leave it off in a speed comparison.

```sh
cargo build --locked -p torrentngd --features seed-diagnostics
python3 scripts/native_seed_trace.py target/debug/torrentngd "$scratch" \
  --batches --mode live --mib 12 --limit 4
```

The trace enables JSON logs for the upload target only. It reports two
histograms per phase, one by block count and one by payload bytes. Requested
bytes refer to the group submitted for rate admission. A retry can therefore
appear twice. Funded bytes are reserved, prepared bytes reached the peer
loop, and sent bytes include a partially written final frame. These are
BitTorrent payload bytes. Protocol headers are excluded. Cancellation can
leave a prepared block unsent. A receiver's hash covers only useful payload.

The boundary field reports the first condition ending group formation.
A shorter funded group is counted separately. Unfunded blocks, withheld
prepared blocks, failed writes and interrupted preparations have distinct
counts. An attempted vectored write can be retried by the runtime. Use
`--os-counters` on the separate sweep to sample all Linux process read
and write call counts, minor and major faults, and user and system CPU
ticks at the payload boundaries. The measurements include all descriptors.
Neither measurement identifies physical disk requests or network packets.
Keep the precise process CPU clock as the primary measure.


### Attributing upload CPU

Pass `--label NAME` to each trace in a fixed-limit `--mode live --ready-together`
experiment. Append one JSON line per invocation to a common file, rotating
the order and including every client exactly once per round. Run
`scripts/seed_trace_report.py FILE --clients base fair rt --repeats 8` with
the labels and count used. It rejects mixed fixtures and incomplete rounds,
reports the worst peer's p99 per session and counts complete 250 ms intervals
with at least one idle peer while all peers still need data. The
`silent_intervals` subset counts intervals where every peer got zero bytes.
This distinguishes whole-swarm pauses from uneven distribution. Supply
`--candidate LABEL` for per-round CPU, speed and worst p99 ratios against
each control. `below_one` and `above_one` count ratios strictly below and
above one. Lower CPU and latency are better. Higher throughput is better.
The simultaneous bounds are null with too few independent rounds.

When the peer count exceeds the number of active upload slots, omit
`--ready-together`. The first receiver can start while others wait to be
unchoked. Each peer's `join_delay_ms` includes the connection and slot
wait for that mode. Waiting for all unchokes before allowing any requests
can stall a swarm. Keep slot turnover tests separate from the synchronized
CPU and latency comparisons.

For delayed demand use `--ready-together --mode live --request-lag-ms 750`
to hold back the final peer's requests after it connects. Keep those runs
separate from simultaneous reports. For a transition use `--change` with
a synchronized start. Inspect `observed_rates` for complete 250 ms intervals
on either side of the API call. A null rate means the phase had no complete
interval. Global updates also enable speed-limit mode. A per-torrent test
starts with an unlimited global bucket so an increase can take effect.

Use `--thread-costs` with `scripts/native_seed_sweep.py` for payload intervals
or `scripts/native_seed_trace.py` for full request sessions on Linux. Both
group task CPU, run queue time and voluntary and involuntary context switches
by worker type. Thread identity includes its start tick. Unmatched tasks and
the signed difference from process CPU are retained. Run queue accounting can
be unavailable or zero on some kernels. Concurrent task reads and the process
clock are separate observations. Use the process clock for comparisons and
check the snapshot cost and residual before attributing cost to workers.
Use the same instrumentation on every client in a matched case.


### Measuring group costs

Both live traces and payload sweeps accept `--thread-costs --os-counters`.
The process counters cover user and system ticks, read and write system
calls and minor and major faults. They include all process activity during
the sample. A read count can include socket traffic. For TorrentNG, compare
the separate backend operation count, prepared slots allocated plus reused,
and cache hits. The live probe requests fresh storage metrics after the
clock and memory snapshots. Keep instrumentation identical across each
comparison. Live and payload times have different boundaries.

### Measuring glibc allocation caches

For a glibc-linked system allocator, add `--tcache-count LABEL=0` to a
native sweep to disable per-thread caching for that TorrentNG process.
Counts 1 through 7 select how many freed allocations to keep per size
class. Omit the option for the allocator default. The runner clears
inherited tunables, records the count per label and rejects an identity
change across rounds. Check CPU cost alongside anonymous and proportional
resident memory with the same arena count, executable and transfer.
Other allocators may ignore this setting.

### Isolating ready writes from changes in code layout

Start with two builds made with the same Rust compiler and the same
`--pack-relocations --parts 4 --train-peer-owner` recipe. The reference
is the previous build you want to preserve. Training with a shared
owner affects function placement. All of these trials use independent
peer tasks at runtime. The eight-block profile includes
`glibc.malloc.tcache_count=1`, selective rate wakeups, and text reclaim.

```sh
python3 scripts/compare_seed_memory.py current --mode ready-screen \
    --workload short --rtorrent /usr/bin/rtorrent --device-counters \
    --output /var/tmp/ready-screen
python3 scripts/compare_seed_memory.py current --mode ready-turn \
    --workload capped --reference previous --rtorrent /usr/bin/rtorrent \
    --device-counters --output /var/tmp/ready-confirmation
```

The screen rotates control, write, turn and rTorrent through four launch
positions. The first three use the same executable. The write path tries
one vectored write of an already funded group. The turn path also checks
for commands, timers and incoming messages ahead of an eligible read
completion on alternating waits. Both resume the regular writer at the
first unsent byte on a short write. Both settings are experimental.
The ordinary daemon leaves them disabled unless `TNG_UPLOAD_READY` is
set to `write` or `turn`.

Use `ready-write` or `ready-turn` to compare the chosen setting with
the control, the previous build and rTorrent. Repeat with `warm` and
`evicted` to check for regressions outside the capped path. Give each
series its own output directory. Compare process CPU per verified GiB,
peak PSS, transfer rate and worst receiver p99 together. A lower CPU
cost against an older executable alone cannot establish that the
runtime change helped.

The separate `ready-reclaim` confirmation leaves direct writes and
polling off. It asks the existing Linux startup hook to drop clean code
pages a second time after the first eligible verified seed. The new
control uses startup reclaim alone. Use `--seed-reclaim` in the compact launcher to request
the extra attempt. A session already seeding cannot trigger a second pass.

The `ready-image` comparison changes only the startup mapping policy
on the new build. The image arm requests `TNG_DAEMON_TEXT_RECLAIM=image`.
It attempts to release a clean read-only mapping at file offset zero
along with the ordinary text release. It must cover both the program
headers and a static string and end before the executable code. The
daemon checks /proc/self/smaps for the executable device and inode,
private mapping, no shared or private dirt, no anonymous or swapped
pages and no memory locks. It skips the later read-only mapping where
the dynamic loader keeps relocated state. This option does not unmap
memory or drop file cache. Previously released pages can fault back in.

Use `ready-combined` to keep this mapping policy fixed for the new
build and compare the ordinary writer with the turn experiment.
Both comparisons include the earlier build with its original startup
policy and rTorrent. For a manual check add `--image-reclaim` to the
compact launcher. It cannot be combined with `--seed-reclaim`.
The native sweep accepts `--text-reclaim LABEL --image-reclaim LABEL`.

For warm and sustained capped ready trials, `results.json` reports
the historical median peak PSS limits of 9.86 and 10.64 MiB and the
paired 1.02 ratio limit against rTorrent. It also records the ratio to
the archived build when present. A larger rTorrent footprint cannot
hide a miss on the absolute target. The runner retains all raw results
including missed targets.

For manual checks the matching launcher options are `--group-blocks 8
--tcache-count 1`, with an optional `--ready write` or `--ready turn`
before the build path. The launcher preserves unrelated glibc tunables.
Use the comparison runner for clean, recorded environments.

With the separate diagnostics build, use `--work-stats` on a native
sweep. Sum `select_ns` and `collect_ns`, then subtract `receive_ns`,
`credit_ns` and `storage_ns` to isolate time spent choosing work and
checking completions. The underlying reads and receives are polled
inside these regions. Track `settle_ns` separately for charging,
retirement and refill decisions. Worker CPU is outside the peer timer.
Keep instrumented samples out of the performance comparison.

The same build counts outer driver polls and completed send batches.
Every driver poll increments exactly one of `polls_empty`, `polls_single`
or `polls_multiple`, based on how many sends completed at least one
frame in that poll. A vectored write spanning two ready groups counts
as one send. `sent_groups` totals those sends. A partial frame by
itself is excluded.

Each poll also ends in one of the following states.

| Counter | Meaning |
| --- | --- |
| `pending_credit` | Selection yielded with a pending rate grant |
| `pending_storage` | Selection yielded with a pending payload read |
| `pending_both` | Different read slots were waiting on both stages |
| `pending_select` | Selection yielded without one of those pending reads |
| `pending_write` | A payload write yielded |
| `pending_other` | The driver yielded outside selection and payload writes |
| `polls_finished` | The peer loop returned, at most once per peer |

A pending operation in a select branch that loses to a ready branch
does not count as a driver yield. These observations describe the
driver at suspension. They cannot identify which event wakes it later.
A task cancelled by its owner may never record a final return.

### Cold partial reads and disconnects

Run the sparse probe on Linux with paths to two direct executables and a
private scratch directory on a block device with diskstats. Pick the
same CPUs for each client. Save each command's output separately.

```sh
python3 scripts/native_seed_sparse.py "$CANDIDATE" "$RTORRENT" "$DISK_ROOT" --client-cpus 1-4 --take 64
python3 scripts/native_seed_sparse.py "$CANDIDATE" "$RTORRENT" "$DISK_ROOT" --client-cpus 1-4 --take 8
```

Each four-round rotation tries `extent`, `merge`, `window` and stock
rTorrent in every position. The TorrentNG settings include eight-block
groups, hybrid reads, one glibc arena and anonymous verification chunks.
A peer sends 64 requests together, each for one 16 KiB block from a
different 1 MiB piece of a cold 96 MiB payload. It closes after validating
the selected number of responses byte for byte against the fixture.
With `--take 8`, the sender may already have transmitted more data.
The response order and verified bytes are recorded. The check does
not require the same eight replies in the same order.

Sender read bytes and device counters bracket the handshake through
500 ms after disconnect. Divide by verified bytes to assess work per
byte consumed. Device counts include other processes. The observation
window can miss later activity. Keep these partial samples separate
from completed full-file transfers and throughput comparisons.

### Receiver refill cadence

Cases 14 and 16 both use four peers requesting 16 MiB apiece in
random order under one 16 MiB/s upload limit. Both allow 32 requests
in flight. Case 14 sends replacements individually. Case 16 waits
for eight free slots and sends eight requests in a single socket
write. The final group may be smaller. Latency starts at submission,
so it excludes the time a peer waits to form a group.

Case 17 keeps case 14's cap, warm pages, window and individual refills
but raises the file size to 64 MiB per receiver. Use it separately
with `--case 17 --vary-requests` to check whether a result persists
over 256 MiB of payload. Report the handshake-inclusive and payload
windows for each client. The longer run still includes startup.

Case 18 keeps the four receivers, 32-request window, random order,
individual refills and warm 16 MiB file from case 14. It lifts the
server cap and paces each receiver at 4 MiB/s. Run
`--case 14 --case 18 --interleave-pacing --vary-requests --os-counters`
with four rounds and two clients. Use `--cases 14 18` in the reporter
to compare server-limited to receiver-paced transfers within each
client. For longer runs use cases 17 and 19 in the same order. Each
peer receives 64 MiB, which reduces the influence of the initial quota
and the first throttle tick. The nominal total stays at 16 MiB/s. Compare observed payload
rates as well. Initial credit, backpressure and request arrival times can
change. This comparison measures the cost of the two delivery patterns,
including any changes in batching. It cannot isolate timer CPU.

Pass `--case 16 --case 14 --interleave-bursts --vary-requests` to
`native_seed_sweep.py`. Use four repeats for two clients to cover
every position. The same fixture and block order apply to both
clients and schedules within a round. Pass `--cases 16 14` to the
reporter for the grouped/individual ratios per client. This measures
receiver behavior, including the number of requests outstanding. It
does not change the sender's credit or group size. The comparator
rejects changes to any other workload field.

### TCP wakeups under an upload cap

Linux seed trials can set `TNG_UPLOAD_RCVLOWAT=4` or `8`. This applies
only to a complete plaintext TCP v1 seeder with enough queued requests
and a funded group. The engine checks for known control work and data
already in the decoder and requires no other outstanding upload reads
or downloads. Just before writing, it can raise the socket's receive
low water mark to 68 or 136 bytes. Those are the wire sizes of four
or eight ordinary Request frames. The option influences readiness.
It cannot guarantee the size of the next read.

After the write and grant settlement, the decoder can wake early.
A one millisecond timer bounds the intended collection period. Actual
time can include write, accounting and scheduler delays. A peer command,
a decoded message or expiry restores the original threshold. When
there is no message, the usual decoder poll precedes dispatch. Failure
to arm disables the trial on that connection. Failure to restore closes
the peer. An abort drops the owned stream.

Use `--rcvlowat LABEL=4` or `--rcvlowat LABEL=8` for a named TorrentNG
client in the sweep. The trace and stall probes accept `--rcvlowat 8`
or `--rcvlowat 4`. Use automatic pacing. The sweep rejects a simultaneous
`--refill-wait` on this label. When both environment variables are set
on a complete plaintext seed, the existing timer-only trial takes priority.

Add `--wake-stats` to a separate sweep. It implies `--drain-stats`.
The receive proxy counts calls to the waker installed by the awaited
peer decoder. Other task wakeups, opportunistic decoder polls and
kernel event counts are different quantities. Grant retries include
the scheduler's immediate second check when registering demand.
Deadline and notification counts cover subsequent wakeups in the
rate scheduler. Short-lived cancellations may leave waits unfinished.
The timing report rejects any records with these diagnostics.

Run the following control with a generated private fixture on two
local TCP connections. One connection keeps shared pacing eligible.
The other sends a speculative request, a standalone cancel, fragmented
requests, a final serial sequence and a half-close. The probe checks
the returned payload against the fixture. For the unmodified baseline,
omit the threshold option.

```sh
python3 scripts/native_seed_refill_control.py "$CANDIDATE" "$DISK_ROOT" --rcvlowat 8
```

## Distinguishing slow scatter reads from scheduler delays

On Linux, build with `--features torrentngd/seed-diagnostics` and add
`--scatter-stats` to a separate `native_seed_sweep.py` run. Give every
client label either `--scatter-nowait` or `--hybrid-nowait`. Use a
random workload with actual scatter groups. The flag implies
`--work-stats`, `--wake-stats` and `--drain-stats`. Use an ordinary
release with the same workload and all four flags omitted for scoring.

For each synchronous probe the daemon reads the calling thread's CPU
clock and context switch counters around the existing wall timer.
The CPU interval is slightly wider. It can exceed elapsed time on a
short call. Neither interval spans an await. Logging happens afterwards
and can affect the next group. Per-thread CPU includes kernel time.
A switch within the sampled interval is evidence of an interruption.
It cannot establish what caused the delay. The totals exclude work
that subsequently runs on a disk worker.

In `scatter_stats`, `skipped` counts groups sent directly to workers.
`retry` counts feedback attempts during a pause and `denied` counts
those without permission to probe. A miss after admission uses the
normal worker fallback. Among complete hits lasting at least 1 ms,
`slow_cpu_ge_1ms` counts those also consuming at least 1 ms of thread
CPU, `slow_switched` counts those spanning any context switch and
`slow_preempted` counts those spanning an involuntary switch. These
counts can overlap. Single and contiguous reads do not enter this
sample. Check covered blocks against delivered frames. The reporter
rejects rows containing probe data or allocation counters.

For builds with stage counters, `scatter_stats.stage_costs` partitions
attempts by actual group width, outcome and the number of stages reached.
Each bucket reports thread CPU in nanoseconds for the following stages.

| Field | Work included |
| --- | --- |
| `lease_ns` | Epoch, bounds, catalog lookup, admission and initial pathname check |
| `frame_ns` | Acquire an overwrite buffer from the frame pool |
| `read_ns` | Positioned cache-only reads, stopping on the first short read or error |
| `identity_ns` | Account for completed reads and check path, extent and generation on a full read |
| `finish_ns` | Retain the descriptor, charge the frame and record dispatch and completion |

Each early return charges cleanup to the last active stage. A skipped
group has no sample. For each attempt the stage costs sum to `cpu_ns`.
The `slow_` fields repeat that breakdown for attempts lasting at least
1 ms on the wall clock, including misses in their own buckets.
The four additional CPU clock reads on a hit are inside the measured
interval and can perturb cooldown. The clocks are diagnostic only.
The sweep accepts whole runs from older daemons without stage fields
and rejects partial, mixed or inconsistent records.

### Isolate rate timing and send overlap with paired buffers

Use `ready-pair-grid` to compare the two scheduler changes on the same
executable with sixteen-block scatter reads, two frames and an
eight-request TCP threshold. The four labels are `pair` (pulse timing),
`pair_cycle` (shared deadlines), `pair_credit` (one extra credit-checked
send) and `pair_combined` (both changes). All use unrestricted pairing.
Each label runs once per launch position across four rounds.

```sh
python3 scripts/compare_seed_memory.py target/release/torrentngd --ordinary \
  --mode ready-pair-grid --workload capped --output target/pair-timing
python3 scripts/native_seed_refill_control.py target/debug/torrentngd /tmp \
  --active-peers 4 --window 96 --scatter 16 --pair-frames --rcvlowat 8 \
  --turn-cycle --credit-refill
```

Use a release build for scoring and a separate `seed-diagnostics` build
for the live control. Omit either or both timing flags in the control
and specify `--turn-pulse` wherever `--turn-cycle` is absent. For compact
measurements, replace the executable with an owner-trained build directory
and omit `--ordinary`. Compare absolute memory only within a build recipe.

For a sustained comparison against rTorrent, run the following command.
It replaces the cycle-only arm with rTorrent and compares credit alone
against the other three clients.

```sh
python3 scripts/compare_seed_memory.py target/release/torrentngd --ordinary \
  --mode ready-pair-timing --workload capped --rtorrent /usr/bin/rtorrent \
  --output target/pair-capped
```

The two paired timing modes explicitly select `pread` on TorrentNG.
Linux automatic selection can choose `io_uring`, which skips the scatter
path even when the frame and width variables are set. For a standalone
sweep use `--paired-pread LABEL` alongside `--pair-frames LABEL` and
`--scatter LABEL=16`. Each such transfer must show at least 256 KiB
active in the 128 KiB class at peak and zero in the 256 KiB class.
These are necessary checks. The peaks alone cannot identify the owner
of each frame or prove every group used both buffers. The paired control
interleaves even and odd block indices to avoid contiguous reads and
checks the same peaks. A small window or low rate may prevent expansion.

The compact launcher selects `pread` when `--pair-frames` is set with
an automatic backend. An explicit backend still takes precedence. Other
launcher profiles and normal daemon startup retain their backend choices.

### Replay the compact pulse baseline with progress batching

For the four-receiver, 16 MiB/s sustained case, the December 17
[pulse study](research/seed-pulse-20261217.md) recorded 3.314 CPU-s/GiB,
10.338 MiB median peak PSS and 179 ms worst p99 for Collect. Use
`ready-progress` to measure the additional effect of batching progress
reports. Collect remains the control. Progress changes only
`TNG_UPLOAD_PROGRESS=window` on that file. Pulse retains the earlier
overlapping read policy. rTorrent is the fourth client.

Use the archived packed build directory if available. Otherwise build
the source at `77dd28e1091a7281bae627dbdaac645890a59123` with Rust
1.100.0 from a separate checkout. Run the comparison and accounting
control from current main. The example assumes mounted storage eligible
for cache-only scatter reads. Use a local SSD for the output directory.

```sh
(cd "$PULSE_CHECKOUT" && RUSTUP_TOOLCHAIN=1.100.0 python3 scripts/build_compact_seed.py \
  "$BUILD" --pack-relocations --train-peer-owner --parts 4 \
  --bolt "$BOLT" --merge-fdata "$MERGE_FDATA")
python3 scripts/compare_seed_memory.py "$BUILD" --mode ready-progress \
  --workload capped --rtorrent "$RTORRENT" --output "$RESULTS"
python3 scripts/native_seed_progress_control.py "$BUILD/torrentngd" "$SCRATCH" --collect
```

The comparison checks the source digest, compiler, training workloads,
partition count, executable hash against its own manifest, launch order,
fixture hash, request seeds and runtime flags. All TorrentNG clients
explicitly use pread so a host with io_uring available cannot silently
skip scatter reads. The accounting control checks the timer, limit
changes, pause and disconnect with a small separate fixture. It does
not measure throughput.

Check `pulse_origin` in results.json. Only the recorded executable hash
qualifies as `archived`. A `rebuilt` result can differ with the training
host, linker, loader and libraries. Calculate the effect of progress
batching against Collect within the new run. Keep historical values
separate, including when a host misses the 10.64 MiB target.
