# Desktop signing and qualification handoff

**15 December 2026. The next action belongs to the signing administrator.**
Grant TorrentNG access to the approved publisher identities and Apple
notarization service. Confirm which credentials are available to the
protected release jobs before requesting a production build.

## What is blocking production signing

TorrentNG accepts the input names used by
[Pleazyng's build](https://github.com/snapetech-org/pleazyng/blob/91d7618e03cd174916b5397da779aa13104544bf/.github/workflows/build.yml).
The [Mac check](https://github.com/snapetech-org/TorrentNG/actions/runs/49583774274/job/152682021292)
and [Windows check](https://github.com/snapetech-org/TorrentNG/actions/runs/49583774274/job/152682022143)
both reported incomplete shared and dedicated input groups and incomplete
publisher settings in the selected TorrentNG deployment context.
These checks used presence flags only. They do not determine whether a
specific key exists in Pleazyng or in an inactive signing environment.

No private key was retrieved from Pleazyng. Its workflows and settings were
left untouched. No production package was signed, sent to Apple or published.

## Administrator checklist

1. Open [TorrentNG environments](https://github.com/snapetech-org/TorrentNG/settings/environments).
   Protect the signing environments below with required reviewers and a
   main branch restriction. Identify the certificate owner and the
   independently verified publisher and team names.
2. For the shared input names, set the environment variable
   `TNG_SIGNING_SOURCE` to `shared` in each corresponding GitHub environment.
   Have the signing owner provision the secrets there from the approved
   credential store. For an existing organization secret, check the
   [repository access policy](https://github.com/organizations/snapetech-org/settings/secrets/actions).
   Prefer environment secrets for private keys so unrelated jobs cannot use
   them. An input scoped to Pleazyng alone is unavailable in TorrentNG.
   Never print, commit, upload as an artifact or send a secret in chat.
3. Configure the public settings below. If the approved key lives in hardware
   or a signing service, record the service name and access policy and
   integrate its native signer before enabling trusted builds. Keep the
   key in the service.
4. Check Linux too. The repository switch covers all desktop release jobs.
   After the environments are ready, set the [repository Actions variable](https://github.com/snapetech-org/TorrentNG/settings/variables/actions)
   `TNG_TRUSTED_DESKTOP` to `1` to select the protected environments.
   Otherwise the workflow selects `desktop-build`. Keep production
   credentials out of that development environment.

| Environment | Secret names for the signing owner | Variables for the release owner |
| --- | --- | --- |
| `desktop-signing-macos` | `MACOS_CERTIFICATE_BASE64`, `MACOS_CERTIFICATE_PASSWORD`, `APPLE_TEAM_ID`, `APPLE_API_PRIVATE_KEY`, `APPLE_API_KEY_ID`, `APPLE_API_ISSUER_ID` | `TNG_SIGNING_SOURCE=shared`, `TNG_MAC_SIGN_IDENTITY`, `TNG_MAC_INSTALL_IDENTITY` |
| `desktop-signing-windows` | `WINDOWS_SIGNING_CERTIFICATE_BASE64`, `WINDOWS_SIGNING_CERTIFICATE_PASSWORD` | `TNG_SIGNING_SOURCE=shared`, `TNG_WINDOWS_CERT_SHA1`, `TNG_WINDOWS_TIMESTAMP_URL` |
| `desktop-signing-linux` | `TNG_LINUX_PRIVATE_PEM` | `TNG_LINUX_VERIFY_PEM` |

**Apple requires two identities for this distribution.** Use the full
Developer ID Application and Developer ID Installer identity names from the
same team. Check that the certificate bundle includes both private keys.
If the Installer identity is separate, add `TNG_MAC_INSTALL_P12_BASE64`
and `TNG_MAC_INSTALL_P12_PASSWORD`. Supply the shared Apple API key in
its original multiline format. Confirm the key has notarization access.

**Windows requires a code-signing identity.** Confirm availability with
the signing owner. The Windows inputs are optional in Pleazyng. Pin the
expected thumbprint and an HTTPS RFC 3161 timestamp service. For separate
TorrentNG credentials, use the [dedicated input table](../packaging/desktop/SIGNING.md#configure-the-manual-release-workflow)
instead and leave the source set to `dedicated`.

## Verify without publishing

Run [Desktop signer availability](https://github.com/snapetech-org/TorrentNG/actions/workflows/signing-readiness.yml)
on main with the GitHub runner pool. Select `deployment=protected` to check
all three protected environments before enabling `TNG_TRUSTED_DESKTOP`.
Create and protect those environments before selecting this option.
Approve only the expected protected jobs. Record the run URL, selected environments, credential source and
missing groups. A green presence check alone cannot prove certificate
validity, private key access, approval by Apple or installer trust.

Use [Native desktop qualification](https://github.com/snapetech-org/TorrentNG/actions/workflows/native-qualification.yml)
for the development install, upgrade, rollback and removal checks. Both
versions are built from one source revision. Windows passed the
[development lifecycle](https://github.com/snapetech-org/TorrentNG/actions/runs/49582762730/job/152678422981).
Keep the publishing workflow separate. Run it only for an authorized
release from the exact validated tag and main commit.

For final sign-off retain the commit, run URLs, package digests, expected
publisher, public certificate identifiers, verified timestamp, Apple
submission results, stapling and Gatekeeper results and native install
records. Verify an upgrade from a real prior release while preserving
settings and downloads. Record failures in the [readiness register](CLIENT_READINESS.md).

## Other qualification needing a lab

| Owner | Access and test | Evidence to retain |
| --- | --- | --- |
| Desktop QA | An interactive Mac with VoiceOver and Accessibility permission. Run the [reader checks](DESKTOP.md#nvda-and-voiceover-qualification) and the native Mac job. [NVDA first-run checks passed](https://github.com/snapetech-org/TorrentNG/actions/runs/49583191145/job/152679986688) on Windows. | Reader, OS and build versions, navigation and speech results, protected-field check, listener assessment of a complete download. Exclude transcripts containing user data. |
| Network QA | A licensed VPN test profile on isolated hosts with [native enforcement](NATIVE_VPN.md), an independent management route and a controlled [HTTPS and UDP observer](FIELD_QUALIFICATION.md#commercial-provider-disconnect). | Confirmed exit addresses before and after reconnection, outage observations, both IP families, DNS, tracker, UDP and established peer traffic. Keep account credentials private. |
| Storage QA | A disposable physical NAS, separate client, empty NFS and SMB shares and an authorized power controller. Use the [power-loss procedure](FIELD_QUALIFICATION.md#loss-of-storage-power). Never interrupt a production array. | Firmware, cache policy, protocol and mount options, power timeline, payload digest, SQLite integrity and piece recheck. A guest reset leaves physical caches powered. |
