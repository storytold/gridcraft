#!/usr/bin/env bash
# Invoked by the shared gate's setup-command, not by a feature PR's workflow.
set -euo pipefail
repo_root="$(pwd -P)"
# This CI change can land before the feature that adds the bridge and broker.
if [[ ! -f "$repo_root/crates/vba-bridge/Cargo.toml" ]]; then
  echo 'VBA integration is absent from this tree; no external interpreter is needed.'
  exit 0
fi
script_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
runtime_url="$(python -c 'import json,sys; print(json.load(open(sys.argv[1]))["repository"])' "$script_root/ci/vba-runtime.json")"
runtime_rev="$(python -c 'import json,sys; print(json.load(open(sys.argv[1]))["rev"])' "$script_root/ci/vba-runtime.json")"
native_path() {
  python -c 'import os,sys; print(os.path.abspath(sys.argv[1]))' "$1"
}
target_dir="$(native_path "${CARGO_TARGET_DIR:-$repo_root/target}")"
export CARGO_TARGET_DIR="$target_dir"
if [[ -n "${GRIDCRAFT_CI_VBA_SOURCE:-}" ]]; then
  runtime_dir="$GRIDCRAFT_CI_VBA_SOURCE"
  [[ "$(git -C "$runtime_dir" rev-parse HEAD)" == "$runtime_rev" ]] || {
    echo "GRIDCRAFT_CI_VBA_SOURCE must be at $runtime_rev" >&2; exit 1;
  }
  git -C "$runtime_dir" diff --quiet
  git -C "$runtime_dir" diff --cached --quiet
else
  runtime_dir="${RUNNER_TEMP:-${TMPDIR:-/tmp}}/gridcraft-craft-vba-$runtime_rev"
  if [[ ! -d "$runtime_dir/.git" ]]; then
    git clone --filter=blob:none --no-checkout "$runtime_url" "$runtime_dir"
  fi
  git -C "$runtime_dir" fetch --depth=1 origin "$runtime_rev"
  git -C "$runtime_dir" checkout --detach "$runtime_rev"
fi
[[ "$(git -C "$runtime_dir" rev-parse HEAD)" == "$runtime_rev" ]]
cargo build --locked --manifest-path "$runtime_dir/Cargo.toml"
cargo build --locked -p gridcraft-com-broker --example test_broker
if [[ -f "$repo_root/tools/check-winsafe.py" ]]; then
  sdk_dir="$(cargo metadata --locked --format-version 1 | python -c 'import json,os,sys; print(os.path.dirname(next(p["manifest_path"] for p in json.load(sys.stdin)["packages"] if p["name"] == "winsafe")))')"
  python "$repo_root/tools/check-winsafe.py" --fork "$sdk_dir"
fi
suffix=''
case "${OS:-$(uname -s)}" in Windows_NT|MINGW*|MSYS*) suffix='.exe' ;; esac
env_file="$target_dir/vba-tests.env"
{
  printf 'GRIDCRAFT_TEST_VBA=%s\n' "$(native_path "$target_dir/debug/craft-vba$suffix")"
  printf 'GRIDCRAFT_VBA_REQUIRED=1\n'
  printf 'GRIDCRAFT_VBA_TEST_FILTER=\n'
  printf 'GRIDCRAFT_TEST_COM_BROKER=%s\n' "$(native_path "$target_dir/debug/examples/test_broker$suffix")"
  printf 'GRIDCRAFT_TEST_NATIVE_PROJECT=%s\n' "$(native_path "$repo_root/validation/v33/fixtures/native.bin")"
  printf 'GRIDCRAFT_TEST_UNSUPPORTED_PROJECT=%s\n' "$(native_path "$repo_root/validation/v33/fixtures/unsupported.bin")"
  printf 'GRIDCRAFT_TEST_FRM_FRX_DIR=%s\n' "$(native_path "$repo_root/validation/v33/fixtures/containers")"
  printf 'GRIDCRAFT_VBA_LOCALE=en-US\n'
  printf 'RUST_MIN_STACK=33554432\n'
  if [[ -n "$suffix" ]]; then printf 'GRIDCRAFT_WINDOWS_COM_REQUIRED=1\n'; fi
} > "$env_file"
if [[ -n "${GITHUB_ENV:-}" ]]; then cat "$env_file" >> "$GITHUB_ENV"; fi
printf 'Prepared required VBA test resources at runtime %s. Environment: %s\n' "$runtime_rev" "$env_file"
