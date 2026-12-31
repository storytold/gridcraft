> Archived SDK-fork audit, not current dependency/build instructions. “Current”,
> “now” and “local” below refer to that former migration stage. It was superseded
> by the published [shared-wrapper proposal](vba-shared-migration.md). Current
> manifests use original crates.io WinSafe plus proposed craft-win32 APIs: do not
> add the patch below. Old vendor records live under docs/history/winsafe-fork.

# WinSafe 0.0.29 dependency migration

## Scope and publication status

The former `vendor/winsafe` source directory is replaced by a shared Git patch:

```toml
[patch.crates-io]
winsafe = { git = "https://github.com/Matheus-TestUser1/winsafe.git", rev = "218684b13b39991b90abc0814ee159029e4e35a2" }
```

The exact SDK revision is published on the community fork's `gridcraft-0.0.29`
branch. Its remote ref and commit endpoint were verified without rewriting the
commit. Only the SDK branch was pushed; the consuming application changes remain
local pending user approval. GridCraft #5892 is already a draft. No new PR or
comment was posted as part of this publication.

The earlier local build/test verification redirected only this SDK URL to the
local Git repository using process-scoped Git configuration. The manifests and
lockfiles retain the published HTTPS URL and exact revision.

The community SDK fork is outside `storytold`, departing from the recommendation
that Git dependencies SHOULD come from that organization. This is the operator's
requested alternative to copying the SDK into both applications. Upstream
maintainers still need to agree to this dependency location or an approved mirror.
The MIT licence remains unchanged and is retained in `vendor/winsafe-LICENSE.md`
and the application's third-party notices.

## Upstream baselines checked

| Original main branch | Commit | WinSafe before this community integration |
| --- | --- | --- |
| `storytold/gridcraft` | `c69c968a3e53e4b52e2030fbda79f2b47fd29e51` | Direct crates.io 0.0.29 dependency only in `apps/gridcraft`, with `user` and `shell`; no `vendor/winsafe` directory |
| `sirmmo/craft-vba` | `155b224fb9857d3254c36b74634986036bb66951` | No WinSafe dependency or vendor directory |

The community PRs added the copied SDK and their new SDK consumers. This move
preserves those additions while changing where Cargo obtains the SDK source.

## Full archive comparison

The comparison uses the complete published crate, not the old patch or its file
list. `vendor/upstream.json` records the archive URL, checksum and corrected list.
The downloaded `winsafe-0.0.29.crate` SHA-256 is:

```text
9ef0ffc427f045c0cc9ebffd6f4f91153dcd2a1547b5c3c29ee3f541e16e95c6
```

This matches the checksum in both previous provenance files. The upstream Git
commit recorded inside that archive is
`71ed88c2a0d18b03ee452f6d4261f4c22f443483`; the SDK fork starts there.
Both former vendor copies were byte-for-byte identical, including their manifests.

| Archive vs. each former vendor directory | Files | Treatment |
| --- | ---: | --- |
| Byte-identical | 129 | Preserve upstream content |
| CRLF/LF differences only | 374 | Preserve upstream line endings in the SDK fork |
| Code differences | 10 | All preserved in the fork and complete patch |
| Archive-only packaging files | 2 | `.cargo_vcs_info.json` and `Cargo.lock`; no application code |
| Vendor-only files | 0 | None |

The archive contains 515 files; each former vendor directory contained 513.
`.cargo-ok` is not in the published archive and is no longer described as an
omitted archive file. No code difference remains unrepresented.

The SDK Git checkout uses upstream's `Cargo.toml`, which matches the archive's
`Cargo.toml.orig` after line-ending normalization. The archive's generated
`Cargo.toml` is Cargo's packaging normalization, not a missing SDK extension.
All 509 former vendor `src/` files match source-preservation commit
`51152ceae9e97fc87c116911356c0c71a4dc86f3` after CRLF/LF normalization. The current SDK
revision adds only SAFETY comments to those preserved native extensions.
The fork also carries its upstream repository documentation and `GRIDCRAFT.md`;
these do not add application functionality.

## Preserved code differences

| Modified SDK file | Existing consumer / behaviour |
| --- | --- |
| `src/kernel/ffi.rs` | FFI declarations used by the regional wrappers below |
| `src/kernel/funcs.rs` | `GetACP`, `GetUserDefaultLCID`, `LocaleAnsiCodePage`; craft-vba `src/vba/strconv.rs` and `regional.rs` |
| `src/kernel/handles/hfile.rs` | `LockFileRegion` / `UnlockFileRegion`; GridCraft engine `src/vba/files.rs` |
| `src/kernel/handles/mod.rs` | Exports the borrowed-file lock wrappers |
| `src/ole/ffi.rs` | `GetClassFile` declaration for existing COM file-object lookup |
| `src/ole/funcs.rs` | Safe `GetClassFile` wrapper used by the Windows COM broker |
| `src/oleaut/com_interfaces/idispatch.rs` | Indexed property PUT / PUTREF, used by the Windows COM broker |
| `src/oleaut/enums.rs` | Null Automation `Variant::Nothing`, constructor, conversions and the existing regression test |
| `src/oleaut/ffi.rs` | `GetActiveObject` declaration for existing COM object lookup |
| `src/oleaut/funcs.rs` | Safe `GetActiveObject` wrapper used by the Windows COM broker |

The eight files in the previous patch were preserved. The two regional files
were missing from that patch and its `modifiedFiles` list; they are now included.
The SDK code delta against upstream is 115 insertions and one deletion in ten
files. The regenerated LF patch has 172 lines and reproduces the current pinned SDK
source from the original archive after CRLF/LF normalization, including the
review follow-up SAFETY comments. The source-preservation revision matched all
513 former vendor files; the only later source changes are those comments. It adds no new application behaviour.

The patch uses zero context so literal diff-context indentation does not introduce
whitespace errors in the consuming repository. Apply it to the verified archive
with `git apply --unidiff-zero vendor/winsafe-gridcraft.patch` (using the patch
file's absolute path from inside the extracted crate).

## Dependency boundaries

craft-vba keeps WinSafe under `[target.'cfg(windows)'.dependencies]` with only the
`kernel` feature. GridCraft keeps its desktop `user` / `shell`, COM broker
`oleaut`, and engine `kernel` selections on Windows. Cargo unifies these features
where required; Linux does not compile WinSafe. Both applications keep
`unsafe_code = "forbid"`; native FFI stays in the SDK dependency. Application
source files and tests are unchanged by the dependency move.

## Verification

All checks below used Rust 1.100.1 on Linux and the complete pinned SDK fork
before publication. The process-scoped local Git redirect described above was
active for those runs. The same SDK commit has since been published and its
remote ref/commit verified. That publication does not establish a successful
GitHub Actions run or native Windows/Excel execution.

| Check | Result |
| --- | --- |
| Whole archive SHA-256 vs. both provenance files | Matched |
| All 513 former vendor files vs. archive classification | Identical classifications for both copies |
| All 509 former vendor source files vs. preservation commit, ignoring CRLF/LF | Matched |
| Complete zero-context patch applied to the verified archive | Preserves all former code; current patch additionally includes SAFETY comments |
| craft-vba `cargo test --locked` | 343 unit and 14 process tests passed; no ignored tests |
| GridCraft bridge/broker `cargo test --locked -p gridcraft-vba-bridge -p gridcraft-com-broker` | 30 bridge tests passed; broker has no portable unit tests |
| GridCraft engine `cargo test --locked -p gridcraft-engine --lib` | 1,610 passed; 140 existing opt-in tests ignored by this default selection |
| Full VBA host selection, `cmd::vba::tests:: --include-ignored --test-threads=3` | All 165 passed with the matching runtime, test broker and original synthetic fixtures |
| craft-vba `cargo check --locked --target x86_64-pc-windows-gnu --all-targets` | Passed against the pinned Git dependency |
| COM broker `cargo check --locked --target x86_64-pc-windows-gnu -p gridcraft-com-broker --all-targets` | Passed against the pinned Git dependency, including Windows-only test compilation |
| SDK `cargo check --locked --target x86_64-pc-windows-gnu --features kernel,user,shell,oleaut --tests` | Passed, including the existing null-Automation regression test's compilation |
| GridCraft layers (`xtask --no-default-features`) | Passed: 21 crates, no violations |
| GridCraft asset attribution (`xtask --no-default-features`) | Passed: all 40 assets attributed |
| Consumer `git diff --check` | Passed |
| Cargo dependency graph | Same SDK revision in both lockfiles; craft-vba WinSafe is Windows-only, with the `kernel` feature |

Selections overlap; their counts must not be added as a unique-test total.
The application runs use the documented development opt-level/debug overrides
and `RUST_MIN_STACK=33554432`. No source, test, lint allowance or unsafe-code
policy in the applications was changed. SDK whitespace was also checked using
Git's `cr-at-eol` interpretation because upstream uses CRLF in the affected files.

### Limitations

The full GridCraft engine Windows check was attempted but stopped in the bundled
SQLite C dependency: `x86_64-w64-mingw32-gcc` is not installed. Installing MinGW
requires unavailable system permissions, and the available APT indexes do not
provide the packages for a local extraction. This is an environment blocker,
not a completed engine Windows build; it does not establish that the rest of
that target is error-free.

No Windows executable was run. Real Windows/Excel, external COM/ADO providers,
Windows file-lock/NLS behaviour and the null-Automation test's runtime behaviour
remain unverified here. A full desktop Windows build, full UI suite, WASM build,
`cargo xtask ci`, and strict full-workspace clippy were not run for this move.
Existing build/tooling warnings were retained; no new suppression was added.

The committed `tools/check-winsafe.py` in GridCraft checks the entire archive,
SHA-256, all source paths, the corrected modified-file list, licence/manifest and
patch reconstruction against the pinned fork. Use `--project` for craft-vba.
