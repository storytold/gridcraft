# Repairing an invalid PivotTable source

> **Last updated:** 2026-12-24

An existing PivotTable can outlive its source's validity in GridCraft: an unused column header
may be deleted, or its defined source name may disappear. GridCraft's current refresh validation
rejects those sources, but **Change Data Source** must still accept a valid replacement. Previously, it validated
the old source first and refused the repair itself.

## Compatibility scope

The blank-header reproduction describes GridCraft's validation, not a claim that every Excel
entry point rejects the same source. In a [reviewer's reported Excel desktop COM checks](https://github.com/storytold/gridcraft/pull/1887#issuecomment-6459053459),
refresh and source replacement accepted a cleared unused header and named its field `Field5`.
The reviewer did not check Excel's Change Data Source dialog. The same report says Excel COM
rejected empty/whitespace-only replacements and accepted a valid replacement after a defined
source name was deleted. These are reported observations, not tests run by this contribution.

This repair preserves GridCraft's replacement-header validation, protection and occupied-cell
checks. Synthesizing names for blank headers would be a separate compatibility change; it is
not needed to allow a valid replacement for a source GridCraft currently rejects.

## Generate a minimal example

From the repository root, generate a workbook containing only fictional data:

```sh
cargo run -p gridcraft-engine --example pivot_source_repair -- /tmp/pivot-source-repair.xlsx
```

The generator creates a new file and refuses to overwrite an existing one. It constructs the
workbook through GridCraft commands; no Excel-authored or private workbook is needed. The
source is `Sheet1!$A$1:$E$3`, with `Month`, `Status`, `Amount` and `Category` in A:D and a
blank unused header in E. The existing `SourceRepair` pivot at G3 retains its rendered report.

Refreshing the invalid source reports `The PivotTable field name is not valid.` The
repair command replaces it with `Sheet1!$A$1:$D$3`. The report should contain:

| Month | Sum of Amount |
|---|---:|
| 2026-01 | 17 |
| 2026-02 | 23 |
| Grand Total | 40 |

Reproduce the failed refresh headlessly:

```sh
cargo run -p gridcraft-cli -- run --in /tmp/pivot-source-repair.xlsx \
  --cmd 'data.refreshAll={}'
```

Expect zero refreshed pivots and one invalid-field-name error in the command result.
Then run the explicit repair:

```sh
cargo run -p gridcraft-cli -- run --in /tmp/pivot-source-repair.xlsx \
  --cmd 'pivot.changeSource={"pivot":"SourceRepair","source":"Sheet1!$A$1:$D$3"}' \
  --cmd 'data.refreshAll={}' --out /tmp/pivot-source-repaired.xlsx --print G3:H6
```

Expect `dropped: []`, one refreshed pivot and no refresh errors. Before the fix,
`pivot.changeSource` fails with the same invalid-field-name error despite the valid replacement.
The original invalid source is never silently trimmed or given an invented header.
The replacement must be explicit: a missing, empty or whitespace-only `source` (or its
`range` alias) is rejected without changing the workbook, source or undo/redo history.
Change Data Source never falls back to the active selection for a blank replacement.

Choose a source outside both the current report and its new output. When a report
shrinks, refresh clears the cells it no longer uses. A replacement that overlaps
those cells on the same sheet is rejected even with `replace: true`. Copy the
source to a separate range first. The same addresses on another sheet are safe.

The replacement may contain formulas. GridCraft recalculates the workbook after
rendering the proposed report, before committing the change. If a header, record
membership or an input used by the report changes, the repair is rejected. For
example, clearing the old last row could change a status from Open to Closed
and remove the only record selected by a filter. Use stable inputs, including
for volatile formulas in fields used by the report. An unchanged result is safe
even if its formula reads the old report.

A retained calculated value can also read a cell outside the source through
`INDIRECT`. GridCraft checks that refreshing the completed report would keep
the same results at the workbook's precision. Both evaluations of calculated
fields use the same time for `NOW()` and `TODAY()`. If the check fails, move the
calculation's input outside the area the report updates or clears.

A second PivotTable can depend on that area too. For example, clearing the old
total can change a status in the second source and remove the last item selected
by a page filter. GridCraft rejects a repair that would newly prevent saving
that report to XLSX or lose a field binding when a header changes. The error
names the affected report. An existing export error alone does not block a
repair. GridCraft checks for newly lost columns and newly missing selections
even when the same report already has an export error. For example, a missing
filter item does not make it safe to remove the filter's source column.

Refresh needs a label in every source column, including unused columns. A
repair stops if recalculation would turn a complete set of headers into one
with a blank or spaces-only label. Check the header formulas of the named
report before retrying. XLSX can generate a cache name for a blank header
even when GridCraft cannot refresh the report.

Open `/tmp/pivot-source-repaired.xlsx` in the native app to inspect the result. This
reproduction uses the existing engine command through the CLI and requires no native dialog.

## Keeping rows, columns and filters

A replacement must keep each retained row and column field bound to the same source
column after XLSX export and import. Give distinct fields distinct text headers.
For example, two headers that differ only by outer spaces can both resolve to one
column after replacement. A date grouping also needs a source column that the XLSX
cache can still group. Check for mixed text and dates before retrying.

An explicit filter must continue to select the same records. Check for missing
items, formatted numbers that differ from their cache labels, and different items
that share a label. Selecting every current item explicitly still excludes future
items. An axis filter or a multi-item page filter needs at least one hidden item
to preserve that restriction in the current XLSX representation. A single page
item can be stored by index even if it is the only item.

Moving that page filter onto Rows or Columns is rejected if the selection would
need a hidden item and the source has none. Keeping the field in Filters
preserves the restriction on future records.

On a row or column axis, hiding the only remaining item would leave an empty
selection, which `pivot.filter` rejects. To keep the restriction, restore a
previously excluded item in the source if possible. For example, if only
`Open` remains, restoring a `Closed` record lets XLSX store it as hidden.
To include future items instead, clear the filter with `selected: null`.

GridCraft rejects a lossy replacement before changing the report. XLSX save also
checks existing reports, including those edited after a repair. If save reports a
conflict, the edits remain in memory. Restore the source items or revise the filter
before saving again. Clear the filter only if future items should also be included.

## Regression coverage

```sh
cargo test -p gridcraft-engine --test it pivot_source_repair
```

The tests generate their workbooks in Rust and cover four imported reports with blank
unused headers, a deleted defined source name, invalid replacement rejection without changing
the workbook or history, blank replacement rejection for both parameter names with a valid
active selection and an existing redo branch, protection and occupied report cells, undo/redo,
and repeated XLSX save/open/refresh. This repair is independent of date parsing and GETPIVOTDATA support.

The regressions also cover a replacement in the old report's last row and a retained
filter whose displayed name differs from its XLSX cache name. After correcting the
header, the test reopens the workbook, changes a source amount and refreshes the
report to verify that excluded records stay out of the total.

The command helpers document the source-validation order and atomic edit contract.
Rustdoc on the generator and regression helpers explains how the fictional workbook is
constructed, which failures must preserve history, and what each regression verifies.

## Revision history

| Date | Change |
|---|---|
| 2026-12-24 | Drop omitted source values by recorded origin and preserve spaces in imported calculation names through repair and refresh. |
| 2026-12-24 | Explain how to keep a single-item axis filter and recover values with no recorded origin in older native workbooks. |
| 2026-12-24 | Keep dependent source headers usable on refresh and explain ambiguous calculated references at the affected cells. |
| 2026-12-24 | Protect dependent filters when a report already has an export error. Explain explicit selections of every item. |
| 2026-12-24 | Check retained calculated results and dependent reports after recalculation. |
| 2026-12-24 | Validate recalculated replacement data before committing a repair. Check the source names written in calculated formulas against the XLSX cache. |
| 2026-12-24 | Check row and column bindings, date grouping and filter membership during repair and XLSX save. Cover later edits, recovery and refreshed totals with fictional workbooks. |
| 2026-12-23 | Check retained filters during repair and XLSX save. Protect replacement data from cleanup when a report shrinks. |
| 2026-12-21 | Keep the origin of each selected value through header edits and validate every imported calculation by position |
| 2026-12-20 | Preserve the upstream spelling of headers with spaces and reject collisions with calculated-field names when repairing a source |
| 2026-11-04 | Generate XLSX imports with direct and indirect calculated-field cycles; assert cycle-specific rejection, cached/source data, saved identity and usable undo/redo for both source parameters and clean/dirty workbooks |
| 2026-11-03 | Complete old headers and assert validator-specific errors in the calculated-field rejection test; retain separate incomplete-header identity regressions |
| 2026-11-03 | Reject selected calculated values when old headers are incomplete; cover renamed-then-cleared headers and preserve report/saved/redo state |
| 2026-11-02 | Preserve valid calculated values during source repair; reject header collisions and broken calculated dependencies atomically |
| 2026-10-28 | Distinguish GridCraft's blank-header validation from reported Excel COM behavior; preserve replacement protections |
| 2026-10-27 | Adapt source repair to the upstream pivot command modules; preserve explicit-source validation and atomic edits |
| 2026-10-26 | Align with current main and shared workbook windows; preserve all six repair and empty-source regressions |
| 2026-10-24 | Reject blank source replacements without falling back to the active selection; add source and history regression coverage |
| 2026-10-24 | Align with current main and the consolidated engine integration-test binary |
| 2026-10-21 | Document the fictional reproduction, repair contract and regression coverage |


## Calculated fields during source repair

A valid calculated value and its calculated-field dependencies remain in the report when
its source is repaired and the old headers are complete. The replacement is rejected atomically if one of its headers
collides with a calculated-field name after ignoring outer spaces and case, or if a calculated formula
loses a required field or becomes cyclic. This avoids replacing a formula result with
an unrelated source column or silently deleting a still-valid value. Rejected edits
preserve the source, rendered values, workbook identity and undo/redo history.

Repair also checks the names the XLSX cache will write. A numeric header displayed as
`1.00` can still produce a cache field named `1`. If that name belongs to a calculated
field, use a distinct source header before retrying. A later edit can create the same
conflict, so XLSX save refuses to discard the definition even when it is outside Values.
Retained source values and filters must resolve to the same replacement column in
the cache and after reopening. Use a matching text header if a formatted label
would omit a field or bind it to another column. If a later edit creates this
mismatch for a field that still resolves in the source, XLSX save reports it.

The same check applies to source references in calculated formulas, including
calculations outside Values. A formula such as `='1.00'*2` needs a cache field
named `1.00` in the right column. Use a text header to preserve the name. Check
outer spaces too. GridCraft can treat `Fee` and `' Fee '` as the same input even
when the cache contains two distinct columns with those names. A raw header
must also leave references to other calculated fields unambiguous.

Two generated regressions cover direct/chained calculated values across undo, save/open
and refresh, plus collisions and missing dependencies. Both fail before the correction.


Each value records whether it selected a source column or a calculated field. XLSX
import reads this from the indexed cache field, and XLSX export uses the stored origin
to choose the field it writes. If the replacement omits a selected source column,
repair lists that value in `dropped` and keeps any separately defined calculation
intact. This applies even when the previous column and a calculation shared a
name, or the old header has since been cleared. Undo restores the original
source and the selected column in one step.

An imported value recorded as a calculation keeps the spaces in its field name.
For example, ` Margin ` and `Margin` can represent different formulas. Use the
exact spelling in a quoted reference such as `=' Margin '*2`. When the
selected calculation is missing, check its full name before exporting to XLSX.
GridCraft refuses an export that would silently omit the value. XLSX also
needs distinct calculation names after converting them to lowercase. For
example, give `Écart` and `écart` different names before exporting them.

If two calculations differ only in outer spaces and neither matches a
reference exactly, an unqualified reference can be ambiguous. For example,
with ` Margin` and `Margin `, write `='Margin '` to select the second one.
After refresh, use Formulas → Error Checking or inspect the affected
`#NAME?` cell with `cell.get`. The `errorDetail` entry identifies the
calculated field and the ambiguous reference. Check the field containing
the reference itself, since another formula may handle its error. Refresh
again after reopening the file or moving or rewriting the report cells
to regenerate these explanations.

Older native GridCraft files can store a value name without its origin. When
that name matches a calculated field, repair and XLSX export require an explicit
choice. A renamed source column and a calculation can leave identical names,
headers and totals in the file. Guessing can change the total on refresh.

Save a native JSON copy before changing the report. Removing a value requires
a working current source. Restore the original sheet, table or defined name
and its headers if needed. If you cannot restore them, keep the copy until
you can verify the source. Use distinct names for the column and calculation.

Note the value's caption, position and settings. Remove the affected entry from Values
and add the intended field again using its current name. For example, if the
column `Margin` became `Reported margin`, choose `Reported margin` for the
stored amounts or `Margin` for the calculation. Reapply the settings and
check the refreshed totals before retrying. Changing the caption alone
does not record the origin.

If an imported calculation has spaces around its name and cannot be selected,
check the formula and any references to it first. If the report has room for
another calculated field, remove the old value from Values and recreate the
calculation under a new name without outer spaces. Pick a name such as `Net`
for ` Margin ` that remains distinct even when ignoring case and outer spaces.
GridCraft keeps the original definition and leaves existing formulas as written.
Check their results and verify that the new calculation appears once in Values.

Before retaining a selected calculation, repair checks the previous source's
canonical headers, including generated duplicate suffixes and names that differ
only by outer spaces. If those headers are missing, incomplete or also match
the calculation, restore the original headers before repairing the report.
The check reads only the headers and keeps the existing work limits.

Generated tests compare the same report with and without recorded origins,
including renamed or cleared headers and both replacement parameters. They
check the dropped values, saved report, undo and redo, and totals after XLSX
reopening and refresh. Other tests cover calculations with outer spaces,
references between calculations and cycles.

A separate generated-XLSX regression imports direct and two-field cycles while retaining
cached report values. With complete old headers and a valid replacement, both `source`
and `range` must reach the cycle-specific rejection. Another import covers an invalid
second calculation with a name distinguished only by outer spaces. Each definition is
validated by its compiled position. The cycle tests check source records, rendered
values, calculation metadata, workbook/saved identity and dirty state, plus an existing
redo branch and usable undo/redo entries in clean and modified documents. The production
cycle detector is unchanged. The tests use synthetic GridCraft-written imports.
