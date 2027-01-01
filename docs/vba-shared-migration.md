# VBA beta: shared implementation and agent policy

Published integration proposal, updated 2027-01-01. Source publication is not maintainer
acceptance or release. See [GridCraft #5892](https://github.com/storytold/gridcraft/pull/5892),
[review index](https://github.com/Matheus-TestUser1/gridcraft/pull/6),
[RFC-0158](https://github.com/storytold/craft-contrib/pull/158),
[wrappers](https://github.com/storytold/craft-libs/pull/12224),
[bridge #12267](https://github.com/storytold/craft-libs/pull/12267),
[runtime #12268](https://github.com/storytold/craft-libs/pull/12268),
[CI](https://github.com/storytold/gridcraft/pull/6030) and
[translations](https://github.com/storytold/craft-i18n/pull/1081).

The reusable runtime and bridge now live in sibling craft-libs crates. GridCraft keeps workbook policy, commands, UI, consent and its isolated COM broker. The standalone craft-vba tree is a compatibility launcher/re-export. Local paths deliberately avoid inventing a merged craft-libs revision. After acceptance, publish through craft-libs and repin all Craft library consumers consistently in a separate integration change. The executable/checkpoint capability negotiation remains necessary even when repository ownership is shared.

WinSafe is the original crates.io 0.0.29. The shared craft-win32 extension carries the added regional calls, file-range locks, OLE lookup, indexed PUT/PUTREF and null-interface conversion. It is not a copy of the SDK. The existing craft-win32 FFI boundary retains SAFETY comments and safe external APIs; application/runtime/bridge crates forbid unsafe. Old vendor metadata describes the former fork, not the active dependency selection.

AI requests may inspect/edit module source but must not enable execution, grant COM/database/file capabilities, run procedures/events, or drive the debugger. Nested dispatch retains agent origin. Automatic document-event execution is suppressed during agent-origin edits; a low-level preparation check is defence in depth. Normal user actions remain outside the agent context. This implements the reviewer’s requested policy, but does not certify every UI input path or OS sandboxing.

The shared source passed the local Linux library, process and bridge tests
and all-target Clippy with warnings denied. See [verification](vba-verification-2026-12-27.md)
for the earlier cross-checks and their limits. The proposed bridge carries no
clock allowance. SQLite now uses the engine's existing native macro stopwatch.
All six allowances introduced by the original import have been removed from
the current GridCraft and shared proposals.
Architecture approval and the canonical integrated head remain open. Native
Windows staging passed the runtime, registered-provider COM, required live engine,
file and editor selections. The current combined validation, native Excel/OLE,
physical printing and graphical accessibility still need their respective evidence.
See [the readiness record](vba-readiness-2027-01-01.md) for exact revisions and limits.

## Staged build reproduction

Use GridCraft branch community/vba-v63-integration with sibling craft-libs branch
`review/vba-shared` in [the combined staging fork](https://github.com/Matheus-TestUser1/craft-libs/tree/9fbf16d80ade49e760987e69e408f21f81afb9fd).
Use commit `9fbf16d80ade49e760987e69e408f21f81afb9fd`. This combines the Windows extension,
bridge and corrected interpreter for local builds. The upstream drafts are
independent. Neither new crate branch alone supplies the whole staging tree.
The runtime on Windows needs the wrapper APIs. Reconcile the two Cargo.lock
additions when integrating the second crate. Update GridCraft's shared revision
in a separate PR after acceptance.

The staging revision preserves the bridge fixture bytes during Windows checkout.
The designer regression converts its committed LF fixture to CRLF itself.
Fixture content and test assertions are unchanged by the Git attribute correction.
The staging source also includes the reviewed transport, deadline and form-state
corrections from the shared bridge proposal. See the January 1 readiness record.

Start in the GridCraft checkout. If you already have a sibling named
`craft-libs`, use a separate parent directory for these review checkouts.
The following commands create a new sibling without updating an existing one.

```sh
git clone --branch review/vba-shared --single-branch https://github.com/Matheus-TestUser1/craft-libs.git ../craft-libs && git -C ../craft-libs switch --detach 9fbf16d80ade49e760987e69e408f21f81afb9fd
```

Confirm that `git -C ../craft-libs rev-parse HEAD` prints the revision above.
Build from the GridCraft directory.

```sh
cargo build --locked --manifest-path ../craft-libs/Cargo.toml -p craft-vba --bin craft-vba
cargo build --locked -p gridcraft -p gridcraft-cli -p gridcraft-com-broker
```

Set GRIDCRAFT_VBA_EXECUTABLE (GRIDCRAFT_TEST_VBA for tests) to the absolute matching
native interpreter path. Respect CARGO_TARGET_DIR instead of assuming its output
folder. The standalone proposal can supply a launcher but is not required to own
or build the interpreter. This is a build recipe. The complete application build remains a separate check. See [test resources and required flags](vba-test-resources.md).
