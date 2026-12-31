# GridCraft / craft-vba — historical v62 roadmap

> Historical milestone snapshot, not current publication/build status. The v61–v63
> sources are now published for review. Current ownership, supported behavior and
> recorded tests are in [the integration inventory](vba-community-status.md).

The paired community forks contain the v58 integration, v59 language/MCP additions,
v60 Excel object fixes and, at that milestone, local v61/v62 increments. Those
increments have since been published for review; upstream acceptance remains pending.
This is a supported-subset roadmap, not a percentage of Excel/VBA compatibility.

Historical v58 audit findings must be read alongside docs/vba-v59.md, vba-v60.md and
vba-v61.md and vba-v62.md. In particular Weekday, CountA, scalar aggregates, matrix lookups, typed
Formula reads and the core manual/explicit calculation paths have since been addressed. v62 adds HasFormula,
Locked/FormulaHidden access, four worksheet functions and direct SLN/SYD intrinsics.

| Area | What still needs work |
| --- | --- |
| Excel ranges | FormulaR1C1, Formula2, real FormulaLocal translation, HasArray, AutoFill, DisplayFormat and remaining range/layout/protection properties. Broader Index reference/array-result forms. |
| Worksheet functions | Expand the VBA bridge beyond its current list, including XLookup and other functions the native formula engine can support. SumIfs, CountIfs, SumProduct and Text are exposed by v62. Application.Evaluate and application aggregate shortcuts remain separate. |
| VBA functions in cells | Register public VBA UDFs with the calculation engine, track dependencies, handle changes/errors and enforce workbook consent. Application.Volatile and Caller depend on that integration. |
| Application and interaction | MsgBox choices and cancellation, InputBox and file pickers, actual ScreenUpdating/DisplayAlerts/Interactive/StatusBar effects, timers/keys, broader calculation state/startup/save policy and Calculate events. |
| VBA language | Date/time literals delimited by #, remaining financial intrinsics such as Pmt/PV/FV, Rate/IRR and DDB (SLN/SYD are implemented), byte-oriented string functions, broader Format masks, more locales and linguistic collation. Keep supported coercions and edge cases covered. |
| Charts | Broader axes, data labels, individual points, trendlines and error bars, plus representative workbook round-trips. Existing charts/series support is partial. |
| Shapes and conditional formatting | Persistent editable shape names, images/groups/z-order/OnAction and richer text; broader icon sets, theme/border criteria and multi-area formatting behavior. |
| Pivot tables | Complete advanced field/layout behavior and extend pivot charts, slicers and timelines. |
| UserForms and events | Broader controls, events, designer properties, bindings and complex FRM/FRX compatibility. More application/COM event sources. |
| COM / ADO | Implement and validate remaining SAFEARRAY/ByRef COM transport with real Windows servers, extend ADO beyond the current SQLite subset and improve external connection/query refresh behavior. Language ByRef is already supported. |
| Editor and community tools | Import/export and synchronize source folders with Git/VS Code, watching and conflicts; standalone code validation via MCP and progressive editor improvements. Core editing, completion, debugger and object browsing already exist. |
| Interoperability and releases | Exercise representative XLSM projects on real Windows/Excel and Linux, save/reopen and compare modules, forms, charts, formulas, events and data. Expand CI/platform packaging after functional acceptance. |

Next focus requested by the operator: the VBA language. Prioritize date/time literals,
remaining financial intrinsics, byte-oriented string operations and formatting/regional
coverage. Later resume FormulaR1C1 and other range operations, interactive APIs, UDF
integration, advanced graphics and external automation. Concrete community regressions
can change the order. This was the v62 priority list. v63 subsequently added the documented Date/byte
subsets; current priorities/publication are in the integration inventory.
