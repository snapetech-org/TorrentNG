# Try TorrentNG with a disposable transfer

In the desktop app, choose **Try a practice download** during setup or open
**Tools → Try a download**. The packaged launcher needs Python 3.11 or newer.
The progress log shows the two clients exercising a partial download and
restart. Ordinary downloads run without Python.

You can also run these commands from the source tree with Python 3.10 or newer. Replace
the last path with the unpacked daemon you intend to run. No account, sample
torrent, installed configuration or third-party Python library is needed.

```sh
python3 scripts/practice_download.py ./target/release/torrentngd
python3 scripts/practice_download.py ./target/release/torrentngd --magnet --delay 0
python3 scripts/practice_download.py ./target/release/torrentngd --restart-partial
```

The exercise runs two temporary libraries, their own credentials, and a
tracker on this machine. Both clients use the usual peer listeners on
temporary ports. API access and the tracker use loopback. Discovery through
DHT is disabled. The exercise never contacts a public tracker.

1. Verify the seed from 48 KiB of generated data.
2. Leave the new torrent paused until the file list is available. Select
   just the first 32 KiB. The second file should stay absent.
3. Select the remaining 16 KiB. The receiving client must announce one
   completion, with zero missing bytes. An existing seed must never announce
   a fresh completion.
4. Restart the receiving daemon and check both files against the originals.
5. Register the same paths under a different hash. Confirm that deletion is
   refused and both files survive.

A successful run prints five steps and exits with status zero. A failure names
the step and exits nonzero. For immediate selection changes add `--delay 0`.
The extra `--restart-partial` run restarts after step 2, checks that the
selection survived, and exercises an idle seed that must return to downloading
when the selection grows. It can also be combined with `--magnet`.
The test cleans up its own sessions on exit. The host's disk performance,
public connectivity and tracker acceptance require separate checks.

## Repeat in the WebUI

Open **Add**, select one file or paste one magnet or HTTP torrent link, and
choose **Choose files**. This creates a paused library entry. A magnet
contacts peers to retrieve metadata. Close the dialog to leave the entry
paused. Select or skip the filtered matches, then start or save the selection.
Pieces that cross a file boundary can include bytes from a skipped file.
After a daemon restart an unfinished metadata lookup stays paused. To start
over without downloading, remove that paused entry while keeping its data,
then open the link again.

## Independent client check

The developer test pairs a fresh TorrentNG daemon with an independent
libtorrent session on IPv4 loopback. Set up the libtorrent Python bindings
(tested with 2.1.3), then run this from the source tree.

```sh
cargo build --locked -p torrentngd
TORRENTNGD_BIN="$PWD/target/debug/torrentngd" python3 -m unittest discover -s scripts -p 'test_tng_interop.py' -v
```

Check that four cases run with no skips. Each transport gets a fresh
download in each direction. The receiver must finish and match all 262,161
bytes, including a short final piece. The independent client disables the
other transport. Incoming cases also check the daemon's handshake counters.

The TCP cases use private metadata. A loopback tracker supplies the incoming
allowlist. TorrentNG uses TCP for outgoing private torrents, so the µTP cases
use unlisted public metadata with discovery and public trackers disabled.
Incoming µTP is enabled just for those tests. Results cover these local
connections only. They do not establish external reachability, support for
every client, or performance on a congested link.
