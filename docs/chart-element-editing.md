# Chart element selection and editing

This change builds on the chart-format model and XLSX persistence described in
[chart-formatting.md](chart-formatting.md). It adds editing controls, not a second
copy of the chart model. Every accepted edit is sent through engine commands.

Clicking a data point selects its series. Group selection marks individual bars
and explicit marker glyphs. Connecting lines and interpolated segments of a
smoothed path do not produce selection boxes. Gridlines are selected as a group. Arrow keys cycle
the elements that actually exist, and
Ctrl/Cmd+1 opens chart formatting when a chart is selected.

Per-point formatting is available through the Format pane even though a point
click selects its series: with a point selected, set its fill, and for line-series
points set its line and marker formatting.

The formatting pane offers an element selector, Fill & Line, element options,
and Size & Properties. It includes axis bounds/units, primary logarithmic and
reversed axes, major/minor tick marks and strokes; series lines/markers and
smoothing; text roles; trendline controls; and the upstream Data Table controls.
Colors use the shared palette, retaining HEX entry. Numeric controls keep drafts
and support stepping from inherited defaults instead of rejecting an empty box.

Home-tab font commands target the selected chart text role while the chart has
selection, instead of silently formatting its highlighted source cells. Chart
text styles inherit the chart-wide style; cell formatting is unchanged once
chart selection is released. The chart context menu offers element-relevant
formatting and deletion actions and preserves Select Data and chart-kind controls.
Legend groups can be dragged after enabling **Overlay Legend**; trendline-label groups can be dragged directly.

This is not full Excel formatting parity: error bars, 3-D, and the complete
data-label layout model are not implemented; per-point formatting covers point
fills and line-series line and marker controls. Effect support and its limits are
listed in `chart-parity.md`.
Series hit testing checks the ownership metadata the renderer records in
`Drawing.owners` (`drawing.owner(index)`) before falling back to rendered
colors, so owned series remain separately selectable even when their colors
match. The color fallback only serves primitives without ownership metadata
(for example trendlines), where coincident colors can still make selection
ambiguous, and line-only or filled series have more limited selection feedback.
Standalone image export, clipboard/duplication, and installation-local templates
are separate subsequent parts. Actual UI captures and manual Excel inspection
remain distinct from automated rendering and persistence tests.
