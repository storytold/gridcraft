# Body-only findings: first ten (head 69e63c58b)

Each entry is the first-ten item from the PR's body-only backlog. No code change is
needed at this head: the behaviour is present in the cited file:line, so each
finding is refuted with evidence (or with the existing test that pins it).

1. **Use the resolved slice fill for category legend keys.** Refuted:
   `crates/chart/src/render/legend.rs:29` `category_key_color` calls
   `points::point_fill(chart, 0, j, point_color(data, j), None).0`, and
   `crates/chart/src/render/legend.rs:75` uses it for every pie/doughnut/treemap/
   sunburst key, so a point override colours both slice and legend key.

2. **Fit legend entries using their displayed capitalization and weight.** Refuted:
   `crates/chart/src/render/legend.rs:169-178` builds `display`/`bold` from the
   legend text style and `item_w` uses `ctx.tw_weight(&display(...), size, bold)`;
   the painted text at `:207` and `:243` uses `fit_weight(..., bold)` on the same
   `display` string.

3. **Use the same marker visibility rule in the legend and plot.** Refuted:
   `crates/chart/src/render/legend.rs:103` calls
   `cartesian::marker_visible(chart, i, s.kind)`, whose definition at
   `crates/chart/src/render/cartesian.rs:82-85` is the plot's rule
   (`has_markers` plus `marker != "none"`); the plot's line pass enforces the
   same `marker="none"` test at `crates/chart/src/render/lines.rs:413`.

4. **Reduce edge coverage instead of overlaying the same color.** Fixed: a solid fill carrying a
   soft edge is now emitted by `effects::feathered_fill` as an opaque interior inset by the radius
   plus bands fading towards the boundary, so an opaque bar actually feathers into its background
   instead of painting translucent same-colour quads over itself. The rasteriser accumulates the
   coverage of consecutive opaque fills of one colour before blending once, so adjacent pieces
   sharing an edge (the feathered bands, dense pattern ring quads and neighbouring tiles) paint
   the shared pixel solidly instead of leaving 25% of the background. Raster-level regressions:
   `soft_edge_feathers_an_opaque_bar_into_the_background`,
   `a_dense_percent_pattern_has_no_seam_at_shared_edges` and
   `adjacent_opaque_polygons_share_a_solid_edge`.

5. **Keep the 12 o'clock split out of wedge glows.** Refuted:
   `crates/chart/src/render/effects.rs:321` `glow` emits rings through `outline`
   (`:336`), and `outline`'s wedge arm at `:179-183` emits one complete sector;
   only `grown`'s fill arm at `:134-151` splits at 12 o'clock, which glow does
   not use.

6. **Render a data label that contains only a legend key.** Refuted:
   `crates/chart/src/render.rs:163-165` keeps a key-only label alive, and
   `crates/chart/src/tests.rs:4106` `legend_key_swatch_is_drawn_before_the_label_text`
   asserts one swatch per label and its order before the text.

7. **Apply the saved picture tile flip when sampling each tile.** Fixed:
   `crates/chart/src/render/fill.rs` mirrors the full tile coordinates (`1 - u`, `1 - v`) before
   clipping the tile to its visible part, the rasteriser accepts the reversed crop endpoints
   (`crates/chart/src/raster.rs`), and the UI uv mapping preserves their direction, so a clipped
   mirrored tile samples the mirrored part of the picture. Pinned by
   `a_mirrored_clipped_tile_samples_the_mirrored_part_of_the_crop` and
   `a_reversed_source_crop_is_painted_by_the_rasteriser`.

8. **Assign each destination pixel to one tile.** Refuted:
   `crates/chart/src/raster.rs:322-324` uses pixel centres for tile ownership,
   explicitly avoiding the outward-rounded edge that would assign one pixel to
   two tiles and blend it twice.

9. **Skip picture decoding when scan work is exhausted.** Refuted:
   `crates/chart/src/raster.rs:448-452` checks `cv.work == 0` before the decode
   cache lookup, so an exhausted scan budget never decodes or caches the image.

10. **Do not format an overflowing scaled tick as zero.** Refuted:
    `crates/chart/src/render/frame.rs:49-58` rejects a divisor unless every
    visible tick and the step survive division, and `tick_text` at `:72-78`
    only scales labels with an accepted divisor.

## Batch 2 (findings 11–20 of the 50-item backlog)

11. **Align the title picture with the rotated y-axis title.** Refuted:
    `crates/chart/src/render/frame.rs:105-110` calls `ctx.text_picture_rotated(..., -PI / 2.0)`
    with the same anchor and size as the rotated `Prim::Text` below it; unrotated titles use the
    horizontal path.
12. **Place default bar labels beyond the value end on reversed axes.** Refuted:
    `crates/chart/src/render/cartesian.rs:684-708` anchors to `pt` and selects offset/alignment
    from `pt` versus `pb` in both branches.
13. **Keep area shadows out of the series fill pass.** Refuted:
    `crates/chart/src/render/cartesian.rs:580` pushes the whole area run (backdrop, pattern,
    overlay) into `ctx.pattern_ranges`, and `crates/chart/src/render/lines.rs:387` skips exactly
    those indices in `style_series`.
14. **Apply the point colour to the original stroke.** Refuted:
    `crates/chart/src/render/lines.rs:328-370` rewrites the existing `Prim::Line` with its width,
    dash and phase, rather than painting a solid overlay.
15. **Share the marker limit across both passes.** Refuted:
    `crates/chart/src/render/lines.rs:269-325` draws both passes through one `MarkerBudget`.
16. **Clip the hatch stroke to the fill boundary.** Fixed: the expanded stroke quad is clipped
    to the convex piece before emission (`render/pattern.rs` `tile_motifs`), with a regression
    test asserting no stroke escapes a sloped edge.
17. **Split an area strip where it crosses its baseline.** Fixed: `area_prims` now splits the
    bowtie at the segment crossing into two convex triangles; regression test bounds painted
    area to the real 50-unit strip instead of the 100-unit bowtie.
18. **Leave actual holes in dense percentage patterns.** Fixed: dense `pct*` tiles emit a ring
    of eight foreground quads around the octagonal hole instead of painting a full square and
    covering the hole with a transparent overlay. Raster test checks ~90% coverage with a
    transparent background.
19. **Reset the legend box as well as its text.** Refuted:
    `crates/ui-egui/src/chart_tools.rs:47` assigns `format.legend = Default::default()` before
    removing the text role; `resetting_the_legend_clears_its_box_as_well_as_its_text` pins it.
20. **Restore a visible width when the user selects an outline color.** Fixed: `set_line` now
    replaces zero widths with the element default; regression test covers every element and
    verifies positive widths are kept.

## Batch 3 (findings 21–30)

21. **Use the rendered title state in Current Selection.** Fixed: `chart_tools::title_is_rendered`
    mirrors the renderer's non-empty-title/sole-series-name rule and is shared by the ribbon and
    keyboard selectors; test `title_choices_follow_the_rendered_title`.
22. **Write the border width used by column and bar series.** Fixed: `set_line`/`clear_line` take
    the chart kind and manage `border_width` for bar-like series while line series keep only
    `line_width`; test `a_bar_outline_uses_the_width_the_renderer_reads`.
23. **Include series ownership in the cache size estimate.** Refuted (already fixed):
    `crates/ui-egui/src/chartcache.rs:75` entry estimate charges `drawing.owners`.
24. **Require sampled category labels in the reversed-bar test.** Fixed: the test now asserts
    `label_y` is non-empty before its thinning assertions.
25. **Assert that each bar shadow paints before its bar.** Refuted (already fixed):
    `crates/chart/src/tests/effects.rs:172-179` compares the shadow and bar positions.
26. **Check that the crop keeps the right half of the source.** Refuted (already fixed):
    `crates/chart/src/tests/picture.rs:204-220` asserts source `[0.5, 0, 1, 1]`.
27. **Assert stock ownership for each geometry type.** Fixed: the stock test now requires
    vertical High-Low stems to belong to series 0 and horizontal Close ticks to series 2.
28. **Check that cache hits preserve series ownership.** Fixed: corpus test compares `owners` on
    both the miss and the hit.
29. **Seed a gradient before testing replacement by Pattern Fill.** Fixed: the test selects
    Gradient Fill, takes its baseline, then selects Pattern Fill.
30. **Respect the picture clip when hit-testing.** Fixed: `clipped_picture_contains` requires a
    click inside the painter's clip polygon; regression test covers clipped and unclipped images.

## Batch 4 (findings 31–40)

31. **Measure chart text with the font used to paint it.** Fixed: `Measure::text_width_styled`
    and `Ctx::fit_styled` use the effective typeface; `EguiMeasure` overrides with `text_font`.
32. **Do not resolve chart data again on every selected paint.** Fixed: the selected-paint path
    resolves only for a series selection or a cache miss; `needs_selected_data` test pins it.
33. **Skip axis titles that the chart does not render.** Fixed: keyboard and ribbon selectors
    share `axis_titles_rendered`, excluding Radar; regression test added.
34. **Render only the visible rows in the point pickers.** Fixed: both pickers use an All toggle
    and a bounded numeric `DragValue`; range test covers index 65,535.
35. **Distinguish No Effects from inherited text effects.** Fixed: the No Effects button is
    hidden when the local block is default and only the chart-wide effects supply a shadow.
36. **List histogram bins, not source observations, as label points.** Fixed: the picker uses
    `gridcraft_chart::histogram_label_count`; test `a_histogram_label_picker_uses_bins_not_source_values`.
37. **Report translated label and enabled state for Alt Text inputs.** Fixed: widget info uses
    the translated visible label and `ui.is_enabled()`.
38–39. **Effect transparency and chart-scoped Custom units.** Refuted (already fixed in
    `75ae57360`): `panes.rs` converts `opacity = 100 - transparency` for shadow/glow/reflection
    and `display_units_id` keys by chart and axis.
40. **Validate the image before replacing the existing fill.** Fixed: `chart_picture_from_path`
    performs a bounded decode and rejects truncated images; test writes a signature-only PNG.

## Not yet worked (41–50)

41, 43, 48 and 50 are already fixed by earlier commits (`788cc55e3`, `75ae57360`,
`2d2d87f80`/`40ad331fb`, `40ad331fb`). Open at this head: 42 (picture cell-placement selected
state), 44 (translate disabled-reason tooltips), 45 (outside press closes both chart menus),
46 (ChartEx legend overlay preference), 47 (native theme-colour fill overrides), 49 (compute
series ranks once).
