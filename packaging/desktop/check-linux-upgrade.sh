#!/usr/bin/env bash
# Exercise two independently verified desktop builds on a disposable Linux host.
# Never install into the host's home directory or system package database.
set -euo pipefail
umask 077
shopt -s nullglob
if [[ $# != 4 ]]; then
    echo 'Usage: check-linux-upgrade.sh OLD_DIR OLD_PUBLIC_PEM NEW_DIR NEW_PUBLIC_PEM' >&2
    exit 2
fi
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
export HOME="$work/home" XDG_CONFIG_HOME="$work/home/.config" XDG_DATA_HOME="$work/home/.local/share"
export TORRENTNG_DESKTOP_CONFIG_DIR="$XDG_CONFIG_HOME/torrentng-desktop"
unset TORRENTNGD_BIN TORRENTNGD_CONFIG TORRENTNG_AUTOMATION_FILE
mkdir -p "$TORRENTNG_DESKTOP_CONFIG_DIR" "$HOME/Downloads"
printf 'unchanged profile\n' >"$TORRENTNG_DESKTOP_CONFIG_DIR/sentinel"
printf 'unchanged payload\n' >"$HOME/Downloads/sentinel"

stage() {
    local label="$1" source="$2" key="$3" file
    local archives=("$source"/torrentng-desktop-*.tar.gz)
    local packages=("$source"/torrentng-desktop_*.deb)
    [[ ${#archives[@]} == 1 && ${#packages[@]} == 1 ]] || {
        echo "Expected one portable and one Debian bundle in $source" >&2
        return 1
    }
    mkdir "$work/$label"
    for file in "${archives[0]}" "${packages[0]}"; do
        cp -- "$file" "$work/$label/${file##*/}"
        openssl dgst -sha256 -verify "$key" -signature "$file.sig" "$work/$label/${file##*/}"
    done
    mv "$work/$label/"*.deb "$work/$label.deb"
}
stage old "$1" "$2"
stage new "$3" "$4"
for label in old new; do
    [[ $(dpkg-deb -f "$work/$label.deb" Package) == torrentng-desktop ]]
    [[ $(dpkg-deb -f "$work/$label.deb" Architecture) == "$(dpkg --print-architecture)" ]]
    tar -xzf "$work/$label/"*.tar.gz -C "$work/$label" --strip-components=1
done
dpkg --compare-versions "$(dpkg-deb -f "$work/old.deb" Version)" lt "$(dpkg-deb -f "$work/new.deb" Version)"
launcher="$HOME/.local/bin/torrentng-desktop"
check_portable() {
    local installed
    installed=$(dirname "$(readlink -f "$launcher")")
    cmp "$work/$1/torrentng-desktop" "$launcher"
    cmp "$work/$1/torrentngd" "$installed/torrentngd"
}
manage() {
    python3 -I "$work/$1/manage.py" "$2"
}
practice() {
    PATH=/missing TORRENTNG_PYTHON=/missing/python "$1" --practice
}
# Unpack each payload with dpkg's own file accounting. This isolated root has
# no base-system packages and does not exercise dependency resolution.
root="$work/deb"
admin="$root/var/lib/dpkg"
mkdir -p "$admin"/{info,updates,parts,triggers} "$root/usr/bin"
touch "$admin/status"
ln -s /bin/false "$root/usr/bin/torrentngd"
declare -a manager=(dpkg --root="$root" --log="$work/dpkg.log" --no-triggers)
if (( EUID != 0 )); then
    manager=(fakeroot -- "${manager[@]}")
fi
for label in old new old; do
    "${manager[@]}" --unpack "$work/$label.deb"
    [[ $(dpkg-query --admindir="$admin" --show -f='${Version}' torrentng-desktop) == "$(dpkg-deb -f "$work/$label.deb" Version)" ]]
    cmp "$root/usr/bin/torrentng-desktop" "$work/$label/torrentng-desktop"
    cmp "$root/usr/lib/torrentng-desktop/torrentngd" "$work/$label/torrentngd"
    if [[ "$label" == new ]]; then
        practice "$root/usr/bin/torrentng-desktop"
    fi
done
"${manager[@]}" --purge torrentng-desktop
test ! -e "$root/usr/bin/torrentng-desktop"
test ! -e "$root/usr/lib/torrentng-desktop/torrentngd"
[[ $(readlink "$root/usr/bin/torrentngd") == /bin/false ]]

manage old install
check_portable old
manage new install
check_portable new
practice "$launcher"
manage new rollback
check_portable old
manage new install
check_portable new
manage new uninstall
[[ ! -e "$launcher" && ! -L "$launcher" ]]

grep -qx 'unchanged profile' "$TORRENTNG_DESKTOP_CONFIG_DIR/sentinel"
grep -qx 'unchanged payload' "$HOME/Downloads/sentinel"
echo 'Portable install, upgrade, rollback, reinstallation and removal passed.'
echo 'Debian unpack, upgrade, downgrade and purge passed in an isolated root.'
