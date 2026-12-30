[TorrentNG](../README.md) / [Guides](README.md) / Development and support

# Development and support

- [Development](#development)
- [Support and license](#support-and-license)

## Development

Build the native server with Cargo:

    cargo build --release -p torrentngd

The default server build includes the native and qBittorrent APIs. Use the
full-compat feature to enable Transmission or Deluge RPC in a direct
torrentngd deployment. See [configuration](../docs/CONFIGURATION.md) and
[contributing](../CONTRIBUTING.md) for details.

Run the [local security scan](../docs/security-scanning.md) with
scripts/security-scan-local.sh. The project also runs Semgrep in GitHub
Actions.

## Support and license

Ask for setup help or report a problem on
[Discord](https://discord.gg/5PyXBfvS6T). For security issues, follow
[SECURITY.md](../SECURITY.md) and do not post them publicly.

Users are responsible for the content they download, seed, or manage and for
following applicable laws and licenses.

If TorrentNG is useful to you, [support its development on Ko-fi](https://ko-fi.com/snapetech).

TorrentNG is available under AGPL-3.0-or-later OR Commercial. Unless you have
a separate signed commercial license, the AGPL applies. See [LICENSE](../LICENSE)
and [COMMERCIAL-LICENSE.md](../COMMERCIAL-LICENSE.md).

TorrentNG is not affiliated with or endorsed by qBittorrent, rTorrent,
Transmission, Deluge, or other projects named in this repository.

[All guides](README.md) · [Back to TorrentNG](../README.md)
