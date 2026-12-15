# Replay a download during media playback and maintenance

Run the same Linux executable with two temporary libraries and a local tracker.
The script compares a download on its own with a download while the receiver
verifies and moves another file and a reader plays a third one. It checks SHA-256
after download and after the move. The generated data is random. Both temporary
sessions use normal peer listeners. No external tracker or existing session is needed.

```sh
python3 scripts/tng_workload.py ./torrentngd /mnt/media/test \
  --medium hdd --mib 1024 --repeat 3 --evict-fixtures > hdd.jsonl
```

Use Python 3.11 or later and an existing scratch directory on the volume to
measure. Allow five times the requested size plus 96 MiB of free space. The
script checks space and creates a new private directory per trial. An exception
cleans up the temporary directory. A power loss may leave a `tng-mixed-` folder.
For a slow NAS, increase `--timeout` in seconds. Label the medium accurately. The
script cannot infer the physical layout through a VM or a layered mount.

- Repeat on SSD, rotating disks and network storage. Record the real machine,
  power mode, filesystem, network speed, cache policy, mount options and other
  load separately. The JSON lines include the binary digest, kernel, architecture,
  declared medium and filesystem block size. Trial order alternates on each pair.
- `--evict-fixtures` asks Linux to drop cached pages of the temporary inputs.
  The hint may be ignored. It never flushes the entire machine or the NAS cache.
- The window starts before the receiver starts and ends once both the transfer
  and maintenance are observed complete. CPU seconds per GiB include maintenance
  on the receiver. Peak resident memory covers each daemon's whole lifetime.
  API samples are receiver progress reads. Completion polling adds up to about
  200 ms per observation plus API and scheduling delay. Avoid small files for
  throughput comparisons.
- Playback reads 128 KiB every 10 ms, wrapping at EOF. Read percentiles measure
  single read calls. Calls over 10 ms exceed that service budget. Real playback
  also depends on buffering and scheduling. Same-volume moves may be renames.
  Test cross-device recovery separately.

For comparison across clients, use the [client benchmark](../scripts/client_performance_benchmark.py).
For device-level tests see [storage benchmarks](../scripts/storage_real_device_benchmark.sh).

The runner includes p50, p95, p99 and maximum latency in milliseconds.
It records the filesystem type, cache policy, reported rotational flag and
read-ahead setting where the kernel exposes them. A virtual disk can hide the
underlying hardware. The report excludes mount points and remote server names.

If Linux provides readable package energy counters, `host_cpu_energy` reports
joules and average watts for all observed CPU packages over the transfer window.
This includes unrelated processes and excludes external storage power.
Missing or changing counter sets and detected counter resets yield null.
Keep measurements short enough to avoid counter rollover.

Two alternating pairs each on tmpfs and a virtual ext4 volume completed
with verified data in the December 2026 development run. These were functional
checks with 8 and 16 MiB fixtures. No package energy counters were available.
