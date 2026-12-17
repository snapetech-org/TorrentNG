# Paired upload timing, 17 December 2026

**Keep credit overlap opt-in.** It used 9.8% less CPU than pairing
alone and won three of four rounds. It still took 2.03 times rTorrent's
CPU per GiB. All sixteen transfers verified 4 GiB in total.

| Configuration | CPU-s/GiB | Median peak PSS MiB | Worst p99 ms | Payload MiB/s |
| --- | ---: | ---: | ---: | ---: |
| rTorrent | 1.061 | 6.970 | 997 | 16.22 |
| Pair | 2.392 | 18.021 | 177 | 16.10 |
| Credit | 2.159 | 17.908 | 175 | 16.08 |
| Combined | 2.339 | 18.070 | 192 | 16.08 |

Credit cut Tokio worker context switches by 13.5% from 23,230 to
20,085 per GiB. Combined reduced them further to 18,656 but saved
only 2.2% CPU against Pair. These are operating system thread switches.
They do not count async task polls. Credit still spent 2.106 CPU-s/GiB
on Tokio workers alone. The next measurement should separate time
inside each poll from time spent rescheduling work.

Confidence in the size of the CPU saving is limited. Credit used
37% less CPU in round one and 8% more in round three. Its median
peak PSS was 116 KiB lower than Pair, a small difference on this host.
rTorrent won CPU and memory in every round. TorrentNG won request
latency in every round. The ordinary release missed the paired PSS
ratio target. The earlier compact-build memory advantage remains
unverified here.

## What ran

Four TCP receivers requested random 16 KiB blocks with a window of 32,
sharing a 16 MiB/s cap on Linux loopback. Each launch verified 256 MiB.
The four rounds rotated clients through every launch position and used
the same request sequence within each round. CPU covers first payload
through completion. Memory is median peak process PSS. Latency is the
worst individual receiver p99. See the [summary](../../certification/reports/seed-pair-timing-20261217/summary.csv)
and [individual measurements](../../certification/reports/seed-pair-timing-20261217/runs.csv).

The ordinary release used Rust 1.94.0 and daemon source from
`62d25078`. The rTorrent 0.16.29 executable came from Arch Linux with a
local library search path added for the extracted dependencies. This
comparison cannot establish a change from the earlier compact image.
The host was shared. CPU varied across rounds, and separate debug controls
ran on other logical CPUs during part of round two.

All TorrentNG arms requested sixteen-block reads, paired buffers and
an eight-request receive threshold. Pair used pulse timing. Credit let
one additional group seek rate credit while collecting replacements.
Combined also aligned direct waits with shared rate deadlines.

The automatic backend selected io_uring in preliminary testing. The
128 KiB frame peak was zero, so the preliminary runs were excluded.
The scored runs explicitly selected pread. Each showed at least two
128 KiB frames active together and zero 256 KiB frames. The peaks do
not identify the owner of each frame. The [four diagnostic controls](../../certification/reports/seed-pair-timing-20261217/controls.csv)
used nonadjacent requests across 16 receiver sessions. All payloads
verified, with 112 cancellations, 112 fragmented requests, 512 serial
requests, successful half-closes and no late replies. One earlier control
missed the required frame peaks. The control series was repeated in full.

## Reproduction

Use a local SSD with room for the fixture and receivers. Build the
diagnostic daemon separately as described in the [pipeline](../seed-efficiency-pipeline.md#isolate-rate-timing-and-send-overlap-with-paired-buffers).

```sh
cargo build --release --locked -p torrentngd
python3 scripts/compare_seed_memory.py target/release/torrentngd --ordinary \
  --mode ready-pair-timing --workload capped --rtorrent /usr/bin/rtorrent \
  --output target/pair-capped
```
