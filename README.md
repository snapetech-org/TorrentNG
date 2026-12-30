# TorrentNG

TorrentNG is a self-hosted torrent manager with a native desktop app, a
headless server and browser interface, and a bridge for clients you already
run. Your torrents and files stay on the storage you choose. No hosted
account is required.

![TorrentNG showing Linux downloads](docs/assets/torrentng-default-dark-linux-isos.png)

> Try a disposable transfer first. Back up session state and files before importing an existing library. Keep server tokens private.

[Releases](https://github.com/snapetech-org/TorrentNG/releases) · [Desktop](docs/DESKTOP.md) · [Server](#start-the-server) · [Bridge](docs/DEPLOYMENT.md) · [Readiness](docs/CLIENT_READINESS.md) · [Migration](docs/MIGRATION.md) · [All guides](guides/README.md)

<table>
<tr>
<td align="center" valign="top" width="50%"><a href="docs/assets/torrentng-desktop-light.png"><img src="docs/readme/desktop.webp" width="100%" alt="TorrentNG desktop client with a list of sample transfers" /></a><br /><sub>Desktop transfers</sub></td>
<td align="center" valign="top" width="50%"><a href="docs/assets/torrentng-default-dark-linux-isos-settings.png"><img src="docs/readme/settings.webp" width="100%" alt="TorrentNG appearance preferences and theme selection" /></a><br /><sub>Appearance</sub></td>
</tr>
</table>

[Open the mobile WebUI view](webui/tests/e2e/webui-visual-cert.spec.ts-snapshots/torrent-workspace-hosted-mobile-linux.png)

## First transfer

Start with a [practice download](docs/PRACTICE.md) in an empty directory. Confirm where partial files land, pause and resume the transfer, then open the completed file. Check the client’s state after a restart before pointing it at a library.

| Task | Guide |
| --- | --- |
| Set the incomplete folder or prioritize playback | [Storage settings](docs/STAGING.md) |
| Add schedules, feeds and watch folders | [Operator jobs](docs/OPERATOR_JOBS.md) |
| Limit another device’s access | [Remote controls](docs/REMOTE_CONTROL.md) and [Bridge permissions](docs/BRIDGE_GRANTS.md) |
| Keep traffic on the intended interface | [Linux service](docs/GUARDED_SERVICE.md) and [native VPN setup](docs/NATIVE_VPN.md) |
| Rehearse a migration or create a torrent | [Library tools](docs/LIBRARY_TOOLS.md) |
| Assess performance | [Measurements and test limits](guides/benchmarks-and-project-status.md#project-and-performance-status) and [research](guides/benchmarks-and-project-status.md#research-and-results) |

**Privacy when switching swarms.** A public candidate advertises your peer address and metadata. Review [Swarm Switch](docs/SWARM_SWITCH.md) before comparing swarms or changing an external client’s entry. Keep your original torrent and check whether its history and settings survive the handoff.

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

## Before using a real library

Back up client state and downloaded files before importing, moving, or deleting
data. Migration starts with a report; review it before using --apply. Imported
progress may need a full data check before another client can resume it. See
the [migration guide](docs/MIGRATION.md) and
[backup and restore guide](docs/BACKUP_RESTORE.md).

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

<a id="table-of-contents"></a>

## Guides

<a id="start-here"></a><a id="swarm-switch"></a><a id="what-it-is"></a>

**[Transfer tools and controls](guides/transfer-tools-and-controls.md)**

<a id="earlier-five-client-release-default-screen"></a><a id="latest-sustained-upload-comparison"></a><a id="project-and-performance-status"></a><a id="research-and-results"></a>

**[Benchmarks and project status](guides/benchmarks-and-project-status.md)**

<a id="development"></a><a id="support-and-license"></a>

**[Development and support](guides/development-and-support.md)**

[Documentation index](docs/README.md) · [Report a security issue](SECURITY.md) · [Contribute](CONTRIBUTING.md) · [Attribution](NOTICE) · [License](LICENSE) · [Issues](https://github.com/snapetech-org/TorrentNG/issues)
