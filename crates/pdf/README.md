# gridcraft-pdf

A small PDF 1.7 writer for shaped Arabic text, vector drawing and RGBA images.

## Font fallbacks

Builds with the pinned `CRAFT_FONTS_DIR` use Liberation Sans, Serif and Mono in place of
Helvetica, Times and Courier. All four styles are available for each family. Noto Sans Symbols
faces cover additional symbols. Native builds also include LXGW WenKai Lite for Simplified
Chinese. The same font and advances are used for measurement and drawing. The writer embeds
one full program for each face the document uses and maps its text back to Unicode.

Builds without those assets and characters still missing from the available faces can use the
standard Type1 and Adobe-GB1 fallbacks. Those resources are unembedded and may fail PDF/A font
validation. GridCraft exports PDF 1.7. PDF/A conversion and validation are separate steps.

## Installed workbook fonts
Native spreadsheet printing resolves the workbook's family name and bold/italic style against
installed standalone TrueType files. Supported glyphs use that face and its advances.
Arabic text uses the shaped Arabic path when available. The lookup reads internal family names from system/user
font folders and `GRIDCRAFT_PDF_FONT_DIR`; it does not construct paths from workbook names.
The explicit directory override is searched before system/user roots. Missing Unicode glyphs
use a fallback matching the selected face's bold/italic style. Glyph metrics and missing-glyph
results are cached per face, capped at 4096 characters to bound memory usage.
Embedded text uses document-local character codes and an explicit CID-to-glyph map.
ToUnicode maps each original character independently, including supplementary-plane characters
and characters sharing one glyph across pages. Each face can encode 65535 distinct characters
per document; further characters use the existing fallback path.
No installed font bytes are added to this repository. Faces must permit outline embedding.
The native resolver currently supports at most 32 named faces per process, up to 16 MiB per
file. TrueType collections, CFF outlines and variable-font instance selection are not yet
supported. The standard-family fallback also applies to missing or unsupported workbook faces.

Named-font loading does not hold the shared font-cache lock during filesystem access.
Up to 256 missing family/style combinations are cached for the process lifetime,
independently of the embedded-font limit. Unreadable or malformed matching font files
are skipped so a later eligible catalog entry can be used.

## API migration

The geometry-taking methods now use `Point` and `Rect` values to name their coordinates, and
`image_rgba` groups its pixel dimensions into an array. Update calls to the four changed methods as
follows:

```rust
use gridcraft_pdf::{Font, PdfDoc, Point, Rect};

let mut doc = PdfDoc::new();
let page = doc.add_page(612.0, 792.0);

// Before: page.link_page(20.0, 30.0, 80.0, 16.0, 1, 40.0, 50.0);
page.link_page(Rect::new(20.0, 30.0, 80.0, 16.0), 1, Point::new(40.0, 50.0));

// Before: page.stroke_line_dashed(0.0, 0.0, 100.0, 40.0, 1.0, [0, 0, 0], &[4.0, 2.0]);
page.stroke_line_dashed(Point::new(0.0, 0.0), Point::new(100.0, 40.0), 1.0, [0, 0, 0], &[4.0, 2.0]);

// Before: page.text_rotated(20.0, 40.0, 12.0, Font::Helvetica, [0, 0, 0], "Label", 0.2);
page.text_rotated(Point::new(20.0, 40.0), 12.0, Font::Helvetica, [0, 0, 0], "Label", 0.2);

let rgba = [255, 0, 0, 255];
// Before: page.image_rgba(10.0, 10.0, 24.0, 24.0, &rgba, 1, 1);
page.image_rgba(Rect::new(10.0, 10.0, 24.0, 24.0), &rgba, [1, 1]);
```

`Point::new(x, y)` uses the page's top-left origin, where y increases downward. `Rect::new(x, y,
width, height)` describes the destination or link rectangle in the same coordinate system. The
`image_rgba` pixel-size array is `[width, height]`.
