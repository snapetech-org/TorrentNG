#!/bin/sh
# A new D-Bus session and a temporary home keep the fixture out of a user's keyring.
set -eu
umask 077
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
fixture=$(mktemp -d)
trap 'rm -rf -- "$fixture"' EXIT
export HOME="$fixture" XDG_CONFIG_HOME="$fixture/config" XDG_DATA_HOME="$fixture/data"
export XDG_RUNTIME_DIR="$fixture/run" XDG_CACHE_HOME="$fixture/cache"
export GNOME_KEYRING_CONTROL="$XDG_RUNTIME_DIR/keyring"
mkdir -p "$GNOME_KEYRING_CONTROL" "$XDG_DATA_HOME/keyrings"
dbus-run-session -- sh -eus -- "$@" <<'SESSION'
    printf %s fixture-only | gnome-keyring-daemon --unlock --components=secrets --control-directory="$GNOME_KEYRING_CONTROL"
    gnome-keyring-daemon --start --components=secrets --control-directory="$GNOME_KEYRING_CONTROL"
    python3 scripts/qualify_profile_vault.py "$@"
SESSION
