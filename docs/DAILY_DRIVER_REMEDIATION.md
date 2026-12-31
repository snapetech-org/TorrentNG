# Existing-library migration and daily-driver fixes

31 December 2026 · Follow-up to the [29-finding audit](DAILY_DRIVER_AUDIT_2026-12-31.md)

**Keep bulk migration stopped during the upgrade.** A source update cannot protect a running older binary or recover bytes it has already changed. Use a dedicated verify-only session for existing data. Confidence is high in the tested local protections, moderate in a small monitored cutover on matching Linux filesystems and unknown for untested storage, tracker or network environments.

## Upgrade an in-progress migration

1. Pause new orders, automatic starts and external movers. Quiesce the old target and its supervisor. Retain the original qBittorrent and rTorrent registrations, metainfo, resume state, target session, configuration, stage, worker journals and handoff records. Snapshot the payload and compare anything already touched against a known-good source. Never start the original while the target is serving the same hash.
2. Build the current main revision with `cargo build --release --locked -p torrentngd`. Replace the **actual service binary** while stopped. A source checkout, a WebUI update or an old container image does not update the daemon. If using the protected supervisor, also build `cargo build --release --locked -p rt-engine --bin tng-seed-worker` and update the deployed scripts and adjacent worker together. Preserve any existing mount, interface, authentication and service restrictions.
3. Add `verify_only = true` **inside the existing** `[storage]` section of the daemon TOML. New CLI `--stage` configs set it automatically. It is off by default for ordinary download sessions. The setting applies to the entire daemon. Use a separate writable session and separate root for new downloads. Give the migration daemon a read-only view of the original payload when possible. Keep its own session and journal writable and separate.
4. Confirm the mounted volume, paths and file identities from the daemon's own namespace. Preserve `TNG_SEED_STAGE` and `TNG_SEED_STATUS` for protected catalogs. If startup refuses changed or missing catalog data, recover the original mapping. Do not delete the pin or ownership receipts to bypass the check. Resolve interrupted storage jobs against the snapshot before continuing.
5. Start the patched service with automatic intake disabled. Verify its executable and loaded config. For an initial check, use a disposable missing-file add. Verify-only mode must refuse it without creating payload. Use one complete torrent with an exact mapping. Stop all matching source owners, including duplicates, before enabling target traffic. Use a paused full recheck and confirm the intended files, zero remaining bytes, expected tracker and exactly one serving owner. Confirm the same facts after a restart before increasing batch size. Each full recheck can read the entire payload.
6. Hold on an unknown owner, missing mount, wrong hash, unexpected download, new file, file change or ambiguous tracker state. Preserve the diagnostic and reconcile the original data. To roll back, fully withdraw the target and confirm its worker is gone. Resume only the intended original owner from verified data. Reverting to an older binary on a writable library removes the new protections.

A changed legacy seed can now appear in error until explicitly reverified. A partial download from a version without file ownership records may require a new empty destination or a reviewed recovery on a separate copy. Do not point multiple clients at a writable tree to work around this. The selective recovery flag in the native add API is intended for prepared copies with absent siblings. It never grants permission to overwrite an existing sibling.

## Finding-by-finding status

The IDs refer to the original observations. A mitigation bounds a failure mode without claiming universal coverage. All throughput and scale figures below are synthetic local results.

| ID | Change and evidence | Remaining condition |
| --- | --- | --- |
| DD-01 | Native tasks bind a per-registration file map. New downloads use exclusive creation and check the open file against the recorded generation. Overlapping adds and hardlink tests preserved the original. | Keep independently writable clients separated. External changes during a system call cannot be fenced by metadata checks alone. |
| DD-02 | Existing files start without repair rights. Incomplete checks hold the transfer. Wrong and oversized originals survived the web-seed probe unchanged with zero payload fetched. | Inspect an error before retrying. A failed check grants no repair authority. |
| DD-03 | Verify-only admission refuses missing payloads. Previous grants check the storage anchor. The missing-volume fixture created no replacement download. | An empty ordinary download root is still a valid new destination. Require an independent mount check. |
| DD-04 | Verify-only blocks deletion. Normal deletion checks the verified mapping, other owners and queued targets. Swapped, shared and unverified deletes failed. A unique verified control succeeded. | A registration-only removal still changes catalog state. Keep file deletion disabled on original data. |
| DD-05 | Restore checks known seed generations. Verify-only also holds legacy active entries without proof. Migration clears imported piece validity and completion before publishing stopped rows. | Normal sessions can show legacy status before first verification. Metadata identity cannot detect every possible storage fault. |
| DD-06 | Fast-resume trust requires an unchanged verified generation. Guarded reads also check cached or scattered data. The first failed generation check refuses the block immediately. The next tracker tick withdraws a changed live seed, shuts down its peers and reports error. The 1 MiB control served correctly before mutation, refused the changed bytes and recovered only after restoration and recheck. | Unix uses device, inode, timestamps, size and link count. Other platforms have weaker identity information. |
| DD-07 | Tracked idle seeds keep their actor to avoid sending a premature stopped announce. Loopback renewals continued. | Budget memory and tracker traffic for retained actors. |
| DD-08 | Repeated start on an enabled seed is idempotent. Unchanged verified payloads can reuse their proof. A 32 MiB control avoided a redundant payload scan on resume. | Explicit recheck, initial verification and changed generations still incur reads. |
| DD-09 | Persistent write failures hold the transfer in error. Full and read-only destination tests stopped. A pause on a failed transfer preserves its diagnostic. | Pending I/O can finish. Correct the device fault before retry. |
| DD-10 | Existing originals never enter automatic repair. The v1 transfer path stops after three consecutive integrity failures, with reset on verified progress. A corrupt HTTP source sent 96 KiB for a fresh 64 KiB download and then stopped. The existing-file control fetched zero bytes. | This is not a global bandwidth quota. Set limits for fresh downloads. |
| DD-11 | Cross-volume planning checks aggregate space per target volume. File retirement follows copy, verification and publication of the destination set. A full-target probe kept both sources. | Cross-volume publication is not atomic. After interruption inspect both locations and the job journal. |
| DD-12 | Direct import refuses a live target, requires fresh hashes, retains stopped state and publishes the DB after blobs and resume data. Matching blobs are reusable. | Interrupted preparation may leave sidecars. Check the mapping before retrying. |
| DD-13 | Verify-only mode blocks download authority, magnets, moves and payload deletion. New CLI stages enable it. Preview and verification remain separate checks. | Existing configurations need the explicit setting. Preview, confirmation and recheck can each read data. |
| DD-14 | Compatibility batch preflight checks protected and unknown hashes, active jobs and shared paths. Payload removal also checks verification receipts for every selected torrent. Protected controls returned HTTP 409. | Runtime failures after dispatch can still yield partial completion. Read back each hash and job. |
| DD-15 | The supervisor keeps excess orders queued, distinguishes held work, reaps finished sessions, reports queue status and accepts approved rTorrent primaries. | The built-in protected controller remains constrained to supported v1 layouts, 30 sessions by default and 256 maximum per instance. A 14,000-row catalog is not a 14,000-worker test. Use native verify-only mode for supported hybrid and v2 seeds. |
| DD-16 | Verify and reserve before source drain. Check paired file identity and persist each stop phase. Ambiguous handoffs are held. | An external restart can race a lease check. Disable competing automation. Reconcile both owners before any manual restart. |
| DD-17 | The default metadata budget increased from 32 to 64 MiB. The 512-add fixture admitted and restored 512 entries. | Existing explicit caps still apply. Memory depends on metainfo, actors and peers. Admit in batches. |
| DD-18 | Protected reads reuse the matching proof until the journal change token changes. The local 2 MiB, 512-file fixture took about 0.27 s, previously 3.03 s. | Full verification, file identities and journal changes still cost work. |
| DD-19 | The supervisor renews trackers independently of the ownership lease, shares an optional upload budget and can bind its listener and tracker sockets to a Linux interface. | Worker and daemon budgets are separate. Verify routing on the real host. |
| DD-20 | Optional private-only sessions reject public metainfo and unresolved magnets, disable DHT and PEX and reject incompatible restored rows. | Only use this option for an exclusively private session with original metainfo. |
| DD-21 | A session receipt pins protected registrations across restarts. The guard passes through stage and status paths. | Pinning starts after a successful load with this build. Check the original environment on first upgrade. |
| DD-22 | Strict durability holds completion when the required barrier is unsupported on v1 and v2. | Checkpoint mode remains the default. Device or remote server power-loss behaviour needs a separate test. |
| DD-23 | The bounded HTTP tracker parser accepts a dictionary with trailing CRLF. Loopback renewals passed. | This does not guarantee acceptance by a specific private tracker. |
| DD-24 | Stage polling checks file generations, updates changed leases and publishes transient status without durable journal syncs. A 14,000-entry catalog used 770 bytes of process reads and zero process-attributed disk bytes in 10 idle seconds. | Changes trigger work. Active service, remote mounts and a cold start have different costs. |
| DD-25 | An optional compatibility list ceiling rejects excess matches with HTTP 413. A 500-row cap rejected the full 14,000-row list and accepted a 200-row page. | Full initial sync still returned about 14 MB. Retain the sync cursor, filter hashes or page results. Test older clients before enabling the cap. |
| DD-26 | Backend read counters now accumulate across scheduler lifetimes. | Process restart resets them. Logical backend bytes differ from physical media I/O. |
| DD-27 | Adaptive sequential read-ahead avoids partial next blocks and backs off on early cache loss. Added an eviction test and per-request tracing without raising the byte allowance. | The original intermittent excess was not reliably reproducible. The precise cause remains unconfirmed. |
| DD-28 | Configured network limits are upper bounds for temporary rates. APIs report effective rates including fallback. A local 2 MiB upload took 7.87 s at a configured 256 KiB/s with a higher requested override. | Allow for initial bursts and protocol overhead. Check both limits after expiry. |
| DD-29 | Watch intake accepts up to 65,536 entries, submits up to 32 fresh items per sweep and skips unchanged applied inputs on Unix. The 4,097-entry fixture succeeded. | Directory enumeration still costs metadata I/O. Split larger folders. |

## Operator controls

- In the daemon TOML, `[network]` accepts `private_only = true`, `download_rate_limit` and `upload_rate_limit` in bytes per second. Use `GET /api/v1/transfer/limits` to compare the saved and effective rates. Under `[storage]`, `durability_mode = "strict"` requests strict barriers for writable downloads.
- For qBittorrent-compatible deletion, add the form field `tngResults=true` to receive per-hash results on success. A rejected or interrupted batch can return `refused`, `not_attempted`, `removed` or `queued` with a `job_id`. Check `GET /api/v1/jobs/{id}` for terminal state and re-read the registration before retrying. The usual success response is unchanged without that field.
- The daemon environment accepts `TORRENTNG_QBIT_INFO_MAX_ROWS`. Zero or unset leaves the compatibility list uncapped. Use paged requests or retain the `sync/maindata` response ID. A 413 is an explicit failure, never a partial success.
- The protected supervisor accepts `TORRENTNG_SEED_UPLOAD_BPS` in bytes per second per hub. Zero or unset is unlimited. Split the total uplink allowance among daemons and hubs. Linux interface pinning uses `TORRENTNG_SEED_INTERFACE` plus `TORRENTNG_SEED_TRACKER_ADDRESSES`, a JSON object mapping each approved tracker host to its literal IP. Preserve the tracker hostname for TLS. A missing pin or unsupported binding holds admission. Revalidate when addresses change.
- Inspect `queue.json`, `active.json`, durable handoff records and held orders together. A registered row alone does not prove that a worker is serving it. Reconcile old paired markers before releasing any hold.

## Recheck the build

Run from the repository root with Rust, Python and the repository's test dependencies installed. Use a disposable session and loopback fixtures.

```sh
cargo fmt --all -- --check
cargo build --locked -p torrentngd
cargo test --locked --workspace --no-fail-fast -- --test-threads=3
export TORRENTNGD_BIN="${CARGO_TARGET_DIR:-$PWD/target}/debug/torrentngd"
(cd scripts && python3 -B -m unittest test_tng_migration_safety test_tng_seed test_tng_staging test_tng_stage test_tng_automation test_tng_guard)
(cd scripts/seed_control && python3 -B -m unittest test_controller)
```

The [audit reproduction protocol](DAILY_DRIVER_AUDIT_2026-12-31.md#reproduction-protocol-for-fixes) covers workload checks beyond unit tests. No production migration, long-duration soak, NAS power interruption, live VPN failover or private tracker acceptance is implied by these results.
