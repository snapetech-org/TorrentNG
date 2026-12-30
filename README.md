# TorrentNG

<p align="center">
  <a href="https://github.com/snapetech-org/TorrentNG/actions/workflows/release.yml"><img src="https://github.com/snapetech-org/TorrentNG/actions/workflows/release.yml/badge.svg" alt="Release build status"></a>
  <a href="https://github.com/snapetech-org/TorrentNG/releases/latest"><img src="https://img.shields.io/github/v/release/snapetech-org/TorrentNG?sort=date&amp;label=version&amp;color=007ec6" alt="Latest release"></a>
  <a href="https://hub.docker.com/r/snapetech/torrentng-native"><img src="https://img.shields.io/badge/docker-native-007ec6?logo=docker&amp;logoColor=white" alt="docker native"></a>
  <br>
  <a href="https://aur.archlinux.org/packages/torrentngd-git"><img src="https://img.shields.io/badge/AUR-torrentngd--git-007ec6?logo=archlinux&amp;logoColor=white" alt="AUR torrentngd-git"></a>
  <a href="https://github.com/snapetech-org/TorrentNG/actions/workflows/release-copr.yml"><img src="https://img.shields.io/badge/copr-slskdn%2Ftorrentng-007ec6?logo=fedora&amp;logoColor=white" alt="copr slskdn/torrentng"></a>
  <a href="https://launchpad.net/~keefshape/+archive/ubuntu/torrentng"><img src="https://img.shields.io/badge/ppa-torrentng-D35428?logo=ubuntu&amp;logoColor=white" alt="ppa torrentng"></a>
  <a href="packaging/chocolatey/"><img src="https://img.shields.io/badge/choco-package-3585a5?logo=chocolatey&amp;logoColor=white" alt="choco package"></a>
  <br>
  <a href="https://github.com/snapetech-org/TorrentNG/releases/latest"><img src="https://img.shields.io/badge/Linux-DEB-32699b?logo=linux&amp;logoColor=white" alt="Linux DEB"></a>
  <a href="https://github.com/snapetech-org/TorrentNG/releases/latest"><img src="https://img.shields.io/badge/macOS-DMG-555b66?logo=apple&amp;logoColor=white" alt="macOS DMG"></a>
  <a href="https://github.com/snapetech-org/TorrentNG/releases/latest"><img src="https://img.shields.io/badge/Windows-EXE-0078D4" alt="Windows EXE"></a>
  <a href="#support-and-license"><img src="https://img.shields.io/badge/license-AGPL--3.0-de5a32" alt="license AGPL-3.0"></a>
  <a href="https://discord.gg/5PyXBfvS6T"><img src="https://img.shields.io/badge/Discord-Join%20Chat-5865F2?logo=discord&amp;logoColor=white" alt="Discord Join Chat"></a>
</p>

TorrentNG is a self-hosted torrent manager with a native desktop app, a
headless server and browser interface, and a bridge for clients you already
run. Your torrents and files stay on the storage you choose. No hosted
account is required.

![TorrentNG showing Linux downloads](docs/assets/torrentng-default-dark-linux-isos.png)

<table>
<tr>
<td align="center" valign="top" width="50%"><a href="docs/assets/torrentng-desktop-light.png"><img src="docs/readme/desktop.webp" width="100%" alt="TorrentNG desktop client with a list of sample transfers" /></a><br /><sub>Desktop transfers</sub></td>
<td align="center" valign="top" width="50%"><a href="docs/assets/torrentng-default-dark-linux-isos-settings.png"><img src="docs/readme/settings.webp" width="100%" alt="TorrentNG appearance preferences and theme selection" /></a><br /><sub>Appearance</sub></td>
</tr>
</table>

## Start here

For a local download, follow the [desktop instructions](docs/DESKTOP.md).
For a NAS or server, use the [server setup](#start-the-server) and open
its WebUI. [Try a disposable transfer](docs/PRACTICE.md) before moving a
library. These instructions describe this source revision. Older downloads
may lack features added since their tag.

<table>
<tr>
<td width="50%" align="center" valign="top"><a href="docs/readme/practice-download.png"><img src="docs/readme/practice-download.png" alt="TorrentNG showing a real local practice transfer and its selected file details" width="100%" /></a><br /><sub>Practice download</sub></td>
<td width="50%" align="center" valign="top"><a href="docs/readme/speed-and-queue.png"><img src="docs/readme/speed-and-queue.png" alt="Upload and download limits and queue controls for a selected transfer" width="100%" /></a><br /><sub>Speed and queue</sub></td>
</tr>
</table>

| Task | Guide |
|---|---|
| Try a download without finding a torrent | [Desktop practice download](docs/DESKTOP.md#try-it-before-adding-your-own-files) |
| Find a finished file or change a transfer | [Desktop controls](docs/DESKTOP.md#find-finished-downloads) |
| Install, verify or roll back a Linux bundle | [Portable upgrades and signatures](docs/DESKTOP.md#portable-linux-upgrades) |
| Verify a Windows, macOS or Linux package | [Desktop signatures and build attestations](packaging/desktop/SIGNING.md#verify-downloaded-files) |
| Check what works and what needs testing | [Client readiness and remaining work](docs/CLIENT_READINESS.md) |
| Protect a library before moving or upgrading | [Encrypted backup and restore](docs/BACKUP_RESTORE.md) |
| Create torrents, seed existing files or recover data | [Creation and migration rehearsal](docs/LIBRARY_TOOLS.md) |
| Try a migration while keeping the old session | [Staged import and rollback](docs/LIBRARY_TOOLS.md#stage-a-reversible-native-migration) |
| Schedule watch folders, feeds, rules or quiet hours | [Built-in daemon schedules](docs/OPERATOR_JOBS.md#run-schedules-in-torrentngd) |
| Set up production signing, notarization or lab checks | [Signing and qualification handoff](docs/SIGNING_AND_QUALIFICATION_HANDOFF.md) |
| Require a VPN or recover after a share goes offline | [Protected Linux service](docs/GUARDED_SERVICE.md) or [Windows and Mac VPN setup](docs/NATIVE_VPN.md) |
| Pair devices, manage a remote schedule or rotate tracker credentials | [Remote controls in Desktop and CLI](docs/REMOTE_CONTROL.md) |
| Give a Bridge client limited access | [Bridge roles and diagnostics](docs/BRIDGE_GRANTS.md) |
| Set an incomplete folder or prioritize playback | [Storage settings](docs/STAGING.md) |
| Assign API roles or require a specific disk | [Server access and resource checks](docs/SERVER_GUARDS.md) |
| Test an automated download and import | [Sonarr and Radarr](docs/OPERATOR_JOBS.md#test-sonarr-and-radarr-imports-locally) or [qBittorrent API](docs/OPERATOR_JOBS.md#rehearse-a-qbittorrent-import) |
| Test downloads during a recheck, move and media read | [Mixed storage workload](docs/MIXED_WORKLOAD.md) |
| Check TCP and µTP with libtorrent | [Independent client test](docs/PRACTICE.md#independent-client-check) |

## Table of contents

- [What it is](#what-it-is)
- [Swarm Switch](#swarm-switch)
- [Choose what to install](#choose-what-to-install)
- [Start the server](#start-the-server)
- [Project and performance status](#project-and-performance-status)
- [Research and results](#research-and-results)
- [Before using a real library](#before-using-a-real-library)
- [Development](#development)
- [Support and license](#support-and-license)

## What it is

TorrentNG provides one WebUI and automation API for its built-in Engine and
supported connections to qBittorrent, rTorrent, Transmission, and Deluge.
With an existing client, that client keeps control of transfers and files.
With the TorrentNG Engine, TorrentNG manages transfers, storage, and saved
state. See the [local MCP integration guide](docs/integrations/snapetech-mcp.md)
for local assistant access.

### Swarm Switch

[Swarm Switch](docs/SWARM_SWITCH.md) helps recover a slow
private download or keep a torrent available after its private tracker retires
it. Compare private tracker reports with a public candidate's DHT peers and
seeds, then switch only when that exact candidate proves it has the same
content. The native engine keeps the original private torrent parked so you can restore
it after a fresh file check.

The public candidate has its own infohash and makes its metadata and your peer
address public. A comparison is a bounded snapshot, not a swarm census, and a
compatible public candidate may not exist. Deleting the retained private copy
leaves the public torrent independent; a torrent added as public has no private
copy to restore.

Open **Properties → Swarm → Compare all four public variants** to check exact
counterparts. You can opt into automatic private restoration on completion.
The Bridge also supports qBittorrent, rTorrent, Transmission and Deluge through
a [file-preserving handoff](docs/SWARM_SWITCH.md#external-bridge-clients).
That mode replaces the client entry and can reset client history and settings.
Transmission and Deluge require the original private `.torrent` file.

## Choose what to install

You normally need one of these:

| You want to... | Install | What it does |
|---|---|---|
| Run torrents on this computer as a normal app | **TorrentNG Desktop** | Native app for Linux, macOS, and Windows. It bundles the engine and needs no server or Docker. |
| Run torrents on a home server, NAS, or seedbox | **TorrentNG Server** | Headless native engine with WebUI and APIs. Available as Docker images, release binaries, and packages. |
| Keep your existing torrent client | **TorrentNG WebUI Bridge** | Adds the TorrentNG interface and automation API while the existing client continues to manage transfers and files. |

Downloads are on the [releases page](https://github.com/snapetech-org/TorrentNG/releases).
Find installation details in the [Desktop guide](docs/DESKTOP.md),
[native Engine deployment guide](docs/NATIVE_DEPLOYMENT.md), and
[WebUI Bridge deployment guide](docs/DEPLOYMENT.md).

<table>
<tr>
<td width="77%" align="center" valign="top"><a href="docs/assets/torrentng-desktop-dark.png"><img src="docs/assets/torrentng-desktop-dark.png" alt="TorrentNG desktop transfer queue in the dark theme" width="100%" /></a><br /><sub>Desktop queue</sub></td>
<td width="23%" align="center" valign="top"><a href="webui/tests/e2e/webui-visual-cert.spec.ts-snapshots/torrent-workspace-hosted-mobile-linux.png"><img src="webui/tests/e2e/webui-visual-cert.spec.ts-snapshots/torrent-workspace-hosted-mobile-linux.png" alt="TorrentNG transfer list and progress on mobile" width="100%" /></a><br /><sub>Mobile WebUI</sub></td>
</tr>
</table>

## Start the server

You need Docker with Docker Compose v2 and OpenSSL. From the repository
directory, create a private API token and start the service:

    umask 077
    printf 'TORRENTNG_API_TOKEN=%s\n' "$(openssl rand -hex 32)" > .env
    docker compose --env-file .env -f deploy/native/compose.yml up --build

Open [http://localhost:28082](http://localhost:28082). At the login screen,
enter the value after TORRENTNG_API_TOKEN= from .env in either field. Keep
.env private; the same token is needed if you recreate the container.

The WebUI is local-only by default. Port 44444 is open for BitTorrent peers.
To expose the WebUI, configure authenticated HTTPS first; see the
[Engine deployment guide](docs/NATIVE_DEPLOYMENT.md). Press Ctrl+C to stop.
Named volumes keep your downloads and settings. Do not add -v to
docker compose down unless you intend to delete those volumes.

<p align="center"><a href="docs/readme/categories-and-storage.png"><img src="docs/readme/categories-and-storage.png" alt="TorrentNG WebUI library categories, disk usage and storage plan" width="640" /></a><br /><sub>Categories and storage</sub></p>

## Project and performance status

TorrentNG is pre-1.0, and settings and APIs can change. The
[December 15 release](https://github.com/snapetech-org/TorrentNG/releases/tag/main-20261215-1)
includes the opt-in Linux seed-read changes and their benchmark evidence.
A compact experimental build used less CPU than stock rTorrent 0.16.28
in all ten warm-cache 512 MiB random-seeding pairs, with **41.7% median
paired CPU savings**. Peak proportional memory was higher in all ten.
The result applies to that workload and build. See the
[benchmark summary](docs/research/README.md#december-15-warm-cache-seeding)
and [release evidence](docs/RELEASE_EVIDENCE.md#main-20261215-1).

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

See the [full sustained grant comparison](docs/research/seed-bounded-20261217.md)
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

See the [full results and per-round evidence](certification/reports/TorrentNG-current-client-comparison-20261024/README.md),
[exact run configuration](certification/reports/TorrentNG-current-client-comparison-20261024/run-config.md),
and [benchmark Compose file](deploy/interop/compose.yml).

The October 23 optimized candidate used scoped, ordered PGO and buffered reads.
It measured 3.409 CPU-s/GiB and 11.525 MiB peak PSS versus rTorrent at
2.439 and 10.533. Its paired ratios were 1.480 for CPU and 1.092 for PSS; it
failed the joint parity gate. The [frozen candidate config](certification/reports/TorrentNG-seed-execution-20261023/selected-candidate.json),
[qualification findings](certification/reports/TorrentNG-seed-execution-20261023/README.md),
and [Astra review](docs/reviews/2026-10-23-astra-architecture-review.md)
preserve its details. PGO and mapped backing remain opt-in.

## Research and results

- [Current comparison summary](docs/research/current-client-comparison.md) ·
  [full report and 15 verified runs](certification/reports/TorrentNG-current-client-comparison-20261024/README.md)
- [Exact comparison configuration and reproduction notes](certification/reports/TorrentNG-current-client-comparison-20261024/run-config.md)
- [Linux NOWAIT seed-read experiment](certification/reports/TorrentNG-nowait-seed-screen-20261024/README.md) — promising one-pass CPU/RAM reductions; remains opt-in and still above rTorrent.
- [Performance research index](docs/research/README.md) — best measured
  configurations, exact configs, discussion, gains, losses, and reverts
- [Historical performance ledger](docs/research/performance-history.md)
- [Archived detailed benchmark results](docs/research/client-performance-benchmark-archive.md)
- [Benchmark how-to](docs/CLIENT_PERFORMANCE_BENCHMARK.md)
- [Astra architecture review](docs/reviews/2026-10-23-astra-architecture-review.md)
- [PR #233 native-engine performance work](https://github.com/snapetech-org/TorrentNG/pull/233) ·
  [PR #235 comparison tooling and evidence](https://github.com/snapetech-org/TorrentNG/pull/235)
- [Backend performance claims audit](docs/BACKEND_PERFORMANCE_BENCHMARKS.md) ·
  [performance-scale claims audit](docs/PERFORMANCE_SCALE_CLAIMS_AUDIT.md)
- [Documentation index](docs/README.md)

## Before using a real library

Back up client state and downloaded files before importing, moving, or deleting
data. Migration starts with a report; review it before using --apply. Imported
progress may need a full data check before another client can resume it. See
the [migration guide](docs/MIGRATION.md) and
[backup and restore guide](docs/BACKUP_RESTORE.md).

## Development

Build the native server with Cargo:

    cargo build --release -p torrentngd

The default server build includes the native and qBittorrent APIs. Use the
full-compat feature to enable Transmission or Deluge RPC in a direct
torrentngd deployment. See [configuration](docs/CONFIGURATION.md) and
[contributing](CONTRIBUTING.md) for details.

Run the [local security scan](docs/security-scanning.md) with
scripts/security-scan-local.sh. The project also runs Semgrep in GitHub
Actions.

## Support and license

Ask for setup help or report a problem on
[Discord](https://discord.gg/5PyXBfvS6T). For security issues, follow
[SECURITY.md](SECURITY.md) and do not post them publicly.

Users are responsible for the content they download, seed, or manage and for
following applicable laws and licenses.

If TorrentNG is useful to you, [support its development on Ko-fi](https://ko-fi.com/snapetech).

TorrentNG is available under AGPL-3.0-or-later OR Commercial. Unless you have
a separate signed commercial license, the AGPL applies. See [LICENSE](LICENSE)
and [COMMERCIAL-LICENSE.md](COMMERCIAL-LICENSE.md).

TorrentNG is not affiliated with or endorsed by qBittorrent, rTorrent,
Transmission, Deluge, or other projects named in this repository.
