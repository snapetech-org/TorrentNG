# Native VPN enforcement for torrentngd

These controls are opt-in. Use a disposable host to qualify routing and
disconnect behavior with the actual provider before relying on them. The
scope is the daemon. Separate Bridge processes, browsers, Desktop network
requests, external scripts and other applications have separate network
policies. Keep the HTTP API on loopback and configure API tokens.

Add both keys to the existing network section. Use the actual VPN adapter
alias on Windows or the active utun device on macOS. The resolver must
support HTTPS DNS JSON for A and AAAA queries and present a certificate
valid for the literal IP address. Select a service reachable over the VPN.
The example uses a documentation address that must be replaced.

```toml
[network]
vpn_interface = "My VPN"
vpn_dns_https = "https://192.0.2.1/dns-query"
```

Guarded DNS uses daemon sockets for tracker, webseed, feed and DHT
resolution. A missing answer, failed TLS check, redirect or unavailable
resolver cannot switch the lookup to a system resolver. The same URL
setting can be used on Linux independently of interface selection.
For Linux firewall enforcement use the [guarded service](GUARDED_SERVICE.md).

## Windows

Stop the client. Use the installed executable from its permanent location
in an elevated terminal. Choose the VPN adapter by its exact alias, confirm
it in the OS and run the following commands.

```powershell
Get-NetAdapter -IncludeHidden
.\torrentngd.exe vpn install "My VPN"
.\torrentngd.exe vpn verify "My VPN"
```

The installer resolves the kernel application ID and the adapter LUID,
then installs a dedicated persistent Windows Filtering Platform sublayer
and four block filters in a transaction. The filters cover outbound
authorization and inbound acceptance over IPv4 and IPv6. Wrong-interface
traffic is denied except loopback. The daemon checks the installed
conditions before starting with the configured VPN and monitors them.
Install again after an adapter identity change. Moving or copying the
executable changes its identity. Retire the old policy from the old path
first. Run `torrentngd.exe vpn remove` only with the service stopped.
The rules persist on exit. The command cannot prove that the selected
adapter belongs to a particular provider. Avoid an ordinary Ethernet
or Wi-Fi adapter. Qualify established flows as well as new connections.

## macOS

Use a dedicated non-administrator account named _torrentng, a private
session directory, and a root-owned daemon and configuration file readable
by that account. Keep the configuration and executable beneath root-owned,
non-writable directories. Use a trusted Python 3.11+ interpreter and a
root-owned copy of the supervisor.

Provision `anchor "org.torrentng" quick` as the first filtering rule in
the managed PF configuration. Preserve other rules and anchors. Enable PF
through the host's normal firewall management. Do not skip any network
interface in PF. Verify the provider has one address per supported family
and put the actual interface name in the daemon configuration. Stop any
existing processes for this dedicated account before launching.

```sh
sudo python3 -I /opt/torrentng/tng_macos_vpn.py /opt/torrentng/torrentngd /private/etc/torrentng.toml --check
sudo python3 -I /opt/torrentng/tng_macos_vpn.py /opt/torrentng/torrentngd /private/etc/torrentng.toml
```

The first command validates the environment and asks pfctl to parse the
rules. The second replaces only the dedicated anchor. It checks the active
rule set and runs the daemon without elevated privileges. It blocks TCP and
UDP on other interfaces except loopback, pins tunnel addresses and blocks
unavailable families. A changed rule set or tunnel stops the worker. The
daemon exits if the supervisor pipe closes. The rules remain installed
after exit. To retire the service, stop it, then flush only its anchor with
`sudo pfctl -a org.torrentng -F rules` and retire the managed declaration.

An administrator disabling PF, bypassing the supervisor or deleting WFP
filters can invalidate the boundary. Monitoring is not an atomic defense
against changes made by privileged software. Check VPN reconnection,
interface reuse, local proxies, inbound state and provider routing on the
target OS. Do not treat compilation or a rule parser result as a leak test.

For the Windows bundled engine, install the rules for the bundled daemon
at its permanent path. Enter **VPN adapter** and **HTTPS DNS address** under
**Settings** with **This computer** selected. The UI does not elevate or
install firewall rules. Check startup after applying the settings. A single
filled field is rejected. On Mac use **Another machine** with a loopback URL
for the service managed by the dedicated supervisor.
