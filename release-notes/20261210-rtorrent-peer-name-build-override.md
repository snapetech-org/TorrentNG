---
category: feature
audience: operators
area: containers
action: configure
breaking: false
---
Operators can now set `TNG_LIBTORRENT_PEER_NAME` when building TorrentNG's Docker images to choose the rTorrent-compatible peer name prefix. The default remains `-lt101C-`; Compose exposes the same setting for image builds.
