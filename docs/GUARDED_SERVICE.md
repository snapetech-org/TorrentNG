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
paths. With VPN protection the daemon requires `daemon.api_bind` to match
`127.0.0.1` and the configured API port, here `127.0.0.1:8080`. Configure at
least one private random token under `auth.api_tokens` or `auth.api_tokens_file`.
Generate each token with `openssl rand -hex 32`. The daemon rejects tokens
shorter than 16 bytes. Keep the configuration and secret files readable
only by root and the service group. Use an authenticated client inside the
namespace or enable the optional host connection below.

```sh
sudo /usr/bin/python3 -I /usr/local/lib/torrentng/tng_guard.py \
  --user torrentng --daemon /usr/local/bin/torrentngd \
  --config /etc/torrentng/daemon.toml --policy /etc/torrentng/guard.json
```

[Example systemd unit](../packaging/linux/torrentng-guard.service). Install
the script at the path shown. The supervisor passes only the daemon paths,
HOME, PATH and optional `TORRENTNG_AUTOMATION_FILE`, `TORRENTNG_SCOPED_TOKENS_FILE`
and `TNG_STATIC_DIR` settings. Stop and restart the supervisor to change policy.

## Connect from Desktop on the same host

The service namespace has its own loopback. The optional
[socket](../packaging/linux/torrentng-api.socket) listens on the host
at `127.0.0.1:8080`. The [relay](../packaging/linux/torrentng-api.service)
connects to the same address inside the VPN namespace. Every client still
needs credentials. Local clients share the same source IP for rate limits.

Use this only with the VPN policy. Confirm that `NetworkNamespacePath` names
your namespace and the proxy destination matches `api_port`. Check the local
path to `systemd-socket-proxyd`. If host port 8080 is occupied, change only
`ListenStream` and the address you use in Desktop. With the supervisor
installed, configured and running, install the optional units from the checkout.

```sh
sudo install -m 0644 packaging/linux/torrentng-api.socket packaging/linux/torrentng-api.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now torrentng-api.socket
```

In Desktop choose the remote server option and enter `http://127.0.0.1:8080`
and your token. Open the same URL for the WebUI if the daemon has its
static assets. If the VPN manager replaces the entire network namespace,
restart `torrentng-api.service` to drop any old connections. To remove this
access, disable the socket with `systemctl disable --now torrentng-api.socket`
and stop `torrentng-api.service`.

## Failure behaviour

* The launcher rejects the host namespace, extra links, inactive devices and
  off-tunnel DNS routes. A TUN device must be point-to-point and have
  carrier. The supervisor stops the daemon when a persistent TUN loses
  its userspace queue. A TAP adapter does not qualify. Before daemon startup it atomically replaces its own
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
account. The test also needs nsenter and wireguard-tools. To exercise
the relay, supply `--proxy /usr/lib/systemd/systemd-socket-proxyd`. The
test passes an already-open, loopback-only listening socket to an
unprivileged proxy and checks both valid and invalid credentials.

```sh
sudo python3 scripts/qualify_guard.py --daemon /usr/local/bin/torrentngd --user torrentng
```

Append `--tun` to exercise two real Linux TUN interfaces and a local
userspace relay instead of WireGuard. This path needs the tun module,
`/dev/net/tun` and iproute2 with tuntap support. It checks normal traffic,
alternate routes, interface loss and recovery, then closes the queues
while the persistent device is still up. The daemon must stop. This
disposable relay only exercises packet flow within the isolated guest.
It provides no encryption or external VPN connection.

Use `--storage /mnt/disposable-share` to repeat the checks on an existing
test mount. The script creates a temporary subdirectory. The service account
must be able to write there. It bind-mounts that subdirectory privately, checks
a 16 KiB torrent and detaches the bind mount. It tests an incorrect volume
and a read-only view, restores the original and checks the daemon's saved
progress. A one-byte change to the test file must fail verification. The final
recheck must accept the repaired file.

These checks passed on Linux 6.12 with NFSv4.2 and SMB 3.1.1. The client and
server ran in the same guest for each test. A second NFS run interrupted
the guest's loopback NFS transport while the hard mount remained present.
The firewall counted 27 dropped packets. The daemon stopped, stayed down
for the observation period, then returned with a new process and verified
the payload after connectivity was restored.

To coordinate a storage interruption in a disposable lab, add
`--outage-signals /absolute/empty-local-folder` alongside `--storage`.
The test creates `ready` after validating recovery from remount. The lab
controller takes its test server offline and creates `offline`. The test
allows 75 seconds for shutdown and checks four seconds without a new
daemon. It creates `restore` when the controller should restore service.
Once connectivity returns, the controller creates `online`. Provide an
independent recovery timeout on the lab controller so an interrupted
test cannot leave storage offline. Keep this coordination directory off
the test volume.

This mode is specific to Linux. The standalone `TORRENTNG_REQUIREMENTS_FILE`
check only monitors prerequisites. It does not install kernel rules or pin
mounts. Desktop users can connect to a protected server. Ordinary local
desktop sessions do not inherit this policy.

The Linux test guest ran a real daemon with a local WireGuard pair and
a kernel NFSv4.2 export. Checks covered loopback API access, service UID,
DNS lookup through the daemon's resolver and network namespaces, IPv6
delivery, rejected UDP fallback on both address families, tunnel teardown
and recovery, mount detachment, wrong-volume refusal, read-only refusal
and restart with the correct writable NFS mount. Follow-up runs exercised
WireGuard with SMB and TUN with NFS. Physical NAS power loss, prolonged
outages on separate machines and commercial VPN providers remain untested.
