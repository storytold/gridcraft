# gridcraft-vector

Toolkit-free EMF/WMF front end for GridCraft: format detection, bounded parsing,
diagnostics, the parsed representation and CPU rasterization. It depends on
`craft-metafile` for the reader, `vello_cpu`/`kurbo` for drawing and on no UI
crate.

## Public contract

- `detect_format(&[u8]) -> Result<MetafileFormat, MetafileError>` recognizes EMF,
  placeable WMF and standard WMF from the bytes, not from a MIME type or an
  extension. EMF+ is played inside an EMF container, not treated as a separate
  file format. PICT and CGM are out of scope.
- `parse(&[u8], &RenderLimits) -> Result<ParsedMetafile, MetafileError>` checks
  the encoded cap first, then parses. `ParsedMetafile` keeps the parsed picture,
  not the source bytes, so a later rasterizer can place it again at another size
  without reading the file again.
- `ParsedMetafile::diagnostics()` returns the reader's five loss counters.
  `ensure_complete()` is the strict contract for the first integration: it
  refuses a picture with any reported loss — with one positional exemption:
  classic blit records the parser actually played whose ROP is exactly
  `0x00AA0029` ("D", destination unchanged), which GDI+ appends to EMF+ Only
  files as a stub. The scan replays the parser's played/skipped state (dual
  fallback, GetDC windows) and validates every GDICOMMENT `cbData`, so a stub
  in skipped fallback records, a genuine unsupported ROP, or a structurally
  unsound record walk still refuses. A successful `parse` alone does not
  mean the picture is complete, and neither means it can be rendered.
- `rasterize(&ParsedMetafile, RasterSize, &RenderLimits) -> Result<Raster, MetafileError>`
  draws the already parsed vector model; it never reads the source bytes again.
  It refuses incomplete parses, text and unknown items instead of drawing a
  subset as if it were complete. The result is straight RGBA8, rows top-down,
  with a transparent background and exactly the requested size.
- `RasterSize` and `RenderLimits` check target sizes with checked arithmetic.
  Caller limits may be stricter than the library's absolute bounds, never
  looser.

## Limits

| Limit | Default | Absolute |
|---|---:|---:|
| Encoded input | 64 MiB | 64 MiB |
| Longest raster side | 4096 px | 4096 px |
| Raster area | 16,777,216 px | 16,777,216 px |
| RGBA buffer | 64 MiB | 64 MiB |
| Items | 200,000 | 200,000 |
| Path and clip operations | 500,000 | 2,000,000 |
| Bitmap and pattern bytes | 128 MiB | 256 MiB |
| Bitmap side | 16,384 px | 30,000 px |
| Clip depth on one item | 32 | 32 |
| Clip layers over placed items | 4,096 | 65,536 |
| Placed path elements | 500,000 | 500,000 |

These are upper bounds of the base contract, not final UI policy. Callers may
pass stricter values, never looser ones. The encoded cap is checked before
parsing; the target size is checked before raster allocation; the item, path,
bitmap and clip limits are checked on the parsed model before pixmaps or a
`RenderContext` are made; the placed-element and clip-layer limits are checked
after `place` and before drawing. `craft-metafile` has its own higher internal
limits (200,000 items, 256 MiB of kept bytes, 40 megapixel bitmaps, and so on),
so this crate cannot promise a strict parsed-memory cap before allocation: the
parser enforces its own limits, and the caller's parsed cache must be budgeted
after the fact. The bitmap byte budget covers unique straight pixel buffers;
each is premultiplied at most once per render, so it also bounds those copies.

The target size is not the whole rasterizer budget. A render also needs the
parsed model, clip paths, intermediate masks and the texture that consumes the
RGBA buffer.

## Rendering and ownership

`rasterize` borrows `ParsedMetafile`: `Picture`, `Item::Bitmap`, `Item::Pattern`
and the placed items are all read through shared references. The prototype's
`take_pixels` (which emptied the picture's bitmap buffers) is deliberately not
used. Bitmap and pattern pixels are copied once per render into premultiplied
`vello_cpu` pixmaps because `craft-metafile` stores straight RGBA and vello takes
premultiplied pixels; items sharing one pattern `Tile` share one pixmap in that
render. The copy is temporary and is dropped with the render. The final
premultiplied pixmap and the straight RGBA result are two more buffers.

Text is not rendered: `Item::Text` is an `UnsupportedRendering` error. EMF+ is
not claimed as supported merely because some of its records become model items;
it needs its own fixtures and tests. Known visual limits (WMF dash playback,
device-space pattern brushes, sub-pixel pens) are inherited from the prototype
and are not hidden.

## Diagnostics

`MetafileDiagnostics` keeps `skipped_records`, `truncated`, `dropped_images`,
`ignored_clips` and `unplayed_raster_ops`. They are reported, never silently
turned into success. The error types keep these cases apart:

- unsupported format (`UnsupportedFormat`);
- damaged header or records (`Malformed`);
- a reader error that is neither (`Parse`);
- a caller limit (`EncodedTooLarge`, `RasterTooLarge`, `SizeOverflow`);
- a picture that parsed but has losses (`Incomplete`);
- a raster buffer of the wrong length (`RasterLength`);
- an item a rasterizer cannot draw faithfully (`UnsupportedRendering`, reserved
  for the rasterizer stage).

## Cache boundary (design only, not implemented)

This crate owns no cache. The UI keeps its texture cache; the application keeps
parsed and raster caches. Planned identities and keys:

- **Content identity**: the SHA-256 of the encoded picture bytes, or an
  `Arc`/`Weak` allocation identity with a lifetime check. `(doc, id, len)` is
  not enough: a same-length replacement must invalidate both successful and
  negative entries.
- **Parsed cache**: keyed by content identity plus the parser revision and the
  limits that affected the result. It holds the `ParsedMetafile` model, not a
  texture.
- **Raster cache**: keyed by parsed identity plus the final target pixel size
  (width and height), pixel format and any renderer setting that changes
  pixels. Zoom and DPI both end in that size; a bucket with hysteresis avoids
  re-rasterizing at every one-pixel zoom step, and the picture must never be
  scaled twice.
- **Texture cache**: stays at the UI layer, keyed by the raster identity and
  owning the GPU handle. It is not part of this crate.
- **Invalidation**: content change, parser or renderer revision change, limit
  change, target size crossing a bucket, and workbook close.
- **Negative entries**: bounded by count and bytes, and cleared on content
  change or workbook close.
- **Accounting**: parsed model bytes, bitmap and pattern pixels, clip paths,
  raster buffers and textures are counted separately and against one overall
  budget; eviction is least-recently-used, but entries drawn in the current
  frame are pinned so none turns into a placeholder mid-frame.
- **Isolation**: no process-wide cache across egui contexts or workbooks; a
  closed workbook takes its entries with it.

No global cache exists in this stage.

## Origins

The compatibility fixtures under `tests/fixtures` are our own synthetic
metafiles, generated by the scripts under `tests/fixtures/generators`. See
`tests/fixtures/PROVENANCE.md` for each file's SHA-256, size, generator and
licence.
