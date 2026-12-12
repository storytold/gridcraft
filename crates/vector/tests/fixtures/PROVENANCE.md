# Fixture provenance

The nine EMF files are our own synthetic EMFs, copied unchanged from the
`gcf002c-proof` prototype at `a separate local test-data directory (not transferred)`. The five
WMFs were recorded by Windows GDI (see below). They contain no third-party
artwork, fonts, user documents or personal data.

The generators under `generators/` are the prototype's scripts, copied with
only their output paths changed (they now write next to this file). Running them
reproduces every committed byte:

```powershell
cd crates/vector/tests/fixtures/generators
python make_vector_emf.py
python make_dash_emf.py
python make_negative_emf.py
python make_styles_emf.py
python make_transform_emf.py
python make_clip_emf.py
python make_pattern_emf.py
python make_alpha_emf.py
```

The five WMFs below are recorded by Windows GDI itself (GC-EMF-003C-R4, not
hand-written records). They need Windows and PowerShell to regenerate; the
committed files are what `cargo test` uses:

```powershell
cd crates/vector/tests/fixtures/generators
.\make_gdi_wmf.ps1            # writes the five .wmf files next to PROVENANCE.md
.\play_wmf_gdi.ps1 -Source ..\gdi_rect.wmf -Output rect.png -Width 500 -Height 400 -WindowWidth 1000 -WindowHeight 800
```

`make_gdi_wmf.ps1` uses `CreateMetaFileW`, `SetMapMode` (MM_ANISOTROPIC),
`SetWindowOrgEx(0,0)`, `SetWindowExtEx(1000,800)`, `CreateSolidBrush`,
`CreatePen`, `SelectObject`, `Rectangle`, `Ellipse`, `Polygon`, `MoveToEx`,
`LineTo`, `CloseMetaFile`, `GetMetaFileBitsEx` and `DeleteMetaFile`, checks
every return value, and deletes its GDI objects. `play_wmf_gdi.ps1` is the
independent reference: it strips any placeable header, then plays the
standard WMF with `PlayMetaFile` into a DIB section (white background,
viewport 500x400 for these files) and saves PNG. The GDI-recorded
`SELECTOBJECT` handles are 0-based creation indexes, and the header's
object count is the number of `CREATE*` records; Windows playback allocates
its handle table from that count, so a hand-made file that writes 0 there
plays back with the default white brush in GDI while a sequential reader
still selects the created brush (the GC-EMF-003C-R3 synthetic fixture did
exactly this). The placeable fixture is the standard GDI records of
`gdi_mixed.wmf` with only an Aldus header prepended (bounds 0,0,1000,800,
1440 units per inch, XOR checksum of the first ten words).

The eleven `text_*` files (GC-EMF-004A) are recorded by `make_gdi_text.ps1`
(`CreateEnhMetaFileW`/`CreateMetaFileW`, `CreateFontIndirectW`, `TextOutW`,
`ExtTextOutW`, `PolyTextOutW`, system Arial / Times New Roman / Consolas by
name only — no font files are committed) and played back to PNG references by
`play_emf_gdi.ps1` (`PlayEnhMetaFile` into a 640x512 DIB section) and
`play_wmf_gdi.ps1`. Window extent is 1000x800 throughout; glyph heights below
about −26 logical units fail in this enhanced-metafile DC, so the small case
uses −28. Regeneration is byte-stable except `text_cyrillic.emf`, where two
padding bytes inside the second text record differ between runs (observed
2026-12-10); the committed copy's hash is the table's.

| Fixture | Size | SHA-256 | Origin and generator | Purpose |
|---|---:|---|---|---|
| `vector_simple.emf` | 508 B | `ba08b262d948950507e60120bab1aeffd2e1cbd41bcedcf1fa2d996ae313cb08` | `gcf002c-proof/fixtures/vector_simple.emf`, made by `make_vector_emf.py` from hand-written GDI records | A valid EMF with fill, stroke and a separate line; format and parse tests |
| `dash_solid.emf` | 412 B | `69f4d9786049c3eb2c43c0588302b7ce5bdf1cc4acf3fcb7a56aa8fdc92bf20e` | `gcf002c-proof/fixtures/dash_solid.emf`, made by `make_dash_emf.py` (GC-EMF-011B CR-023: header nRecords now counts physical records, 12 -> 15; only that field changed) | Solid and dashed pens; parse, truncation and dash tests |
| `neg_clippath_or.emf` | 412 B | `bbe4b513d5d8796c799273bc662b3501d8332699688104b5277ac5fe286dcb72` | `gcf002c-proof/r7/neg_clippath_or.emf`, made by `make_negative_emf.py` | A well-formed EMF whose `SELECTCLIPPATH` with `RGN_OR` is reported as `ignored_clips=1`; strict-mode test |
| `neg_text.emf` | 292 B | `2b1fec349ccb307d794b90cba5c2936a921bb5741eaff455e1c737ccfdb93fa1` | `gcf002c-proof/r7/neg_text.emf`, made by `make_negative_emf.py` | A well-formed EMF with a native text item; keeps the text/unsupported-rendering case visible |
| `styles.emf` | 2260 B | `e4f92c4bf7478b9f7a0f6d58aeb223f99df4dde227c39eb4dfe4d5d26803ab75` | `gcf002c-proof/fixtures/styles.emf`, made by `make_styles_emf.py` (GC-EMF-011B CR-025: header nRecords now counts physical records, 27 -> 129; only that field changed) | Caps, joins, miter limit, fill rules and pen styles |
| `transforms.emf` | 3732 B | `5c7196a07b5db071bff3878d33e7f3cc22f512308f8ab27943bab85b7d25cd11` | `gcf002c-proof/r3/transforms.emf`, made by `make_transform_emf.py` | Translate, uniform/non-uniform scale, rotate 90 and mirror, vector and bitmap |
| `clips.emf` | 2156 B | `c13519694e62d6fa02cfe1cd7c77b7840b2e06dcd85fbe3b249fa34d896bf13e` | `gcf002c-proof/r4/clips.emf`, made by `make_clip_emf.py` | Rectangular region, clip path, nested clips, SaveDC/RestoreDC, bitmap clipping |
| `pattern.emf` | 1848 B | `9a606f57d0db0251be856aebd0d6d40bab6303e27317a729e0e4d4dbfec1d0ba` | `gcf002c-proof/r5/pattern.emf`, made by `make_pattern_emf.py` | DIB pattern brush, pattern under a clip path |
| `alpha.emf` | 11268 B | `b077593763257cfd3e49467002b84271aaceccfd14b1c82a6a6d25997f612269` | `gcf002c-proof/r6/alpha.emf`, made by `make_alpha_emf.py` | Bitmap placement, per-pixel and constant alpha, blending, mixed vector/raster |
| `gdi_rect.wmf` | 158 B | `e678176e3763ba3a18647fe142b42265d4da9d59b7377b744aab70749817cc7f` | Recorded with `make_gdi_wmf.ps1` (`CreateMetaFileW`); blue `RGB(0x33,0x66,0xCC)` rectangle (100,100)-(500,400), black pen width 8 | GDI-generated standard WMF: fill colour and geometry |
| `gdi_fills.wmf` | 236 B | `b92c55990fddc011c035e0ef780978779b2e6e2ec16c2d375166846912e8b9d8` | `make_gdi_wmf.ps1`; red rectangle, green ellipse, blue polygon | Several fills keep their own colours |
| `gdi_strokes.wmf` | 284 B | `f6a0786e57e6b4bdd481e7c5fb401ceaaea1571b35da73581ea40c429973d249` | `make_gdi_wmf.ps1`; null brush, red/green/blue/magenta pens of widths 24/12/36/8 | Pen colours and widths, line |
| `gdi_mixed.wmf` | 312 B | `75a810d1fb8af3df194395c19f5c8d1fb691129b11126c49c8cade5816b0b20f` | `make_gdi_wmf.ps1`; orange rectangle, teal ellipse, purple polygon, dark-blue line | Fills and a line together |
| `gdi_mixed_placeable.wmf` | 334 B | `6525babe27988ca80be50f911a457239f706a16bf2ce8f33e5a206fc5f58d8fa` | `gdi_mixed.wmf` records plus an Aldus placeable header written by `make_gdi_wmf.ps1` | Placeable variant renders like the standard one |
| `text_latin.emf` | 1160 B | `ac76d6ac540910fbefe8bacccc6aceaea3dcd291fe33f2186310a2bab05e0ef5` | `make_gdi_text.ps1` (`CreateEnhMetaFileW`, Arial −48, `TextOutW`+`ExtTextOutW`) | Latin text records (EMR_EXTTEXTOUTW) |
| `text_cyrillic.emf` | 1620 B | `ac7c8fa9ba6f203ff80af5117597e5cf358e99f7e83bb9d7f3b51a2372688758` | `make_gdi_text.ps1`; Arial/Times, RUSSIAN_CHARSET | Cyrillic `Привет, мир!` (UTF-16 record, charset 204) |
| `text_engineering.emf` | 1608 B | `7867dbf20d540cd6fc2065f933f698f269c70c2ee71be93d301828674163a6f3` | `make_gdi_text.ps1`; Arial RUSSIAN + Consolas | Ø ± ≈ and Greek symbols |
| `text_styles.emf` | 3520 B | `69e320b1cfe940f1a22a6abf95e6855a507e2643ef2e84eb2b28db484885f5a1` | `make_gdi_text.ps1` | Bold/italic/underline, heights −28/−48/−96/+60 |
| `text_align.emf` | 1468 B | `9ed0de3efc4ccbaad507267f81d63a8752dd0d82a89036ebcf5a31645c28bc36` | `make_gdi_text.ps1` | TA_LEFT/CENTER/RIGHT, TOP/BASELINE/BOTTOM |
| `text_rotated.emf` | 1952 B | `2a65a14c3c78376dced364a7d5bcf762890ff8072c77cd0682e03115b0ec78ba` | `make_gdi_text.ps1` | Escapement 900/−450/1800 |
| `text_background.emf` | 1168 B | `4df6120f2978d3ce4a1e72673195f6859c90440c99bba17bf21a44e8d276334e` | `make_gdi_text.ps1` | ETO_OPAQUE rect (yellow) vs transparent |
| `text_advances.emf` | 1044 B | `1a77b69f38b970097d534c927c45b3a477e14bee1cf7c38e9e77ff6ff73e5a81` | `make_gdi_text.ps1` | Explicit dx arrays, ETO_PDY pairs |
| `text_clipped.emf` | 1232 B | `34b6d8eff34421585c34079cbd00f68e542fb49c21c6ccd25530f75cd42c2313` | `make_gdi_text.ps1` | IntersectClipRect + ETO_CLIPPED |
| `text_poly.emf` | 1004 B | `03cb7e6acc64015926762cf1218470c3ea2b48204e5265e1c0069aba2f0c3fbe` | `make_gdi_text.ps1` (`PolyTextOutW`) | GDI expands PolyTextOutW into EXTTEXTOUTW records |
| `text_cyrillic.wmf` | 330 B | `e1710db0e2fee382450171948dfba6bee8b1ada1ee97b6d53623bf5210cd805b` | `make_gdi_text.ps1` (`CreateMetaFileW`, RUSSIAN_CHARSET) | META_TEXTOUT + META_EXTTEXTOUT with CP1251 text |
| `text_width.emf` | 1912 B | `18232b1cd7809a9d6b2292541edd2ee14c2dd4464af3919fbc366cd1187773be` | `make_gdi_text.ps1` (004B) | LOGFONT width 0/20/36: GDI dx totals 217/205/367 (mapper face choice + stretch) |
| `text_decor.emf` | 2004 B | `84b56462e0fbb481f855aa4924ead46161a766a278f465954683739c7216401f` | `make_gdi_text.ps1` (004C) | Underline and strikeout fonts |
| `text_mixed.emf` | 1044 B | `d5b37bcae36c23eaaa8f5d1e451830673695ea1a2403d15482471fc5f908a958` | `make_gdi_text.ps1` (004C; GC-EMF-011B CR-022: NULL_BRUSH selected before the blue outline rect, +12 B SELECTOBJECT record) | Order: red fill rect, text, blue outline rect (no fill) over text |
| `text_missing_glyph.emf` | 2568 B | `aa8a8f80ed437aa5e2802d9132220352cb74f725e2c4210f1c8480a4e5caece3` | `make_gdi_text.ps1` (004C) | Emoji and CJK in Arial (missing-glyph/fallback behaviour) |
| `text_missing_font.emf` | 936 B | `b59f8be6ccf189cb09bd3fdec74c596b745f36382984eead2f3bcce2de01bbf1` | `make_gdi_text.ps1` (004C) | Family `NoSuchFamilyXYZ123` (GDI substitutes at record time; name kept) |
| `text_combining.emf` | 1040 B | `bd236beebf149a553fd0f1de4a034cf490b27f2e6cb14ad37aa756afa77f6e86` | `make_gdi_text.ps1` (004C) | Decomposed accents (e+U+0301, A+U+030A), Å, ﬁ ligature char |

Licence of the fixtures and generator scripts: MIT OR Apache-2.0, the same as
GridCraft and `craft-metafile`.

The prototype's larger media, PNG references and the synthetic XLSX are **not**
transferred. They stay in `a separate local test-data directory (not transferred)`.


The three mfplus_*.emf files were recorded by GDI+ itself (System.Drawing
Metafile, GC-EMF-007): \mfplus_shapes_only.emf\ and \mfplus_text_only.emfare EMF+ Only (no classic drawing records beyond GDI+'s trailing stub BITBLT),
\mfplus_shapes_dual.emf\ is EMF+ Dual (EMF+ records plus a classic fallback
for the same shapes). They contain shapes/text drawn by the generator script
with stock Arial/Consolas font names only — no font data, no third-party
artwork. Regenerate with `generators/gen_plus.ps1` under Windows PowerShell 5.1 (GC-EMF-011B CR-024: the script now lives in this repository and regenerates exactly these three fixtures under their committed names; verified byte-identical against the committed files).


The \mfplus_dstinvert_injected.emf\, \mfplus_stub_twice.emf\,
\mfplus_comment_injected_classic.emf\, \mfplus_sig_outside.emf\ and
\mfplus_damaged_comment.emf\ files are byte-level derivatives of the three
GDI+ fixtures above (records inserted or patched by the GC-EMF-008
negative-test generator `generators/make_emfplus_negative.py`: an extra DSTINVERT BITBLT, a duplicated stub BITBLT,
an EMF+ comment injected into the classic ROP fixture, a signature straddling
a record boundary, and a corrupted EMF+ subrecord size). \mfplus_classic_rop.emfis the classic-EMF ROP scenario recorded by GDI in GC-EMF-007. All remain our
own synthetic recordings; no third-party artwork or fonts.


The \mfplus_damaged_comment.emf\ and \mfplus_classic_rop.emf\ files are the
GC-EMF-007 classic ROP scenario recording and a byte-patched derivative of
\mfplus_shapes_only.emf\ (second GDICOMMENT subrecord size corrupted), made
for the GC-EMF-008 negative tests.

The GC-EMF-008-R1 additions (regenerated by `generators/make_emfplus_negative_r1.py`, byte-identical to the committed files at GC-EMF-011B; \mfplus_cbdata_below_signature.emf\ 540 B
\449502680626cc075d92a0c7f2c2d37b7d037815d6e5944ccb3be0296da6b767\;
\mfplus_cbdata_beyond_record.emf\ 540 B
\6085b4133850523317782078184c952b4f983a2b135fb7bb6f53b0c0f4b5ad52\;
\mfplus_cbdata_padding.emf\ 540 B
\1f73c56de60136656d02813f03be8833e8437bd631d6d1dc4b8870d1e61c780f\;
\mfplus_dual_getdc_dstinvert.emf\ 1732 B
\2f2f9eaa23b2c9be2edfa476985fe473a8525f3ebe057bbca0a7f8523daa805e\;
\mfplus_short_bitblt_plus_dstinvert.emf\ 580 B
\6f33896f5da3811137eb9100017d2eff846d7da6fe0fa2f04d74c2529e9cc0f3\;
\mfplus_stub_huge_size.emf\ 540 B
\875a8ffe329ba44bd22d2cd96959175539e01b816c85bd54da9cce0f169e0f97\;
\mfplus_false_comment_cbdata.emf\ 792 B
\28166b3a7583dc9244f36c0df37f6ce7023c58981188a175e5de9cec588e4c35\) are
byte-patched derivatives of the same GDI+ fixtures (cbData patched below the
identifier size, beyond the record, and short with nonzero padding; a
GetDC-window DSTINVERT injected into the dual file; the stub BITBLT truncated
to 40 bytes plus a DSTINVERT; the stub size patched to 0xFFFFFFF0; a sole
cbData-invalid EMF+ comment injected into the classic ROP fixture), made by
the GC-EMF-008-R1 negative-test generator. Same licence as above.
