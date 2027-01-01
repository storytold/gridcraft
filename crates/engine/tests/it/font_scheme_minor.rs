//! A font a formatting command derives from the theme's body font keeps following it (#2517).

use std::io::Read;

use gridcraft_engine::Session;
use gridcraft_engine::core::CellRef;
use gridcraft_engine::io::base64_encode;
use gridcraft_engine::model::StyleId;
use serde_json::json;

fn styles_xml(session: &Session) -> String {
    let bytes = gridcraft_xlsx::write_xlsx(&session.doc().unwrap().wb).unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut xml = String::new();
    zip.by_name("xl/styles.xml").unwrap().read_to_string(&mut xml).unwrap();
    xml
}

fn reopen(s: &Session) -> Session {
    let bytes = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
    let (wb, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    let mut opened = Session::new();
    opened.add_document(gridcraft_engine::DocState::from_saved(wb, None, "Fonts".into(), gridcraft_engine::Trust::FromFile));
    opened
}

fn text_row(fonts: &str) -> Session {
    let styles = format!(
        r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
        <fonts count="2">{fonts}</fonts>
        <cellXfs count="3"><xf fontId="0"/><xf fontId="1"/><xf fontId="0" numFmtId="49" applyNumberFormat="1"/></cellXfs></styleSheet>"#
    );
    let sheet = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
        <sheetData><row r="1" s="2" customFormat="1"><c r="A1" s="1"/></row></sheetData></worksheet>"#;
    let bytes = super::wrap_row_height::package(&styles, sheet);
    let mut s = Session::new();
    s.execute("file.open", json!({"name": "override.xlsx", "base64": base64_encode(&bytes)})).unwrap();
    s
}

/// Both General formats resolve to the same body font. The second still overrides the Text row.
#[test]
fn a_blank_cell_keeps_explicit_general_when_the_body_fonts_merge() {
    let s = text_row(
        r#"<font><sz val="11"/><name val="Calibri"/></font>
        <font><sz val="11"/><name val="Calibri"/><scheme val="minor"/></font>"#,
    );
    // Save while A1 is still blank: a value would keep the cell in the sheet by itself.
    let once = reopen(&s);
    let twice = reopen(&once);
    let count = s.doc().unwrap().wb.styles.len();
    for mut s in [s, once, twice] {
        let wb = &s.doc().unwrap().wb;
        let id = wb.active().unwrap().style_id(CellRef::parse("A1").unwrap());
        assert_ne!(id, StyleId::DEFAULT);
        assert_eq!(wb.styles.get(id), wb.styles.get(StyleId::DEFAULT));
        assert_eq!(wb.styles.len(), count);
        for cell in ["A1", "B1"] {
            s.execute("cell.set", json!({"cell": cell, "input": "=1+1"})).unwrap();
        }
        let a = s.execute("cell.get", json!({"cell": "A1"})).unwrap();
        let b = s.execute("cell.get", json!({"cell": "B1"})).unwrap();
        assert_eq!(a["formula"], "=1+1");
        assert_eq!(a["value"], 2.0);
        assert_eq!(b["style"]["num_fmt"], "@");
        assert!(b["formula"].is_null());
        assert_eq!(b["value"], "=1+1");
    }
}

const OMITTED_SIZE: &str = r#"<font><sz val="10"/><name val="Arial"/></font><font><name val="Arial"/></font>"#;

#[test]
fn removing_bold_keeps_general_only_where_it_overrides_the_row() {
    let mut s = text_row(OMITTED_SIZE);
    // Both cells go through the same bold style. Only A1 needs a stored format afterwards.
    for on in [true, false] {
        s.execute("home.bold", json!({"range": "A1:A2", "on": on})).unwrap();
    }
    let mut back = reopen(&s);
    let wb = &back.doc().unwrap().wb;
    let sheet = wb.active().unwrap();
    let a1 = sheet.cell(CellRef::new(0, 0)).unwrap();
    assert_eq!(wb.styles.get(a1.style), wb.styles.get(StyleId::DEFAULT));
    assert!(sheet.cell(CellRef::new(1, 0)).is_none());
    back.execute("edit.clearFormats", json!({"range": "A1"})).unwrap();
    assert_eq!(back.execute("cell.get", json!({"cell": "A1"})).unwrap()["style"]["num_fmt"], "@");
}

#[test]
fn painting_after_a_style_change_keeps_an_explicit_general_cell() {
    let mut s = text_row(OMITTED_SIZE);
    s.execute("selection.set", json!({"range": "A1"})).unwrap();
    s.execute("edit.formatPainter", json!({})).unwrap();
    s.execute("home.italic", json!({"range": "C2", "on": true})).unwrap();
    s.execute("edit.formatPainter", json!({"apply": "B1"})).unwrap();
    let mut back = reopen(&reopen(&s));
    let sheet = back.doc().unwrap().wb.active().unwrap();
    assert_eq!(sheet.style_id(CellRef::new(0, 0)), sheet.style_id(CellRef::new(0, 1)));
    back.execute("cell.set", json!({"cell": "B1", "input": "=1+1"})).unwrap();
    assert_eq!(back.execute("cell.get", json!({"cell": "B1"})).unwrap()["value"], 2.0);
}

#[test]
fn pasting_without_borders_keeps_the_underlying_general_format() {
    let mut s = text_row(OMITTED_SIZE);
    s.execute("home.borders", json!({"range": "A1", "preset": "all"})).unwrap();
    s.execute("edit.copy", json!({"range": "A1"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "allExceptBorders", "at": "B1"})).unwrap();
    let back = reopen(&s);
    let wb = &back.doc().unwrap().wb;
    let id = wb.active().unwrap().style_id(CellRef::new(0, 1));
    assert_eq!(wb.styles.get(id), wb.styles.get(StyleId::DEFAULT));
}

#[test]
fn pasting_a_number_format_keeps_an_override_from_either_cell() {
    let styles = format!(
        r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
        <fonts count="2">{OMITTED_SIZE}</fonts>
        <cellXfs count="4"><xf fontId="0"/><xf fontId="1"/>
        <xf fontId="0" numFmtId="49" applyNumberFormat="1"/>
        <xf fontId="1" numFmtId="9" applyNumberFormat="1"/></cellXfs></styleSheet>"#
    );
    // E3 and G3 are absent. F3 supplies an explicit General to an absent B1.
    // The same Percent format must leave a record at A1 and C2 but not at A2.
    let sheet = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
        <cols><col min="3" max="3" style="2"/></cols><sheetData>
        <row r="1" s="2" customFormat="1"><c r="A1" s="3"/></row>
        <row r="2"><c r="A2" s="3"/><c r="C2" s="3"/></row>
        <row r="3"><c r="F3" s="1"/></row></sheetData></worksheet>"#;
    let bytes = super::wrap_row_height::package(&styles, sheet);
    for what in ["valuesAndNumberFormats", "formulasAndNumberFormats"] {
        let mut s = Session::new();
        s.execute("file.open", json!({"name": "formats.xlsx", "base64": base64_encode(&bytes)})).unwrap();
        s.execute("edit.copy", json!({"range": "E3:G3"})).unwrap();
        s.execute("selection.set", json!({"range": "A1:C2"})).unwrap();
        s.execute("edit.pasteSpecial", json!({"what": what})).unwrap();
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.execute("cell.get", json!({"cell": "A1"})).unwrap()["style"]["num_fmt"], "0%");
        s.execute("edit.redo", json!({})).unwrap();
        let mut back = reopen(&reopen(&s));
        let sheet = back.doc().unwrap().wb.active().unwrap();
        assert!(sheet.cell(CellRef::new(1, 0)).is_none());
        assert!(sheet.cell(CellRef::new(1, 1)).is_none());
        for cell in ["B1", "A1", "C2", "C1"] {
            back.execute("cell.set", json!({"cell": cell, "input": "=1+1"})).unwrap();
            let result = back.execute("cell.get", json!({"cell": cell})).unwrap();
            if cell == "C1" {
                assert_eq!(result["value"], "=1+1");
            } else {
                assert_eq!(result["value"], 2.0, "{what} at {cell}");
            }
        }
    }
}

#[test]
fn removing_an_automatic_link_during_paste_keeps_the_cells_number_format() {
    let mut s = text_row(OMITTED_SIZE);
    s.execute("edit.paste", json!({"at": "A1", "text": "https://example.org/"})).unwrap();
    assert!(!s.execute("cell.get", json!({"cell": "A1"})).unwrap()["hyperlink"].is_null());
    s.execute("edit.copy", json!({"range": "A2"})).unwrap();
    s.execute("edit.pasteSpecial", json!({"what": "values", "at": "A1"})).unwrap();
    let result = reopen(&s).execute("cell.get", json!({"cell": "A1"})).unwrap();
    assert!(result["hyperlink"].is_null());
    assert_eq!(result["style"]["num_fmt"], "General");
}

#[test]
fn clearing_a_checkbox_back_to_general_keeps_the_row_override() {
    let mut s = text_row(OMITTED_SIZE);
    s.execute("insert.checkbox", json!({"range": "A1"})).unwrap();
    s.execute("home.formatCells", json!({"range": "A1", "style": {"align": {"h": "General"}}})).unwrap();
    let mut s = reopen(&s);
    assert_eq!(s.execute("cell.get", json!({"cell": "A1"})).unwrap()["style"]["num_fmt"], "checkbox");
    s.execute("edit.clearContents", json!({"range": "A1"})).unwrap();
    let result = reopen(&s).execute("cell.get", json!({"cell": "A1"})).unwrap();
    assert!(result["value"].is_null());
    assert_eq!(result["style"]["num_fmt"], "General");
}

#[test]
fn choosing_the_prefix_is_not_inheriting_the_body_font() {
    let prefix = "é".repeat(255);
    let full = format!("{prefix}x");
    let linked = |s: &Session, cell: &str| {
        let font = &reopen(s).execute("cell.get", json!({"cell": cell})).unwrap()["style"]["font"];
        assert_eq!(font["name"], prefix, "{cell}");
        font["minor"].as_bool().unwrap()
    };
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "1"})).unwrap();
    s.execute("home.fontName", json!({"range": "A1", "name": prefix})).unwrap();
    let mut s = reopen(&s);
    s.execute("pageLayout.theme", json!({"name": "Craft", "minorFont": full})).unwrap();
    assert!(!linked(&s, "A1"), "changing the theme must not link a previously independent face");

    s.execute("home.fontName", json!({"range": "A1", "name": full})).unwrap();
    let mut s = reopen(&s);
    // B1 is in the default face. A1's whole style with only bold changed goes to both cells.
    s.execute("cell.set", json!({"cell": "B1", "input": "2"})).unwrap();
    let mut whole = s.execute("cell.get", json!({"cell": "A1"})).unwrap()["style"].clone();
    whole["font"]["bold"] = json!(true);
    s.execute("home.formatCells", json!({"range": "A1:B1", "style": whole})).unwrap();
    assert!(linked(&s, "A1"), "changing only bold in a whole style keeps the shortened link");
    assert!(linked(&s, "B1"), "a whole style brings its link to a cell that was in another face");
    for (cmd, params) in
        [("home.fontName", json!({"range": "A1", "name": prefix})), ("home.formatCells", json!({"range": "A1", "style": {"font": {"name": prefix}}}))]
    {
        s.execute(cmd, params).unwrap();
        assert!(!linked(&s, "A1"), "{cmd} chose the prefix itself");
        s.execute("edit.undo", json!({})).unwrap();
        assert!(linked(&s, "A1"), "undo {cmd} restores the link");
    }
}

/// A1 gets a linked face that the reader shortens. The theme keeps the full name.
fn open_body_font(s: &mut Session, name: &str) {
    let mut wb = gridcraft_engine::model::Workbook::new();
    wb.theme.minor_font = name.into();
    let id = wb.styles.derive(StyleId::DEFAULT, |st| st.font.name = name.into());
    wb.sheet_mut(0).unwrap().set_style(CellRef::new(0, 0), id);
    let bytes = gridcraft_xlsx::write_xlsx(&wb).unwrap();
    s.execute("file.open", json!({"name": "Stock.xlsx", "base64": base64_encode(&bytes)})).unwrap();
}

#[test]
fn painting_between_equal_style_tables_checks_the_full_body_name() {
    let prefix = "é".repeat(255);
    for (suffix, linked) in [('x', true), ('y', false)] {
        let mut s = Session::new();
        open_body_font(&mut s, &format!("{prefix}x"));
        let source = s.doc().unwrap().wb.clone();
        s.execute("edit.formatPainter", json!({})).unwrap();
        open_body_font(&mut s, &format!("{prefix}{suffix}"));
        assert_eq!(source.styles, s.doc().unwrap().wb.styles);
        s.execute("edit.formatPainter", json!({"apply": "B1"})).unwrap();
        let mut back = reopen(&s);
        for (cell, follows) in [("A1", true), ("B1", linked)] {
            let font = &back.execute("cell.get", json!({"cell": cell})).unwrap()["style"]["font"];
            assert_eq!(font["name"], prefix);
            assert_eq!(font["minor"], follows, "{cell}, suffix {suffix}");
        }
    }
}

#[test]
fn a_copied_body_font_does_not_link_to_its_prefix_after_a_theme_change() {
    let prefix = "é".repeat(255);
    let mut s = Session::new();
    open_body_font(&mut s, &format!("{prefix}x"));
    s.execute("edit.copy", json!({"range": "A1"})).unwrap();
    s.execute("pageLayout.theme", json!({"minorFont": prefix})).unwrap();
    s.execute("edit.paste", json!({"at": "B1"})).unwrap();
    let font = &reopen(&s).execute("cell.get", json!({"cell": "B1"})).unwrap()["style"]["font"];
    assert_eq!(font["name"], prefix);
    assert_eq!(font["minor"], false);
}

#[test]
fn painting_a_shortened_normal_does_not_give_absent_cells_a_format() {
    use gridcraft_engine::core::Value;
    use gridcraft_engine::model::{Style, StyleTable, Workbook};

    let prefix = "é".repeat(255);
    let mut wb = Workbook::new();
    wb.theme.minor_font = format!("{prefix}x");
    let mut normal = Style::default();
    normal.font.name.clone_from(&wb.theme.minor_font);
    wb.styles = StyleTable::with_default(normal);
    wb.sheet_mut(0).unwrap().set_value(CellRef::new(0, 0), Value::Number(24.0));
    let bytes = gridcraft_xlsx::write_xlsx(&wb).unwrap();
    let mut s = Session::new();
    s.execute("file.open", json!({"name": "Stock.xlsx", "base64": base64_encode(&bytes)})).unwrap();
    // A1 and B1 both show Normal, but only A1 holds a cell.
    s.execute("selection.set", json!({"range": "A1:B1"})).unwrap();
    s.execute("edit.formatPainter", json!({})).unwrap();
    s.execute("pageLayout.theme", json!({"minorFont": format!("{prefix}y")})).unwrap();
    s.execute("edit.formatPainter", json!({"apply": "A2"})).unwrap();
    let back = reopen(&s);
    let wb = &back.doc().unwrap().wb;
    let sheet = wb.active().unwrap();
    assert!(!wb.styles.get(sheet.style_id(CellRef::new(1, 0))).font.minor);
    assert!(sheet.cell(CellRef::new(1, 1)).is_none());
}

#[test]
fn derived_body_font_keeps_minor_scheme() {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("home.bold", json!({"range": "A1"})).unwrap();
    session.execute("home.fontSize", json!({"range": "B1", "size": 14})).unwrap();
    let xml = styles_xml(&session);
    let fonts = xml.split("<fonts").nth(1).unwrap().split("</fonts>").next().unwrap();
    let fonts: Vec<&str> = fonts.split("<font>").skip(1).collect();
    assert!(fonts.len() >= 3, "{xml}");
    for f in &fonts {
        assert!(f.contains("<scheme val=\"minor\"/>"), "every body-font font follows the theme: {f}");
    }
}
