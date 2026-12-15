#!/usr/bin/env bash
# Build the desktop distribution artifacts for one platform.
#
#   package.sh <linux|macos|windows> <suffix> <tag> <desktop-bin> <engine-bin> <outdir>
#
# Every bundle carries `torrentng-desktop` plus the matching `torrentngd`
# (the same binary published as the Server download) so Local mode works
# out of the box.
set -euo pipefail
# Keep extracted application directories and Debian metadata traversable.
umask 022

kind="${1:?kind}"; suffix="${2:?suffix}"; tag="${3:?tag}"
desktop_bin="${4:?desktop binary}"; engine_bin="${5:?engine binary}"; out="${6:?outdir}"
here="$(cd "$(dirname "$0")" && pwd)"
# Never fall back to unsigned output if a trusted signature was requested.
case "${TNG_REQUIRE_SIGNING:-0}" in 0|1) ;; *) echo 'TNG_REQUIRE_SIGNING must be 0 or 1' >&2; exit 2;; esac
case "$kind" in
  macos)
    identity="${TNG_MAC_SIGN_IDENTITY:-}"
    if [[ "${TNG_REQUIRE_SIGNING:-0}" == 1 && -z "${TNG_NOTARY_PROFILE:-}" ]]; then
        echo 'Trusted macOS builds require notarization' >&2; exit 2
    fi
    if [[ "${TNG_REQUIRE_SIGNING:-0}" == 1 && -z "${TNG_MAC_INSTALL_IDENTITY:-}" ]]; then
        echo 'Trusted macOS builds require a Developer ID Installer identity' >&2; exit 2
    fi
    if [[ -n "${TNG_MAC_INSTALL_IDENTITY:-}" && ( -z "$identity" || "$TNG_MAC_INSTALL_IDENTITY" != "Developer ID Installer: "* ) ]]; then
        echo 'Installer signing requires Application and Installer identities' >&2; exit 2
    fi
    if [[ "${TNG_REQUIRE_SIGNING:-0}" == 1 ]]; then
        pattern='[(]([A-Z0-9]{10})[)]$'
        [[ "$identity" =~ $pattern ]] || { echo 'Missing application team ID' >&2; exit 2; }
        team="${BASH_REMATCH[1]}"
        [[ "$TNG_MAC_INSTALL_IDENTITY" == *"($team)" ]] || { echo 'Installer and application teams differ' >&2; exit 2; }
    fi
    if [[ -n "$identity" && "$identity" != "Developer ID Application: "* ]]; then
        echo 'Use the full Developer ID Application identity' >&2; exit 2
    fi
    if [[ -n "${TNG_NOTARY_PROFILE:-}" && -z "$identity" ]]; then
        echo 'Notarization requires TNG_MAC_SIGN_IDENTITY' >&2; exit 2
    fi
    ;;
  windows)
    identity="${TNG_WINDOWS_CERT_SHA1:-}"
    if [[ -n "$identity" || -n "${TNG_WINDOWS_TIMESTAMP_URL:-}" ]]; then
        if [[ ! "$identity" =~ ^[a-fA-F0-9]{40}$ || ! "${TNG_WINDOWS_TIMESTAMP_URL:-}" =~ ^https://[A-Za-z0-9._:/-]+$ ]]; then
            echo 'Set a certificate thumbprint and HTTPS timestamp service' >&2; exit 2
        fi
    fi
    ;;
  linux)
    identity="${TNG_LINUX_SIGNING_KEY:-}"
    if [[ -n "$identity" || -n "${TNG_LINUX_PUBLIC_KEY:-}" ]]; then
        if [[ ! -f "$identity" || ! -f "${TNG_LINUX_PUBLIC_KEY:-}" ]]; then
            echo 'Supply a Linux signing key and trusted verification key' >&2; exit 2
        fi
    fi
    ;;
  *) echo 'Unknown desktop platform' >&2; exit 2 ;;
esac
if [[ "${TNG_REQUIRE_SIGNING:-0}" == 1 && -z "$identity" ]]; then
    echo "Missing signing identity for $kind" >&2; exit 2
fi
[[ "$suffix" =~ ^[A-Za-z0-9_.-]+$ && "$tag" =~ ^[A-Za-z0-9_.+-]+$ ]] || { echo 'Invalid package name' >&2; exit 2; }
mkdir -p "$out"
out="$(cd "$out" && pwd)"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
# Publish only when every requested signing and verification step has passed.
destination="$out"
out="$stage/artifacts"
mkdir -p "$out"


# v20261012-3 / v1.2.3 -> 20261012.3 / 1.2.3 (same rule as the PPA).
version="${tag#main-}"; version="${version#v}"; version="${version//-/.}"
name="torrentng-desktop-${tag}-${suffix}"

install_library_tools() {
    local target="$1" tool
    mkdir -p "$target"
    for tool in practice_download tng_state tng_ops tng_targets tng_library tng_publish tng_finish tng_remote; do
        install -m644 "$here/../../scripts/$tool.py" "$target/$tool.py"
    done
}

case "$kind" in
  linux)
    d="$stage/$name"
    mkdir -p "$d"
    install -m755 "$desktop_bin" "$d/torrentng-desktop"
    install -m755 "$engine_bin" "$d/torrentngd"
    install -m644 "$here/torrentng-desktop.desktop" "$here/torrentng-desktop.svg" "$here/README.txt" "$d/"
    install_library_tools "$d/tools"
    install -m644 "$here/manage.py" "$d/manage.py"
    tar -czf "$out/$name.tar.gz" -C "$stage" "$name"

    case "$suffix" in
      linux-x86_64) arch=amd64 ;;
      linux-aarch64) arch=arm64 ;;
      *) echo "no deb architecture for $suffix" >&2; exit 1 ;;
    esac
    root="$stage/deb"
    install -Dm755 "$desktop_bin" "$root/usr/bin/torrentng-desktop"
    install -Dm755 "$engine_bin" "$root/usr/lib/torrentng-desktop/torrentngd"
    install -Dm644 "$here/torrentng-desktop.desktop" "$root/usr/share/applications/torrentng-desktop.desktop"
    install -Dm644 "$here/torrentng-desktop.svg" "$root/usr/share/icons/hicolor/scalable/apps/torrentng-desktop.svg"
    install -Dm644 "$here/README.txt" "$root/usr/share/doc/torrentng-desktop/README.txt"
    install_library_tools "$root/usr/lib/torrentng-desktop/tools"
    mkdir -p "$root/DEBIAN"
    cat > "$root/DEBIAN/control" <<CONTROL
Package: torrentng-desktop
Version: ${version}
Section: net
Priority: optional
Architecture: ${arch}
Maintainer: TorrentNG <noreply@users.noreply.github.com>
Depends: libc6, libgl1 | libegl1, libxkbcommon0
Recommends: xdg-desktop-portal
Suggests: python3 (>= 3.11)
Description: TorrentNG Desktop - native torrent client
 Native desktop client for the TorrentNG engine. Includes a private copy of
 torrentngd for local use and can also connect to a remote TorrentNG server.
CONTROL
    dpkg-deb --root-owner-group --build "$root" "$out/torrentng-desktop_${version}_${arch}.deb" >/dev/null
    ;;

  macos)
    app="$stage/disk/TorrentNG.app"
    ln_target="$stage/disk/Applications"
    mkdir -p "$app/Contents/MacOS"
    install -m755 "$desktop_bin" "$app/Contents/MacOS/torrentng-desktop"
    install -m755 "$engine_bin" "$app/Contents/MacOS/torrentngd"
    install_library_tools "$app/Contents/Resources/tools"
    sed "s/@VERSION@/${version}/g" "$here/Info.plist.in" > "$app/Contents/Info.plist"
    dmg="$out/$name.dmg"
    keychain_args=()
    if [[ -n "${TNG_MAC_KEYCHAIN:-}" ]]; then keychain_args=(--keychain "$TNG_MAC_KEYCHAIN"); fi
    if [[ -n "$identity" ]]; then
        codesign --force "${keychain_args[@]}" --options runtime --timestamp --sign "$identity" "$app/Contents/MacOS/torrentngd"
        codesign --force "${keychain_args[@]}" --options runtime --timestamp --sign "$identity" "$app"
    else
        codesign --force --deep --sign - "$app"
    fi
    codesign --verify --deep --strict "$app"
    ln -s /Applications "$ln_target"
    hdiutil create -volname TorrentNG -srcfolder "$stage/disk" -ov -format UDZO "$dmg" >/dev/null
    if [[ -n "$identity" ]]; then
        codesign --force "${keychain_args[@]}" --timestamp --sign "$identity" "$dmg"
        codesign --verify --strict "$dmg"
        if [[ -n "${TNG_NOTARY_PROFILE:-}" ]]; then
            xcrun notarytool submit "$dmg" "${keychain_args[@]}" --keychain-profile "$TNG_NOTARY_PROFILE" --wait
            xcrun stapler staple "$dmg"
            xcrun stapler validate "$dmg"
            spctl --assess --type open --context context:primary-signature --verbose "$dmg"
            if [[ -n "${TNG_MAC_INSTALL_IDENTITY:-}" ]]; then
                pkg="$out/$name.pkg"
                pkgbuild --component "$app" --install-location /Applications --identifier tech.snape.torrentng.desktop \
                    --version "$version" "${keychain_args[@]}" --sign "$TNG_MAC_INSTALL_IDENTITY" --timestamp "$pkg"
                pkgutil --check-signature "$pkg"
                xcrun notarytool submit "$pkg" "${keychain_args[@]}" --keychain-profile "$TNG_NOTARY_PROFILE" --wait
                xcrun stapler staple "$pkg"
                xcrun stapler validate "$pkg"
                spctl --assess --type install --verbose "$pkg"
            fi
        fi
    fi
    # Check the actual distribution bytes before publishing. Use a directory
    # outside the mounted image to exercise drag-install and daemon startup.
    verify_mac_copy() {
        local bundle="$1" helper
        test -d "$bundle" && test ! -L "$bundle" || return 1
        plutil -lint "$bundle/Contents/Info.plist"
        codesign --verify --deep --strict "$bundle"
        for helper in torrentng-desktop torrentngd; do
            test -x "$bundle/Contents/MacOS/$helper"
            cmp "$app/Contents/MacOS/$helper" "$bundle/Contents/MacOS/$helper"
        done
        "$bundle/Contents/MacOS/torrentngd" --version
    }
    (
        mount="$stage/mounted"
        mkdir "$mount"
        hdiutil attach -readonly -nobrowse -mountpoint "$mount" "$dmg" >/dev/null
        trap 'hdiutil detach -force "$mount" >/dev/null || true' EXIT
        ditto "$mount/TorrentNG.app" "$stage/TorrentNG.app"
        hdiutil detach "$mount" >/dev/null
        trap - EXIT
    )
    verify_mac_copy "$stage/TorrentNG.app"
    if [[ -f "$out/$name.pkg" ]]; then
        pkgutil --expand-full "$out/$name.pkg" "$stage/expanded"
        expanded_app="$(find "$stage/expanded" -type d -name TorrentNG.app -print)"
        verify_mac_copy "$expanded_app"
    fi
    ;;

  windows)
    d="$stage/$name"
    mkdir -p "$d"
    install -m755 "$desktop_bin" "$d/TorrentNG.exe"
    install -m755 "$engine_bin" "$d/torrentngd.exe"
    install -m644 "$here/README.txt" "$d/README.txt"
    install -m644 "$here/Register-TorrentNG.ps1" "$d/"
    install_library_tools "$d/tools"
    sign_windows() {
        local exe="$1"
        if command -v cygpath >/dev/null; then exe="$(cygpath -w "$exe")"; fi
        MSYS2_ARG_CONV_EXCL='*' signtool.exe sign /sha1 "$identity" /fd SHA256 /tr "$TNG_WINDOWS_TIMESTAMP_URL" /td SHA256 "$exe"
        MSYS2_ARG_CONV_EXCL='*' signtool.exe verify /pa /all "$exe"
    }
    if [[ -n "$identity" ]]; then
        for exe in "$d/TorrentNG.exe" "$d/torrentngd.exe" "$d/Register-TorrentNG.ps1"; do
            sign_windows "$exe"
        done
    fi
    # CI explicitly requests the per-user installer. Portable development
    # builds can still be produced on hosts without the NSIS compiler.
    case "${TNG_WINDOWS_INSTALLER:-0}" in 0|1) ;; *) echo 'Invalid installer flag' >&2; exit 2;; esac
    if [[ "${TNG_WINDOWS_INSTALLER:-0}" == 1 || "${TNG_REQUIRE_SIGNING:-0}" == 1 ]]; then
        installer="$out/$name-install.exe"
        source_dir="$d"
        output_file="$installer"
        script="$here/windows.nsi"
        flag=-
        if command -v cygpath >/dev/null; then
            source_dir="$(cygpath -w "$d")"
            output_file="$(cygpath -w "$installer")"
            script="$(cygpath -w "$script")"
            flag=/
        fi
        opts=("${flag}V2" "${flag}DSOURCE=$source_dir" "${flag}DOUTPUT=$output_file" "${flag}DVERSION=$version")
        if [[ -n "$identity" ]]; then opts+=("${flag}DSIGNED"); fi
        MSYS2_ARG_CONV_EXCL='*' makensis "${opts[@]}" "$script"
        test -s "$installer"
        if [[ -n "$identity" ]]; then sign_windows "$installer"; fi
    fi
    python_cmd=python3
    if ! command -v "$python_cmd" >/dev/null 2>&1; then
      python_cmd=python
    fi
    "$python_cmd" - "$d" "$out/$name.zip" <<'PY'
from pathlib import Path
import sys
from zipfile import ZIP_DEFLATED, ZipFile

root = Path(sys.argv[1])
with ZipFile(sys.argv[2], "w", ZIP_DEFLATED) as archive:
    for path in sorted(root.rglob("*")):
        if path.is_file():
            archive.write(path, path.relative_to(root))
PY
    ;;

  *) echo "unknown kind: $kind" >&2; exit 2 ;;
esac
if [[ "$kind" == linux && -n "$identity" ]]; then
    for package in "$out/"*.deb "$out/"*.tar.gz; do
        openssl dgst -sha256 -sign "$identity" -out "$package.sig" "$package"
        openssl dgst -sha256 -verify "$TNG_LINUX_PUBLIC_KEY" -signature "$package.sig" "$package"
    done
fi
for file in "$out"/*; do
    mv -f "$file" "$destination/"
done
ls -l "$destination"
