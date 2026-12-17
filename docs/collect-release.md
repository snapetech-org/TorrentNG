# Collect for Linux x86-64

Choose the `torrentngd-collect-<tag>-linux-x86_64.tar.gz` release asset
for a seed-focused daemon. It requires Bash and a GNU/Linux system with
glibc supporting packed relative relocations. The build runs on Ubuntu
24.04. Keep the extracted directory together. With your existing daemon
stopped, use your existing configuration and run as the same service user.

```sh
TORRENTNGD_CONFIG=/path/to/config.toml ./collect/torrentngd-collect
```

The launcher starts the included daemon with the bundled WebUI. It
preserves an explicit `TNG_STATIC_DIR`. It selects pread workers, eight-block
scatter reads, demand prefetch, cache-only read probes, eight-request TCP
collection, shared upload deadlines, startup text reclaim and a smaller
glibc cache. It clears conflicting experimental upload overrides. Your
configured bandwidth limits still apply.

This build uses a function order trained on local transfers and packed
relative relocations. Results depend on storage, workload and host.
The [baseline study](https://github.com/snapetech-org/TorrentNG/blob/988ca362/docs/research/seed-pulse-progress-20261217.md)
measured an earlier revision. No particular CPU, memory or latency result
is guaranteed. Use the standard native package for ordinary defaults.
