# Tracker Identity

TorrentNG's native-client default and upstream rTorrent/libtorrent 0.16.31
identity pair are:

```toml
user_agent = "rtorrent/0.16.31/0.16.31"
peer_id_prefix = "-lt101F-"
```

The peer ID is exactly 20 ASCII bytes: the 8-byte prefix above plus a
**12-byte suffix that must be unique per install**. Since 2026-09,
that suffix is generated once and persisted on first start (see
"Per-install peer ID generation" below) — it is no longer a hardcoded
literal. `user_agent` has no such requirement; sharing it across installs is
fine and expected.

The `kspls0` packaged-rTorrent deployment uses a tracker-specific compatibility
identity. For MAM and RED, the selected pair is the qBittorrent 5.2.0 User-Agent
`qBittorrent/5.2.0` and peer ID prefix `-qB5200-`, followed by the same
per-install 12-byte suffix. The engine remains rTorrent/libtorrent 0.16.31;
this production profile must be validated against each tracker's current
allowlist before use. Keep the User-Agent and build-time peer prefix paired.

## Incident: shared peer ID suffix caused MAM multi-client bans (2026-09-02)

From first release through 2026-09, the suffix was the hardcoded literal
`000000000000`, i.e. every install that did not explicitly set
`TNG_PEER_ID`/`TORRENTNG_PEER_ID` presented the byte-identical peer ID
`-lt100B-000000000000`. A user running TorrentNG against MAM (MyAnonamouse)
was banned three times for "running 10+ instances of the same client" while
seeding from a single host.

Root cause: peer_id exists specifically so a tracker can tell client
instances apart. Private-tracker anti-cheat (MAM's client/peer verification
included) treats the same peer_id showing up across multiple swarm
connections as one operator running several simultaneous clients — a
violation of most private trackers' multi-client rules. Because the suffix
was a compile-time literal shared by every unconfigured TorrentNG
deployment on earth (confirmed in every shipped default: `crates/rt-engine/
src/peer_id.rs`, `sidecar/src/config.rs`, and the packaged
`deploy/docker/sidecar.config.toml`, `deploy/systemd/torrentng.config.toml`,
and both `compose.yml` files' `TNG_PEER_ID` default), any two independent
installs seeding the same swarm — including two of the *same* user's own
hosts — would present the identical id, which is exactly what tracker
multi-client detection looks for.

This was not a rate-limiting, port-reuse, DHT, or dual-stack (TorrentNG client
plus compatible integration) issue — those were checked and ruled out. It was
purely the static
peer_id suffix. Fixed by generating a random 12-byte suffix per install and
persisting it (`crates/rt-engine/src/peer_id.rs::init`,
`sidecar/src/identity.rs::load_or_generate_peer_id`), so every install
still presents the `-lt101F-` family prefix (needed for trackers that
whitelist known clients) but a suffix unique to that one install.

**Do not revert the suffix to a shared/hardcoded value.** If you need a
reproducible id for testing, set `TNG_PEER_ID`/`TORRENTNG_PEER_ID`
explicitly rather than changing the generator's default.

**If you were affected by this before upgrading:** the new peer id is
generated fresh on first start after upgrade (see "Migrating an existing
install" below). Since it differs from the historical shared literal, it is
a *new* identity from the tracker's point of view — some trackers may still
want confirmation from support that a client bug, not intentional
multi-clienting, produced the earlier flag before removing a standing ban.

## Source Of Truth

This pair is derived from upstream rTorrent/libtorrent 0.16.31 source:

- libtorrent `configure.ac` sets `PEER_NAME` to `-lt101F-` for 0.16.31.
- rTorrent `configure.ac` builds `USER_AGENT` as `PACKAGE/VERSION/` plus
  `torrent::version()`, which is `rtorrent/0.16.31/0.16.31` when linked with
  libtorrent 0.16.31.

Both halves matter. Private trackers can reject a client when the peer ID family
and HTTP User-Agent do not match the client/version pair they allow.

## Per-install peer ID generation

The TorrentNG client and compatible rTorrent integration resolve the peer_id
the same way, in priority order:

1. `TORRENTNG_PEER_ID` / `TNG_PEER_ID` (TorrentNG client) or `TNG_PEER_ID` /
   `RTNG_PEER_ID` (compatible integration) — a full, explicit 20-byte
   override. Always wins.
2. A 12-byte suffix persisted from a previous run:
   - TorrentNG client: `<session_dir>/peer_id_suffix`
     (`crates/rt-engine/src/peer_id.rs`).
   - Compatible integration: `<data_dir>/peer_id_suffix`
     (`sidecar/src/identity.rs`).
3. Otherwise, a freshly generated random 12-character alphanumeric suffix,
   written to that same file so future restarts stay on the same identity.

The compatible rTorrent integration additionally treats `rtorrent.peer_id` in `config.toml` as a
sentinel: if it is still exactly `-lt101F-000000000000` after config-file and
env overrides are applied (i.e. nobody actually customized it), `Config::load`
resolves and persists a real per-install id in its place before startup
continues. This makes upgrading self-healing — an old config file or deploy
template that still hardcodes the literal default does not defeat the fix.

## TorrentNG Client

`crates/rt-engine/src/peer_id.rs` exposes `peer_id::init(session_dir)`,
called once from `torrentngd`'s `main.rs` right after the session directory
is created and before the engine starts. `our_peer_id()` (used by tracker
and peer-wire code) reads the value `init` resolved.

Explicit overrides:

```sh
TNG_USER_AGENT="rtorrent/0.16.31/0.16.31" \
TNG_PEER_ID="-lt101F-000000000000" \
torrentngd
```

Legacy override names also exist for TorrentNG-client compatibility:

```sh
TORRENTNG_USER_AGENT="rtorrent/0.16.31/0.16.31"
TORRENTNG_PEER_ID="-lt101F-000000000000"
```

Only set `TNG_PEER_ID`/`TORRENTNG_PEER_ID` to a literal like the example
above for reproducible testing on a single, throwaway install. Never bake a
literal peer_id into a shared config template, image, or fleet-wide env
var — that recreates the incident above.

## Compatible rTorrent Integration

The compatible integration uses the same `user_agent` in `sidecar/src/config.rs` and the
packaged deployment configs; `peer_id` is resolved per-install as described
above (packaged configs no longer set it):

```toml
[rtorrent]
user_agent = "rtorrent/0.16.31/0.16.31"
# peer_id intentionally omitted — see "Per-install peer ID generation"
```

Explicit override (only for pinning a specific install, not for templates):

```sh
TNG_USER_AGENT="rtorrent/0.16.31/0.16.31"
TNG_PEER_ID="-lt101F-000000000000"
```

The compatible integration also accepts `RTNG_USER_AGENT` and `RTNG_PEER_ID` for older host
service files. Those aliases must use the same values.

### Packaged rTorrent peer-family override

For packaged rTorrent, the tracker peer-ID family is compiled into libtorrent
as `PEER_NAME`; changing `d.local_id` over XMLRPC only changes the per-download
metadata and does not change the client identity used by tracker announces.
The `deploy/docker/Dockerfile` and `Dockerfile.phase1` builds expose the
`TNG_LIBTORRENT_PEER_NAME` build argument. Upstream libtorrent 0.16.31 uses
`-lt101F-`; the repository's production Dockerfile, production Compose file,
and configure-patch fallback default to `-lt100B-` to preserve the deployed
legacy tracker identity across upgrades. The production Docker build also
checks that the compiled libtorrent library contains the selected peer prefix,
so a source upgrade cannot silently ship a different prefix. Phase-one builds
keep the upstream default unless the override is explicitly set.
The argument changes the actual libtorrent peer ID family while the rTorrent
User-Agent remains controlled separately by `TNG_USER_AGENT`/`RTNG_USER_AGENT`.
Keep the production peer-family override during this rTorrent/libtorrent
version bump. The production User-Agent override reports
`rtorrent/0.16.31/0.16.31` for the upgraded engine.

Build the `kspls0` production image with the explicit
`TNG_LIBTORRENT_PEER_NAME=-lt100B-` argument even though it is the default, and
set the configured `rtorrent/0.16.31/0.16.31` User-Agent. Keep the
existing per-install 12-byte suffix unique and stable. Verify the compiled
image metadata reports `TNG_LIBTORRENT_PEER_NAME=-lt100B-`, and confirm an
actual tracker announce reports both the `-lt100B-` family and
`rtorrent/0.16.31/0.16.31`; neither config values nor `d.local_id` alone prove
this.

On startup the compatible integration:

1. Calls `network.http.user_agent.set` with rTorrent's required leading empty
   XMLRPC target argument.
2. Calls `d.multicall2` with `d.local_id.set=<resolved peer_id>` for loaded
   downloads.
3. Calls `d.save_full_session=` for the normal session checkpoint. This does
   **not** serialize `local_id`; the identity rewrite is therefore required
   on every rTorrent start.
4. Releases the packaged rTorrent `tng.identity_ready` startup gate and runs
   `scheduler.simple.update` over the `started` view.

The leading empty XMLRPC argument is the rTorrent target slot. It is not a
TorrentNG identity and must not be removed.

The packaged rTorrent build starts with `tng.identity_ready=0`. Session
torrents may enter the `started` desired-state view while the compatible
integration rewrites
their identities, but `scheduler.simple.added` is held back until the gate is
released. This prevents a startup announce with a stale or historical
`local_id`. The same `d.local_id.set=<resolved peer_id>` command is included
when the compatible integration handles `load.start` / `load.raw_start`, and is reapplied
before an explicit `start`, so torrents added after startup use the install
identity too.

## Migrating an existing install

Existing installs self-heal on their next restart after upgrading — no
manual file edits are required:

- **TorrentNG client (`torrentngd`)**: on next start, `peer_id::init` finds no
  `<session_dir>/peer_id_suffix`, generates one, and persists it.
- **Compatible rTorrent integration**: on next start, `Config::load` sees `rtorrent.peer_id` is
  still a current or legacy sentinel (`-lt101F-000000000000` or
  `-lt100B-000000000000`, whether from an old packaged
  config file or from having never set it) and replaces it with a generated,
  persisted id — unless the config or `TNG_PEER_ID`/`RTNG_PEER_ID` was
  explicitly set to something else, which is left untouched.

To confirm the new identity took effect, see Verification below. If a
tracker banned the account before this fix while `d.local_id` matched the
shared literal (see Incident above), restarting is necessary but may not be
sufficient — some trackers require a support ticket confirming the cause
before lifting the ban, since the old and new peer_ids are different
identities from the tracker's point of view.

## Values Not To Reintroduce

Do not use these:

| Bad value | Why it is wrong |
|---|---|
| `user_agent = "rtorrent/0.16.31"` | Strips the linked libtorrent version from rTorrent's upstream User-Agent. |
| `peer_id = "rtorrent/0.16.31/000"` | Starts with `rto`; trackers parse it as the wrong client family. |
| `peer_id = "-lt1011-000000000000"` | Guessed decimal version encoding; upstream libtorrent 0.16.31 uses `-lt101F-`. |
| Any hardcoded/shared 12-byte peer_id suffix, in code, a config template, or a fleet-wide env var | Recreates the 2026-09 MAM multi-client incident above — the suffix must be generated per install, never shared. |
| `d.local_id.set` alone | Changes per-download metadata but not the peer family compiled into libtorrent. |

## Verification

For a packaged compatible-client rTorrent container, verify the live tracker identity with
an SCGI/XMLRPC helper when one is available:

```sh
xmlrpc localhost network.http.user_agent
xmlrpc localhost d.multicall.range '' main 0 5 d.hash= d.local_id=
```

Expected: `network.http.user_agent` is `rtorrent/0.16.31/0.16.31`, and
`d.local_id` (hex) starts with the prefix bytes for `-lt101F-`
(`2D6C74313031462D`) followed by 12 bytes that are **not** all `30`
(ASCII `0`) — an all-`30` suffix means resolution fell back to the historical
sentinel and something is wrong (check `data_dir`/`session_dir` is writable).

The stock production image is intentionally small and may not ship an `xmlrpc`
CLI. The compatible-client service API can still verify the applied User-Agent
when authenticated:

```sh
curl -H "Authorization: Bearer $TNG_API_TOKEN" \
  http://127.0.0.1:8080/api/v1/settings/user-agent
```

To confirm the persisted per-install suffix directly:

```sh
# compatible-client service
cat "$TNG_DATA_DIR/peer_id_suffix"     # e.g. /var/lib/torrentng/peer_id_suffix
# TorrentNG client
cat "$TORRENTNGD_SESSION_DIR/peer_id_suffix"
```

It should be 12 alphanumeric characters and must differ between any two
independent installs. The image should also contain the upstream peer
prefix:

```sh
strings /usr/local/lib/libtorrent.so | grep -E -- '-lt101F-|-lt1011-'
printenv TNG_USER_AGENT RTNG_USER_AGENT
```

Expected result: `-lt101F-` is present, `-lt1011-` is absent, and any
`TNG_USER_AGENT` or `RTNG_USER_AGENT` override is
`rtorrent/0.16.31/0.16.31`.

## Check an installation

In WebUI settings, review the advertised HTTP user agent, build and peer ID
family. The family is just the prefix. The UI omits the persisted suffix.
Restoring the same session also restores its identity. Start an independent
session for a second simultaneous installation. Keep the original client
stopped during migration cutover.

Use **Settings → Backend → Incoming connections** to watch one minute of TCP
and µTP greetings by address family. Leave a torrent active during this check.
The counter advances on a parsed BitTorrent handshake, before torrent matching
or peer admission. A connection that sends no handshake does not count.
The test uses local engine evidence and sends no public probe. A local peer
can also produce a successful result. A silent swarm cannot establish a
firewall problem. Check the listening port against your router or VPN provider
if you expect incoming traffic. The check makes no forwarding changes and does
not establish that a VPN is carrying all traffic.
