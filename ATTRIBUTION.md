# Asset attribution

Every non-code asset in this repository (images, icons, fonts, example files, presets) is listed here with its author, source and licence. `cargo xtask assets` (part of `cargo xtask ci`) fails if an asset file is missing from this table.

**Policy (mandatory):** GridCraft contains **no Microsoft, Adobe, Avid or Autodesk iconography, images, artwork, fonts, templates, themes, table styles or sample files**. Every asset is original work by GridCraft contributors or third-party material under an open licence (OSI open source, public domain / CC0, or Creative Commons that allows redistribution). Screenshots of Microsoft software are never committed. Font files are not added here: shared fonts live in [storytold/craft-fonts](https://github.com/storytold/craft-fonts), an optional build input (`CRAFT_FONTS_DIR`). The one exception is the ArtCraft brand files in `docs/brand/`: ArtCraft trademarks, not open source, used under `docs/brand/LICENSE-brand.txt`.

Generated-in-code art is original and has no file to list: the UI icon set (`crates/ui-egui/src/icons.rs`), themes (`crates/engine/src/cmd/view.rs`), cell styles (`crates/engine/src/cmd/format.rs`), table styles (`crates/engine/src/tables.rs`), chart palettes and the sample workbooks (`crates/engine/src/sample.rs`).

| Asset | Author | Source | Licence | Notes |
|---|---|---|---|---|
| `same-file` 1.0.6 (dependency) | Andrew Gallant and contributors | https://github.com/BurntSushi/same-file/tree/1.0.6 | `Unlicense OR MIT` (MIT alternative used; notice in `NOTICE`) | Already present in Cargo.lock transitively; used directly for safe directory-handle identity checks before and after queued VBA output. No source copied or modified. |
| `epaint_default_fonts::EGUI_ICONS`, `epaint_default_fonts::EMOJI_ICON` (dependency font inputs) | John Slegers | [egui 6d518fc](https://github.com/storytold/egui/tree/6d518fc799681571963842f95b55a6b68431b15a/crates/epaint_default_fonts/fonts), [emoji-icon-font](https://github.com/jslegers/emoji-icon-font) | MIT (Copyright (c) 2014 John Slegers; full upstream text in `NOTICE`) | egui-icons.ttf is the five-glyph subset; emoji-icon-font.ttf is the full monochrome fallback. Registered by the production default font definitions; dependency assets unmodified here, no font file copied into this repository. |
| `epaint_default_fonts::HACK_REGULAR` (dependency font input) | Source Foundry Authors (Hack; DejaVu and Bitstream Vera foundations) | [egui 6d518fc](https://github.com/storytold/egui/tree/6d518fc799681571963842f95b55a6b68431b15a/crates/epaint_default_fonts/fonts), [Hack](https://github.com/source-foundry/Hack) | MIT + Bitstream Vera License (full upstream texts in `NOTICE`) | Hack-Regular.ttf is egui's bundled monospace face and GridCraft's last-resort symbol fallback. Dependency asset unmodified here, no font file copied into this repository. |
| `epaint_default_fonts::NOTO_EMOJI_REGULAR` (dependency font input) | The Noto Project Authors | [egui 6d518fc](https://github.com/storytold/egui/tree/6d518fc799681571963842f95b55a6b68431b15a/crates/epaint_default_fonts/fonts), [Noto Emoji](https://fonts.google.com/noto/specimen/Noto+Emoji) | SIL Open Font License 1.1 (full upstream text in `NOTICE`) | NotoEmoji-Regular.ttf is enabled by egui's `monochrome_emoji_fonts` feature and used as the monochrome emoji fallback. Dependency asset unmodified here, no font file copied into this repository. |
| `epaint_default_fonts::UBUNTU_LIGHT` (dependency font input) | Canonical Ltd. and the Ubuntu Font Family authors | [egui 6d518fc](https://github.com/storytold/egui/tree/6d518fc799681571963842f95b55a6b68431b15a/crates/epaint_default_fonts/fonts), [Ubuntu font](https://design.ubuntu.com/font) | Ubuntu Font Licence 1.0 (full upstream text in `NOTICE`) | Ubuntu-Light.ttf is egui's default proportional face. Dependency asset unmodified here, no font file copied into this repository. |
| `Exit` label in the interface catalogs (translation data, no separate file) | [Craft i18n translators](https://github.com/storytold/craft-i18n/blob/5b5958faedbf7a4ea240511d67cdfad45fde2e30/ATTRIBUTION.md) | [Shared catalogs at `5b5958fa`](https://github.com/storytold/craft-i18n/tree/5b5958faedbf7a4ea240511d67cdfad45fde2e30/locales) and the [Romanian PhotoCraft catalog](https://github.com/storytold/craft-i18n/blob/5b5958faedbf7a4ea240511d67cdfad45fde2e30/locales/ro/photocraft.tsv) | MIT OR Apache-2.0 | Uses 17 common entries and the Romanian whole-app Exit entry. |
| Interface translations from craft-i18n (embedded at build time from `CRAFT_I18N_DIR`, no file here) | [Craft i18n translators](https://github.com/storytold/craft-i18n/blob/main/ATTRIBUTION.md) | [craft-i18n](https://github.com/storytold/craft-i18n) `locales/*/common.tsv` and `locales/*/gridcraft.tsv` at the commit in `craft-i18n.rev` | MIT OR Apache-2.0 | Used for labels the catalogs in `crates/ui-egui/src/i18n/` lack. |
| Regional format data in `crates/core/src/region.rs` (data, no file of its own) | Unicode, Inc. (Unicode CLDR) | [cldr-json](https://github.com/unicode-org/cldr-json) (`cldr-numbers-full`, `cldr-dates-full`) and ICU's CLDR 48 data | Unicode License v3 (`Unicode-3.0`; full text in `NOTICE`) | Separators, month and weekday names, AM/PM words, currency symbols and date order of the built-in regions. No CLDR file is copied into this repository. |
| Polish formula function names in `crates/formula/src/input/pl.rs` (data, no file of its own) | PhpSpreadsheet Authors | [PhpSpreadsheet `locale/pl/functions`](https://github.com/PHPOffice/PhpSpreadsheet/blob/master/src/PhpSpreadsheet/Calculation/locale/pl/functions) | MIT (Copyright (c) 2019-2026 PhpSpreadsheet Authors; full upstream text in `NOTICE`) | The English-to-Polish function name table (`FUNCTIONS`). Names not in that table come from Microsoft's pl-pl support pages and #1678's Excel for the web observation. No PhpSpreadsheet file is copied into this repository. |
| `docs/brand/artcraft-logo.svg` | ArtCraft Team | ArtCraft brand kit | ArtCraft brand terms (`docs/brand/LICENSE-brand.txt`) | Trademark, not open source |
| `docs/brand/artcraft-logo.png` | ArtCraft Team | ArtCraft brand kit | ArtCraft brand terms | Trademark |
| `docs/brand/artcraft-logo-white.svg` | ArtCraft Team | ArtCraft brand kit | ArtCraft brand terms | Trademark |
| `docs/brand/artcraft-logo-white.png` | ArtCraft Team | ArtCraft brand kit | ArtCraft brand terms | Trademark |
| `docs/brand/artcraft-mark.svg` | ArtCraft Team | ArtCraft brand kit | ArtCraft brand terms | Trademark |
| `docs/brand/artcraft-mark.png` | ArtCraft Team | ArtCraft brand kit | ArtCraft brand terms | Trademark |
| `docs/brand/artcraft-mark-black.svg` | ArtCraft Team | ArtCraft brand kit | ArtCraft brand terms | Trademark |
| `docs/brand/artcraft-mark-black.png` | ArtCraft Team | ArtCraft brand kit | ArtCraft brand terms | Trademark |
| `docs/brand/LICENSE-brand.txt` | (licence text) | project | — | |
| `assets/app-icon/gridcraft.svg` | GridCraft contributors | original (hand-written SVG; `packaging/icons.sh`) | MIT OR Apache-2.0 (`assets/app-icon/LICENSE.txt`) | PLACEHOLDER app icon (ledger page); replaced by the owner's creature art later |
| `packaging/macos/dmg/background.svg` | @XusBadia | original (hand-written SVG, derived from the GridCraft app icon `assets/app-icon/gridcraft.svg`, referenced via `<image>`, not copied; text is outlined glyph paths; `packaging/macos/dmg/generate.py` renders it to `background.tiff`) | MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`) | GridCraft macOS DMG window background for the Finder window; added 2026-10-08 |
| `packaging/macos/dmg/background.tiff` | @XusBadia | Rendered from `packaging/macos/dmg/background.svg` by `packaging/macos/dmg/generate.py` | MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`) | 1x + 2x HiDPI TIFF for the macOS DMG window; includes the app icon (see its row) and LittleCMS's built-in sRGB profile ("No copyright, use freely") |
| `assets/app-icon/gridcraft-1024.png` | GridCraft contributors | original (hand-written SVG; `packaging/icons.sh`) | MIT OR Apache-2.0 (`assets/app-icon/LICENSE.txt`) | Placeholder icon, rendered from gridcraft.svg |
| `assets/app-icon/gridcraft-macos-512.png` | GridCraft contributors | original (hand-written SVG; `packaging/icons.sh`) | MIT OR Apache-2.0 (`assets/app-icon/LICENSE.txt`) | Placeholder icon, macOS grid render |
| `assets/app-icon/gridcraft.icns` | GridCraft contributors | original (hand-written SVG; `packaging/icons.sh`) | MIT OR Apache-2.0 (`assets/app-icon/LICENSE.txt`) | Placeholder icon, macOS bundle icon |
| `assets/app-icon/gridcraft.ico` | GridCraft contributors | original (hand-written SVG; `packaging/icons.sh`) | MIT OR Apache-2.0 (`assets/app-icon/LICENSE.txt`) | Placeholder icon, Windows exe icon |
| `assets/app-icon/hicolor/16x16/apps/ai.storyteller.gridcraft.png` | GridCraft contributors | original (hand-written SVG; `packaging/icons.sh`) | MIT OR Apache-2.0 (`assets/app-icon/LICENSE.txt`) | Placeholder icon, Linux hicolor render |
| `assets/app-icon/hicolor/24x24/apps/ai.storyteller.gridcraft.png` | GridCraft contributors | original (hand-written SVG; `packaging/icons.sh`) | MIT OR Apache-2.0 (`assets/app-icon/LICENSE.txt`) | Placeholder icon, Linux hicolor render |
| `assets/app-icon/hicolor/32x32/apps/ai.storyteller.gridcraft.png` | GridCraft contributors | original (hand-written SVG; `packaging/icons.sh`) | MIT OR Apache-2.0 (`assets/app-icon/LICENSE.txt`) | Placeholder icon, Linux hicolor render |
| `assets/app-icon/hicolor/48x48/apps/ai.storyteller.gridcraft.png` | GridCraft contributors | original (hand-written SVG; `packaging/icons.sh`) | MIT OR Apache-2.0 (`assets/app-icon/LICENSE.txt`) | Placeholder icon, Linux hicolor render |
| `assets/app-icon/hicolor/64x64/apps/ai.storyteller.gridcraft.png` | GridCraft contributors | original (hand-written SVG; `packaging/icons.sh`) | MIT OR Apache-2.0 (`assets/app-icon/LICENSE.txt`) | Placeholder icon, Linux hicolor render |
| `assets/app-icon/hicolor/128x128/apps/ai.storyteller.gridcraft.png` | GridCraft contributors | original (hand-written SVG; `packaging/icons.sh`) | MIT OR Apache-2.0 (`assets/app-icon/LICENSE.txt`) | Placeholder icon, Linux hicolor render |
| `assets/app-icon/hicolor/256x256/apps/ai.storyteller.gridcraft.png` | GridCraft contributors | original (hand-written SVG; `packaging/icons.sh`) | MIT OR Apache-2.0 (`assets/app-icon/LICENSE.txt`) | Placeholder icon, Linux hicolor render |
| `assets/app-icon/hicolor/512x512/apps/ai.storyteller.gridcraft.png` | GridCraft contributors | original (hand-written SVG; `packaging/icons.sh`) | MIT OR Apache-2.0 (`assets/app-icon/LICENSE.txt`) | Placeholder icon, Linux hicolor render |
| `assets/app-icon/hicolor/scalable/apps/ai.storyteller.gridcraft.svg` | GridCraft contributors | original (hand-written SVG; `packaging/icons.sh`) | MIT OR Apache-2.0 (`assets/app-icon/LICENSE.txt`) | Placeholder icon, copy of gridcraft.svg |
| `assets/app-icon/gridcraft-nightly.svg` | GridCraft contributors | original (the stable placeholder artwork with only its field colour deepened; `packaging/nightly-icons.py`) | MIT OR Apache-2.0 (`assets/app-icon/LICENSE.txt`) | Nightly (nightly-v1) icon master |
| `assets/app-icon/gridcraft-nightly.png` | GridCraft contributors | original (rendered from `gridcraft-nightly.svg`; `packaging/nightly-icons.py`) | MIT OR Apache-2.0 (`assets/app-icon/LICENSE.txt`) | Nightly icon, 256 px (Linux tar and runtime window icon) |
| `assets/app-icon/gridcraft-nightly-1024.png` | GridCraft contributors | original (rendered from `gridcraft-nightly.svg` on the 824/1024 Mac grid; `packaging/nightly-icons.py`) | MIT OR Apache-2.0 (`assets/app-icon/LICENSE.txt`) | Nightly icon, padded Mac master |
| `assets/app-icon/gridcraft-nightly.icns` | GridCraft contributors | original (PNG slots packed from `gridcraft-nightly.svg` renders; `packaging/nightly-icons.py`) | MIT OR Apache-2.0 (`assets/app-icon/LICENSE.txt`) | Nightly macOS bundle icon |
| `assets/app-icon/gridcraft-nightly.ico` | GridCraft contributors | original (rendered from `gridcraft-nightly.svg`; `packaging/nightly-icons.py`) | MIT OR Apache-2.0 (`assets/app-icon/LICENSE.txt`) | Nightly Windows exe icon |
| `assets/app-icon/nightly-provenance.json` | GridCraft contributors | original (written by `packaging/nightly-icons.py`) | MIT OR Apache-2.0 | Hashes and method of the nightly icon derivatives |
| `assets/app-icon/README.md` | GridCraft contributors | original | MIT OR Apache-2.0 | Icon documentation |
| `assets/app-icon/LICENSE.txt` | (licence text) | original | — | Licence of the app icon files |
| `docs/images/hero-sales.png` | GridCraft contributors | screenshot of GridCraft rendered offscreen (`crates/ui-egui/examples/snapshot.rs`) showing an original sample workbook | MIT OR Apache-2.0 | README screenshot; no third-party content |
| `docs/images/budget.png` | GridCraft contributors | screenshot of GridCraft rendered offscreen (`crates/ui-egui/examples/snapshot.rs`) showing an original sample workbook | MIT OR Apache-2.0 | README screenshot; no third-party content |
| `docs/images/grades-formulas.png` | GridCraft contributors | screenshot of GridCraft rendered offscreen (`crates/ui-egui/examples/snapshot.rs`) showing an original sample workbook | MIT OR Apache-2.0 | README screenshot; no third-party content |
| `docs/images/dark-insert.png` | GridCraft contributors | screenshot of GridCraft rendered offscreen (`crates/ui-egui/examples/snapshot.rs`) showing an original sample workbook | MIT OR Apache-2.0 | README screenshot; no third-party content |
| `docs/images/pivot.png` | GridCraft contributors | screenshot of GridCraft rendered offscreen (`crates/ui-egui/examples/snapshot.rs`) showing an original sample workbook | MIT OR Apache-2.0 | README screenshot; no third-party content |
| `docs/images/format-chart.png` | GridCraft contributors | screenshot of GridCraft rendered offscreen (`crates/ui-egui/examples/snapshot.rs`) showing an original sample workbook | MIT OR Apache-2.0 | README screenshot; no third-party content |
| `docs/images/page-break.png` | GridCraft contributors | screenshot of GridCraft rendered offscreen (`crates/ui-egui/examples/snapshot.rs`) showing an original sample workbook | MIT OR Apache-2.0 | README screenshot; no third-party content |
| Core 14 AFM metric numbers in `crates/pdf/src/symbol.rs` (Symbol: character codes and advance widths) and `crates/pdf/src/metrics.rs` (Helvetica, Times and Courier advance widths); no font file | Adobe Systems Incorporated | Adobe's Core 14 AFM font metrics files (`Symbol.afm` 001.008 and the Helvetica, Times and Courier AFMs) | Adobe's Core 14 metrics notice: the files may be used, copied and distributed for any purpose and without charge, provided the notice is kept (quoted in `crates/pdf/src/metrics.rs`) | Numbers only, typed in from the public metrics. PDF export embeds none of these fonts: Symbol and the Times faces are base-14 fonts every PDF reader supplies, and non-Arabic text outside WinAnsiEncoding is set in a predefined, non-embedded Adobe-GB1 CID font |
| Unicode values of the Symbol encoding in `crates/pdf/src/symbol.rs` (the code-to-character map; numbers only, no file copied) | Unicode, Inc. | `symbol.txt`, "Adobe Symbol Encoding to Unicode", table version 1.0 (2011-07-12), at unicode.org/Public/MAPPINGS/VENDORS/ADOBE/ | Unicode, Inc.'s notice in the file: "Unicode, Inc. hereby grants the right to freely use the information supplied in this file in the creation of products supporting the Unicode Standard, and to make copies of this file in any form for internal or external distribution as long as this notice remains attached." The file is provided as-is, without warranties | Separate from Adobe's Core 14 notice (previous row), which covers the character codes and widths; the Unicode values come from this table |

Arabic PDF text uses Noto Sans Arabic from the optional [craft-fonts build input](https://github.com/storytold/craft-fonts), pinned by the release workflow. Author: The Noto Project Authors. Licence: SIL Open Font License 1.1. Native unbundled export uses an installed Noto Sans Arabic face. No new asset file is committed.

## Native database adapter

`rusqlite` 0.41.1 and `libsqlite3-sys` 0.39.1 are MIT licensed. The bundled SQLite source is public domain (`LicenseRef-Public-Domain`). They implement the native VBA ADO / SQLite subset. No Microsoft COM/OLE DB implementation or Office binary was used.

## Windows COM adapter

WinSafe 0.0.29 (Rodrigo Cesar de Freitas Dias, MIT) supplies safe COM initialization, activation and IDispatch wrappers inside the isolated Windows broker. Cargo.lock selects the unmodified crates.io release; no Office binary/code/assets were used.

## VBA editor command bars

The v10 editor reuses `crates/ui-egui/src/icons.rs`, the original code-drawn GridCraft icon set
listed above. Toolbar geometry, theme-token colours and title chrome are original Rust/egui UI.
No asset, dependency, vendor icon, screenshot or font was added for this change.


VBA v17 uses `encoding_rs` 0.8.42 for host-defined Windows-1252 disk text, licensed `(Apache-2.0 OR MIT) AND BSD-3-Clause`. The source NOTICE includes its MIT, Apache and WHATWG texts. Packagers must retain these notices and check the final distribution.

## VBA v39 synthetic example

`examples/vba/text_v39/TextDemo.bas` and the generated `../samples/Text-v39-Demo.xlsm` / `.txt` are original synthetic test material created for this integration, under the repository MIT OR Apache-2.0 licence. No Office sample, artwork or template was used.

## VBA v40 synthetic example

`examples/vba/objects_v40/ObjectsDemo.bas`, generated `../samples/Objects-v40-Demo.xlsm` / `.pdf`, and the offscreen preview images are original synthetic material under the repository MIT OR Apache-2.0 licence. No Office sample, template or artwork was used.

## VBA v41 synthetic example

`examples/vba/books_v41/BooksDemo.bas` and generated `../samples/MultiWorkbook-v41-Demo.xlsm` / `MultiWorkbook-v41-Result.xlsx` are original synthetic material under the repository MIT OR Apache-2.0 licence. No Office sample, template, asset or artwork was used.

## VBA v42 synthetic example

`examples/vba/books_v42/TransfersDemo.bas` and generated `../samples/MultiWorkbook-v42-Demo.xlsm` / `MultiWorkbook-v42-Result.xlsm` are original synthetic material under MIT OR Apache-2.0. No Office template, sample, asset or artwork was used.

## VBA v47 synthetic charts example

`examples/vba/charts_v47/ChartsDemo.bas`, `../samples/Charts-v47-Demo.xlsm` and `../samples/Charts-v47-Demo.svg` are original synthetic material under MIT OR Apache-2.0. The workbook and SVG are generated by the native chart integration test, using GridCraft's own model and renderer. No Office-authored sample, artwork or template was used.


## VBA v48 synthetic example

| Asset | Author | Source | Licence |
|---|---|---|---|
| `examples/vba/file_locks_v48/RangeLocksDemo.bas` | GridCraft contributors | Original synthetic byte/record lock example | MIT OR Apache-2.0 |


### VBA v58 original examples and regression inputs

`validation/v58/Advanced58.bas` and the inline macro inputs in
`crates/engine/src/cmd/vba/tests/advanced_v58.rs` are original GridCraft project
work, generated for this change, under MIT OR Apache-2.0. Their sample numbers,
text and colors are original; no external workbook, artwork or application output
was used. API behavior references: public Microsoft Learn documentation for
FormatConditions, ColorScaleCriterion, Databar, Top10, AboveAverage and Shapes.

`crates/engine/examples/vba_audit_v58.rs`: original GridCraft compatibility probes,
MIT OR Apache-2.0. Creates only a new in-memory workbook from its inline inputs;
no proprietary application, third-party files or assets were used.

### Community v63 overview demo

`validation/community/Overview.bas` and its README: original synthetic macro and
instructions by the GridCraft community contributors, MIT OR Apache-2.0, written
from the public behavior contracts in docs/vba-v58.md through docs/vba-v63.md.
All labels, quantities and colors are invented inputs. The resulting PR screenshots
show our own app and original workbook only; no proprietary app or external artwork.
Screenshots are hosted separately from the proposed upstream source changes.

### Pinned WinSafe SDK dependency

| Component | Author | Source | Licence | Local changes |
| --- | --- | --- | --- | --- |
| WinSafe 0.0.29 | Rodrigo Cesar de Freitas Dias | [crates.io](https://crates.io/crates/winsafe/0.0.29), SHA-256 `9ef0ffc427f045c0cc9ebffd6f4f91153dcd2a1547b5c3c29ee3f541e16e95c6` | MIT, full notice in `NOTICE` | Unmodified. Added APIs are proposed in [craft-win32](https://github.com/storytold/craft-libs/pull/12224). The [old patch](docs/history/winsafe-fork/winsafe-gridcraft.patch) and [audit](docs/winsafe-migration.md) are historical. |

## VBA fixtures and original macro inputs

| Paths | Author / source | Licence | How obtained |
| --- | --- | --- | --- |
| `validation/v33/fixtures/native.bin`, `unsupported.bin`, `containers/NativeContainer.frm`, `containers/NativeContainer.frx` | Original GridCraft/craft-vba community generators at craft-vba commit `0bfa6f218f86eec44493fc58599e47170f0bf73b`; [generator URLs, hashes, inputs and fixture SHA-256 values](validation/v33/fixtures/provenance.json) | MIT OR Apache-2.0 | Generated from original inline Rust inputs; no proprietary application or third-party fixture. Regeneration matches all streams after excluding generated ID/CMG/DPB/GC fields from PROJECT; CFB metadata may differ. |
| `examples/vba/**/*.bas`, `examples/vba/**/*.cls`, `examples/vba/**/*.frm` | GridCraft/craft-vba community contributors; original source examples in this repository | MIT OR Apache-2.0 | Hand-written/generated synthetic macro source; inline input values; no external workbook. |
| `validation/v55/Pivot55.bas`, `validation/v57/Conditions57.bas`, `validation/v58/Advanced58.bas`, `validation/v59/Easy59.bas`, `validation/v60/Excel60.bas`, `validation/v61/Calculation61.bas`, `validation/v62/Easy62.bas`, `validation/v63/Language63.bas`, `validation/community/Overview.bas` | GridCraft community contributors; original source files in this repository | MIT OR Apache-2.0 | Original regression/demo macros with invented data. No Office sample, asset or application output. |
| `libtest-mimic` 0.8.2 (development dependency) | [Lukas Kalbertodt / upstream crate](https://crates.io/crates/libtest-mimic/0.8.2) | MIT OR Apache-2.0 | Used by the Windows acceptance harness and the native VBA host/UI test groups to report unavailable resources as actual runtime skips. |
