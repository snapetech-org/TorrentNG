# TorrentNG client readiness

**15 December 2026 · source on main · development builds and native test results**

Of 66 assessment items, **19 are fixed and 47 are partial**.
All six previously open areas have some implementation or local evidence.
The partial items include outstanding product work and external qualification.
The [signing and qualification handoff](SIGNING_AND_QUALIFICATION_HANDOFF.md)
lists the missing access, test equipment and evidence needed for sign-off.
This count includes 12 feature ideas. It measures the scope of the original
proposals. It is not a percentage of client quality.

**Everyday use.** The native client can transfer files, resume after a restart
and protect other torrents that use the same paths. First-time installation,
system integration and recovery from a missing device still need work.
Use a small separate library for the first trial.

**Large libraries.** Complete qBittorrent list responses and reversible
transfer controls make automation easier to verify. Test the actual
application that will use the API before switching a production library.
The Tools window brings backup, creation, handoff, support and recurring
jobs into the desktop app. These helpers require Python 3.11 or newer.
Ordinary downloads and seeding run without Python.
For VPN enforcement, see the [protected Linux service](GUARDED_SERVICE.md)
and the [Windows and macOS controls](NATIVE_VPN.md).
The standalone interface check only monitors network state. The daemon
can [run schedules](OPERATOR_JOBS.md#run-schedules-in-torrentngd) without
Desktop or Python.

For a new user, start with [a local practice transfer](PRACTICE.md) and the
[desktop setup guide](DESKTOP.md). For an existing library, take an
[encrypted snapshot](BACKUP_RESTORE.md), [rehearse against a sample](LIBRARY_TOOLS.md)
and keep the previous client stopped during cutover. On a server, read the
[access and storage controls](SERVER_GUARDS.md) and
[operator commands](OPERATOR_JOBS.md) before enabling jobs.

## What changed on 15 December

- **Servers** can restrict traffic to a dedicated Linux VPN device, pin
  mounted shares and resume after the correct writable volume returns.
- **Unattended jobs** now run inside the daemon. They include watch folders,
  magnet feeds, named workflows and quiet hours. A ledger survives restarts.
- **Migration** can start in a separate paused session. Explicit download
  roots keep the imported torrents visible after the daemon restarts.
- **Integration tests** run Sonarr and Radarr against real transfers with
  generated media. Each uses its own path mapping and import history.
- **Desktop** enables Linux accessibility by default. Packaging now includes
  a Windows installer and checks for trusted signing and Mac notarization.
  No release was signed with production credentials or published in this run.
- **Remote access** includes [one-use invitations and remote plans](REMOTE_CONTROL.md)
  and [scoped Bridge access](BRIDGE_GRANTS.md). Desktop and the
  WebUI can preview and apply batches of private tracker changes.
- **Storage** can [stage incomplete downloads and prioritize playback](STAGING.md).
  Linux guests recovered the same torrents and bytes after abrupt stops
  during NFS and SMB writes.

## Verification

The follow-up checks on 15 December passed 804 engine, 379 storage, 138
native API, 23 configuration and 43 daemon tests. One subprocess entry point
was ignored. Desktop passed 74 unit tests and a live daemon round trip.
The pairing test ran separately and a guest ran the vault fixture. WebUI passed 116 unit tests and
35 Chromium checks with 11 viewport skips. A separate live browser test
reviewed and changed the tracker on two private torrents.

An earlier 15 December run passed 1,615 Rust tests across the engine, storage,
database, native and qBittorrent APIs, migration library and daemon.
One subprocess entry point was ignored. Eight migration integration tests
passed, including the 15,000-item dry run. A later daemon run passed 42 tests.
Desktop passed 65 unit tests and one engine round trip. A separate
Linux guest checked the CLI and Desktop against GNOME Keyring.
Chromium passed all 35 applicable checks with 11 viewport
skips. Another 85 checks covered workflows, release notes, packaging and
the Linux supervisor. A later run passed all 71 operator tests, including
automation, migration, both media managers and API behavior. The mixed
RSS and Atom test also passed after the inbox changes. The last workflow and
packaging run passed 74 checks locally. The 75th check, covering upgrades
across two versions, passed separately inside a Linux virtual machine.

The earlier 14 December runs also covered 59 peer-wire tests, 67 µTP
tests, 110 WebUI unit tests and a wider set of operator and storage tests.
The runs overlap. Catalogue benchmarks below identify their own revisions.

| Scope | Evidence and limits |
|---|---|
| Transfer lifecycle | Two native processes and a local tracker transferred 48 KiB. The first 32 KiB completed while the other file stayed absent. Selecting the other 16 KiB after a restart produced one completion with zero left. A conflicting deletion was rejected. The [practice test](PRACTICE.md) covers torrent files and magnets. |
| Cross-client transfers | The [independent client tests](PRACTICE.md#independent-client-check) checked both TCP and µTP in both directions, down to the short final piece. Separate transfers verified generated v1, hybrid and pure v2 data using libtorrent 2.1.3. All peers used local IPv4. |
| VPN enforcement | In an isolated Linux 6.12 guest WireGuard and a second run with Linux TUN queues carried IPv4, IPv6 and DNS. Closing the userspace queues stopped the service while the persistent device remained up. New default routes through a second device were blocked on TCP and UDP ports 53, 443 and 6881. An unprivileged host relay carried authenticated requests and rejected a bad token. The service stopped and came back with the tunnel. No external provider was used. |
| VPN test controls | The [provider observer](FIELD_QUALIFICATION.md#commercial-provider-disconnect) caught unguarded HTTP and UDP announces during a simulated disconnect. Two more Linux loopback checks required a stopped daemon and fresh UDP announces after restart using IPv4 and IPv6. A commercial tunnel and public HTTPS endpoint remain untested. |
| Publisher trust | [Signer availability](SIGNING_AND_QUALIFICATION_HANDOFF.md) reported incomplete shared and dedicated input groups and missing publisher settings for both native targets in the selected deployment context. The [three-platform follow-up](https://github.com/snapetech-org/TorrentNG/actions/runs/49600847045) also found incomplete signing inputs in the development environment. Protected signing environments and production trust remain unverified. |
| Mac development packages | The [first macOS 26 build](https://github.com/snapetech-org/TorrentNG/actions/runs/49586536214/job/152691938604) failed on a macOS-only Rust call and PF rejected the synthetic rules. No installer ran. The [revised job](https://github.com/snapetech-org/TorrentNG/actions/runs/49595780410/job/152725239368) passed the PF parser, native credential storage and development installer lifecycle. The tracker-editor fixture failed at daemon startup with a directory error. The follow-up uses the canonical temporary directory on macOS. Its [first](https://github.com/snapetech-org/TorrentNG/actions/runs/49606689362/job/152764470227) and [second](https://github.com/snapetech-org/TorrentNG/actions/runs/49606689362/job/152799166585) macOS 26 attempts were cancelled before runner assignment. A [macOS 15 Arm64 attempt](https://github.com/snapetech-org/TorrentNG/actions/runs/49621223017/job/152816768404) also ended before runner assignment. The tracker-editor follow-up and traffic enforcement remain unverified on macOS. |
| Windows firewall | A [second native run](https://github.com/snapetech-org/TorrentNG/actions/runs/49586536214/job/152691939357) passed 11 daemon checks, the WFP transaction and installer lifecycle. The separate-volume test skipped on Windows and passed on Linux. A separate test executable connected to GitHub over IPv4, required a Windows access denial on the wrong interface, retained loopback and connected again after removing the filters. It did not use a commercial VPN. |
| Windows development packages | A [Windows Server 2022 run](https://github.com/snapetech-org/TorrentNG/actions/runs/49582762730/job/152678422981) passed ten daemon tests, installed and verified WFP rules, removed them and confirmed a subsequent verification failed. The portable bundle and two development installer versions passed practice transfers, upgrade, rollback, user-file preservation and uninstall. The [follow-up native job](https://github.com/snapetech-org/TorrentNG/actions/runs/49606689362/job/152764469557) passed the installer lifecycle again, plus Credential Manager binding and tracker-editor roundtrip. Each run built both installer versions from one revision. Publisher trust and commercial VPN routing remain unverified. |
| Remote control | Four simultaneous claims for one invitation yielded one usable token. Tests covered expiry, restart, role denial, revocation, changes to a live schedule, stale revisions and retry. A two-player test verified that the playback role cannot browse the library and that priority expires or ends on revocation and restart. Desktop paired a viewer and an operator with an isolated daemon. Both saw files while the full tracker list stayed restricted. A forbidden operation left the connection usable, and revocation ended access. The Bridge compatibility suite passed 125 tests. The tracker batch test preserved multiple tiers through restart and rejected a changed review. |
| Desktop tracker editor | A native client and daemon changed the announce URL on two private test torrents, rejected reuse of a stale receipt and confirmed the new URL in a reverse preview. Accessible names and masked input passed checks in four languages. A separate [Linux AT-SPI run](DESKTOP.md#test-a-private-tracker-edit-with-at-spi) used the toolbar, keyboard and review dialog with two private torrents. Both fields stayed masked and a reverse preview verified both changes. |
| Storage recovery | [Isolated guests](FIELD_QUALIFICATION.md) passed two NFSv4.2 interruption runs and one SMB 3.1.1 run. Recovery checked SQLite integrity, the exact saved path, a 4 MiB SHA-256 digest and piece verification. Two further trials interrupted only the virtual file server. Both live clients verified a fresh write and rechecked the original file before and after a daemon restart. The SMB scratch write reported EAGAIN. The physical host remained powered. Separate daemons transferred a file, waited for playback to finish, moved it between filesystems and restarted at the correct destination. |
| Interrupted downloads | [Two live peer downloads](FIELD_QUALIFICATION.md#interrupt-a-peer-download) survived a virtual file server outage, one on NFSv4.2 and one on SMB 3.1.1. Each resumed automatically, matched all 4 MiB, announced completion once and passed integrity and piece checks after daemon restart. Physical power loss remains untested. |
| Migration | Stopped sessions from qBittorrent-nox 5.1.0 and Transmission 4.1.0-beta.2 loaded twice with original hash, tags, destination and tested limits. [Staging tests](../scripts/test_tng_stage.py) check the API after restart, reject unapproved storage and guard the original session against replacement. |
| Native jobs | A [daemon restart test](../scripts/test_tng_automation.py) checked watch and feed receipts, an invalid file, restoration after restart and manual bandwidth changes. |
| Windows accessibility | On Windows Server 2022, [NVDA](https://github.com/snapetech-org/TorrentNG/actions/runs/49583191145/job/152679986688) announced the remote option, server address and protected API token field. The test checked reverse focus, the OS password flag and masked synthetic input. The [revised NVDA run](https://github.com/snapetech-org/TorrentNG/actions/runs/49591718862/job/152710645600) and the [latest NVDA job](https://github.com/snapetech-org/TorrentNG/actions/runs/49606851363/job/152765045471) passed the first-run checks. Full workflow qualification remains open. |
| Mac accessibility | The [first VoiceOver test](https://github.com/snapetech-org/TorrentNG/actions/runs/49580996458/job/152672051804) on macOS 15 failed at the remote choice announcement. [Revised test](https://github.com/snapetech-org/TorrentNG/actions/runs/49591718862) timed out while reading VoiceOver speech. A [macOS 15 follow-up](https://github.com/snapetech-org/TorrentNG/actions/runs/49606851363/job/152765045257) also timed out in speech capture. The [next run](https://github.com/snapetech-org/TorrentNG/actions/runs/49614004262/job/152806296162) narrowed the timeout to a post-input speech read. The local reader fixtures passed 11 checks. |
| Desktop accessibility | The [live Linux check](../scripts/desktop_atspi.py) used Xvfb, AT-SPI and keyboard input for local and remote setup. Orca 48.1 logged the remote option, URL and password prompts during paced navigation. The synthetic token remained masked. Forward and reverse keyboard bursts reached their intended fields. At 200% in a 760 × 420 window the URL, token, practice and Continue controls were fully visible on focus. The token stayed masked after refocus. Speech can coalesce during fast input. No human listening test was performed. |
| Media managers | [Sonarr 4.0.20.3014 and Radarr 7.0.3.10918](OPERATOR_JOBS.md#test-sonarr-and-radarr-imports-locally) imported local video from two real daemon processes. Both renamed the file through a mapped path and recorded the matching hash in history. After removal through the API, both data copies matched the source. The test used a fictional catalogue record and no indexer. |
| Import workflow | The [Python client test](../scripts/test_tng_qbit_client.py) used qbittorrent-api 2026.11.0, a temporary daemon and a simulated importer. It checked the reported path, original data, imported copy and both current and pinned results after removal. |
| Verification | Local v1, hybrid and pure-v2 rechecks reported the two file lengths correctly. The v2 regression test also restarts, changes a stored path and checks rejection of a same-size replacement. See [native controls tests](../scripts/test_tng_controls.py). |
| Catalogue | A local development daemon built from [d45a3f1](https://github.com/snapetech-org/TorrentNG/commit/d45a3f1) reconciled 50,000 **paused** private entries. Peak resident memory was 239,488 KiB after full sync, 374,128 KiB after a slow reader overlapped changes and 228,048 KiB in the restarted process. These are per-process high-water marks. They do not predict memory with 50,000 active transfers. |
| Catalogue after the removal fix | With the updated snapshot logic, a separate 10,000-entry run passed full and empty sync, concurrent change while a slow reader held an older snapshot, removal and restart. The three peak resident readings were 106,020 KiB, 130,960 KiB and 85,836 KiB. Do not compare the two library sizes as a before-and-after speed test. |
| Mixed storage | The [workload replay](MIXED_WORKLOAD.md) verified 16 MiB transfers in both orders on a virtual volume, alone and during a simultaneous read stream, recheck and move. A separate 12 MiB pair requested per-file cache eviction. These debug runs are correctness evidence only. |
| Packaging | Local Linux builds verified the tarball and Debian package against a temporary key. Each unpacked daemon transferred the practice files using its bundled helper. A [two-version check](../packaging/desktop/SIGNING.md#linux-upgrades-across-versions) verified both detached signatures for each development build using separate disposable keys. Portable upgrade and rollback restored the original executables byte for byte. In a Linux VM dpkg unpacked both versions, downgraded and purged the app. Its temporary root had no system package dependencies. An NSIS package built with fixture payloads accepted a temporary Authenticode signature and failed verification after modification. No production credentials were used. |
| Media inbox | [Publication tests](../scripts/test_tng_publish.py) checked same-device and cross-device copies on Linux, a simulated sync failure, insufficient reserve, altered payload and destination collision. This separate copy test used a local importer. The real managers above used the qBittorrent API. |
| Browser | Chromium exercised the desktop and phone WebUI with mocked API data, including automatic accessibility checks, screenshot comparisons, large-list navigation and narrow controls. Separately, a 390-pixel browser connected to a real local daemon, switched between two search results, opened speed controls and cleared filters. Manual assistive-technology testing and real devices remain outstanding. |

For a local rerun, use a disposable test host, install the optional
[Desktop dependencies](DESKTOP.md#desktop-tools) and
[qBittorrent client](OPERATOR_JOBS.md#rehearse-a-qbittorrent-import), then point
`TORRENTNGD_BIN` at the new daemon.
Tests that require unavailable dependencies or a second filesystem may skip.
Use the linked job for each hosted result. Release signing, provider
qualification, physical storage and soak runs have separate evidence.

```sh
cargo build --locked -p torrentngd
cargo test --locked -p rt-engine -p rt-storage -p rt-peer-wire -p rt-utp -p rt-db -p rt-api-native -p rt-api-qbit -p rt-api-transmission -p rt-api-deluge -p rt-migrate -p torrentngd --lib --bins
TORRENTNGD_BIN="$PWD/target/debug/torrentngd" cargo test --locked --manifest-path crates/torrentng-desktop/Cargo.toml
TORRENTNGD_BIN="$PWD/target/debug/torrentngd" python3 -m unittest discover -s scripts -p 'test_tng_*.py'
python3 -m unittest scripts.test_workflow_runner_policy scripts.test_workflow_security scripts.test_release_notes
(cd webui && npm ci && npm run build && npm run lint && npm test && npm run test:e2e)
```

The [catalogue test](../scripts/test_tng_catalogue.py) adds private, paused
torrents without tracker details. It checks the 199, 200 and 201 row cases,
compares two explicit pages with the complete list, checks isolated add and
removal deltas while a slow reader holds an older snapshot and checks the
catalogue after a daemon restart. For a larger run,
set the row count explicitly. Each run creates a separate temporary database.

```sh
TORRENTNGD_BIN="$PWD/target/debug/torrentngd" TNG_CATALOGUE_ROWS=50000 python3 scripts/test_tng_catalogue.py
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
| 1 | Partial | **Protect a file used by two torrents**<br>Desktop and WebUI preview ownership across up to 1,024 entries. The engine checks shared paths, including Unix parent directory aliases, at submission and execution. Keeping files has an eight-second undo window in the main removal controls. | Test concurrent filesystem replacement, remounted volumes and Windows aliases. Permanent deletion has no undo. |
| 2 | Fixed | **Send completion only for the right transition**<br>The tracker uses the whole payload. Finishing selected files or rechecking existing data no longer creates a fresh completion. The practice tracker observed one completion with zero left. | Run tracker outage and retry scenarios, private tracker acceptance and independent v2 captures. |
| 3 | Fixed | **Return to downloading when a skipped file becomes wanted**<br>A larger selection refreshes the picker, transfer state, tracker and peer scheduling. A restored idle seed now acquires a task. Details separate selected and whole verification. | Exercise lossy peers, resource exhaustion and boundary-heavy packs at scale. Main list percentages still follow the selected transfer. |
| 4 | Fixed | **Stop completion rules touching incomplete downloads**<br>Native completion preview and manual execution exclude unfinished, checking and finalizing entries. | Test automatic replay across a process kill. Historical replay and an override UI remain separate work. |
| 5 | Partial | **Make settings reflect actual enforcement**<br>Native and qBittorrent rate writes share limits. Unsupported behavior switches report errors. | Verify every exposed preference against live traffic, both modes, restart and the effective limit. Finish the compatibility matrix. |

### P1 · Everyday use and moving an existing library

| # | State | What changed | Next check or remaining work |
|---|---|---|---|
| 6 | Fixed | **Keep category and destination together**<br>WebUI category defaults follow category changes until a manual folder override. | Exercise remote paths, saved settings and mount changes on each OS. |
| 7 | Partial | **Make batch add recoverable**<br>The WebUI stages mixed batches, distinguishes already-added torrents, retains failed inputs for retry and keeps up to 1,024 acknowledged review hashes in the current tab for one day. Logout clears the list. Desktop saves acknowledged review hashes by backend and offers Review later. | Test interrupted source uploads across browser restarts. Unacknowledged sources and credentials are never stored. |
| 8 | Fixed | **Make the URL field honest**<br>Native HTTP torrent import shares the bounded outbound fetch policy. The WebUI stages links alongside magnets and files. | Exercise redirects and error presentation on each Bridge adapter. |
| 9 | Fixed | **Show verified progress per file**<br>File progress uses verified piece ranges in the native and qBittorrent APIs. Both file pickers hide virtual padding without renumbering. Pure v2 consults the live bitmap and saves whole-file results through rechecks and restarts. | A dormant v2 torrent can undercount partially verified files. Exercise large sparse trees and additional Bridge clients. |
| 10 | Fixed | **Make sequential mode reversible**<br>On and Off work for mixed selections. Retries skip unchanged items and verify writes. Both settings survived daemon restarts. | Measure cancellation and recovery on very large batches. |
| 11 | Partial | **Preserve seeding limits on edit**<br>Native and qBittorrent paths preserve separate ratio, active seeding time and idle limits. Per-torrent clocks exclude pauses and downtime. The WebUI reads back saved values. | Verify imported legacy settings, global inheritance and equivalence across applications. The last incomplete checkpoint can be lost on a crash. |
| 12 | Partial | **Validate actions before a workflow is saved**<br>Native workflow authoring rejects unsupported actions. Preview and execution check eligibility. | Explain and migrate older rules, with per-action retry where supported. |
| 13 | Partial | **Report the final result of moves and deletes**<br>WebUI follows accepted moves, imports and deletions across a tab reload, including partially accepted batches. It checks the original server job after a timeout and does not resubmit a mutation. Desktop saves the last 100 accepted storage job IDs per backend and retrieves their state after a restart. | Test interrupted moves, remounts, disk-full recovery and retries. Lost requests before receipt delivery still need server-side reconciliation. |
| 14 | Fixed | **Make a full client sync fit large libraries**<br>A full 50,000-row paused qBittorrent sync, empty delta, slow list reader, concurrent change, removal and restart reconciled in a local run. Memory measurements are above. | Repeat on release artifacts with active traffic, larger metadata, multiple stalled consumers and a target hardware budget. |
| 15 | Fixed | **Prevent invisible catalogue truncation**<br>Unspecified and zero qBittorrent list limits returned the full 50,000 hashes. For pages up to 200 rows, limiting simultaneous lookups to eight per request prevented an HTTP 503 on a cold library. The comparison tool detects partial catalogues. | Test each actual consumer, including pagination boundaries during churn. |
| 16 | Partial | **Advertise only running services**<br>Health reports compiled compatibility services more accurately. | Exercise all feature combinations and real Bridge handshakes. Distinguish reachability and permissions. |
| 17 | Partial | **Accept all dropped files**<br>Desktop queues mixed sources for paused review, identifies each submission by number and combines repeated review hashes. | Prove the complete mixed-drop manifest, per-item feedback and duplicate handling in each file manager. |
| 18 | Partial | **Protect an active session on second launch**<br>Desktop forwards new inputs to the active instance. The daemon locks both session and database, and reports its bound loopback port to Desktop. | Repeat cold and warm starts, forced crashes and profile separation on all operating systems. |
| 19 | Partial | **Open links from the operating system**<br>Linux packages and portable installs advertise magnet and torrent support. A GIO launch test passed both sources to a fixture in one action and preserved edited shortcuts and defaults. Windows registration is opt-in. | Add macOS open events and test installation, default changes and uninstall on each OS. |
| 20 | Partial | **Choose contents before payload transfer**<br>WebUI supports mixed batch review, nested folder and filtered selection, available space, paused staging, a confirmed discard that keeps data and metadata-only magnet retrieval. Desktop stages mixed inputs and filters or selects nested folders on local and remote engines. | Resolve payload collisions before starting. Test very large trees and changes made by another client during selection. |
| 21 | Partial | **Finish the download journey**<br>[Desktop](DESKTOP.md#find-finished-downloads) offers folder access, path copying, opt-in alerts and a completion window using the latest 200 stored state changes. It excludes resumed or rechecked seeds. Alert cursors persist across restarts, check up to 1,000 state changes and warn about history gaps. Windows can request a system notification. | Test native delivery and remote handoff. Earlier entries beyond server retention cannot be reconstructed. |
| 22 | Partial | **Give closing the window a clear meaning**<br>Desktop distinguishes minimizing from quitting and local from remote operation. Closing a dedicated pipe requests graceful engine shutdown, including on parent exit. | Verify suspend, logout and graceful Windows exit. Add tray behavior. |
| 23 | Partial | **Ship an obvious, trusted install and upgrade**<br>The [signing workflow](../packaging/desktop/SIGNING.md) supports dedicated or shared identities with pinned publishers, two Apple certificate types, notarization, stapling, Authenticode timestamps and native installation checks. The Windows development installer passed upgrade, rollback and uninstall on a hosted worker. | Verify actual production credentials, signed installs and publisher trust. Test upgrades between distinct released versions. |
| 24 | Fixed | **Explain why a torrent is waiting**<br>WebUI transfer status and Desktop’s Check transfer rank disk availability, lifecycle, outstanding jobs, peer and tracker evidence and configured limits. Both explain a next action and can refresh the evidence. | Mixed failures and changed states are tested on Desktop. Qualify localized guidance and live changes of storage and limits between refreshes. |
| 25 | Partial | **Put speed and queue controls within reach**<br>Both clients expose speed and queue controls. Transfer details show whether a shared ceiling or a per-torrent cap is lower. Desktop can apply an expiring cap and weekly schedules through the daemon. | Test actual enforcement with multiple competing peers and explicit force-start semantics. |
| 26 | Fixed | **Give a first-time user a useful empty screen**<br>An empty WebUI offers a first download. An empty search offers a reset. Desktop offers an add action. | Observe new users completing the journey on real installations. |
| 27 | Partial | **Offer a verifiable network policy**<br>The [Linux supervisor](GUARDED_SERVICE.md) isolates a VPN interface and DNS. The [native daemon](NATIVE_VPN.md) can require persistent Windows WFP filters or a dedicated macOS PF supervisor. Guarded hostname resolution uses an IP-based HTTPS resolver. | Exercise Mac policies on real tunnels and both families on commercial providers, including established flows, endpoint changes and disconnects. The [external tracker test](FIELD_QUALIFICATION.md#commercial-provider-disconnect) covers a subset of traffic. |
| 28 | Partial | **Make tracker identity explicit and portable**<br>Settings show app build, HTTP user agent and peer ID family. An isolated test confirmed distinct per-install suffixes, restart persistence and omission of the suffix from the settings response. | Verify identity portability across platforms and tracker-specific acceptance. A restored session must never run concurrently with its original. |
| 29 | Partial | **Stop work when the intended disk is missing**<br>The Linux supervisor pins the mount view and checks mount identity, the marker, writable state and sync probes. It waits for a stable return and exclusive session ownership before restarting. | Recovery stops the entire service. The host must restore the mount. A stalled NFS mount recovered in a guest. Exercise per-pool isolation and prolonged outages on hardware. |
| 30 | Partial | **Turn backup and restore into a user feature**<br>Desktop Tools can inspect a local session, create keys, encrypt a backup, verify it and restore to a separate folder. The [backup guide](BACKUP_RESTORE.md) explains key custody. A stopped session can select a reconciled paused library through an atomic pointer and roll back. Downloaded files are excluded. | Test active backup restoration across other platforms and NAS failures. Losing the private key prevents decryption. |
| 31 | Partial | **Build a guided migration with an exit path**<br>The [staged import](LIBRARY_TOOLS.md#stage-a-reversible-native-migration) compares source and target settings, checks approved storage, imports paused and leaves the previous session available. Desktop previews, stages, selects and rolls back offline. | Compare more client versions, renamed layouts and inherited settings. Rolling back a session cannot revert payload writes. |
| 32 | Partial | **Make remote setup recoverable**<br>Desktop and CLI support profiles, private token files, system credentials, [pairing and revocation](REMOTE_CONTROL.md) and [Bridge diagnostics](BRIDGE_GRANTS.md). GNOME Keyring passed an isolated CLI and Desktop check. | Run end-to-end Windows Credential Manager and Mac Keychain tests on their operating systems. |
| 33 | Partial | **Test the release people actually replace their client with**<br>Both the Linux tarball and the extracted Debian package ran the built-in practice test and bundled daemon through a two-session magnet transfer, restart and shared-file protection. Tests covered portable upgrades and rollback plus Debian unpack, upgrade, downgrade and purge in a temporary root. | Test dependency installation, upgrades and rollback with production-signed builds on each supported system. |

### P2 · Daily controls, interoperability and operations

| # | State | What changed | Next check or remaining work |
|---|---|---|---|
| 34 | Fixed | **Expose the controls people use every day**<br>Desktop reads server capabilities and exposes categories, tag edits, display names, moves, tracker edits, queue order, speed, file priority and diagnostics. Edits recheck reviewed metadata. Tracker paths and query parameters stay hidden. | Qualify Bridge compatibility separately. Test competing edits, very large moves and tracker tier ordering. The native round trip covers a single torrent. |
| 35 | Partial | **Keep large selections safe across filters**<br>WebUI shows hidden selections, tracks identities across pages and refuses incomplete selection fetches. | Test concurrent collection changes, expiration and bulk operations under churn. |
| 36 | Partial | **Design a phone layout around current transfers**<br>Phone rows show progress, state, speed and remaining time. Users can switch to the table. A bottom toolbar and secondary controls were exercised at 320, 390 and 430 CSS pixels. | Test the full journey with large text, RTL, assistive technology and real touch devices. |
| 37 | Partial | **Bring desktop accessibility and languages closer to WebUI**<br>[Desktop](DESKTOP.md#language-and-accessibility) tests setup in four languages. Orca and NVDA reported setup fields and protected synthetic input. Linux tests also covered zoom. [NVDA and VoiceOver checks](DESKTOP.md#nvda-and-voiceover-qualification) require real reader output and OS focus. | Qualify full workflows with listeners, including interruptions, error recovery, fonts, long strings and RTL. |
| 38 | Partial | **Explain connectivity without guesswork**<br>Settings can watch for new parsed TCP and µTP greetings over 60 seconds, by IPv4 or IPv6. A live loopback check verified TCP evidence and restart reset. The result does not claim internet or VPN reachability. | Test external inbound reachability from a separately controlled host, mapping expiry, router controls, CGNAT, VPN and IPv6 routes. |
| 39 | Partial | **Close protocol gaps by measured demand**<br>Direct µTP and TCP transfers in both directions passed on IPv4 loopback with libtorrent. Direct v2 connections accept the expected truncated digest even when the optional hybrid upgrade flag is absent. See the [transport checks](PRACTICE.md#independent-client-check). | Qualify IPv6 listeners, packet loss, NAT traversal, proxies, mixed transports and additional clients. Private outgoing peers still use TCP. |
| 40 | Partial | **Turn tracker editing into a private-library workflow**<br>[Desktop, WebUI and CLI](REMOTE_CONTROL.md#review-private-tracker-rotations) review same-site HTTPS changes across 1–256 private torrents. A receipt binds selected hashes, trackers and tiers. The daemon rejects stale reviews, preserves tiers and commits one torrent at a time. | Desktop and WebUI accept masked URLs. The CLI and optional file tool use a private change file. Check site-specific rules and provider policies separately. A multi-torrent commit is not atomic. |
| 41 | Partial | **Put private tracker rules in one place**<br>[Commitment checks](OPERATOR_JOBS.md) compare supplied site policy, local progress and recorded credit from Desktop or CLI. | Obtain tracker-specific freshness information and handle mixed policy conflicts without treating local upload as tracker credit. |
| 42 | Fixed | **Complete the feed and watch-folder journey**<br>Desktop and CLI can read and change [remote automation plans](REMOTE_CONTROL.md), including feed credentials, with stale revision rejection. Operators with administrator credentials can search the inbox and release individual failed or uncertain submissions. | Test credential rotation with the intended provider. Remote plan files are sensitive and the editor must keep them private. |
| 43 | Partial | **Make recurring rules inspectable**<br>Native jobs retain attempts across restarts. The ledger records action samples. Scheduled category cycles and overlapping destinations are rejected. | Ordered replay highlights indirect rule dependencies across event kinds. Check policy-specific conflicts against live scheduled actions. |
| 44 | Partial | **Offer household and server scheduling**<br>A standalone daemon runs [native schedules](OPERATOR_JOBS.md#run-schedules-in-torrentngd) independently. Quitting a bundled engine stops its jobs. They support weekday and overnight windows, time zones, condition markers and manual changes. Desktop edits overlapping calendar windows and timers. Live reload suspends new jobs on invalid edits. Linux can read ALSA playback, battery discharge and interface state. | Qualify conditions on physical devices and other operating systems. |
| 45 | Fixed | **Manage incomplete data and handoff to media tools**<br>The daemon [stages incomplete data](STAGING.md), preserves existing seeds and moves completed payloads using the storage journal. Desktop exposes these settings. A two-daemon transfer passed a cross-device move and restart. Another moved a selected file, enabled a second after restart and announced full completion exactly once. Media managers also completed mapped imports through the qBittorrent API. | Explicit alternate roots keep their own placement. Avoid changing roots with staged data. Qualify physical NAS movement separately. |
| 46 | Partial | **Prove recovery on real storage**<br>A [Linux test](GUARDED_SERVICE.md#reproduce-the-checks) checked wrong, missing and read-only mounts, network loss and same-size corruption. [Guest interruption tests](FIELD_QUALIFICATION.md) covered abrupt restart and server-only outages during NFSv4.2 and SMB 3.1.1 scratch writes and active peer downloads. | Test physical NAS power loss, cache durability, prolonged I/O hangs and interrupted moves on separate machines. |
| 47 | Fixed | **Publish working integration recipes**<br>The [reproducible integration test](OPERATOR_JOBS.md#test-sonarr-and-radarr-imports-locally) runs real Sonarr and Radarr builds through download-client validation, queue matching, import, rename, history and removal with data retained. | This covers completed download handling. Live indexer grabs, manager-initiated deletion and separate NAS hosts are outside the tested recipe. |
| 48 | Partial | **Separate remote users and automation privileges**<br>Native viewer, operator, playback and fixed-folder inbox tokens can be paired and revoked. [Bridge viewer and operator grants](BRIDGE_GRANTS.md) restrict methods and return a reduced catalogue. Scoped accounts cannot use administrative compatibility routes. | Bridge credentials are configured separately. Per-user browser sessions and scoped compatibility access remain open. |
| 49 | Partial | **Measure performance by workload and release**<br>A [Linux workload runner](MIXED_WORKLOAD.md) records executable digest, payload throughput, per-process CPU seconds per GiB, peak memory, service latency through p99, filesystem details and optional CPU package energy. Local development trials verified the data. | Publish repeated matched hardware and release results, comparisons and power measurements. |
| 50 | Partial | **Make release quality legible**<br>Build IDs, a linked readiness register, package signature checks, mixed workload reports and platform-specific setup guides distinguish development evidence from releases. | Qualify each published asset and surface current hosted workflow results, signatures and support limits at release time. |
| 51 | Fixed | **Make support reports useful without exposing a library**<br>Desktop and WebUI both let users select and preview sections before copying. The browser freezes the snapshot, filters nested data and offers manual selection if clipboard access fails. Tests exclude unrecognized fields and private error content. | Review the output before sharing. Test the workflow in additional browsers and repeat the privacy checks when adding fields. |
| 52 | Fixed | **Complete creation and sharing tools**<br>Desktop and CLI can create v1, hybrid and v2 torrents, [verify exact local data and start sharing](LIBRARY_TOOLS.md#seed-existing-files). A fresh libtorrent client received the originals in all three formats. A change during adoption left the torrent paused. | Exercise high file counts, large local libraries, platform path rules and independent tracker policies. The optional tools require Python and libtorrent. |
| 53 | Partial | **Replace jargon in ordinary settings**<br>Setup and file selection describe where data goes. Transfer guidance explains waits and limits. Desktop common controls now support three additional languages. | Test comprehension with first-time users and explain the remaining expert terms within advanced settings. |
| 54 | Partial | **Measure mixed loads on real disks**<br>The [mixed workload](MIXED_WORKLOAD.md) measures concurrent 128 KiB reads, verification, a same-volume move and a real peer transfer. It supports per-file cache hints. Two alternating pairs on each of tmpfs and virtual ext4 passed verification. Hardware counters were unavailable. | Run it on known SSDs, rotating disks and NAS volumes under reproducible load, with topology, cache state and tail latencies recorded. |

### Ideas · Optional features

| # | State | What is usable | What remains |
|---|---|---|---|
| 55 | Partial | **Show a transfer timeline that answers “What changed?”**<br>WebUI gives event-specific explanations, timestamps and state transitions. It distinguishes completed data and renewed download demand from transitions that have no recorded cause. | Workflow runs now record actor, reason and correlation ID. Extend these fields to individual operator actions. Never infer causality from event order. |
| 56 | Partial | **Show the space a removal would actually free**<br>Both main clients show the removal impact across a selection. Estimates use allocated blocks where available and exclude hardlinks and unmeasured files. Shared files block payload deletion. | Measure on snapshot, reflink, network and Windows filesystems. Exact post-deletion space is filesystem dependent. |
| 57 | Fixed | **Find existing bytes before downloading again**<br>Desktop and CLI find and verify renamed data. Complete originals can be adopted in place. Renamed and partial trees can be staged, added paused and rechecked after preview. A live daemon confirmed reusable and missing bytes on v1, hybrid and v2. | With two same-size candidates, the incorrect one failed verification. After a reviewed choice a loopback tracker recorded 16 KiB downloaded for a 48 KiB payload. Check nonaligned pieces and large NAS trees. |
| 58 | Partial | **Rehearse a migration while the old client keeps working**<br>Read-only previews compare importable policies and file selection. Desktop checks a private metadata snapshot against the source, binds approval to the preview and verifies staged payloads before selection. Rollback keeps both sessions. | Exercise live writers with client-specific snapshot facilities. Stop other clients before switching. |
| 59 | Fixed | **Replay a proposed rule against last week**<br>Desktop Tools and CLI can replay proposed rules against retained history, report conflicts and flag missing evidence. Preview executes no real actions. | The ordered preview detects cycles and summarizes moves per destination. Compare with longer real histories beyond the last 1,000 events. |
| 60 | Partial | **Offer “Finish this first” with a realistic window**<br>Desktop and CLI set a durable server timer. Expiry survives a killed daemon. Explicit edits supersede timers. CLI watch resets the estimate on source loss and suppresses unstable rates. | Validate estimates across real peer churn and rare pieces. Connected peers may lack the next piece. |
| 61 | Partial | **Give active media playback priority over maintenance**<br>[Playback priority](STAGING.md) uses a local marker, Linux ALSA activity or expiring player reports. It reserves foreground service, paces maintenance under contention and limits continuous-playback move deferral. A [paired replay](MIXED_WORKLOAD.md#compare-native-playback-priority) checked scheduler activation and data integrity. | Measure sustained real media playback on rotating disks and NAS devices. The short virtualized trial does not establish a latency advantage. |
| 62 | Partial | **Schedule seeding by scarcity and commitments**<br>Desktop and CLI present seeding advice using observed connections, ratios and supplied site commitments without automatically stopping torrents. | Test freshness and tracker-specific allowances before automatic scheduling. Connected seeds do not measure total copies. |
| 63 | Partial | **Send a download to the right machine**<br>Desktop Tools and CLI compare named servers, check for duplicates and space, send a paused torrent and [pair devices](REMOTE_CONTROL.md). | Add browser routing and Bridge submission profiles. An inbox grant cannot browse a catalogue. |
| 64 | Partial | **Offer a built-in practice download**<br>Desktop offers a first-run practice download with a progress log, temporary sessions and automatic cleanup. The built-in test runs without Python. Both the extracted Debian package and the Linux archive passed all five checks with no Python executable available. | Check the full practice journey with screen readers and the signed Mac and Windows installers. |
| 65 | Partial | **Give integrations a self-test before migration**<br>Desktop and CLI compare API catalogues. The read-only [manager check](OPERATOR_JOBS.md#check-an-existing-media-manager) covers active Sonarr and Radarr profiles, categories, mapped storage and manager-side visibility. Both real managers passed it and imported a generated test video. | Qualify additional manager releases, reverse proxy arrangements and split-host permissions. |
| 66 | Partial | **Support search without making it a prerequisite**<br>Ctrl or Command plus K searches the connected server beyond the loaded page and opens common actions. Choosing a result cancels older pending search text. Desktop and CLI search saved results from explicitly configured RSS and Atom sources. Inbox-only mode never submits a torrent. Desktop pages through searches with Unicode lowercase matching. A 5,201-row test covered expiry, the 5,000-entry cap and inserts during paging. | Add remote search and test retention over long-running jobs. |
