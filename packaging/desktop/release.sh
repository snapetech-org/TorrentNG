#!/usr/bin/env bash
# Called only by the release job on disposable native runners.
set -euo pipefail
umask 077
here="$(cd "$(dirname "$0")" && pwd)"
kind="${1:?platform}"
case "${TNG_REQUIRE_SIGNING:-0}" in
  0)
    unset TNG_MAC_SIGN_IDENTITY TNG_MAC_INSTALL_IDENTITY TNG_NOTARY_PROFILE
    unset TNG_WINDOWS_CERT_SHA1 TNG_WINDOWS_TIMESTAMP_URL TNG_LINUX_SIGNING_KEY TNG_LINUX_PUBLIC_KEY
    exec "$here/package.sh" "$@" ;;
  1) ;;
  *) echo 'Signing mode must be 0 or 1' >&2; exit 2 ;;
esac

source_kind="${TNG_SIGNING_SOURCE:-dedicated}"
case "$source_kind" in
    dedicated|shared) ;;
    *) echo 'Unknown certificate source' >&2; exit 2 ;;
esac
work="$(mktemp -d)"
keychain=''
old_keychain=''
cleanup() {
    if [[ -n "$old_keychain" ]]; then
        security default-keychain -d user -s "$old_keychain"
    fi
    if [[ -n "$keychain" ]]; then security delete-keychain "$keychain" || true; fi
    rm -rf "$work"
}
trap cleanup EXIT

case "$kind" in
    linux)
        printf '%s\n' "${TNG_LINUX_PRIVATE_PEM:?Linux private key missing}" >"$work/key"
        printf '%s\n' "${TNG_LINUX_VERIFY_PEM:?Linux verification key missing}" >"$work/public"
        unset TNG_LINUX_PRIVATE_PEM TNG_LINUX_VERIFY_PEM
        export TNG_LINUX_SIGNING_KEY="$work/key" TNG_LINUX_PUBLIC_KEY="$work/public"
        ;;
    macos)
        : "${TNG_MAC_SIGN_IDENTITY:?}" "${TNG_MAC_INSTALL_IDENTITY:?}"
        if [[ "$source_kind" == shared ]]; then
            [[ "${TNG_SHARED_TEAM_ID:?}" =~ ^[A-Z0-9]{10}$ &&
               "$TNG_MAC_SIGN_IDENTITY" == *"($TNG_SHARED_TEAM_ID)" &&
               "$TNG_MAC_INSTALL_IDENTITY" == *"($TNG_SHARED_TEAM_ID)" ]] ||
                { echo 'Shared signing team does not match the pinned identities' >&2; exit 2; }
            TNG_MAC_P12_BASE64="${TNG_SHARED_MAC_P12_BASE64:?}"
            TNG_MAC_P12_PASSWORD="${TNG_SHARED_MAC_P12_PASSWORD:?}"
            TNG_NOTARY_KEY_ID="${TNG_SHARED_NOTARY_KEY_ID:?}"
            TNG_NOTARY_ISSUER="${TNG_SHARED_NOTARY_ISSUER:?}"
            printf '%s\n' "${TNG_SHARED_NOTARY_P8:?}" >"$work/notary.p8"
            unset TNG_SHARED_MAC_P12_BASE64 TNG_SHARED_MAC_P12_PASSWORD TNG_SHARED_NOTARY_P8
            unset TNG_SHARED_TEAM_ID TNG_SHARED_NOTARY_KEY_ID TNG_SHARED_NOTARY_ISSUER
            if [[ -n "${TNG_MAC_INSTALL_P12_BASE64:-}${TNG_MAC_INSTALL_P12_PASSWORD:-}" ]]; then
                : "${TNG_MAC_INSTALL_P12_PASSWORD:?}"
                printf '%s' "${TNG_MAC_INSTALL_P12_BASE64:?}" | base64 -D >"$work/installer.p12"
                unset TNG_MAC_INSTALL_P12_BASE64
            fi
        else
            printf '%s' "${TNG_NOTARY_P8_BASE64:?}" | base64 -D >"$work/notary.p8"
        fi
        printf '%s' "${TNG_MAC_P12_BASE64:?}" | base64 -D >"$work/signing.p12"
        unset TNG_MAC_P12_BASE64 TNG_NOTARY_P8_BASE64
        old_keychain="$(security default-keychain -d user | sed -E 's/^[[:space:]]*"//;s/"$//')"
        keychain="$work/signing.keychain-db"
        password="$(openssl rand -hex 32)"
        security create-keychain -p "$password" "$keychain"
        security set-keychain-settings -lut 7200 "$keychain"
        security unlock-keychain -p "$password" "$keychain"
        security default-keychain -d user -s "$keychain"
        security import "$work/signing.p12" -k "$keychain" -P "${TNG_MAC_P12_PASSWORD:?}" \
            -T /usr/bin/codesign -T /usr/bin/pkgbuild -T /usr/bin/productsign
        unset TNG_MAC_P12_PASSWORD
        if [[ -f "$work/installer.p12" ]]; then
            security import "$work/installer.p12" -k "$keychain" -P "$TNG_MAC_INSTALL_P12_PASSWORD" \
                -T /usr/bin/pkgbuild -T /usr/bin/productsign
        fi
        unset TNG_MAC_INSTALL_P12_PASSWORD
        security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$password" "$keychain" >/dev/null
        unset password
        export TNG_NOTARY_PROFILE="TorrentNG-${GITHUB_RUN_ID:?}"
        xcrun notarytool store-credentials "$TNG_NOTARY_PROFILE" --key "$work/notary.p8" \
            --key-id "${TNG_NOTARY_KEY_ID:?}" --issuer "${TNG_NOTARY_ISSUER:?}" --keychain "$keychain"
        export TNG_MAC_KEYCHAIN="$keychain"
        unset TNG_NOTARY_KEY_ID TNG_NOTARY_ISSUER
        rm -f "$work/signing.p12" "$work/installer.p12" "$work/notary.p8"
        ;;
    windows)
        if [[ "$source_kind" == shared ]]; then
            export TNG_WINDOWS_PFX_BASE64="${TNG_SHARED_WINDOWS_PFX_BASE64:?}"
            export TNG_WINDOWS_PFX_PASSWORD="${TNG_SHARED_WINDOWS_PFX_PASSWORD:?}"
            unset TNG_SHARED_WINDOWS_PFX_BASE64 TNG_SHARED_WINDOWS_PFX_PASSWORD
        fi
        # Import and remove the certificate in the same PowerShell process.
        pwsh -NoLogo -NoProfile -NonInteractive -File "$here/sign-windows.ps1"
        exit 0
        ;;
    *) exit 2 ;;
esac
"$here/package.sh" "$@"
