# Remote control

Use HTTPS through a trusted proxy or loopback HTTP. Keep an administrator
API token in a private file. Neither feature is enabled by default. Both
require configured API tokens and refuse cookie authentication. The daemon
as shipped does not terminate TLS. Protect private files with user-only
permissions or a restrictive Windows ACL. Never use a shared sync directory.

## Enrol or disconnect a device

Start the native daemon with `TORRENTNG_PAIRING=1`. On the administrator's
computer run the following from the repository root.

```sh
python3 scripts/tng_remote.py --url https://seed.example --token-file admin.token invite tablet viewer tablet.invite
```

Transfer only the invitation over a private channel. It expires in five
minutes and can be exchanged once. On the receiving computer verify the
server address independently, then run the command below. Set the resulting
file as the server profile's token file. Delete the spent invitation.

```sh
python3 scripts/tng_remote.py --url https://seed.example claim tablet.invite tablet.token
```

A viewer can follow the catalogue and progress. An operator can also control
individual transfers, including pause, resume, recheck and reannounce. An
inbox device can submit to one fixed, absolute server directory. Specify
`inbox` and `--destination /srv/downloads` at invitation time. The same
scoped rules apply to paired credentials and native file grants. Pairing
stores only secret digests in the daemon session. The 128-entry limit includes
pending invitations. Use unique names across manually configured and paired
devices for clear audit logs. Revoke a lost invitation or device immediately.

```sh
python3 scripts/tng_remote.py --url https://seed.example --token-file admin.token devices
python3 scripts/tng_remote.py --url https://seed.example --token-file admin.token revoke tablet
```

Revocation applies to subsequent requests. Disabling pairing disables all
paired credentials until enabled again. Keep backups of the pairing database
private. Restoring old backups can re-enable revoked credentials.

## Change a schedule or rotate feed credentials

Set `TORRENTNG_REMOTE_AUTOMATION=1`, `TORRENTNG_AUTOMATION_RELOAD=1` and
`TORRENTNG_AUTOMATION_FILE` to an absolute path in a private writable directory
on the daemon host. Start with an existing valid [plan](OPERATOR_JOBS.md).
Grant this ability only to administrators trusted with the daemon account's
file access, feed credentials and scheduled workflow permissions.

```sh
python3 scripts/tng_remote.py --url https://seed.example --token-file admin.token pull jobs.json
# Edit only the plan object in the private file, leaving the revision and server intact.
python3 scripts/tng_remote.py --url https://seed.example --token-file admin.token apply jobs.json
python3 scripts/tng_remote.py --url https://seed.example --token-file admin.token status
python3 scripts/tng_remote.py --url https://seed.example --token-file admin.token inbox --query release
```

Use a fresh output path on each pull. A stale revision returns HTTP 409.
Pull again and reconcile the edits. The daemon validates and atomically
replaces the file, then reads it on its next scheduler pass. Avoid concurrent
local file writers during an update. Inspect run status after saving. Use
`inbox --before CURSOR` to advance past a page. Check the library for an
existing submission before using `retry RECEIPT` on an uncertain watch or feed
result. The command releases that receipt for the next scan. It refuses a
busy submission or an ineligible receipt.

The [Bridge](BRIDGE_GRANTS.md) has a separate credential store and scope set.

## Review private tracker rotations

Place the server URL, exact old and new announce URLs and selected private
torrent hashes in a private JSON file. Use the real full URLs only in that
file. No wildcard replacement is performed.

```json
{
  "server": "https://seed.example",
  "from": "https://tracker.example/previous/announce",
  "to": "https://tracker.example/replacement/announce",
  "hashes": ["0123456789abcdef0123456789abcdef01234567"]
}
```

```sh
python3 scripts/tng_remote.py --url https://seed.example --token-file admin.token rotate change.json
python3 scripts/tng_remote.py --url https://seed.example --token-file admin.token rotate change.json --confirm REVIEW_RECEIPT
```

Review the hostname, hashes, zero-based tiers and counts before confirming.
Both URLs must use HTTPS with the same host and effective port. A batch can
cover 1–256 unique private torrents, with one exact match in each. A public
torrent, an existing replacement, a stale receipt or a changed tracker list
stops the operation. The native engine preserves metainfo tier positions for
one-for-one replacements across restarts. A different tracker count can
require a fresh tier layout. Changes commit per torrent. On a mid-batch error
the CLI reports acknowledged hashes and the hash to inspect before a fresh
review. Update tracker-specific rules or externally stored passkeys separately.
