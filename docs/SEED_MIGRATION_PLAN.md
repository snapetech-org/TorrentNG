# Moving existing seeds from qBittorrent and rTorrent to TorrentNG

**Status — read-only inventory and verification, experimental single-swarm worker. No automatic production cutover.** The goal is to hand over
seeding one swarm at a time, keeping the existing files in place and the
original registrations available for rollback. No production cutover is
authorized by a successful inventory comparison.

Download [the offline migration planner](seed-migration-planner.html) and
open the saved HTML locally. Its **Inventory map** tab includes collection
commands, overlap detection and a review export. **Tests & evidence** links
to the code reviewed at [2523e79](https://github.com/snapetech-org/TorrentNG/commit/2523e79fe7aef0e20e1ff813a9ac26833d7ce292).
The planner makes no client calls. Keep reports, metainfo, tracker URLs,
credentials, paths and the recovery journal private.

## Run the read-only coordinator on Linux

Build with `cargo build --locked -p rt-migrate --bin tng-seed`. Run under a
dedicated user with read-only session snapshots and recursive read-only
payload mounts. Only expose approved roots. Keep the report outside any
static directory. The command has no apply operation.

```sh
umask 077
tng-seed inventory /qb/BT_backup /rt/session /target/torrents \
  qb:/downloads=/seed rt:/data=/seed > sessions.json
python3 scripts/seed_snapshot.py --qbit-port 8080 --scgi-socket /run/rtorrent/rpc.sock \
  --inventory sessions.json > review.json
tng-seed verify /qb/BT_backup/EXAMPLE.torrent /seed > proof.json
```

The optional live step requires Python with defusedxml and reads the loopback qBittorrent API and rTorrent's
Unix SCGI socket. It requires existing access. Keep API authentication
enabled. Session scans can race live changes. Review both live and session
reasons, parse failures and unmatched rows. The target count covers metainfo
files only. Check the native API separately for pending adds and magnets.
Missing or unknown data is never evidence that a handoff is safe.

In Settings → Library → Migration centre, open the report locally or mount
the report read-only and configure the WebUI service environment variable
`TNG_MIGRATION_INVENTORY` with its absolute path. The operator-only route
`GET /api/v1/migration/inventory` serves that file. Never configure it with
a raw backup, credential file or private metainfo. Local reports stay in the
browser. Hashes alone are sensitive.

The verifier checks file types, lengths, read-only flags on actual open
descriptors, full v1 piece hashes and v2 file roots, then reopens all files
to compare device, inode, length and timestamps. A proof is point-in-time
evidence. It cannot authorize a later source stop on its own.

The SQLite journal reserves aliases and physical file groups and checks
generation-bound transitions, including failed announces and conditional
rollback. Only the isolated worker can run these handoffs. An ambiguous result freezes ownership for reconciliation.

## Exercise the isolated seed engine

The Linux-only [seed reader](../crates/rt-engine/src/seed_only.rs) serves
validated block requests from an explicitly verified registration. It has
no write handle, picker, web-seed client, payload management or fallback
path. On changed file identity it stops serving and requests isolation.
The registration, metainfo and receipt live in the private migration
journal, separate from the regular daemon's download tables. Use a private
0700 directory, umask 077 and one journal per storage pool. The journal
contains tracker secrets. Its worker lock serializes handoffs.

The [handoff implementation](../crates/rt-engine/src/seed_only/handoff.rs)
takes an adapter responsible for externally enforced ownership. The test
adapter simulates source control, tracker acknowledgements and a lost stop
reply. The engine performs both full reads on the real read-only fixture.
Reopening a journal does not resume a swarm. Inspect the reconciliation
queue and establish actual ownership before any further action.

```sh
cargo test --locked -p rt-migrate
cargo test --locked -p rt-engine --test seed_only
# Pass the executable path reported on the Running tests/seed_only.rs line.
bash scripts/test_seed_only.sh /absolute/path/to/seed_only-HASH
```

The Docker fixture requires a local Linux daemon and a compatible test
binary. It has no external network. The host changes only an eight-byte
temporary file after the v1, v2 and hybrid readers serve correct blocks.
All readers must then refuse further requests. This tests peer messages
in process. Production peer routing, tracker announces, source fencing
and automatic live restart reconciliation remain unqualified. Ordinary
daemon adds and bulk imports do not acquire these protections.

## Operate one isolated Linux worker

Build with `cargo build --locked -p rt-engine --bin tng-seed-worker`.
Install the executable alongside controller.py, sources.py and transport.py
from scripts/seed_control. Use bubblewrap, merged /usr, Python 3.11 or later,
libtorrent Python bindings and defusedxml. Run the controller unprivileged
under an operator launcher. Keep the controller configuration private and
outside the payload. Run `python3 -B scripts/seed_control/test_controller.py`
for the adapter tests.

The JSON config names source (`qb` or `rt`), hash (full lowercase v1),
torrent (absolute session file), qb_port, scgi (Unix socket), payload
(absolute read-only parent), client_path (original parent), state (private
journal directory), target (native SQLite database), tracker_host, listen
and port. Verify the source mount independently. Never set fixture outside
a disposable network namespace. Only provision a client_view for automatic
rollback when it shows the original client's actual read-only mount.
Never use a read-only copy of a writable client's view as evidence.

`python3 controller.py CONFIG` checks identity, selection, tracker list,
owner and destination. Add `--mode verify` for an offline full hash pass.
The control path accepts canonical v1, one explicitly approved HTTPS
tracker, one fully selected active owner and no web seeds. The standalone
verifier also supports hybrid and v2. Leave other layouts for review.

On isolated clients use `--mode handoff --confirm-hash HASH` to start a
foreground upload-only listener. Preserve the printed operation ID.
A committed operation requires explicit `--mode resume --operation ID
--confirm-hash HASH`, unchanged inputs, stopped originals and a fresh
full check. Stop the controller to withdraw the listener. The source stays
stopped. A rejected initial announce can restore only a verified source
with proven read-only access. A timeout, changed payload or interrupted
transition needs operator reconciliation. Never delete the journal to
resolve a conflict.

The listener accepts inbound TCP only. It does not configure NAT or
firewalls. Periodic source checks cannot prevent external clients or
automation from starting a second owner between polls. Keep external
ownership controls in place and qualify private tracker acceptance,
reachability and recovery before production transfer. The WebUI shows
optional historical `check` and `checked` (Unix seconds) fields separately
from ownership. A passed check grants no permissions.

## Why the existing importer is insufficient

- The [bulk importer](../crates/rt-migrate/src/lib.rs) now rejects primary
  key conflicts under a SQLite write lock and the CLI creates blobs
  exclusively. A failed batch can still leave new orphan blobs. The importer
  cannot reconcile full live identities, enforce seed-only ownership or
  roll back cross-client changes. Never use bulk apply for this procedure.
- The [existing seeding helper](../scripts/tng_library.py) demonstrates
  independent verification, paused add and readback. It lacks coordination
  of multiple sources, durable ownership and conditional rollback.
- An [active recheck](../crates/rt-engine/src/torrent_task.rs) can return to
  downloading. A completed scan can have invalid pieces. The
  [storage shrink guard](../crates/rt-storage/src/scheduler.rs) still allows
  write opens. The [v2 task](../crates/rt-engine/src/torrent_task_v2.rs)
  can request file preparation for genuine empty files even on a recheck.

## Safety requirements

1. Give the seeding process an OS-enforced read-only view of every payload,
   including nested mounts and aliases. Keep writable state separate. Verify
   the expected mounted volume exists before startup and each handoff. Deny
   fallback directories, writable aliases and alternate staging paths. Use an
   isolated seeding instance if the destination also needs writable downloads.
2. Persist a proposed `seed_only` policy **before** the new entry can run.
   Allow paused verification and verified uploads. Block peer and web-seed
   payload requests, repair, file creation, preallocation, writes, truncation,
   moves, renames and deletion. Enforce this in storage and all transfer paths,
   including restart, late verification, job recovery and API commands.
   On integrity loss, stop the entry and record the error.
3. Never modify a pre-existing destination entry, including a paused or
   zero-progress one. Never remove source registrations or payload files.
   Never create a second copy, link or alternate folder to fix a mismatch.
4. Allow at most one active owner per swarm. Prevent other clients, schedulers,
   watched folders, external automation and stale workers from restarting or
   mutating the affected entries. Keep unrelated transfers running.

## Inventory and mapping

Take consistent backups of all client state and prove they restore in
isolation. Take a storage recovery snapshot where available. Read both live
source lists and reconcile every ID with source session snapshots. Use both
Markdown and JSON dry runs from the [migration guide](MIGRATION.md).
The JSON omits skipped records. A dry run with `--policy verify` does not
hash the payload. Treat resume flags and sizes as hints.

- **qBittorrent** — record API version, client ID, full hashes, save and
  content paths, actual file names, priorities, state, force-start,
  automatic management, trackers and original metainfo. Use per-ID stop
  and start for v5, or the appropriate pause and resume actions on older
  versions. Confirm each transition by reading back state.
- **rTorrent** — use its authorized RPC interface and session directory.
  Capture directory, multi-file flag, actual file paths and lengths, completion,
  active and stopped state, trackers and metainfo. A tied file can be stale.
  Verify inactivity after `d.stop`. Starting with `d.start` can trigger hashing.
- **TorrentNG** — collect unfiltered native list pages from one snapshot.
  Require the advertised total and distinct hashes. Restart enumeration if
  the snapshot expires. Include dormant entries, pending adds, other
  destination instances and full file manifests in the coordinator.

Index all full v1 and v2 identities from the original metainfo, including
both aliases for hybrids. Keep local client IDs separate. Resolve every
relative path below an approved destination root without traversing links.
Compare volume and physical file identity across the actual client views.
For a torrent containing `Album/01.flac` at `/seed/Album/01.flac`, the save
parent is `/seed`. Check every file after remapping.

| Observation | Decision |
| --- | --- |
| Destination already has any alias | Protect and skip. Never recheck or update that entry during migration. |
| Same swarm, same objects and tracker configuration | Plan one registration. Preserve all source records. Hold multiple active owners for a decision. |
| Same swarm, different location, tracker credentials or tiers | Hold for review. Never merge trackers or sum counters. |
| Different hashes sharing physical files | Preserve intentional cross-seeds only after each verifies independently. Serialize access to shared files. |
| Renamed, missing, ambiguous, partial or unselected content | Hold without changing the original. Distinguish declared padding from real files. |
| Matching names or sizes only | Insufficient evidence. Never deduplicate by title or size. |

## Recoverable handoff

Use a durable SQLite journal outside the payload. Record the operation ID,
full hash aliases, source IDs and original states, metainfo digest, protected
tracker configuration reference, storage generation and manifest, destination
absence, creation ID, verification job, confirmed owner and rollback outcome.
Persist each intent before sending it and the observed result afterward.

1. **Preflight while seeding.** Independently verify every v1 piece across
   file boundaries and every v2 file tree from the destination view. Require
   both for hybrids. Handle declared padding virtually and require genuine
   empty files. Check identity and generation before and after. A failure
   leaves the original running and the destination untouched.
2. **Reserve and stop.** Lock all alias and intersecting file groups.
   Revalidate target absence, source state and mount identity. Stop the
   selected original. Confirm every owner is inactive and writes have drained.
3. **Create paused.** Require an atomic create-if-absent operation tied to
   this migration. Pass original metainfo, explicit parent, `start: false`
   and the persistent seed-only policy. Record the immutable creation ID.
   Reconcile ambiguous responses before retrying anything.
4. **Verify again.** Compare the actual target paths, identities, lengths
   and hashes. Require a fresh full native job for this generation, zero
   invalid or missing pieces, all real files fully verified, zero bytes left,
   no finalization and no error. Reject stale, sampled or incomplete results.
5. **Activate and confirm.** Reconfirm exclusive ownership. Allow uploads
   only. Verify stable seeding, zero new payload download and an accepted
   seed announce with zero left where applicable. Respect private discovery
   restrictions and tracker client policies. An idle seed needs no peers.
6. **Commit.** Persist the new owner, keep source entries stopped and
   protect their original sessions. Reconcile again after restart. Removing
   retired source entries is outside the migration.

## Rollback and restart

On a failed check, start or announce, isolate the new entry from networking
and prevent restart. Stop and drain its jobs. Remove only its registration
and private resume state after matching the operation, creation ID and
generation. Enforce metadata-only removal server-side. A hash alone cannot
prove ownership. Confirm absence and no outstanding target jobs.

If the target add certainly failed, skip removal. In either case, restore
the previously active original only after proving its storage still matches,
the target cannot run and the original can resume without repair. Confirm
seeding and leave previously stopped copies stopped.

On a timeout, crash, network partition, changed storage or unknown owner,
freeze the affected work and alert. Reconcile both clients and durable jobs
before continuing. An expired lease cannot establish inactivity. Never
blindly repeat a request, start a second owner or repair damaged files.
Both clients must respect the ownership record on restart.

## Implementation and rollout

- [ ] Implement permanent seed-only enforcement across v1, v2 and hybrid
      tasks, storage, recovery, scheduling and API operations.
- [ ] Implement live inventory adapters, alias and path reconciliation,
      journaled transitions, exclusive creation and conditional removal.
- [ ] Expose inventory, conflicts, path review, preflight, per-entry progress,
      rollback and restart reconciliation in the WebUI. Keep dry run the default.
- [ ] On disposable fixtures test wrong bytes at the correct length, missing
      mounts, oversized and empty files, partial selection, shared files,
      stale resume, duplicate adds, existing 0% entries and tracker rejection.
- [ ] Interrupt every transition before and after the reply. Restart clients
      and coordinator. Prove no duplicate owner, payload mutation, repair
      request or change to existing target state using independent filesystem
      and network observations. Test a late integrity failure after success.
- [ ] Rehearse with large overlapping inventories and incomplete target
      snapshots. Check that a second run leaves committed entries untouched.
- [ ] Qualify the actual deployment. Start with one verified seed per source,
      sequentially. Observe restart and tracker behavior before batches of
      10, 50 and 100. Start with one full check per physical storage pool.
      Pause the queue on any unexpected outcome.

Budget two full reads per swarm plus extra engine checks. Estimate each
pass from logical bytes divided by the sustained verification rate. The old
owner can seed during preflight. Only the current handoff needs downtime.

## Protected batch registrations

On Linux the local supervisor in `scripts/seed_control/batch.py` accepts
explicit per-hash orders from a private directory. Each order binds the
payload parent, metainfo digest, verification time and operation ID. The
host supplies the source adapter, tracker allowlist and network profile.
It runs one handoff at a time, with a shared TCP listener for the workers.
No worker can serve a peer without a live source check, tracker acceptance
and a current file generation. Only committed operations resume on startup.
A brief loss of the native database revokes the lease while the controller
retries the read. Persistent failures require operator review.

The Linux worker can reconcile a frozen registration only if it was committed
immediately before the freeze. The operator must first check actual ownership
and authorize that exact operation with a file named `reconcile-OPERATION`
in the private state directory. On supervisor startup the marker is consumed.
The worker checks both clients and the target, validates the registration
receipt and rehashes the full payload before accepting the old proof. A
mid-transfer freeze or changed data cannot use this path.

For native API and WebUI reporting, mount a trusted, read-only copy of the
committed registration catalog. Set `TNG_SEED_STAGE` to its directory and
`TNG_SEED_STATUS` to the supervisor's read-only active.json path. Keep the
ownership journal and actual payload outside the WebUI container. The daemon
loads index.json and digest-checked original torrent files at startup.
Registrations without fresh upload authority display as paused. These entries
have no download scheduler and the regular transfer controls reject changes.
Their source registrations must remain stopped. The supervisor retains
control of tracker renewal and payload service independently of the UI.
