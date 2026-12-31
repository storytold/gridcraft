#!/usr/bin/env bash
set -euo pipefail
python_bin="$(command -v python3 || command -v python)" || {
  echo 'Python is required to prepare or run the VBA checks.' >&2
  exit 1
}
[[ -f Cargo.toml ]] || { echo 'Run from the GridCraft repository root.' >&2; exit 1; }
if ! "$python_bin" -c 'import sys; sys.exit("craft-vba-bridge" not in open("Cargo.toml").read())'; then
  echo 'VBA integration is absent from this tree; there are no VBA Windows tests yet.'
  exit 0
fi
case "${OS:-$(uname -s)}" in
  Windows_NT|MINGW*|MSYS*) ;;
  *) echo 'The VBA Windows acceptance command requires a Windows runner.' >&2; exit 1 ;;
esac
# Scripting providers are required in this job. Excel/owned OLE documents remain
# optional, with visible skip reasons unless their *_REQUIRED flags are enabled.
export GRIDCRAFT_WINDOWS_COM_REQUIRED=1
export GRIDCRAFT_VBA_REQUIRED=1
unset GRIDCRAFT_VBA_TEST_FILTER
export RUST_MIN_STACK=33554432
cargo test --locked --manifest-path "$GRIDCRAFT_CI_CRAFT_LIBS_MANIFEST" -p craft-vba -p craft-vba-bridge
# Native acceptance must use the real binary selected by CARGO_BIN_EXE.
# Keep the synthetic broker environment for the engine's protocol regressions.
env -u GRIDCRAFT_TEST_COM_BROKER cargo test --locked -p gridcraft-com-broker
cargo test --locked -p gridcraft-engine --lib cmd::vba::tests:: -- --test-threads=3
cargo test --locked -p gridcraft-engine --lib vba::files:: -- --test-threads=3
