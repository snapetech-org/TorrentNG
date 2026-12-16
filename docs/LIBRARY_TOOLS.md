# Create torrents and check existing data

The optional library tools use Python 3.11 or later with libtorrent Python
bindings. Creation supports the file storage API in Debian 2.0.11 and
the file entry API in 2.1.3. Install the bindings in a compatible Python
environment. The native daemon runs independently of these bindings.
Creation, rehearsal and recovery work offline. Only a confirmed
**Seed existing files** action asks a running local daemon to share data.

## Create a torrent

```sh
python3 scripts/tng_library.py create /data/Album /exports/Album.torrent --format hybrid
python3 scripts/tng_library.py create /data/Album /exports/Album-private.torrent --format v2 --piece-kib 256 --private --trackers /private/tiers.txt
```

Choose `v1`, `hybrid` or `v2`. Omit piece size for automatic selection.
A tracker file contains one tier per line, with space-separated URLs within
a tier. Keep tracker files private. For public torrents the tool prints a
hash-only magnet with no tracker credentials. Private torrents require at
least one tracker and suppress magnet output. Use Ctrl+C to cancel hashing.
The tool refuses symlinks, changing input and overwriting existing output.
The source tree includes hidden files. Review it before sharing.

## Seed existing files

Keep other writers stopped. In **Tools → Seed existing files**, select the
.torrent and the exact local save folder. Follow `torrentng_save_path` in the
creation result.
For a typical folder, v1 and hybrid use its parent. Pure v2 can require the
folder itself because TorrentNG uses the file tree directly. Check the
displayed paths against the originals. Keep one active owner during migration.

Choose **Preview**. This reads every physical file and verifies each applicable
v1 piece and v2 root. The preview includes the save folder, identity, privacy
flag, tracker count and verified size. Use a torrent from a source you trust
and check where it will announce before sharing. Select **Verify and start
sharing** only if you intend to make the files available to peers.

To use the same workflow from a terminal, point these commands at the
configuration for the running desktop engine. Replace `REVIEW` with the
`review` value from the first command.

```sh
python3 scripts/tng_library.py seed /exports/Album.torrent /data --desktop-config /private/engine-config.toml
python3 scripts/tng_library.py seed /exports/Album.torrent /data --desktop-config /private/engine-config.toml --confirm REVIEW
```

The second invocation checks the preview identity and hashes the files
again. If everything matches, it adds a **new paused** entry, requests a native
recheck and compares the verified bytes and file paths before requesting
start. The daemon uses its usual sharing and download settings after start.
Keep the original data unchanged. A changed destination, changed metainfo,
incomplete payload or duplicate requires review. A stopped or interrupted
command may leave a paused, checking or started entry. Inspect the local
library before retrying. The tool never removes an entry on failure.

This workflow requires the local desktop configuration. For a remote server,
add the result paused on that server, recheck the files there and verify the
results before starting.

### Short v2 files and older receivers

Some libtorrent 2.0 receivers request a full 16 KiB block at the end
of a short v2 file. For pure v2 torrents containing multiple files,
TorrentNG reads the available prefix and supplies zeros for the
remainder of that aligned block. The request must start inside the
file and end within the nominal piece. A request entirely in the gap
is rejected. Exact-length requests still return just the file data.
The added bytes exist only in the reply and count towards the peer's
memory and upload limits. Neither the file nor its Merkle tree changes.

## Rehearse without switching clients

```sh
python3 scripts/tng_library.py rehearse /export/torrents /data --sample 10
python3 scripts/tng_library.py rehearse /export/one.torrent /data /archive --scan --verify --paths
```

Point the tool at exported torrent files, including a copy of a qBittorrent
BT_backup directory. First try exact paths. Add `--scan` to search the selected
roots by name and size, then by unique size. Ambiguous candidates stay
unresolved. `--paths` prints sensitive local paths for review. Output is JSON
lines followed by logical bytes and counts. Exit status 2 signals exceptions
or unresolved files. A size match alone never proves identity.

Full verification checks the ordered v1 piece stream including cross-file
boundaries and virtual padding. For v2 it recomputes each nonempty file's
Merkle root. A hybrid must pass both. Budget up to two full reads for a
hybrid. Repeat verification on stable data after the previous writer has
stopped. The report cannot transfer priorities, labels, seed time, ratio or
tracker policies. Use [migration instructions](MIGRATION.md) for actual import
and [encrypted snapshots](BACKUP_RESTORE.md) before changing a session.

## Recover a full or partial download

```sh
python3 scripts/tng_library.py recover /export/one.torrent /archive /old-downloads
python3 scripts/tng_library.py recover /export/one.torrent /archive /old-downloads --copy-to /new-downloads
```

Preview scans only the specified roots. It reports verified file and byte
counts, elapsed verification time, ambiguous matches and files left unresolved.
A v1 file needs every piece that touches it. If the next file is missing and
both share a piece, the first file is withheld too. V2 requires each file's
Merkle root. A hybrid must pass both checks. A same-size match alone is
insufficient.

With `--copy-to`, choose an existing private destination outside those roots.
The tool creates a new directory, copies verified files under their intended
names and checks the copies again. Links to the originals are never created.
There must be space for independent copies. Exit status 2 can indicate a
partial recovery. Check the reported `save_path` and unresolved count.
If no files verify, no folder is created.

Use the returned folder as the save path when adding that torrent paused
in TorrentNG. Recheck before starting. The tool makes no changes to any
running client and sends no announces. Actual network savings depend on the
recheck, shared pieces and changes to the data. Stop any competing writer
before using recovered data in a live session.

### Add the recovered files to Desktop

Open **Tools → Adopt a partial download** with the local engine running.
Select a torrent, source tree and a separate existing staging folder.
Preview reports the maximum reusable bytes. Stop competing writers.
Confirmation verifies the preview digest, creates independent copies,
adds a new paused transfer, and checks it using the native engine. The
original tree may have renamed or missing files. Ambiguous matches are
left out. The tool refuses an existing transfer with the same hash.

For the equivalent CLI flow, run this command once and repeat it with
`--confirm` followed by the returned `review` digest.

```sh
python3 scripts/tng_library.py adopt /export/one.torrent /archive --staging /new-downloads --desktop-config /private/engine-config.toml
```

To choose among same-size matches, use `rehearse --scan --paths` locally.
The `alternatives` list shows up to eight candidate paths for each of the
first 50 ambiguous names. Save a private TOML file and select it under
**Optional file choices** or pass it to `adopt --matches`. Use the exact
`wanted` value on the left and an absolute path under a selected source
root on the right.

```toml
[files]
"Album/01.wav" = "/archive/renamed.wav"
```

Explicit choices must pass piece verification. Links and out-of-tree
paths are refused. Changing a file selection invalidates the preview.

Compare `native_verified_bytes` with `payload_bytes_still_needed`.
These are payload counts after the recheck. Actual traffic also depends
on padding, piece boundaries, retries and protocol overhead. The transfer
stays paused. If the tool loses the server reply, check Desktop before
retrying. A staged directory may already belong to the new transfer.

## Publish a verified copy to a media inbox

A process killed before publication can leave a partial `.tng-*` directory
in the private staging folder. A retry creates a fresh copy. It never
promotes or removes the abandoned tree. Review stale copies separately
when no writer is active. After a lost response, check the inbox first.

On Linux, run the following on the same host and in the same filesystem
namespace as a native TorrentNG daemon. Use its actual save path for
`--source`. Keep all three directories separate. Only the inbox should
be watched by the importer. Place staging on the inbox filesystem and make
it private to this account. The payload can be on another device.

```sh
python3 scripts/tng_publish.py /export/show.torrent \
  --token-file /private/tng.token --source /data/downloads \
  --staging /media/staging --inbox /media/incoming --reserve-bytes 1073741824
```

The preview reads every file and returns the space requirement, whether it
fits with the requested reserve and whether the files share a device with
the inbox. Add `--apply` for an independent copy. Leave the originals
in place for seeding. Consumers must have read access to the private
published directory. Use the same service account when possible.

The command checks the daemon's identity, save location, transfer state,
file list and verified byte counts. It requires the whole original payload,
including files omitted by a partial download, and refuses renamed layouts.
It verifies the source and staged copy against the torrent, syncs files
and directories, then checks the daemon again. Publication uses a Linux
no-replace rename to an info-hash directory. The final JSON status
`ready_for_import` is emitted only after syncing both parent directories.
The path and directory name are sensitive.

If the process dies before publication, inspect the private staging
directory for leftovers. A failure just after rename may leave a complete
inbox directory without a confirmation. Check that directory before
retrying. An existing destination always blocks a retry. Keep an external
record of completed imports if a downstream application moves the directory.
This is a one-shot local publisher. TorrentNG's live download path is
unchanged. To test direct imports over the qBittorrent API, see the
[Sonarr and Radarr rehearsal](OPERATOR_JOBS.md#test-sonarr-and-radarr-imports-locally).

## Stage a reversible native migration

Stop the source client and keep its session intact. Use a fresh absolute path
on a private local disk. The source and destination must never write the same
downloads concurrently.

```sh
torrentngd migrate --source qbittorrent --from /old/BT_backup \
  --report-json /private/preview.json
torrentngd migrate --source qbittorrent --from /old/BT_backup \
  --apply --stage /private/try-1 --storage-root /data/downloads \
  --policy verify --report-json /private/result.json
TORRENTNGD_CONFIG=/private/try-1/torrentng.toml torrentngd
```

For Transmission point `--from` at the directory containing both `torrents`
and `resume`. Review the JSON before starting. It contains private names and
paths, source pause state, dates, category, tags, counters, effective file
selection, limits, target path and target state. Use `--remap OLD=NEW` if
paths changed. Transmission low priority maps to normal. The importer treats
its block progress as unverified. Recheck the files in TorrentNG.

Review the preview's target paths. Pass `--storage-root` once for each
existing download tree the daemon may access. Keep session files outside
these trees. Staging refuses paths outside the approved roots, including
symlink escapes. A torrent with no recorded path defaults to the new
session's empty `downloads` folder unless you set `--default-save-path`.
The importer never grants a directory access based solely on a resume file.

A stage always starts stopped with DHT disabled, a new token in the private
config and the API on loopback port 8080. The config appears only after
checking the database and paused count. A failed stage can leave an
incomplete directory. Use a new directory to retry. Review tracker rules,
global limits, renamed files, and any nonstandard layout. The importer does
not enable source scripts, force-start or custom removal actions.

To roll back, stop the staged daemon and start the old client with its
unchanged configuration. This switches session state only. It cannot undo
changes to shared payload files after resuming. Plain `--apply` without
`--stage` still updates the configured destination in place.
