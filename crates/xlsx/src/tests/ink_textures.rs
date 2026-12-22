//! The `GridCraft Ink` veryHidden sheet: textures and per-stroke ink data Excel can't hold.

use std::sync::Arc;

use gridcraft_core::{CellRef, Value};
use gridcraft_model::ink::InkTexture;
use gridcraft_model::{Anchor, AnchorMode, Color, Image, InkStyle, InkTool, Shape, ShapeKind, Sheet, Visibility, Workbook};

use crate::ink_sheet::{INK_SHEET_NAME, InkExtras, InkSheetData, InkTrace, build, fallback_descr, is_ink_sheet, parse, unique_name};
use crate::tests::make_zip;
use crate::{read_xlsx, write_xlsx};

/// A PNG header (magic and IHDR) claiming `w`×`h`, then `filler` trailing bytes of a repeating
/// pattern. The store reads the header, so this is enough to be a stored texture; the filler gives
/// distinct payloads distinct ids.
fn png_payload(filler: usize, w: u32, h: u32) -> Vec<u8> {
    let mut v = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
    v.extend_from_slice(b"IHDR");
    v.extend_from_slice(&w.to_be_bytes());
    v.extend_from_slice(&h.to_be_bytes());
    v.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    v.extend((0..filler).map(|i| (i % 251) as u8));
    v
}

/// A texture named `name` holding a `filler`-byte PNG payload of `w`×`h`.
fn texture(name: &str, filler: usize, w: u32, h: u32) -> InkTexture {
    let bytes = png_payload(filler, w, h);
    InkTexture::new(name, "image/png", Arc::new(bytes), w, h).expect("a texture within the caps")
}

/// Sheet data with two textures and one stroke's extras.
fn sample() -> InkSheetData {
    InkSheetData {
        textures: vec![texture("a.png", 5, 2, 1), texture("b.png", 1000, 40, 25)],
        ink: [
            (
                "{11111111-2222-3333-4444-555555555555}".to_string(),
                InkExtras { texture: Some("ab".repeat(16)), scale: Some(0.5), tool: None, order: Some(3), pressure: None },
            ),
            (
                "{AAAAAAAA-0000-0000-0000-000000000000}".to_string(),
                InkExtras { texture: None, scale: None, tool: Some("brushPen".into()), order: None, pressure: None },
            ),
        ]
        .into(),
        traces: Default::default(),
    }
}

/// The hidden sheet is built very hidden and reads back the same textures and stroke extras.
#[test]
fn round_trips_textures_and_extras() {
    let data = sample();
    let sheet = build(INK_SHEET_NAME, &data);
    assert_eq!(sheet.visibility, Visibility::VeryHidden);
    assert!(is_ink_sheet(&sheet));
    let back = parse(&sheet).expect("our own sheet reads back").data;
    assert_eq!(back, data);
}

/// A texture too large for one cell's text limit spans several chunks and still reads back.
#[test]
fn a_large_texture_spans_cells() {
    // 100 KiB of base64 is four chunks under the 30,000-character cell limit.
    let bytes = png_payload(100 * 1024, 512, 512);
    let data = InkSheetData { textures: vec![texture("big.png", 100 * 1024, 512, 512)], ink: Default::default(), traces: Default::default() };
    let sheet = build(INK_SHEET_NAME, &data);
    let used: Vec<u32> = (6..40).filter(|c| sheet.cells.get(CellRef::new(2, *c)).is_some()).collect();
    assert!(used.len() > 1, "the payload must be split");
    assert!(used.iter().all(|c| sheet.cells.get(CellRef::new(2, *c)).is_some_and(|cell| cell.value.to_text().unwrap().len() <= 30_000)));
    let back = parse(&sheet).expect("reads back").data;
    assert_eq!(back.textures.len(), 1);
    assert_eq!(back.textures[0].data.as_ref(), &bytes);
}

/// A sheet without our marker is not read, while a built one is.
#[test]
fn a_sheet_without_the_marker_is_not_ours() {
    let mut sheet = Sheet::new(INK_SHEET_NAME);
    sheet.visibility = Visibility::VeryHidden;
    assert!(!is_ink_sheet(&sheet));
    assert!(parse(&sheet).is_none());
    let ours = build(INK_SHEET_NAME, &sample());
    let mut visible = ours.clone();
    visible.visibility = Visibility::Visible;
    assert!(!is_ink_sheet(&visible), "only a veryHidden sheet is ours");
    let mut renamed = ours;
    renamed.name = "Notes".into();
    assert!(!is_ink_sheet(&renamed));
}

/// A sheet written by a newer layout version is recognised as ours but not parsed.
#[test]
fn an_unknown_version_is_not_read() {
    let mut sheet = build(INK_SHEET_NAME, &sample());
    sheet.set_value(CellRef::new(0, 1), Value::number(2.0));
    assert!(is_ink_sheet(&sheet));
    assert!(parse(&sheet).is_none(), "a newer layout must not be half-read");
}

/// Rows with malformed or missing fields are skipped without failing the read. Each row's base64
/// is valid for its payload, so only the field the row targets can be the reason it is skipped.
#[test]
fn hostile_rows_are_skipped_not_fatal() {
    let mut sheet = build(INK_SHEET_NAME, &sample());
    let row = |r: u32| sheet.cells.get(CellRef::new(r, 0)).map(|c| c.value.to_text().unwrap_or_default());
    let mut r = 2;
    while row(r).is_some() {
        r += 1;
    }
    let valid = |w: u32, h: u32| gridcraft_model::b64::encode(&png_payload(0, w, h));
    // A forged id, a texture over the pixel cap, junk base64, and a non-JSON extra. The first two
    // carry base64 that decodes and a header that parses: their id and size are the only faults.
    let rows: [(&str, String, &str, &str, String); 4] = [
        ("texture", "not-a-real-id".into(), "4", "2", valid(4, 2)),
        ("texture", InkTexture::id_for(&png_payload(0, 5000, 4000)), "5000", "4000", valid(5000, 4000)),
        ("texture", "ef".repeat(16), "4", "2", "!!!!".into()),
        ("ink", "{BAD}".into(), "", "", String::new()),
    ];
    for (i, (kind, key, a, b, data)) in rows.iter().enumerate() {
        sheet.set_value(CellRef::new(r + i as u32, 0), Value::text(*kind));
        sheet.set_value(CellRef::new(r + i as u32, 1), Value::text(key.as_str()));
        sheet.set_value(CellRef::new(r + i as u32, 2), Value::text("x.png"));
        sheet.set_value(CellRef::new(r + i as u32, 3), Value::text("image/png"));
        sheet.set_value(CellRef::new(r + i as u32, 4), Value::text(*a));
        sheet.set_value(CellRef::new(r + i as u32, 5), Value::text(*b));
        sheet.set_value(CellRef::new(r + i as u32, 6), Value::text(data.as_str()));
    }
    let back = parse(&sheet).expect("the sheet still reads").data;
    assert_eq!(back.textures.len(), 2, "only the well-formed textures survive");
    assert_eq!(back.ink.len(), 2, "the malformed extra is skipped");
}

/// Out-of-range extras are clamped on the way in and blank ones are dropped.
#[test]
fn extras_are_clamped_and_blank_ones_dropped() {
    let mut sheet = build(INK_SHEET_NAME, &sample());
    let key = "{22222222-2222-2222-2222-222222222222}";
    let row = 10;
    sheet.set_value(CellRef::new(row, 0), Value::text("ink"));
    sheet.set_value(CellRef::new(row, 1), Value::text(key));
    sheet.set_value(CellRef::new(row, 2), Value::text(r#"{"texture":"zz","scale":-3,"tool":""}"#));
    let back = parse(&sheet).expect("reads").data;
    assert!(!back.ink.contains_key(key), "an entry with nothing usable is dropped");
    let row = 11;
    sheet.set_value(CellRef::new(row, 0), Value::text("ink"));
    sheet.set_value(CellRef::new(row, 1), Value::text(key));
    sheet.set_value(CellRef::new(row, 2), Value::text(r#"{"texture":"abababababababababababababababab","scale":1000}"#));
    let back = parse(&sheet).expect("reads").data;
    let extras = back.ink.get(key).expect("kept");
    assert_eq!(extras.scale, Some(512.0));
    assert_eq!(extras.texture.as_deref(), Some("abababababababababababababababab"));
}

/// A partial pressure list longer than one cell's limit spans cells and still reads back.
#[test]
fn a_long_partial_pressure_list_spans_cells() {
    let samples: Vec<u16> = (0..17_000).map(|i| (i % 32_768) as u16).collect();
    let key = "{11111111-2222-3333-4444-555555555555}";
    let data = InkSheetData {
        textures: Vec::new(),
        ink: [(key.to_string(), InkExtras { pressure: Some(samples.clone()), ..Default::default() })].into(),
        traces: Default::default(),
    };
    let sheet = build(INK_SHEET_NAME, &data);
    let used: Vec<u32> = (3..40).filter(|c| sheet.cells.get(CellRef::new(2, *c)).is_some()).collect();
    assert!(used.len() > 1, "the pressure payload must be split");
    assert!(used.iter().all(|c| sheet.cells.get(CellRef::new(2, *c)).is_some_and(|cell| cell.value.to_text().unwrap().len() <= 30_000)));
    let back = parse(&sheet).expect("reads back").data;
    assert_eq!(back.ink.get(key).and_then(|e| e.pressure.as_deref()), Some(samples.as_slice()));
}

/// An over-limit pressure list costs only the pressure: the stroke's texture and scale stay and
/// the reader says the sheet was recovered only in part.
#[test]
fn overflowing_pressure_keeps_the_strokes_other_extras_and_warns() {
    let mut ink: std::collections::BTreeMap<String, InkExtras> = std::collections::BTreeMap::new();
    // One short list plus 52 full ones reach the 1,048,576-sample limit exactly.
    ink.insert("fits".into(), InkExtras { pressure: Some(vec![1; 8_576]), ..Default::default() });
    for i in 0..52 {
        ink.insert(format!("full-{i}"), InkExtras { pressure: Some(vec![1; gridcraft_model::MAX_INK_PRESSURE]), ..Default::default() });
    }
    let key = "{11111111-2222-3333-4444-555555555555}";
    ink.insert(
        key.into(),
        InkExtras { texture: Some("ab".repeat(16)), scale: Some(2.5), tool: Some("brushPen".into()), order: Some(4), pressure: Some(vec![3; 4]) },
    );
    let data = InkSheetData { textures: Vec::new(), ink, traces: Default::default() };
    let parsed = parse(&build(INK_SHEET_NAME, &data)).expect("reads");
    assert_eq!(parsed.data.ink.len(), 54, "every stroke keeps a record");
    assert_eq!(
        parsed.data.ink.get("fits").and_then(|e| e.pressure.as_ref()).map(Vec::len),
        Some(8_576),
        "the list that reaches the limit is kept whole"
    );
    let kept = parsed.data.ink.get(key).expect("the overflowing stroke keeps its other data");
    assert!(kept.pressure.is_none(), "the over-limit pressure list is dropped");
    assert_eq!(kept.texture.as_deref(), Some("abababababababababababababababab"));
    assert_eq!(kept.scale, Some(2.5));
    assert_eq!(kept.tool.as_deref(), Some("brushPen"));
    assert_eq!(kept.order, Some(4));
    assert!(
        parsed.warnings.iter().any(|w| w.contains("pressure") && w.contains(key)),
        "the reader reports the partial recovery: {:?}",
        parsed.warnings
    );
}

/// A damaged pressure payload also leaves the stroke's other metadata readable.
#[test]
fn malformed_pressure_keeps_the_strokes_other_extras() {
    let mut sheet = build(INK_SHEET_NAME, &sample());
    let key = "{33333333-2222-3333-4444-555555555555}";
    let row = (2..100).find(|r| sheet.cells.get(CellRef::new(*r, 0)).is_none()).expect("a free row");
    sheet.set_value(CellRef::new(row, 0), Value::text("ink"));
    sheet.set_value(CellRef::new(row, 1), Value::text(key));
    sheet.set_value(CellRef::new(row, 2), Value::text(r#"{"texture":"abababababababababababababababab","scale":2.5}"#));
    sheet.set_value(CellRef::new(row, 3), Value::text("!!!!"));
    let parsed = parse(&sheet).expect("reads");
    let extras = parsed.data.ink.get(key).expect("kept");
    assert!(extras.pressure.is_none());
    assert_eq!(extras.texture.as_deref(), Some("abababababababababababababababab"));
    assert_eq!(extras.scale, Some(2.5));
    assert!(parsed.warnings.iter().any(|w| w.contains("pressure")), "{:?}", parsed.warnings);
}

/// A save whose partial pressure lists exceed what the reader restores is refused instead of
/// writing a file that would silently lose samples on reopen.
#[test]
fn a_pressure_total_past_the_reader_limit_refuses_the_save() {
    let mut wb = Workbook::new();
    let points = "0,0;".repeat(19_788);
    let mut shapes = Vec::new();
    for i in 0..53u32 {
        let mut shape = ink_shape(i + 1, &format!("{{00000000-0000-4000-8000-{i:012x}}}"));
        shape.text = points.clone();
        shape.ink.as_mut().expect("ink").pressure = vec![100; 19_787];
        shapes.push(shape);
    }
    Arc::make_mut(&mut wb.sheets[0]).shapes = shapes;
    // 53 × 19,787 = 1,048,711 samples: one stroke's list is past the 1,048,576-sample limit.
    let err = write_xlsx(&wb).expect_err("a save past the reader's pressure limit is refused");
    assert!(matches!(err, crate::IoError::TooLarge(_)), "{err}");
    assert!(err.to_string().contains("1048576"), "{err}");
}

/// A partial pressure list travels in the hidden sheet: the InkML trace carries one value per
/// point, so without this a shorter device recording would be dropped on reopen.
#[test]
fn a_partial_pressure_list_survives_a_save_and_reopen() {
    let key = "{11111111-2222-3333-4444-555555555555}";
    let mut wb = with_shape(ink_shape(1, key));
    {
        let shape = &mut Arc::make_mut(&mut wb.sheets[0]).shapes[0];
        let ink = shape.ink.as_mut().expect("ink");
        ink.pressure = vec![2000, 9000];
    }
    let bytes = write_xlsx(&wb).expect("writes");
    assert!(sheet_names(&bytes).iter().any(|n| n.starts_with(INK_SHEET_NAME)), "the hidden sheet holds the partial list");
    let (back, _) = read_xlsx(&bytes).expect("reads");
    let ink = back.sheets[0].shapes[0].ink.as_ref().expect("the stroke keeps its brush");
    assert_eq!(ink.pressure, vec![2000, 9000]);
}

/// The hidden sheet's name gains a suffix rather than colliding with a person's sheet.
#[test]
fn unique_name_steps_around_a_sheet_of_the_same_name() {
    let mut wb = Workbook::new();
    assert_eq!(unique_name(&wb), INK_SHEET_NAME);
    wb.sheets.push(Arc::new(Sheet::new(INK_SHEET_NAME)));
    assert_eq!(unique_name(&wb), "GridCraft Ink 2");
    wb.sheets.push(Arc::new(Sheet::new("GridCraft Ink 2")));
    assert_eq!(unique_name(&wb), "GridCraft Ink 3");
}

// ---------------------------------------------------------------- end to end through xlsx

/// An ink shape anchored at A1 that carries `key`.
fn ink_shape(id: u32, key: &str) -> Shape {
    Shape {
        id,
        kind: ShapeKind::Ink,
        anchor: Anchor { cell: CellRef::new(0, 0), dx: 0.0, dy: 0.0, width: 120.0, height: 60.0, mode: AnchorMode::Absolute },
        fill: Color::Auto,
        line: Color::rgb(0x1F, 0x5F, 0xC9),
        text: "0,0;60,30;120,0".into(),
        format: Default::default(),
        math: Default::default(),
        rotation: 0.0,
        ink: Some(InkStyle { key: Some(key.into()), texture: None, texture_scale: 1.0, ..InkStyle::default() }),
    }
}

/// A one-sheet workbook holding `shape`.
fn with_shape(shape: Shape) -> Workbook {
    let mut wb = Workbook::new();
    Arc::make_mut(&mut wb.sheets[0]).shapes.push(shape);
    wb
}

/// The sheet names a written workbook declares.
fn sheet_names(bytes: &[u8]) -> Vec<String> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).expect("a zip");
    let mut xml = String::new();
    std::io::Read::read_to_string(&mut z.by_name("xl/workbook.xml").expect("workbook.xml"), &mut xml).expect("reads");
    xml.split("<sheet name=\"").skip(1).filter_map(|s| s.split('"').next()).map(str::to_string).collect()
}

/// One entry of a written package.
fn zip_part(bytes: &[u8], name: &str) -> Vec<u8> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).expect("a zip");
    let mut file = z.by_name(name).expect("the part exists");
    let mut data = Vec::new();
    std::io::Read::read_to_end(&mut file, &mut data).expect("reads");
    data
}

/// Rewrites a drawing the way an older GridCraft (the merge-base, which has no native ink
/// support) saves it: the `mc:AlternateContent` ink choice is dropped and its PNG fallback
/// picture becomes the anchor's ordinary picture. The picture's `descr` (alt text) survives, as
/// does the hidden ink sheet.
fn legacy_drawing_xml(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(start) = rest.find("<mc:AlternateContent") {
        out.push_str(&rest[..start]);
        let body_start = start + "<mc:AlternateContent".len();
        let close = rest[body_start..].find("</mc:AlternateContent>").expect("a closed alternative") + body_start;
        let inner = &rest[body_start..close];
        let fb_open = inner.find("<mc:Fallback>").expect("a fallback") + "<mc:Fallback>".len();
        let fb_close = inner[fb_open..].find("</mc:Fallback>").expect("a closed fallback") + fb_open;
        out.push_str(&inner[fb_open..fb_close]);
        rest = &rest[close + "</mc:AlternateContent>".len()..];
    }
    out.push_str(rest);
    out
}

/// Replaces the first `<open>…<close>` block in `xml` with `with`.
fn replace_drawing_block(xml: &str, open: &str, close: &str, with: &str) -> String {
    let start = xml.find(open).expect("the block opens");
    let end = xml[start..].find(close).expect("the block closes") + start + close.len();
    format!("{}{}{}", &xml[..start], with, &xml[end..])
}

/// Rewrites a written package the way an older GridCraft saves it: the drawing's ink alternative
/// becomes its fallback picture, with the hidden ink sheet and the picture's `descr` kept. When
/// `moved_to` is given, the picture's anchor is moved to that (row, col) first, as an older
/// GridCraft user moving the fallback picture would.
fn legacy_picture_save_moved(bytes: &[u8], moved_to: Option<(u32, u32)>) -> Vec<u8> {
    legacy_picture_save_with(bytes, moved_to, None)
}

/// Rewrites a written package the way an older GridCraft saves it, shrinking the fallback
/// picture's box to `(col_off, row_off)` EMU at the anchor's cell.
fn legacy_picture_save_resized(bytes: &[u8], col_off: i64, row_off: i64) -> Vec<u8> {
    legacy_picture_save_with(bytes, None, Some((col_off, row_off)))
}

fn legacy_picture_save_with(bytes: &[u8], moved_to: Option<(u32, u32)>, resized_to: Option<(i64, i64)>) -> Vec<u8> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).expect("a zip");
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default();
    for i in 0..z.len() {
        let mut file = z.by_index(i).expect("entry");
        let name = file.name().expect("entry name").to_string();
        let mut data = Vec::new();
        std::io::Read::read_to_end(&mut file, &mut data).expect("reads");
        if name == "xl/drawings/drawing1.xml" {
            let xml = String::from_utf8(data).expect("drawing XML is UTF-8");
            let mut xml = legacy_drawing_xml(&xml);
            if let Some((row, col)) = moved_to {
                let from = format!(
                    "<xdr:from><xdr:col>{col}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{row}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from>"
                );
                let to = format!(
                    "<xdr:to><xdr:col>{}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to>",
                    col + 2,
                    row + 2
                );
                xml = replace_drawing_block(&xml, "<xdr:from>", "</xdr:from>", &from);
                xml = replace_drawing_block(&xml, "<xdr:to>", "</xdr:to>", &to);
            }
            if let Some((col_off, row_off)) = resized_to {
                let to = format!(
                    "<xdr:to><xdr:col>0</xdr:col><xdr:colOff>{col_off}</xdr:colOff><xdr:row>0</xdr:row><xdr:rowOff>{row_off}</xdr:rowOff></xdr:to>"
                );
                xml = replace_drawing_block(&xml, "<xdr:to>", "</xdr:to>", &to);
            }
            data = xml.into_bytes();
        }
        out.start_file(name, opts).expect("writes");
        std::io::Write::write_all(&mut out, &data).expect("writes");
    }
    out.finish().expect("finishes").into_inner()
}

/// Rewrites a written package the way an older GridCraft saves it, leaving the picture where it
/// is anchored.
fn legacy_picture_save(bytes: &[u8]) -> Vec<u8> {
    legacy_picture_save_moved(bytes, None)
}

/// Sets the writer preflight's reader limits for one test and resets them on drop.
struct OutputLimits;
impl OutputLimits {
    fn set(sheets: usize, cells: u64) -> Self {
        crate::write::OUTPUT_LIMITS_FOR_TEST.with(|c| c.set(Some((sheets, cells))));
        OutputLimits
    }
}
impl Drop for OutputLimits {
    fn drop(&mut self) {
        crate::write::OUTPUT_LIMITS_FOR_TEST.with(|c| c.set(None));
    }
}

/// Sets the writer preflight's ink record limits for one test and resets them on drop.
struct InkRecordLimits;
impl InkRecordLimits {
    fn set(ink: usize, traces: usize) -> Self {
        crate::write::INK_LIMITS_FOR_TEST.with(|c| c.set(Some((ink, traces))));
        InkRecordLimits
    }
}
impl Drop for InkRecordLimits {
    fn drop(&mut self) {
        crate::write::INK_LIMITS_FOR_TEST.with(|c| c.set(None));
    }
}

/// Sets the writer preflight's shared-string limits for one test and resets them on drop.
struct SharedStringLimits;
impl SharedStringLimits {
    fn set(strings: usize, bytes: u64) -> Self {
        crate::write::SHARED_STRING_LIMITS_FOR_TEST.with(|c| c.set(Some((strings, bytes))));
        SharedStringLimits
    }
}
impl Drop for SharedStringLimits {
    fn drop(&mut self) {
        crate::write::SHARED_STRING_LIMITS_FOR_TEST.with(|c| c.set(None));
    }
}

/// Sets the writer preflight's zip entry limit for one test and resets it on drop.
struct PackageEntryLimit;
impl PackageEntryLimit {
    fn set(entries: usize) -> Self {
        crate::write::PACKAGE_ENTRY_LIMIT_FOR_TEST.with(|c| c.set(Some(entries)));
        PackageEntryLimit
    }
}
impl Drop for PackageEntryLimit {
    fn drop(&mut self) {
        crate::write::PACKAGE_ENTRY_LIMIT_FOR_TEST.with(|c| c.set(None));
    }
}

/// Sets the drawing preflight's reader node limit for one test and resets it on drop.
struct DrawingNodeLimit;
impl DrawingNodeLimit {
    fn set(limit: usize) -> Self {
        crate::drawing::DRAWING_NODE_LIMIT_FOR_TEST.with(|c| c.set(Some(limit)));
        DrawingNodeLimit
    }
}
impl Drop for DrawingNodeLimit {
    fn drop(&mut self) {
        crate::drawing::DRAWING_NODE_LIMIT_FOR_TEST.with(|c| c.set(None));
    }
}

/// A workbook holding a chart sheet the passthrough keeps on save.
fn with_preserved_chart_sheet(mut wb: Workbook) -> Workbook {
    wb.preserved = Some(Arc::new(gridcraft_model::Preserved {
        rels: vec![gridcraft_model::PreservedRel {
            id: "rId9".into(),
            rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chartsheet".into(),
            target: "xl/chartsheets/sheet1.xml".into(),
            external: false,
        }],
        parts: vec![gridcraft_model::PreservedPart {
            name: "xl/chartsheets/sheet1.xml".into(),
            content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.chartsheet+xml".into(),
            data: Arc::from("<chartsheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"/>".as_bytes()),
            ..Default::default()
        }],
        sheets: vec![gridcraft_model::PreservedSheet {
            name: "Chart1".into(),
            visibility: Visibility::Visible,
            rel_id: "rId9".into(),
            before: 0,
            sheet_id: 9,
        }],
        ..Default::default()
    }));
    wb
}

/// A workbook holding a chart sheet whose chart refers to the sheet name the hidden ink sheet is
/// given, so it is only kept once the ink sheet is appended to the workbook being saved.
fn with_preserved_chart_sheet_referencing(mut wb: Workbook, sheet: &str) -> Workbook {
    let part = format!(
        "<chartsheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetViews><sheetView workbookViewId=\"0\"/></sheetViews><f>'{sheet}'!$A$1</f></chartsheet>"
    );
    wb.preserved = Some(Arc::new(gridcraft_model::Preserved {
        rels: vec![gridcraft_model::PreservedRel {
            id: "rId9".into(),
            rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chartsheet".into(),
            target: "xl/chartsheets/sheet1.xml".into(),
            external: false,
        }],
        parts: vec![gridcraft_model::PreservedPart {
            name: "xl/chartsheets/sheet1.xml".into(),
            content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.chartsheet+xml".into(),
            data: Arc::from(part.as_bytes()),
            ..Default::default()
        }],
        sheets: vec![gridcraft_model::PreservedSheet {
            name: "Chart1".into(),
            visibility: Visibility::Visible,
            rel_id: "rId9".into(),
            before: 0,
            sheet_id: 9,
        }],
        ..Default::default()
    }));
    wb
}

/// A workbook with no ink strokes and no textures gains no hidden sheet when saved.
#[test]
fn a_workbook_without_ink_or_textures_gains_no_ink_sheet() {
    let wb = Workbook::new();
    let bytes = write_xlsx(&wb).expect("writes");
    assert!(!sheet_names(&bytes).iter().any(|n| n.starts_with(INK_SHEET_NAME)));
    let (back, _) = read_xlsx(&bytes).expect("reads");
    assert_eq!(back.sheets.len(), 1);
    assert!(back.ink_textures.is_empty());
}

/// A plain Pencil stroke is `inkEffects=pencil` in InkML, so it needs no extras row; only a
/// Pencil carrying an effect (which replaces that marker) writes one. Every ink stroke still
/// writes a trace so an older GridCraft save cannot turn it into a plain picture.
#[test]
fn a_plain_pencil_keeps_its_trace_but_writes_no_extra_row() {
    for (effect, needs_extras) in [(None, false), (Some(gridcraft_model::InkEffect::Rainbow), true)] {
        let key = "{11111111-2222-3333-4444-555555555555}";
        let mut shape = ink_shape(1, key);
        let ink = shape.ink.as_mut().expect("ink");
        ink.tool = InkTool::Pencil;
        ink.effect = effect;
        let wb = with_shape(shape);
        let data = crate::ink_sheet::from_workbook(&wb).expect("the trace keeps the sheet");
        assert_eq!(data.ink.is_empty(), !needs_extras, "effect={effect:?}");
        assert!(data.traces.contains_key(key), "the trace is written for every ink stroke");
        let bytes = write_xlsx(&wb).expect("writes");
        assert!(sheet_names(&bytes).iter().any(|n| n.starts_with(INK_SHEET_NAME)));
        let (back, _) = read_xlsx(&bytes).expect("reads");
        assert_eq!(back.sheets.len(), 1);
    }
}

/// An older GridCraft build saves the PNG fallback as an ordinary picture; the picture's `descr`
/// marker and the hidden sheet's trace bring the editable stroke, its full brush and its
/// pressure back on reopen.
#[test]
fn an_older_gridcraft_save_recovers_the_editable_stroke() {
    let key = "{11111111-2222-3333-4444-555555555555}";
    let texture = texture("a.png", 4, 4, 4);
    let id = texture.id.clone();
    let mut wb = with_shape(ink_shape(1, key));
    wb.ink_textures.push(texture);
    {
        let shape = &mut Arc::make_mut(&mut wb.sheets[0]).shapes[0];
        shape.text = "0,0;30,10;60,5;120,0".into();
        shape.rotation = 15.0;
        let ink = shape.ink.as_mut().expect("ink");
        ink.tool = InkTool::FountainPen;
        ink.width_cm = 0.12;
        ink.height_cm = 0.24;
        ink.effect = Some(gridcraft_model::InkEffect::Rainbow);
        ink.anchor = [0.25, 0.5];
        ink.scale = 1.5;
        ink.order = 7;
        ink.texture = Some(id.clone());
        ink.texture_scale = 3.5;
        ink.pressure = vec![1000, 2000, 3000, 4000];
    }
    let original = wb.sheets[0].shapes[0].clone();
    let bytes = write_xlsx(&wb).expect("writes");
    let drawing = String::from_utf8(zip_part(&bytes, "xl/drawings/drawing1.xml")).expect("UTF-8");
    assert!(drawing.contains(&format!("descr=\"{}\"", fallback_descr(key))), "the fallback picture names the stroke");
    let data = crate::ink_sheet::from_workbook(&wb).expect("trace data");
    assert!(parse(&build(INK_SHEET_NAME, &data)).expect("parses").data.traces.get(key).is_some_and(|t: &InkTrace| t.text == original.text));

    let legacy = legacy_picture_save(&bytes);
    let (back, report) = read_xlsx(&legacy).expect("reads");
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert_eq!(back.sheets.len(), 1, "the hidden ink sheet is consumed");
    assert!(back.sheets[0].images.is_empty(), "the fallback picture is not left as an image");
    assert_eq!(back.sheets[0].shapes.len(), 1, "the stroke is rebuilt from its trace");
    let got = &back.sheets[0].shapes[0];
    assert_eq!(got.kind, ShapeKind::Ink);
    assert_eq!(got.text, original.text);
    assert_eq!(got.anchor, original.anchor);
    assert_eq!(got.line, original.line);
    assert_eq!(got.fill, original.fill);
    assert_eq!(got.rotation, original.rotation);
    assert_eq!(got.ink, original.ink, "the full brush, texture, pressure and key come back");
    assert_eq!(back.ink_textures.len(), 1);
    assert_eq!(back.ink_textures[0].id, id);
}

/// If an older GridCraft build moved the fallback picture, reopening recovers the stroke at the
/// picture's new position rather than at the stale trace anchor, and removes the picture.
#[test]
fn an_older_gridcraft_save_that_moved_the_picture_recovers_the_stroke_there() {
    let key = "{22222222-2222-3333-4444-555555555555}";
    let wb = with_shape(ink_shape(1, key));
    let original = wb.sheets[0].shapes[0].clone();
    let bytes = write_xlsx(&wb).expect("writes");
    let moved = legacy_picture_save_moved(&bytes, Some((4, 3)));
    let (back, report) = read_xlsx(&moved).expect("reads");
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert!(back.sheets[0].images.is_empty(), "the moved picture is replaced, not kept beside the stroke");
    assert_eq!(back.sheets[0].shapes.len(), 1);
    let got = &back.sheets[0].shapes[0];
    assert_eq!(got.kind, ShapeKind::Ink);
    assert_eq!(got.anchor.cell, CellRef::new(4, 3), "the stroke follows the picture to D5");
    assert_eq!(got.anchor.dx, 0.0);
    assert_eq!(got.anchor.dy, 0.0);
    assert_eq!(got.text, original.text);
    assert_eq!(got.ink, original.ink);
}

/// Resizing the fallback picture does not shrink the recovered stroke's bounds: the trace points
/// do not scale with the box, so the next save keeps the whole trace on its full-size fallback.
#[test]
fn an_older_gridcraft_save_that_resized_the_picture_keeps_the_trace_bounds() {
    let key = "{33333333-2222-3333-4444-555555555555}";
    let wb = with_shape(ink_shape(1, key));
    let original = wb.sheets[0].shapes[0].clone();
    let bytes = write_xlsx(&wb).expect("writes");
    // The picture's box shrinks to 60 × 30 px (571500 × 285750 EMU) at the same A1 anchor.
    let resized = legacy_picture_save_resized(&bytes, 571_500, 285_750);
    let (back, _) = read_xlsx(&resized).expect("reads");
    assert!(back.sheets[0].images.is_empty(), "the resized picture is replaced by the editable stroke");
    let got = &back.sheets[0].shapes[0];
    assert_eq!(got.anchor, original.anchor, "the trace's full 120 × 60 bounds are kept, not the shrunken picture's");
    assert_eq!(got.text, original.text);
    let second = write_xlsx(&back).expect("writes");
    let png = zip_part(&second, "xl/media/image1.png");
    let decoder = png::Decoder::new(std::io::Cursor::new(png));
    let mut reader = decoder.read_info().expect("a PNG");
    let mut buf = vec![0; reader.output_buffer_size().expect("output buffer size")];
    let info = reader.next_frame(&mut buf).expect("frame");
    assert_eq!((info.width, info.height), (121, 61), "the regenerated fallback canvas pads the trace bounds by the brush radius");
    let painted_at_right = (0..info.height).any(|y| (100..info.width).any(|x| buf[((y * info.width + x) * 4 + 3) as usize] > 0));
    assert!(painted_at_right, "the whole trace stays in the fallback, not clipped to the resized picture");
}

/// A preserved chart sheet the passthrough keeps spends one of the reader's `<sheet>` slots, so
/// the save preflight counts it before adding the ink sheet.
#[test]
fn a_preserved_chart_sheet_counts_toward_the_ink_sheet_limit() {
    let wb = with_preserved_chart_sheet(with_shape(ink_shape(1, "{11111111-2222-3333-4444-555555555555}")));
    assert_eq!(crate::passthrough::kept_chart_sheet_count(&wb), 1, "the chart sheet is written back");
    {
        let _limits = OutputLimits::set(2, u64::MAX);
        let err = write_xlsx(&wb).expect_err("model sheet + chart sheet + ink sheet is 3, past the limit of 2");
        assert!(matches!(err, crate::IoError::TooLarge(_)), "{err}");
        assert!(err.to_string().contains("sheets"), "{err}");
    }
    {
        let _limits = OutputLimits::set(2, u64::MAX);
        let plain = with_shape(ink_shape(1, "{11111111-2222-3333-4444-555555555555}"));
        write_xlsx(&plain).expect("two sheets fit the limit");
    }
}

/// A preserved chart sheet whose missing source is named `GridCraft Ink` must not be revived by
/// the hidden ink sheet taking that name: the metadata sheet picks a fresh numbered name instead.
#[test]
fn the_ink_sheet_does_not_revive_a_deleted_chart_source() {
    let wb = with_preserved_chart_sheet_referencing(with_shape(ink_shape(1, "{11111111-2222-3333-4444-555555555555}")), INK_SHEET_NAME);
    assert_eq!(crate::passthrough::kept_chart_sheet_count(&wb), 0, "the chart sheet's source is missing before the save");
    {
        let _limits = OutputLimits::set(2, u64::MAX);
        let bytes = write_xlsx(&wb).expect("the model and renamed ink sheet fit the limit");
        let names = sheet_names(&bytes);
        assert_eq!(names.len(), 2, "the preserved chart sheet stays dropped: {names:?}");
        assert!(names.iter().any(|n| n == "GridCraft Ink 2"), "the ink sheet avoids the referenced name: {names:?}");
        let (back, _) = read_xlsx(&bytes).expect("reads");
        assert_eq!(back.sheets.len(), 1, "the hidden ink sheet is consumed on read");
    }
}

/// Fallback pictures naming one trace are charged against a workbook-wide clone budget before
/// their text is copied; a picture past the budget stays a picture with a warning.
#[test]
fn recovered_fallback_picture_text_is_charged_to_a_workbook_wide_budget() {
    let key = "{11111111-2222-3333-4444-555555555555}";
    let image = |id| Image {
        id,
        anchor: Anchor { cell: CellRef::new(0, 0), dx: 0.0, dy: 0.0, width: 120.0, height: 60.0, mode: AnchorMode::Absolute },
        data: Arc::new(Vec::new()),
        mime: "image/png".into(),
        alt: fallback_descr(key),
    };
    let mut wb = Workbook::new();
    {
        let sheet = Arc::make_mut(&mut wb.sheets[0]);
        sheet.images.push(image(1));
        sheet.images.push(image(2));
    }
    let text = "0,0;30,10;".repeat(100);
    let trace = InkTrace {
        anchor: Anchor { cell: CellRef::new(0, 0), dx: 0.0, dy: 0.0, width: 120.0, height: 60.0, mode: AnchorMode::Absolute },
        fill: Color::Auto,
        line: Color::rgb(0x1F, 0x5F, 0xC9),
        rotation: 0.0,
        text: text.clone(),
        style: InkStyle { key: Some(key.into()), ..Default::default() },
        fallback_pads: None,
    };
    let data = InkSheetData { textures: Vec::new(), ink: Default::default(), traces: [(key.to_string(), trace)].into() };
    // One recovered copy costs the 1000-byte text plus the key; two copies pass 1100 bytes.
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(Some(1100)));
    let outcome = crate::ink_sheet::apply_to_workbook(&mut wb, data).expect("applies within the deferred budget");
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(None));
    assert_eq!(outcome.warnings.len(), 1, "the skipped picture is reported once: {:?}", outcome.warnings);
    assert!(outcome.warnings[0].contains("recovery budget"), "{:?}", outcome.warnings);
    assert_eq!(outcome.refused_pictures, 1);
    assert_eq!(wb.sheets[0].shapes.len(), 1, "the first copy fits the budget");
    assert_eq!(wb.sheets[0].shapes[0].text, text);
    assert_eq!(wb.sheets[0].images.len(), 1, "the picture past the budget is kept as a picture");
    assert_eq!(wb.sheets[0].images[0].id, 2);
}

#[test]
fn a_padded_fallback_resized_to_trace_dimensions_keeps_stored_padding() {
    let key = "{11111111-2222-3333-4444-555555555555}";
    let anchor = Anchor { cell: CellRef::new(0, 0), dx: 10.0, dy: 10.0, width: 120.0, height: 60.0, mode: AnchorMode::Absolute };
    let trace = InkTrace {
        anchor,
        fill: Color::Auto,
        line: Color::rgb(0x1F, 0x5F, 0xC9),
        rotation: 0.0,
        text: "0,0;10,10".into(),
        style: InkStyle { key: Some(key.into()), ..Default::default() },
        fallback_pads: Some([2.0, 2.0, 2.0, 2.0]),
    };
    let data = InkSheetData { textures: Vec::new(), ink: Default::default(), traces: [(key.to_string(), trace)].into() };
    let mut wb = Workbook::new();
    Arc::make_mut(&mut wb.sheets[0]).images.push(Image {
        id: 1,
        anchor: Anchor { cell: CellRef::new(0, 0), dx: 8.0, dy: 8.0, width: 120.0, height: 60.0, mode: AnchorMode::Absolute },
        data: Arc::new(png_payload(4, 1, 1)),
        mime: "image/png".into(),
        alt: fallback_descr(key),
    });
    crate::ink_sheet::apply_to_workbook(&mut wb, data).expect("recovers");
    let got = wb.sheets[0].shapes[0].ink.as_ref().and_then(|i| i.key.clone());
    assert_eq!(got.as_deref(), Some(key));
    let anchor = wb.sheets[0].shapes[0].anchor;
    assert_eq!(anchor.cell, CellRef::new(0, 0));
    assert!((anchor.dx - 10.0).abs() < 0.001, "stored left padding restores the original dx: {}", anchor.dx);
    assert!((anchor.dy - 10.0).abs() < 0.001, "stored top padding restores the original dy: {}", anchor.dy);
}

#[test]
fn recovery_uses_stored_pad_even_when_a_preceding_column_is_hidden() {
    let key = "{11111111-2222-3333-4444-555555555555}";
    let trace = InkTrace {
        anchor: Anchor { cell: CellRef::new(1, 1), dx: 0.0, dy: 0.0, width: 120.0, height: 60.0, mode: AnchorMode::Absolute },
        fill: Color::Auto,
        line: Color::rgb(0x1F, 0x5F, 0xC9),
        rotation: 0.0,
        text: "0,0;10,10".into(),
        style: InkStyle { key: Some(key.into()), ..Default::default() },
        fallback_pads: Some([10.0, 0.0, 2.0, 2.0]),
    };
    let data = InkSheetData { textures: Vec::new(), ink: Default::default(), traces: [(key.to_string(), trace)].into() };
    let mut wb = Workbook::new();
    {
        let sheet = Arc::make_mut(&mut wb.sheets[0]);
        sheet.cols.insert(0, gridcraft_model::LineInfo { hidden: true, ..Default::default() });
        sheet.images.push(Image {
            id: 1,
            anchor: Anchor { cell: CellRef::new(0, 0), dx: 0.0, dy: 0.0, width: 120.0, height: 60.0, mode: AnchorMode::Absolute },
            data: Arc::new(png_payload(4, 1, 1)),
            mime: "image/png".into(),
            alt: fallback_descr(key),
        });
    }
    crate::ink_sheet::apply_to_workbook(&mut wb, data).expect("recovers");
    let anchor = wb.sheets[0].shapes[0].anchor;
    let x = wb.sheets[0].col_left(anchor.cell.col) + f64::from(anchor.dx);
    assert!((x - 10.0).abs() < 0.001, "stored left padding is preserved after hiding column A: {x}");
}

/// A deferred trace is bound to its original picture: deleting the owner and inserting a new
/// picture with the same description must not make the old trace replace the new picture.
#[test]
fn a_deferred_record_does_not_attach_to_a_new_picture_after_owner_removal() {
    let key = "{11111111-2222-3333-4444-555555555555}";
    let anchor = Anchor { cell: CellRef::new(0, 0), dx: 0.0, dy: 0.0, width: 120.0, height: 60.0, mode: AnchorMode::Absolute };
    let image = |id, filler| Image { id, anchor, data: Arc::new(png_payload(filler, 1, 1)), mime: "image/png".into(), alt: fallback_descr(key) };
    let trace = InkTrace {
        anchor,
        fill: Color::Auto,
        line: Color::rgb(0x1F, 0x5F, 0xC9),
        rotation: 0.0,
        text: "0,0;10,10".into(),
        style: InkStyle { key: Some(key.into()), ..Default::default() },
        fallback_pads: None,
    };
    let data = InkSheetData { textures: Vec::new(), ink: Default::default(), traces: [(key.to_string(), trace.clone())].into() };
    let mut wb = Workbook::new();
    let sheet_name = wb.sheets[0].name.clone();
    Arc::make_mut(&mut wb.sheets[0]).images.push(image(1, 4));
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(Some(0)));
    crate::ink_sheet::apply_to_workbook(&mut wb, data.clone()).expect("deferred");
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(None));
    // Delete the owner and introduce a replacement with the same sheet name/id/alt/mime but new bytes.
    wb.sheets.clear();
    let mut replacement = Sheet::new(&sheet_name);
    replacement.images.push(image(1, 7));
    wb.sheets.push(Arc::new(replacement));
    let bytes = write_xlsx(&wb).expect("writes");
    let (back, _) = read_xlsx(&bytes).expect("reads");
    assert_eq!(back.sheets.len(), 1);
    assert!(back.sheets[0].shapes.is_empty(), "the retired trace does not replace the new picture");
    assert_eq!(back.sheets[0].images.len(), 1, "the replacement picture stays a picture");
}

#[test]
fn a_renamed_owner_sheet_keeps_its_deferred_record() {
    let key = "{11111111-2222-3333-4444-555555555555}";
    let anchor = Anchor { cell: CellRef::new(0, 0), dx: 0.0, dy: 0.0, width: 120.0, height: 60.0, mode: AnchorMode::Absolute };
    let image = Image { id: 1, anchor, data: Arc::new(png_payload(4, 1, 1)), mime: "image/png".into(), alt: fallback_descr(key) };
    let trace = InkTrace {
        anchor,
        fill: Color::Auto,
        line: Color::rgb(0x1F, 0x5F, 0xC9),
        rotation: 0.0,
        text: "0,0;10,10".into(),
        style: InkStyle { key: Some(key.into()), ..Default::default() },
        fallback_pads: None,
    };
    let data = InkSheetData { textures: Vec::new(), ink: Default::default(), traces: [(key.to_string(), trace)].into() };
    let mut wb = Workbook::new();
    Arc::make_mut(&mut wb.sheets[0]).images.push(image);
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(Some(0)));
    crate::ink_sheet::apply_to_workbook(&mut wb, data).expect("deferred");
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(None));
    let old_name = wb.sheets[0].name.clone();
    Arc::make_mut(&mut wb.sheets[0]).name = "Renamed".into();
    crate::ink_sheet::rename_pending_owner_sheet(&mut wb, &old_name, "Renamed").expect("renames pending owner");
    let json = serde_json::to_string(&wb).expect("serialises");
    let wb: Workbook = serde_json::from_str(&json).expect("reloads");
    let bytes = write_xlsx(&wb).expect("writes");
    let (back, _) = read_xlsx(&bytes).expect("reads");
    assert_eq!(back.sheets[0].shapes.len(), 1, "the deferred trace still recovers after a sheet rename");
    assert!(back.sheets[0].images.is_empty());
}

#[test]
fn a_copied_sheet_registers_its_deferred_owner() {
    let key = "{11111111-2222-3333-4444-555555555555}";
    let anchor = Anchor { cell: CellRef::new(0, 0), dx: 0.0, dy: 0.0, width: 120.0, height: 60.0, mode: AnchorMode::Absolute };
    let image = |id| Image { id, anchor, data: Arc::new(png_payload(4, 1, 1)), mime: "image/png".into(), alt: fallback_descr(key) };
    let trace = InkTrace {
        anchor,
        fill: Color::Auto,
        line: Color::rgb(0x1F, 0x5F, 0xC9),
        rotation: 0.0,
        text: "0,0;10,10".into(),
        style: InkStyle { key: Some(key.into()), ..Default::default() },
        fallback_pads: None,
    };
    let data = InkSheetData { textures: Vec::new(), ink: Default::default(), traces: [(key.to_string(), trace)].into() };
    let mut wb = Workbook::new();
    Arc::make_mut(&mut wb.sheets[0]).images.push(image(1));
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(Some(0)));
    crate::ink_sheet::apply_to_workbook(&mut wb, data).expect("deferred");
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(None));
    let mut copy = (*wb.sheets[0]).clone();
    copy.uid = gridcraft_model::SheetUid::fresh();
    copy.name = "Copy".into();
    copy.images[0].id = 2;
    crate::ink_sheet::register_copied_pending_owners(&mut wb, &copy, "Sheet1").expect("registers copied owner");
    wb.sheets.push(Arc::new(copy));
    wb.sheets.remove(0);
    let bytes = write_xlsx(&wb).expect("writes");
    let (back, _) = read_xlsx(&bytes).expect("reads");
    assert_eq!(back.sheets.len(), 1);
    assert_eq!(back.sheets[0].shapes.len(), 1, "the copied picture keeps the deferred recovery record");
    assert!(back.sheets[0].images.is_empty());
}

#[test]
fn retired_copy_owners_are_pruned_before_registering_another_copy() {
    let key = "{11111111-2222-3333-4444-555555555555}";
    let anchor = Anchor { cell: CellRef::new(0, 0), dx: 0.0, dy: 0.0, width: 120.0, height: 60.0, mode: AnchorMode::Absolute };
    let image = |id| Image { id, anchor, data: Arc::new(png_payload(4, 1, 1)), mime: "image/png".into(), alt: fallback_descr(key) };
    let trace = InkTrace {
        anchor,
        fill: Color::Auto,
        line: Color::rgb(0x1F, 0x5F, 0xC9),
        rotation: 0.0,
        text: "0,0;10,10".into(),
        style: InkStyle { key: Some(key.into()), ..Default::default() },
        fallback_pads: None,
    };
    let data = InkSheetData { textures: Vec::new(), ink: Default::default(), traces: [(key.to_string(), trace)].into() };
    let mut wb = Workbook::new();
    Arc::make_mut(&mut wb.sheets[0]).images.push(image(1));
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(Some(0)));
    crate::ink_sheet::apply_to_workbook(&mut wb, data).expect("deferred");
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(None));
    let source = wb.sheets[0].name.clone();
    let mut first = (*wb.sheets[0]).clone();
    first.uid = gridcraft_model::SheetUid::fresh();
    first.name = "Copy 1".into();
    first.images[0].id = 2;
    crate::ink_sheet::register_copied_pending_owners(&mut wb, &first, &source).expect("first copy");
    // The first copy is deleted without ever being saved; registering another copy must prune it.
    let mut second = (*wb.sheets[0]).clone();
    second.uid = gridcraft_model::SheetUid::fresh();
    second.name = "Copy 2".into();
    second.images[0].id = 3;
    crate::ink_sheet::register_copied_pending_owners(&mut wb, &second, &source).expect("second copy");
    let pending: serde_json::Value = serde_json::from_str(wb.ink_pending.as_deref().expect("pending")).expect("JSON");
    let owners = pending["owners"][key].as_array().expect("owners");
    assert_eq!(owners.len(), 2, "only the original and surviving copy owners remain: {owners:?}");
    assert!(owners.iter().any(|owner| owner["id"] == 1));
    assert!(owners.iter().any(|owner| owner["id"] == 3));
    assert!(!owners.iter().any(|owner| owner["id"] == 2), "the retired copy owner was pruned");
}

#[test]
fn a_deferred_record_survives_while_one_owner_picture_remains() {
    let key = "{11111111-2222-3333-4444-555555555555}";
    let anchor = Anchor { cell: CellRef::new(0, 0), dx: 0.0, dy: 0.0, width: 120.0, height: 60.0, mode: AnchorMode::Absolute };
    let image = |id| Image { id, anchor, data: Arc::new(png_payload(4, 1, 1)), mime: "image/png".into(), alt: fallback_descr(key) };
    let trace = InkTrace {
        anchor,
        fill: Color::Auto,
        line: Color::rgb(0x1F, 0x5F, 0xC9),
        rotation: 0.0,
        text: "0,0;10,10".into(),
        style: InkStyle { key: Some(key.into()), ..Default::default() },
        fallback_pads: None,
    };
    let data = InkSheetData { textures: Vec::new(), ink: Default::default(), traces: [(key.to_string(), trace)].into() };
    let mut wb = Workbook::new();
    {
        let sheet = Arc::make_mut(&mut wb.sheets[0]);
        sheet.images.push(image(1));
        sheet.images.push(image(2));
    }
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(Some(0)));
    crate::ink_sheet::apply_to_workbook(&mut wb, data).expect("deferred");
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(None));
    Arc::make_mut(&mut wb.sheets[0]).images.remove(0);
    let bytes = write_xlsx(&wb).expect("writes");
    let (back, _) = read_xlsx(&bytes).expect("reads");
    assert_eq!(back.sheets[0].shapes.len(), 1, "the remaining owner picture keeps the shared deferred record");
    assert!(back.sheets[0].images.is_empty());
}

/// Repeated pictures naming one key share one deferred record instead of cloning it per picture.
#[test]
fn repeated_refused_pictures_share_one_deferred_record() {
    let key = "{11111111-2222-3333-4444-555555555555}";
    let anchor = Anchor { cell: CellRef::new(0, 0), dx: 0.0, dy: 0.0, width: 120.0, height: 60.0, mode: AnchorMode::Absolute };
    let image = |id| Image { id, anchor, data: Arc::new(Vec::new()), mime: "image/png".into(), alt: fallback_descr(key) };
    let trace = InkTrace {
        anchor,
        fill: Color::Auto,
        line: Color::rgb(0x1F, 0x5F, 0xC9),
        rotation: 0.0,
        text: "0,0;10,10".into(),
        style: InkStyle { key: Some(key.into()), ..Default::default() },
        fallback_pads: None,
    };
    let data = InkSheetData { textures: Vec::new(), ink: Default::default(), traces: [(key.to_string(), trace)].into() };
    let mut wb = Workbook::new();
    {
        let sheet = Arc::make_mut(&mut wb.sheets[0]);
        sheet.images.push(image(1));
        sheet.images.push(image(2));
    }
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(Some(0)));
    let outcome = crate::ink_sheet::apply_to_workbook(&mut wb, data).expect("applies");
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(None));
    assert_eq!(outcome.refused_pictures, 2);
    assert_eq!(wb.sheets[0].images.len(), 2);
    assert!(wb.sheets[0].images.iter().all(|img| img.alt == fallback_descr(key)), "both pictures keep the shared deferred key");
    let pending: serde_json::Value = serde_json::from_str(wb.ink_pending.as_deref().expect("deferred records")).expect("JSON");
    assert_eq!(pending["traces"].as_object().map_or(0, |o| o.len()), 1, "one shared deferred trace");
}

/// A picture refused by the recovery budget with a distinct trace keeps its records through the
/// next save: the consumed ink sheet is retained while the picture is deferred, and a later open
/// with the normal budget recovers the editable stroke from it.
#[test]
fn a_budget_refused_picture_keeps_its_trace_through_a_save_and_reopen() {
    let keys = ["{11111111-2222-3333-4444-555555555555}", "{22222222-2222-3333-4444-555555555555}"];
    let mut wb = Workbook::new();
    {
        let sheet = Arc::make_mut(&mut wb.sheets[0]);
        sheet.shapes.push(ink_shape(1, keys[0]));
        sheet.shapes.push(ink_shape(2, keys[1]));
    }
    let original = wb.sheets[0].shapes.clone();
    let bytes = write_xlsx(&wb).expect("writes");
    let legacy = legacy_picture_save(&bytes);
    // Each trace costs its point text plus its key, so the first picture fits 80 bytes and the
    // second is refused.
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(Some(80)));
    let (back, report) = read_xlsx(&legacy).expect("reads");
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(None));
    assert_eq!(back.sheets[0].shapes.len(), 1, "only the first picture fits the budget");
    assert_eq!(back.sheets[0].images.len(), 1, "the second picture is kept as a picture");
    assert_eq!(back.sheets.len(), 1, "the consumed ink sheet is dropped, not retained as a source copy");
    assert!(back.ink_pending.is_some(), "the refused picture's trace is deferred on the workbook");
    assert!(report.warnings.iter().any(|w| w.contains("recovery budget")), "{:?}", report.warnings);

    let saved = write_xlsx(&back).expect("saves the deferred record in the one ink sheet");
    assert_eq!(sheet_names(&saved).len(), 2, "model sheet and one hidden ink sheet");
    let (again, report) = read_xlsx(&saved).expect("reopens");
    assert_eq!(again.sheets.len(), 1, "both hidden ink sheets are consumed on reopen");
    assert!(again.sheets[0].images.is_empty(), "the refused picture recovers on the next open");
    assert_eq!(again.sheets[0].shapes.len(), 2);
    assert_eq!(again.sheets[0].shapes[1].text, original[1].text);
    assert_eq!(again.sheets[0].shapes[1].ink, original[1].ink);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

/// Deferred records carry only refused traces: current textures stay authoritative, a removed or
/// replaced texture is not restored, and clearing a recovered stroke's brush survives the save.
#[test]
fn deferred_recovery_does_not_restore_removed_textures_or_cleared_brush() {
    let keys = ["{11111111-2222-3333-4444-555555555555}", "{22222222-2222-3333-4444-555555555555}"];
    let original_texture = texture("a.png", 10, 4, 4);
    let replacement = texture("b.png", 20, 4, 4);
    let mut shape1 = ink_shape(1, keys[0]);
    {
        let ink = shape1.ink.as_mut().expect("ink");
        ink.texture = Some(original_texture.id.clone());
        ink.texture_scale = 2.5;
    }
    let shape2 = ink_shape(2, keys[1]);
    let mut wb = Workbook::new();
    {
        let sheet = Arc::make_mut(&mut wb.sheets[0]);
        sheet.shapes.push(shape1);
        sheet.shapes.push(shape2);
    }
    wb.ink_textures.push(original_texture.clone());
    let original2 = wb.sheets[0].shapes[1].clone();
    let bytes = write_xlsx(&wb).expect("writes");
    let legacy = legacy_picture_save(&bytes);
    // The textured first trace costs 117 bytes (text, key, texture id in style and extras); the
    // second costs 53; 150 recovers the first and refuses the second.
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(Some(150)));
    let (mut back, _) = read_xlsx(&legacy).expect("reads");
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(None));
    assert_eq!(back.sheets.len(), 1);
    assert_eq!(back.sheets[0].shapes.len(), 1);
    assert_eq!(back.sheets[0].images.len(), 1);
    assert!(back.ink_pending.is_some());
    // Clear the recovered stroke's texture and replace the store's texture.
    Arc::make_mut(&mut back.sheets[0]).shapes[0].ink.as_mut().expect("ink").texture = None;
    back.ink_textures.clear();
    back.ink_textures.push(replacement.clone());
    let saved = write_xlsx(&back).expect("saves");
    assert_eq!(sheet_names(&saved).len(), 2, "model sheet and one hidden ink sheet");
    let (again, report) = read_xlsx(&saved).expect("reopens");
    assert_eq!(again.sheets.len(), 1);
    assert!(again.sheets[0].images.is_empty(), "the deferred picture recovers");
    assert_eq!(again.sheets[0].shapes.len(), 2);
    assert_eq!(again.sheets[0].shapes[0].ink.as_ref().and_then(|i| i.texture.as_deref()), None, "cleared texture stays cleared");
    assert_eq!(again.ink_textures, vec![replacement], "the removed texture is not restored and the replacement stays");
    assert_eq!(again.sheets[0].shapes[1].text, original2.text);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

/// Repeated save/open cycles with a refusal still write one ink sheet, not a new full copy each
/// time, and recover one more picture per open until every deferred picture is restored.
#[test]
fn repeated_refused_recovery_cycles_keep_one_ink_sheet() {
    let keys = ["{11111111-2222-3333-4444-555555555555}", "{22222222-2222-3333-4444-555555555555}", "{33333333-2222-3333-4444-555555555555}"];
    let mut wb = Workbook::new();
    {
        let sheet = Arc::make_mut(&mut wb.sheets[0]);
        for (i, key) in keys.iter().enumerate() {
            sheet.shapes.push(ink_shape(i as u32 + 1, key));
        }
    }
    let bytes = write_xlsx(&wb).expect("writes");
    let mut package = legacy_picture_save(&bytes);
    for expected_shapes in 1..=3 {
        crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(Some(80)));
        let (back, _) = read_xlsx(&package).expect("reads");
        crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(None));
        assert_eq!(back.sheets.len(), 1, "no source ink sheet is retained");
        assert_eq!(back.sheets[0].shapes.len(), expected_shapes, "one more picture recovers each open");
        assert_eq!(back.sheets[0].images.len(), 3 - expected_shapes);
        let saved = write_xlsx(&back).expect("saves");
        assert_eq!(sheet_names(&saved).len(), 2, "one model sheet and one ink sheet, never a growing copy");
        package = saved;
    }
    let (final_wb, report) = read_xlsx(&package).expect("reopens");
    assert_eq!(final_wb.sheets[0].shapes.len(), 3);
    assert!(final_wb.sheets[0].images.is_empty());
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

/// Deferred records past their own budget refuse the open instead of being silently dropped.
#[test]
fn deferred_records_past_the_budget_refuse_the_open() {
    let keys = ["{11111111-2222-3333-4444-555555555555}", "{22222222-2222-3333-4444-555555555555}"];
    let mut wb = Workbook::new();
    {
        let sheet = Arc::make_mut(&mut wb.sheets[0]);
        sheet.shapes.push(ink_shape(1, keys[0]));
        sheet.shapes.push(ink_shape(2, keys[1]));
    }
    let bytes = write_xlsx(&wb).expect("writes");
    let legacy = legacy_picture_save(&bytes);
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(Some(80)));
    crate::ink_sheet::DEFERRED_BUDGET_FOR_TEST.with(|c| c.set(Some(100)));
    let err = read_xlsx(&legacy).expect_err("a deferred record past the budget refuses the open");
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(None));
    crate::ink_sheet::DEFERRED_BUDGET_FOR_TEST.with(|c| c.set(None));
    assert!(matches!(err, crate::IoError::TooLarge(_)), "{err}");
    assert!(err.to_string().contains("deferred"), "{err}");
}

/// Two fallback pictures sharing one key still defer the key when the second is refused, so
/// deleting the recovered shape does not lose the trace the remaining picture needs; the
/// deferred field also survives a Workbook JSON round trip.
#[test]
fn a_refused_duplicate_key_picture_keeps_its_deferred_record() {
    let key = "{11111111-2222-3333-4444-555555555555}";
    let mut wb = Workbook::new();
    {
        let sheet = Arc::make_mut(&mut wb.sheets[0]);
        sheet.shapes.push(ink_shape(1, key));
        sheet.shapes.push(ink_shape(2, key));
    }
    let original = wb.sheets[0].shapes[0].clone();
    let bytes = write_xlsx(&wb).expect("writes");
    let legacy = legacy_picture_save(&bytes);
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(Some(80)));
    let (back, _) = read_xlsx(&legacy).expect("reads");
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(None));
    assert_eq!(back.sheets[0].shapes.len(), 1);
    assert_eq!(back.sheets[0].images.len(), 1);
    assert!(back.ink_pending.is_some(), "the refused duplicate-key picture defers its trace");
    let json = serde_json::to_string(&back).expect("serialises to JSON");
    let mut back: Workbook = serde_json::from_str(&json).expect("reads the JSON back");
    assert!(back.ink_pending.is_some(), "the deferred records survive the JSON round trip");
    Arc::make_mut(&mut back.sheets[0]).shapes.clear();
    let saved = write_xlsx(&back).expect("saves");
    let (again, report) = read_xlsx(&saved).expect("reopens");
    assert_eq!(again.sheets[0].shapes.len(), 1);
    assert_eq!(again.sheets[0].shapes[0].text, original.text);
    assert!(again.sheets[0].images.is_empty());
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

/// Promoting fallback pictures reserves one writer trace row per promotion: at a one-trace
/// writer limit a duplicate-key picture stays a picture, its trace is deferred, and the save
/// still fits the limit instead of failing on trace count.
#[test]
fn picture_promotion_reserves_writer_trace_rows() {
    let key = "{11111111-2222-3333-4444-555555555555}";
    let mut wb = Workbook::new();
    {
        let sheet = Arc::make_mut(&mut wb.sheets[0]);
        sheet.shapes.push(ink_shape(1, key));
        sheet.shapes.push(ink_shape(2, key));
    }
    let bytes = write_xlsx(&wb).expect("writes");
    let legacy = legacy_picture_save(&bytes);
    {
        let _limits = InkRecordLimits::set(usize::MAX, 1);
        assert!(
            matches!(read_xlsx(&legacy), Err(crate::IoError::TooLarge(_))),
            "distinct keys need two trace rows, so a one-row read refuses instead of dropping one"
        );
    }
    let (again, _) = read_xlsx(&legacy).expect("reopens at the default trace-row limit");
    assert_eq!(again.sheets[0].shapes.len(), 2);
    assert_ne!(
        again.sheets[0].shapes[0].ink.as_ref().and_then(|i| i.key.as_deref()),
        again.sheets[0].shapes[1].ink.as_ref().and_then(|i| i.key.as_deref()),
        "a duplicate-key shape gets a fresh key before writing"
    );
}

/// With distinct keys and no trace row left for a deferred record, the open is refused instead of
/// producing a workbook whose save would exceed the reader's trace-row limit.
#[test]
fn promotion_and_deferred_trace_past_the_limit_refuses_the_open() {
    let keys = ["{11111111-2222-3333-4444-555555555555}", "{22222222-2222-3333-4444-555555555555}"];
    let mut wb = Workbook::new();
    {
        let sheet = Arc::make_mut(&mut wb.sheets[0]);
        sheet.shapes.push(ink_shape(1, keys[0]));
        sheet.shapes.push(ink_shape(2, keys[1]));
    }
    let bytes = write_xlsx(&wb).expect("writes");
    let legacy = legacy_picture_save(&bytes);
    {
        let _limits = InkRecordLimits::set(usize::MAX, 1);
        let err = read_xlsx(&legacy).expect_err("a second distinct trace row cannot be reserved");
        assert!(matches!(err, crate::IoError::TooLarge(_)), "{err}");
        assert!(err.to_string().contains("trace rows"), "{err}");
    }
}

/// Promoted and deferred pressure lists share the reader's total sample budget; a list past it
/// is dropped with one warning while the trace and other extras stay.
#[test]
fn promoted_and_deferred_pressure_stays_within_the_sample_total() {
    let anchor = Anchor { cell: CellRef::new(0, 0), dx: 0.0, dy: 0.0, width: 120.0, height: 60.0, mode: AnchorMode::Absolute };
    let key = "{11111111-2222-3333-4444-555555555555}";
    let image = |id, key: &str| Image { id, anchor, data: Arc::new(Vec::new()), mime: "image/png".into(), alt: fallback_descr(key) };
    let trace = |key: &str| InkTrace {
        anchor,
        fill: Color::Auto,
        line: Color::rgb(0x1F, 0x5F, 0xC9),
        rotation: 0.0,
        text: "0,0;1,0;2,0;3,0;4,0;5,0;6,0;7,0;8,0;9,0".into(),
        style: InkStyle { key: Some(key.into()), pressure: vec![7; 6], ..Default::default() },
        fallback_pads: None,
    };
    let extras = || InkExtras { texture: None, scale: None, tool: None, order: None, pressure: Some(vec![100; 6]) };

    let mut wb = Workbook::new();
    {
        let sheet = Arc::make_mut(&mut wb.sheets[0]);
        sheet.images.push(image(1, key));
        sheet.images.push(image(2, key));
    }
    let data = InkSheetData { textures: Vec::new(), ink: [(key.to_string(), extras())].into(), traces: [(key.to_string(), trace(key))].into() };
    crate::ink_sheet::PRESSURE_LIMIT_FOR_TEST.with(|c| c.set(Some(10)));
    let outcome = crate::ink_sheet::apply_to_workbook(&mut wb, data).expect("applies");
    crate::ink_sheet::PRESSURE_LIMIT_FOR_TEST.with(|c| c.set(None));
    assert_eq!(wb.sheets[0].shapes.len(), 2);
    assert_eq!(wb.sheets[0].shapes[0].ink.as_ref().map(|i| i.pressure.len()), Some(6));
    assert_eq!(wb.sheets[0].shapes[1].ink.as_ref().map(|i| i.pressure.len()), Some(0), "the second promotion drops pressure past the total");
    assert!(outcome.warnings.iter().any(|w| w.contains("pressure")), "{:?}", outcome.warnings);

    let keys = [key, "{22222222-2222-3333-4444-555555555555}"];
    let mut wb = Workbook::new();
    {
        let sheet = Arc::make_mut(&mut wb.sheets[0]);
        for (i, k) in keys.iter().enumerate() {
            sheet.images.push(image(i as u32 + 1, k));
        }
    }
    let mut ink = std::collections::BTreeMap::new();
    let mut traces = std::collections::BTreeMap::new();
    for k in keys {
        ink.insert(k.to_string(), extras());
        traces.insert(k.to_string(), trace(k));
    }
    let data = InkSheetData { textures: Vec::new(), ink, traces };
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(Some(0)));
    crate::ink_sheet::PRESSURE_LIMIT_FOR_TEST.with(|c| c.set(Some(10)));
    let outcome = crate::ink_sheet::apply_to_workbook(&mut wb, data).expect("defers within the pressure limit");
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(None));
    crate::ink_sheet::PRESSURE_LIMIT_FOR_TEST.with(|c| c.set(None));
    assert!(outcome.warnings.iter().any(|w| w.contains("pressure")), "{:?}", outcome.warnings);
    let pending: serde_json::Value = serde_json::from_str(wb.ink_pending.as_deref().expect("deferred records")).expect("JSON");
    assert_eq!(pending.get("pressure").and_then(|p| p.as_object()).map_or(0, |m| m.len()), 1, "only one deferred list fits");
    assert_eq!(pending.get("traces").and_then(|t| t.as_object()).map_or(0, |m| m.len()), 2, "both traces stay");
    assert_eq!(
        pending["traces"][keys[1]]["style"]["pressure"].as_array().map_or(0, |a| a.len()),
        0,
        "the refused key's deferred trace pressure copy is cleared too"
    );

    // An existing stroke receives its pressure extras before the total is charged, so a promoted
    // picture cannot push the combined pressure past the limit.
    let existing_key = "{33333333-2222-3333-4444-555555555555}";
    let mut wb = Workbook::new();
    {
        let sheet = Arc::make_mut(&mut wb.sheets[0]);
        let mut existing = ink_shape(1, existing_key);
        existing.text = "0,0;1,0;2,0;3,0;4,0;5,0;6,0;7,0;8,0;9,0".into();
        sheet.shapes.push(existing);
        sheet.images.push(image(2, key));
    }
    let data = InkSheetData {
        textures: Vec::new(),
        ink: [(existing_key.to_string(), extras()), (key.to_string(), extras())].into(),
        traces: [(key.to_string(), trace(key))].into(),
    };
    crate::ink_sheet::PRESSURE_LIMIT_FOR_TEST.with(|c| c.set(Some(10)));
    let outcome = crate::ink_sheet::apply_to_workbook(&mut wb, data).expect("applies");
    crate::ink_sheet::PRESSURE_LIMIT_FOR_TEST.with(|c| c.set(None));
    assert_eq!(wb.sheets[0].shapes.len(), 2);
    assert_eq!(wb.sheets[0].shapes[0].ink.as_ref().map(|i| i.pressure.len()), Some(6), "existing stroke keeps its list");
    assert_eq!(wb.sheets[0].shapes[1].ink.as_ref().map(|i| i.pressure.len()), Some(0), "promoted stroke drops the list past the total");
    assert!(outcome.warnings.iter().any(|w| w.contains("pressure")), "{:?}", outcome.warnings);
}

/// A trace whose point text is not `x,y;x,y` stays out of the parsed data, so its fallback picture
/// remains a usable picture instead of being replaced by an undrawable stroke.
#[test]
fn a_malformed_trace_point_text_is_dropped() {
    let key = "{11111111-2222-3333-4444-555555555555}";
    let anchor = Anchor { cell: CellRef::new(0, 0), dx: 0.0, dy: 0.0, width: 120.0, height: 60.0, mode: AnchorMode::Absolute };
    let make = |text: &str| InkTrace {
        anchor,
        fill: Color::Auto,
        line: Color::rgb(0x1F, 0x5F, 0xC9),
        rotation: 0.0,
        text: text.into(),
        style: InkStyle { key: Some(key.into()), ..Default::default() },
        fallback_pads: None,
    };
    let data = InkSheetData { textures: Vec::new(), ink: Default::default(), traces: [(key.to_string(), make("broken"))].into() };
    let parsed = parse(&build(INK_SHEET_NAME, &data)).expect("the sheet parses");
    assert!(parsed.data.traces.is_empty(), "malformed trace text is dropped");
    let data = InkSheetData { textures: Vec::new(), ink: Default::default(), traces: [(key.to_string(), make("0,0;10,10"))].into() };
    let parsed = parse(&build(INK_SHEET_NAME, &data)).expect("the sheet parses");
    assert_eq!(parsed.data.traces.get(key).map(|t| t.text.as_str()), Some("0,0;10,10"));
}

/// The deferred budget is checked against the serialized JSON length, not only the raw estimate:
/// control characters escape to six bytes each, pushing the stored payload over the limit.
#[test]
fn deferred_records_measure_the_serialized_size_against_the_budget() {
    let key = "{11111111-2222-3333-4444-555555555555}";
    let mut wb = Workbook::new();
    {
        let sheet = Arc::make_mut(&mut wb.sheets[0]);
        sheet.images.push(Image {
            id: 1,
            anchor: Anchor { cell: CellRef::new(0, 0), dx: 0.0, dy: 0.0, width: 120.0, height: 60.0, mode: AnchorMode::Absolute },
            data: Arc::new(Vec::new()),
            mime: "image/png".into(),
            alt: fallback_descr(key),
        });
    }
    let trace = InkTrace {
        anchor: Anchor { cell: CellRef::new(0, 0), dx: 0.0, dy: 0.0, width: 120.0, height: 60.0, mode: AnchorMode::Absolute },
        fill: Color::Auto,
        line: Color::rgb(0x1F, 0x5F, 0xC9),
        rotation: 0.0,
        text: "\u{1}".repeat(1000),
        style: InkStyle { key: Some(key.into()), ..Default::default() },
        fallback_pads: None,
    };
    let data = InkSheetData { textures: Vec::new(), ink: Default::default(), traces: [(key.to_string(), trace)].into() };
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(Some(0)));
    crate::ink_sheet::DEFERRED_BUDGET_FOR_TEST.with(|c| c.set(Some(2000)));
    let err = crate::ink_sheet::apply_to_workbook(&mut wb, data).expect_err("serialized escapes exceed the budget");
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(None));
    crate::ink_sheet::DEFERRED_BUDGET_FOR_TEST.with(|c| c.set(None));
    assert!(matches!(err, crate::IoError::TooLarge(_)), "{err}");
    assert!(err.to_string().contains("deferred"), "{err}");
}

/// The generated hidden sheet's cells spend the workbook-wide cell budget the reader enforces
/// before it recognizes the ink extension.
#[test]
fn the_ink_sheet_cells_count_toward_the_workbook_cell_limit() {
    let mut wb = with_shape(ink_shape(1, "{11111111-2222-3333-4444-555555555555}"));
    Arc::make_mut(&mut wb.sheets[0]).set_value(CellRef::new(0, 0), Value::text("note"));
    let model_cells = crate::sheet_write::emitted_cell_count(&wb.sheets[0]);
    let data = crate::ink_sheet::from_workbook(&wb).expect("an ink stroke writes the hidden sheet");
    let hidden_cells = crate::sheet_write::emitted_cell_count(&build(INK_SHEET_NAME, &data));
    assert!(model_cells > 0 && hidden_cells > 0);
    let total = model_cells + hidden_cells;
    {
        let _limits = OutputLimits::set(usize::MAX, total - 1);
        let err = write_xlsx(&wb).expect_err("the hidden sheet's cells push the package past the reader's limit");
        assert!(matches!(err, crate::IoError::TooLarge(_)), "{err}");
        assert!(err.to_string().contains("cells"), "{err}");
    }
    {
        let _limits = OutputLimits::set(usize::MAX, total);
        let bytes = write_xlsx(&wb).expect("at the limit the save is written");
        let (back, _) = read_xlsx(&bytes).expect("the reader accepts the file it was measured against");
        assert_eq!(back.sheets.len(), 1);
    }
}

/// The hidden sheet writes one metadata row and one trace row per stroke, and the reader restores
/// at most MAX_INK_ENTRIES of each; a save past either limit is refused before writing.
#[test]
fn ink_metadata_and_trace_rows_are_refused_past_the_reader_limit() {
    let mut wb = Workbook::new();
    for (id, key) in [(1, "{11111111-2222-3333-4444-555555555555}"), (2, "{22222222-2222-3333-4444-555555555555}")] {
        let mut shape = ink_shape(id, key);
        // Fountain Pen needs its subtype in the metadata row, so each stroke writes both rows.
        shape.ink.as_mut().expect("ink").tool = InkTool::FountainPen;
        Arc::make_mut(&mut wb.sheets[0]).shapes.push(shape);
    }
    let data = crate::ink_sheet::from_workbook(&wb).expect("the strokes write the hidden sheet");
    assert_eq!((data.ink.len(), data.traces.len()), (2, 2));
    {
        let _limits = InkRecordLimits::set(1, 2);
        let err = write_xlsx(&wb).expect_err("two metadata rows are past the limit of one");
        assert!(matches!(err, crate::IoError::TooLarge(_)), "{err}");
        assert!(err.to_string().contains("stroke metadata records"), "{err}");
    }
    {
        let _limits = InkRecordLimits::set(2, 1);
        let err = write_xlsx(&wb).expect_err("two trace rows are past the limit of one");
        assert!(matches!(err, crate::IoError::TooLarge(_)), "{err}");
        assert!(err.to_string().contains("stroke traces"), "{err}");
    }
    {
        let _limits = InkRecordLimits::set(2, 2);
        let bytes = write_xlsx(&wb).expect("at the limit the save is written");
        let (back, _) = read_xlsx(&bytes).expect("the reader accepts the file it was measured against");
        assert_eq!(back.sheets[0].shapes.len(), 2);
    }
}

/// The reader caps the shared-string table at MAX_STRINGS entries and 512 MiB decompressed, before
/// it can skip any ink extension; a save past either limit is refused instead of emitting a copy
/// the reader rejects.
#[test]
fn shared_string_count_and_part_bytes_are_refused_past_the_reader_limit() {
    let mut wb = Workbook::new();
    {
        let sheet = Arc::make_mut(&mut wb.sheets[0]);
        for (col, text) in ["alpha", "beta", "gamma"].into_iter().enumerate() {
            sheet.set_value(CellRef::new(0, col as u32), Value::text(text));
        }
    }
    let bytes = write_xlsx(&wb).expect("writes");
    let part_len = zip_part(&bytes, "xl/sharedStrings.xml").len() as u64;
    {
        let _limits = SharedStringLimits::set(2, u64::MAX);
        let err = write_xlsx(&wb).expect_err("three unique strings are past the limit of two");
        assert!(matches!(err, crate::IoError::TooLarge(_)), "{err}");
        assert!(err.to_string().contains("shared strings"), "{err}");
    }
    {
        let _limits = SharedStringLimits::set(3, part_len - 1);
        let err = write_xlsx(&wb).expect_err("one byte past the part limit is refused");
        assert!(matches!(err, crate::IoError::TooLarge(_)), "{err}");
        assert!(err.to_string().contains("shared-strings part"), "{err}");
    }
    {
        let _limits = SharedStringLimits::set(3, part_len);
        let bytes = write_xlsx(&wb).expect("at the limit the save is written");
        let (back, _) = read_xlsx(&bytes).expect("the reader accepts the file it was measured against");
        assert_eq!(back.sheets[0].cell(CellRef::new(0, 2)).and_then(|c| c.value.to_text().ok()).as_deref(), Some("gamma"));
    }
}

/// Native ink adds an InkML part and a PNG fallback part, so the save checks the final zip entry
/// count against the reader's limit before handing the bytes back.
#[test]
fn a_save_with_more_zip_entries_than_the_reader_accepts_is_refused() {
    let wb = with_shape(ink_shape(1, "{11111111-2222-3333-4444-555555555555}"));
    let bytes = write_xlsx(&wb).expect("writes");
    let entries = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("a zip").len();
    assert!(entries > 1);
    {
        let _limit = PackageEntryLimit::set(entries - 1);
        let err = write_xlsx(&wb).expect_err("one entry past the limit is refused");
        assert!(matches!(err, crate::IoError::TooLarge(_)), "{err}");
        assert!(err.to_string().contains("zip entries"), "{err}");
    }
    {
        let _limit = PackageEntryLimit::set(entries);
        write_xlsx(&wb).expect("at the limit the save is written");
    }
}

/// A drawing part whose serialized nodes pass the reader's limit is refused before writing, with
/// the count matching what `read_drawing` counts (elements plus text stretches).
#[test]
fn a_drawing_past_the_reader_node_limit_is_refused() {
    let wb = with_shape(ink_shape(1, "{11111111-2222-3333-4444-555555555555}"));
    let bytes = write_xlsx(&wb).expect("writes");
    let drawing = zip_part(&bytes, "xl/drawings/drawing1.xml");
    let parsed = crate::xml::parse(&drawing).expect("parses");
    fn nodes(el: &crate::xml::El) -> usize {
        // The local tree keeps each element's text together; drawing markup has no mixed content,
        // so an element with text contributes one text node in addition to the element itself.
        1 + usize::from(!el.text.is_empty()) + el.children.iter().map(nodes).sum::<usize>()
    }
    let count = nodes(&parsed);
    {
        let _limit = DrawingNodeLimit::set(count - 1);
        let err = write_xlsx(&wb).expect_err("one node past the reader's limit is refused");
        assert!(matches!(err, crate::IoError::TooLarge(_)), "{err}");
        assert!(err.to_string().contains("XML nodes"), "{err}");
    }
    {
        let _limit = DrawingNodeLimit::set(count);
        let bytes = write_xlsx(&wb).expect("at the limit the save is written");
        let (back, _) = read_xlsx(&bytes).expect("the reader accepts the drawing it was measured against");
        assert_eq!(back.sheets[0].shapes.len(), 1);
    }
}

/// Imported textures survive a save and reopen with their ids and scales.
#[test]
fn textures_survive_a_save_and_reopen() {
    let mut wb = with_shape(ink_shape(1, "{11111111-2222-3333-4444-555555555555}"));
    let texture = texture("stripes.png", 400, 10, 20);
    let payload = texture.data.clone();
    let id = texture.id.clone();
    wb.ink_textures.push(texture);
    let bytes = write_xlsx(&wb).expect("writes");
    let names = sheet_names(&bytes);
    assert!(names.iter().any(|n| n.starts_with(INK_SHEET_NAME)), "the hidden sheet is written");
    let (back, _) = read_xlsx(&bytes).expect("reads");
    assert_eq!(back.sheets.len(), 1, "the hidden sheet is not a model sheet");
    assert_eq!(back.ink_textures.len(), 1);
    assert_eq!(back.ink_textures[0].id, id);
    assert_eq!(back.ink_textures[0].name, "stripes.png");
    assert_eq!(back.ink_textures[0].data, payload);
}

/// A stroke keeps its texture id and brush subtype through a save and reopen.
#[test]
fn a_stroke_texture_and_subtype_survive_a_save_and_reopen() {
    let key = "{11111111-2222-3333-4444-555555555555}";
    let texture = texture("a.png", 4, 4, 4);
    let id = texture.id.clone();
    let mut wb = with_shape(ink_shape(1, key));
    wb.ink_textures.push(texture);
    {
        let shape = &mut Arc::make_mut(&mut wb.sheets[0]).shapes[0];
        let ink = shape.ink.as_mut().expect("ink");
        ink.texture = Some(id.clone());
        ink.texture_scale = 3.5;
        ink.tool = InkTool::FountainPen;
        ink.order = 7;
    }
    let bytes = write_xlsx(&wb).expect("writes");
    let (back, _) = read_xlsx(&bytes).expect("reads");
    let ink = back.sheets[0].shapes[0].ink.as_ref().expect("the stroke keeps its brush");
    assert_eq!(ink.key.as_deref(), Some(key));
    assert_eq!(ink.texture.as_deref(), Some(id.as_str()));
    assert_eq!(ink.texture_scale, 3.5);
    assert_eq!(ink.tool, InkTool::FountainPen, "the subtype Excel can't hold comes back");
    assert_eq!(ink.order, 7, "the draw order comes back for Ink Replay");
    assert_eq!(back.ink_textures.len(), 1);
}

/// Saving a workbook that was just read keeps the extension rather than dropping it.
#[test]
fn a_second_save_after_reading_keeps_the_extension() {
    let texture = texture("a.png", 3, 3, 3);
    let mut wb = with_shape(ink_shape(1, "{22222222-2222-3333-4444-555555555555}"));
    let id = texture.id.clone();
    wb.ink_textures.push(texture);
    Arc::make_mut(&mut wb.sheets[0]).shapes[0].ink.as_mut().expect("ink").texture = Some(id.clone());
    let first = write_xlsx(&wb).expect("writes");
    let (back, _) = read_xlsx(&first).expect("reads");
    assert_eq!(back.sheets[0].shapes[0].ink.as_ref().and_then(|i| i.texture.as_deref()), Some(id.as_str()));
    // A save of the reopened workbook writes the same channel again (nothing accumulated).
    let second = write_xlsx(&back).expect("writes");
    let (again, _) = read_xlsx(&second).expect("reads");
    assert_eq!(again.sheets.len(), 1);
    assert_eq!(again.ink_textures.len(), 1);
    assert_eq!(again.sheets[0].shapes[0].ink.as_ref().and_then(|i| i.texture.as_deref()), Some(id.as_str()));
}

/// An ordinary veryHidden sheet that merely uses our name and header cells is not consumed: the
/// full writer header must be present and every data row must be one of our row kinds.
#[test]
fn an_ordinary_very_hidden_sheet_matching_the_marker_is_kept() {
    let mut ordinary = Sheet::new(INK_SHEET_NAME);
    ordinary.visibility = Visibility::VeryHidden;
    ordinary.set_value(CellRef::new(0, 0), Value::text("GridCraft Ink"));
    ordinary.set_value(CellRef::new(0, 1), Value::number(1.0));
    ordinary.set_value(CellRef::new(2, 0), Value::text("not an ink row"));
    let mut wb = Workbook::new();
    wb.sheets.push(Arc::new(ordinary));
    let bytes = write_xlsx(&wb).expect("writes");
    let (back, report) = read_xlsx(&bytes).expect("reads");
    assert!(report.warnings.iter().any(|w| w.contains("unknown layout")), "the reader warns: {:?}", report.warnings);
    let kept = back.sheets.iter().find(|s| s.name == INK_SHEET_NAME).expect("ordinary sheet is kept, not consumed");
    assert_eq!(kept.visibility, Visibility::VeryHidden);
    assert_eq!(kept.cells.get(CellRef::new(2, 0)).and_then(|c| c.value.to_text().ok()).as_deref(), Some("not an ink row"));
}

/// A same-key picture refused after an earlier picture was promoted gets its own deferred key,
/// so the live stroke cannot suppress its record on the next save.
#[test]
fn a_refused_same_key_picture_is_rekeyed_after_a_promotion() {
    let key = "{11111111-2222-3333-4444-555555555555}";
    let anchor = Anchor { cell: CellRef::new(0, 0), dx: 0.0, dy: 0.0, width: 120.0, height: 60.0, mode: AnchorMode::Absolute };
    let image = |id| Image { id, anchor, data: Arc::new(Vec::new()), mime: "image/png".into(), alt: fallback_descr(key) };
    let trace = InkTrace {
        anchor,
        fill: Color::Auto,
        line: Color::rgb(0x1F, 0x5F, 0xC9),
        rotation: 0.0,
        text: "0,0;10,10".into(),
        style: InkStyle { key: Some(key.into()), ..Default::default() },
        fallback_pads: None,
    };
    let data = InkSheetData { textures: Vec::new(), ink: Default::default(), traces: [(key.to_string(), trace)].into() };
    let mut wb = Workbook::new();
    {
        let sheet = Arc::make_mut(&mut wb.sheets[0]);
        sheet.images.push(image(1));
        sheet.images.push(image(2));
    }
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(Some(50)));
    let outcome = crate::ink_sheet::apply_to_workbook(&mut wb, data).expect("applies");
    crate::ink_sheet::RECOVERY_BUDGET_FOR_TEST.with(|c| c.set(None));
    assert_eq!(outcome.refused_pictures, 1);
    assert_eq!(wb.sheets[0].shapes.len(), 1, "the first picture is promoted");
    assert_eq!(wb.sheets[0].images.len(), 1, "the second picture is refused");
    let fresh = crate::ink_sheet::fallback_key(&wb.sheets[0].images[0].alt).expect("the refused picture has a key");
    assert_ne!(fresh, key, "the refused picture is rekeyed against the promoted stroke");
    let pending: serde_json::Value = serde_json::from_str(wb.ink_pending.as_deref().expect("deferred records")).expect("JSON");
    assert!(pending["traces"].get(&fresh).is_some(), "its deferred trace uses its fresh key");
    assert!(pending["traces"].get(key).is_none(), "it does not share the promoted stroke's key");
}

/// A sheet from a newer version is kept as it is, so the next save cannot delete textures this version cannot read.
#[test]
fn an_unreadable_ink_sheet_is_kept_so_a_save_does_not_delete_it() {
    // A newer GridCraft writes a layout version this one does not read. Dropping the sheet on
    // open would make the next save delete every texture and per-stroke extra it holds, so the
    // sheet stays an ordinary (veryHidden) model sheet and round-trips until the version that
    // understands it opens the file again.
    let mut wb = with_shape(ink_shape(1, "{33333333-2222-3333-4444-555555555555}"));
    let mut newer = build(INK_SHEET_NAME, &sample());
    newer.set_value(CellRef::new(0, 1), Value::number(2.0));
    wb.sheets.push(Arc::new(newer));
    let bytes = write_xlsx(&wb).expect("writes");
    let (back, report) = read_xlsx(&bytes).expect("reads");
    assert!(report.warnings.iter().any(|w| w.contains("unknown layout")), "the reader warns: {:?}", report.warnings);
    let kept = back.sheets.iter().find(|s| s.name.starts_with(INK_SHEET_NAME)).expect("the unreadable sheet is kept");
    assert_eq!(kept.visibility, Visibility::VeryHidden);
    assert_eq!(kept.cells.get(CellRef::new(0, 1)).and_then(|c| c.value.as_f64()), Some(2.0), "its cells come through the ordinary sheet reader");
    assert!(back.ink_textures.is_empty(), "nothing is read out of a layout this version does not know");
    // The next save writes it back: the sheet (and its cells) survives a second open/save cycle.
    let second = write_xlsx(&back).expect("writes");
    let (again, _) = read_xlsx(&second).expect("reads");
    let kept = again.sheets.iter().find(|s| s.name.starts_with(INK_SHEET_NAME)).expect("still there after the second save");
    assert_eq!(kept.cells.get(CellRef::new(0, 1)).and_then(|c| c.value.as_f64()), Some(2.0));
}

/// A stroke with no key keeps its texture by the creation id the writer mints for it.
#[test]
fn a_stroke_without_a_key_keeps_its_texture_by_its_emitted_id() {
    // The drawing writer mints a deterministic creation id when the stroke's key is missing or
    // malformed; the hidden sheet must key its extras by that same id, or the texture is lost.
    let texture = texture("a.png", 3, 2, 2);
    let id = texture.id.clone();
    let mut wb = with_shape(ink_shape(1, "{11111111-2222-3333-4444-555555555555}"));
    wb.ink_textures.push(texture);
    {
        let shape = &mut Arc::make_mut(&mut wb.sheets[0]).shapes[0];
        let ink = shape.ink.as_mut().expect("ink");
        ink.key = None;
        ink.texture = Some(id.clone());
        ink.texture_scale = 2.5;
    }
    let bytes = write_xlsx(&wb).expect("writes");
    let (back, _) = read_xlsx(&bytes).expect("reads");
    let ink = back.sheets[0].shapes[0].ink.as_ref().expect("the stroke keeps its brush");
    assert_eq!(ink.key.as_deref(), Some("{00000001-0000-4000-8000-000000000001}"), "the writer mints the id from the shape id");
    assert_eq!(ink.texture.as_deref(), Some(id.as_str()), "the texture association uses that same id");
    assert_eq!(ink.texture_scale, 2.5);
}

/// A workbook can hold more than one readable ink sheet (a merge, a copied sheet). Every one is
/// removed from the model, so the later sheet's textures and stroke extras must be merged into the
/// first's instead of disappearing with the sheet on open.
#[test]
fn later_readable_ink_sheets_are_merged_not_dropped() {
    let first_key = "{11111111-2222-4333-8444-555555555555}";
    let second_key = "{22222222-2222-4333-8444-555555555555}";
    let first_texture = texture("a.png", 5, 2, 1);
    let second_texture = texture("b.png", 900, 4, 3);
    let (first_id, second_id) = (first_texture.id.clone(), second_texture.id.clone());
    let mut wb = with_shape(ink_shape(1, first_key));
    Arc::make_mut(&mut wb.sheets[0]).shapes.push(ink_shape(2, second_key));
    let first = InkSheetData {
        textures: vec![first_texture],
        ink: [(first_key.to_string(), InkExtras { texture: Some(first_id.clone()), scale: Some(0.5), tool: None, order: None, pressure: None })]
            .into(),
        traces: Default::default(),
    };
    let second = InkSheetData {
        textures: vec![second_texture],
        ink: [(second_key.to_string(), InkExtras { texture: None, scale: None, tool: Some("brushPen".into()), order: Some(4), pressure: None })]
            .into(),
        traces: Default::default(),
    };
    wb.sheets.push(Arc::new(build(INK_SHEET_NAME, &first)));
    wb.sheets.push(Arc::new(build("GridCraft Ink 2", &second)));
    let bytes = write_xlsx(&wb).expect("writes");
    let (back, _) = read_xlsx(&bytes).expect("reads");
    assert_eq!(back.sheets.len(), 1, "both readable ink sheets are consumed");
    let ids: Vec<&str> = back.ink_textures.iter().map(|t| t.id.as_str()).collect();
    assert!(ids.contains(&first_id.as_str()), "the first sheet's texture survives: {ids:?}");
    assert!(ids.contains(&second_id.as_str()), "the later sheet's texture survives: {ids:?}");
    let inks: Vec<&InkStyle> = back.sheets[0].shapes.iter().filter_map(|s| s.ink.as_ref()).collect();
    let first_ink = inks.iter().find(|i| i.key.as_deref() == Some(first_key)).expect("the first stroke");
    assert_eq!(first_ink.texture.as_deref(), Some(first_id.as_str()));
    assert_eq!(first_ink.texture_scale, 0.5);
    let second_ink = inks.iter().find(|i| i.key.as_deref() == Some(second_key)).expect("the second stroke");
    assert_eq!(second_ink.tool, InkTool::BrushPen, "the later sheet's subtype is applied");
    assert_eq!(second_ink.order, 4, "the later sheet's draw order is applied");
}

/// Two readable ink sheets whose textures together exceed the workbook's entry cap are refused
/// on open instead of consuming the later sheet with its extra texture dropped.
#[test]
fn later_ink_sheet_textures_past_the_entry_limit_refuse_the_open() {
    let first = InkSheetData {
        textures: (0..gridcraft_model::MAX_INK_TEXTURES).map(|i| texture(&format!("t{i}.png"), i + 1, 2, 1)).collect(),
        ink: Default::default(),
        traces: Default::default(),
    };
    let second = InkSheetData { textures: vec![texture("extra.png", 4096, 2, 1)], ink: Default::default(), traces: Default::default() };
    let mut wb = Workbook::new();
    wb.sheets.push(Arc::new(build(INK_SHEET_NAME, &first)));
    wb.sheets.push(Arc::new(build("GridCraft Ink 2", &second)));
    let bytes = write_xlsx(&wb).expect("writes");
    let err = read_xlsx(&bytes).expect_err("the second sheet's extra texture is refused");
    assert!(matches!(err, crate::IoError::TooLarge(_)), "{err}");
    assert!(err.to_string().contains("ink textures"), "{err}");
}

/// A `contentPart` placed directly under the anchor, outside `mc:AlternateContent`, is a native ink
/// stroke too (Excel never writes this shape, so it has no fallback picture). It used to reach the
/// ordinary object match, which has no `contentPart` arm, and vanish without a word.
#[test]
fn a_direct_content_part_anchor_is_read_as_ink() {
    let bytes = direct_content_part_package(true);
    let (wb, report) = read_xlsx(&bytes).expect("reads");
    let shapes = &wb.sheets[0].shapes;
    assert_eq!(shapes.len(), 1, "the direct contentPart becomes an ink shape: {:?}", report.warnings);
    let shape = &shapes[0];
    assert_eq!(shape.kind, ShapeKind::Ink);
    let ink = shape.ink.as_ref().expect("an ink stroke");
    assert_eq!(ink.key.as_deref(), Some("{01234567-89ab-4cde-8f01-23456789abcd}"));
    assert!(!shape.text.is_empty(), "the trace becomes editable points");
    assert!(!report.warnings.iter().any(|w| w.contains("ink part could not be read")), "{:?}", report.warnings);
}

/// A one-sheet package whose drawing puts the ink `contentPart` directly under the anchor.
fn direct_content_part_package(readable: bool) -> Vec<u8> {
    const NS_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
    const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
    const XDR14: &str = "http://schemas.microsoft.com/office/excel/2010/spreadsheetDrawing";
    let guid = "{01234567-89ab-4cde-8f01-23456789abcd}";
    let ct = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/xl/ink/ink1.xml" ContentType="application/inkml+xml"/></Types>"#;
    let root_rels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;
    let wb = r#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
    let wb_rels = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{NS_REL}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#
    );
    let sheet = format!(
        r#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="{NS_REL}"><sheetData/><drawing r:id="rId1"/></worksheet>"#
    );
    let sheet_rels = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{NS_REL}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#
    );
    let drawing_rels = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{NS_REL}/customXml" Target="../ink/ink1.xml"/></Relationships>"#
    );
    let drawing = format!(
        r#"<?xml version="1.0"?><xdr:wsDr xmlns:xdr="{XDR}" xmlns:a="{A}" xmlns:r="{NS_REL}"><xdr:twoCellAnchor editAs="oneCell"><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>2</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>2</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:contentPart xmlns:xdr14="{XDR14}" r:id="rId1"><xdr14:nvContentPartPr><xdr14:cNvPr id="3" name="Ink 3"><a:extLst><a:ext uri="{{FF2B5EF4-FFF2-40B4-BE49-F238E27FC236}}"><a16:creationId xmlns:a16="http://schemas.microsoft.com/office/drawing/2014/main" id="{guid}"/></a:ext></a:extLst></xdr14:cNvPr><xdr14:cNvContentPartPr/></xdr14:nvContentPartPr><xdr14:nvPr macro=""/><xdr14:xfrm><a:off x="0" y="0"/><a:ext cx="762000" cy="381000"/></xdr14:xfrm></xdr:contentPart><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>"#
    );
    let ink = r##"<?xml version="1.0" encoding="UTF-8"?><inkml:ink xmlns:inkml="http://www.w3.org/2003/InkML"><inkml:definitions><inkml:context xml:id="ctx0"><inkml:inkSource xml:id="inkSrc0"><inkml:traceFormat><inkml:channel name="X" type="integer" min="-2.14748E9" max="2.14748E9" units="cm"/><inkml:channel name="Y" type="integer" min="-2.14748E9" max="2.14748E9" units="cm"/></inkml:traceFormat><inkml:channelProperties><inkml:channelProperty channel="X" name="resolution" value="1000" units="1/cm"/><inkml:channelProperty channel="Y" name="resolution" value="1000" units="1/cm"/></inkml:channelProperties></inkml:inkSource></inkml:context><inkml:brush xml:id="br0"><inkml:brushProperty name="width" value="0.05" units="cm"/><inkml:brushProperty name="color" value="#1F5FC9"/></inkml:brush></inkml:definitions><inkml:trace contextRef="#ctx0" brushRef="#br0">!0 !0,!1000 !1000</inkml:trace></inkml:ink>"##;
    let ink = if readable { ink } else { "not InkML" };
    make_zip(&[
        ("[Content_Types].xml", ct.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", wb.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels.as_bytes()),
        ("xl/drawings/drawing1.xml", drawing.as_bytes()),
        ("xl/drawings/_rels/drawing1.xml.rels", drawing_rels.as_bytes()),
        ("xl/ink/ink1.xml", ink.as_bytes()),
    ])
}

/// A direct ink object with no fallback reports that it was skipped, not that a fallback it
/// never had was used.
#[test]
fn an_unreadable_direct_ink_object_reports_no_fallback() {
    let bytes = direct_content_part_package(false);
    let (wb, report) = read_xlsx(&bytes).expect("reads");
    assert!(wb.sheets[0].shapes.is_empty(), "the unreadable ink object is skipped: {:?}", report.warnings);
    assert!(
        report.warnings.iter().any(|w| w.contains("ink part could not be read") && w.contains("no fallback was present") && w.contains("skipped")),
        "the warning names the skip: {:?}",
        report.warnings
    );
    assert!(!report.warnings.iter().any(|w| w.contains("its fallback was used")), "{:?}", report.warnings);
}
