# GridCraft / craft-vba — historical v63 roadmap

> Historical milestone snapshot, not current publication/build status. The v61–v63
> sources are now published for review. Current ownership, supported behavior and
> recorded tests are in [the integration inventory](vba-community-status.md).

At the v63 milestone, v58–v60 had been published and v61–v63 were local. The latter
have since been published for review; original-maintainer acceptance remains pending. This is a supported-subset roadmap, not a percentage
of Excel/VBA compatibility. Older README and audit statements must be read alongside
the increment contracts, especially [v63 behavior and limits](vba-v63.md).

Current focus requested by the operator: VBA language compatibility. v63 implements
a Date-literal subset, fixes UTF-16 slicing/word conversion/search and adds six byte
functions plus QBColor. These items should no longer be listed as entirely absent.
SLN/SYD, broad Format support, core classes/events, ByRef, arrays, UDTs, typed values,
file I/O and several locale profiles already exist; their remaining edge cases
should be reported precisely rather than treated as unimplemented categories.

| Language area | What still needs work |
| --- | --- |
| Financial intrinsics | Pmt, IPmt, PPmt, PV, FV, Rate, NPer, NPV, IRR, MIRR and DDB. SLN/SYD are implemented. Solvers require convergence, domain and error regressions. |
| Conditional compilation | #Const, #If/#ElseIf/#Else/#End If and platform/compiler constants. Date literals do not implement directives. |
| Text and locales | Regional linguistic comparison, broader language/locale coverage, remaining Format masks and edge cases, vbUseSystem week settings, broader Unicode audits of other string operations. InStrB text comparison is explicitly unsupported. |
| Date literals | Omitted years, localized month names, project-specific syntax and configurable calendar/year policies beyond the invariant subset in v63. |
| Intrinsic qualification | General VBA.function binding beyond existing special qualified calls; retain normal scope and shadowing rules. |
| Environment and interaction | CurDir and Command are missing; Environ is currently a stub returning empty text. InputBox is explicitly unsupported. Define host capabilities, permissions and headless behavior before implementation. |
| Compatibility evidence | Expand coercion, Null/Empty/error, numeric-boundary and language interaction regressions. Real Windows/Excel acceptance and external BSTR/COM transport remain separate work. |

| Project area | Remaining work |
| --- | --- |
| Excel ranges | FormulaR1C1, Formula2, real FormulaLocal translation, HasArray, AutoFill, DisplayFormat and other layout/protection properties. Broader Index reference/array-result forms. HasFormula and Locked/FormulaHidden access are implemented in v62. |
| Worksheet functions / UDFs | Expand the bridge, including XLookup; add public VBA UDF calculation/dependencies with workbook consent. Application.Evaluate, Volatile and Caller remain separate integration work. v62 exposes SumIfs, CountIfs, SumProduct and Text. |
| Application | Interactive MsgBox choices, pickers, actual ScreenUpdating/DisplayAlerts/Interactive/StatusBar effects, timers/keys, broader calculation state/startup/save policy and Calculate events. v61 implements core manual/explicit calculation. |
| Charts / shapes | Broader axes, labels, points, trendlines, error bars and representative round-trips; persistent editable shape names, images/groups/z-order/OnAction and richer text. |
| Conditional formatting / pivots | Broader icon sets and theme/border/multi-area behavior; advanced pivot layouts, pivot charts, slicers and timelines. |
| Forms / COM / ADO | More controls, events, designer/binding and FRM/FRX compatibility; validate real Windows SAFEARRAY/ByRef transport and extend ADO beyond SQLite. |
| Community tools | External source-folder import/export/synchronization for Git and VS Code, watching/conflicts, standalone code validation via MCP and progressive editor improvements. Module CRUD and user-consented execution/editor facilities exist; agent-origin VBA execution and grants are refused. |
| Releases | Representative XLSM save/reopen and platform acceptance, packaging and CI after functional validation. |

Suggested next language increment: implement direct-formula financial functions
before iterative Rate/IRR solvers, then conditional compilation. Regional behavior
and namespace binding can proceed as separate, tested increments. Community
regressions can change the order. The former local-only publication status is superseded by the current
integration inventory.
