# Server access and required resources

For VPN packet filtering or automatic recovery after a network mount returns,
use the [protected Linux service](GUARDED_SERVICE.md). It supervises the daemon
in private namespaces and limits network traffic at the kernel. The environment
checks below can stop a daemon after it detects a problem. On their own they
leave routing, packet filtering and mount isolation to the host.

These options are off unless you supply the environment variables below.
Try them against a disposable session before changing a production service.

## Separate tokens for native API jobs

Configure at least one normal administrator API token first. Put a JSON array
in a private file readable only by the daemon account. Set
`TORRENTNG_SCOPED_TOKENS_FILE` to its absolute path. Generate a different
random secret for every actor, for example with `openssl rand -hex 32`. Replace
all placeholders. Invalid entries stop startup. The daemon re-reads the file about once
per second. Replace it atomically on local storage. A missing or invalid
file suspends all scoped credentials until a valid file returns. Credentials
removed from the file lose access on the next successful reload. Requests
already accepted can finish. Inbox uploads recheck authorization after the
request body arrives. Admin credentials are managed separately.

```json
[
  {"actor":"dashboard","role":"viewer","token":"<viewer-secret>"},
  {"actor":"intake","role":"inbox","token":"<inbox-secret>","destination":"/data/incoming"},
  {"actor":"support","role":"operator","token":"<operator-secret>"},
  {"actor":"player","role":"playback","token":"<player-secret>"}
]
```

| Role | Native API permissions |
|---|---|
| Viewer | Health, torrent list, live counters, transfer info and limits, sidebar facets, per-torrent files, diagnostics and limits |
| Operator | Viewer plus start, resume, pause, stop, recheck and reannounce for individual torrents |
| Inbox | Health and add an unlabelled torrent file or magnet into its one configured absolute destination. Adds always stay paused. |
| Playback | Health and [temporary disk priority](STAGING.md#signal-playback-from-another-device) for this player. No library access. |
| Admin | Existing administrator access including configuration and deletion |

Use the token only in an Authorization bearer header. Scoped tokens cannot
be used for browser login, cookie authentication, idempotency replay, or
compatibility APIs. Inbox rejects URL imports and destination overrides.
Set its destination inside an authorized storage root. Its scope does not
apply to independent admin credentials. Viewer and operator are library-wide
and can see file names and paths. Treat their tokens as confidential.
Scoped request logs include the actor, route template and status. Check
other logging settings separately. Rechecks can trigger substantial I/O.

## Require storage before starting the engine

Put a regular marker file on each required mount. Give each one a distinct
stable identifier that is absent from the mount point on the underlying
system volume. Keep your service configuration outside the mount.
Set `TORRENTNG_REQUIREMENTS_FILE` to a JSON file like this one.

```json
{
  "volumes": [
    {"marker":"/data/.torrentng-volume","expected":"media-pool-01"}
  ]
}
```

The example expects a marker containing `media-pool-01`. A missing, wrong,
or symlinked marker prevents daemon startup. The running daemon checks
approximately once per second. A failed check requests a graceful shutdown
of the **whole daemon** and a nonzero exit. A service manager can retry after
the expected volume returns. A stalled filesystem can delay the check.
Do not depend on polling for atomic protection of in-flight filesystem writes.

## Check an externally isolated Linux network

If a host or container runtime already places the daemon in a dedicated
network namespace, add `"isolated_interface":"wg0"` at the top level of the
requirements JSON. This check can also run without the volumes list.
Only loopback and the named interface may be visible in the namespace.
The named interface must be up, with operational state up or unknown.
An additional LAN interface causes startup to fail.

The check neither establishes a VPN nor binds sockets. It cannot verify
tunnel traffic, DNS routing, port forwarding, or the public address. A
tunnel can stop carrying traffic while the interface is still up. Keep
egress restrictions in the host network policy. This setting is unsuitable
for a normal host namespace with several interfaces.
