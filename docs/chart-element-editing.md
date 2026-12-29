# Chart element selection and editing

This change builds on the chart-format model and XLSX persistence described in
[chart-formatting.md](chart-formatting.md). It adds editing controls, not a second
copy of the chart model. Every accepted edit is sent through engine commands.

Clicking a data point selects its series. Group selection marks individual bars
and explicit marker glyphs. Connecting lines and interpolated segments of a
smoothed path do not produce selection boxes. Gridlines are selected as a group. Arrow keys cycle
the elements that actually exist, and
Ctrl/Cmd+1 opens chart formatting when a chart is selected.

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
Legend and trendline-label groups can be positioned by dragging the group. A legend
can be dragged only while it overlaps the plot area: with "Show legend without
overlapping the plot area" enabled, dragging the legend moves the chart instead, so
clear that option on the legend's options page first.

This is not full Excel formatting parity: error bars, 3-D and the complete
data-label layout model are not implemented. Clicking a point does not select it
individually; choose points by number in the pane's Point selector (0 is All). For a
point, the selector sets its fill and marker where the series type supports them, and
sets its data-label content, position, number format and delete toggle; point
borders are supported by the renderer but not exposed by this pane. On the Data
Labels page the Point selector picks the label's point number independently of the
selected series: a label edit applies chart-wide to that point number rather than
only to the selected series. Point styles for treemap and waterfall series are not
modelled.
Chart areas, plot areas, series and shape geometry expose shadow, glow and
approximated soft edges and reflections; text supports shadow and glow, while
true Gaussian blur, text inner shadow/soft edge/reflection, and shadow
align/rotate remain unsupported.
Series hit testing checks each primitive's owner from `Drawing.owners` first and
falls back to rendered colours only for primitives without an owner; that colour
fallback can be ambiguous for coincident colours, and line-only or filled series
have more limited selection feedback.
Standalone image export, clipboard/duplication, and installation-local templates
are separate subsequent parts. Actual UI captures and manual Excel inspection
remain distinct from automated rendering and persistence tests.
