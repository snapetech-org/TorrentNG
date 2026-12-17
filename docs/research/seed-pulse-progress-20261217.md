# Progress notifications on the compact pulse baseline

**Retain the [original Collect result](seed-pulse-20261217.md) as
the historical capped reference.** It used 3.314 CPU-s/GiB against
2.394 for rTorrent, with 10.338 MiB median peak PSS and 179 ms worst
receiver p99. No configuration here reproduced that combination of
relative CPU and memory performance. Progress batching won two of
four CPU pairs and delayed the first small upload update by about
173 ms. Leave it opt-in.

## Same-host comparison on the rebuilt compact executable

| Client | CPU-s/GiB | Median peak PSS MiB | Worst p99 ms | Payload MiB/s |
| --- | ---: | ---: | ---: | ---: |
| Collect | 1.895 | 11.024 | 328 | 15.96 |
| Progress | 1.856 | 10.946 | 214 | 16.07 |
| Pulse | 1.622 | 11.135 | 152 | 16.09 |
| rTorrent | 1.030 | 8.074 | 1,000 | 15.97 |

Collect waits for socket intake before starting another read. Progress
uses the same settings and batches notifications at 1 MiB or 200 ms
per eligible peer. Pulse overlaps reads with request collection.
Each client verified 1 GiB over four launches. All four receivers
shared a 16 MiB/s cap on Linux loopback. See the
[summary](../../certification/reports/seed-pulse-progress-20261217/summary.csv)
and [per-launch results](../../certification/reports/seed-pulse-progress-20261217/runs.csv).

Progress saved 2.1% aggregate CPU and 1.0% of Tokio worker context
switches against Collect. The CPU result reverses if the first round
is omitted. The worst latency difference largely reflects one
328 ms Collect trial. Its other three results were 211–215 ms.
All four [accounting controls](../../certification/reports/seed-pulse-progress-20261217/controls.jsonl)
verified exact totals through limit changes, disconnect and pause.
The first small update took 204 ms with Progress and 30–31 ms
with Collect.

Pulse beat Collect on CPU in three rounds, saving 14.4% overall,
despite 29,170 worker context switches per GiB versus 13,874.
It cost 57.4% more CPU than rTorrent here. The historical Collect
gap was 38.4%. Faster absolute CPU figures on a different machine
cannot establish a gain. All three TorrentNG medians exceeded 10.64 MiB.

## Why the rebuild matters

The archived executable was unavailable locally. The [rebuild](../../certification/reports/seed-pulse-progress-20261217/manifest.json)
matched source commit `77dd28e1`, workspace digest, rustc 1.100.0,
four owner-training partitions, ordered RELR linking, fixture hash,
request seeds 1725017–1725020 and the launch positions for Collect,
Pulse and rTorrent. Progress occupied the old control slots. The
[runner](../seed-efficiency-pipeline.md#replay-the-compact-pulse-baseline-with-progress-batching)
explicitly selected pread to retain scatter reads on this machine.
The reference used stock rTorrent and libtorrent 0.16.28 from the
pinned commits, built locally with TinyXML2.

The executable hash differs. This build used BOLT 23.1.7 and
glibc 2.44. The archived run used glibc 2.41. LLD could not order
the same three external symbols as in the prior study. Median peak
file-backed PSS rose from 6.717 to 7.659 MiB for Collect. Median
peak anonymous memory fell from 3.631 to 3.379 MiB. These peaks
are independent. The measurements do not identify which mappings
account for the difference. Compare resident executable and shared
library pages before attributing the gap to upload buffers.
