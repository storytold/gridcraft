//! Legacy XLSX notes keep their box and formatted text through open and save.

use std::io::Read;

use gridcraft_core::CellRef;
use gridcraft_model::{Comment, NoteBox, NoteCorner, NotePrintMode, Orientation, Workbook};

use super::minimal;
use crate::package::Package;
use crate::{read_xlsx, write_xlsx};

const RELS: &str = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="../comments1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/vmlDrawing" Target="../drawings/vmlDrawing1.vml"/></Relationships>"#;
const COMMENTS: &str = r#"<?xml version="1.0"?><comments xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><authors><author>A</author></authors><commentList><comment ref="B2" authorId="0"><text><t>note</t></text></comment></commentList></comments>"#;
const FORMATTED_COMMENTS: &str = concat!(
    r#"<comments xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><authors><author>A</author></authors>"#,
    r#"<commentList><comment ref="B2" authorId="0"><text><r><t xml:space="preserve">A:&#10;</t></r>"#,
    r#"<r><rPr><b/><sz val="9"/><color rgb="FFFF0000"/><rFont val="Tahoma"/><family val="2"/></rPr>"#,
    r#"<t xml:space="preserve">Warning: </t></r>"#,
    r#"<r><rPr><i/><sz val="14"/><rFont val="Arial"/><family val="2"/></rPr><t>check &amp; &lt;this&gt;</t></r>"#,
    r#"</text></comment></commentList></comments>"#,
);
/// The issue's note on B2: Excel's box over B1, 224.25 x 89.25 pt.
const VML: &str = r##"<xml xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:x="urn:schemas-microsoft-com:office:excel"><o:shapelayout v:ext="edit"><o:idmap v:ext="edit" data="1"/></o:shapelayout><v:shape id="_x0000_s1025" type="#_x0000_t202" style="position:absolute;margin-left:66pt;margin-top:2.25pt;width:224.25pt;height:89.25pt;z-index:1;visibility:hidden" fillcolor="#ffffe1" o:insetmode="auto"><v:textbox><div>note</div></v:textbox><x:ClientData ObjectType="Note"><x:MoveWithCells/><x:SizeWithCells/><x:Anchor>
    1, 10, 0, 2, 5, 32, 5, 8</x:Anchor><x:AutoFill>False</x:AutoFill><x:Row>1</x:Row><x:Column>1</x:Column></x:ClientData></v:shape></xml>"##;

fn package() -> Vec<u8> {
    package_with_comments(COMMENTS)
}

fn package_with_comments(comments: &str) -> Vec<u8> {
    minimal(
        r#"<sheetData><row r="2"><c r="B2"><v>1</v></c></row></sheetData><legacyDrawing r:id="rId2"/>"#,
        &[("xl/worksheets/_rels/sheet1.xml.rels", RELS), ("xl/comments1.xml", comments), ("xl/drawings/vmlDrawing1.vml", VML)],
        "",
        "",
    )
}

fn written_comment(wb: &Workbook) -> crate::xml::El {
    let bytes = write_xlsx(wb).unwrap();
    let mut pkg = Package::open(&bytes).unwrap();
    let root = pkg.read_xml("xl/comments1.xml").unwrap().unwrap();
    root.child("commentList").unwrap().child("comment").unwrap().clone()
}

#[test]
fn formatted_runs_move_with_a_note_and_survive_save() {
    let (mut wb, _) = read_xlsx(&package_with_comments(FORMATTED_COMMENTS)).unwrap();
    let sheet = wb.sheet_mut(0).unwrap();
    let note = sheet.comments.remove(&b2()).unwrap();
    assert_eq!(note.text, "Warning: check & <this>");
    sheet.comments.insert(CellRef::new(2, 2), note);
    sheet.set_value(CellRef::new(0, 0), gridcraft_core::Value::Number(42.0));

    let written = written_comment(&wb);
    assert_eq!(written.attr("ref"), Some("C3"));
    let runs = written.child("text").unwrap().kids("r").collect::<Vec<_>>();
    assert_eq!(runs.len(), 3);
    assert_eq!(runs[0].child("t").unwrap().text, "A:\n");
    let bold = runs[1].child("rPr").unwrap();
    assert!(bold.child("b").is_some());
    assert_eq!(bold.child("sz").unwrap().attr("val"), Some("9"));
    assert_eq!(bold.child("rFont").unwrap().attr("val"), Some("Tahoma"));
    assert_eq!(bold.child("family").unwrap().attr("val"), Some("2"));
    assert_eq!(bold.child("color").unwrap().attr("rgb"), Some("FFFF0000"));
    assert_eq!(runs[1].child("t").unwrap().text, "Warning: ");
    let italic = runs[2].child("rPr").unwrap();
    assert!(italic.child("i").is_some());
    assert_eq!(italic.child("sz").unwrap().attr("val"), Some("14"));
    assert_eq!(italic.child("rFont").unwrap().attr("val"), Some("Arial"));
    assert_eq!(italic.child("family").unwrap().attr("val"), Some("2"));
    assert_eq!(runs[2].child("t").unwrap().text, "check & <this>");

    let (reopened, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    assert_eq!(reopened.sheet(0).unwrap().comments[&CellRef::new(2, 2)].text, "Warning: check & <this>");
}

#[test]
fn edited_notes_and_replies_do_not_reuse_old_formatting() {
    let original = "Warning: check & <this>";
    for (author, text, reply, expected) in [
        ("A", "Edited <text>", None, "Edited <text>"),
        ("B", original, None, original),
        ("A", original, Some("Reply"), "A:\nWarning: check & <this>\nB: Reply"),
    ] {
        let (mut wb, _) = read_xlsx(&package_with_comments(FORMATTED_COMMENTS)).unwrap();
        let note = wb.sheet_mut(0).unwrap().comments.get_mut(&b2()).unwrap();
        note.author = author.into();
        note.text = text.into();
        if let Some(reply) = reply {
            note.replies.push(("B".into(), reply.into()));
        }
        let written = written_comment(&wb);
        let run = written.child("text").unwrap().child("r").unwrap();
        assert!(run.child("rPr").is_none());
        assert_eq!(run.child("t").unwrap().text, expected);
        let (reopened, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
        assert_eq!(reopened.sheet(0).unwrap().comments[&b2()].author, author);
        assert_eq!(reopened.sheet(0).unwrap().comments[&b2()].text, expected.strip_prefix("A:\n").unwrap_or(expected));
    }
}

#[test]
fn mixed_direct_text_and_runs_do_not_drop_note_text() {
    let comments = FORMATTED_COMMENTS.replacen("<text>", "<text><t xml:space=\"preserve\">Leading </t>", 1);
    let (wb, _) = read_xlsx(&package_with_comments(&comments)).unwrap();
    let expected = "Leading A:\nWarning: check & <this>";
    assert_eq!(wb.sheet(0).unwrap().comments[&b2()].text, expected);
    let written = written_comment(&wb);
    let text = written.child("text").unwrap().child("r").unwrap().child("t").unwrap();
    assert_eq!(text.text, expected);
}

#[test]
fn mixed_note_fallback_preserves_literal_xstring_escapes() {
    let comments = COMMENTS.replace("<text><t>note</t></text>", "<text><t>A:</t><r><t>_x005F_x0041_</t></r></text>");
    let (wb, _) = read_xlsx(&package_with_comments(&comments)).unwrap();
    let note = &wb.sheet(0).unwrap().comments[&b2()];
    assert_eq!(note.text, "_x0041_");
    assert_eq!(note.legacy_note_body(), "A:_x0041_");
    let (reopened, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    let note = &reopened.sheet(0).unwrap().comments[&b2()];
    assert_eq!(note.text, "_x0041_");
    assert_eq!(note.legacy_note_body(), "A:_x0041_");
}

/// The written VML part (GridCraft writes one per sheet with notes).
fn written_vml(bytes: &[u8]) -> String {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let name = (0..z.len()).map(|i| z.by_index(i).unwrap().name().unwrap().to_string()).find(|n| n.ends_with(".vml")).expect("a VML part");
    let mut s = String::new();
    z.by_name(&name).unwrap().read_to_string(&mut s).unwrap();
    s
}

fn b2() -> CellRef {
    CellRef::new(1, 1)
}

#[test]
fn a_notes_box_is_read_relative_to_its_cell() {
    let (wb, _) = read_xlsx(&package()).unwrap();
    let c = &wb.sheets[0].comments[&b2()];
    assert_eq!(
        c.note_box,
        Some(NoteBox {
            from: NoteCorner { col: 0, col_px: 10, row: -1, row_px: 2 },
            to: NoteCorner { col: 4, col_px: 32, row: 4, row_px: 8 },
            size_pt: Some((224.25, 89.25)),
        })
    );
}

#[test]
fn an_unedited_notes_box_is_saved_where_and_as_big_as_it_was() {
    let (wb, _) = read_xlsx(&package()).unwrap();
    let vml = written_vml(&write_xlsx(&wb).unwrap());
    assert!(vml.contains("<x:Anchor>1, 10, 0, 2, 5, 32, 5, 8</x:Anchor>"), "{vml}");
    assert!(vml.contains("width:224.25pt;height:89.25pt"), "{vml}");
    // and once more through GridCraft's own output
    let (wb2, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    assert_eq!(wb2.sheets[0].comments[&b2()].note_box, wb.sheets[0].comments[&b2()].note_box);
}

#[test]
fn legacy_note_print_modes_survive_xlsx_save_and_reopen() {
    let visible = CellRef::new(3, 2);
    let thread = CellRef::new(4, 4);
    for (mode, expected) in [
        (Some("none"), Some(NotePrintMode::None)),
        (Some("asDisplayed"), Some(NotePrintMode::AsDisplayed)),
        (Some("atEnd"), Some(NotePrintMode::AtEnd)),
        (None, None),
        (Some("unsupported"), None),
    ] {
        let attribute = mode.map_or_else(String::new, |mode| format!(r#" cellComments="{mode}""#));
        let body = format!(
            r#"<sheetData><row r="2"><c r="B2"><v>1</v></c></row></sheetData><pageSetup paperSize="9" orientation="landscape" scale="93"{attribute}/><legacyDrawing r:id="rId2"/>"#,
        );
        let raw = minimal(
            &body,
            &[("xl/worksheets/_rels/sheet1.xml.rels", RELS), ("xl/comments1.xml", COMMENTS), ("xl/drawings/vmlDrawing1.vml", VML)],
            "",
            "",
        );
        let (mut wb, _) = read_xlsx(&raw).unwrap();
        let sheet = wb.sheet_mut(0).unwrap();
        assert_eq!(sheet.print.note_print_mode, expected);
        let hidden = sheet.comments[&b2()].clone();
        assert!(!hidden.visible);
        sheet.comments.insert(visible, Comment { text: "visible note".into(), visible: true, ..hidden.clone() });
        sheet.comments.insert(thread, Comment { text: "modern comment".into(), threaded: true, note_box: None, ..hidden.clone() });

        let saved = write_xlsx(&wb).unwrap();
        let mut package = crate::package::Package::open(&saved).unwrap();
        let xml = String::from_utf8(package.read("xl/worksheets/sheet1.xml").unwrap().unwrap()).unwrap();
        assert_eq!(xml.contains("cellComments="), expected.is_some(), "{xml}");
        if let Some(mode) = mode.filter(|_| expected.is_some()) {
            assert!(xml.contains(&format!(r#"cellComments="{mode}""#)), "{xml}");
        }
        let (reopened, _) = read_xlsx(&saved).unwrap();
        let sheet = reopened.sheet(0).unwrap();
        assert_eq!(sheet.print.note_print_mode, expected);
        assert_eq!((sheet.print.paper.as_str(), sheet.print.orientation, sheet.print.scale), ("A4", Orientation::Landscape, 93));
        assert_eq!(sheet.comments[&b2()], hidden);
        assert!(sheet.comments[&visible].visible && !sheet.comments[&visible].threaded);
        assert_eq!(sheet.comments[&visible].text, "visible note");
        assert!(sheet.comments[&thread].threaded);
        assert_eq!(sheet.comments[&thread].text, "modern comment");
    }
}

#[test]
fn a_notes_box_moves_with_its_note() {
    // A row and a column inserted before the note move it to C3; its box follows it.
    let (mut wb, _) = read_xlsx(&package()).unwrap();
    let s = wb.sheet_mut(0).unwrap();
    let c = s.comments.remove(&b2()).unwrap();
    s.comments.insert(CellRef::new(2, 2), c);
    let vml = written_vml(&write_xlsx(&wb).unwrap());
    assert!(vml.contains("<x:Anchor>2, 10, 1, 2, 6, 32, 6, 8</x:Anchor>"), "{vml}");
}

#[test]
fn a_box_that_would_start_before_the_sheet_is_clamped_to_it() {
    // The B2 note's box starts one row above it; moved to A1 that row doesn't exist.
    let (mut wb, _) = read_xlsx(&package()).unwrap();
    let s = wb.sheet_mut(0).unwrap();
    let c = s.comments.remove(&b2()).unwrap();
    s.comments.insert(CellRef::new(0, 0), c);
    let vml = written_vml(&write_xlsx(&wb).unwrap());
    assert!(vml.contains("<x:Anchor>0, 10, 0, 2, 4, 32, 4, 8</x:Anchor>"), "{vml}");
}

#[test]
fn a_new_note_gets_the_default_box() {
    let mut wb = Workbook::new();
    let note = Comment {
        uid: Default::default(),
        author: "A".into(),
        text: "t".into(),
        replies: vec![],
        other_threads: vec![],
        threaded: false,
        resolved: false,
        visible: false,
        dates: vec![],
        note_box: None,
        preserved_note_text: None,
    };
    wb.sheet_mut(0).unwrap().comments.insert(b2(), note);
    let vml = written_vml(&write_xlsx(&wb).unwrap());
    assert!(vml.contains("<x:Anchor>2, 15, 1, 2, 4, 15, 5, 16</x:Anchor>") && vml.contains("width:108pt;height:59.25pt"), "{vml}");
}

#[test]
fn a_damaged_anchor_is_ignored() {
    for anchor in ["1, 10, 0", "1, x, 0, 2, 5, 32, 5, 8", "-1, 10, 0, 2, 5, 32, 5, 8", "99999999999, 0, 0, 0, 0, 0, 0, 0"] {
        let vml = VML.replace("\n    1, 10, 0, 2, 5, 32, 5, 8", anchor);
        let bytes = minimal(
            r#"<sheetData/><legacyDrawing r:id="rId2"/>"#,
            &[("xl/worksheets/_rels/sheet1.xml.rels", RELS), ("xl/comments1.xml", COMMENTS), ("xl/drawings/vmlDrawing1.vml", &vml)],
            "",
            "",
        );
        let (wb, _) = read_xlsx(&bytes).unwrap();
        assert_eq!(wb.sheets[0].comments[&b2()].note_box, None, "{anchor}");
    }
}
