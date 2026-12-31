#!/usr/bin/env bash
# Invoked by the shared gate's setup-command, not by a feature PR's workflow.
set -euo pipefail
python_bin="$(command -v python3 || command -v python)" || {
  echo 'Python is required to prepare or run the VBA checks.' >&2
  exit 1
}
[[ -f Cargo.toml ]] || { echo 'Run from the GridCraft repository root.' >&2; exit 1; }
repo_root="$(pwd -P)"
# This CI change can land before the feature that adds the bridge and broker.
if ! "$python_bin" -c 'import sys; sys.exit("craft-vba-bridge" not in open(sys.argv[1]).read())' "$repo_root/Cargo.toml"; then
  echo 'VBA integration is absent from this tree.'
  exit 0
fi
# Same craft-libs source as the application's bridge. No independent runtime fork/revision.
metadata="$(cargo metadata --locked --format-version 1)"
bridge_manifest="$(printf '%s' "$metadata" | "$python_bin" -c 'import json,sys; print(next(p["manifest_path"] for p in json.load(sys.stdin)["packages"] if p["name"] == "craft-vba-bridge"))')"
libs_root="$(cd "$(dirname "$bridge_manifest")/../.." && pwd -P)"
runtime_dir="$libs_root/crates/vba"
[[ -f "$runtime_dir/Cargo.toml" ]] || { echo 'Matching shared VBA runtime is missing.' >&2; exit 1; }
native_path() { "$python_bin" -c 'import os,sys; print(os.path.abspath(sys.argv[1]))' "$1"; }
target_dir="$(native_path "${CARGO_TARGET_DIR:-$repo_root/target}")"
export CARGO_TARGET_DIR="$target_dir"
cargo build --locked --manifest-path "$libs_root/Cargo.toml" -p craft-vba
cargo build --locked -p gridcraft-com-broker --example test_broker
suffix=''
case "${OS:-$(uname -s)}" in Windows_NT|MINGW*|MSYS*) suffix='.exe' ;; esac
env_file="$target_dir/vba-tests.env"
{
  printf 'GRIDCRAFT_TEST_VBA=%s\n' "$(native_path "$target_dir/debug/craft-vba$suffix")"
  printf 'GRIDCRAFT_CI_CRAFT_LIBS_MANIFEST=%s\n' "$(native_path "$libs_root/Cargo.toml")"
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
printf 'Prepared required VBA test resources at runtime %s. Environment: %s\n' "shared craft-libs" "$env_file"
