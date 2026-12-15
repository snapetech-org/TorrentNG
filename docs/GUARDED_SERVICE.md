# A VPN-only Linux service with storage recovery

Use [the supervisor](../scripts/tng_guard.py) for a dedicated Linux server.
The Python 3.11+ supervisor needs root for namespace and packet-filter setup.
The engine and file probes run under a dedicated non-root UID and primary
group with no supplementary groups. Install iproute2, util-linux and nftables.
Keep the executable, launcher, policy and credentials under administrator
control. Give the service account a local, private session directory and
write access to each download volume. Disable competing launchers for this
session.

## Configure the service

Create a dedicated network namespace in your VPN manager with only loopback
and an active WireGuard or TUN device. Route DNS and all desired address
families over that device. A WireGuard interface can be created in the
host namespace and moved into the dedicated namespace so its encrypted
transport stays on the host. See [WireGuard namespace setup](https://www.wireguard.com/netns/).
The VPN manager owns peer credentials, endpoints, routes and reconnection.
Choose an actual provider DNS address for the tunnel.

Create a random, persistent ID once on the mounted share. Verify the mount
before writing the marker. Never auto-create one in the uncovered directory.
The marker's **immediate parent** must be a mount point. Configure each
download path, including extra category paths and staging, on a protected
volume. Keep state and the SQLite database on local storage.

Example `/etc/torrentng/guard.json` with both features enabled

```json
{
  "vpn": {"namespace":"tng","interface":"wg0","dns":["10.9.0.2"],"api_port":8080},
  "volumes": [{"marker":"/mnt/library/.torrentng-volume","expected":"replace-with-unique-volume-id"}]
}
```

Omit either field to use the other feature independently. Supply absolute
paths. Set the matching API bind in the daemon TOML to 127.0.0.1:8080. Use
an authenticated client inside the namespace or a separately secured local
relay. The host's loopback is a different interface.

```sh
sudo /usr/bin/python3 -I /usr/local/lib/torrentng/tng_guard.py \
  --user torrentng --daemon /usr/local/bin/torrentngd \
  --config /etc/torrentng/daemon.toml --policy /etc/torrentng/guard.json
```

[Example systemd unit](../packaging/linux/torrentng-guard.service). Install
the script at the path shown. The supervisor passes only the daemon paths,
HOME, PATH and optional `TORRENTNG_AUTOMATION_FILE`, `TORRENTNG_SCOPED_TOKENS_FILE`
and `TNG_STATIC_DIR` settings. Stop and restart the supervisor to change policy.

## Failure behaviour

* The launcher rejects the host namespace, extra links, inactive devices and
  off-tunnel DNS routes. Before daemon startup it atomically replaces its own
  `inet torrentng_guard` table in the dedicated namespace. Both IP families
  default to drop. Outgoing traffic needs the validated interface index or a
  loopback TCP connection to the configured API. There is no fallback route
  exception for existing connections. Resolver configuration and mount views
  are private. The table remains when the daemon exits. Reserve the namespace
  for this service and keep other firewall managers out of it.
* The supervisor checks host mount IDs, device and marker identities, read-only
  state and periodic write and fsync probes. Two stable checks precede launch.
  Each launch gets a private copy of the mount tree. A host unmount cannot
  expose the underlying local directory to that daemon. Loss stops the whole
  instance. Separate accounts, sessions and ports allow independent recovery
  per pool. The host mount manager must restore the original share.
* The probe deadline is 12 seconds and the normal interval is 5 seconds.
  Kernel I/O may remain uninterruptible. A replacement never starts while
  the previous process still owns its session. A copied marker cannot
  authenticate a malicious storage server. A privileged administrator can
  change kernel policy. An interface that stays up during a provider outage
  can stall transfers until the provider recovers.

## Reproduce the checks

On a disposable Linux VM with WireGuard support, run the following from
the checkout. The test creates private mount and network namespaces, a
pair of local WireGuard endpoints and temporary files. Use a dedicated
unprivileged account and a daemon named torrentngd. Optional `--storage`
points to a test mount where a temporary directory can be created for that
account. The test also needs nsenter and wireguard-tools.

```sh
sudo python3 scripts/qualify_guard.py --daemon /usr/local/bin/torrentngd --user torrentng
```

Use `--storage /mnt/disposable-share` to repeat the checks on an existing
test mount. The script creates a temporary subdirectory. The service account
must be able to write there. It bind-mounts that subdirectory privately, checks
a 16 KiB torrent and detaches the bind mount. It tests an incorrect volume
and a read-only view, restores the original and checks the daemon's saved
progress. A one-byte change to the test file must fail verification. The final
recheck must accept the repaired file.

These checks passed on Linux 6.12 with NFSv4.2 and SMB 3.1.1. The client and
server ran in the same guest for each test. The mount transitions exercise
local recovery. A physical NAS reboot, a stalled remote server and an
interrupted cross-volume move still need separate tests.

This mode is specific to Linux. The standalone `TORRENTNG_REQUIREMENTS_FILE`
check only monitors prerequisites. It does not install kernel rules or pin
mounts. Desktop users can connect to a protected server. Ordinary local
desktop sessions do not inherit this policy.

The Linux test guest ran a real daemon with a local WireGuard pair and
a kernel NFSv4.2 export. Checks covered loopback API access, service UID,
DNS lookup through the daemon's resolver and network namespaces, IPv6
delivery, rejected UDP fallback on both address families, tunnel teardown
and recovery, mount detachment, wrong-volume refusal, read-only refusal
and restart with the correct writable NFS mount. This is a virtual
single-host test. A physical NAS outage, sustained unreachable storage,
SMB and a commercial VPN provider were outside that run.
