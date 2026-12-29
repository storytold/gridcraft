# Chart parity

> **Last reviewed:** 2026-12-06 · **Last updated:** 2026-12-06 · **Change:** minor (an unedited embedded chart keeps its original XML on save (#1668); chart-data-table keys pass the series index to the shared combo plot-kind rule, restoring compilation after #1150; earlier: a selected chart outlines its series names, category labels and values in Excel's colours, and dragging a corner of the values outline changes the plotted block, #4389, #4390; earlier: combo series drawn and saved by their own kind; earlier: chart-data-table keys pass the series index to the shared combo plot-kind rule, restoring compilation after #1150; earlier: doughnut charts: every series is a concentric ring, the first series innermost; hole size and first slice angle kept; rotated slices cover their own sweep; legend names categories; earlier: charts resize from eight handles, chart data tables, legend keys and borders, native XLSX round-trip and print/PDF; earlier: selected chart source outlines stay beneath floating objects) · **Target:** Microsoft Excel (Microsoft 365), Excel for Mac 16.113.4

Excel's chart types and chart elements against GridCraft. Part of
[target-app-parity.md](target-app-parity.md). **Breadth ~50%, ready ~30%, 40–60 h** (estimated).

Sources: `crates/model/src/features.rs` (`ChartKind`, `Chart`, `Series`), `crates/chart/src`
(layout and rendering), `crates/xlsx/src/chart.rs` (DrawingML chart parts), merged PRs #62, #116,
#158 and #161, and issue #190. Behaviour checked against Microsoft's
[Pareto](https://support.microsoft.com/en-us/excel/create-a-pareto-chart) and
[pie/doughnut](https://support.microsoft.com/en-us/excel/add-a-pie-chart) support pages.

## Chart types

| Excel type | Excel subtypes | GridCraft | Notes |
|---|---|---|---|
| Column | clustered, stacked, 100% stacked, 3-D clustered/stacked/100%, 3-D column | 3 of 7 | no 3-D |
| Bar | clustered, stacked, 100%, 3-D ×3 | 3 of 6 | no 3-D |
| Line | line, stacked, 100% stacked, with markers ×3, 3-D line | 5 of 7 (line, with markers, stacked, 100% stacked, 100% stacked with markers) | no stacked with markers, no 3-D; 100% stacked drawn as shares of each category's total and kept as `percentStacked` in XLSX; smoothed lines landed (#62) |
| Pie | pie, 3-D pie, pie of pie, bar of pie, doughnut | 2 of 5 (pie, doughnut) | no exploded, pie of pie, bar of pie; doughnut draws every series as a concentric ring, first series innermost; its legend names categories, matching Excel's default vary-by-category colours |
| Area | area, stacked, 100%, 3-D ×3 | 3 of 6 | no 3-D; 100% stacked drawn as shares of each category's total and kept as `percentStacked` in XLSX |
| X Y (scatter) | markers, smooth lines (±markers), straight lines (±markers) | 2 of 5 | no smooth lines |
| Bubble | bubble, 3-D bubble | 1 of 2 | |
| Stock | high-low-close, open-high-low-close, volume-HLC, volume-OHLC | 1 kind | |
| Surface | 3-D surface, wireframe, contour, wireframe contour | 0 of 4 | |
| Radar | radar, with markers, filled | 1 of 3 | |
| Treemap, Sunburst | 1 each | 2 of 2 | |
| Histogram, Pareto | 2 | 2 of 2 | Pareto sorts columns with a cumulative-percentage line |
| Box & Whisker | 1 | 1 of 1 | exclusive (default) and inclusive quartiles per series; XLSX round-trip; `chart.set {quartiles}` changes all series |
| Waterfall, Funnel | 2 | 2 of 2 | kinds survive XLSX round-trip (PR #161) |
| Filled map | 1 | 0 | needs geographic boundary data (licensing decision) |
| Combo | custom combinations, secondary axis | yes: each series drawn as its own kind (column, stacked column, line, line with markers, 100% stacked line with or without markers, area; bars stand upright as columns, pies, doughnuts, bubbles and chartex kinds are clustered columns, scatter series lines with markers, scatter-with-lines and radar series lines), secondary axis | |
| **Total** | ~60 subtypes | **29 (~48%)** | usage-weighted breadth higher (~65%): column, bar, line, pie and scatter dominate |

## Chart elements and formatting

| Element | Excel | GridCraft |
|---|---|---|
| Move and resize the chart object | yes | yes (eight handles, each moving only its own edges; Format Chart Area Size fields) (#190) |
| Selected chart source-data outline | visible on uncovered cells, beneath floating objects | painted above cells and below charts, shapes, pictures and slicers; retains pane clipping and right-to-left cell geometry (#2861); series names red, category labels purple, values one blue block (#4390); series that are not one block keep a blue outline per series |
| Drag the source-data outline to change the chart's data | corner handles on the outline resize the plotted range | the values outline's four corners show resize cursors; a drag previews the block and the release runs `chart.setValuesRange` as one undo step: series keep their formatting, a wider block adds series and a narrower one drops them, aligned names and category labels follow; Esc cancels (#4389). Moving the block by its edge and dragging the name or category outlines are not done |
| Chart title, axis titles | text, linked to cells, full formatting | text only |
| Legend | position, overlay, formatting, per-entry delete | position only |
| Data labels | value, category, series, percentage, from cells, callouts, position | one on/off flag |
| Gridlines | major/minor per axis, formatting | one on/off flag |
| Axis options | min/max/units, log scale, reverse order, crossing point, display units, date axis, number format | **missing** (auto only) |
| Multi-level category axis (a category range two or more columns wide beside the values: year beside month) | the outer levels grouped under the labels with separators | read (`multiLvlStrRef`), drawn (rows under the labels; columns beside them in bar charts; up to three outer levels), written back with Excel's level caches |
| Doughnut hole size, first slice angle | 10–90% hole (Excel default 75%), 0–359° first slice | Format Chart pane sliders; read from and written to `c:holeSize` / `c:firstSliceAng`; documents saved before the setting existed keep their old 50% hole |
| Secondary axis | any series | any combo series; a one-kind chart's secondary series keep their axis in XLSX |
| Trendlines | linear, exponential, logarithmic, polynomial, power, moving average, equation and R² | all six types, several per series, name, forward/backward forecast, set intercept, equation and R² label, line colour/width/dash; read, written and drawn on 2-D column, bar, line, area, scatter and bubble series; `chart.addElement` `trendline` adds/removes them. No Format Trendline pane, label position/number format not kept |
| Error bars | fixed, %, standard deviation/error, custom | **missing** |
| Up/down bars, high-low lines, drop lines, series lines | yes | **missing** |
| Data table under the chart | yes | yes for column, bar, line, area and compatible combo charts: live formatted values, blank cells, grouped category headers, optional legend keys, horizontal/vertical borders and outline; native `c:dTable` XLSX round-trip; shared UI/print/PDF rendering |
| Per-series / per-point fill, line, marker, effects | Format pane for every element | series colour only; Format Chart pane covers chart-level options |
| Chart styles and colour palettes | ~16 styles × colour sets | style number stored, own palettes |
| Chart sheets | yes | **kept, not editable**: not shown, and written back unchanged in their place on save (#727); left out when a sheet they plot is deleted or renamed. No F11 / Move Chart > New sheet |
| Chart templates (`.crtx`) | yes | **missing** |
| Recommended Charts | yes | dialog with recommendations from the data's shape (own heuristic) and an All Charts list, live previews (#215) |
| Switch Row/Column, Select Data | yes | yes (Switch on charts read from files landed in #116) |
| Recommended Charts | yes | partial (Insert ▸ Recommended) |
| Switch Row/Column, Select Data | yes | yes (Switch on charts read from files landed in #116); Select Data dialog: data range, remove series, Horizontal (Category) Axis Labels (#287). No series add/edit or hidden/empty cell options |
| Sparklines (line, column, win/loss, markers, axis) | yes | line, column, win/loss |
| PivotCharts | yes | Insert ▸ PivotChart (`insert.pivotChart`): bound to a PivotTable's report, rebuilt on refresh and layout changes, `c:pivotSource` round trip; no field buttons, innermost category level only. Opened from a file, a series whose referenced cells don't hold its cached points (Excel often points them at the PivotTable's corner cell, or takes in the grand total row) plots the cached points until the PivotTable is refreshed. A multi-level category block is compared by its innermost column (or row): when that holds the cache, the reference is kept and only the innermost level is drawn, one label per point; otherwise the innermost level is plotted from the cache; data labels and the value axis use the cache's number format, which is kept through a save |
| Animation on data change | yes (Windows) | no |

Data tables are controlled by `chart.addElement {element: "dataTable", on: true,
 dataTableKeys: true}` or `chart.set {dataTable: true}`. `chart.set` also accepts
`dataTableKeys`, `dataTableHorizontalBorder`, `dataTableVerticalBorder` and `dataTableOutline`.
Changing to an unsupported chart kind removes the table (Undo restores it). The chart legend
is independent. Bar charts keep their vertical category axis; other supported charts use the
table headers instead of repeating category-axis labels. Individual labels and values that
exceed a cell's width are shortened with an ellipsis. Tables are bounded to 128 categories,
32 series and half the available chart height; if they cannot fit, a “Data table needs more
space” notice replaces the table. Enlarge the chart or reduce its source range. Table-specific
font/fill styling and exact Excel layout fidelity are not implemented; Excel-side verification
has not been performed.

Format reference: [Microsoft's DrawingML data table documentation](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.drawing.charts.datatable?view=openxml-3.0.1).

## Effects (blur, shadow, glow, soft edge, reflection)

`a:effectLst` is modelled per chart surface, per series and per text role (`ChartEffects`) and
round-trips through XLSX. Rendering:

| Effect | Screen / raster | PDF | SVG |
|---|---|---|---|
| Shape blur (`a:blur`) | real separable-Gaussian raster of the shape's coverage replaces the solid fill | embedded raster image | embedded raster image |
| Outer shadow | shape: sharp copy (vector) or, with `blur`, a real Gaussian raster; `align` overrides `direction`; `rotateWithShape` rotates the offset with text. Text: outer shadow and glow are expanded text copies, not Gaussian rasters | raster image / vector copies | raster image / vector copies |
| Inner shadow | raster: coverage minus a shifted, blurred copy; a sharp shadow keeps the edge-quad ring | raster image | raster image (shape); text filter |
| Glow | shape: real Gaussian raster of the coverage. Text: expanded text copies (not a Gaussian raster) | raster image / vector copies | raster image / vector copies |
| Soft edge | coverage × its own blur replaces the fill (a bounded vector band fallback past the raster budget) | raster image | raster image (shape); text filter |
| Reflection | mirrored strips below the shape; with `blur`, a blurred raster; `size_y`, `distance`, alpha endpoints honoured | raster image / strips | raster image / set of strips; text mirrored `<use>` with a fading mask |
| Text inner shadow / soft edge / blur | screen painter only: glyph mask built from the shaped text's atlas quads, blurred/composited, drawn under the text transform; `gridcraft_chart::rasterize` skips text primitives | **not implemented**: the PDF text path has no glyph outline for the standard fonts; the outer shadow/glow copy fan remains | native `feGaussianBlur` / `feComposite` filters |
| Text reflection | glyph-mask mirror below the baseline | **not implemented**: copy fan only | mirrored `<use>` with a gradient mask |

Notes and honest limits:

- DrawingML blur radii are converted with `σ = radius / 2` (the radius is the two-standard-
  deviation extent), shared by screen, PDF and SVG.
- Shape filters are rasterised at one pixel per chart point, so zooming the sheet scales the
  raster rather than re-rasterising at the new scale; text masks are rasterised at up to 3×.
- A drawing's raster shape effects share a convolution work allowance. Past it, and when an
  effect's padded mask exceeds the raster limits, the effect keeps its cheaper vector
  approximation (or the crisp fill for `a:blur`) instead of stalling the drawing.
- A shape with a picture, pattern or gradient fill keeps its crisp fill when it also sets
  `a:blur` or `a:softEdge`; the filter is skipped rather than replacing the fill with one colour.
- Shadow `align` maps to the eight compass angles; `ctr`/unknown falls back to `direction`.
  Shaped chart elements have no transform, so `rotateWithShape` only changes text shadows (the
  text's own rotation).
- Model: reflection `start_pos`/`end_pos` are persisted and clamped to 0–100; `direction` and
  `size_x` are not modelled. Rendering: reflections mirror downward at full width, with the
  persisted alpha bounds applied.
- Series effects cover column/bar shapes, area strips and pie/doughnut wedges. Line series,
  point markers, funnel/treemap shapes and legend swatches have no effect draw site.
- Text effects apply to the whole run: per-character effect ranges are not modelled.

## XLSX round-trip

Charts are read from and written to DrawingML chart parts. A chart that was not edited keeps its
original chart part on save, with its style, colour and user-shape parts (#1668): everything the
model doesn't hold (axis scaling, label options, error bars, per-point formats, text boxes in the
chart) survives. Moving or resizing a chart is not an edit. The original part is not used, and
the chart is written from the model as before, when the chart was edited (title, series, kind,
legend…), when a sheet its formulas name was renamed or deleted (including references the model
doesn't hold, such as a title taken from a cell), or after a row or column insert that moved its
series. Then only the fields the model holds survive. Not kept: histogram, waterfall and other
chartex charts (their data goes through `_xlchart` defined names GridCraft renumbers on save),
and charts GridCraft can't read. The kept part's cached series values (`c:numCache`) are not
refreshed when cells change (#1677). That is the main reason charts are **~30% ready**: a user who
edits a chart from an Excel workbook still gets a simpler chart back (#1675).

Series data, categories and names may refer to defined names, as dynamic (OFFSET) ranges do:
Excel writes a workbook-scoped name as `[0]!Name` in `<c:f>`. GridCraft reads it as the bare
name and writes it back with `[0]!`; a sheet-scoped name is written `Sheet!Name`. Excel needs the
qualifier: with a bare name in `<c:f>` it draws the whole chart blank, without a repair prompt
(observed in Excel for Windows, Microsoft 365). External books (`[1]Sheet1!…`) are kept as they
are (#1686). Such series get no `numCache`/`strCache` on save (#1690).

Each series is drawn and saved as the kind `Chart::series_kind` gives it: in a combo chart its
own kind (by default the first a column and the rest lines), elsewhere the chart's kind, with a
line's own markers or a scatter's own lines kept. A combo chart is drawn on category axes: its
bars as columns, its pies, doughnuts, bubbles and chartex kinds (histogram, waterfall, funnel,
treemap, sunburst, box & whisker) as clustered columns, its scatter and radar series as lines (a
markers-only scatter with markers). In
a combo chart the series of one type on one pair of axes share the first one's grouping, as Excel
keeps them: a stacked column after a clustered one is drawn clustered, and a stacked line after
an unstacked one unstacked. Changing the chart type (to any type but a combo) applies it to every
series, dropping their own kinds; setting the type a chart already has keeps them.

The XLSX writer writes one chart group per type on each pair of axes, with axes of the kind those
groups need (category axes for a combo; category, horizontal-bar or value axes otherwise), a secondary pair whenever a series is on it, and a stock group only for 3
or 4 series. A pie or doughnut chart has no axes, so its series are one group whatever their
secondary flags. A chart without series is written with one empty group of its kind, so it
reopens as that kind (an empty combo as clustered columns, an empty stock chart as a line chart)
rather than vanishing; chartex charts (histogram, waterfall and the rest) without series are
still not kept. The reader takes the primary axes from the value axis on the left or bottom, and
orders series by `c:order`, then sets the chart's kind and each series' own kind with
`Chart::set_drawn_kinds`, the rule any reader of per-series kinds shares. A combo whose series all draw as one type reopens as a chart of
that type (it draws the same).

Known gaps: a one-kind bar chart's secondary series get secondary axes in XLSX, which the
renderer does not yet draw for horizontal charts; a stock series in a combo
beside stacked lines is saved in the stacked line group but drawn unstacked; a stock series
beside columns (other than a 3- or 4-series stock group) is saved as a line and reopens as one;
a per-series line or scatter kind left in an older GridCraft JSON workbook by a type change is
honoured (markers gained or lines lost) rather than migrated, since it can't be told from a
file's own per-series kind; the Forecast Sheet's
column chart draws and saves its forecast series as columns, not lines.

## Work (40–60 h)

1. Preserve unmodelled chart XML on round-trip: the original part is kept for unedited charts (#1668); patch only edited fields (#1675) and move references the model doesn't hold (#1676): 4–8 h.
2. Axis options, label options, gridlines per axis, legend formatting: 10–15 h.
3. Error bars; Format Trendline pane (trendlines landed): 4–6 h.
4. Per-element Format pane parity, smoothed lines, exploded pie, pie/bar of pie, 100% variants: 8–12 h.
5. 3-D column/bar/pie/area, surface and contour: 8–12 h.
6. Chart sheets, templates and PivotChart field buttons: 5–8 h. Filled map: owner decision on boundary data.

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-12-06 | minor | Chart effects: shape blur, outer-shadow/glow blur, soft edge, inner-shadow blur and blurred reflections now use a real separable-Gaussian raster shared by screen, PDF and SVG (the old multi-copy fan stays as a bounded fallback); shadow `align` and `rotateWithShape` are honoured; text inner shadow, soft edge, reflection and blur use a glyph mask on screen and SVG filters in exports, with PDF keeping the copy fan. No readiness score change. |
| 2026-11-16 | minor | A selected chart outlines its series names (red), category labels (purple) and values (one blue block), and the values outline has corner handles: dragging one changes the block the series plot through the new `chart.setValuesRange` command, keeping each series' formatting (#4389, #4390). Engine and real-input UI tests cover growing, shrinking, adding series, undo and Esc. No readiness score change. |
| 2026-11-14 | minor | Combo series drawn and saved by their own kind (`Chart::series_kind`): areas, stacked columns and marker lines in combos round-trip XLSX; the series of one type on one pair of axes share the first one's grouping on screen and in the file (as Excel keeps them); combo charts are drawn and saved on category axes (pies, doughnuts, bubbles and chartex kinds as columns, scatter and radar as lines); one-kind charts keep secondary-axis series (pie and doughnut charts stay one group); changing the type applies it to every series; charts without series survive XLSX. No readiness score change. |
| 2026-11-07 | minor | Chart-data-table keys use the shared plot-kind helper with their series index after #1150. A focused regression checks the first combo series uses a column key and later series use line keys. No readiness score change. |
| 2026-11-02 | minor | Charts move and resize from eight handles, each moving only its own edges (#190); resizing leaves the work list (1–2 h, within the 40–60 h rounding) |
| 2026-11-01 | minor | Chart data tables for column, bar, line, area and compatible combo charts: command/UI controls, formatted source values, blanks, grouped category headers, legend keys, independent borders, shared print/PDF rendering and native c:dTable import/export. Dense tables show a space notice; no readiness score change. |
| 2026-10-29 | minor | Selected charts highlight their source cells beneath floating objects, so the blue outline no longer crosses the chart; uncovered source cells remain highlighted (#2861) |
| 2026-10-25 | minor | 100% Stacked Line and 100% Stacked Line with Markers: inserted from the ribbon and All Charts, drawn as shares of each category's total, read and written as `percentStacked` |
| 2026-10-24 | minor | 100% Stacked Area: inserted from the ribbon and All Charts, drawn as shares of each category's total, read and written as `percentStacked` |
| 2026-10-24 | minor | An unedited embedded chart keeps its original chart part, with its style, colour and user-shape parts, on save (#1668) |
| 2026-10-18 | trivial | Stale notes: stock/combo, treemap/sunburst, box and waterfall kinds survive XLSX round-trip (PRs #158, #161) |
| 2026-10-18 | minor | Doughnut charts: every series is a ring (first series innermost), hole size and first slice angle modelled, editable and round-tripped; rotated slices split at 12 o'clock without overlap; legend names categories like Excel's default (#1823) |
| 2026-10-16 | trivial | Series that refer to defined names (`[0]!Name`, `Sheet!Name`) resolve instead of showing `#NAME?`, and are saved qualified, as Excel needs (#1686) |
| 2026-10-16 | minor | Box & whisker quartiles default to exclusive, honor each series on draw and XLSX round-trip; `chart.set {quartiles}` changes the method (#1453) |
| 2026-10-13 | minor | Multi-level category axes: read, drawn (outer levels under or beside the labels), written back with level caches |
| 2026-10-13 | minor | XLSX: PivotChart series whose referenced cells don't hold their cached points plot the cached points (they drew empty or with the grand total), in the cache's number format, and multi-level category blocks draw only their innermost level, one label per point (they drew every level's cells); `autoTitleDeleted` keeps a deleted automatic title off; array-constant series keep quoted text, gaps and their number format through a save, and literal series names keep their quotes |
| 2026-10-12 | trivial | chart sheets are kept on save, still not editable (#727) |
| 2026-10-11 | minor | Trendlines: all six types modelled, round-tripped through `c:trendline`, drawn with forecast and equation/R² labels; `chart.addElement` `trendline` |
| 2026-10-11 | minor | PivotCharts (`insert.pivotChart`) |
| 2026-10-11 | minor | Recommended Charts dialog with previews (#215) |
| 2026-10-11 | minor | Select Data dialog with category axis labels; a blank top-left cell makes the first column the categories (#287) |
| 2026-10-10 | minor | Smooth lines (#62) and Switch Row/Column on file charts (#116) landed; chart resize bug (#190) |
| 2026-10-10 | major | Created from a source audit: 25 kinds (25 of ~60 subtypes), element gaps, round-trip loss | 