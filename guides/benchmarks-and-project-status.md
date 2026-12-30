[TorrentNG](../README.md) / [Guides](README.md) / Benchmarks and project status

# Benchmarks and project status

- [Project and performance status](#project-and-performance-status)
- [Research and results](#research-and-results)

## Project and performance status

TorrentNG is pre-1.0, and settings and APIs can change. The
[December 15 release](https://github.com/snapetech-org/TorrentNG/releases/tag/main-20261215-1)
includes the opt-in Linux seed-read changes and their benchmark evidence.
A compact experimental build used less CPU than stock rTorrent 0.16.28
in all ten warm-cache 512 MiB random-seeding pairs, with **41.7% median
paired CPU savings**. Peak proportional memory was higher in all ten.
The result applies to that workload and build. See the
[benchmark summary](../docs/research/README.md#december-15-warm-cache-seeding)
and [release evidence](../docs/RELEASE_EVIDENCE.md#main-20261215-1).

### Latest sustained upload comparison

In the latest four-receiver loopback test, all clients shared a 16 MiB/s
upload cap. TorrentNG's eight-block Collect profile used **10.638 MiB median
peak PSS**, compared with 11.940 MiB for rTorrent, and its worst-peer p99
request latency was **287 ms**, compared with 964 ms. The paired-buffer
profile lowered p99 further to **233 ms**, while using 11.362 MiB. Across
these tested profiles, TorrentNG used less memory and had lower request
latency than rTorrent.

CPU remains the clear gap. The most CPU-efficient TorrentNG profile in this
test, paired buffers, used **5.706 CPU-s/GiB**, while rTorrent used 3.144.
The eight-block Collect profile used 7.083 CPU-s/GiB. These capped results
show a 19% median memory advantage and 3.4× lower p99 for Collect, alongside
81% more CPU per GiB. The paired profile achieved 4.1× lower p99 and 5.7%
less memory, at 81% more CPU. This is a controlled Linux loopback workload,
not a general performance ranking. The earlier 10.438 MiB TorrentNG result
remains about 205 KiB below the latest Collect median, so the memory lead is
not yet consistent with the best historical measurement.

See the [full sustained grant comparison](../docs/research/seed-bounded-20261217.md)
for per-round results and limits. Collect is available as an opt-in
[Linux x86-64 build](https://github.com/snapetech-org/TorrentNG/releases/download/main-20261217-3/torrentngd-collect-main-20261217-3-linux-x86_64.tar.gz).
The latest release adds Swarm Switch updates, while this performance table
describes the earlier measured benchmark revision. No new performance run
was conducted on the release binary.

### Earlier five-client release-default screen

The October 24 comparison used three randomized rounds of local,
hash-verified seeding. All 15 transfers passed. On that fixture, TorrentNG
used more CPU and cgroup anonymous memory than rTorrent 0.16.26. It used
less anonymous memory than Transmission and Deluge and was near qBittorrent.

| Client / build | CPU seconds/GiB, whole window ↓ | CPU seconds/GiB, active payload ↓ | Peak cgroup anonymous MiB ↓ |
|---|---|---:|---:|---:|
| TorrentNG 304a45e (main-equivalent release defaults) | 4.17 | 3.18 | 7.2 |
| [qBittorrent 5.3.0](https://www.qbittorrent.org/download) | 2.04 | 2.33* | 6.4 |
| [Transmission 4.1.3](https://github.com/transmission/transmission/releases/) | 2.09 | 1.42 | 17.5 |
| [Deluge 2.2.0](https://pypi.org/project/deluge/) | 3.22 | 3.22 | 82.8 |
| [rTorrent 0.16.26](https://github.com/rakshasa/rtorrent/releases/latest) | 1.12 | 0.85 | 3.1 |

These are medians from three rounds. *qBittorrent active CPU was available in
two rounds. TorrentNG/rTorrent process-tree PSS medians were 16.5/18.7 MiB,
but PSS was unavailable for the other clients and was sampled less often.
Anonymous memory is the comparable all-client RAM measure here. The host had
sustained I/O pressure, so these are screening results, not a broad ranking or
parity qualification.

See the [full results and per-round evidence](../certification/reports/TorrentNG-current-client-comparison-20261024/README.md),
[exact run configuration](../certification/reports/TorrentNG-current-client-comparison-20261024/run-config.md),
and [benchmark Compose file](../deploy/interop/compose.yml).

The October 23 optimized candidate used scoped, ordered PGO and buffered reads.
It measured 3.409 CPU-s/GiB and 11.525 MiB peak PSS versus rTorrent at
2.439 and 10.533. Its paired ratios were 1.480 for CPU and 1.092 for PSS; it
failed the joint parity gate. The [frozen candidate config](../certification/reports/TorrentNG-seed-execution-20261023/selected-candidate.json),
[qualification findings](../certification/reports/TorrentNG-seed-execution-20261023/README.md),
and [Astra review](../docs/reviews/2026-10-23-astra-architecture-review.md)
preserve its details. PGO and mapped backing remain opt-in.

## Research and results

- [Current comparison summary](../docs/research/current-client-comparison.md) ·
  [full report and 15 verified runs](../certification/reports/TorrentNG-current-client-comparison-20261024/README.md)
- [Exact comparison configuration and reproduction notes](../certification/reports/TorrentNG-current-client-comparison-20261024/run-config.md)
- [Linux NOWAIT seed-read experiment](../certification/reports/TorrentNG-nowait-seed-screen-20261024/README.md) — promising one-pass CPU/RAM reductions; remains opt-in and still above rTorrent.
- [Performance research index](../docs/research/README.md) — best measured
  configurations, exact configs, discussion, gains, losses, and reverts
- [Historical performance ledger](../docs/research/performance-history.md)
- [Archived detailed benchmark results](../docs/research/client-performance-benchmark-archive.md)
- [Benchmark how-to](../docs/CLIENT_PERFORMANCE_BENCHMARK.md)
- [Astra architecture review](../docs/reviews/2026-10-23-astra-architecture-review.md)
- [PR #233 native-engine performance work](https://github.com/snapetech-org/TorrentNG/pull/233) ·
  [PR #235 comparison tooling and evidence](https://github.com/snapetech-org/TorrentNG/pull/235)
- [Backend performance claims audit](../docs/BACKEND_PERFORMANCE_BENCHMARKS.md) ·
  [performance-scale claims audit](../docs/PERFORMANCE_SCALE_CLAIMS_AUDIT.md)
- [Documentation index](../docs/README.md)

[All guides](README.md) · [Back to TorrentNG](../README.md)
