# Allocation costs during seeding

15 December 2026 · Linux x86-64 · private loopback and isolated Rust tests

**A sustained torrent now shares one immutable registry key across all
its progress updates.** After 131,072 updates this saved 1.37–1.75 MiB
of live heap in the isolated registry. A separate 64 MiB upload trace
recorded 66% fewer allocation calls across the daemon. The parser
improved substantially in isolation, but the absolute saving per GiB
was small.

## Evidence

| Test | What it measures |
| --- | --- |
| [Heap traces](../../certification/reports/seed-costs-20261215/heap.csv) | Gross requested bytes and calls during payload transfer |
| [Registry journal](../../certification/reports/seed-costs-20261215/journal.csv) | Live Rust heap growth since registration and allocation calls in each interval |
| [SQLite polling](../../certification/reports/seed-costs-20261215/job-poll.csv) | Per-check requests inside SQLite |
| [Request parser](../../certification/reports/seed-costs-20261215/codec.csv) | Time and paired ratios by burst size |
| [Route setup](../../certification/reports/seed-costs-20261215/api.csv) | Process PSS and authenticated call latency |
| [Builds](../../certification/reports/seed-costs-20261215/builds.json) | Executable identities, compiler settings and training manifests |

The prior executable was built from `efcdb0e1`. The first revision
was `ec98ee9f` and the final measured revision was `14f3fbac`. For
the isolated code tests, the parser compares `aecf3f90` with
`ec98ee9f` and the registry compares `ec98ee9f` with the shared-key
implementation from `d2609338`. No parser changes occurred between
the prior executable and `aecf3f90`. The subsequent typed-slice
cleanup in `263f7434` passed the wire tests separately.

## What changed

The upload loop now borrows the first resolved file path from each peer's
immutable read context. Other files still resolve independently. Linux
cache-only opens use a 256-byte stack buffer for short paths. Both branches
reject embedded zero bytes, keep Unix filenames opaque and preserve
no-follow, extent and identity checks.

The TCP codec parses non-piece messages before advancing the receive
buffer. Piece blocks still own their lease. After one ordinary decode, the
peer loop can drain a bounded prefix of complete Request messages from the
already charged buffer. The shared parser validates each block. Partial,
malformed, cancelled and non-request frames stay in order for the normal
decoder. The peer still passes every request through admission. There is
no extra socket read and no wider request window.

The daemon can build each qBittorrent URL prefix on first use. Both mounts
share authentication state, the request semaphore and the limit on large
multipart uploads. This remains **opt-in** with
`TNG_DAEMON_LAZY_QBIT=1`. It is relevant for native-only clients.
Eager construction remains the default.

Polling an empty job queue now uses cached, indexed existence checks.
Only an active queue pays for the bounded window query that checks row and
byte limits. Counting active jobs also uses independent index seeks. The
statement cache never caches a result. A later job, a database error or a
transition through a recovery state remains visible.

The registry shares immutable hash keys across journal events. Before
pushing past 16,384 entries it evicts the oldest entry. The previous order
allowed the ring to double capacity just before it discarded that entry.
The compatibility API still returns owned strings, cursors retain the same
meaning and repeated changes are coalesced only when a consumer requests
a delta page.

## Where the allocation calls went

The Linux allocation profiler covered one paired, warmed 64 MiB payload
per executable. Four peers shared the 16 MiB/s rate cap. The fixture,
request seed and workload were identical. Profiling started after
verification and stopped when the payload finished. These sessions are
excluded from the speed and footprint results. Confidence is moderate
in the magnitude of the reduction because this is one trace per build.

| Allocation stack | Prior calls | First revision | Final revision | Prior bytes requested | Final bytes requested |
| --- | ---: | ---: | ---: | ---: | ---: |
| All recorded calls | 12,312 | 5,272 | 4,190 | 4,879,909 | 947,414 |
| Active job list | 3,592 | 72 | 8 | 2,980,800 | 2,304 |
| Relative path resolution | 1,268 | 8 | 8 | 173,082 | 1,092 |
| Cache-only file version checks | 468 | 0 | 0 | 48,672 | 0 |
| Transfer update | 963 | 1,017 | 7 | 78,880 | 32,512 |
| Storage path normalization | 586 | 519 | 519 | 60,358 | 53,457 |
| Frame pool acquisition | 7 | 5 | 3 | 557,056 | 278,528 |

Across this payload the final executable made 66.0% fewer calls and
requested 80.6% fewer gross bytes. Some variation comes from different
frame sizes and scheduling. Named stacks can overlap. The numbers describe
allocation traffic. Use the registry test for retained bytes and the
transfer sweeps for resident memory.

The first revision still paid for an ephemeral SQLite index on each
empty poll. That explained about 773 KiB over the transfer. The final
revision removed that index. Journal growth still accounts for occasional
larger allocations before capacity stabilizes. Normalization for the
worker-owned scattered read remains visible. Avoiding that copy would
require retaining a path across worker handoff, with the same replacement
and identity checks as today.

## Where the memory went

### Journal under sustained load

The standalone registry test used the actual Rust modules from each
revision. It updated either one or 64 torrents in round-robin order,
alternated old and new binaries for six rounds and checked the upload
totals, revision count, retained history, coalescing and expired cursor.
The meter counts requested live Rust heap bytes above the post-add baseline.
It excludes allocator metadata, executable pages, kernel buffers and RSS.

| Hash length | Active torrents | Prior growth at 131,072 updates | Revised growth | Saved |
| --- | ---: | ---: | ---: | ---: |
| 40 characters | 1 | 1,965,880 B | 524,160 B | 1.37 MiB |
| 40 characters | 64 | 1,960,960 B | 522,240 B | 1.37 MiB |
| 64 characters | 1 | 2,359,072 B | 524,160 B | 1.75 MiB |
| 64 characters | 64 | 2,352,640 B | 522,240 B | 1.75 MiB |

The prior implementation made 196,608 allocation calls during the last
98,304 updates in each scenario. The revised implementation made zero.
The byte and allocation totals repeated exactly. Confidence is high in
this local result. The live transfer runs ended too soon to fill the
journal, so the table cannot be subtracted from measured PSS.

### Database polling

A separate test linked the same bundled SQLite archive and seeded an
in-memory database with 50,000 terminal rows. After warmup the test
reused prepared statements for 20,000 checks per workload and counted
SQLite allocator requests. An indexed `IN` predicate inside `EXISTS`
still requested eight allocations and 98,784 bytes per check. Both
independent `EXISTS` terms and a compound query avoided those allocations
with zero or one queued job. The final implementation uses independent
terms. A regression test checks both polling statements for temporary
indexes. The allocation figures apply to these statements only.

### First use of the compatibility API

Twelve paired starts used the same executable, loaded an 8 MiB fixture
over the native API and alternated which qBittorrent prefix was requested
first. Each measurement sampled PSS 120 ms after the preceding operation.
Both aliases returned the same seeded torrent and rejected a private
request without a token.

| Route setup | Native ready, KiB | One prefix, KiB | Both prefixes, KiB | First authenticated version call | Next warm call |
| --- | ---: | ---: | ---: | ---: | ---: |
| Eager | 11,451.5 | 11,731.5 | 11,731.5 | 1.40 ms | 0.69 ms |
| Deferred | 11,061.5 | 11,597.5 | 11,777.5 | 1.93 ms | 0.53 ms |

These are separate medians. Startup savings faded after both prefixes
were touched. Long-tail first-call times and the small difference during
payload transfer argue for leaving deferral optional. A separate four-way
96 MiB transfer screen compares equally configured native and qBittorrent
setup with each route policy. Native setup exercises additional code pages.
Only compare deferral within a given API path.

## What the codec saves

Twelve balanced rounds per burst fed 2,097,152 valid requests through a
reused, resource-governed buffer. The final checksum covers every piece,
offset and length. The batch case consumes at most 15 additional requests
after each normal decode. The single-request case includes the empty
decode at the end of a burst. All modes use that same end-of-burst check.

| Frames per burst | Old ns/request | In place | In place plus batch | Median paired time saved vs old |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 121.56 | 78.87 | 79.37 | 35.8% |
| 4 | 87.46 | 50.16 | 27.40 | 68.3% |
| 16 | 80.61 | 44.65 | 16.73 | 79.2% |
| 32 | 77.18 | 43.75 | 16.72 | 79.0% |

The revised path won all twelve comparisons at each size. At 16 KiB per
request, even 64 ns saved per request amounts to only about **0.0042 s
per GiB** in the decoder. The test excludes Tokio polling, the scheduler,
disk, file verification and sockets. It cannot establish an end-to-end
speedup.
