# Check a server and automate routine work

For recurring work inside the daemon, see [native schedules](#run-schedules-in-torrentngd).
Choose a single scheduler per folder, feed or bandwidth policy.

The optional Python 3.11 CLI uses TorrentNG's native API. Run it once per
invocation. When scheduling the CLI with an OS timer, prevent overlapping
invocations. Keep the token file and ledger in a directory only the service
account can access. Use the full HTTPS URL of a remote instance or loopback
HTTP for a local daemon. Redirects and environment proxies are disabled.

```sh
tng_ops() {
    python3 scripts/tng_ops.py --url https://nas.example.org --token-file /private/tng.token "$@"
}
tng_ops doctor
tng_ops replay torrent_added --days 7
tng_ops seeds --ratio 1.5 --limit 10
```

**Doctor** measures API responses, root availability, qBittorrent-compatible
list and category access, event levels and the selected rate mode. The report
omits payload names, paths, IPs, tracker URLs, free-text errors, tokens and
hashes. Review counts and timings before sharing. An unavailable endpoint
produces a nonzero exit. This read-only check cannot certify write access
from another application. Run [the practice transfer](PRACTICE.md) separately.

For a browser report, open **Settings → Backend → Prepare support report**.
Select the sections to share. The preview captures the build and supported
controls. Incoming connection counts are optional. Only the values shown in
the preview are copied. Close and reopen it for a fresh snapshot. When the
clipboard is unavailable, select the text and copy it manually. This view
uses the diagnostics already loaded in the browser. It excludes arbitrary
server messages, tracker details, paths, port numbers and addresses.

**Replay** counts retained events matching one or more kinds over the requested
period. Enter comma-separated kinds in Desktop or on the command line. It displays the oldest event and whether it hit the 1,000-event
query cap. Counts can be incomplete. To check proposed category and
location changes against the event stream, add a TOML file.

```toml
[[rule]]
name = "Archive"
category = "New"
action = "set_category"
target_category = "Archive"

[[rule]]
name = "Sort into shows"
category = "New"
action = "set_category"
target_category = "Shows"
```

```sh
tng_ops replay labels_updated --days 7 --rules /private/proposals.toml
```

Both sample rules compete for the same category. The report names
conflicting rules and counts repeated requests for the same change.
Use `set_location` and `target_path` to model a move. Known move bytes
sum one size per destination per event. Conflicting destinations count
separately. Unknown sizes have a separate count.

For a chain, run `tng_ops replay labels_updated,torrent_state_changed
--days 7 --rules /private/proposals.toml`. This uses the latest 1,000 events
across all kinds. Add `kind = "labels_updated"` to restrict a rule to an
event kind. Use `save_path` to filter by the exact recorded source path.

The main counts evaluate historical evidence independently. The separate
`ordered` projection walks event IDs from oldest to newest. Each rule
runs once per event in file order. A proposed location or category is
visible to later rules for that torrent unless a new event supplies the
field. The projection skips unchanged targets and blocks returns to a
previous value in a chain. It reports indirect dependencies and totals
per destination in first-appearance order, without printing paths.
A blocked return may be intentional. Review the rule order before use.

Only exact category, save path and tracker filters on event payloads are supported.
A missing historical field stays unknown. Current labels never fill a
gap. A label update can include a tag-only change. These counts describe
proposals for the specified event stream. They do not predict whether
a workflow would trigger or succeed. No action is executed and the
report omits torrent identities, destinations and tracker addresses.

**Seeds** prints local hashes. Keep its output private. The ranking favors
unfinished local ratio targets, fewer connected seeds and more connected
peers. Independently confirm tracker requirements. The command never
pauses, removes, or changes a torrent.

## Watch a folder

```sh
tng_ops watch /inbox --ledger /private/jobs.db --destination /data/tv --category TV --marker /data/.tv-volume
```

The preview reports candidates. Add `--apply` to import them paused. Add
`--start` as well for immediate transfer. A local marker can gate the job
on the expected mount being present. It cannot police other clients or
in-flight transfers. Incoming files must be regular .torrent files, at most
16 MiB and unchanged for at least 30 seconds by default. Use atomic renames
when publishing to the inbox. The ledger deduplicates exact file contents.
Invalid or duplicate submissions stay in place and enter the review list.
After resolving their cause, add `--retry` to retry those submissions.

## Apply existing feed rules

Install `defusedxml==0.7.1` for this command. Write the feed URL to a private
text file. Configure matching rules and destinations in the WebUI.

```sh
tng_ops feed /private/feed-url --ledger /private/jobs.db
```

The default preview calls the test endpoint. Add `--apply` to submit matching
magnet entries through the server's rules. The daemon determines whether each
entry starts. HTTPS feeds and local loopback HTTP feeds support RSS and Atom
items with magnet links. The fetch is capped at 4 MiB. The ledger remembers
successes by exact topic. It never sends server credentials to a feed.

## Set quiet hours

Save this example as a TOML file. Days are ISO weekdays, Monday through
Sunday. An overnight window belongs to the day it starts. The last matching
window wins. A playback marker takes precedence over time windows.

```toml
[[window]]
name = "Evenings"
days = [1, 2, 3, 4, 5]
start = "18:00"
end = "01:00"
download_kib = 8192
upload_kib = 1024

[playback]
name = "Playing media"
flag = "/run/user/1000/playing"
download_kib = 2048
upload_kib = 256
```

```sh
tng_ops schedule /private/schedule.toml --ledger /private/jobs.db
```

Preview first, then schedule the same command with `--apply` every minute
in the intended local timezone. Use one scheduler per server. The ledger
records the previous limits and restores them on the first run outside the
window. The limits persist if the timer stops. Run once with an empty TOML
file and the same ledger to restore before disabling the timer. If someone
changes limits manually the tool leaves them alone. To adopt those changes
as a new baseline, use a new ledger after confirming the values.

Zero follows server defaults. Playback affects transfer rates. Verification,
disk scheduling and storage moves remain under the engine's own controls.

## Choose a server and check what an integration can see

Use `scripts/tng_targets.py` for multiple native servers. Keep a private TOML
file on the machine running the command. Relative token paths resolve against
that file. The storage and compatibility checks require a full API token.
Desktop can edit its own `targets.toml` in Settings → Saved servers.
Use private regular token files up to 16 KiB (mode 600 on Unix). To read
an existing system credential, replace the `token_file` line with
`vault = true`. On Linux, install `secret-tool` and provision Secret Service
attributes `application=TorrentNG` and `server=<exact URL>`. On macOS use
a Keychain generic password with service `TorrentNG` and account equal
to the exact URL. Unlock the vault before starting an unattended job.
Lookup failure stops that target.

On Windows, choose **Look up token in system vault**, enter the URL and
select **Copy credential address**. Open Credential Manager → Windows
Credentials → Add a generic credential. Paste the copied address, enter
`TorrentNG` as the username and paste the API token as the password.
The CLI uses the same address, `TorrentNG:` followed by the lowercase
SHA-256 hex digest of the exact UTF-8 URL. Changing a path, letter case
or trailing slash selects a different credential. To rotate a token,
edit the saved credential and reconnect. Inbox tokens still use a
separate file. No administrator token substitutes for a missing inbox key.

To test with synthetic data in a disposable Linux session install
`gnome-keyring`, `dbus-run-session` and `libsecret-tools` and run
`sh scripts/qualify_linux_vault.sh` at the source root. Windows Smoke runs
`python scripts/qualify_profile_vault.py` with a session-only credential.
For a Mac, use `python3 scripts/qualify_profile_vault.py` from a disposable
test account with an unlocked Keychain. This creates and removes a single
randomly named test entry. On each platform the test checks that another
URL differing only in path case fails.

The optional inbox token confines the actual submission to its assigned
destination. Keep the full token out of any untrusted automation environment.

```toml
[target.home]
url = "http://127.0.0.1:8080"
token_file = "home.token"
destination = "/home/me/Downloads"

[target.nas]
url = "https://nas.example.org"
token_file = "nas.token"
inbox_file = "nas-inbox.token"
destination = "/data/inbox"
reserve_bytes = 10737418240
```

```sh
python3 scripts/tng_targets.py /private/targets.toml list
python3 scripts/tng_targets.py /private/targets.toml compare nas
python3 scripts/tng_targets.py /private/targets.toml send nas sample.torrent
python3 scripts/tng_targets.py /private/targets.toml send nas sample.torrent --apply
```

`list` reports count, destination and available space per machine. `compare`
reads every page of the native and qBittorrent-compatible lists. It checks
identities, categories, tags and save paths and returns only counts and
status. On a discrepancy or concurrent change it exits nonzero. Repeat
on a quiet library. The compatibility pages have no common revision.
External path mappings and a media manager's own import behavior need
separate tests.

Only `send` needs the optional Python libtorrent bindings described in
[Library tools](LIBRARY_TOOLS.md). It parses the local file offline, checks
the exact configured storage root, requires space for the full payload and
reserve, and checks for an existing hash. Preview does not upload the file.
A submission with `--apply` stays paused. It checks the returned identity,
state and path and never switches destinations. If the result is
`unconfirmed_check_target`, inspect that server before retrying. No file
space is reserved on the server by this preflight.

### Check an existing media manager

Use **Tools → Check Sonarr or Radarr** with the server profile, manager base
URL, a file containing its API key and the exact name of its download client.
If the manager addresses TorrentNG by another host name, enter that name
as the optional alias. An alias declares the expected name. The check still
contacts only the two configured servers. Use HTTPS outside loopback.

```sh
python3 scripts/tng_targets.py /private/targets.toml manager nas https://manager.example.org/sonarr /private/sonarr.key TorrentNG --alias torrentng
```

The check uses read-only requests. It compares address, TLS, port and URL
base, verifies the category against TorrentNG, checks space and read-only
status, maps the download folder for that host and checks whether the manager
can list it. Overlapping mappings and library roots require review.
It omits file names, paths and credentials from the result. Seeing a directory
does not prove that an import will succeed. Test with a small download.

## Give one file temporary priority

`scripts/tng_finish.py` sets a timer on the daemon. Choose
the native torrent hash and original `file_index` from the files API. Its
index can differ from the displayed row when a torrent contains padding.
Preview first, then repeat with `--apply` to raise the priority from normal
to high. The default duration is 30 minutes.

```sh
python3 scripts/tng_finish.py "$HASH" 3 --token-file /private/tng.token --ledger /private/priority.db --minutes 20
python3 scripts/tng_finish.py "$HASH" 3 --token-file /private/tng.token --ledger /private/priority.db --minutes 20 --apply
```

The command operates on an active download and leaves skipped, paused and
already high-priority files alone. It leaves the rest of the queue and
sequential mode unchanged. The daemon stores the priority and deadline in
one transaction. It checks for expiry, inactivity and completion about every
five seconds and at startup. An explicit priority edit cancels the timer,
including another High. Disconnecting the client does not cancel the boost.

Add `--watch` with `--apply` to follow progress. Every five seconds it reads the selected file's
verified bytes. After at least three consecutive intervals of positive
progress with connected sources it reports a range based on the observed rates. Unknown, stalled,
widely varying or stale observations suppress the estimate. This is a
recent trend. It cannot predict whether a peer will stay connected.

Older daemons require explicit `--foreground`. Only in that mode the helper
restores priority on completion, expiry, pause or normal interruption.
Avoid competing edits during a foreground run. A service outage, force kill or power loss can
leave high priority set. Inspect the same server and use the same URL,
hash, index and ledger to reconcile the interrupted job.

```sh
python3 scripts/tng_finish.py "$HASH" 3 --token-file /private/tng.token --ledger /private/priority.db --restore
```

## Check commitments before stopping or removing a torrent

A preflight checks one native torrent against your policy. It uses the
server's current category, tags, exact tracker hostnames and completion
time. Supply credit from a tracker report separately because a local
transfer ratio and elapsed wall time cannot establish tracker credit.

```toml
[[rule]]
name = "archive"
tracker = "tracker.example.org"
category = "Archive"
minimum_ratio = 1.2
minimum_seed_hours = 72
grace_hours = 6
credit_max_age_hours = 24
exempt_tag = "manual-release"
allow_public_comparison = false

[credit."0123456789abcdef0123456789abcdef01234567".archive]
observed_at = 1797200000
ratio = 1.5
seed_hours = 84
```

```sh
tng_ops commitments /private/commitments.toml 0123456789abcdef0123456789abcdef01234567 remove
```

Use `stop`, `remove`, or `compare`. Replace the sample hash and the
observation time in Unix seconds. A filter uses `tracker`, `category`,
`tag`, or a combination. All specified filters must match. All matching
rules apply. Each credit record is specific to one torrent and rule.
The exemption tag bypasses local stop and removal checks for its own rule.
Comparison always requires explicit permission on every matching rule.
No matching rule, missing credit or stale observations result in review.
The command exits successfully only for a clear result. It never contacts a
tracker, sends a public search, stops a torrent or deletes files. Run it as
a precondition in your automation. Other clients and the daemon do not
enforce this local policy file.

## Interrupted imports and concurrent runs

Watch and feed jobs reserve a receipt in their SQLite ledger before submitting
an item. A second worker using the same server and ledger cannot claim that
item at the same time. If the process stops or loses a reply, the next run
lists an unconfirmed receipt instead of submitting the item again.

Check the server's library and recent jobs first. For an item already present,
use the receipt key printed in the report to record acceptance. If you have
confirmed that nothing was added and the old job has stopped, use the retry
decision and explicitly pass `--retry` on the next matching job. The receipt
command only updates the ledger. These examples show separate cases.

```sh
tng_ops receipt watch "$accepted_key" accepted --ledger /private/jobs.db
tng_ops receipt feed "$missing_key" retry --ledger /private/jobs.db
tng_ops feed /private/feed-url --ledger /private/jobs.db --retry --apply
```

Keep the same ledger when rotating the feed URL or API token. An item with
the same exact topics remains deduplicated. Invalid feed entries without a
title or magnet are counted separately. A feed result can still require
review if some of its matching rules failed.

## Time zones and network conditions

Put `timezone = "America/Regina"` before the first table in the schedule
to follow that zone even when the host travels. Without it the host's
local time applies. The preview displays local time and the next weekly
window change, including the offset. It checks elapsed minutes across
daylight saving transitions. A change to an external flag can take effect
earlier than the next window boundary.

The optional tables below work like the playback flag. A host power or
network hook must maintain each regular file. A metered connection takes
precedence over battery power, then playback, then the weekly windows.

```toml
[battery]
name = "On battery"
flag = "/run/user/1000/on-battery"
download_kib = 1024
upload_kib = 128

[metered]
name = "Mobile connection"
flag = "/run/user/1000/metered"
download_kib = 256
upload_kib = 32
```

When targeting the local desktop engine, `--desktop-config` can replace
`--token-file` in the operator, media publication and temporary priority
tools. Pass the generated `engine-config.toml`. This mode uses only the
numeric loopback listener from that file and keys history to the session
directory, even if the port changes after a restart.

## Rehearse a qBittorrent import

Use the Python `qbittorrent-api` client with a disposable daemon to check an
automation workflow. From the source tree, in a Python virtual environment,
run the following commands.

```sh
python3 -m pip install qbittorrent-api==2026.11.0
cargo build --locked -p torrentngd
TORRENTNGD_BIN="$PWD/target/debug/torrentngd" python3 -m unittest discover -s scripts -p 'test_tng_qbit_client.py' -v
```

The [test](../scripts/test_tng_qbit_client.py) creates two temporary sessions,
one local tracker, fresh credentials and generated files. The client logs in,
creates an import category, adds a private torrent stopped with a tag, finds
it through a filtered list, starts it and waits for every byte. It checks
the tracker, piece hashes and states, per-torrent limits, sync result and
exported torrent file. A simulated importer checks the reported content path and file progress, copies the file
into a separate directory and compares its contents. Removing the torrent
with `delete_files=False` must preserve both the download and imported copy.
A fresh query must exclude the removed entry, and a pinned request for
the previous snapshot must still find it. The test cleans up only its own
temporary directory.

For a real integration, set the qBittorrent host and port to the daemon,
use a dedicated full API token as its password, and match the category and
download path on both sides. Give both applications the same mount path
where possible. If the paths differ, map the path returned by TorrentNG to
the importer's actual mount. Before enabling cleanup, add a small test file
and confirm the importer can read the reported path and open its copy.
This rehearsal uses an actual API library. Test the target media manager
separately, including remote paths and its handling of seeding limits.

### Test Sonarr and Radarr imports locally

On a disposable Linux x86-64 host install FFmpeg with libx264 and AAC,
curl, tar and Python 3.12. The reproducible test downloads the two pinned
release archives, checks both SHA-256 digests and removes its working files
at exit. To reuse archives, set `TNG_MANAGER_ARCHIVES` to an absolute
directory containing `Sonarr.tar.gz` and `Radarr.tar.gz`. The same checks
apply. The optional `media_managers` input runs this test in the manual
CI workflow on main when the requested operation is `ci`.

```bash
cargo build --locked -p torrentngd
envdir="$(mktemp -d)"
python3.12 -m venv "$envdir"
source "$envdir/bin/activate"
python3 -m pip install --require-hashes --only-binary=:all: -r scripts/requirements-media-managers.txt
TORRENTNGD_BIN="$PWD/target/debug/torrentngd" bash scripts/qualify_media_managers.sh
```

To exercise other versions, point these variables at the executable files
from extracted packages on a test host with Python 3.11+, requests,
qbittorrent-api and FFmpeg. Omit a manager to skip it.

```bash
cargo build --locked -p torrentngd
export TORRENTNGD_BIN="$PWD/target/debug/torrentngd"
export SONARR_BIN=/opt/Sonarr/Sonarr RADARR_BIN=/opt/Radarr/Radarr
python3 scripts/test_tng_media_managers.py -v
```

Each test creates its own empty manager profile with a random key and a
loopback listener. It adds one fictional title directly to the stopped
catalogue so no external metadata service is needed. Changes to the catalogue
schema can require a fixture update. The manager tests and saves its own
qBittorrent connection. The independent Python client submits a private paused
torrent with a generated video, then starts it once the manager sees the
correct title and hash. Two local daemons perform the transfer. The manager
must automatically import through a path mapping, rename the file, and record
the matching history event. The test compares the imported and original bytes
again after removing the torrent while keeping data.

This passed with Sonarr 4.0.20.3014 and Radarr 7.0.3.10918 on Linux.
It exercises completed download handling. Indexer search, remote NAS path
semantics and manager-initiated data deletion require separate tests.

## Run schedules in torrentngd

Set `TORRENTNG_AUTOMATION_FILE` to an absolute path to a private JSON file and
restart the daemon. No browser, Python process, external timer or API token
file is involved. Example for an existing saved workflow named `sort` and
existing RSS rules in the WebUI.

```json
{
  "jobs": [
    {"id":"inbox","every_seconds":30,"task":{"kind":"watch","directory":"/data/inbox","save_path":"/data/downloads","category":"incoming","start":false}},
    {"id":"news","every_seconds":900,"task":{"kind":"feed","url":"https://example.org/releases.xml"}},
    {"id":"organize","every_seconds":600,"task":{"kind":"workflow","rule":"sort"}}
  ],
  "quiet": {
    "timezone":"America/Regina","days":[1,2,3,4,5],
    "start":"18:00","end":"23:00","download_kib":4096,"upload_kib":512
  }
}
```

Jobs run in order on a separate worker. Use unique alphanumeric IDs with
optional underscores or hyphens. Intervals range from 5 seconds to 7 days.
The daemon remembers the last attempt across restarts and runs once when
overdue. Limit this file to 32 jobs. Inspect existing rules first. A workflow
can move files. Schedule rules with narrow filters that exclude their own
outputs. A feed applies matching RSS rules including their start settings.
Use HTTPS for feeds. Redirects are refused and the daemon egress policy
applies. RSS and Atom must be UTF-8, under 4 MiB and provide magnet links.
The first 512 entries are considered. A watch directory must have at most
4,096 entries. Regular .torrent files up to 16 MiB must have stable size and
mtime for two successive scans. Move completed files into the folder
atomically. Watch and feed jobs each attempt at most 32 new inputs per scan.

Weekdays run from Monday (1) to Sunday (7). Overnight windows belong to the
starting day. To require a local condition add a `when_present` array of
absolute marker paths to `quiet`. Changes take effect on the next worker
pass. Manual changes suppress restoration until the window ends. To disable
a schedule, run once with an empty JSON object while the old limits are
still visible so any outstanding override can be released before unsetting
the variable.

Run `torrentngd automation` against the same daemon configuration to see
status, Unix time and the last 100 receipt IDs. The ledger lives in
`automation.sqlite` in the session directory. An interrupted or rejected
submission stays unconfirmed. Check the actual library before releasing
one with `torrentngd automation retry RECEIPT`. The worker rejects
this during a submission. Completed watch and feed receipts
survive restart and torrent removal. Changing a job ID creates new receipts.

### Live changes and one-off limits

For a standalone daemon, set `TORRENTNG_AUTOMATION_RELOAD=1` alongside
`TORRENTNG_AUTOMATION_FILE` before startup to opt into live updates.
Keep the file and its directory private. Anyone who can change them can
change the work the daemon performs. Replace it atomically. The worker
reads the bounded file between passes and validates changes before use.
If the file disappears or cannot be validated, new jobs pause. The last
valid rate policy remains in effect, including its expiration. A valid
replacement resumes jobs with existing receipts. Work already submitted
can still finish. An invalid plan at startup prevents launch.

In Desktop, choose **Automation → Start a new timer when I save**.
Set a duration in minutes and a speed in KiB/s for at least one direction.
The deadline starts on save and survives restarts. Editing another rule
leaves that deadline unchanged. Remove the timer and save to cancel it.
A timer combines with weekly windows using the lowest positive limit in
each direction. When the last active window ends, the worker restores the
previous speed settings unless it detected a manual change. Check that
restoration took effect before disabling automation altogether.

For the same policy in a server plan, add a top-level `temporary` object
with `download_kib`, `upload_kib` and `expires_at` (UTC Unix seconds).
A zero rate leaves that direction unlimited by this timer. A deadline in
the past has no effect. Expiry is checked between worker passes.

### Weekly calendar and saved feeds

Open **Automation** while using a local engine. Add a time window, choose
weekdays, set a time zone such as `America/Regina` and enter upload and
download limits. Validate and save, then enable the local automation
schedule in Settings. Desktop enables live updates when it starts a local
engine with automation enabled. Later saves apply between worker runs.
Desktop writes a private `automation.json` next to its engine configuration.
The daemon checks the proposed file before Desktop replaces the old one.
The editor preserves existing jobs and the original `quiet` window.

Servers accept an optional `calendar` array of up to 32 windows with the
same fields as `quiet`. The lowest nonzero active limit wins independently
in each direction. On Linux only, a window may also require a discharging
battery with `"on_battery": true`, an interface in the up state with
`"interface_up": "eth0"` or an active ALSA playback stream with
`"audio_playing": true`. All conditions must hold. Missing signals leave
the window inactive. Audio activity can include unrelated applications.
Use marker files for playback on another device.

The optional feed fields `"save_results": true` and `"inbox_only": true`
enable local search without submitting any transfer. The Desktop feed editor
uses both. The server contacts the selected feed even in inbox-only mode.
Keep the schedule private because it contains source URLs. The local ledger
stores a title excerpt, info hash, job, timestamp and receipt key. Titles
can reveal interests. The inbox keeps up to 5,000 entries for 30 days.
The daemon checks expiry on opening the ledger, after a scan that saves
results and hourly while automation is running, including during a feed
outage. Opening the inbox after downtime also expires old results. An item
still in the feed can appear again. Expiry leaves submission receipts intact.

Desktop sends the search through a pipe. **Older results** continues the
same search without repeating rows when new entries arrive. Start a new
search to see the latest entries. Each page contains up to 200 matches.
The command line accepts the last row's optional `next_before` value after
the search term. To keep the term off the command line use `inbox-stdin`
with a pipe or redirected file. It reads up to 4,096 bytes of UTF-8.

```sh
torrentngd automation validate /private/automation.json
torrentngd automation inbox "search words"
torrentngd automation inbox-stdin < private-query.txt
torrentngd automation review
torrentngd automation actions RECEIPT
```

**Review jobs** shows recent uncertain submissions. Check the server first,
then release an item for the next scan. Release fails during submission.
Unattended category cycles, competing targets and moves to the current
location are checked before dispatch. The workflow run records the actor,
reason and correlation ID. Scheduled runs use the job receipt as the ID.
The action log retains the API's bounded samples and pending job IDs.
For a large action, compare the samples with the full totals in workflow
history. A queued job can still fail after acceptance.
