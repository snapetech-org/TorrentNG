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
the same disk. The NFS test passed twice on fresh volumes. A separate
Linux guest using the kernel SMB server and an SMB 3.1.1 client with
`cache=none` passed the same interruption and recovery sequence. Host
disk caches remained powered. This exercises client and
server restart together. The server-only tests below keep the client
running. Physical controller cache loss and SMB hardware remain unqualified.

### Keep the client running during the outage

For a server-only outage use a fresh session and add `--live` to the arm
command. The client repeatedly flushes a scratch file. Interrupt only the
disposable server after `TNG_POWER_READY`. Confirm the outage and restore the
server with its original storage. Once the export is available, signal
the test from a second terminal on the still-running client.

```sh
touch /var/tmp/tng-lab-1/restored
```

The marker must be in the new local session directory. A marker created
before the run is rejected. The controller must independently observe
server loss and return. The marker itself proves neither. The five-minute
window limits the write loop. A blocked system call on a hard mount can
take longer. Keep a record of any scratch I/O error. The tool requires
a fresh synchronized write and matching read, the original data, the
same live session and a piece recheck. It then restarts the daemon and
runs the standard recovery checks automatically. No second invocation
is needed for this mode.

On 15 December 2026 two independent client/server guest pairs passed these
checks with the server alone forcibly stopped and restarted from the same
ext4 disk. Both clients observed loss and restoration of server reachability
on an isolated network. NFSv4.2 used a hard mount with `actimeo=0`.
SMB 3.1.1 used `cache=none` and returned EAGAIN on the disposable scratch
handle. Both clients verified a new 4 KiB write, the original 4 MiB payload
and live and restarted sessions. These scratch-write tests kept the physical
disk controller powered.

### Interrupt a peer download

To test an active download, start a fresh session on the client with a
separate share. This mode creates a private loopback tracker and two daemon
processes on the client. The seed uses the local disk. Only the receiving
daemon puts data on the test share.

```sh
python3 scripts/qualify_power.py transfer /opt/torrentng/torrentngd /var/tmp/tng-download-1 /mnt/lab
```

The signal `TNG_POWER_READY` reports the verified bytes in a 4 MiB file.
Interrupt only the disposable file server while the file is incomplete.
Record the actual interruption time and confirm reachability is lost.
After restoring the same export, use a second client terminal to run
`touch /var/tmp/tng-download-1/restored`. This acknowledges the operator's
observation. The test has no power controls.

The receiver must finish without manual intervention. The test checks the
destination, compares every byte, requires one completed announce with zero
bytes left and restarts the client to check the database, SHA-256 digest
and verified pieces. If the initial download finished before power was
removed, discard the result and repeat with a fresh session. Keep a separate
record of controller power loss, write-cache policy and mount settings.

On 15 December 2026 two more isolated QEMU runs interrupted the file
server while the receiver downloaded from the local peer. At the ready
signal, the NFSv4.2 client had verified 224 KiB and the SMB 3.1.1 client
had verified 528 KiB. Each client observed its server disappear and
return with the same ext4 disk. With no manual recheck or restart, both
downloads finished at their original destinations with identical bytes
and one completion event each. Both then passed the daemon restart,
database, digest and piece checks. The NFS hard mount used `actimeo=0`
and SMB used `cache=none`. Each case ran once. The host and its physical
storage retained power.

## Commercial provider disconnect

Run [the tracker observer](../scripts/qualify_provider.py) on a separate
trusted lab host outside the tunnel. Use an empty, disposable daemon with
the [native protection](NATIVE_VPN.md) enabled. Disable other jobs. Use an
independent management network for the API. The test needs administrator
access on that disposable daemon. Keep its token in a private file.

Use a dedicated HTTPS listener with a valid certificate. The name must
resolve directly to the observer over one address family. Do not put a
proxy, CDN or source filter in front of it. Supply the expected public
VPN exit independently, repeating the flag for allowed reconnect addresses.
Replace the example addresses and names.

```sh
python3 scripts/qualify_provider.py --url https://lab-client.example \
  --token-file lab.token --test-folder /srv/empty-lab \
  --bind 0.0.0.0 --port 9443 --origin https://v4.observer.example:9443 \
  --cert chain.pem --key private.pem --exit-ip 192.0.2.2
```

Use a separate run for UDP. Choose a fresh, dedicated public test port.
The socket must be reachable from both the VPN and the ordinary network.
Do not use a public tracker or include credentials in the tracker URL.

```sh
python3 scripts/qualify_provider.py --url https://lab-client.example \
  --token-file lab.token --test-folder /srv/empty-lab \
  --bind 0.0.0.0 --port 49179 --origin udp://v4.observer.example:49179 \
  --exit-ip 192.0.2.2
```

The UDP listener checks a BEP 15 connection ID bound to the source address
and port and accepts matching test hashes only. A handshake alone cannot
pass the test. A TCP connection or UDP handshake during the outage or
from an unexpected address invalidates the run, even if the announce
never completes. Background traffic on these dedicated ports can therefore
invalidate a run. Confirm attribution with independent network observations.

Change the provider connection only at the prompts. The controller
creates private torrents with unique info hashes and no peers. It observes
the socket source, ignoring forwarded headers. A fresh announce is required
on each side of a 30-second outage. During the outage, an active client
must accept new work and reannounce requests without reaching the observer.
For services designed to stop on disconnect, add `--expect-stop`. In this
mode the direct API listener must refuse connections during the outage.
Confirm service shutdown independently. After reconnecting, restart the
guarded service if necessary before confirming. Unexpected sources fail
even during transitions. The controller removes its torrent records without
deleting data. Check for leftovers after an interrupted run.

Repeat both tests with an IPv6-only name, IPv6 bind address and IPv6 exit
if supported. Preserve separate physical-interface observations for DNS,
TCP, UDP, existing peer connections and the unsupported address family.
A quiet tracker alone cannot qualify these paths.

On 15 December 2026 the [Linux loopback checks](../scripts/test_qualify_provider.py)
detected both HTTP and UDP announces while an intentionally unguarded daemon
stayed online during a simulated outage. In separate UDP runs on IPv4 and
IPv6 the daemon stopped, its API refused connections and a fresh test hash
reached the observer after restart. All temporary entries were removed.
These checks used local addresses, with no commercial provider or public
TLS endpoint.
