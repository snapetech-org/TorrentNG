#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: scripts/build_native_pgo_release.sh PROFILE.profdata[.gz] [TARGET_DIR] [SOURCE_REPO] [FUNCTION_ORDER] [FEATURES] [OPT_LEVEL]

Build torrentngd with LLVM profile-guided optimization using the pinned Rust
toolchain and the workspace's normal release profile. This experimental build
does not change Cargo.toml release defaults. The output hash identifies this
build; clean builds have not been byte-for-byte reproducible.
SOURCE_REPO can select an older clean baseline without copying scripts into it.
FUNCTION_ORDER optionally selects a source/compiler/PGO-matched order generated
by native_seed_function_order.py. It needs its manifest sidecar. This remains
experimental and requires independent matched CPU/PSS qualification.
FEATURES defaults to default; pass an empty FUNCTION_ORDER to select only features.
OPT_LEVEL is s (default workspace profile) or 3 (explicit -Copt-level=3).
Training, PGO use and optional layout must have the same optimization level.
EOF
}

if [[ ${1:-} == "-h" || ${1:-} == "--help" ]]; then
  usage
  exit 0
fi

if [[ $# -lt 1 || $# -gt 6 ]]; then
  usage >&2
  exit 2
fi

if [[ -n ${RUSTFLAGS:-} || -n ${CARGO_ENCODED_RUSTFLAGS+x} ]]; then
  echo "unset RUSTFLAGS and CARGO_ENCODED_RUSTFLAGS to use the pinned PGO flags" >&2
  exit 2
fi

if [[ -n ${RUSTC:-} || -n ${RUSTC_WRAPPER:-} || -n ${RUSTC_WORKSPACE_WRAPPER:-} || -n ${CARGO_BUILD_RUSTC:-} || -n ${CARGO_BUILD_RUSTFLAGS:-} ]]; then
  echo "unset compiler and Cargo build overrides to use the pinned Rust toolchain" >&2
  exit 2
fi

while IFS='=' read -r env_name _; do
  case "$env_name" in
    CARGO_PROFILE_*)
      echo "unset $env_name to use the workspace release profile" >&2
      exit 2
      ;;
  esac
done < <(env)

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
source_repo=$(realpath "${3:-$repo_root}")
profile_input=$(realpath "$1")
function_order=""
features=${5:-default}
optimization_level=${6:-s}
optimization_flags=""
case "$optimization_level" in
  s) ;;
  3) optimization_flags=" -Copt-level=3" ;;
  *) echo "OPT_LEVEL must be s or 3" >&2; exit 2 ;;
esac
cargo_features=()
if [[ $features != default ]]; then
  cargo_features=(--features "$features")
fi
if [[ -n ${4:-} ]]; then
  function_order=$(realpath "$4")
fi
target_input=${2:-"$repo_root/target/pgo-release"}
mkdir -p "$target_input"
target_dir=$(cd "$target_input" && pwd)
profile_unpacked=$(mktemp "$target_dir/torrentng-seed-profile.XXXXXX")
trap 'rm -f "$profile_unpacked"' EXIT

if [[ ! -f $profile_input ]]; then
  echo "profile file not found: $profile_input" >&2
  exit 2
fi

case "$profile_input" in
  *.gz)
    gzip -t "$profile_input"
    gzip -dc "$profile_input" > "$profile_unpacked"
    ;;
  *)
    cp "$profile_input" "$profile_unpacked"
    ;;
esac

# Cargo fingerprints flag strings, not the contents of a profile or linker
# order file named in those flags. Immutable hash-named inputs make a changed
# training result invalidate cached code even when TARGET_DIR is reused.
profile_hash=$(sha256sum "$profile_unpacked" | cut -d ' ' -f 1)
profile_data="$target_dir/torrentng-seed-$profile_hash.profdata"
if [[ -f $profile_data ]]; then
  cmp "$profile_unpacked" "$profile_data"
else
  mv "$profile_unpacked" "$profile_data"
fi

toolchain="${TNG_PGO_TOOLCHAIN-1.97.0}"
if [[ ! $toolchain =~ ^1\.[0-9]+\.[0-9]+$ ]]; then
  echo "TNG_PGO_TOOLCHAIN requires an exact Rust release" >&2
  exit 2
fi
if ! rustc "+$toolchain" -V >/dev/null 2>&1; then
  echo "Rust toolchain $toolchain is required" >&2
  exit 2
fi

echo "PGO profile SHA-256: $(sha256sum "$profile_data" | cut -d ' ' -f 1)"
echo "Target directory: $target_dir"
cd "$source_repo"
python3 "$repo_root/scripts/native_seed_pgo.py" validate --profile "$profile_input" --repo "$source_repo" --features "$features" --opt-level "$optimization_level"
if [[ -n $function_order ]]; then
  python3 "$repo_root/scripts/native_seed_function_order.py" validate \
    --order "$function_order" --repo "$source_repo" --pgo-profile "$profile_input" --features "$features" --opt-level "$optimization_level"
  order_hash=$(sha256sum "$function_order" | cut -d ' ' -f 1)
  staged_order="$target_dir/torrentng-seed-order-$order_hash.txt"
  if [[ -f $staged_order ]]; then
    cmp "$function_order" "$staged_order"
  else
    cp "$function_order" "$staged_order"
  fi
  cp "$function_order.manifest.json" "$staged_order.manifest.json"
  function_order=$staged_order
  RUSTFLAGS="-Cprofile-use=$profile_data$optimization_flags" \
    cargo "+$toolchain" rustc --locked --release -p torrentngd --bin torrentngd --target-dir "$target_dir" "${cargo_features[@]}" -- \
      -Clink-arg=-Wl,--emit-relocs "-Clink-arg=-Wl,--symbol-ordering-file=$function_order"
else
  RUSTFLAGS="-Cprofile-use=$profile_data$optimization_flags" \
    cargo "+$toolchain" build --locked --release -p torrentngd --target-dir "$target_dir" "${cargo_features[@]}"
fi

echo "torrentngd SHA-256: $(sha256sum "$target_dir/release/torrentngd" | cut -d ' ' -f 1)"

RUSTFLAGS="-Cprofile-use=$profile_data$optimization_flags" python3 "$repo_root/scripts/seed_efficiency_tools.py" manifest \
  --binary "$target_dir/release/torrentngd" --repo "$source_repo" --profile "$profile_data" \
  --features "$features" --opt-level "$optimization_level" \
  --output "$target_dir/release/torrentngd.manifest.json"

if [[ -n $function_order ]]; then
  python3 "$repo_root/scripts/native_seed_function_order.py" validate \
    --order "$function_order" --repo "$source_repo" --pgo-profile "$profile_input" \
    --build-manifest "$target_dir/release/torrentngd.manifest.json" --features "$features" --opt-level "$optimization_level"
fi
