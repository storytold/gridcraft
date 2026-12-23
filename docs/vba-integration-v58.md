# VBA v58 integration for standalone forks

This repository carries the VBA v58 implementation from the reviewed source bundle.
The paired repositories are Matheus-TestUser1/gridcraft and Matheus-TestUser1/craft-vba.
Build both at the v58 integration commits. Checkpoint format remains 22.

## Scope

This imports the existing v58 language/runtime, object bridge, editor, debugger,
forms, file I/O, ADO/COM subset, advanced conditional formats and geometric shapes.
Known limitations from the v58 audit remain open. This integration does not implement
future v59 fixes, folder synchronization or the missing public MCP delete command.

## Standalone layout

The initial v58 import copied its WinSafe SDK extension into each repository.
The current checkout instead selects a commit-pinned shared SDK fork; see
[winsafe-migration.md](winsafe-migration.md) for provenance, publication status and
validation. No parent vendor directory is required.
GridCraft contains its VBA test inputs in validation and examples/vba. It preserves
changes on its fork main after the v58 bundle upstream base, including page-range PDF
printing. The VBA PDF adapter shares that newer renderer.

## Build

Install Rust 1.100.1. In craft-vba, run cargo build --locked. In gridcraft, run
cargo build --locked -p gridcraft -p gridcraft-cli -p gridcraft-com-broker.
Set GRIDCRAFT_VBA_EXECUTABLE to the absolute path of the matching craft-vba binary
or place that executable on PATH. A workbook opened from disk still requires consent
before executing its macros. See docs/vba-v58.md and docs/vba-audit-v58.md.

## Verification

In craft-vba, run cargo test --locked. From the gridcraft repository, set
GRIDCRAFT_TEST_VBA to the absolute path of that binary and CARGO_TARGET_DIR to
an absolute directory outside the repository, then run the following commands.

```sh
export RUST_MIN_STACK=33554432
export GRIDCRAFT_VBA_LOCALE=en-US
export GRIDCRAFT_TEST_COM_BROKER="$CARGO_TARGET_DIR/debug/examples/test_broker"
export GRIDCRAFT_TEST_NATIVE_PROJECT="$PWD/validation/v33/fixtures/native.bin"
export GRIDCRAFT_TEST_UNSUPPORTED_PROJECT="$PWD/validation/v33/fixtures/unsupported.bin"
export GRIDCRAFT_TEST_FRM_FRX_DIR="$PWD/validation/v33/fixtures/containers"
cargo build --locked -p gridcraft-com-broker --example test_broker
cargo test --locked -p gridcraft-engine --lib cmd::vba::tests:: -- --include-ignored --test-threads=3
GRIDCRAFT_VBA_LOCALE=pt-BR cargo test --locked -p gridcraft-engine --lib cmd::vba::tests::advanced_v58:: -- --include-ignored
```

Linux tests do not establish Windows/Excel interoperability or complete Excel API parity.
The SDK fork and runtime limits are documented in vendor/README.md and docs/vba-v58.md.
