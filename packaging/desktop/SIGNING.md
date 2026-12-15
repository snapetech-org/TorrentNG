# Signing desktop packages

Use the signing environment of the appropriate native build machine. Keep
private keys outside the checkout and outside the output folder. Set
`TNG_REQUIRE_SIGNING=1` on a signing build. A missing identity or failed
verification aborts packaging. Use a fresh output directory. Files from an
older run are not removed automatically.

| Target | Build inputs | Verification |
| --- | --- | --- |
| Linux | Set `TNG_LINUX_SIGNING_KEY` to an OpenSSL PEM signing key file and `TNG_LINUX_PUBLIC_KEY` to its trusted public PEM file. Use an ECDSA P-256 or RSA key suitable for SHA-256. | OpenSSL verifies each detached .sig against the supplied public key before the tarball or Debian package leaves staging. Publish the trusted key through an independent channel. |
| macOS | Set `TNG_MAC_SIGN_IDENTITY` to the full Developer ID Application certificate name in the signing keychain. To submit the signed disk image to Apple, also set `TNG_NOTARY_PROFILE` to an existing notarytool keychain profile. | The build signs the helper and app with hardened runtime and timestamps, verifies the bundle and signs and verifies the disk image. With a profile it waits for notarization and validates the stapled ticket. Without an identity a development build uses ad hoc signing. |
| Windows | Set `TNG_WINDOWS_CERT_SHA1` to the certificate store thumbprint and `TNG_WINDOWS_TIMESTAMP_URL` to the HTTPS RFC 3161 service used by your signer. Put Windows SDK signtool.exe on PATH. | Both executables receive SHA-256 Authenticode signatures and timestamps and must pass the Windows authentication policy check before ZIP creation. The thumbprint identifies the certificate. It does not select the file digest algorithm. |

The default release workflow supplies no signing credentials. Signing does not
replace the platform installation checks, release checksums or operating system
trust checks. Never label an ad hoc build as Developer ID signed.
