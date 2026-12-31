#!/bin/bash
# Pass the Linux rt-engine seed_only integration-test executable.
set -euo pipefail
binary=$(realpath "${1:?pass the seed_only test executable}")
test -x "$binary"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
mkdir "$work/seed" "$work/control"
printf verified > "$work/seed/x"
# The writer is outside the container. The test actor sees no writable alias.
docker run --rm --read-only --network none --cap-drop ALL --security-opt no-new-privileges \
    --user "$(id -u):$(id -g)" --tmpfs /tmp \
    -v "$work/seed:/seed:ro" -v "$work/control:/control" -v "$binary:/probe:ro" \
    debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979 \
    /probe --ignored --exact immutable_upload_and_late_corruption &
pid=$!
for _ in {1..300}; do
    if [[ -f $work/control/ready ]]; then
        printf 'damaged!' > "$work/seed/x"
        break
    fi
    kill -0 "$pid" 2>/dev/null || break
    sleep 0.1
done
wait "$pid"
test "$(cat "$work/seed/x")" = 'damaged!'
