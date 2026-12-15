#!/usr/bin/env bash
# Never replace an existing application, receipt or data directory. Only
# use a fresh hosted runner. Signing keys have already been removed.
set -euo pipefail
[[ "$(uname -s)" == Darwin && ${RUNNER_ENVIRONMENT:-} == github-hosted && ${GITHUB_ACTIONS:-} == true ]]
app=/Applications/TorrentNG.app
identifier=tech.snape.torrentng.desktop
data="$HOME/Library/Application Support/TorrentNG"
[[ ! -e "$app" && ! -L "$app" && ! -e "$data" && ! -L "$data" ]]
if pkgutil --pkg-info "$identifier" >/dev/null 2>&1; then echo 'Existing receipt' >&2; exit 1; fi
work="$(mktemp -d)"
mkdir -p "$data"
uuidgen > "$work/sentinel"
cp "$work/sentinel" "$data/qualification.user"
install_and_verify() {
    local pkg="$1" version="$2"
    [[ -f "$pkg" ]]
    if [[ ${TNG_REQUIRE_SIGNING:-0} == 1 ]]; then
        xcrun stapler validate "$pkg"
        pkgutil --check-signature "$pkg" | grep -F -- "${TNG_MAC_INSTALL_IDENTITY:?}"
        spctl --assess --type install --verbose "$pkg"
    fi
    sudo -n /usr/sbin/installer -pkg "$pkg" -target /
    [[ -d "$app" && ! -L "$app" ]]
    [[ "$(pkgutil --pkg-info "$identifier" | awk '/^version:/{print $2}')" == "$version" ]]
    [[ "$(/usr/libexec/PlistBuddy -c 'Print CFBundleVersion' "$app/Contents/Info.plist")" == "$version" ]]
    codesign --verify --strict --deep "$app"
    if [[ ${TNG_REQUIRE_SIGNING:-0} == 1 ]]; then
        spctl --assess --type execute --verbose "$app"
        for part in "$app" "$app/Contents/MacOS/torrentngd"; do
            codesign -dvv "$part" 2>&1 | grep -Fx "Authority=${TNG_MAC_SIGN_IDENTITY:?}"
        done
    fi
    "$app/Contents/MacOS/torrentngd" --version
    TORRENTNG_DESKTOP_CONFIG_DIR="$work/practice" "$app/Contents/MacOS/torrentng-desktop" --practice
    cmp "$work/sentinel" "$data/qualification.user"
}
if [[ $# == 4 ]]; then
    [[ "$4" != "$2" ]]
    install_and_verify "$3" "$4"
fi
install_and_verify "$1" "$2"
install_and_verify "$1" "$2"
if [[ $# == 4 ]]; then install_and_verify "$3" "$4"; fi
sudo -n mv "$app" "$work/installed.app"
sudo -n pkgutil --forget "$identifier"
[[ ! -e "$app" ]]
cmp "$work/sentinel" "$data/qualification.user"
rm "$data/qualification.user"
echo 'Installed receipt, application identity, local transfer, repair and removal verified'
