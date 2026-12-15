#!/usr/bin/env bash
# Only run on a disposable matching native worker, after signing material
# is removed. Execute what the user would extract, without a PATH fallback.
set -euo pipefail
shopt -s nullglob
kind="${1:?platform}"
dist="$(cd "${2:?distribution directory}" && pwd)"
work="$(mktemp -d)"
cleanup() {
    if [[ -e "$work/attached" ]]; then
        hdiutil detach "$work/mounted" >/dev/null || return 1
    fi
    rm -rf -- "$work"
}
trap cleanup EXIT
practice() {
    test -x "$1"
    PATH=/missing TORRENTNG_PYTHON=/missing/python "$1" --practice
}
case "$kind" in
    linux)
        archives=("$dist"/*.tar.gz)
        packages=("$dist"/*.deb)
        [[ ${#archives[@]} == 1 && ${#packages[@]} == 1 ]]
        if [[ "${TNG_REQUIRE_SIGNING:-0}" == 1 ]]; then
            printf '%s\n' "${TNG_LINUX_VERIFY_PEM:?public key required}" >"$work/public.pem"
            for file in "${archives[0]}" "${packages[0]}"; do
                openssl dgst -sha256 -verify "$work/public.pem" -signature "$file.sig" "$file"
            done
        fi
        tar -xzf "${archives[0]}" -C "$work"
        apps=("$work"/torrentng-desktop-*/torrentng-desktop)
        [[ ${#apps[@]} == 1 ]]
        practice "${apps[0]}"
        dpkg-deb -x "${packages[0]}" "$work/deb"
        # Simulate a standalone server installed beside the app.
        test ! -e "$work/deb/usr/bin/torrentngd"
        ln -s /bin/false "$work/deb/usr/bin/torrentngd"
        practice "$work/deb/usr/bin/torrentng-desktop"
        ;;
    macos)
        disks=("$dist"/*.dmg)
        packages=("$dist"/*.pkg)
        [[ ${#disks[@]} == 1 && ${#packages[@]} -le 1 ]]
        if [[ "${TNG_REQUIRE_SIGNING:-0}" == 1 ]]; then
            [[ ${#packages[@]} == 1 ]]
            xcrun stapler validate "${disks[0]}"
            xcrun stapler validate "${packages[0]}"
            pkgutil --check-signature "${packages[0]}"
        fi
        mkdir "$work/mounted"
        hdiutil attach -readonly -nobrowse -mountpoint "$work/mounted" "${disks[0]}" >/dev/null
        touch "$work/attached"
        ditto "$work/mounted/TorrentNG.app" "$work/TorrentNG.app"
        hdiutil detach "$work/mounted" >/dev/null
        rm "$work/attached"
        codesign --verify --strict --deep "$work/TorrentNG.app"
        practice "$work/TorrentNG.app/Contents/MacOS/torrentng-desktop"
        if [[ ${#packages[@]} == 1 ]]; then
            pkgutil --expand-full "${packages[0]}" "$work/expanded"
            app="$(find "$work/expanded" -type d -name TorrentNG.app -print)"
            codesign --verify --strict --deep "$app"
            practice "$app/Contents/MacOS/torrentng-desktop"
        fi
        ;;
    *) exit 2 ;;
esac
