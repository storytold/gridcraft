# VBA beta: shared implementation and agent policy

Local proposal; no publication or maintainer approval is implied.

The reusable runtime and bridge now live in sibling craft-libs crates. GridCraft keeps workbook policy, commands, UI, consent and its isolated COM broker. The standalone craft-vba tree is a compatibility launcher/re-export. Local paths deliberately avoid inventing a merged craft-libs revision. After acceptance, publish through craft-libs and repin all Craft library consumers consistently in a separate integration change. The executable/checkpoint capability negotiation remains necessary even when repository ownership is shared.

WinSafe is the original crates.io 0.0.29. The shared craft-win32 extension carries the added regional calls, file-range locks, OLE lookup, indexed PUT/PUTREF and null-interface conversion. It is not a copy of the SDK. The existing craft-win32 FFI boundary retains SAFETY comments and safe external APIs; application/runtime/bridge crates forbid unsafe. Old vendor metadata describes the former fork, not the active dependency selection.

AI requests may inspect/edit module source but must not enable execution, grant COM/database/file capabilities, run procedures/events, or drive the debugger. Nested dispatch retains agent origin. Automatic document-event execution is suppressed during agent-origin edits; a low-level preparation check is defence in depth. Normal user actions remain outside the agent context. This implements the reviewer’s requested policy, but does not certify every UI input path or OS sandboxing.

Beta means partial VBA/Excel compatibility. CI, Windows/Excel/COM execution, accessibility and full-workspace checks remain gates. Local Linux validation passed the runtime/bridge suites and selected engine/MCP tests, including resource-required failures. Cross-compilation for Windows passed; no native Windows execution is claimed. Clippy passed for all targets of the shared runtime, bridge and win32 crates on Linux and for the Windows GNU target, with warnings denied and no added lint allowances. This remains a draft proposal pending architecture/dependency review, remote CI and native platform acceptance.
