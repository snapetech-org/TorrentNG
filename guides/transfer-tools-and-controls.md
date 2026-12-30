[TorrentNG](../README.md) / [Guides](README.md) / Transfer tools and controls

# Transfer tools and controls

- [Start here](#start-here)
- [What it is](#what-it-is)

## Start here

For a local download, follow the [desktop instructions](../docs/DESKTOP.md).
For a NAS or server, use the [server setup](../README.md#start-the-server) and open
its WebUI. [Try a disposable transfer](../docs/PRACTICE.md) before moving a
library. These instructions describe this source revision. Older downloads
may lack features added since their tag.

| Task | Guide |
|---|---|
| Try a download without finding a torrent | [Desktop practice download](../docs/DESKTOP.md#try-it-before-adding-your-own-files) |
| Find a finished file or change a transfer | [Desktop controls](../docs/DESKTOP.md#find-finished-downloads) |
| Install, verify or roll back a Linux bundle | [Portable upgrades and signatures](../docs/DESKTOP.md#portable-linux-upgrades) |
| Verify a Windows, macOS or Linux package | [Desktop signatures and build attestations](../packaging/desktop/SIGNING.md#verify-downloaded-files) |
| Check what works and what needs testing | [Client readiness and remaining work](../docs/CLIENT_READINESS.md) |
| Protect a library before moving or upgrading | [Encrypted backup and restore](../docs/BACKUP_RESTORE.md) |
| Create torrents, seed existing files or recover data | [Creation and migration rehearsal](../docs/LIBRARY_TOOLS.md) |
| Try a migration while keeping the old session | [Staged import and rollback](../docs/LIBRARY_TOOLS.md#stage-a-reversible-native-migration) |
| Schedule watch folders, feeds, rules or quiet hours | [Built-in daemon schedules](../docs/OPERATOR_JOBS.md#run-schedules-in-torrentngd) |
| Set up production signing, notarization or lab checks | [Signing and qualification handoff](../docs/SIGNING_AND_QUALIFICATION_HANDOFF.md) |
| Require a VPN or recover after a share goes offline | [Protected Linux service](../docs/GUARDED_SERVICE.md) or [Windows and Mac VPN setup](../docs/NATIVE_VPN.md) |
| Pair devices, manage a remote schedule or rotate tracker credentials | [Remote controls in Desktop and CLI](../docs/REMOTE_CONTROL.md) |
| Give a Bridge client limited access | [Bridge roles and diagnostics](../docs/BRIDGE_GRANTS.md) |
| Set an incomplete folder or prioritize playback | [Storage settings](../docs/STAGING.md) |
| Assign API roles or require a specific disk | [Server access and resource checks](../docs/SERVER_GUARDS.md) |
| Test an automated download and import | [Sonarr and Radarr](../docs/OPERATOR_JOBS.md#test-sonarr-and-radarr-imports-locally) or [qBittorrent API](../docs/OPERATOR_JOBS.md#rehearse-a-qbittorrent-import) |
| Test downloads during a recheck, move and media read | [Mixed storage workload](../docs/MIXED_WORKLOAD.md) |
| Check TCP and µTP with libtorrent | [Independent client test](../docs/PRACTICE.md#independent-client-check) |

## What it is

TorrentNG provides one WebUI and automation API for its built-in Engine and
supported connections to qBittorrent, rTorrent, Transmission, and Deluge.
With an existing client, that client keeps control of transfers and files.
With the TorrentNG Engine, TorrentNG manages transfers, storage, and saved
state. See the [local MCP integration guide](../docs/integrations/snapetech-mcp.md)
for local assistant access.

### Swarm Switch

[Swarm Switch](../docs/SWARM_SWITCH.md) helps recover a slow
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
a [file-preserving handoff](../docs/SWARM_SWITCH.md#external-bridge-clients).
That mode replaces the client entry and can reset client history and settings.
Transmission and Deluge require the original private `.torrent` file.

[All guides](README.md) · [Back to TorrentNG](../README.md)
