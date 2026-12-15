# Check a server and automate routine work

The optional Python 3.11 CLI uses TorrentNG's native API. Run it once per
invocation. For recurring work use an OS timer and prevent overlapping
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

**Replay** counts retained events matching one kind over the requested
period. It displays the oldest event and whether it hit the 1,000-event
query cap. Counts can be incomplete. This is an event filter, not a
simulation of historical workflow side effects.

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
