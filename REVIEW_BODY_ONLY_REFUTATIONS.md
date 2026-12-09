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

4. **Reduce edge coverage instead of overlaying the same color.** Refuted by the
   coverage test `crates/chart/src/tests.rs:3595` `pct_presets_cover_the_surface_they_declare`,
   which measures painted foreground area and asserts pct10/pct50/pct90 coverage
   matches the declared fractions instead of double-counting overlapping motifs.

5. **Keep the 12 o'clock split out of wedge glows.** Refuted:
   `crates/chart/src/render/effects.rs:321` `glow` emits rings through `outline`
   (`:336`), and `outline`'s wedge arm at `:179-183` emits one complete sector;
   only `grown`'s fill arm at `:134-151` splits at 12 o'clock, which glow does
   not use.

6. **Render a data label that contains only a legend key.** Refuted:
   `crates/chart/src/render.rs:163-165` keeps a key-only label alive, and
   `crates/chart/src/tests.rs:4106` `legend_key_swatch_is_drawn_before_the_label_text`
   asserts one swatch per label and its order before the text.

7. **Apply the saved picture tile flip when sampling each tile.** Refuted:
   `crates/chart/src/render/fill.rs:461-469` reads `a:tile@flip` and swaps the
   source-space `u`/`v` endpoints on odd columns/rows before constructing the
   image primitive, so the sampler receives the mirrored source rectangle.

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
