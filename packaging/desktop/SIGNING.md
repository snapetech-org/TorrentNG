# Signing desktop packages

For signing access and current test needs, start with the
[administrator handoff](../../docs/SIGNING_AND_QUALIFICATION_HANDOFF.md).

Use the signing environment of the appropriate native build machine. Keep
private keys outside the checkout and outside the output folder. Set
`TNG_REQUIRE_SIGNING=1` on a signing build. A missing identity or failed
verification aborts packaging. Use a fresh output directory. Files from an
older run are not removed automatically.

| Target | Build inputs | Verification |
| --- | --- | --- |
| Linux | Set `TNG_LINUX_SIGNING_KEY` to an OpenSSL PEM signing key file and `TNG_LINUX_PUBLIC_KEY` to its trusted public PEM file. Use an ECDSA P-256 or RSA key suitable for SHA-256. | OpenSSL verifies each detached .sig against the supplied public key before the tarball or Debian package leaves staging. Publish the trusted key through an independent channel. |
| macOS | Set `TNG_MAC_SIGN_IDENTITY` to the full Developer ID Application certificate name in the signing keychain. For trusted builds, also set `TNG_MAC_INSTALL_IDENTITY` to the full Developer ID Installer identity and `TNG_NOTARY_PROFILE` to an existing notarytool keychain profile. | The build signs the helper and app with hardened runtime and timestamps, verifies the bundle and signs and verifies the disk image. With a profile it waits for notarization and validates the stapled ticket. Without an identity a development build uses ad hoc signing. |
| Windows | Set `TNG_WINDOWS_CERT_SHA1` to the certificate store thumbprint and `TNG_WINDOWS_TIMESTAMP_URL` to the HTTPS RFC 3161 service used by your signer. Put Windows SDK signtool.exe on PATH. | The executables, registration script, installer and uninstaller receive SHA-256 Authenticode signatures and timestamps. Each must pass verification. The thumbprint identifies the certificate. It does not select the file digest algorithm. |

## Configure the manual release workflow

A release builds a per-user Windows installer with NSIS and keeps the
portable ZIP. The installer registers optional file and magnet handlers
without taking over defaults. The hosted Windows check installs twice,
runs the installed daemon and uninstalls while preserving an unrelated
file. Linux ships a Debian package and portable archive. The Mac disk
image uses an ad hoc signature until a signing identity is configured. A trusted release also requires
the Installer identity and produces a notarized PKG.

The Mac job mounts the completed DMG read-only, copies out the application,
detaches the image and runs the bundled daemon with `--version`. It checks
the property list and code signature and compares both executables to the
signed originals. It repeats those checks on the expanded installer payload.
On a trusted hosted release worker the installer then installs into a clean
Applications folder, checks the exact receipt version, signer identities and
Gatekeeper, starts a local transfer, repairs the installation and removes
the test copy and receipt. The check refuses an existing installation or
data directory. Both Developer ID certificates must identify the same team.

The [native qualification workflow](../../.github/workflows/native-qualification.yml)
is a separate, secret-free check. Run it from main or include
`[qualify-native]` in a main commit that changes that workflow. It builds
two development package versions from the same source and checks Windows
and macOS install, upgrade, rollback and removal. It also checks WFP rule
registration on a disposable Windows adapter, the Apple PF parser and guarded
startup. These checks cannot establish production publisher trust, provider
behavior or data migration between different product revisions. No development
package is published. Keep production key material in the protected release
environments.

Set the **repository** variable `TNG_TRUSTED_DESKTOP` to `1` to require
production signatures on all desktop platforms. Only an exact match
between the dispatched main commit and the release tag can enter this
mode. An unset value or `0` selects development signing. Any other value
fails. Protect each GitHub environment with the signing team's reviewers
and a deployment restriction for main. Keep keys in the matching
environment only. The checkout, build and signing tools on that runner
must all be trusted.

| Environment | Secrets | Variables |
| --- | --- | --- |
| desktop-signing-linux | `TNG_LINUX_PRIVATE_PEM` | `TNG_LINUX_VERIFY_PEM` with the matching, independently published public key |
| desktop-signing-windows | `TNG_WINDOWS_PFX_BASE64`, `TNG_WINDOWS_PFX_PASSWORD` | `TNG_WINDOWS_CERT_SHA1`, `TNG_WINDOWS_TIMESTAMP_URL` |
| desktop-signing-macos | `TNG_MAC_P12_BASE64`, `TNG_MAC_P12_PASSWORD`, `TNG_NOTARY_P8_BASE64` | `TNG_MAC_SIGN_IDENTITY`, `TNG_MAC_INSTALL_IDENTITY`, `TNG_NOTARY_KEY_ID`, `TNG_NOTARY_ISSUER` |

Use literal multiline PEM values on Linux. Windows expects an exportable
code-signing certificate and an HTTPS timestamp URL. Certificates restricted
to a hardware token or a cloud signer require the corresponding signing
provider on the native runner. For Apple include both Developer ID
Application and Developer ID Installer identities in the PKCS#12. Provide
the full identity names. The protected release produces a signed PKG
alongside the DMG. It submits both to Apple, staples tickets and runs
Gatekeeper assessment. Temporary key files, the Mac signing keychain
and the imported Windows private key are removed after use. Run these
scripts on disposable runners.

## Verify downloaded files

The release workflow attests desktop artifacts using a separate job
without a checkout. Verify a specific download against the release
workflow identity and review the matching GitHub Actions run and tag.

```sh
gh attestation verify "$file" --repo snapetech-org/TorrentNG \
  --signer-workflow snapetech-org/TorrentNG/.github/workflows/release.yml
```

A GitHub attestation identifies the producing workflow. Check the
platform publisher separately. For a signed Linux release, obtain the
verification key over an independent trusted channel and check each file
before extraction or installation.

```sh
openssl dgst -sha256 -verify torrentng-release.pub -signature "$file.sig" "$file"
```

On Windows inspect the publisher and signature status with
`Get-AuthenticodeSignature`. On macOS use `pkgutil --check-signature`
and `spctl --assess --type install --verbose` for the PKG.

## Packaged transfer check

After signing credentials leave the packaging step, the native release
runner exercises the delivered Desktop and matching daemon with
`--practice`. The test uses only temporary sessions, a local tracker and
generated files. It verifies selection, restart, completion and protection
of shared data. Its exit status must be zero before artifact upload.

On Linux the workflow verifies both detached signatures in trusted mode,
extracts the archive and Debian package, disables PATH fallback, and
puts a failing standalone server beside the Debian launcher. Desktop must
select the private daemon under `usr/lib/torrentng-desktop`. On macOS the
check runs the copy dragged from the disk image and, when present, the
expanded installer payload. On Windows the check runs the portable ZIP,
the installed copy and the reinstalled copy before testing uninstallation.
The Windows release check covers a reinstall of the same build. The
[development lifecycle check](https://github.com/snapetech-org/TorrentNG/actions/runs/49586536214/job/152691939357)
also passed upgrade and rollback between two development versions on
Windows. Upgrades from an earlier production release and publisher trust
still require their own evidence.

## Linux upgrades across versions

Use a disposable Linux machine of the same architecture as both builds.
Install Bash, OpenSSL, Python 3.11+, GNU tar, dpkg and fakeroot. Each
directory must contain one signed portable archive and one signed Debian
package plus their detached signatures. Obtain each verification key
independently. The two releases may use different keys.

```sh
bash packaging/desktop/check-linux-upgrade.sh \
  previous previous-public.pem candidate candidate-public.pem
```

The check verifies all four signatures before executing either build. It
uses a temporary home for the portable installation, compares both executables
after upgrading and rolling back, reinstalls the candidate and uninstalls it.
It checks that example settings and downloads survive. A second run uses
dpkg's unpack, upgrade, downgrade and purge operations in a temporary root
containing a conflicting standalone daemon. Both candidate installations
must finish the built-in practice transfer without Python on the search path.

This checks executable replacement. It leaves package dependency resolution,
maintainer scripts and migration of a production session to separate tests.
In a user namespace with no mapping for owner ID zero, use a disposable VM
instead. The CI fixture tests rejection of either incorrect signing key and
uses small executable stand-ins for the version switch.

## Use an existing organization signing service

The [availability check](../../.github/workflows/signing-readiness.yml) runs
without checkout and receives only boolean checks for groups of inputs.
It uses the release job's environment selector. Success only shows that
a complete input group exists. Certificate validity, key access, team
identity, timestamping and notarization are checked by the actual signer.

For the signing names used by Pleazyng, set `TNG_SIGNING_SOURCE=shared`
in the relevant protected signing environment and grant TorrentNG access
to the appropriate organization secrets. A repository secret scoped only
to a different project is unavailable. The default remains `dedicated`.
The two credential sources cannot be mixed as fallback. Linux keeps its
existing independent key. The trusted release switch, exact source gate
and publisher pins still apply.

- On Mac, use `MACOS_CERTIFICATE_BASE64`, `MACOS_CERTIFICATE_PASSWORD`,
  `APPLE_TEAM_ID`, `APPLE_API_KEY_ID`, `APPLE_API_ISSUER_ID` and
  `APPLE_API_PRIVATE_KEY`. The API private key is the original multiline
  Apple key. Set both TorrentNG identity variables to full names with the
  same team. If the original PKCS#12 contains only the Application
  certificate, provide the separate Developer ID Installer certificate
  and private key in `TNG_MAC_INSTALL_P12_BASE64` with
  `TNG_MAC_INSTALL_P12_PASSWORD`. The package must pass installer trust
  and ticket checks.
- On Windows, use `WINDOWS_SIGNING_CERTIFICATE_BASE64` and
  `WINDOWS_SIGNING_CERTIFICATE_PASSWORD`. Provide the expected thumbprint
  and HTTPS timestamp service in the TorrentNG variables listed above.

Never place private keys in source, job summaries, artifacts or a support
request. Scope signing access to approved release jobs. This configuration
does not modify another project's workflows or secrets.
