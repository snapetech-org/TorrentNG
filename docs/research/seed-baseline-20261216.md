# Restoring the Linux seeding baseline, 16 December 2026

**The compact daemon is back below the previous median memory targets.
The gap to rTorrent remains larger than two percent in the final
eight-block comparisons.** On the newest build with the retry off,
median sampled peak PSS was 9.79 MiB warm and 10.63 MiB under the shared
cap. The earlier targets were 9.86 and 10.64 MiB. The margin under
the cap is about 8 KiB. Treat that as a tie. Only two of four rounds
on each workload in the retry comparison cleared its absolute target. None cleared a two
percent allowance against rTorrent in those two series.

The new build used less total CPU than rTorrent in both single-peer
tests. Its capped CPU cost was three times rTorrent's on aggregate,
despite much lower p99 request latency. Confidence is high that mixing
the ordinary build with the tuned one exaggerated the regression,
moderate that smaller groups help under these conditions, and low in
the portability of the precise CPU margins.

For the measured low-memory configuration, use an ordered Linux build
with packed relative relocations, startup-only text release, groups of
eight and an eight-frame socket threshold. The [launcher and comparison
instructions](../seed-efficiency-pipeline.md) include separate limits
against the previous build and rTorrent. Ordinary service defaults
remain unchanged. Running the executable directly skips the launcher's
runtime settings.

```sh
python3 scripts/run_compact_seed.py --group-blocks 8 target/my-packed-build --version
```

## Why the reported memory gap widened

The [timer comparison](seed-timers-20261216.md) used the ordinary link with
all tuning off. The [earlier low-memory comparison](seed-lookup-20261216.md)
used an ordered executable with packed relative relocations and explicit
runtime options. Switching between those rows overstated the regression.
The timer experiment also used 16 MiB per capped receiver. The longer
memory comparison uses 64 MiB per receiver. Keep those rows separate.

We reran the [original compact build](https://github.com/snapetech-org/TorrentNG/tree/c6b02cb4e7f1a859d5d885310ab8f7a473271f91)
using the actual archived executable, SHA-256 prefix `831996f0`. The new
control is [a143f0b](https://github.com/snapetech-org/TorrentNG/tree/a143f0b946ab61d6392c4655ac261e10babec09d),
after the timer rollback. Each column below is the median of the
corresponding peak, in MiB. The separate peaks need not coincide.

| Warm single receiver | PSS | RSS | File PSS | Anonymous |
| --- | ---: | ---: | ---: | ---: |
| Archived compact, original eight rounds | 9.86 | 10.74 | 6.38 | 3.47 |
| Same binary and settings, rerun | 9.72 | 10.61 | 6.26 | 3.46 |
| First rebuild, same settings | 9.89 | 10.78 | 6.42 | 3.47 |
| First ordinary build, stock | 19.89 | 20.78 | 14.06 | 5.82 |
| rTorrent, original eight rounds | 10.00 | 11.76 | 7.36 | 2.64 |
| Same rTorrent, rerun | 8.99 | 11.81 | 6.35 | 2.64 |

The warm rerun puts the first rebuilt compact daemon 1.0% above the archived build
on paired PSS. Of the roughly 10 MiB difference between stock and compact,
about 7.64 MiB appears in file-backed pages and 2.36 MiB in anonymous
memory. Those rows combine link and runtime changes. PSS divides shared
pages among processes. The reduction in rTorrent PSS was almost entirely
file-backed, while its total RSS rose slightly. These measurements do
not identify which other processes shared the pages.

| Four receivers, 16 MiB/s total | PSS | RSS | File PSS | Anonymous |
| --- | ---: | ---: | ---: | ---: |
| Archived compact, original | 10.64 | 11.52 | 6.85 | 3.79 |
| Same binary and settings, rerun | 12.15 | 13.04 | 7.73 | 4.54 |
| First rebuild, same settings | 11.55 | 12.44 | 7.19 | 4.36 |
| First rebuild, plus startup text release | 11.10 | 12.00 | 7.05 | 4.16 |
| rTorrent, original | 10.64 | 12.40 | 8.04 | 2.59 |
| Same rTorrent, rerun | 9.86 | 12.67 | 7.26 | 2.60 |

The archived executable itself used 1.51 MiB more in the capped rerun.
This first profile still missed the previous absolute target. Its
paired PSS gaps to rTorrent were +10.0% warm and +14.7% capped.
A checkout rollback would have done worse under the cap. These paired
percentages are medians of ratios within each round. The tables use
separate medians, which can give different ratios.

## What changed in the packed build

The [second build](https://github.com/snapetech-org/TorrentNG/tree/9d040cf6f3041c9f0c28778526df436fe5d7c44d)
can ask Linux to release clean executable pages once more after
the first seed verifies. We tested that against the same build with
startup release alone and the earlier a143f0b control. Keep the second
release off. It helped under a cap but raised peak PSS in both warm
tests and after eviction. The second warm test held the executable
file constant for the two runtime settings. The substantial CPU swings
between runs of the same code are one reason to avoid ranking builds
by a single CPU median.

| Test | Treatment | CPU-s/GiB | MiB/s | Peak PSS MiB | Worst peer p99 ms | Paired PSS vs rTorrent |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Warm, separate files | Prior build, startup only | 3.041 | 225.13 | 9.764 | 51.9 | -1.9% |
| Warm, separate files | Startup only | 1.812 | 292.86 | 9.843 | 12.7 | -0.8% |
| Warm, separate files | Additional release | 1.826 | 338.05 | 10.637 | 29.4 | +7.0% |
| Warm, separate files | rTorrent | 1.859 | 305.33 | 9.937 | 19.2 | — |
| Warm, shared file | Prior build, startup only | 1.359 | 369.90 | 9.762 | 11.2 | -1.0% |
| Warm, shared file | Startup only | 1.853 | 330.26 | 9.779 | 31.0 | -0.4% |
| Warm, shared file | Additional release | 1.567 | 327.55 | 10.215 | 11.8 | +4.0% |
| Warm, shared file | rTorrent | 1.975 | 281.72 | 9.934 | 41.0 | — |
| Capped | Prior build, startup only | 3.971 | 16.10 | 10.930 | 177.3 | +6.0% |
| Capped | Startup only | 7.864 | 16.08 | 11.232 | 205.0 | +7.4% |
| Capped | Additional release | 3.860 | 16.10 | 10.789 | 159.8 | +4.8% |
| Capped | rTorrent | 2.052 | 15.94 | 10.466 | 1040.4 | — |
| Evicted | Prior build, startup only | 1.718 | 261.23 | 9.680 | 15.7 | -2.4% |
| Evicted | Startup only | 2.780 | 239.63 | 9.784 | 28.6 | -1.3% |
| Evicted | Additional release | 1.856 | 274.84 | 10.089 | 15.0 | +1.8% |
| Evicted | rTorrent | 2.276 | 342.28 | 9.915 | 30.2 | — |

### Memory through a daemon lifetime

Each of four rounds per arm used a new process, one 64 MiB import
and two complete uploads. We sampled import every 10 ms and took
the other readings at the named boundaries. Values are median PSS
in MiB. The forced recheck is specific to TorrentNG. rTorrent simply
served the same payload again. This experiment enabled startup logging
for TorrentNG to verify the actual releases. The logs confirm four of
four second releases succeeded.

| Treatment | Before import | Import peak | Idle | First upload | Recheck | Second upload |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Prior build, startup only | 8.20 | 10.43 | 9.47 | 9.87 | 12.01 | 12.12 |
| Startup only | 8.06 | 10.38 | 9.41 | 9.86 | 12.01 | 12.14 |
| Additional release | 8.08 | 10.34 | 9.22 | 9.98 | 12.06 | 12.13 |
| rTorrent | 7.95 | 9.44 | 8.53 | 8.81 | — | 8.81 |

After the first upload, forcing a recheck on the startup-only build
raised PSS by 2.15 MiB. Its executable mapping grew from 5.49 to 7.46
MiB, with anonymous memory rising from 3.27 to 3.47 MiB. The increase
persisted through the second upload. The next memory investigation
should profile the recheck code separately and measure its residency
after a longer idle interval. Frequent page discard risks repeated
faults on the next control request.

## Read groups and socket wakes

On the same packed executable we reduced the maximum scattered blocks
per storage operation from 16 to eight. We tested the socket wake
threshold at 16 and at eight request frames. All three used a single
startup release. The short series used the extracted comparison package,
replacing two width treatments with the ordinary link, tuned and stock.
The two ordinary arms shared one file.

| Test | Treatment | CPU-s/GiB | MiB/s | Peak PSS MiB | Worst peer p99 ms | Paired PSS vs rTorrent |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Warm | Startup only | 1.883 | 294.05 | 9.966 | 37.1 | +11.8% |
| Warm | Eight reads, 16-frame wake | 1.381 | 408.27 | 9.899 | 8.6 | +11.0% |
| Warm | Eight reads, eight-frame wake | 1.547 | 336.59 | 9.743 | 23.2 | +9.4% |
| Warm | rTorrent | 1.883 | 325.00 | 8.911 | 13.3 | — |
| Capped | Startup only | 4.763 | 16.09 | 10.767 | 173.5 | +14.7% |
| Capped | Eight reads, 16-frame wake | 4.805 | 16.10 | 10.475 | 162.5 | +10.8% |
| Capped | Eight reads, eight-frame wake | 5.519 | 16.10 | 10.451 | 163.4 | +8.8% |
| Capped | rTorrent | 2.669 | 15.95 | 9.408 | 1028.1 | — |
| Short | Ordinary, tuned | 7.943 | 16.37 | 17.176 | 224.1 | +78.7% |
| Short | Compact, tuned | 3.364 | 16.41 | 10.087 | 145.5 | +4.9% |
| Short | Ordinary, stock | 4.842 | 16.42 | 19.598 | 148.0 | +103.1% |
| Short | rTorrent | 1.931 | 15.83 | 9.676 | 1935.1 | — |

The eight/eight profile recovered the earlier absolute warm and capped
figures. Its capped paired PSS gap was 8.8%, even with lower RSS than
rTorrent (11.34 versus 12.23 MiB). With all four peers active, peak
anonymous memory fell from 4.18 to 3.69 MiB versus 16/16. The median
post-transfer pool retained 464 KiB versus 976 KiB. Retention was also
higher on the identical archived executable in the capped rerun
(928–1,776 KiB versus 464–720 KiB originally). These endpoints support
a contribution from buffer retention. They cannot establish ownership
of every page at the earlier peak.

Eight reads with the original wake threshold used less CPU than
eight/eight in this sample and delivered the best warm throughput.
Eight/eight won on memory by only 0.02 MiB under the cap. It is a
memory test profile. The capped CPU cost and worst-peer latency
moved in opposite directions relative to rTorrent. The short screen
also shows why setting environment variables on the ordinary link
alone misses most of the saving.

## Returning to cache-only reads after a slow hit

[The previous worker study](seed-refills-20261216.md) observed
1,085 skipped probes before 1,089 worker calls. We tested a single
early attempt to leave a slow-hit pause. This requires a complete,
fast, cache-only worker read on the original file descriptor. Only
one reader can spend that opportunity. Both descriptor and generation
must match. A cold pause cannot issue an opportunity and a newer
ordinary decision invalidates the previous one.

The [new build](https://github.com/snapetech-org/TorrentNG/tree/e1b996b2e143b33fb5385791e3e47545c38977bb)
used the same file for the current and experimental policies.
The previous build is the 9d040cf binary from the width test.
Every TorrentNG arm used eight reads, an eight-frame threshold
and only the startup release. The comparison against the previous
build also captures changes in code layout. Isolate the retry
policy by comparing the two treatments on the new build.

| Test | Treatment | CPU-s/GiB | MiB/s | Peak PSS MiB | Worst peer p99 ms | Paired PSS vs rTorrent |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Capped | Previous build | 14.008 | 16.07 | 10.639 | 228.0 | +14.0% |
| Capped | Current policy | 7.745 | 16.10 | 10.631 | 217.2 | +13.6% |
| Capped | One retry | 10.119 | 16.10 | 10.652 | 202.3 | +14.0% |
| Capped | rTorrent | 2.339 | 15.96 | 9.256 | 1025.0 | — |
| Warm | Previous build | 1.147 | 492.23 | 9.718 | 6.2 | +8.7% |
| Warm | Current policy | 1.212 | 493.62 | 9.792 | 6.5 | +9.0% |
| Warm | One retry | 1.141 | 468.19 | 9.910 | 6.1 | +10.4% |
| Warm | rTorrent | 2.182 | 295.69 | 8.944 | 25.4 | — |
| Evicted | Previous build | 3.275 | 221.32 | 9.844 | 23.0 | +11.4% |
| Evicted | Current policy | 1.531 | 410.06 | 9.652 | 14.3 | +9.2% |
| Evicted | One retry | 3.226 | 237.39 | 9.600 | 41.0 | +8.6% |
| Evicted | rTorrent | 3.863 | 185.49 | 8.838 | 58.2 | — |

### Decision on worker recovery

Leave the retry off. It used 28.0% more CPU in the median capped
pair against the same binary without it. Two of four pairs favored
each policy. The median CPU column looks slightly favorable to retry
in the warm run, yet the retry lost three individual CPU pairs.
It lost all four evicted CPU and throughput pairs. Summed over equal
payloads, CPU rose 24.4% capped, 12.6% warm and 130.5% evicted. The
unchanged 9d040cf capped control also moved from 5.52 to 14.01 CPU-s/GiB
between series with different seeds and host conditions.

The [activity counts](../../certification/reports/seed-baseline-20261216/activity.csv)
show a small difference under the shared cap. Across four transfers,
workers reported 14,846 cached blocks with the existing policy and
14,525 with retry. These counters count blocks. They do not count
dispatches. Neither arm recorded a worker cache miss during those
transfers. Six [separate logging sessions](../../certification/reports/seed-baseline-20261216/recovery_events.csv)
recorded zero completed early probes. The observation is a failure
to demonstrate a benefit. It provides little evidence about the cost
of a successful retry. The timed runs kept event logging disabled.

In a [positive control](../../certification/reports/seed-baseline-20261216/positive.csv)
we deliberately delayed the return of selected successful 16 KiB
cache-only reads on the async runtime thread. Disk worker calls and
all returned bytes stayed unchanged. Two launches with the policy
enabled each reported four retries, all complete. Only one completed
within the 1 ms limit. The middle control on the same executable
reported none with the policy disabled. All three verified the
64 MiB receiver hash. These artificial delays have no place in
the performance tables.

## Separating API use from file verification

The first lifetime study switched from the compatibility API to the native API to initiate the recheck.
A [second experiment](../../certification/reports/seed-baseline-20261216/routes.csv)
used the same 9d040cf executable copied afresh in every launch.
Each of four rounds rotated the positions of four treatments.
All used one arena, scoped anonymous verification buffers and
startup text release. They imported the same 64 MiB fixture via
the compatibility API. Two treatments requested a native torrent
listing before the recheck. All 16 verified exactly 64 MiB of backend
reads for the recheck, the return to seeding and the full upload hash.
These measurements precede the first upload and use the recheck
driver's ordinary upload settings. They are separate from the
earlier mid-session rechecks.

| API for the recheck | Native listing first | Listing Δ MiB | Recheck Δ MiB | Executable part of recheck Δ MiB | PSS after upload MiB |
| --- | --- | ---: | ---: | ---: | ---: |
| Native | No | — | 2.273 | 2.188 | 11.586 |
| qBittorrent-compatible | No | — | 1.441 | 1.344 | 10.785 |
| Native | Yes | 1.031 | 1.564 | 1.438 | 11.969 |
| qBittorrent-compatible | Yes | 1.031 | 1.379 | 1.250 | 11.826 |

The deltas are medians of within-process changes. A first native list
alone added 1.03 MiB of executable pages in both treatments. A native
recheck after the listing added less memory than one on a fresh API.
This makes first use of a second API a measurable contributor.
It does not explain the entire growth. A promising next layout trial
would add a listing and a full recheck to training and then score
independent ordinary uploads, rechecks and idle residency. Preserve
both APIs and the exact verification requirements.

## What a direct comparison with the archive caught

We added `--reference-build` to put the actual earlier compact executable
in the same rotation as the new one. With both at 16/16 the current
binary used 2.2% more PSS in the median pair and lost all four memory
pairs. Peak anonymous memory changed by less than 0.1% in the median
pair while file-backed PSS increased 3.2%. All three independent
checks in the [comparison procedure](../seed-efficiency-pipeline.md)
correctly failed and saved the data. The 9.86 MiB limit, 1.02 ratio
to the historical binary and 1.02 ratio to rTorrent measure distinct
things. Even the original binary was 9.8% above rTorrent on its rerun.

We then reused the same 512 MiB content and four request orders with
all three packed binaries on eight/eight. Each group of four clients
below is a separate rotation. The previous build is the one distributed
in the Linux comparison package. The current policy leaves retry off.

| Test | Treatment | CPU-s/GiB | MiB/s | Peak PSS MiB | Worst peer p99 ms | Paired PSS vs rTorrent |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Warm 16/16 | Ordinary, tuned | 1.246 | 445.35 | 17.063 | 8.6 | +92.7% |
| Warm 16/16 | Compact, tuned | 1.543 | 327.11 | 9.925 | 8.0 | +11.8% |
| Warm 16/16 | Archived compact | 1.087 | 511.99 | 9.681 | 5.2 | +9.8% |
| Warm 16/16 | rTorrent | 2.121 | 291.92 | 8.842 | 10.7 | — |
| Warm 8/8 | Current policy | 1.158 | 461.27 | 9.786 | 7.4 | +9.9% |
| Warm 8/8 | Previous build | 0.916 | 473.40 | 9.783 | 5.4 | +9.5% |
| Warm 8/8 | Archived compact | 1.200 | 408.26 | 9.671 | 6.0 | +8.7% |
| Warm 8/8 | rTorrent | 1.993 | 280.25 | 8.936 | 14.6 | — |

With all three on eight/eight, current versus archived paired PSS
was +1.18%. Against the package build the difference was +0.13%.
The current build used less CPU and delivered higher throughput than
rTorrent in all four rounds. It used more PSS and less RSS in all
four, with paired differences of +9.9% and −9.0% respectively.

Do not infer a uniform speedup over the archive from the separate
medians. The current build lost three CPU and throughput pairs to
the archive and used 11.4% more CPU in the median pair. Dividing
total CPU by total GiB gave 1.205 versus 1.214 for the archive and
2.029 for rTorrent. A change in rank between these measures is a
reason to require longer, quieter runs for a default change.

## Checks and scope

We verified 224 measured transfers totaling 76 GiB across the 14
series. Separate runs covered 32 further uploads across 16 daemon
lifetimes, 16 full rechecks via the two APIs, six logged transfers
and three forced-delay controls. The historical rows are excluded
from these counts. See the [historical readings](../../certification/reports/seed-baseline-20261216/historical.csv)
and the [phase measurements](../../certification/reports/seed-baseline-20261216/phase_medians.csv).

All [30 peer controls](../../certification/reports/seed-baseline-20261216/controls.csv)
passed across three configurations. They include fragmented refills,
half-close, stalled and unrestricted receivers, late joins, cancellations
and changing global or per-torrent limits. The 16-block configuration
used an eight-frame threshold for the small and split refills. The
eight-block configurations used eight throughout. Each of the two
newer builds passed 11 interoperability checks with each of libtorrent
2.0.11 and 2.1.3. [Validation](../../certification/reports/seed-baseline-20261216/qualification.json)
also covered 1,647 Rust tests across seven packages, two intentionally
ignored tests, 201 Python tests, formatting and Clippy with warnings
denied. These checks establish local correctness for the cases exercised.

## How the comparison was run

The validation cases use deterministic local random bytes, shuffled
16 KiB requests and independent receiver hashes. Clients launch
sequentially on logical CPUs 1–4 and receivers use 5–8. Each scored
series has four rounds. Each arm appears in each launch position
once and precedes each other arm twice. The fixture stays fixed in a
series. All arms use the same request seed within a round and change it
between rounds. The host is a Linux x86-64 VM with local ext4 storage.
rTorrent and rakshasa/libtorrent are both 0.16.28. DHT is off.

- Warm uses a 512 MiB resident file, one receiver, a 64-request window,
  no server limit and a 1,024 MiB/s receiver ceiling.
- Capped uses four receivers, each with 64 MiB and 32 requests in flight.
  They share a 16 MiB/s server limit. The short screen uses 16 MiB each.
- Evicted uses a single 96 MiB file with zero of 24,576 pages resident
  before each transfer. Eviction applies to the payload file. This is
  not a cold machine boot.

CPU seconds per GiB and throughput cover the first to last payload
sample. The full columns begin at connection setup. The latency score
is the largest of the peer p99 values. Small measured throughput
differences at a fixed cap can reflect when the first byte was sent.
PSS and RSS are sampled every 125 ms during the run and once at the end.
Shorter peaks can escape sampling. The numbers describe the daemon
process, excluding receivers, kernel socket buffers and the system
file cache. Frame retention is a post-transfer gauge. It is never added
to process PSS. The rTorrent rows leave TorrentNG-only counters empty.

The paired builds used four BOLT instrumentation passes, an ordered
link and packed relative relocations. The linker's warnings concern
three external symbols, `__floattidf`, `__udivti3` and `round`. All
7,688, 7,691 and 7,683 ranked local names matched across the three new builds.
Each private executable is copied in 4 KiB writes, synchronized and SHA-256 checked.
We used the same physical executable file for the two new runtime
settings in the second warm series and in both the capped and evicted
series. The read width comparison runs all three TorrentNG settings
on a single file. No two scored clients run at the same time.

The build and profile identifiers are in [profiles.json](../../certification/reports/seed-baseline-20261216/profiles.json).
The [individual transfers](../../certification/reports/seed-baseline-20261216/launches.csv),
[medians](../../certification/reports/seed-baseline-20261216/medians.csv) and
[paired changes](../../certification/reports/seed-baseline-20261216/comparisons.csv)
include every completed round. Read this as evidence for a specific
machine and workload. VM scheduling, changing shared-library residency
and four rounds per comparison limit precision. Encrypted swarms,
physical NAS storage and many-torrent libraries remain separate tests.
