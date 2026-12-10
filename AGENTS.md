## Runner policy — current owner directive, 2026-11-13

Use compatible public GitHub-hosted runners by default for build, test, scan,
package, release, and delivery jobs. Preserve each job's native OS and
architecture. Use private ephemeral JIT only when a lane requires hardware,
network, storage, or tooling unavailable on a compatible hosted runner. Do not
route a job to private JIT because hosted capacity is busy or slow, and do not
retry hosted failures automatically on private JIT.

Keep public-fork code secret-free with minimal permissions. Use disposable
hosted runners; add stronger isolation only when the job's trust or egress
requirements need it. Preserve active builds and other agents' work. Do not
restart the broker while it owns guests. Validate workflow revisions on the
runner class they select; reruns use their original workflow revision.

Any repository notes that still require private JIT for ordinary hosted-capable
jobs are superseded by this owner directive.

CodeQL is allowed (owner directive, 2026-11-21); the 2026-10-30 disable is
withdrawn.

## Routine release soak policy — owner directive, 2026-11-14

Short, transfer-churn, and 24-hour soaks are optional for routine releases.
Missing, stale, incomplete, or failed soak evidence is informational by default
and must not block a release. A release that specifically needs soak
qualification opts in with `TNG_REQUIRE_SOAK=1`; certification status and
readiness gates then require the configured soak evidence. The legacy
`TNG_DEFER_24H_SOAK=1` flag remains supported when soak is not required.
Releases without soak evidence make no long-duration stability claim.
Feature-specific rollout acceptance requirements remain scoped to that feature.

## Routine release qualification policy — owner directive, 2026-12-10

Routine releases do not require the comprehensive headless QA campaign or a
clean result from `scripts/release_readiness_gate.sh` / `scripts/release_evidence_suite.sh`.
Use the release workflow's exact-tag validation, native quality, MSRV,
dependency security, authenticated release smoke and restore, platform builds,
container scans/smokes, checksums, and publication jobs as the release gates.
Require those release jobs and current main-branch CI/security checks to pass
for the exact source being published. The comprehensive certification suite is
an opt-in qualification program for feature-specific rollout decisions,
hardware/public-network claims, or an explicitly requested soak. Its missing,
stale, skipped, or warning rows do not block routine releases by themselves.
Keep user-facing claims within the evidence actually collected.

## Git delivery

Standing authorization applies to task commits and pushes. Commit focused
milestones and push promptly to the remote default main/master branch, following
applicable review rules. Stage only task-owned changes, preserve unrelated work,
omit secrets, and never rewrite published history or make empty commits.
