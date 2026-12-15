# TorrentNG client readiness

**14 December 2026 · source on main · Linux x86-64 development builds**

Of 66 assessment items, **9 are fixed, 51 are partial and 6 are open**.
This count includes 12 feature ideas. It measures the scope of the original
proposals. It is not a percentage of client quality.

**Everyday use.** The native client can transfer files, resume after a restart
and protect other torrents that use the same paths. First-time installation,
system integration and recovery from a missing device still need work.
Use a small separate library for the first trial.

**Large libraries.** Complete qBittorrent list responses and reversible
transfer controls make automation easier to verify. Test the actual
application that will use the API before switching a production library.
The backup, creation, handoff and operator tools are separate commands.
The optional interface guard is insufficient for a VPN kill switch.

For a new user, start with [a local practice transfer](PRACTICE.md) and the
[desktop setup guide](DESKTOP.md). For an existing library, take an
[encrypted snapshot](BACKUP_RESTORE.md), [rehearse against a sample](LIBRARY_TOOLS.md)
and keep the previous client stopped during cutover. On a server, read the
[access and storage controls](SERVER_GUARDS.md) and
[operator commands](OPERATOR_JOBS.md) before enabling jobs.

The most consequential fixes protect shared files, prevent premature tracker
completion and resume a download when someone selects more files.
These changes apply to new builds. No installer, package, hosted service or
release tag was published by this work.

## Local verification

The engine, native API, qBittorrent API and daemon passed 1,063 Rust tests.
One subprocess entry point is ignored when running the suite directly.
Across development builds, 41 desktop tests and one desktop integration
test also passed.

The WebUI passed 93 unit tests and 35 Chromium tests. Eleven additional
browser cases skipped the viewport where they do not apply. The Python
runs passed 27 integration and operator checks plus 75 checks for release
notes and workflow policy. The large catalogue run below was separate.

| Scope | Evidence and limits |
|---|---|
| Transfer lifecycle | Two native processes and a local tracker transferred 48 KiB. The first 32 KiB completed while the other file stayed absent. Selecting the other 16 KiB after a restart produced one completion with zero left. A conflicting deletion was rejected. The [practice test](PRACTICE.md) covers torrent files and magnets. |
| Verification | Local v1, hybrid and pure-v2 rechecks reported the two file lengths correctly. The v2 regression test also restarts, changes a stored path and checks rejection of a same-size replacement. See [native controls tests](../scripts/test_tng_controls.py). |
| Catalogue | An isolated 10,000-entry paused library returned all hashes with an omitted or zero list limit. Full sync returned the same hashes, then an empty delta. After one addition only the new hash appeared in the delta. After restart all 10,001 entries matched again. The 32 MiB budget covers metadata only. This run did not measure active transfers. |
| Media inbox | [Publication tests](../scripts/test_tng_publish.py) checked same-device and cross-device copies on Linux, a simulated sync failure, insufficient reserve, altered payload and destination collision. Neither a physical disk failure nor a live media manager was involved. |
| Browser | Chromium exercised the desktop and phone WebUI with mocked API data, including automatic accessibility checks, screenshot comparisons, large-list navigation and narrow controls. Separately, a 390-pixel browser connected to a real local daemon, switched between two search results, opened speed controls and cleared filters. Manual assistive-technology testing and real devices remain outstanding. |

For a local rerun, use a disposable test host, install the optional dependencies
listed in the guides above and point `TORRENTNGD_BIN` at the new daemon.
Tests that require unavailable dependencies or a second filesystem may skip.
The checks here describe local development runs. Release packaging, hosted
workflows and long-duration soak results must be checked separately.

```sh
cargo build --locked -p torrentngd
cargo test --locked -p rt-engine -p rt-api-native -p rt-api-qbit -p torrentngd --lib --bins
TORRENTNGD_BIN="$PWD/target/debug/torrentngd" python3 -m unittest discover -s scripts -p 'test_tng_*.py'
python3 -m unittest scripts.test_workflow_runner_policy scripts.test_workflow_security scripts.test_release_notes
(cd webui && npm ci && npm run build && npm run lint && npm test && npm run test:e2e)
```

The [catalogue test](../scripts/test_tng_catalogue.py) adds private, paused
torrents without tracker details. It checks the 199, 200 and 201 row cases,
compares two explicit pages with the complete list, verifies a one-item
change and checks the catalogue after a daemon restart. For a larger run,
set the row count explicitly. Each run creates a separate temporary database.

```sh
TORRENTNGD_BIN="$PWD/target/debug/torrentngd" TNG_CATALOGUE_ROWS=10000 python3 scripts/test_tng_catalogue.py
```

## How to read the register

The 66 numbers follow the December assessment. **Fixed** means the reported
fault or narrow workflow was corrected and exercised. **Partial** means a
useful implementation exists with work still needed for the proposed
experience. **Open** identifies a missing capability or qualification. The
last column includes untested conditions even for a fixed fault. A working
command-line tool does not count as a finished graphical workflow.

### P0 · Data, accounting and automation

| # | State | What changed | Next check or remaining work |
|---|---|---|---|
| 1 | Partial | **Protect a file used by two torrents**<br>Delete, rename and move check persisted owners at submission and execution, including paused and dormant torrents. A single-removal preview shows competing hashes. | Check aliases, bind mounts, filesystem replacement and races between validation and execution. Add reversible metadata removal and bulk ownership review. |
| 2 | Fixed | **Send completion only for the right transition**<br>The tracker uses the whole payload. Finishing selected files or rechecking existing data no longer creates a fresh completion. The practice tracker observed one completion with zero left. | Run tracker outage and retry scenarios, private tracker acceptance and independent v2 captures. |
| 3 | Fixed | **Return to downloading when a skipped file becomes wanted**<br>A larger selection refreshes the picker, transfer state, tracker and peer scheduling. A restored idle seed now acquires a task. Details separate selected and whole verification. | Exercise lossy peers, resource exhaustion and boundary-heavy packs at scale. Main list percentages still follow the selected transfer. |
| 4 | Fixed | **Stop completion rules touching incomplete downloads**<br>Native completion preview and manual execution exclude unfinished, checking and finalizing entries. | Test automatic replay across a process kill. Historical replay and an override UI remain separate work. |
| 5 | Partial | **Make settings reflect actual enforcement**<br>Native and qBittorrent rate writes share limits. Unsupported behavior switches report errors. | Verify every exposed preference against live traffic, both modes, restart and the effective limit. Finish the compatibility matrix. |

### P1 · Everyday use and moving an existing library

| # | State | What changed | Next check or remaining work |
|---|---|---|---|
| 6 | Fixed | **Keep category and destination together**<br>WebUI category defaults follow category changes until a manual folder override. | Exercise remote paths, saved settings and mount changes on each OS. |
| 7 | Partial | **Make batch add recoverable**<br>WebUI keeps partial results and retries failed additions only. The named-server tool checks identities before a write. | Unify duplicate classification and interrupted batch recovery across file, magnet and URL inputs. |
| 8 | Fixed | **Make the URL field honest**<br>Native HTTP torrent import shares the bounded outbound fetch policy. The WebUI stages links alongside magnets and files. | Exercise redirects and error presentation on each Bridge adapter. |
| 9 | Fixed | **Show verified progress per file**<br>File progress uses verified piece ranges in the native and qBittorrent APIs. Both file pickers hide virtual padding without renumbering. Pure v2 consults the live bitmap and saves whole-file results through rechecks and restarts. | A dormant v2 torrent can undercount partially verified files. Exercise large sparse trees and additional Bridge clients. |
| 10 | Fixed | **Make sequential mode reversible**<br>On and Off work for mixed selections. Retries skip unchanged items and verify writes. Both settings survived daemon restarts. | Measure cancellation and recovery on very large batches. |
| 11 | Partial | **Preserve seeding limits on edit**<br>Editing a ratio preserved the existing idle limit across restarts. Clearing it now resets the editor. Negative fractions cannot clear it accidentally. | Separate elapsed seeding and idle time across imports and qBittorrent, including unlimited and inherited values. |
| 12 | Partial | **Validate actions before a workflow is saved**<br>Native workflow authoring rejects unsupported actions. Preview and execution check eligibility. | Explain and migrate older rules, with per-action retry where supported. |
| 13 | Partial | **Report the final result of moves and deletes**<br>Move and delete requests expose job IDs and terminal state. Clients distinguish queued work from completion. | Add durable follow-up after a client timeout, interrupted moves, disk-full cases and per-item retry. |
| 14 | Partial | **Make a full client sync fit large libraries**<br>Full qBittorrent sync uses bounded batches and revision tracking. A 10,000-row paused library, an empty delta, one new row and a restart all reconciled. | Measure peak memory, backpressure, concurrent adds and removals and 50,000 rows. |
| 15 | Fixed | **Prevent invisible catalogue truncation**<br>Unspecified and zero qBittorrent list limits returned the full 10,000 hashes. For pages up to 200 rows, limiting simultaneous lookups to eight per request prevented an HTTP 503 on a cold library. The comparison tool detects partial catalogues. | Test each actual consumer, including pagination boundaries during churn. |
| 16 | Partial | **Advertise only running services**<br>Health reports compiled compatibility services more accurately. | Exercise all feature combinations and real Bridge handshakes. Distinguish reachability and permissions. |
| 17 | Partial | **Accept all dropped files**<br>Desktop stages multiple drops and startup inputs with size and queue bounds. | Prove the complete mixed-drop manifest, per-item feedback and duplicate handling in each file manager. |
| 18 | Partial | **Protect an active session on second launch**<br>Local sessions use ownership locks and forward incoming files and links to the active instance. | Repeat cold and warm starts, forced crashes and profile separation on all operating systems. |
| 19 | Partial | **Open links from the operating system**<br>Linux MIME and opt-in Windows registration accompany desktop argument handling. | Add macOS open events and test installation, default changes and uninstall on each OS. |
| 20 | Partial | **Choose contents before payload transfer**<br>WebUI and desktop support paused file review. Magnet discovery can fetch metadata without fetching the payload. Closing leaves the entry paused. | Add folder trees, batch review, collision resolution and a consented discard option. |
| 21 | Partial | **Finish the download journey**<br>Desktop offers browsing, local reveal, path copy and in-window completion feedback. | Add persistent OS notifications and completion history. Verify remote handoff. |
| 22 | Partial | **Give closing the window a clear meaning**<br>Desktop distinguishes minimizing from quitting and local from remote operation. | Verify suspend, logout and graceful Windows exit. Add tray behavior. |
| 23 | Open | **Ship an obvious, trusted install and upgrade**<br>Start guides and build identifiers are available. | Deliver signed installers, notarization, package maintenance, update recovery and uninstall tests. |
| 24 | Partial | **Explain why a torrent is waiting**<br>Desktop and WebUI surface transfer diagnostics. WebUI can show recent events. | Rank causes using storage, caps, peer availability and tracker evidence and provide safe recovery actions. |
| 25 | Partial | **Put speed and queue controls within reach**<br>Native global and per-item limits and queue moves are available in both interfaces. WebUI reads limits back. | Add temporary expiry, effective-rate explanations, force-start semantics and measured multi-peer enforcement. |
| 26 | Fixed | **Give a first-time user a useful empty screen**<br>An empty WebUI offers a first download. An empty search offers a reset. Desktop offers an add action. | Observe new users completing the journey on real installations. |
| 27 | Partial | **Offer a verifiable network policy**<br>A required Linux interface can be checked in an isolated namespace at startup and during operation. | This is a process guard. It does not bind every socket or prevent leakage. Prove DNS, IPv6, route changes, proxy behavior and reconnection before promising VPN enforcement. |
| 28 | Partial | **Make tracker identity explicit and portable**<br>App version and tracker identity are distinguished. The existing tracker identity is preserved. | Add identity preview, portability tests, independent-install uniqueness and tracker acceptance evidence. |
| 29 | Partial | **Stop work when the intended disk is missing**<br>An optional volume marker rejects startup or shuts down the whole daemon after detected loss. | Per-device suspension, race-free write protection, NAS remount and recovery on the correct device remain open. Polling has a detection interval. |
| 30 | Partial | **Turn backup and restore into a user feature**<br>Encrypted SQLite snapshots include relevant session files. Restore verifies checksums and database integrity in a new directory. | Add a UI, payload reconciliation, secret recovery and transactional cutover. Downloaded data is excluded. |
| 31 | Partial | **Build a guided migration with an exit path**<br>Rehearsal can find moved files and check content. Recovery copies verified data into a new folder. | Build the migration wizard and compare priority, labels, counters and rollback across source clients. |
| 32 | Partial | **Make remote setup recoverable**<br>Named CLI profiles select an explicit server, read its capacity and verify the paused result. | Add pairing, device revocation, keyring storage and Bridge-specific recovery in the GUI. |
| 33 | Partial | **Test the release people actually replace their client with**<br>The practice test accepts an unpacked daemon and exercises two isolated libraries with a local tracker. | Repeat against packaged binaries on each supported platform. No release or soak qualification is implied. |

### P2 · Daily controls, interoperability and operations

| # | State | What changed | Next check or remaining work |
|---|---|---|---|
| 34 | Partial | **Expose the controls people use every day**<br>Desktop can change priorities, queue and speed, reveal or copy paths, recheck and inspect transfers. | Finish category, tag, rename, move and tracker editing parity and remote capability detection. |
| 35 | Partial | **Keep large selections safe across filters**<br>WebUI shows hidden selections, tracks identities across pages and refuses incomplete selection fetches. | Test concurrent collection changes, expiration and bulk operations under churn. |
| 36 | Partial | **Design a phone layout around current transfers**<br>Phone rows show progress, state, speed and remaining time. Users can switch to the table. A bottom toolbar and secondary controls were exercised at 320, 390 and 430 CSS pixels. | Test the full journey with large text, RTL, assistive technology and real touch devices. |
| 37 | Open | **Bring desktop accessibility and languages closer to WebUI**<br>Existing desktop keyboard and appearance controls remain. | Localize desktop strings, review assistive technology support and qualify long names and RTL. |
| 38 | Open | **Explain connectivity without guesswork**<br>Existing diagnostic evidence can be viewed. | Add a consented inbound test, router mapping controls and useful conclusions for NAT and VPN configurations. |
| 39 | Open | **Close protocol gaps by measured demand**<br>The changes cover lifecycle and reporting for existing transports. | Measure interoperability, direction, filters, proxy requirements, IPv6 and lossy links before advertising additional transport support. |
| 40 | Partial | **Turn tracker editing into a private-library workflow**<br>Offline hash verification and independent recovery copies provide a way to check existing data. | Add an approved-source cross-seeding workflow with private hash, tracker and policy isolation. |
| 41 | Partial | **Put private tracker rules in one place**<br>A [preflight](OPERATOR_JOBS.md#check-commitments-before-stopping-or-removing-a-torrent) evaluates tracker, category and tag rules, grace periods, ratio and seed credit, exemptions and comparison permission. Missing or stale credit requires review. | The check uses user-supplied reports. Add enforcement to native actions, private discovery and the user interfaces. |
| 42 | Partial | **Complete the feed and watch-folder journey**<br>Optional watch and feed jobs use a persistent ledger and previews. Watch accepts stable torrent files. RSS and Atom support magnet items. | Add feed and watch management in the UI, malformed-item review, remote source rotation and interrupted-write recovery. |
| 43 | Partial | **Make recurring rules inspectable**<br>Manual completion guards, retained events and job status are inspectable. | Add durable event receipts, conflict detection, loop protection and single-action replay across a crash. |
| 44 | Partial | **Offer household and server scheduling**<br>Weekday and overnight limits and a playback override restore prior settings and respect manual edits. | An external timer must invoke the job. Add graphical scheduling, timezone tests, next transition, battery and metered policies. |
| 45 | Partial | **Manage incomplete data and handoff to media tools**<br>A [Linux publisher](LIBRARY_TOOLS.md#publish-a-verified-copy-to-a-media-inbox) verifies the whole transfer, copies it into staging, verifies it again and publishes by a no-replace rename. Same- and cross-filesystem tests passed. | Add live incomplete storage rules and managed handoff, hardlink planning, power-loss testing and Sonarr or Radarr import qualification. |
| 46 | Partial | **Prove recovery on real storage**<br>Local tests cover restart, shared deletion and lost volume markers. | Qualify network mounts, read-only media, power loss and interrupted storage work on actual devices and filesystems. |
| 47 | Partial | **Publish working integration recipes**<br>The server comparison checks native and qBittorrent catalogue identities, paths, tags and categories. | Document and test full add-to-import cycles with real integration versions and path translations. |
| 48 | Partial | **Separate remote users and automation privileges**<br>Viewer, operator and fixed-folder inbox bearer tokens have separate native privileges. Revocation takes effect at restart. | Add per-user browser sessions, live revocation and scoped Bridge and compatibility access. |
| 49 | Open | **Measure performance by workload and release**<br>Catalogue capacity and correctness were tested locally. | Repeat throughput, CPU per GiB, memory, latency and power measurements on release artifacts with matched hardware. |
| 50 | Partial | **Make release quality legible**<br>Build version and start guides identify what is running. The browser package and pinned runner image now agree. Bare instructions such as “configure” fail validation. | Check actual hosted workflows, validate generated release notes and publish per-asset limitations. |
| 51 | Partial | **Make support reports useful without exposing a library**<br>The doctor command allowlists counts, timing and statuses and omits names, hashes, raw error text and credentials. | Add local report preview, section removal and fixture coverage for every nested error source. |
| 52 | Partial | **Complete creation and sharing tools**<br>The offline creator supports tracker tiers, private flag, piece size and v1, hybrid and v2. Public magnets omit tracker credentials. | Integrate graphical creation, review and seed-after-verification. Check exports against additional clients. |
| 53 | Partial | **Replace jargon in ordinary settings**<br>Empty states, selection review, speed controls and local setup explain common operations. | Audit ordinary settings for jargon, invalid input, unit consistency, translations and effective duration. |
| 54 | Open | **Measure mixed loads on real disks**<br>No new hardware performance results are claimed. | Replay concurrent media reads, moves and rechecks on SSDs, rotating disks and a NAS. Record topology and tail latency. |

### Ideas · Optional features

| # | State | What is usable | What remains |
|---|---|---|---|
| 55 | Partial | **Show a transfer timeline that answers “What changed?”**<br>A transfer can show diagnostics and recent events with state changes. | Connect causes to effects and show unknown evidence explicitly. |
| 56 | Partial | **Show the space a removal would actually free**<br>On Unix, single-removal previews estimate allocated blocks for exclusive regular files and flag shared, hardlinked and unmeasured paths. | Account for bulk selection and filesystem-specific shared extents. Snapshots can reduce actual savings. |
| 57 | Partial | **Find existing bytes before downloading again**<br>Recovery finds renamed and partial matches, verifies every applicable piece or root and stages independent copies. | Add in-app review and measure actual network savings after native adoption. |
| 58 | Partial | **Rehearse a migration while the old client keeps working**<br>A read-only sample or full rehearsal reports missing, ambiguous, mismatched and verified files. | Compare importable policy fields and implement reversible cutover without overlapping writers. |
| 59 | Partial | **Replay a proposed rule against last week**<br>Rule replay reports matches, missing evidence, repeated requests, competing targets and estimated move bytes for up to 1,000 retained events. It never invokes actions. | Replay several event types in order, surface path-specific results in the UI and model loop prevention. |
| 60 | Partial | **Offer “Finish this first” with a realistic window**<br>A temporary file priority command estimates a time range only after consistent verified progress. It restores priority on completion, pause or expiry. | Add graphical controls, server-side expiry after a disconnected client and source-availability confidence. |
| 61 | Partial | **Give active media playback priority over maintenance**<br>A playback marker can reduce network rates temporarily. | Add disk-aware maintenance scheduling and starvation limits. Measure playback latency. |
| 62 | Partial | **Schedule seeding by scarcity and commitments**<br>A read-only seed list considers connected seeds, peers and local upload targets. | Obtain freshness and commitment data before recommending automatic scheduling. Connected seeds are an incomplete sample. |
| 63 | Partial | **Send a download to the right machine**<br>Named servers have an aggregate summary and a targeted paused send with space, duplicate and destination checks. | Integrate the picker with desktop and WebUI, device pairing and Bridge adapters. |
| 64 | Partial | **Offer a built-in practice download**<br>A disposable real transfer can be run locally with Python and two daemon processes. | Package it as a built-in first-run option with guided cleanup and accessibility review. |
| 65 | Partial | **Give integrations a self-test before migration**<br>Read-only API checks and catalogue comparison catch missing entries and differing save paths, tags and categories. | Add isolated, application-specific round trips with verified cleanup. |
| 66 | Partial | **Support search without making it a prerequisite**<br>Ctrl or Command plus K searches the connected server beyond the loaded page and opens common actions. Choosing a result cancels older pending search text. | Add saved feed results and optional approved external sources with an explicit privacy choice. |
