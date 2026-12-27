# Contributing to the VBA integration

The sources are [GridCraft](https://github.com/Matheus-TestUser1/gridcraft/tree/community/vba-v63-integration),
[craft-libs staging](https://github.com/Matheus-TestUser1/craft-libs/tree/review/vba-shared)
and the [standalone launcher proposal](https://github.com/sirmmo/craft-vba/pull/4).
The aim is to improve compatibility with existing VBA projects and prepare changes
for review by the original projects. Inclusion upstream depends on their maintainers.

## Choose the repository

| Work | Repository |
| --- | --- |
| Grammar, values, interpreter, built-ins and Excel object client | Proposed craft-libs runtime |
| Reusable process protocol, forms/list models and added Windows APIs | Proposed craft-libs bridge / existing craft-win32 boundary |
| Workbook model/calculation, host policy/adapters, editor/debugger UI, broker and MCP policy | GridCraft |
| Language catalogs | craft-i18n |
| Compatibility launcher/re-export | Standalone craft-vba proposal |
| Protocol changes | Coordinated review units and executable capability checks |

Ownership/release and final dependency integration remain pending. Read the
repository guidance and [current staging setup](vba-shared-migration.md).
Keep each proposal focused and explain a concrete failing macro, expected behavior
and observed behavior. Supply the smallest original example that reproduces the issue.
Remove personal, business and confidential information from examples and attachments.

For a fix, add a regression test that fails before the change, run the relevant tests,
and report what was actually tested. Link paired pull requests when both repositories
change. Keep workbook permissions, macro consent, checkpoint compatibility and error
reporting intact. Preserve existing tests and upstream fixes. Contributions must respect
the repository licenses and the clean-room rules in AGENTS.md where applicable.

## Current priorities

The implementation includes the supported v58 subset, [v59](vba-v59.md) and
[the v60 Excel object fixes](vba-v60.md) and [v61 calculation work](vba-v61.md).
The [v62 small additions](vba-v62.md) and [v63 language work](vba-v63.md) are
included in this checkpoint. See the [current inventory](vba-community-status.md)
and the [updated project roadmap](vba-status-v63.md). See [the contract](vba-v58.md),
[the historical compatibility audit](vba-audit-v58.md) and
[the subsequent reproducible review](vba-review-v58.md).
The v59 increment fixes Weekday first-day handling and CountA text counting.
The v60 increment fixes numeric aggregate errors/coercions, two-dimensional lookup
arguments and typed Range.Formula reads. Known follow-up work includes MsgBox choices,
InputBox, remaining Application state, broader WorksheetFunction support, VBA UDFs
in cells and more complete Range operations. Formula localization and full Index
reference/array-result behavior remain pending. v61 implements core manual/explicit
calculation with the limits documented in its contract.

The public MCP module deletion command is implemented for standard and ordinary class
modules. Community suggestions on the roadmap include code validation without execution, module import/export and synchronization with an
external folder for Git and VS Code, with conflict handling. These are proposed features.
Module source inspection/create/update/delete exist within module restrictions.
User-origin execution requires consent. AI-origin requests cannot enable/run VBA,
drive its debugger/events or grant file/database/COM capabilities. Desktop and headless behavior need separate validation for interactive APIs.

## Preparing upstream contributions

Describe changes against the original project's current main and follow its contribution
rules. Split compatibility work into reviewable changes with tests and provenance. Keep
shared-wrapper changes, original dependencies and fixture provenance disclosed;
do not reintroduce the inactive SDK fork. A fork integration commit is a development checkpoint,
not a statement that the original maintainers have reviewed or accepted this work.

The next development focus is the VBA language, as tracked in the updated roadmap.
