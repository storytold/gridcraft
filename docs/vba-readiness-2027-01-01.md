# VBA integration readiness

This follow-up addresses the [FredApps readiness review](https://github.com/storytold/gridcraft/pull/5892#pullrequestreview-6573147945).
The aggregate remains the integration index while shared ownership and the
dependency sequence are reviewed. Published source and passing staging tests
do not imply maintainer approval or an accepted release.

## Source revisions

The [fork validation](https://github.com/Matheus-TestUser1/gridcraft/pull/7)
uses application corrections e82ee80e2017f901e3965db583127a5ad1e97515
and 74c1243833b78b4cf710f99cf5d0551abffbef5d in validation head
10d917cee6534f611d23b147c52d794a4a72ac6e.
The trend-fit file is the exact blob from upstream
[1c68e7b](https://github.com/storytold/gridcraft/commit/1c68e7b6fdf4019b1c4d67ce4f0df649639fecf0),
which fixes two Rust 1.101 Clippy diagnostics. The file-lock regression snapshots
original bytes before locking and compares them through the lock-owning channel
after a refused write. Windows mandatory locks remain held, and the refusal,
byte-integrity, ownership and cursor assertions remain checked.

The current shared staging source is
[9fbf16d8](https://github.com/Matheus-TestUser1/craft-libs/tree/9fbf16d80ade49e760987e69e408f21f81afb9fd).
It includes the [bridge fixture checkout correction](https://github.com/storytold/craft-libs/pull/12267/commits/3ec5da43443f29a738f3bcd4b8f42e0549ceac6b).
The Git attribute prevents Windows checkout from converting a fixture that the
existing regression itself converts to CRLF. Fixture content and test assertions
are unchanged.

The [nine bridge review corrections](https://github.com/storytold/craft-libs/pull/12267/commits/dc4e79ced909a7076208b8e8196215eb1e60362f)
validate initialization before spawning, close failed transports, preserve
ordinary broker error recovery, return bounded errors for oversized backend
results, preserve effective text aliases, synchronize ComboBox state, parse
Boolean tokens, enforce pending host-call deadlines and suppress Windows helper
consoles. The manifest inherits repository metadata. The
[source-order follow-up](https://github.com/storytold/craft-libs/pull/12267/commits/9b74339bbccdc89325729835ddac16ea2dda1ca0)
also synchronizes the effective value after later list-property setters.
The [designer follow-up](https://github.com/storytold/craft-libs/pull/12267/commits/22870967cf0e850b1f175c534743a29f558bb56d)
keeps that parser synchronization and applies edited ComboBox Text/Value aliases
after later properties that reset them. It preserves unrelated source bytes,
CRLF, repeated edits and atomic validation.

The bridge source through 2287096 passed 39 Linux tests with zero failures or ignores,
all-target Clippy with warnings denied, formatting and Windows GNU all-target
compilation. Targeted behavior regressions reproduced failures before their fixes, including
the ineffective ComboBox edit after ListIndex=-1.
The Windows GNU result checks compilation. All eleven known inline conversations
were resolved after verification. CodeRabbit completed its review through
22870967cf0e850b1f175c534743a29f558bb56d without generating new actionable comments.
That result does not imply approval of the eventual integrated revision.

CI setup stays in [the separate proposal](https://github.com/storytold/gridcraft/pull/6030).
It rejects missing Python and a wrong working directory before probing for VBA.
It clears the synthetic broker override only for real Windows COM acceptance.
Engine protocol tests retain their synthetic broker. The fork-only bootstrap
selects the exact staging revision before resolving sibling paths.
The Windows leg now selects the same font revision as the Linux gate and release
build. The shared workflow default lacked three faces required by this application.
The selected application manifest contains them, and required-font checks remain enabled.

## Verification evidence

[Run 52952584391](https://github.com/Matheus-TestUser1/gridcraft/actions/runs/52952584391)
passed 344 interpreter library tests, 13 process tests, 20 bridge tests, both
registered-provider COM tests and all 139 required live engine cases on Windows.
The outer engine selection reported 40 passed, including the live group, so
those nested totals overlap. Excel and owned OLE-file resources were visibly
unavailable. That run then failed the independent read of a locked file, fixed
in the new validation head. Its Linux gate stopped at the two upstream Clippy
diagnostics. These failed runs are retained as regression evidence.

[Run 53152178233](https://github.com/Matheus-TestUser1/gridcraft/actions/runs/53152178233)
then passed all 25 selected file tests on Windows, with the two existing helper
ignores. Its editor build exposed the mismatched font revision. This workflow
was manually requested after re-enabling the fork's workflows, which GitHub had
disabled to reduce unused fork execution.

[Run 53156025650](https://github.com/Matheus-TestUser1/gridcraft/actions/runs/53156025650)
checked validation head cdcd8289f71ecbf2e5cff430ca59399dae3f0c1a with
shared staging 625ff095 and corrected font selection. Its complete Windows leg
passed: 344 interpreter library tests, 13 process tests, 26 platform-available
bridge tests, both registered-provider COM tests, all 139 required live engine
cases, 25 selected file tests and 53 editor tests. The live group overlaps the
outer engine count, and 25 nested editor cases overlap the 53 outer tests.
Excel and OLE-file resources were visibly unavailable. Two existing file helper
ignores remained. Lockfile, SonarCloud and Packaging checks also passed.

Its Linux leg passed formatting and all-target Clippy, then failed while listing
tests. The optional native-resource diagnostics were printed to stdout and broke
Nextest's machine-readable discovery. Application commit
[74c1243](https://github.com/storytold/gridcraft/pull/5892/commits/74c1243833b78b4cf710f99cf5d0551abffbef5d)
sends those diagnostics to stderr. Before the fix, the list contained SKIP lines;
after the fix, pinned Nextest 0.9.150 listed all four native cases successfully,
including with --run-ignored all. Assertions and resource requirements are unchanged.

[Run 53181642297](https://github.com/Matheus-TestUser1/gridcraft/actions/runs/53181642297)
checks validation head 10d917cee6534f611d23b147c52d794a4a72ac6e with shared staging
9fbf16d80ade49e760987e69e408f21f81afb9fd. Lockfile, SonarCloud and Packaging lint
passed on this exact head. The complete Linux and native Windows gates are
still running. Pending jobs are not reported as passed.

## Integration gates

[RFC-0158](https://github.com/storytold/craft-contrib/pull/158) and the
[bridge proposal](https://github.com/storytold/craft-libs/pull/12267) are ready for
review. The wrapper, interpreter, CI and catalog proposals remain open.
Maintainers still decide ownership, the RFC comment period and the merge sequence.

After the shared crates merge, a separate integration must select one accepted
craft-libs revision for all consumers and regenerate the lockfile. Sibling staging
paths remain explicit prerequisites until then. The open dependency conversation
in #5892 remains unresolved.

The contributing account has read-only upstream access. Official CI, Lockfile,
Nix and SonarCloud runs awaiting authorization need an upstream maintainer.
Fork staging execution does not provide that authorization or certify the final
integrated revision. Native Excel, owned OLE-file, printer and graphical
keyboard/accessibility acceptance remain separate requirements.
