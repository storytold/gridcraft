# Code provenance

`src/render.rs` adapts the metafile renderer of the isolated `gcf002c-proof`
prototype (`the separate local prototype-proof crate (not transferred)`). That proof in
turn adapted:

- WordCraft `crates/render/src/media.rs`:
  - `premul_pixmap` (`159-177`)
  - the bitmap branch of `draw_vector` (`398-416`)
  - the pattern branch of `draw_vector` (`417-445`)
  - the path fill/stroke branch of `draw_vector` (`386-396`)
  - `clipped` (`470-491`), `pen` (`493-517`), `device_pixel` (`581-586`)
- WordCraft `crates/layout/src/metafile.rs`:
  - `metafile_miter_limit` (`20-24`)
  - `metafile_dashes` (`26-57`)

- Source: <https://github.com/storytold/wordcraft>
- Commit: `300672c538703d08436e67bc871eee78f5612e86`
- Licence: MIT OR Apache-2.0 (WordCraft `Cargo.toml:18`)
- Copyright: the WordCraft/Craft authors.

Changes made when moving the proof into this library:

- `rasterize` borrows `&ParsedMetafile`; it never calls `take_pixels`, so the
  parsed picture and its bitmap buffers stay intact for another render.
- The CLI, PNG encoding and inspection binaries are not carried over; the
  result is straight RGBA8 in `Raster`.
- Pattern tiles shared by `Arc` identity get one premultiplied pixmap per
  render instead of one per item.
- The strict contract checks all five parser diagnostics before drawing, and
  text or unknown items are explicit `UnsupportedRendering` errors.
- Caller `RenderLimits` are clamped to the library's absolute bounds.
- Failures return `MetafileError`; no message-only fallback is used.

The fixture files under `tests/fixtures` have their own table in
`tests/fixtures/PROVENANCE.md`. The ported renderer has a row in the root
`ATTRIBUTION.md`.
