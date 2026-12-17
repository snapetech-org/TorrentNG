#!/bin/bash
# Run after building the release WebUI, in a checkout of the validated tag.
set -euo pipefail
: "${RELEASE_TAG:?}" "${RUNNER_TEMP:?}"
test "$(git rev-parse HEAD)" = "$(git rev-parse --verify "refs/tags/$RELEASE_TAG^{commit}")"
test -s webui/dist/index.html
work=$(mktemp -d "$RUNNER_TEMP/collect.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
python3 scripts/build_compact_seed.py "$work/build" --parts 4 --train-peer-owner \
    --pack-relocations --target-dir "$work/target"
mkdir "$work/collect"
cp "$work/build/"{torrentngd,manifest.json,comparison.json,function-order.txt.manifest.json} "$work/collect/"
cp scripts/torrentngd-collect docs/collect-release.md "$work/collect/"
cp -a webui/dist "$work/collect/webui"
archive="torrentngd-collect-$RELEASE_TAG-linux-x86_64.tar.gz"
tar -C "$work" -czf "$work/$archive" collect
mkdir "$work/check"
tar -C "$work/check" -xzf "$work/$archive"
launcher="$work/check/collect/torrentngd-collect"
"$launcher" --version
TNG_RELEASE_BINARY="$launcher" TNG_STATIC_DIR="$work/check/collect/webui" \
    scripts/backend_burndown_native_release_smoke.sh "$work/check/smoke.md"
mkdir -p dist
mv "$work/$archive" dist/
