# Restricted Bridge clients

Set one or more administrator API tokens first. Create an independent random
credential per integration. Run this command once per credential from a private
directory. Only the SHA-256 digest goes into the Bridge configuration.

```sh
umask 077
python3 -c 'import hashlib,secrets,pathlib; t=secrets.token_hex(32); pathlib.Path("viewer.token").open("x").write(t); print(hashlib.sha256(t.encode()).hexdigest())'
```

Append a table for each integration in the Bridge TOML and restart the Bridge.
Replace the placeholder with the 64 lowercase hex digits the command printed.
Delete the table and restart to revoke access.

```toml
[[auth.scoped_tokens]]
actor = "living-room"
role = "viewer"
sha256 = "<digest>"
```

Send the contents of the token file as a Bearer credential over HTTPS or a
trusted loopback connection. Viewer access includes health, transfer totals,
the live page and a reduced torrent list with pagination. The list exposes
names, hashes, sizes, progress, activity and rates. Filters and sorting are
ignored to keep hidden data out of search results. Operator access adds
POST for start, stop, recheck and reannounce on one hash at a time. Use
`role = "operator"` for this access. Neither role can log in, delete data,
read tracker URLs, open the event stream or use compatibility routes.

When grants are configured, an invalid Authorization header takes precedence
over proxy and cookie sessions. Existing cookie clients should omit that
header. Native daemon grants are managed separately.

To diagnose a connection, open **Library tools → Check WebUI Bridge** or
run the same check from the command line.

```sh
python3 scripts/tng_remote.py --url https://bridge.example --token-file viewer.token bridge
```

The check reads health and one catalogue page. It reports upstream type,
connectivity, cache health and catalogue access without displaying rows
or tracker details. An unavailable upstream can leave a readable cache.
A working health endpoint alone cannot confirm the token. The command
returns a nonzero exit status if any required check fails.
