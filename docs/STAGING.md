# Incomplete downloads and playback

For a native daemon add the following keys to the existing storage section
in the daemon TOML. Create the staging root first. Use absolute paths.

```toml
[storage]
download_dir = "/srv/downloads"
incomplete_dir = "/srv/incomplete"
playback_marker = "/run/torrentng/playing"
playback_audio = false
```

All three optional settings are off by default. A separate incomplete
root becomes an authorized storage root. Use a private directory dedicated
to TorrentNG. If the root is on a NAS, include the mount in the service's
[required resources](GUARDED_SERVICE.md). A directory check alone cannot
detect an unmounted share with an underlying empty mount point.

New torrents and magnets under the download directory use a separate
directory per info hash. The relative destination survives restarts. The
API reports the current physical save directory. Existing named payloads
added by metainfo remain at their final location for rechecking. Explicit
alternate roots retain their normal placement. Existing transfers keep
their current paths. Avoid changing either configured root until all staged
transfers have moved. A changed root cannot silently reroute a staged transfer.

Once the selected data is complete and finalization has finished, the daemon
requests a normal supervised move. It reserves the transfer, checks the
destination and follows the existing storage journal and recovery procedure.
Conflicts keep the staged copy. Check the storage jobs and remove the conflict
or select a different destination. Failed admission is retried after a minute.
The supervisor admits at most one new completion move per five-second tick.

Create the optional regular marker while playing media and remove it on stop.
On Linux, setting playback_audio to true also watches ALSA playback. The
daemon checks once a second. Inspect backend.playback_active in /api/v1/engine.
Playback delays automatic completion moves for up to 30 minutes of continuous
activity. After that the daemon may admit one move per minute. When playback
stops it resumes normal admission. Rechecks and copies yield before taking
device permits. They wait 12 ms when the device queue is busy or full and
2 ms every eighth admission when there is spare capacity. Foreground
work gets 24 of 32 weighted slots under full contention, up from 16.
All six classes retain service and urgent requests keep priority. This policy
does not change configured network limits. A persistent marker or marker
access error keeps playback priority active. The deferral clock resets on
restart. A collision or a missing destination still blocks a move.

In Desktop, open **Settings** with **This computer** selected. Set
**Incomplete folder** to an existing absolute path. Use **Playback marker
file** for an external media player's start and stop hooks, or enable the
ALSA option on Linux. Apply the changes and restart the local engine.
Finish staged transfers before clearing or changing either folder.
