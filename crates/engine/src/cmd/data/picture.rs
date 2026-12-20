//! Data ▸ From Picture: read a table out of an image, preview it, and insert it as values.
//!
//! Recognition goes through [`crate::vision::VisionRecognizer`]; the engine owns no model and
//! opens no socket. The command returns a preview and changes nothing. Insertion is a separate
//! undoable command, so a wrong boundary or row can be corrected in the dialog before the
//! workbook is touched, and backing out is one Undo.

use gridcraft_core::{RangeRef, Value};
use gridcraft_model::Cell;
use serde_json::{Value as Json, json};

use crate::cmd::cmd;
use crate::cmd::{CommandSpec, bad, cell_param, edit, has_doc, str_param};
use crate::vision::VisionTask;
use crate::{EngineError, Result, Session, io};

/// A picture the adapter accepts: 16 MiB, PNG/JPEG/WebP.
const MAX_PICTURE_BYTES: usize = 16 * 1024 * 1024;
/// The base64 characters, padding excluded, that encode [`MAX_PICTURE_BYTES`]: four characters
/// per three bytes and two or three for a trailing byte.
const MAX_PICTURE_BASE64: usize = MAX_PICTURE_BYTES / 3 * 4
    + match MAX_PICTURE_BYTES % 3 {
        0 => 0,
        1 => 2,
        _ => 3,
    };
/// The most cells one preview may carry (100,000): a table that large is a document, not a
/// picture, and a dialog cannot edit it usefully.
const MAX_PREVIEW_CELLS: usize = 100_000;
/// The engine's import ceiling, mirrored from `data.fromTextCsv`.
const MAX_IMPORT_CELLS: u64 = 10_000_000;

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "data.fromPicture",
            "From Picture",
            ["Data", "Get & Transform Data"],
            None,
            "{path | base64, mime?, at?} → {rows: [[text]], header, columns, at, sheet, sheetUid}; reads no workbook. A direct call without an image returns an error; the UI menu acquires a picture",
            has_doc,
            from_picture
        ),
        cmd!(
            "data.insertPictureTable",
            "Insert Picture Table",
            [],
            None,
            "{rows: [[text]], header?: bool, at?: \"A1\"} (values only, header row bold; one undo step)",
            has_doc,
            insert_picture_table
        ),
    ]
}

fn from_picture(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "data.fromPicture";
    let bytes = if let Some(base64) = str_param(p, "base64") {
        // Refuse an over-limit payload before its decoded copy is allocated: the request already
        // holds the string, and a huge one would add three quarters of it again.
        match io::base64_decode_limited(base64, MAX_PICTURE_BYTES) {
            Some(bytes) => bytes,
            None if io::base64_len(base64) > MAX_PICTURE_BASE64 => return Err(bad(CMD, "the image is larger than 16 MiB")),
            None => return Err(bad(CMD, "the image is not valid base64")),
        }
    } else if let Some(path) = str_param(p, "path") {
        io::read_file_limited(path, MAX_PICTURE_BYTES as u64)?
    } else {
        // Menu-style invocation (the ribbon) passes `source` and the UI asks for the picture;
        // a direct command call without image bytes must not open a picker for automation.
        return Err(bad(CMD, "pass `base64` or `path`, or use the From Picture menu"));
    };
    if bytes.is_empty() {
        return Err(bad(CMD, "the image is empty"));
    }
    if bytes.len() > MAX_PICTURE_BYTES {
        return Err(bad(CMD, "the image is larger than 16 MiB"));
    }
    let media_type = match str_param(p, "mime") {
        Some(mime) => mime.to_string(),
        None => sniff_media_type(&bytes).ok_or_else(|| bad(CMD, "the image must be a PNG, JPEG or WebP picture"))?.to_string(),
    };
    let Some(actual) = sniff_media_type(&bytes) else {
        return Err(bad(CMD, "the image must be a PNG, JPEG or WebP picture"));
    };
    if actual != media_type.as_str() {
        return Err(bad(CMD, format!("the image is {actual}, not {media_type}")));
    }
    // Validate the destination before sending anything: a locally rejectable request must not
    // disclose the picture to the vision service.
    let at = cell_param(s, p, "at")?.unwrap_or(s.doc()?.selection.active);
    let Some(recognizer) = s.vision.clone() else {
        let where_to = s.vision_model_dir.clone().unwrap_or_else(|| "the model folder".into());
        return Err(EngineError::Other(format!(
            "From Picture needs a vision model. Install Qwen3-VL 2B in '{where_to}' from the model panel, then try again."
        )));
    };
    let answer =
        recognizer.recognize(VisionTask::Table, &bytes, &media_type).map_err(|error| EngineError::Other(format!("From Picture: {error}")))?;
    let table = parse_table(&answer).map_err(|error| bad(CMD, error))?;
    let (sheet, sheet_uid) = s.doc()?.wb.active().map(|sh| (sh.name.clone(), sh.uid.get())).unwrap_or_default();
    Ok(json!({
        "rows": table.rows,
        "header": table.header,
        "columns": table.width,
        "rowCount": table.rows.len(),
        "at": at.a1(),
        "sheet": sheet,
        "sheetUid": sheet_uid,
        "model": recognizer.model_hint(),
    }))
}

fn sniff_media_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

/// A parsed preview. Rows hold display text; `header` is the first row's role, not a separate
/// row.
struct Table {
    rows: Vec<Vec<String>>,
    header: bool,
    width: usize,
}

/// Read the JSON object the table prompt asks for. Markdown fences and surrounding prose are
/// tolerated because small models add them; anything else is refused rather than guessed.
fn parse_table(answer: &str) -> std::result::Result<Table, String> {
    let text = answer.trim();
    let start = text.find('{').ok_or("the model did not return a JSON table")?;
    let end = text.rfind('}').ok_or("the model's JSON table is incomplete")?;
    if end <= start {
        return Err("the model's JSON table is incomplete".into());
    }
    let value: Json = serde_json::from_str(&text[start..=end]).map_err(|error| format!("the model's table is not valid JSON: {error}"))?;
    let raw_rows = value.get("rows").and_then(Json::as_array).ok_or("the model's table has no `rows` array")?;
    let header = value.get("headerDetected").or_else(|| value.get("header")).and_then(Json::as_bool);
    let mut rows: Vec<Vec<String>> = Vec::with_capacity(raw_rows.len().min(10_000));
    for row in raw_rows {
        let Some(cells) = row.as_array() else { return Err("every row in the model's table must be an array".into()) };
        if cells.len() > gridcraft_core::MAX_COLS as usize {
            return Err("the model's table has more columns than a sheet has".into());
        }
        rows.push(cells.iter().map(cell_text).collect());
    }
    if rows.len() > gridcraft_core::MAX_ROWS as usize {
        return Err("the model's table has more rows than a sheet has".into());
    }
    trim_edges(&mut rows);
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    if rows.is_empty() || width == 0 {
        return Err("the model found no table in the picture".into());
    }
    // Check the effective trimmed size before padding ragged rows: a compact answer with one
    // very wide row must not allocate the whole rectangle before being refused.
    let cells = rows.len().saturating_mul(width);
    if cells > MAX_PREVIEW_CELLS {
        return Err(format!("the table has {cells} cells; at most {MAX_PREVIEW_CELLS} can be previewed"));
    }
    for row in rows.iter_mut() {
        row.resize(width, String::new());
    }
    // Infer from the same rectangular cells the preview and insertion see: a missing trailing
    // cell and an explicit empty one must give the same header.
    let header = header.unwrap_or_else(|| looks_like_header(&rows));
    Ok(Table { rows, header, width })
}

/// One model cell as display text. Strings, numbers and booleans survive; `null` is empty.
fn cell_text(value: &Json) -> String {
    match value {
        Json::Null => String::new(),
        Json::String(text) => clean_cell(text),
        Json::Bool(flag) => if *flag { "TRUE" } else { "FALSE" }.to_string(),
        Json::Number(number) => number.to_string(),
        // A nested object or array is not a cell value; keep its text rather than inventing a
        // number or dropping it silently.
        other => clean_cell(&other.to_string()),
    }
}

fn clean_cell(text: &str) -> String {
    let cleaned: String = text.chars().map(|ch| if ch.is_control() && ch != '\n' && ch != '\t' { ' ' } else { ch }).collect();
    cleaned.trim().to_string()
}

/// Drop empty rows and columns at every edge; a table's border is visual whitespace, not data.
/// Rows stay ragged until the caller has checked the preview size and pads them.
fn trim_edges(rows: &mut Vec<Vec<String>>) {
    let mut first = 0;
    while first < rows.len() && rows[first].iter().all(String::is_empty) {
        first += 1;
    }
    if first > 0 {
        rows.drain(..first);
    }
    while rows.last().is_some_and(|row| row.iter().all(String::is_empty)) {
        rows.pop();
    }
    // Combine each row's own first and last nonempty cell: one pass over the supplied cells,
    // rather than one pass over every row for every trailing column.
    let mut first_column = usize::MAX;
    let mut keep = 0;
    for row in rows.iter() {
        let Some(first) = row.iter().position(|text| !text.is_empty()) else { continue };
        let last = row.iter().rposition(|text| !text.is_empty()).unwrap_or(first);
        first_column = first_column.min(first);
        keep = keep.max(last + 1);
    }
    if first_column == usize::MAX || first_column >= keep {
        rows.clear();
        return;
    }
    for row in rows.iter_mut() {
        if first_column < row.len() {
            row.drain(..first_column);
        } else {
            row.clear();
        }
        row.truncate(keep - first_column);
    }
}

/// A first row with words and later rows with at least one number is a header far more often
/// than it is data. The preview shows the guess and lets the person switch it.
fn looks_like_header(rows: &[Vec<String>]) -> bool {
    let Some(first) = rows.first() else { return false };
    if first.iter().any(String::is_empty) || !first.iter().any(|text| !number_text(text)) {
        return false;
    }
    rows.iter().skip(1).any(|row| row.iter().any(|text| number_text(text)))
}

fn number_text(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.is_empty() || bytes[0] == b'+' {
        return false;
    }
    let body = text.strip_prefix('-').unwrap_or(text);
    // Leading zeros are identifiers (ZIP codes, SKUs), not numbers, unless the value is a
    // decimal fraction (`0.5`) or the single digit zero.
    if body.starts_with('0') && body.len() > 1 && !body.starts_with("0.") {
        return false;
    }
    // f64 holds integers exactly only to 2^53 (~15 digits): a longer digit-only identifier
    // would silently change its last digits, so keep it text as a picture-import policy.
    if body.len() > 15 && !body.contains('.') && !body.contains('e') && !body.contains('E') {
        return false;
    }
    // Parse the original text: stripping '-' would accept repeated signs such as `--3`,
    // which insertion stores as text while header inference would count it as a number.
    text.parse::<f64>().is_ok_and(|number| number.is_finite())
}

fn insert_picture_table(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "data.insertPictureTable";
    let Some(raw_rows) = p.get("rows").and_then(Json::as_array) else {
        return Err(bad(CMD, "`rows` must be the preview's array of rows"));
    };
    if raw_rows.len() > gridcraft_core::MAX_ROWS as usize {
        return Err(bad(CMD, "more rows than a sheet has"));
    }
    let mut rows: Vec<Vec<String>> = Vec::with_capacity(raw_rows.len());
    for row in raw_rows {
        let Some(cells) = row.as_array() else { return Err(bad(CMD, "every row must be an array of cell values")) };
        if cells.len() > gridcraft_core::MAX_COLS as usize {
            return Err(bad(CMD, "more columns than a sheet has"));
        }
        // A preview cell is already display text the person may have corrected; keep a string
        // verbatim (including surrounding or only spaces). Non-strings still become text.
        rows.push(
            cells
                .iter()
                .map(|cell| match cell {
                    Json::String(text) => text.clone(),
                    other => cell_text(other),
                })
                .collect(),
        );
    }
    if rows.is_empty() {
        return Err(bad(CMD, "there is nothing to insert"));
    }
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    if width == 0 {
        return Err(bad(CMD, "there is nothing to insert"));
    }
    let cells = rows.len().saturating_mul(width);
    if cells as u64 > MAX_IMPORT_CELLS {
        return Err(EngineError::Other(format!("The table is too large to insert ({cells} cells; {MAX_IMPORT_CELLS} at most).")));
    }
    let header = p.get("header").and_then(Json::as_bool).unwrap_or(false);
    let sheet = crate::cmd::target_sheet(s, p)?;
    // The preview names the sheet it was opened on: another window can rename that sheet and
    // give its old name to a new one, so the name alone must not decide where reviewed values
    // are written. Compare the runtime identity the preview recorded.
    if let Some(uid) = p.get("sheetUid").and_then(Json::as_u64)
        && s.doc()?.wb.sheets.get(sheet).is_none_or(|sh| sh.uid.get() != uid)
    {
        return Err(bad(CMD, "the sheet the preview was opened on is gone or renamed; reopen the preview before inserting"));
    }
    let doc = s.doc()?;
    let fallback = if sheet == doc.wb.active_sheet() {
        doc.selection.active
    } else {
        doc.sheet_selections.get(sheet).map_or_else(Default::default, |selection| selection.active)
    };
    let at = crate::cmd::cell_param_on(s, p, "at", sheet)?.unwrap_or(fallback);
    let end = at.offset(rows.len() as i64 - 1, width as i64 - 1).ok_or_else(|| bad(CMD, "the table does not fit on the sheet from that cell"))?;
    // Validate before activation: a refused insertion must not leave another sheet active.
    for row in &rows {
        for text in row {
            if text.encode_utf16().count() > gridcraft_core::MAX_CELL_CHARS as usize {
                return Err(bad(CMD, format!("a cell holds more than {} characters", gridcraft_core::MAX_CELL_CHARS)));
            }
        }
    }
    let mut inserted = 0u64;
    // A protected sheet may allow content edits but not formatting: keep the values, drop only
    // the header's bold, as apply_style does for a protection that forbids format_cells.
    let can_format = s.doc()?.wb.sheet(sheet).and_then(|sh| sh.protection.as_ref()).is_none_or(|protection| protection.format_cells);
    let edited = edit(s, |cx| {
        for (ri, row) in rows.iter().enumerate() {
            for ci in 0..width {
                let Some(address) = at.offset(ri as i64, ci as i64) else { continue };
                let text = row.get(ci).map(String::as_str).unwrap_or("");
                if text.is_empty() {
                    // Clearing a preview cell removes its value, not the destination's style.
                    cx.sheet_mut(sheet)?.set_value(address, Value::Empty);
                    cx.touch(sheet, address);
                    inserted += 1;
                    continue;
                }
                let style = cx.sheet_mut(sheet)?.style_id(address);
                let style = if header && ri == 0 && can_format { cx.wb.styles.derive(style, |style| style.font.bold = true) } else { style };
                let value = match text.parse::<f64>() {
                    Ok(number) if number.is_finite() && number_text(text) => Value::number(number),
                    _ => gridcraft_core::cap_value(Value::Text(text.into())),
                };
                let cell = Cell { value, formula: None, style, py: None };
                let sh = cx.sheet_mut(sheet)?;
                sh.set_cell(address, cell);
                crate::cmd::data::grow_autofilter(sh, address);
                cx.touch(sheet, address);
                inserted += 1;
            }
        }
        Ok(())
    });
    if let Err(error) = edited {
        return Err(error);
    }
    // Switch only after the edit: `sheet.activate` changes the workbook's active-sheet cell in
    // place, so doing it before the edit would change the undo snapshot too. Undo then returns
    // to the sheet and selection the preview was opened with.
    if sheet != s.doc()?.wb.active_sheet() {
        s.execute("sheet.activate", json!({"sheet": sheet}))?;
    }
    s.doc_mut()?.selection = crate::Selection { active: at, anchor: at, ranges: vec![RangeRef::new(at, end)] };
    Ok(json!({"range": RangeRef::new(at, end).a1(), "cells": inserted, "header": header}))
}

/// Re-exported for the tests below, which need a recognizer without a model.
#[cfg(test)]
pub(crate) struct FakeVision {
    pub answer: std::result::Result<String, String>,
    pub hint: Option<String>,
}

#[cfg(test)]
impl crate::vision::VisionRecognizer for FakeVision {
    fn recognize(&self, _: VisionTask, _: &[u8], _: &str) -> std::result::Result<String, String> {
        self.answer.clone()
    }

    fn model_hint(&self) -> Option<String> {
        self.hint.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vision::SharedVision;
    use gridcraft_core::CellRef;
    use std::sync::Arc;

    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3];
    const TABLE: &str = "```json\n{\"headerDetected\": true, \"rows\": [[\"Item\", \"Qty\"], [\"Pens\", \"4\"], [\"\", \"\"], []]}\n```";

    fn session(answer: std::result::Result<String, String>) -> Session {
        let mut s = Session::new();
        s.new_workbook();
        s.vision = Some(Arc::new(FakeVision { answer, hint: Some("models/qwen3-vl-2b".into()) }) as SharedVision);
        s
    }

    fn picture() -> Json {
        json!({"base64": crate::io::base64_encode(PNG), "mime": "image/png", "at": "B2"})
    }

    #[test]
    fn a_preview_parses_headers_and_trims_borders_without_touching_the_sheet() {
        let mut s = session(Ok(TABLE.into()));
        let preview = s.execute("data.fromPicture", picture()).expect("preview");
        assert_eq!(preview["header"], true);
        assert_eq!(preview["rows"], json!([["Item", "Qty"], ["Pens", "4"]]));
        assert_eq!(preview["columns"], 2);
        assert_eq!(preview["at"], "B2");
        assert!(s.active().expect("doc").wb.active().expect("sheet").cells.is_empty());
    }

    #[test]
    fn an_edited_preview_string_reaches_the_sheet_verbatim() {
        let mut s = session(Ok(TABLE.into()));
        s.execute("data.insertPictureTable", json!({"rows": [[" Part ", "   "]], "at": "A1"})).expect("insert");
        let sh = s.active().expect("doc").wb.active().expect("sheet");
        assert_eq!(sh.value(CellRef::parse("A1").expect("cell")).display(), " Part ");
        assert_eq!(sh.value(CellRef::parse("B1").expect("cell")).display(), "   ");
    }

    #[test]
    fn inserting_then_one_undo_leaves_the_sheet_as_it_was() {
        let mut s = session(Ok(TABLE.into()));
        let preview = s.execute("data.fromPicture", picture()).expect("preview");
        s.execute("data.insertPictureTable", json!({"rows": preview["rows"], "header": preview["header"], "at": "B2"})).expect("insert");
        let d = s.active().expect("doc");
        let sh = d.wb.active().expect("sheet");
        assert_eq!(sh.value(CellRef::parse("B2").expect("cell")).display(), "Item");
        assert_eq!(sh.value(CellRef::parse("C3").expect("cell")).display(), "4");
        assert!(d.wb.styles.get(sh.style_id(CellRef::parse("B2").expect("cell"))).font.bold, "the header row is bold");
        assert!(s.execute("edit.undo", json!({})).is_ok());
        assert!(s.active().expect("doc").wb.active().expect("sheet").cells.is_empty(), "one Undo removes the whole insert");
    }

    #[test]
    fn an_invalid_destination_is_refused_before_the_picture_is_sent() {
        let vision = std::sync::Arc::new(crate::tests::CountingVision::new(Ok(r#"{"rows": [["Item"]]}"#.into())));
        let mut s = Session::new();
        s.new_workbook();
        s.vision = Some(vision.clone());
        let error = s
            .execute("data.fromPicture", json!({"base64": crate::io::base64_encode(PNG), "mime": "image/png", "at": "not a cell"}))
            .expect_err("bad destination");
        assert!(error.to_string().contains("invalid cell reference"), "{error}");
        assert_eq!(vision.calls(), 0, "the picture is never sent");
    }

    #[test]
    fn a_missing_model_names_the_folder_and_leaves_the_workbook_unchanged() {
        let mut s = Session::new();
        s.new_workbook();
        let error = s.execute("data.fromPicture", picture()).expect_err("no model");
        let message = error.to_string();
        assert!(message.contains("vision model"), "{message}");
        assert!(s.active().expect("doc").wb.active().expect("sheet").cells.is_empty());
    }

    #[test]
    fn hostile_recognizer_answers_are_refused_and_the_workbook_is_unchanged() {
        for answer in ["not json", "{\"rows\": \"nope\"}", "{\"rows\": []}", "{\"rows\": [[{\"x\": 1}]]}"] {
            let mut s = session(Ok(answer.into()));
            let result = s.execute("data.fromPicture", picture());
            if answer == "{\"rows\": [[{\"x\": 1}]]}" {
                assert!(result.is_ok(), "an object cell is kept as text, not guessed");
            } else {
                assert!(result.is_err(), "{answer} was accepted");
            }
            assert!(s.active().expect("doc").wb.active().expect("sheet").cells.is_empty());
        }
    }

    #[test]
    fn a_recognizer_error_is_reported_without_changing_the_sheet() {
        let mut s = session(Err("the model file is missing".to_string()));
        let error = s.execute("data.fromPicture", picture()).expect_err("error");
        assert!(error.to_string().contains("model file is missing"));
        assert!(s.active().expect("doc").wb.active().expect("sheet").cells.is_empty());
    }

    #[test]
    fn a_disguised_image_is_refused_before_the_recognizer_runs() {
        let mut s = session(Ok(TABLE.into()));
        let error = s.execute("data.fromPicture", json!({"base64": crate::io::base64_encode(b"<html>"), "mime": "image/png"})).expect_err("refused");
        assert!(error.to_string().contains("image"), "{error}");
    }

    #[test]
    fn numbers_become_numbers_but_identifiers_stay_text() {
        let mut s = session(Ok(r#"{"rows":[["007","0.5","-3","1,200","qty"]]}"#.into()));
        let preview = s.execute("data.fromPicture", picture()).expect("preview");
        s.execute("data.insertPictureTable", json!({"rows": preview["rows"], "at": "A1"})).expect("insert");
        let d = s.active().expect("doc");
        let sh = d.wb.active().expect("sheet");
        assert!(matches!(sh.value(CellRef::parse("A1").expect("cell")), Value::Text(_)), "a ZIP code stays text");
        assert!(matches!(sh.value(CellRef::parse("B1").expect("cell")), Value::Number(n) if n == 0.5));
        assert!(matches!(sh.value(CellRef::parse("C1").expect("cell")), Value::Number(n) if n == -3.0));
        assert!(matches!(sh.value(CellRef::parse("D1").expect("cell")), Value::Text(_)), "a thousands separator stays text");
    }

    #[test]
    fn leading_empty_borders_are_trimmed_and_header_guess_follows_the_real_table() {
        let mut s = session(Ok(r#"{"rows":[["","",""],["","Item","Qty"],["","Pens","4"]]}"#.into()));
        let preview = s.execute("data.fromPicture", picture()).expect("preview");
        assert_eq!(preview["rows"], json!([["Item", "Qty"], ["Pens", "4"]]));
        assert_eq!(preview["header"], true, "the first real row is the header");
    }

    #[test]
    fn an_oversized_ragged_answer_is_refused_before_rows_are_padded() {
        let wide = vec![json!("x"); gridcraft_core::MAX_COLS as usize];
        let mut raw_rows = vec![Json::Array(wide)];
        raw_rows.extend((1..10_000).map(|_| json!(["x"])));
        let answer = json!({"rows": raw_rows}).to_string();
        let mut s = session(Ok(answer));
        let error = s.execute("data.fromPicture", picture()).expect_err("too many cells");
        assert!(error.to_string().contains("previewed"), "{error}");
        assert!(s.active().expect("doc").wb.active().expect("sheet").cells.is_empty());
    }

    #[test]
    fn a_protected_sheet_without_format_permission_gets_values_without_bold() {
        let mut s = session(Ok(TABLE.into()));
        s.execute("home.lockCell", json!({"range": "A1", "on": false})).expect("unlock A1");
        s.execute("review.protectSheet", json!({})).expect("protect");
        s.execute("data.insertPictureTable", json!({"rows": [["Item"]], "header": true, "at": "A1"})).expect("insert");
        let d = s.active().expect("doc");
        let sh = d.wb.active().expect("sheet");
        let at = CellRef::parse("A1").expect("cell");
        assert_eq!(sh.value(at).display(), "Item");
        assert!(!d.wb.styles.get(sh.style_id(at)).font.bold, "format_cells is not allowed");
    }

    #[test]
    fn header_guess_is_the_same_for_ragged_and_explicit_empty_cells() {
        let preview = |answer: &str| {
            let mut s = session(Ok(answer.into()));
            s.execute("data.fromPicture", picture()).expect("preview")
        };
        let ragged = preview(r#"{"rows":[["Item"],["Pens","4"]]}"#);
        let explicit = preview(r#"{"rows":[["Item",""],["Pens","4"]]}"#);
        assert_eq!(ragged["rows"], explicit["rows"]);
        assert_eq!(ragged["header"], explicit["header"], "padding must not change the header decision");
    }

    #[test]
    fn an_empty_command_call_errors_without_opening_a_picker() {
        let mut s = session(Ok(TABLE.into()));
        let error = s.execute("data.fromPicture", json!({})).expect_err("empty command");
        assert!(error.to_string().contains("base64"), "{error}");
        assert!(s.ui_requests.is_empty(), "only a menu invocation may open a dialog");
    }

    #[test]
    fn a_blank_preview_cell_keeps_the_destination_style() {
        let mut s = session(Ok(TABLE.into()));
        s.execute("range.setValues", json!({"range": "C2", "values": [["old"]]})).expect("seed");
        s.execute("home.formatCells", json!({"range": "C2", "style": {"font": {"bold": true}}})).expect("style");
        s.execute("data.insertPictureTable", json!({"rows": [["a", "", "b"]], "at": "B2"})).expect("insert");
        let d = s.active().expect("doc");
        let sh = d.wb.active().expect("sheet");
        let at = CellRef::parse("C2").expect("cell");
        assert_eq!(sh.value(at), Value::Empty);
        assert!(d.wb.styles.get(sh.style_id(at)).font.bold, "the blank cell keeps its style");
    }

    #[test]
    fn long_digit_identifiers_and_repeated_signs_stay_text() {
        let mut s = session(Ok(r#"{"rows":[["9007199254740993","--3"]]}"#.into()));
        let preview = s.execute("data.fromPicture", picture()).expect("preview");
        assert_eq!(preview["header"], false, "--3 is not a number for header inference");
        s.execute("data.insertPictureTable", json!({"rows": preview["rows"], "at": "A1"})).expect("insert");
        let sh = s.active().expect("doc").wb.active().expect("sheet");
        assert_eq!(sh.value(CellRef::parse("A1").expect("cell")).display(), "9007199254740993");
        assert!(matches!(sh.value(CellRef::parse("A1").expect("cell")), Value::Text(_)), "the identifier keeps every digit");
    }

    #[test]
    fn oversized_cell_text_is_refused_before_the_sheet_changes() {
        let mut s = session(Ok(TABLE.into()));
        let error = s
            .execute("data.insertPictureTable", json!({"rows": [["x".repeat(gridcraft_core::MAX_CELL_CHARS as usize + 1)]]}))
            .expect_err("oversized cell");
        assert!(error.to_string().contains("characters"), "{error}");
        assert!(s.active().expect("doc").wb.active().expect("sheet").cells.is_empty());
    }

    #[test]
    fn insertion_honours_the_sheet_named_by_the_preview() {
        let mut s = session(Ok(TABLE.into()));
        s.execute("home.insertSheet", json!({"name": "Target"})).expect("sheet");
        s.execute("data.insertPictureTable", json!({"rows": [["x"]], "at": "A1", "sheet": "Target"})).expect("insert");
        let d = s.active().expect("doc");
        let index = d.wb.sheet_index("Target").expect("index");
        assert_eq!(d.wb.sheet(index).expect("sheet").value(CellRef::parse("A1").expect("cell")).display(), "x");
    }

    #[test]
    fn an_oversized_picture_path_is_refused_without_a_full_read() {
        let path = std::env::temp_dir().join(format!("gridcraft-picture-engine-{}.png", std::process::id()));
        let file = std::fs::File::create(&path).expect("temp file");
        file.set_len(MAX_PICTURE_BYTES as u64 + 1).expect("sparse file");
        let error = s_path(&path).expect_err("too large");
        assert!(error.to_string().contains("larger"), "{error}");
        std::fs::remove_file(&path).expect("cleanup");
    }

    fn s_path(path: &std::path::Path) -> Result<Json> {
        let mut s = session(Ok(TABLE.into()));
        s.execute("data.fromPicture", json!({"path": path.to_string_lossy()}))
    }

    #[test]
    fn undo_after_a_cross_sheet_insertion_returns_to_the_original_sheet() {
        let mut s = session(Ok(TABLE.into()));
        s.execute("home.insertSheet", json!({"name": "Target"})).expect("sheet");
        let original = s.active().expect("doc").wb.sheets[0].name.clone();
        s.execute("sheet.activate", json!({"sheet": original})).expect("active");
        s.execute("data.insertPictureTable", json!({"rows": [["x"]], "at": "B2", "sheet": "Target"})).expect("insert");
        s.execute("edit.undo", json!({})).expect("undo");
        let d = s.active().expect("doc");
        assert_eq!(d.wb.active().map(|sh| sh.name.as_str()), Some(original.as_str()), "undo restores the original active sheet");
        assert_eq!(d.selection.active.a1(), "A1", "with its original selection");
    }

    #[test]
    fn insertion_selects_the_named_destination_sheet() {
        let mut s = session(Ok(TABLE.into()));
        s.execute("home.insertSheet", json!({"name": "Target"})).expect("sheet");
        let original = s.active().expect("doc").wb.sheets[0].name.clone();
        s.execute("sheet.activate", json!({"sheet": original})).expect("active");
        s.execute("data.insertPictureTable", json!({"rows": [["x"]], "at": "B2", "sheet": "Target"})).expect("insert");
        let d = s.active().expect("doc");
        let index = d.wb.sheet_index("Target").expect("index");
        assert_eq!(d.wb.active_sheet(), index, "the destination sheet is active");
        assert_eq!(d.selection.active.a1(), "B2", "the inserted range is selected there");
        assert_eq!(d.wb.sheet(index).expect("sheet").value(CellRef::parse("B2").expect("cell")).display(), "x");
    }

    #[test]
    fn a_sheet_qualified_destination_is_checked_against_the_named_sheet() {
        let mut s = session(Ok(TABLE.into()));
        s.execute("home.insertSheet", json!({"name": "Target"})).expect("sheet");
        let original = s.active().expect("doc").wb.sheets[0].name.clone();
        s.execute("data.insertPictureTable", json!({"rows": [["x"]], "at": format!("{original}!B2"), "sheet": "Target"})).expect_err("wrong sheet");
        s.execute("data.insertPictureTable", json!({"rows": [["x"]], "at": "Target!B2", "sheet": "Target"})).expect("matching sheet");
    }

    #[test]
    fn base64_payloads_over_the_limit_report_the_size_not_bad_base64() {
        let mut s = session(Ok(TABLE.into()));
        // Exactly 16 MiB is not over the limit: it passes the size guard and fails as a non-picture.
        let exact =
            s.execute("data.fromPicture", json!({"base64": crate::io::base64_encode(&vec![0u8; MAX_PICTURE_BYTES])})).expect_err("not a picture");
        assert!(!exact.to_string().contains("larger than 16 MiB"), "{exact}");
        // Valid base64 of 16 MiB + 1 and 16 MiB + 2 bytes must report the size, not bad base64.
        for over in [MAX_PICTURE_BYTES + 1, MAX_PICTURE_BYTES + 2] {
            let error = s.execute("data.fromPicture", json!({"base64": crate::io::base64_encode(&vec![0u8; over])})).expect_err("too large");
            assert!(error.to_string().contains("larger than 16 MiB"), "{over}: {error}");
        }
    }

    #[test]
    fn a_preview_cannot_write_into_a_sheet_that_reused_its_name() {
        let mut s = session(Ok(TABLE.into()));
        s.execute("home.insertSheet", json!({"name": "Target"})).expect("sheet");
        let preview = s.execute("data.fromPicture", picture()).expect("preview");
        let sheet = preview["sheet"].as_str().expect("sheet").to_string();
        let uid = preview["sheetUid"].as_u64().expect("sheet identity");
        s.execute("data.insertPictureTable", json!({"rows": [["x"]], "at": "A1", "sheet": sheet, "sheetUid": uid})).expect("insert");
        // Another window renames that sheet and gives its old name to a new one.
        s.execute("sheet.rename", json!({"sheet": sheet, "name": "Renamed"})).expect("rename");
        s.execute("home.insertSheet", json!({"name": sheet})).expect("new sheet with the old name");
        let error =
            s.execute("data.insertPictureTable", json!({"rows": [["y"]], "at": "A1", "sheet": sheet, "sheetUid": uid})).expect_err("reused name");
        assert!(error.to_string().contains("reopen the preview"), "{error}");
        let d = s.active().expect("doc");
        let index = d.wb.sheet_index(&sheet).expect("index");
        assert!(d.wb.sheet(index).expect("sheet").cells.is_empty(), "the sheet that took the old name is untouched");
    }

    #[test]
    fn a_recorded_insertion_does_not_keep_the_preview_sheet_identity() {
        let mut s = session(Ok(TABLE.into()));
        let preview = s.execute("data.fromPicture", picture()).expect("preview");
        let sheet = preview["sheet"].as_str().expect("sheet").to_string();
        let uid = preview["sheetUid"].as_u64().expect("sheet identity");
        s.execute("macro.record", json!({"relative": false})).expect("record");
        // The dialog confirms the preview with its runtime sheet identity, as the UI does.
        let params = json!({"rows": preview["rows"], "header": preview["header"], "at": "B2", "sheet": sheet, "sheetUid": uid});
        s.execute("data.insertPictureTable", params).expect("insert");
        s.execute("macro.record", json!({"stop": true, "name": "Picture table"})).expect("stop recording");
        let saved = s.execute("macro.get", json!({"name": "Picture table"})).expect("macro");
        // Saving and reopening gives the sheet a new runtime identity; the recorded macro still runs.
        let b64 = s.execute("file.saveBytes", json!({"format": "json"})).expect("save")["base64"].as_str().expect("bytes").to_string();
        s.execute("file.open", json!({"name": "reopened.json", "base64": b64})).expect("open");
        let reopened_uid = s.active().expect("doc").wb.active().expect("sheet").uid.get();
        assert_ne!(reopened_uid, uid, "reopening replaces the sheet's runtime identity");
        s.execute("cell.set", json!({"cell": "B2", "input": "old"})).expect("clear");
        s.execute("macro.run", json!({"name": "Picture table", "approve": true, "overwrite": true})).expect("replayed after reopening");
        let sh = s.active().expect("doc").wb.active().expect("sheet");
        assert_eq!(sh.value(CellRef::parse("B2").expect("cell")).display(), "Item");
        assert_eq!(sh.value(CellRef::parse("C3").expect("cell")).display(), "4");
        assert!(!saved.to_string().contains("sheetUid"), "the runtime identity is not saved in the macro: {saved}");
        assert!(!serde_json::to_string(&s.journal).expect("journal").contains("sheetUid"), "nor journaled");
    }

    #[test]
    fn an_oversized_base64_payload_is_refused_before_it_is_decoded() {
        let mut s = session(Ok(TABLE.into()));
        // Neither base64 nor within the limit: the size is what is refused, so no decoded copy of
        // a huge payload is allocated before the answer.
        let payload = "!".repeat(MAX_PICTURE_BASE64 + 4);
        let error = s.execute("data.fromPicture", json!({"base64": payload})).expect_err("too large");
        assert!(error.to_string().contains("larger than 16 MiB"), "{error}");
    }

    #[test]
    fn a_wrapped_base64_payload_within_the_limit_still_previews() {
        let mut s = session(Ok(TABLE.into()));
        let wrapped: String =
            crate::io::base64_encode(PNG).as_bytes().chunks(4).map(|chunk| format!("{}\n", String::from_utf8_lossy(chunk))).collect();
        let preview = s.execute("data.fromPicture", json!({"base64": wrapped, "mime": "image/png"})).expect("preview");
        assert_eq!(preview["rows"], json!([["Item", "Qty"], ["Pens", "4"]]));
    }

    #[test]
    fn a_refused_insertion_leaves_the_original_sheet_active() {
        let mut s = session(Ok(TABLE.into()));
        s.execute("home.insertSheet", json!({"name": "Target"})).expect("sheet");
        let original = s.active().expect("doc").wb.sheets[0].name.clone();
        s.execute("sheet.activate", json!({"sheet": original})).expect("active");
        let original_index = s.active().expect("doc").wb.active_sheet();
        s.execute("data.insertPictureTable", json!({"rows": [["x", "y"]], "at": "XFD1048576", "sheet": "Target"})).expect_err("out of range");
        assert_eq!(s.active().expect("doc").wb.active_sheet(), original_index, "a failed insert does not switch sheets");
    }
}
