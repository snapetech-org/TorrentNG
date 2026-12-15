#!/usr/bin/env bash
# Reproduce the Linux x86-64 completed-download tests in fresh app profiles.
set -euo pipefail
umask 077
cd "$(dirname "$0")/.."
: "${TORRENTNGD_BIN:?Set TORRENTNGD_BIN to an absolute path to the built daemon}"
[[ $TORRENTNGD_BIN = /* && -x $TORRENTNGD_BIN && $(uname -sm) = 'Linux x86_64' ]] || {
    echo "Requires a Linux x86-64 host and an executable daemon at an absolute path" >&2
    exit 1
}
command -v ffmpeg >/dev/null
python3 -c 'import qbittorrentapi, requests'
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
fetch_manager() {
    local app=$1 version=$2 file=$3 digest=$4
    local archive="$work/$app.tar.gz"
    if [[ -n ${TNG_MANAGER_ARCHIVES:-} ]]; then
        cp -- "$TNG_MANAGER_ARCHIVES/$app.tar.gz" "$archive"
    else
        curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
            --retry 2 --max-time 300 --output "$archive" \
            "https://github.com/$app/$app/releases/download/v$version/$file"
    fi
    printf '%s  %s\n' "$digest" "$archive" | sha256sum --check --strict -
    tar -xzf "$archive" --no-same-owner --no-same-permissions -C "$work"
    test -x "$work/$app/$app"
}
fetch_manager Sonarr 4.0.20.3014 Sonarr.main.4.0.20.3014.linux-x64.tar.gz \
    1fc48544b5a3401b2fc3df8d0642c1e6a73a28e41a351169edd9cd8f54770db5
fetch_manager Radarr 7.0.3.10918 Radarr.master.7.0.3.10918.linux-core-x64.tar.gz \
    1737e72150ea991c8f224fcf529c419b7e6c567ba672cbf27a61f11c9a51fe8e
export SONARR_BIN="$work/Sonarr/Sonarr" RADARR_BIN="$work/Radarr/Radarr"
python3 scripts/test_tng_media_managers.py -v
