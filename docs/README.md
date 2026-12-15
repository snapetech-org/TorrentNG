# TorrentNG Docs

Start here when choosing, testing, or operating TorrentNG.

TorrentNG provides one WebUI and automation API for its built-in Engine and
supported connections to qBittorrent, rTorrent, Transmission, and Deluge. With
an existing client, that client keeps control of transfers and files. With the
Engine (`torrentngd`), TorrentNG manages transfers, storage, and saved state.
Supported features vary by client; the compatibility guides list the limits.

## Product arrangements

- [Setup experience contract](development/setup-experience-contract.md) - how
  Desktop, Server, and WebUI Bridge setup should build on their existing modes.
- [DESKTOP.md](DESKTOP.md) - TorrentNG Desktop native app: install, Local vs
  remote mode, resource design, and the Desktop / Server / WebUI Bridge naming table.
- [ENGINE_REWRITE.md](ENGINE_REWRITE.md) - practical guide to compatible-client
  integrations, the TorrentNG client, and migration/comparison behavior.
- [ENGINE.md](ENGINE.md) - deeper TorrentNG client design and crate layout.
- [ARCHITECTURE.md](ARCHITECTURE.md) - runtime component diagrams for the
  WebUI, compatible clients, and the TorrentNG client.
- [ROADMAP.md](ROADMAP.md) - historical track plan and current TorrentNG client rewrite
  acceptance criteria.
- [PROJECT_GAP_AUDIT.md](PROJECT_GAP_AUDIT.md) - current whole-project gap
  audit across roadmaps, storage, memory, WebUI, compatibility, interop,
  security, and release evidence.
- [BACKEND_AUDIT_BURN_DOWN.md](BACKEND_AUDIT_BURN_DOWN.md) - canonical,
  evidence-backed remediation ledger for the TorrentNG client/backend audit; this is the
  release-facing source of truth for open findings and unsupported claims.
- [BACKEND_BURNDOWN_RELEASE_20260902.md](BACKEND_BURNDOWN_RELEASE_20260902.md) -
  exact release-artifact smoke evidence and explicit blockers from the focused
  backend burn-down run.
- [WEBUI_AUDIT.md](WEBUI_AUDIT.md) - torrent-table alignment, status semantics,
  field coverage, and the remaining cross-client projection gaps.
- [RELEASE_EVIDENCE.md](RELEASE_EVIDENCE.md) - routine release workflow and
  optional comprehensive qualification runbooks.
- [AT_HOME_VALIDATION.md](AT_HOME_VALIDATION.md) - an opt-in clean-commit
  hardware, interoperability, soak, and broad qualification sequence.
- [Release-note fragments](../release-notes/README.md) - contribution and
  validation rules for the release notes published to GitHub and Discord.

- [SWARM_SWITCH.md](SWARM_SWITCH.md) - public/private swarm comparison, compatible
  payloads, reversible recovery sessions, and retained-copy deletion.

## Deploy And Operate

- [Installation and verification](../packaging/desktop/SIGNING.md) covers
  signatures, attestation and the release workflow.
- [Linux VPN and storage recovery](GUARDED_SERVICE.md) covers a dedicated
  network namespace, protected mounts and checks before restarting.
- [Trial migration](LIBRARY_TOOLS.md#stage-a-reversible-native-migration)
  prepares a paused session with explicit download folders.
- [Native automation](OPERATOR_JOBS.md#run-schedules-in-torrentngd) and
  [media manager tests](OPERATOR_JOBS.md#test-sonarr-and-radarr-imports-locally)
  cover unattended jobs and completed downloads.
- [Client readiness](CLIENT_READINESS.md) lists the tested scope and gaps.
- [TorrentNG client deployment guide](NATIVE_DEPLOYMENT.md) - production
  `torrentngd` deployment with Compose, systemd, Kubernetes, metrics, and certification.
- [DEPLOYMENT.md](DEPLOYMENT.md) - compatible-client WebUI/API deployment.
- [CONFIGURATION.md](CONFIGURATION.md) - TorrentNG client and compatible-client
  WebUI/API service configuration.
- [OIDC authentication](OIDC_AUTHENTICATION.md) - exact provider callback, admission policy, operator-session behavior, recovery, Apple setup, and troubleshooting.
- [CRASH_SAFETY.md](CRASH_SAFETY.md) - how the TorrentNG client survives power
  loss and crashes: the durability barrier, completion gate, host-crash
  recovery, allocation audit, read-back verification, storage trust ratings,
  every option, and what the WebUI and API show.
- [TRACKER-IDENTITY.md](TRACKER-IDENTITY.md) - rTorrent/libtorrent tracker
  identity policy for the compatible-client integration and TorrentNG client.
- [BACKUP_RESTORE.md](BACKUP_RESTORE.md) - TorrentNG-client state backup, restore, and
  migration rollback.
- [MIGRATION.md](MIGRATION.md) - `torrentngd migrate` (import) and
  `torrentngd export` (reverse / leave) for rTorrent, qBittorrent, Deluge,
  Transmission, uTorrent, BiglyBT, Tixati, and generic state, with fidelity
  rules and rollback.

## APIs And Compatibility

- [API.md](API.md) - TorrentNG REST, qBittorrent-compatible, Transmission, Deluge,
  health, metrics, and auth surfaces.
- [RTORRENT_LIBRARY_API.md](RTORRENT_LIBRARY_API.md) - the explicitly
  library-only rTorrent XML-RPC boundary, credential contract, and why it is
  not mounted as an HTTP server.
- [CLIENT_COMPATIBILITY_MATRICES.md](CLIENT_COMPATIBILITY_MATRICES.md) -
  capability-aware compatibility target, current status, and certification backlog.
- [INTEGRATION_COMPAT.md](INTEGRATION_COMPAT.md) - compatible-client and
  TorrentNG client compatibility test coverage.
- [INTEROP_MATRIX.md](INTEROP_MATRIX.md) - Docker client matrix across
  torrentngd, qBittorrent, Transmission, Deluge, rTorrent, local fixtures, and
  official public Linux torrents.
- [STORAGE_PHASE_B_TEST_MATRIX.md](STORAGE_PHASE_B_TEST_MATRIX.md) - focused
  matrix for storage topology, auto preallocation, peer-read locality, and
  per-device elevator work.
- [STORAGE_MEMORY_GAP_REGISTER.md](STORAGE_MEMORY_GAP_REGISTER.md) - current
  storage and memory gaps that still need implementation or hardware evidence.
- [ENGINE_REWRITE_BURNDOWN.md](ENGINE_REWRITE_BURNDOWN.md) - implementation
  checklist for the TorrentNG client rewrite.
- [TRANSFER_CORE_REBUILD.md](TRANSFER_CORE_REBUILD.md) - active plan and
  tracker for the audited transfer-core rebuild (findings, gates, 63 tickets).
- [Transfer-core audit source](rebuild-pack/TorrentNG_Code_Audit_and_Rebuild_Blueprint.pdf) -
  original 17 Oct 2026 audit PDF and its audited revision/hash in the plan.
- [TRANSFER_CORE_REFERENCE_EVALUATION.md](TRANSFER_CORE_REFERENCE_EVALUATION.md) -
  provisional native-versus-maintained-engine decision and replacement gates.
- [TRANSFER_CORE_CAPABILITIES.md](TRANSFER_CORE_CAPABILITIES.md) - current
  native and shared-core capability boundaries, integration state, and evidence
  gates.
- [TRANSFER_CORE_TICKET_TEMPLATE.md](TRANSFER_CORE_TICKET_TEMPLATE.md) - scope,
  ownership, compatibility, and evidence template for rebuild tickets.
- [TRANSFER_CORE_ACTIVE_SPECS.md](TRANSFER_CORE_ACTIVE_SPECS.md) - detailed
  acceptance for the picker, storage ownership, geometry, measurement,
  observability, and worker-backed persistence slices now in progress.
- [TRANSFER_CORE_OBSERVABILITY.md](TRANSFER_CORE_OBSERVABILITY.md) - current
  metric owners, scrape passivity contract, and known gaps.
- [Transfer rebuild measurement contract](../certification/transfer-rebuild/measurement-contract.md) - immutable provenance, client identity, timing boundaries, observer counters, and trial outcomes.
- [Transfer rebuild harness](../scripts/transfer_rebuild/README.md) - pinned client adapters, fixture controls, independent ceilings, and artifact validation.
- [Transfer rebuild harness](../scripts/transfer_rebuild/README.md) - independent Linux process observer, pinned client adapters, fixtures, and evidence validation.
- [Storage evidence contract](../certification/transfer-rebuild/storage-evidence-contract.md) - storage lifecycle states, operation ownership, barriers, and deterministic fault cases.

## Performance And Test Evidence

- [Performance research index](research/README.md) - current and best measured
  results, exact candidate configurations, trade-offs, reverts, reviews, and
  historical evidence.
- [Current five-client comparison](research/current-client-comparison.md) -
  three randomized local-seed rounds against qBittorrent, Transmission,
  Deluge, and rTorrent with source provenance and caveats.
- [Full comparison report and raw evidence](../certification/reports/TorrentNG-current-client-comparison-20261024/README.md) -
  all 15 verified transfers, per-round CPU and memory profiles, host pressure,
  logs, image pins, and reproduction configuration.
- [Client performance benchmark](CLIENT_PERFORMANCE_BENCHMARK.md) - run
  controlled local-seed, controlled-download, public-download, and idle
  comparisons and interpret their CPU and memory categories.
- [Historical benchmark detail archive](research/client-performance-benchmark-archive.md) -
  preserved earlier results and experiments.
- [Backend performance claims audit](BACKEND_PERFORMANCE_BENCHMARKS.md) and
  [performance scale-claims audit](PERFORMANCE_SCALE_CLAIMS_AUDIT.md) - claims,
  evidence boundaries, and outstanding measurement gaps.
- [Dated client performance results](../certification/reports/client-performance-benchmark-20261013.md) -
  public Debian ISO download and controlled seeding measurements, limits,
  image versions, and combined raw CSV samples.

## Security And Review

- [Security scanning](security-scanning.md) - local and hosted Semgrep, Trivy,
  and RustSec scanning, including the reviewed dependency-advisory exception.
- [SECURITY_REVIEW.md](SECURITY_REVIEW.md) - script workflow and WebUI/API
  service policy review notes.
- [THREAT_MODEL.md](THREAT_MODEL.md) - threat model for exposed surfaces.
- [AUDIT.md](AUDIT.md) - Historical Track 1 rTorrent/ruTorrent integration audit and mitigations.
- [PRE_ENGINE_TODO.md](PRE_ENGINE_TODO.md) - historical archive of pre-TorrentNG-client
  completion work.
