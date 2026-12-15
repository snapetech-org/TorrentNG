# Try TorrentNG with a disposable transfer

Run these commands from the source tree with Python 3.10 or newer. Replace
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
