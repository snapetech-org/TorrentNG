# Security scanning

Run `./scripts/security-scan-local.sh` to scan this checkout locally. Semgrep Community Edition uses the free `p/default` community rules with metrics disabled; the source stays on the machine. The rule pack is fetched from the public Semgrep Registry when it is missing or refreshed, so the first scan needs network access. For a disconnected run, set `SEMGREP_CONFIG` to a local rules directory and `SEMGREP_OFFLINE=1` after caching the Semgrep package.

Semgrep runs on supported source and security configuration. It defaults to two worker jobs for memory-limited environments; set `SEMGREP_JOBS` to change that. Trivy selects `secret` for source/config, `vuln` when dependency manifests or lockfiles are present, and `misconfig` for container, workflow, Kubernetes, Helm, or Terraform files.

The installed pre-commit hook runs Semgrep on staged source/config files; Trivy runs during full local scans and any configured CI workflow.

A weekly GitHub-hosted job runs the current official Semgrep CE image and refreshes `p/default` rules; scan output is retained as a 14-day artifact. The same job remains manually dispatchable from `main`.

The weekly Trivy filesystem job uses the current Trivy release and refreshes its vulnerability database. It scans the checked-in dependency manifests and lockfiles, secrets, and deployment configuration, and fails on HIGH or CRITICAL findings. The same job remains manually dispatchable from `main`.

Scans report findings without failing by default so existing findings can be triaged. Set `SEMGREP_FAIL_ON_FINDINGS=1` or `TRIVY_EXIT_CODE=1` to make a local scan fail on findings. Trivy downloads its vulnerability and check databases automatically; use `TRIVY_OFFLINE=1` only after those databases are cached. The default timeout is 20 minutes for slow first downloads; set `TRIVY_TIMEOUT` to change it.

Run `./scripts/update-security-tools.sh` to refresh the local Semgrep package cache, pull the current Semgrep fallback image, and refresh Trivy's database. Public scan workflows use weekly schedules to exercise current scanner releases and rules. Existing private runner workflows retain their current version and runner policy.

Semgrep uses the POSIX I/O backend by default for compatibility with restricted Linux runners. Set `SEMGREP_EIO_BACKEND` only if your runner needs a different backend.

## Reviewed Semgrep exceptions

`.semgrepignore` excludes only archived source snapshots under
`certification/reports/TorrentNG-deep-audit-*/source/`; the live files remain
in the scan. Inline `nosemgrep` annotations document protocol-required
BitTorrent v1 SHA-1 hashes, owner-only directory modes, runtime entrypoints
that drop privileges, and a GPG marker string that contains no key material.

## RustSec advisory policy

All five active Rust lockfiles are audited without advisory exceptions:
`Cargo.lock`, `sidecar/Cargo.lock`, `fuzz/Cargo.lock`,
`crates/torrentng-desktop/Cargo.lock`, and
`scripts/transfer_rebuild/urtorrent_runner/Cargo.lock`. The sidecar's vendored
OpenID Connect dependency resolves `rsa 0.10.0` and `crypto-bigint 0.7.11`,
which include the RustSec fixes for `RUSTSEC-2023-0071` and
`RUSTSEC-2026-0387`. The transfer-rebuild helper's `serde_json` was updated to
1.0.157 for three RustSec advisories issued on December 6, 2026.

RustSec may still report unmaintained crates without a fixed release: `paste`
in the root workspace, `chrono` in the sidecar, and `ttf-parser` plus the
`zvariant` family in the desktop dependency graph. These are maintenance
warnings, not known vulnerability advisories, and remain visible in audit
output rather than being suppressed.
