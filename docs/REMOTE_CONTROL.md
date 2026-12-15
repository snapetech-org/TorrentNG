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
