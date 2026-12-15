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

A [playback device](STAGING.md#signal-playback-from-another-device) can signal
that it is streaming without reading the library. A viewer can follow the catalogue and progress. An operator can also control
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

### Use the paired library in Desktop

Under **Server profiles**, select the paired token file for the exact server.
**View only** shows progress and read-only files with a refresh button.
**Operator access** also allows start, stop, recheck and reannounce. The
server continues to enforce permissions for every call. Both roles use
periodic catalogue updates. They cannot read full detail with tracker
passkeys, subscribe to the administrator event stream or alter file
priorities. Inbox and playback credentials cannot open a library.

A proxy should preserve the `X-TorrentNG-Role` response header on
`GET /api/v1/transfer/info`. If an older server or proxy omits it,
Desktop switches to read-only files when full details are forbidden.
Reconnect after upgrading to restore the operator buttons. Revocation
ends the connection when the next authenticated request is rejected.

To reproduce the paired client test on Linux, build the current daemon and
run the following from the repository root. The test creates a temporary
session, uses a paused private torrent, and revokes both devices.

```sh
cargo build --locked -p torrentngd
TORRENTNG_PAIRING=1 TORRENTNGD_BIN="$PWD/target/debug/torrentngd" \
  cargo test --locked --manifest-path crates/torrentng-desktop/Cargo.toml \
  --lib sync::tests::paired_catalogue_roles_see_files_and_respect_revocation -- --ignored --exact
```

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

### In Desktop

Connect to a native daemon using HTTPS or loopback and an administrator
credential. Select 1–256 private torrents and choose **Private trackers**.
Enter the full current and replacement HTTPS announce URLs in the two
masked fields. They must have the same host and effective port. Select
**Review changes**. Verify the site, port, hashes, zero-based tiers and
tracker counts. Cancel to correct either URL or change the selection.
**Apply tracker changes** saves one torrent at a time and lists the hashes
confirmed by the daemon. If it stops, inspect the reported torrent before
retrying. If contact is lost, check every selected torrent.

The editor sends the URLs directly to the daemon. It needs no Python
helper or local change file. The daemon stores the replacement in the
session. Clear any sensitive URLs from clipboard history.

### In the WebUI

Connect directly to the native daemon through HTTPS or loopback. Select
the private torrents, open **Edit selected** and expand **Private trackers**.
Paste the exact existing and replacement HTTPS announce URLs into the
masked fields. Both must use the same host and port. Preview the site,
hashes and tiers, then choose **Apply tracker changes**. Editing either URL
discards the review. The form clears both fields after an apply attempt.
A partial result lists confirmed hashes and the first hash to inspect.
After any interruption, check the current tracker list before retrying.
The WebUI does not write the URLs to browser storage. Decline any password
manager prompts to save these fields.

### From a file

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

## Desktop

Open **Library tools** and choose a task. Remote administration tasks use the
server address and an explicit administrator token file even if Desktop
currently runs a local engine. They never forward the Desktop login.

- **Invite a device** lists the current grants before asking for confirmation.
  Pick the role and a new private output file. The inbox role also needs a
  fixed server folder.
- **Pair this device** exchanges the invitation for a private token file.
  Viewer and operator devices can select that file in **Server profiles**.
  Inbox and playback credentials cannot browse a library.
- **Review or revoke devices** lists invitations and paired devices. To revoke
  one, enter its name, preview the list again and confirm.
- **Download server schedule** saves the current revision in a private file.
  Edit the plan there, then use **Update server schedule**. The preview
  displays run status. It never displays the contents of the private file.
- **Search server inbox** and **Review or retry server jobs** find submissions
  and release an individual receipt. At the command line use
  `retry -- RECEIPT` for a receipt starting with a hyphen.
- The optional **Rotate private trackers** tool uses the JSON format above. For the local
  engine use `"server": "desktop"` and select the local engine checkbox.
  A remote change file must specify the exact server URL. The review shows
  the host, port, hashes and tiers. Changing any field clears confirmation.
  On a partial failure, recheck the selection before retrying.
