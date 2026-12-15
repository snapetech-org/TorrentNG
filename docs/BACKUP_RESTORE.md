# Backup And Restore

This procedure covers TorrentNG-client state: SQLite session DB, stored torrent
metainfo, fastresume state, config, and operator-owned certification artifacts.

## What To Back Up

- TorrentNG-client `config.toml` and any environment file that provides
  `TORRENTNGD_CONFIG`, API tokens, storage roots, and listen ports.
- The TorrentNG-client session directory containing `state.db`, stored `.torrent`
  blobs, fastresume state, and job/event state.
- Storage-root metadata if deployed separately from payload files.
- Certification reports under `certification/reports/` for release evidence.

Payload files do not need to be copied for a client-state backup if they are on
durable storage and paths will be restored unchanged. Back them up separately
according to the storage platform policy.

## Encrypted snapshots

Run the commands below under the same account as the daemon and from its
working directory if the configured session directory is relative. Use
Python 3.11 or newer and install `pyrage==1.4.0` in a virtual environment.
Run `inspect` first. The database defaults to `state.db` inside the session
directory. An absolute `db.path` overrides that location. A relative
`db.path` is resolved under the session directory. The token file is relative
to the configuration file.

Stop the daemon for a consistent snapshot across SQLite, metadata and resume
files. The tool uses SQLite's backup API, checks the database, compares the
file inventory and rejects detected changes. These checks cannot make a live
multi-file copy atomic. Allow space for private temporary plaintext files and
the encrypted output. Keep your private key off the backup volume. On systems
without POSIX permissions, restrict access to the key directory yourself.

```sh
python3 scripts/tng_state.py inspect /config/config.toml
python3 scripts/tng_state.py keygen /private/torrentng.key
# Substitute the public recipient printed by keygen. Reuse it for later backups.
python3 scripts/tng_state.py backup /config/config.toml /backup/library.age --recipient "$RECIPIENT"
python3 scripts/tng_state.py verify /backup/library.age --identity /private/torrentng.key
python3 scripts/tng_state.py restore /backup/library.age /recovery/staged --identity /private/torrentng.key
```

The archive contains the actual configuration, configured token file,
session authentication files, peer identity suffix, database, active torrent
metadata, fastresume files, and a versioned checksum manifest. It omits
payload data, quarantine, lock files, transient process state, external
environment variables and separately managed secrets. The archive name
must be new. The destination filesystem must support hard links to publish
a finished archive without replacing an existing one.

Verification decrypts into a private temporary directory. Restore verifies
all entries, checks the database and compares the torrent count, then moves
the result to a new directory under an existing parent. It cannot overwrite
a running installation. Review `original-config.toml.txt` before installing it.
Place the staged `state.db` and optional `api_tokens_file` at the paths shown
in the configuration. Keep the old installation stopped and retain a rollback
copy. Do not run two clients with the same peer identity or write to the
same payload concurrently. Verify paths and sample hashes before resuming.
Delete the plaintext staging copy after recovery.

## Manual backup with default paths

Use SQLite's online backup support or stop writes briefly before copying. Do not
copy a hot WAL database by copying only the main `.db` file.

```sh
sqlite3 /config/session/state.db ".backup '/backup/state.db'"
rsync -a /config/session/torrents/ /backup/torrents/
rsync -a /config/session/fastresume/ /backup/fastresume/
cp /config/config.toml /backup/config.toml
```

Run the disposable repository certification drill after a release build. It
uses temporary session/data roots, performs a SQLite online backup, restores to
a different root, starts a second daemon, and proves that restored metadata can
be mutated. It does not copy payload bytes and never touches the configured
TorrentNG/LVM roots:

```sh
cargo build --release --locked -p torrentngd
scripts/backup_restore_certification.sh
```

The generated report is written under `certification/reports/`. Treat a
passing drill as proof of session-backup choreography only; payload backup,
filesystem snapshots, encryption, retention, and restore testing on the actual
storage device remain deployment responsibilities.

## Compatible-client sidecar state

The compatible-client sidecar stores `cache.db` and `peer_id_suffix` under its
configured `data_dir` (the packaged Compose default is `/var/lib/torrentng`).
Keep that directory with the service's configuration and rTorrent session
state. The Docker Compose files use separate named state volumes for each
backend service; do not share one state volume between simultaneously running
services.

Older Compose deployments did not mount `/var/lib/torrentng`, so their state
lived in the container's writable layer. Before the first update that adds the
named volume, stop the old service and seed the new volume before starting its
replacement. Run these commands with the same Compose project name and
environment used by the deployment:

```sh
service=torrentng
volume_key=torrentng-state
container_id="$(docker compose -f deploy/docker/compose.yml ps -q "$service")"
test -n "$container_id"
state_export="$(mktemp -d)"
docker compose -f deploy/docker/compose.yml stop "$service"
docker cp "$container_id:/var/lib/torrentng/." "$state_export/"
state_volume="$(docker compose -f deploy/docker/compose.yml config --format json | jq -r --arg key "$volume_key" '.volumes[$key].name')"
if docker volume inspect "$state_volume" >/dev/null 2>&1; then
  printf 'Refusing to overwrite existing volume %s\n' "$state_volume" >&2
  exit 1
fi
docker volume create "$state_volume"
docker run --rm \
  --mount "type=volume,source=$state_volume,target=/state" \
  --mount "type=bind,source=$state_export,target=/source,readonly" \
  alpine:3.24.4@sha256:f59abe656b692d901e184be3445e084786602108599d2a51d229c0f5a48c71bf sh -ec 'cp -a /source/. /state/'
docker compose -f deploy/docker/compose.yml up -d --build --force-recreate "$service"
printf 'Keep the state export at %s until restore is verified.\n' "$state_export"
```

For the qBittorrent, Transmission, or Deluge profiles, set `service` to
`torrentng-qbittorrent`, `torrentng-transmission`, or `torrentng-deluge`, and
set `volume_key` to the corresponding `torrentng-*-state` key in
`deploy/docker/compose.yml`. Keep the export until the service is healthy and
the persisted identity is verified; it contains private application state.

## Restore

1. Stop `torrentngd`.
2. Move the current session directory aside.
3. Restore `state.db`, torrent blobs, fastresume state, and config.
4. Start `torrentngd`.
5. Check `/health`, `/api/v1/torrents`, and the qBit compatibility list.
6. Run targeted rechecks only for torrents whose payload paths changed.

## Migration Rollback

Migration scanners are read-only against source clients. Keep the original
rTorrent session directory, qBittorrent `BT_backup`, or Transmission session
directory unchanged until the TorrentNG client has seeded successfully.

If import output is wrong:

1. Stop `torrentngd`.
2. Restore the pre-import TorrentNG-client DB backup.
3. Adjust path/category/tag remaps or source staging files.
4. Re-run dry-run import and compare the markdown report before applying.

Do not delete the old client state until the TorrentNG client has passed a
restart, list, tracker, and sample recheck certification cycle.

## Select a staged library or roll back

Desktop Tools offers **Import an existing library**, **Switch libraries** and
**Roll back library**. Select the source client's metadata folder, a download
root and a fresh staging directory. The preview compares the source with a
private snapshot of recognized metadata files. Stop the old writer before
applying. If either plan changes, repeat the preview. A redirected download
tree can be expressed as `/old/path=/new/path`.

Stop the destination daemon too. For Desktop use **Stop engine**, then select
its `engine-config.toml`. The session directory must be explicit and absolute.
The switch accepts a native migration stage or a restored session containing
only stopped or paused entries. It checks the database, metainfo identities,
layout and payload hashes using Python libtorrent. Shared files and missing
bytes are reported. Recheck before resuming. Do not start both writers.

The equivalent CLI actions are below. Run each without `--confirm` first.
Review the output and repeat with `--confirm` and the returned review digest.
Every operation rechecks its inputs. Keep both libraries and the original
configuration in place.

```sh
python3 scripts/tng_state.py stage /usr/bin/torrentngd qbittorrent /old/BT_backup /media /private/stage
python3 scripts/tng_state.py cutover /private/config.toml /private/stage
python3 scripts/tng_state.py rollback /private/config.toml
```

An atomic `.tng-current.json` in the original session selects the staged
session and its database. Network and storage configuration still come
from the original TOML. The daemon holds lifetime locks on both session
directories and the selected database. Other torrent clients do not honor
these locks. Rolling back removes the selection and preserves both databases.
It cannot undo changes to shared payloads. Older TorrentNG binaries may
ignore the selection. Roll back explicitly before downgrading.
