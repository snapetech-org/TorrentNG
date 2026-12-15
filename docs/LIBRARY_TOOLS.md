# Create torrents and check existing data

The optional offline tools use Python 3.11 and the libtorrent Python bindings
tested with `libtorrent==2.1.3`. Install in a virtual environment. The native
daemon runs independently of these bindings. Neither command starts a peer
session, contacts trackers, alters another client's state, or starts seeding.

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

To seed, add the result paused. Follow `torrentng_save_path` in the result.
For a typical folder, v1 and hybrid use its parent. Pure v2 can require the
folder itself because TorrentNG uses the file tree directly. Check the
displayed paths against the originals. Recheck and confirm every file before
starting. Keep one active owner during migration.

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
