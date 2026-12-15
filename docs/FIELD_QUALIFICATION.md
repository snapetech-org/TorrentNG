# Qualification on isolated test systems

## Loss of storage power

Use an isolated Linux client and a disposable share on a lab NAS. Keep the
client session on a separate, local disk. Use a new session path for each
run. Confirm the mount and its identity before each phase. Use an ordinary
account with write access and a clean environment with no automation or
additional daemon overrides. The command creates a private test torrent
with no public trackers, a durable 4 MiB file, and a scratch writer. It
starts a separate daemon with a loopback API. Keep the session private.

```sh
findmnt --mountpoint /mnt/lab
python3 scripts/qualify_power.py arm /opt/torrentng/torrentngd /var/tmp/tng-lab-1 /mnt/lab
```

Wait for `TNG_POWER_READY`. The data file and the local checkpoint have
been flushed. For an authorized power test, interrupt only the disposable
lab system using its independent test controller during the five-minute
write window. The test program has no power controls. With a NAS-only
interruption a hard-mounted client can remain blocked until service returns.
Restore the share, let the first process exit and confirm there are no
remaining writers for the session. Use the identical mount path.

```sh
findmnt --mountpoint /mnt/lab
python3 scripts/qualify_power.py recover /opt/torrentng/torrentngd /var/tmp/tng-lab-1 /mnt/lab
```

Recovery requires the original file digest, an intact local database, one
torrent at the expected path and a recheck reporting every byte verified.
The scratch file may be lost. Preserve failure evidence before any repair.
The script keeps the test directories. The checkpoint identifies the
random share directory for cleanup. Record the exact commit, mount options,
server firmware, RAID and cache settings, power boundary and interruption
duration. Repeat the test separately for each protocol and controller.

On 15 December 2026 a QEMU guest with a local Linux NFSv4.2 server, hard
mount and ext4 virtio disk passed the interruption and recovery sequence.
The guest was forcibly stopped during scratch writes and booted again with
the same disk. Host disk caches remained powered. This exercises client and
server restart together. It leaves physical controller cache loss, a
separate NAS outage during a peer download and SMB hardware unqualified.
