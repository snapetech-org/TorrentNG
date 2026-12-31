# TorrentNG daily-driver audit

**31 December 2026 · Hold the existing-library cutover · High confidence**

This review covers the native Linux daemon, the compatibility API used by automation, and the qBittorrent/rTorrent migration paths. The target workload is thousands of seeds from each source, with overlap, cross-seeds, shared storage and an absolute requirement to preserve existing bytes. A separate sandbox with newly created, replaceable files is reasonable for evaluation. Keep the existing clients authoritative for the real library. The shared-path protection described in [client readiness](CLIENT_READINESS.md) did block a tested delete. Ordinary writes still bypassed it.

**Historical baseline.** See the [implementation status and safe upgrade procedure](DAILY_DRIVER_REMEDIATION.md) for subsequent fixes, remaining limits and new controls. All findings were open at the time of this assessment. No implementation, deployment settings, production jobs, source registrations or user data were changed. All destructive experiments below used generated test data in isolated temporary directories.

- **Data loss is reproducible.** A second ordinary torrent rewrote the first one's complete file. Both reported 100% until a recheck. A peer asking for the original received the replacement in full. A hardlink changed too. A bad HTTP source replaced existing bytes with content that failed verification.
- **A failed write can keep costing bandwidth.** A full destination, a read-only destination and a refused shrink all left a transfer requesting more data. In 12 seconds the optimized build received 1,425,408 body bytes for a bad 64 KiB source with zero verified progress.
- **Cold seeds have a hidden read cost.** Waking a dormant v1 seed for a tracker announcement can rehash the payload. An idle seed can send a stopped announce while still listed as uploading. A restart can show every seed as complete before the first payload read.
- **The protected reader is materially safer for bytes.** Its v1, hybrid and v2 late-corruption test passed. The checked-in batch supervisor defaults to 30 sessions and caps them at 256 per instance. A catalog of 14,000 protected registrations loaded successfully. It did not exercise 14,000 active workers.
- **Ordinary active adds hit a separate limit.** In two default runs, 505 of 512 tiny complete torrents were admitted. The metadata budget rejected the remaining seven. That threshold depends on workload and configuration.
- **Idle costs differ substantially.** In 12 seconds the 14,000 stopped entries had no process-attributed storage reads or writes. A full compatibility list still returned about 15 MB. Bulk-resuming 505 seeds triggered about 82 MB of process writes and a complete payload read.

[29 findings](#open-fix-register) · [Capacity measurements](#measurements-for-capacity-planning) · [Test results](#verification-record) · [Fix order](#recommended-order-of-work) · [Cutover advice](#advice-for-the-existing-library)

## Decision by operation

| Operation | Advice now | Reason |
| --- | --- | --- |
| Move both production libraries | Hold | Ownership, generation validation, bounded repair and continuous seeding must all work together. |
| Add an old .torrent, resume it or start it with a WebUI or API | Avoid on original data | The ordinary actor is allowed to repair in place. A paused task can become writable on resume. |
| Read-only inventory and offline verification | Proceed with snapshots, read-only views and private output | No transfer of ownership. A proof can become stale. Expect a full payload read for verification. |
| Stage a separate stopped session | Rehearse on copies only | The stage prevents initial activity. Resume still invokes the ordinary transfer engine. |
| Evaluate the protected worker | Disposable read-only pilot only | Check the actual mount from inside the worker, external source exclusion, tracker policy, failure handling and throughput. |
| New downloads | Isolated trial with an explicit rate cap, separate writable root and no shared links | Write failures, retries, moves and restart still need monitoring. |
| Bulk pause, move or delete through automation | Disable during evaluation | A failure can follow a partial mutation. A successful request may only queue a job. |

## Scope and evidence

The source baseline is [9e15b45](https://github.com/snapetech-org/TorrentNG/commit/9e15b45ab7f73ff59deb974d803b43097378e408). The Rust build started at [9b75adf](https://github.com/snapetech-org/TorrentNG/commit/9b75adf432f6d09234641c188ed53566b398e5b1). The intervening change touched only the Python controller and its tests. The controller suite was rerun on the updated version. Subsequent commits through [e3ebf1b](https://github.com/snapetech-org/TorrentNG/commit/e3ebf1b0a6e13a7eb4bc71bd7af79ac64750e9fc) changed only fork-validation workflows. Paths and line numbers below refer to this baseline, relative to the repository. Engine paths prefixed with `engine/` are under `crates/rt-engine/src/`. Other Rust paths start at the named crate's `src/` unless marked as tests.

**Evidence key**

- **Observed** means a real daemon, worker or test binary exhibited the behavior with synthetic inputs. The high-confidence conclusions are limited to that path. Counts and bytes are direct observations. Timing on other machines has low confidence.
- **Source** means a code path or limit was inspected. Confidence in the mechanism is high unless marked moderate. Its incidence in a particular deployment is unknown.
- **Unqualified** means no measurement on the actual deployment. This audit did not use real tracker credentials, peers, session backups, NAS shares, media-manager jobs or live clients. No actual power failure, VPN change or public swarm was induced.

P0 identifies a risk of losing or replacing existing bytes, serving invalid data or writing to the wrong volume. P1 identifies a cutover blocker for reliability, seed availability or resource use. P2 identifies an operational or diagnostic issue. These are proposed priorities for this workload.

## Open fix register

### P0 · Preserve existing files

#### DD-01 · Concurrent ownership permits destructive writes — observed

Two ordinary private v1 torrents had different info hashes, piece sizes and correct contents, but both resolved to the same 65,536-byte file. After A reached 100%, adding B with a valid loopback web seed downloaded four 16 KiB blocks and replaced A with B. Both listed as uploading with zero left. Rechecking A reported all 65,536 bytes missing. In a separate run writing to one name of a hardlinked pair changed the other name. A hardlink is unsafe as an independent rollback copy.

**Peer confirmation on the optimized build.** With an explicit incomplete directory and the original file already present under the final root, A used a 1 MiB piece size, B used 32 KiB. The incomplete directory contained no payload. Before rechecking, a real loopback peer requested A using its original info hash. Its downloaded 65,536 bytes equalled B exactly and failed the independent digest check for A. This can send invalid pieces to peers as well as damage local data.

The final location wins when the top-level name already exists. Explicit alternate download roots also bypass the incomplete directory. See `engine/staging.rs:13–63`. The upload path checks block geometry and reads from storage using previously granted availability (`rt-engine/torrent_task.rs:10294–10338,10825–10910`). The add path checks the hash and allowed root. The delete/move protection checks other registrations for destructive path operations. The ordinary piece writer lacks equivalent exclusive ownership. See `engine/lifecycle.rs:166–236`, `rt-engine/ownership.rs:20–138`, `rt-engine/engine.rs:9230–9236` and `rt-engine/torrent_task/peer_transfer.rs:1190–1367,1530–1656`.

**Fix and prove.** Reserve canonical parent/name and physical file identity before preparing a writer, including hardlinks, mount aliases and restored tasks. Permit multiple verified readers. Require a single explicit writer, block unknown external links and invalidate every dependent view on change. Test differing hashes, equal hashes, same inode under different roots, a partly overlapping file tree, a paused owner and two simultaneous adds. Verify the original digest independently and assert no repair request is sent on conflict.

#### DD-02 · Failed verification can destroy the bytes it was meant to check — observed

A pre-existing 64 KiB file had the correct length and the wrong contents. A local HTTP web seed returned valid range responses containing a third pattern. TorrentNG overwrote the file with the third pattern even though neither piece verified. This was ordinary v1 download behavior. The hash failure corrected trust in the picker but did not restore the original file. No blanket truncation on opening an existing file was observed.

The non-aggregate path can write blocks before the final verification result. The aggregate path has a different order. See `rt-engine/torrent_task/peer_transfer.rs:1530–1656,1712–1724`, `rt-engine/torrent_task.rs:2922–2946` and `rt-storage/scheduler.rs:5785–5838`.

**Fix and prove.** Make adoption of existing data explicitly verify-only until the operator authorizes repair. Enforce this in storage, discovery, download scheduling, recheck, automation and recovery. For authorized repairs, validate candidate pieces in bounded memory or private scratch before committing changes, including pieces spanning files. Retain a recoverable original through failure. Repeat with invalid HTTP and peer blocks, a crash during repair and low memory. Require identical bytes on every refusal.

#### DD-03 · A missing volume can turn into a new download — observed

A complete 64 KiB seed was stopped with the daemon. The directory representing its volume was taken offline and replaced with an empty directory at the same name. After restart it appeared complete. Resume downloaded 65,536 bytes into the replacement directory while the untouched original still existed elsewhere. This simulated the visible pathname change. A physical NAS disconnect remains untested. An incomplete directory on another volume could further obscure where the second copy lands.

See `rt-engine/storage_authority.rs:10–105`, `engine/restore.rs:22–76,226–275`, `engine/staging.rs:13–63` and `rt-engine/torrent_task.rs:5809–5858`. Authorization under a configured path cannot prove that the expected data volume returned.

**Existing mitigation.** This test was on the ordinary daemon without opt-in volume checks. A separate optimized control with `TORRENTNG_REQUIREMENTS_FILE` refused startup without its marker, ran with the correct marker and exited with status 1 about 0.98 s after removal. The whole-service poll can leave an interval for writes. See [server guards](SERVER_GUARDS.md) and [Linux mount isolation](GUARDED_SERVICE.md). The namespace supervisor itself was not exercised. Check DD-21 before combining it with protected registration reporting.

**Fix and prove.** Persist an operator-approved root identity independent of the path, revalidate it at startup, promotion, open and destructive commit, and park work on absent or changed storage. Do not create fallback paths, publish completion or fetch replacements. Exercise boot before mount, live loss, empty underlying directory, remount with a new identity and reconnect with the original. Verify zero writes and zero repair traffic until reconciliation.

#### DD-04 · Explicit file deletion can remove an unrelated replacement — observed

After verification, the original file was renamed aside and a different 4 MiB file placed at the old name. Native deletion with `delete_files=true` returned 202 and removed the replacement. A newly added paused torrent with no verification also permitted removal of the replacement. Both tests requested deletion explicitly. No spontaneous deletion was seen. A second registered torrent at the exact same path correctly blocked deletion, returning native 400 with an ownership explanation.

See `engine/lifecycle.rs:2106–2227`, `engine/storage.rs:698–758`, `rt-engine/storage_jobs.rs:1536–1546` and `rt-engine/ownership.rs:36–138`. The plan captures relative path and expected byte count but does not bind the delete to the original generation.

**Fix and prove.** Require a durable file ownership receipt for deletion. Validate the exact object again at execution and recovery. Default to metadata-only for unverified, changed, imported or unowned entries. Include an explicit review path for genuinely intended removal. Replace the file before planning and between queue and execution, then restart mid-job. The replacement must survive every variation.

### P1 · Verification, restart and availability

#### DD-05 · Cold status can report a missing or corrupt payload as complete — observed

With default tiering a deleted 4 MiB file was still listed as uploading at 100% after restart. A changed file with preserved time showed the same result. Recheck caught the corruption. After a process kill all 128 test seeds returned as uploading with zero backend payload bytes read in the new process. The cheap restart is useful. It does not confirm physical availability, tracker acceptance or current integrity. These observations alone do not show that a dormant actor served corrupt bytes.

`engine/restore.rs:71–76,226–275` uses the database projection for dormant entries. `rt-engine/engine.rs:10191–10198` starts active downloads, checks and metadata by default. `engine/seed_stage.rs:79–105,131–149,273–333` independently projects historical completion for protected rows, even without current service authority.

**Fix and prove.** Expose last verified generation, current storage availability, tracker status and active upload authority separately. Require a cheap generation check before current-complete claims go to automation. Mark uncertain data explicitly and keep it out of repair. Remove a mount while offline and verify agreement across native, qBittorrent, WebUI and any media-manager import trigger.

#### DD-06 · Live fast-resume can trust changed bytes or discard good progress — P0 for invalid uploads, observed

To distinguish the cold projection from actor behavior, the test set `runtime.torrent_tiers_enabled=false` and used a 1 MiB v1 file. Each restart below read zero payload bytes before the explicit check. Reusing the same inode and mtime is one case. Changing bytes before shutdown did not require preserving mtime.

| Change | Startup result | Explicit verification |
| --- | --- | --- |
| Change all bytes offline but preserve mtime | 100% | 0% |
| Delete while still live, then shut down cleanly | 100% | 0% |
| Change all bytes and advance mtime while live, then shut down cleanly | 100% | 0% |
| Advance mtime offline, keep bytes unchanged | 0%, downloading | 100% |
| Change all bytes and advance mtime offline | 0%, downloading | 0% |

A second optimized test checked actual peer bytes with one 1 MiB piece. A default live actor served all 1,048,576 changed bytes after an in-place external write. With tiering disabled, both a live change followed by clean shutdown and an offline same-time replacement of the contents also sent the wrong 1 MiB after restart. The unchanged control passed. All three failures remained listed as uploading at 100%. Treat the upload aspect of this finding as P0 alongside DD-01.

Saving associates the current stat hints with a previous piece verdict. The stat pass omits missing files and stores whole-second times. Comparing only the union of present hint indexes cannot detect a real file missing from both snapshots. A changed hint downgrades pieces, then a successful restore can enter downloading without first checking whether the bytes are still good. See `rt-engine/torrent_task.rs:3797–3872,6224–6309,7479–7493,7563,7776–7818` and `rt-fastresume/state.rs:337–388`.

**Fix and prove.** Bind piece trust to the file generation actually verified. Do not refresh that proof just because the daemon is exiting. Require complete coverage of real files, excluding synthetic pads. Use strong file identity and precise change metadata where available. Rehash ambiguous ranges before allowing either upload or repair. Test all five rows under both tier modes, plus shared files and time granularity changes. Require zero invalid bytes sent to a peer, including over an already-open connection and with a warm cache.

#### DD-07 · Suspending an idle seed withdraws it from the tracker — observed

A local tracker returned a nine-second interval and minimum. With hot/warm idle thresholds shortened to one/three seconds for the test, it observed started at 1.29 s, stopped at 5.36 s, started at 15.63 s, stopped at 20.34 s, started at 31.53 s and stopped at 35.34 s. The ordinary list still showed uploading during withdrawn intervals. The short thresholds expose the transition. They do not predict production timing. The defaults are 120 and 1,800 seconds. Actual seed-time credit and reachability depend on the tracker.

`engine/lifecycle.rs:2930–2979,3059–3119` removes DHT registration and delivers shutdown. `rt-engine/torrent_task.rs:3925–3933` sends stopped. The deadline then wakes another actor. See also `rt-engine/tier.rs:793–846` and `rt-tracker/state.rs:101–135`.

**Fix and prove.** Keep a lightweight announcer, next deadline, incoming routing and private policy alive during idle demotion. Reserve stopped for a real withdrawal. Test through multiple announce intervals longer than the idle threshold, including tracker failures, real pause, peer arrival and shutdown. Confirm uninterrupted registration with an independent tracker ledger.

#### DD-08 · Resume and dormant promotion can rehash an entire seed — observed

A 32 MiB private v1 seed incurred 32 MiB of backend reads on **resume while already uploading**, zero for pause and another 32 MiB on subsequent resume. Reannouncing an untouched dormant 4 MiB seed after clean restart took the backend counter from zero to 4 MiB. The automatic test in DD-07 read the 2 MiB seed again on successive tracker wakes. This can turn a housekeeping operation into a disk workload at library scale. A full read of 1 TiB at a hypothetical sustained 150 MiB/s takes about 1 hour 57 minutes, excluding contention. Only the affected bytes count. Do not infer a fixed daily multiplier.

`rt-engine/engine.rs:7100–7141,7184–7270` stages a paused actor and routes tracker, incoming-peer and other promotions through resume. `rt-engine/torrent_task.rs:3983–4000,5453–5466,5507–5562` clears prior availability and initiates verification. Pure v2 also reads on actor startup and rechecks on resume, so a promoted actor can pay twice by inspection (`rt-engine/torrent_task_v2.rs:2595–2624,3592–3619,4490–4588`). Double v2 cost is a source risk with moderate confidence.

**Fix and prove.** Make redundant resume idempotent. Separate activating a trusted generation from an explicit verify. Recheck changed or unknown ranges under a storage-pool budget, with full verification when required. Coalesce duplicate wakes. Measure payload reads for ten idle cycles, an incoming connection, repeated resume and an intentional check in all three formats. Keep the DD-06 protections.

#### DD-09 · Persistent write errors leave downloads running — observed

All three tests used valid data from a loopback HTTP source. The daemon logged failures. The qBittorrent state remained downloading.

| Destination | Observation before intervention |
| --- | --- |
| 256 KiB torrent on a 96 KiB tmpfs | 557,056 HTTP body bytes served in 6 s, 96 KiB progress at sampling. The file's apparent length was already 256 KiB. Writes reported ENOSPC. |
| Same torrent on read-only tmpfs | 720,896 body bytes in 6 s. No file created, zero progress. |
| 64 KiB torrent, existing file three bytes too long | 74 range replies or 1,212,416 bytes in 12 s. The oversized file retained its length, progress remained zero. |

An optimized repeat observed 802,816 bytes on the full mount and 770,048 on the read-only mount at six seconds. The oversized fixture received 1,605,632 bytes in 12 seconds, with zero progress. The table above records development-build observations.

The shrink refusal in `rt-storage/scheduler.rs:5785–5838` is valuable. In `rt-engine/torrent_task/peer_transfer.rs:1530–1589,1712–1724` a write error rejects piece work without a durable stop for this condition. An HTTP success can clear the source's failure history before the local commit (`rt-engine/torrent_task/peer_session.rs:828–920`).

**Fix and prove.** Distinguish destination errors from network failures. Stop requesting data on ENOSPC, quota, read-only, missing volume or incompatible size. Persist a useful error and affected root. Require a positive recovery check before resuming. Bound in-flight overshoot, retry rate and log volume. Reproduce each condition for an hour, across restart, with both peers and web seeds.

#### DD-10 · Corrupt source retries multiply traffic, writes and checkpoints — observed

The wrong-source case in DD-02 delivered 74 successful HTTP ranges of 16 KiB in 12 seconds, or 18.5 times the file size. The process accounted for 3,051,520 write bytes over that window, including session, payload and logs. Physical flash wear cannot be inferred from this short process counter measurement. The optimized repeat received 1,425,408 body bytes in 12 seconds (21.75 times the file size) and accounted for 3,543,040 write bytes with zero verified progress. After pause and one further in-flight range the count settled. The source returned HTTP success, so HTTP error backoff alone cannot solve it.

`rt-engine/torrent_task/peer_session.rs:828–920` resets fetch failures. `rt-engine/torrent_task/peer_transfer.rs:1621–1656` forces a checkpoint on failed verification. `rt-engine/torrent_task.rs:6830–6851` allows a forced save through the usual five-second throttle.

**Fix and prove.** Track integrity failures by attributable source and piece. Quarantine repeated bad sources, bound retry bytes over time, suppress duplicate logs and avoid equivalent forced checkpoints after the first durable invalidation. Preserve the first invalidation. Test single and mixed sources, persistent bad data, a good fallback and pause. Report wire, accepted, wasted and verified bytes independently.

#### DD-11 · A cross-filesystem move can strand a torrent across two roots — observed

A two-file fixture moved from local storage to tmpfs. With 8 MiB free, both files arrived intact. With 96 KiB free and the 64 KiB file first, step three of six had committed before the 1 MiB file failed. The first file was only at the destination and the second only at the source. Both matched their original contents. The torrent was in error with the old save path and manual recovery required. Reversing the order left both at source. An existing destination blocked a same-volume move. An unrelated staging file triggered manual review and survived.

`rt-engine/engine.rs:10532–10587` appends a plan per file with no available-byte estimate. `rt-storage/plan.rs:158–222` schedules copy, rename and source removal per file. Cross-volume work can require source reads, destination writes, verification reads and temporary space. The qBittorrent move returned success at submission even for the later failure.

**Fix and prove.** Check space for the entire selection, reserve headroom, prepare and verify every destination before retiring any original, and journal the file identities and final switch. Provide explicit finish-or-restore recovery from a split. Test a full target and termination at each step, swapped staging files, collisions, missing source files and automatic incomplete-directory moves.


### P1 · Import, automation and ownership transfer

#### DD-12 · Direct migration can change a running target behind its back — observed

With an empty daemon running, a generic CLI import into its live configuration with `--apply --yes` exited successfully. SQLite contained the stopped row, passed a quick check and rejected a duplicate import. The running API continued to show zero rows until restart. The CLI and daemon disagreed about who owned the session. A separate `--stage` run correctly created a new stopped registration.

The migration dispatch precedes the daemon's ownership acquisition in `torrentngd/main.rs:382–385,468`. Compare `torrentngd/ownership.rs:18–70` with `torrentngd/migrate.rs:654–771`. Metainfo blobs are persisted before the database transaction, then fast-resume is written after the database commit in `rt-migrate/lib.rs:227–237`. Interruption can leave files or durable rows ahead of the other components. This interruption risk is from inspection. An in-progress source directory can also produce an apparently successful partial inventory. A scratch scan concurrent with metainfo generation imported 4,457 of the eventual 14,000 files. Those remaining files had not all been published when the scan began.

**Fix and prove.** Acquire the same session and selected-generation locks as startup before writing. Pin a stable source manifest, destination and configuration generation. Stage, validate and atomically publish or journal all three stores. Make retry reconcile a known operation without accepting unrelated duplicates. Refuse import into an active destination before creating files. Stop at each commit boundary and test deterministic recovery with a changing source, stale pointer and concurrent activation.

#### DD-13 · An import policy, a seed preview and permanent read-only ownership are different guarantees — source

The generic apply path can select `TrustHints`. Source safety checks can strengthen the policy. Imported database completion and active state can still derive from source flags and piece hints before `RequireVerification` changes fast-resume trust. Staging explicitly stops rows. See `torrentngd/migrate.rs:151,270–301,654–757` and `rt-migrate/lib.rs:227–237,436–503`. A stopped registration may later enter the ordinary writable engine. A valid source-side completion flag alone cannot authorize adoption.

`scripts/tng_library.py:477–576` checks exact paths, stamps, review identity, verification and paused readback. It can do a full preview, another full verification at confirmation and a daemon recheck. A subsequent start may pay the DD-08 cost again, potentially around four logical passes for v1. Confidence in this estimate is moderate. The helper's final 30 polls at 250 ms can return `start_requested_check_library`. An ambiguous start should be reconciled by hash, layout and state. Repeating the entire operation is unsafe. The helper cannot prevent another client from restarting.

**Fix and prove.** Keep adoption in a durable verify-only state through all restarts. Give review, verification and actual seed authority distinct receipts. Share verification only for a still-valid identity, include configured relocations, skipped files, pads and partially complete torrents, and require explicit approval for repair. Compare imported rows, actor state and wire behavior after a stale clean hint, a crashed source, tag-only changes, a remapped path and a changed byte.

#### DD-14 · A failed bulk command can already have changed the library — observed

The qBittorrent compatibility API received a metadata-only delete list with ordinary A, protected S, then ordinary Z. It returned HTTP 503 and an empty body. A was gone, S and Z remained, and both ordinary payloads survived. Protected resume, recheck and delete alone also returned 503, while a duplicate ordinary add of a protected hash returned 400 without creating a native blob. The refusal is useful. The generic error masks a permanent boundary and partial success. An unattended caller could repeat a destructive operation or believe that nothing happened.

`rt-api-qbit/handlers.rs:665–672,2049–2138,3051–3087` maps errors and iterates targets. Submission and job completion are distinct. See DD-04 and DD-11. The handler also intentionally refuses selected add options, including skip-checking, seed mode, automatic management and unsupported layouts (`:1801–1811`). Existing automation that assumes every qBittorrent option works needs qualification.

**Fix and prove.** Preflight the entire destructive set, preserve a result for every hash, return a permanent conflict for protected entries and expose job IDs and terminal results. Reconcile compatibility state after failure. Run mixed batches with the protected entry first, middle and last, a vanished hash, disconnect, duplicate retry and a failed asynchronous job. Test the actual downloader integrations with removals disabled first.

#### DD-15 · The protected catalog exceeds the supplied supervisor's capacity and format coverage — source and observed

The daemon accepted 14,000 synthetic registrations. The stage reader has a 16 MiB index limit and a 16,384-row limit. It accepts a constrained v1 layout rooted at `/seed` and rejects web seeds. Entries are retained under an append-oriented model. The worker's ability to verify hybrid or v2 data does not imply that the supplied Python controller or stage can activate it. See `engine/seed_stage.rs:52–149` and `scripts/seed_control/controller.py:28–89`. The controller expects a canonical v1 layout and a constrained HTTPS tracker configuration. An explicitly approved same-credential mirror pair uses the primary, with no automatic fallback.

In `scripts/seed_control/batch.py:127–141,164–221` the built-in path defaults to 30 sessions, permits up to 256 per supervisor, requires a qBittorrent primary and supports an approved paired rTorrent duplicate. The optional extension's capacity is unknown. Finished sessions still count in `len(sessions)`. A failed session can prevent admission of further fresh orders. An attempted order is renamed `.processed` even when rejected at capacity. A pending recovery item is popped before admission. Over-capacity work has no guaranteed retry in that loop.

**Fix and prove.** Produce a per-source eligibility inventory before stopping anything. Return explicit unsupported, queued, held, rejected and serving counts. Retain durable pending work with backpressure, release completed slots only after reconciliation and prove that every order has one final owner. Test 31 and 257 orders, supervisor restart at capacity, tracker failure, rTorrent-only sources, mixed layouts and the full deduplicated inventory. Count active independent tracker receipts and successful peer reads, never the number of displayed rows.

#### DD-16 · A paired handoff can leave a duplicate stopped or permit competing owners — source

The paired path records a marker and drains the rTorrent duplicate before the primary worker's verification and reservation. A later failure or crash can leave a stopped duplicate requiring manual reconciliation. The marker helps diagnosis. It does not roll the pair back as a unit. The stock controller can describe `stopped_sources` as inactive while the initial handoff confirmation still expects an active primary. Support for a fully stopped source through that adapter is uncertain, with moderate confidence. See `scripts/seed_control/batch.py:58–112`, `controller.py:122–125,158–225`, `sources.py:65–110,146–162` in the same directory and `rt-migrate/coordinator/journal.rs:160–184`.

The standalone controller checks native hash absence and metainfo and polls the source. The listener renews a five-second lease after checks nominally every two seconds. This leaves a window if an old client, watchdog or automation resumes independently. Hash absence does not exclude a different hash using the same file. The stock local qBittorrent request path also depends on the host integration for access. Qualify authenticated access without weakening the source service.

**Fix and prove.** Preverify both owners and reserve every physical mapping before the first stop. Persist original states and receipts for both, including already-stopped entries. Enforce a single owner across auto-start, watchdogs and rollback. If target withdrawal is uncertain, hold the pair for review. Inject a failure after each stop, before and after announce, at lease expiry and across supervisor reboot. Require exactly one active owner or a clearly reported hold and unchanged bytes throughout.

### P1 · Capacity, disk and network budgets

#### DD-17 · Default memory admission repeatedly rejected fresh adds far below the catalog size — observed

Two independent optimized runs used six concurrent add callers and 512 unique private single-file seeds. Each payload was 64 KiB with one piece, present and complete. Both runs accepted 505 and rejected seven with HTTP 400. Each log showed seven add-command allocation failures, 178 disabled tracker peer caches and four metadata-upload admission warnings. A denied allocation requested 65,646 bytes for 110 bytes of metainfo. These were application budget decisions. The process still had roughly 53 MiB resident at sampling.

A separate controlled run with only the test metadata budget changed from 32 to 64 MiB admitted all 512. This isolates the resource class for these fixtures. Larger real torrents may consume considerably more.

After a cold restart, the same seven previously rejected files added successfully. With all 512 shown as uploading, two attempts to resume all returned empty HTTP 503 after about 26 and 16 seconds. The second added another 33,095,680 backend read bytes. This reinforces DD-08 and DD-14. The exact reason for those two 503 responses was not exposed.

The default 32 MiB metadata budget covers both persistent actor reservations and transient parsing. Even a tiny active v1 torrent starts with a 64 KiB metadata estimate plus variable costs. See `rt-config/lib.rs:603–616`, `rt-engine/torrent_task.rs:270,329–353,1336–1358,3555–3569`, `rt-engine/engine.rs:1225–1276,1791–1813`, `engine/handle.rs:133` and `engine/lifecycle.rs:183–202`. Actual thresholds vary with files, trackers, piece count, concurrency and dormant state. Use the 505 count only for this fixture.

**Fix and prove.** Reserve parser headroom, transparently queue admission, shed optional caches first and expose a retryable resource reason and per-class usage. Count active, dormant, pending and rejected rows separately. Verify bounded memory and eventual progress with realistic file trees and synchronized wakes. Do not remove the governor or raise it blindly.

#### DD-18 · The protected worker scales with file count even for small reads — observed and source

A debug worker on a read-only bind returned the correct 2 MiB through 128 serialized 16 KiB requests for all three layouts. The harness used worker pipes with simulated coordinator decisions. It excluded a real tracker and peer sockets.

| Files in 2 MiB | Time to ready | Mean generation check | Request loop |
| ---: | ---: | ---: | ---: |
| 1 | 0.34 s | 1.65 ms | 0.35 s |
| 128 | 0.62 s | 7.99 ms | 1.37 s |
| 512 | 1.73 s | 10.46 ms | 3.03 s |

In `rt-engine/seed_only.rs:122–160,182–241` restart performs full verification. Each serving request checks journal authority twice. The journal loads the serialized row containing the proof (`rt-migrate/coordinator/journal.rs:249–256`). Each non-pad region opens and validates the file before and after a read, and a generation sweep opens every file (`rt-migrate/coordinator/mod.rs:52–76,127–132`). Hexadecimal text and a per-session lock serialize the worker exchange in `scripts/seed_control/controller.py:127–139,228–250` and `rt-engine/bin/seed_worker/mod.rs:141–174`. The timings include file-boundary effects and do not isolate one cause. Absolute production throughput is unknown.

**Fix and prove.** Keep read-only enforcement and both authority checks. Use a compact, revocable generation identifier on the hot path, bounded descriptor reuse with path and mount revalidation, a bounded binary transport and storage-aware startup scheduling. Measure optimized single/multifile throughput, journal reads, opens, metadata RPCs, CPU and lease misses under concurrency. Repeat late corruption, mount replacement and withdrawal during every optimization.

#### DD-19 · Supervisor traffic bypasses native transfer controls and can temporarily lose service — source

The protected controller handles tracker DNS, TCP/TLS and peer writes itself. Its listener accepts inbound TCP, advertises `numwant=0` and has 12 slots per listener plus a shared hub cap of 48. A blocked inbound port can therefore leave successful announcements with no usable upload path. The raw worker's isolated network namespace does not cover sockets opened by its parent. The native daemon's rate tree and VPN setting cannot govern that Python path by themselves.

The same service loop performs lease checks and synchronous announces. A 12-second socket timeout can outlast the five-second lease before allowing for DNS, filesystem latency or source API checks. The listener checks expiry before sending, which appropriately favors safety, but can create service gaps. See `scripts/seed_control/transport.py:35–61,75–154,159–214`, `controller.py:155–162,228–250` and `batch.py:58–85` in that directory.

**Fix and prove.** Enforce an aggregate upload limit and protected routing for every participating process, including DNS, and test externally initiated reachability. Separate cancellable tracker I/O from timely lease checks without extending stale authority. Test a slow tracker, lost ownership, unavailable source API, tunnel drop, IPv4/IPv6, full slots and reconnection. Verify no unauthorized packets, no duplicate ownership and measured aggregate rates.

#### DD-20 · Private discovery depends on how the torrent is added — source

DHT defaults on. A known private metainfo add skips registration. An active magnet can register the wire hash before the private flag is available, then unregister after private metadata arrives. The earlier lookup cannot be withdrawn. See `engine/lifecycle.rs:331–334,489–508,912–917`. This is a privacy risk for unknown magnets under a strict private-tracker policy. The loopback probes used DHT disabled. Public discovery was not measured.

Native defaults include 200 global peer slots, zero upload and download limits (unlimited), HTTP, HTTPS and UDP trackers, and HTTP and HTTPS web seeds. Loopback, private and link-local destinations are disallowed by default. The tests explicitly allowed loopback and disabled DHT. See `rt-config/lib.rs:562–662` and `rt-engine/network_budget.rs:98–155`. On Linux the native VPN-interface setting fails startup and directs the operator to a guarded service (`torrentngd/main.rs:425–465`). A configured interface name alone does not establish Linux routing. Neither a routing leak nor end-to-end enforcement was measured.

**Fix and prove.** Offer an explicit private-only profile that suppresses public discovery while metadata is unknown and reports unsupported magnets. Use the original trusted metainfo and verify tracker identity and transport. Test DNS, peer discovery, tracker, web seed, proxy and worker paths with packet counters in an isolated network. Include a reboot and delayed tunnel readiness. Keep explicit bandwidth limits below the measured available link capacity for the pilot.

#### DD-21 · Protected registrations disappear when the launch environment changes — observed and source

In one optimized daemon session, the protected index showed one paused seed and correctly refused an ordinary add of the same hash. Restarting the same session without `TNG_SEED_STAGE` and `TNG_SEED_STATUS` showed an empty list. An ordinary add of that hash was then accepted and became an uploading native torrent. Restoring the original stage setting on the next launch failed startup with “migration conflicts with existing torrent”. This was an isolated catalog and matching ordinary file. No real source or duplicate tracker session ran.

`engine/seed_stage.rs:234–265` treats an absent environment variable as no catalog. The stock Linux guard constructs an explicit child environment that omits both variables (`scripts/tng_guard.py:248–257,385–396`). This integration gap matters if the same daemon is intended to provide both features. [The migration plan](SEED_MIGRATION_PLAN.md#protected-batch-registrations) recommends a separate projection without payload access. Keep that separation. A worker has its own journal and checks. The daemon cannot rely on those checks to reject a conflicting ordinary registration.

**Fix and prove.** Persist a required catalog identity for a participating session, check it before enabling mutations, and support explicit guarded reporting configuration with read-only catalog access. Require intentional reconciliation to detach it. Exercise service-manager restart, missing environment, absent mount, stale lease, invalid digest and simultaneous native add. Verify a missing catalog cannot silently make an owned hash available and recovery preserves the original registration.

#### DD-22 · A completed download can have weaker durability than the status implies — source

Checkpoint durability and the completion gate are enabled by default. General read-back verification at completion defaults off. Host crash handling uses a recent 24-hour window, on-unclean structural audit and weak-mount escalation. The v1 completion gate retries a failed barrier but permits a persisted checkpoint with an unsupported barrier. Pure v2 also permits completion without that barrier when unsupported. See `rt-config/lib.rs:299–314`, `rt-engine/torrent_task.rs:1102–1109,7089–7144,7596–7642` and `rt-engine/torrent_task_v2.rs:2552–2574`.

Unsupported sync is an explicit best-effort policy. It can matter when a media manager moves a completed file or a user retires the original immediately. The process-kill tests below do not simulate power loss, controller cache loss or a remote server acknowledging an unstable write. The probability of actual loss on the target hardware is unknown.

**Fix and prove.** Expose durability per location and per completion event. Offer a strict policy that holds unsupported or uncertain destinations out of downstream automation. Retain recent-write evidence through recovery, and avoid declaring repaired data safe until the required checks pass. Inject failed, unsupported and late barriers independently, then qualify real storage using expendable files, including a power interruption at the last piece, checkpoint, move and completion notification.

#### DD-23 · A tracker can receive requests while the daemon rejects its replies — observed

Two local HTTP trackers returned the same bencoded dictionary with interval 9, minimum interval 9 and empty compact peers. Appending CRLF to one response caused “trailing data after value” for its start and stop. The clean tracker renewed. Both torrents could still appear as uploading. This confirms one compatibility case related to [issue 279](https://github.com/snapetech-org/TorrentNG/issues/279). The affected share of real trackers is unknown. An unsuccessful parse also leaves uncertainty about what the remote tracker recorded.

`rt-tracker/response.rs:26–31` uses the general strict decoder (`rt-bencode/decode.rs:66,302`). Unsorted dictionaries and duplicate keys need separate tests. Keep metainfo decoding strict.

**Fix and prove.** Handle a tightly bounded trailing whitespace suffix in the tracker-response layer only. Retain allocation limits and reject duplicate keys, truncated messages, second values and ambiguous trailing data. Preserve the original info bytes. Test HTTP and UDP behavior separately, verify the recorded next announce and show persistent rejection clearly in the UI.

### P2 · Operating costs, limits and diagnostics

#### DD-24 · Protected catalog polling creates idle work proportional to the entire catalog — observed and source

With an unchanged 2,688,001-byte index, status reporting enabled and no real workers, the optimized daemon accumulated 26,880,780 bytes of process read calls in ten idle seconds, about ten complete index reads. It used 0.613 CPU seconds. Kernel-accounted storage reads and writes were both zero during that interval. Cached logical reads can still cost CPU and metadata operations, particularly on a remote filesystem. The ordinary stopped catalog was far quieter. See the measurements below.

`rt-engine/engine.rs:2460–2503` calls `engine/seed_stage.rs:52–60,234–265,283–333` every second. The stage reads the whole index before comparing it. With status configured it walks every registration under the registry write lock. Separately `scripts/seed_control/batch.py:20–32,192–221` writes a temporary status file, syncs, replaces and syncs the directory about once a second even with no activity. A perfectly regular one-second loop would publish 86,400 times per day. Physical write amplification was not measured. The daemon-only idle test excluded the publisher.

**Fix and prove.** Keep durable ownership transitions and short fail-closed leases. Separate transient liveness from durable receipts, use a trusted cheap version indicator, process changed rows and expirations, and avoid scanning or locking the entire registry for each heartbeat. Measure both processes, filesystem metadata traffic, sync latency and UI latency. Test stale leases, atomic index replacement, time drift and supervisor death.

#### DD-25 · Full compatibility polling can dominate control traffic — observed

For 14,000 ordinary stopped entries, one full compatibility info response was 15,078,001 bytes. A client repeating this every five seconds would request approximately 24.1 Mbit/s of uncompressed response bodies, or 260.5 GB/day in decimal units. This is conditional arithmetic for one polling client. On the same host this stays on loopback. Compression, fields, paths and incremental sync change the result substantially. It is not measured WAN or peer traffic.

The native API defaults to 200 rows with a 5,000 cap (`rt-api-native/handlers.rs:719–792`). The WebUI uses pages of 200, a 20-second list refresh and up to 128 visible live rows every 2.5 seconds, with hidden-view suppression for live stats (`webui/src/hooks/useTorrents.ts:5–83`). Multiple loaded pages, reconnects or frequent invalidations still deserve measurement.

**Fix and prove.** Prefer paging, filtering, incremental sync with retained revision IDs and bounded refresh. Expose bytes and latency per route. Test desktop, mobile and actual media-manager clients through reconnect and a busy library. Confirm a full sync is infrequent and page traversal has no missing or repeated hashes.

#### DD-26 · Storage totals can go backwards inside one daemon process — observed

In DD-07, `torrentng_storage_backend_bytes_read_total` went from 4,194,304 to 0, then 2,097,152 and back to 0 across changes in live actors. A dashboard can misread an actor demotion as a reset and report incorrect rates. Registry state, operating-system process counters and backend metrics describe different things.

`engine/read_model.rs:109–131` collects bounded live task channels. `rt-engine/engine.rs:9648–9729` builds a snapshot from responses, including paths where a task does not respond. Prior retired totals cannot be inferred from a later zero.

**Fix and prove.** Maintain lifetime byte and operation counters at storage-service scope with explicit restart identity. Publish live gauges, sample age and coverage separately. Reconcile a scripted sequence of promote, pause, resume, timeout and demote against independent I/O records. Require monotonic lifetime totals for a fixed process.

#### DD-27 · Sequential read-ahead exceeded its own byte allowance once — observed, cause unknown

The parallel Rust workspace run failed `storage_peer_read_readahead_reduces_backend_reads_for_adjacent_blocks` at `crates/rt-metrics/tests/scale.rs:681–735`. For 524,288 useful bytes it counted 789,824 backend bytes against an upper bound of 540,672. The returned data assertions passed. Three isolated retries, 48 additional runs with up to six test processes in parallel, and a serial rerun of the scale target passed. The original failure remains open. Neither persistent excess reads nor a specific cause was established.

**Fix and prove.** Capture per-request ranges, outstanding prefetch, cache turnover, file generation and timing on failure. Repeat under mixed storage workload and memory pressure. Preserve both the useful-byte allowance and the read-operation reduction. Do not make the test pass by simply raising the threshold.

#### DD-28 · A scheduled rate can raise the configured speed and the API can omit the effective fallback — observed

On the optimized native path with a 256 KiB/s upload setting, a temporary download-only schedule showed upload limit zero in both APIs. A verified 2 MiB upload took 7.85 seconds, consistent with the configured fallback. A timer specifying 1,024 KiB/s upload with the same base configuration transferred the same 2 MiB in 1.98 seconds. The timer could raise an operator's assumed ceiling. The zero-upload timer expired and the alternate mode cleared in the first test.

`torrentngd/automation.rs:220–246,573–620` combines scheduled values and stores the previous API settings. `rt-engine/engine.rs:5887–5904` chooses a positive active override in place of the base value. This is policy precedence, with predictable behavior once understood.

**Fix and prove.** Show base, requested, effective and binding limits separately. Offer an explicit hard ceiling independent of schedules, and test overrides above and below it, overlap, expiry, operator edits and restart. Until then keep every positive scheduled value within the desired budget and count the separate path in DD-19.

#### DD-29 · Oversized watch folders stop unattended intake — observed

The optimized daemon with one valid metainfo file and 4,096 unrelated empty files emitted a generic job-review warning and imported nothing across multiple scans. Removing one unrelated file brought the directory to 4,096 entries. After two stable scans the torrent arrived paused. The directory cap is documented. All entries count before filtering. A watch folder cannot safely stand in for a mass migration.

`torrentngd/automation.rs:641–729,789–850` walks the directory, checks size and time across scans and reads stable metainfo before looking up its receipt. The limit is 32 new attempts per scan. Retaining many processed files can therefore keep generating reads. The ledger and deliberate review of uncertain submissions are useful protections.

**Fix and prove.** Report the observed count, limit and reason in job status. Provide bounded incremental discovery and an explicit processed-input retention policy. Keep independent receipts and revalidate changed files. Test a 4,097-entry directory, overflow recovery, duplicate hash under new metainfo, partial arrival, a failed job and restart. Use stable source snapshots for migration.

## Measurements for capacity planning

### Native payload traffic and I/O

Linux x86-64, Rust 1.101.0, Python 3.12.16, locked workspace dependencies. The optimized daemon was built with `cargo build --locked --release -p torrentngd`. Development tests used the same Rust sources. Test sessions were separate temporary trees with loopback API access, generated credentials, DHT off and synthetic private torrents. Local HTTP tests permitted loopback egress. No public swarm traffic was needed. Some runs shared the machine with other work. The figures are observations from this host, with low confidence for predicting another system's latency.

“Backend read” measures data requested from storage, including cached data. Linux `/proc/PID/io` read and write bytes measure process-attributed storage I/O. The latter include state, logs and filesystem effects. They do not measure SSD wear, remote server writes or payload mutation directly. Process `rchar` includes cached reads and non-file sources. RSS and descriptor counts are point samples. An idle interval of seconds cannot establish a daily write total.

| Optimized native experiment | Observed result | Interpretation |
| --- | --- | --- |
| Correct 32 MiB existing seed | 32 MiB backend read on add, 32 MiB on each of two resumes and 32 MiB on recheck | Four passes before a peer transfer, including a redundant resume. Pause itself added zero. |
| Sequential 32 MiB to loopback peer | 34,209,792 backend bytes, digest correct | About 1.95% extra bytes in this run. |
| Random 32 MiB to loopback peer | 33,554,432 backend bytes, digest correct | No extra backend bytes in this run. Random accesses may still incur many seeks. |
| Single native seed idle 12 s | 0 storage read or write bytes, 0.100 CPU s | No short-interval payload churn detected without peers or trackers. |
| Native upload limit 1 MiB/s | Verified 6 MiB in 5.92 s | The single-connection cap was effective here. Protocol overhead, external workers and competing clients need separate budgets. |
| 505 successful seeds from 512 attempts, six callers, repeated twice | 33,095,680 backend bytes read in each run, 81,895,424–81,997,824 process write bytes while adding | Already present data with tiny metainfo still incurs considerable per-torrent state activity. Do not scale the byte ratio by real payload size. |
| Same 505 active seeds idle 12 s | 525 open descriptors, about 52–53 MiB RSS, 1.34–2.55 CPU s, zero process storage reads and 4 KiB writes | About 11–21% of one core in this short window even without tracker or peer traffic. These actors had not yet aged out. |
| Clean restart, 505 cold seeds | About 18 MiB RSS, 20 descriptors, zero backend payload bytes on initial sample | Cheap status restoration. All 505 listed as uploading. |
| Bulk resume after clean restart | About 15–18 s per API call, 33,095,680 backend read bytes and 81,788,928–81,838,080 process write bytes including four seconds of settling | A bulk resume can perform real and expensive work on a seemingly healthy library. |
| Kill after bulk work had settled and restart | Both optimized runs restored 505 uploading rows without a payload read at sampling | A process exit with retained page cache is a much narrower test than NAS or power loss. |

The ordinary storage defaults are two I/O workers, one hash worker, queues of 256, a 512-file pool, sequential-only 512 KiB read-ahead and an 8 MiB / 64-entry peer-read cache. The 512 MiB resource-governor setting is not a process RSS guarantee. These are configuration values, not advice to increase all of them. Under high file counts, measure open-file limits, dirty pages, cache eviction, metadata latency, disk queueing and per-pool concurrency.

A simultaneous wake also faces a cap of 256 due-tracker candidates per five-second tier tick, four promotion workers and bounded pending actions (`rt-engine/engine.rs:251–256,1106–1107,2460–2503` and `engine/lifecycle.rs:2722–2807`). If all 14,000 were dormant and due together this would require at least 55 candidate batches, before any retries or full reads. Normal deadline spreading helps. The estimate assumes a synchronized wake. Actual delays are unknown.

### Two separate 14,000-entry tests

The same unique, one-byte private v1 descriptions were used in a stable ordinary generic import and a protected catalog. The ordinary import had no resume files or payloads and produced 14,000 stopped rows, 14,000 metainfo blobs and a successful SQLite quick check in about 48 seconds. The protected view had a synthetic status file. Neither test involved 14,000 live swarms. API response figures below are uncompressed bytes. Path lengths and field values affect them.

| Optimized daemon | Ordinary staged session | Protected reporting view |
| --- | ---: | ---: |
| API ready after launch | 0.76 s | 0.69 s |
| RSS at first sample | 34.2 MiB | 39.4 MiB |
| RSS after list calls | 71.9 MiB | 83.4 MiB |
| Native first 200 | 67,445 | 62,045 |
| Compatibility first 200 | 215,401 | 190,601 |
| Compatibility full list | 15,078,001 | 13,342,004 |
| Compatibility initial sync, revision zero | 15,680,588 | 13,944,591 |
| Native offset 10,000 with requested limit 5,000 | Correct final 4,000 rows | Correct final 4,000 rows |
| Idle process CPU | 0.041 s in 12 s | 0.613 s in 10 s |
| Idle process read characters | 0 | 26,880,780 |
| Idle kernel-accounted storage reads / writes | 0 / 0 | 0 / 0 |

**Practical interpretation.** Keeping many stopped records is feasible in these fixtures. The risk is what happens when the records start real work, when automation retries and when the same paths belong to more than one client. No controlled comparison against the existing qBittorrent or rTorrent instances was made. There is no basis here to promise lower total CPU, disk wear or upstream traffic on the actual host.

## Verification record

| Check | Result |
| --- | --- |
| `cargo test --locked --workspace --no-fail-fast` | 2,654 passed, 1 failed, 13 ignored. The failure was DD-27. This run was not green. |
| Isolated read-ahead and serial scale reruns | 51 isolated executions passed overall. Serial scale target 22 passed and 2 ignored. No change made to test thresholds. |
| `python3 -B -m unittest discover -s scripts -p 'test_tng_*.py'` with a built daemon, libtorrent and defusedxml available | 89 ran, 83 passed, 6 skipped. Includes library and operator tooling. |
| Seed controller tests on updated source | 13 passed. External source adapters, private tracker accounts and supervisor upgrade were not exercised live. |
| Additional opt-in storage tests on a disposable local filesystem | 64 × 1 MiB move/import/delete executor passed. Seven benchmark test entries returned success, including one HDD-specific case that explicitly skipped its work because the device profile was unknown. |
| Storage backend behavior | Automatic selection fell back to positioned reads because io_uring worker startup was denied. A 256 MiB stream round trip passed. Adjacent 4,096 × 16 KiB reads used 133 backend reads, versus 4,096 for shuffled reads. A separate 4,096-piece recheck reported all valid. |
| Isolated `immutable_upload_and_late_corruption` | Passed with real read-only bind and external mutation for v1, hybrid and pure v2. The worker fixture used user and PID isolation. The full production network namespace setup was unavailable here. |
| Custom probes | Real daemon API, native peer transfers, loopback HTTP ranges and trackers, volume and full-disk tests, read-only workers, mixed operations, cold restart, process kill, timers, watches and both catalogs. Custom harnesses and generated fixtures stayed outside the repository. |

The additional checks are separate from the first run's counts. The 100,000-row tests remained skipped. The 14,000-entry probes ran separately. Real HDD seek behavior, io_uring, sustained 24-hour writes, NAS disconnect and power loss, real source-account rollback, external trackers, tunnel transitions, graphical desktop clients, Windows and macOS remain unqualified. The ordinary destructive probes targeted v1. Hybrid and pure v2 have automated coverage and passed the protected late-corruption check. Equivalent ordinary failure behavior in each format remains to be measured.

### Reproduction protocol for fixes

1. Use an isolated disposable daemon, separate local session, generated private metainfo, DHT disabled, no external tracker and a fresh token. Restrict test traffic to a local fixture. Record initial digests, identities, volume, lengths, timestamps, free space and source state. Never use live exports or link a fixture to real data.
2. For DD-01 to DD-03, generate independent 64 KiB byte patterns A, B and C. Place A at the exact target name. Give A and B distinct info hashes. Serve HTTP 206 responses honoring each requested range of B, then repeat with C under B's expected hashes. Count body bytes independently. Check every affected path and alias before recheck, request A with a peer and compare its downloaded bytes with A. Repeat after replacing an offline root. Use disposable tmpfs for DD-09 and DD-11.
3. For DD-04 to DD-08, snapshot both APIs and actual file contents before and after changes. Include one run with defaults and one with tiering disabled to separate cold status from active service. Use the local peer in `scripts/native_seed_cpu_ram_probe.py` for independent transfer digests. For tracker tests record raw events and times at the receiver, using the short thresholds in DD-07 only to accelerate transitions.
4. For migration and jobs, compare the source manifest, target files, SQLite rows, fast-resume, both APIs, tracker records and live processes. Stage into a fresh destination. Inject interruptions on either side of each acknowledgement. Keep unverified actions held. Record operations that succeeded before a failed bulk response.
5. For scale, compare active adds with a stopped catalog, a protected view and verified workers separately. Repeat with representative real-world file counts, many trackers, overlapping identities, an empty cache, a competing media stream and rate limits. Sample both daemon and supervisor CPU, RSS, handles, logical I/O, device I/O, filesystem RPCs, queue latency, retries, accepted bytes, wasted bytes and independent network totals. Measure idle, normal seeding, restart and outages independently.

## Recommended order of work

These are proposed acceptance criteria for adopting this installation. They do not change routine project release policy.

| Order | Work | Evidence required before proceeding |
| --- | --- | --- |
| 1 | Protect originals and peers. DD-01–06 and DD-21 | Independent digests and identities unchanged on every failure, no writes or repair requests without approval, no stale bytes uploaded, no deletion of a replacement, no loss of the ownership boundary on restart. |
| 2 | Bound failures and make operations recoverable. DD-09–14, DD-16 and DD-22 | Terminal storage failures stop new demand, bad sources have bounded retries, staged imports reconcile exactly, moves recover deterministically and destructive batch outcomes are known per hash. |
| 3 | Keep seeds available. DD-07–08, DD-15 and DD-17–20, DD-23 | A dormant seed stays reachable and credited without repeated full checks. An independent ledger confirms exactly one owner per eligible swarm. Unsupported formats and overload remain visible and queued or held. |
| 4 | Establish operating budgets. DD-24–29 plus DD-08–10 and DD-17–19 | On the intended host, compare like-for-like against the current clients. Demonstrate bounded API traffic, no unexpected full payload reads, no growing queue or handle count, acceptable playback latency, stable rate limits and a reconciled disk-write budget. |

### Advice for the existing library

- Keep qBittorrent and rTorrent authoritative. Use the [read-only migration inventory](SEED_MIGRATION_PLAN.md) against stable snapshots and separately reconcile current live state. Inventory all three clients, including pending magnets, renamed files, skipped files and alternate roots. Group by full swarm identity **and** underlying physical files. One hash can have alternate locations. Different hashes can share bytes.
- Keep an independent, restore-tested backup of registrations, metainfo, paths and resume state. A session backup cannot restore rewritten payload bytes. For any writable trial use independent expendable data or an isolated snapshot with tested recovery and sufficient space. A hardlink is the same file. Keep the original paths outside the trial daemon's writable namespace.
- For a pilot today, use a separate empty session, a separate download root, exact metainfo, explicit transfer limits and no watch, move, delete, media-manager cleanup or bulk resume. Keep state local, verify volume markers and restrict the management API. Do not point the ordinary client at production data to “see if it checks out”.
- After the safety work passes, start with one representative seed per source sequentially, including a paired duplicate and a different-hash shared file as distinct cases. Check actual tracker activity, independent peer bytes, source state, move recovery and two cold starts. Proceed in measured batches only when eligible rows and worker capacity reconcile. Limit full verification to one stream per physical pool initially. Compare a full day of representative service with the baseline before expanding.
- If an anomaly occurs, suspend new work and automation, isolate the target's network and writes, preserve logs and manifests, compare actual digests and establish that the target has withdrawn before restarting the original owner. Avoid delete-with-files, automatic repair or a second import as a recovery shortcut. Reconcile split moves per file. If ownership or contents remain uncertain, hold that group.

**Bottom line.** Confidence is high that ordinary writable adoption currently violates the preservation requirement. Confidence is moderate that repeated verification, protected-worker metadata work and state updates will dominate some high-count deployments. Actual device wear, upstream utilization and long-term availability on this installation remain unknown. Fast startup, correct healthy transfers and lightweight stopped catalogs are useful results. None compensates for the reproduced overwrite and invalid upload.
