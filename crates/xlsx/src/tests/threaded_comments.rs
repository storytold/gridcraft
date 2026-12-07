use std::collections::{BTreeMap, BTreeSet};

use gridcraft_core::CellRef;
use gridcraft_model::{Comment, Workbook};

use crate::package::Package;
use crate::write::{NS_THREADED, REL_PERSON, REL_THREADED_COMMENT};
use crate::{read_xlsx, write_xlsx};

const A: &str = "{00000000-0000-4000-8001-000000000001}";
const A_REPLY: &str = "{2A793F00-3871-4A18-9417-F566C05D1399}";
const A_REPLY_PARENT: &str = "{2a793f00-3871-4a18-9417-f566c05d1399}";
const A_NESTED: &str = "{2A793F00-3871-4A18-9417-F566C05D139A}";
const B: &str = "{2A793F00-3871-4A18-9417-F566C05D139B}";
const B_REPLY: &str = "{2A793F00-3871-4A18-9417-F566C05D139C}";
const C: &str = "{2A793F00-3871-4A18-9417-F566C05D139D}";
const D: &str = "{2A793F00-3871-4A18-9417-F566C05D139E}";
const P: &str = "{00000000-0000-4000-8002-000000000001}";
const Q: &str = "{26FBC572-3455-42A9-9C6C-53E6899CB65B}";
const Q_REF: &str = "{26fbc572-3455-42a9-9c6c-53e6899cb65b}";
const DATE: &str = "2026-11-10T14:23:00.336Z";
const AT: CellRef = CellRef::new(1, 1);

fn imported() -> Workbook {
    let threads = format!(
        r#"<ThreadedComments xmlns="{NS_THREADED}">
<threadedComment id="{A_NESTED}" parentId="{A_REPLY_PARENT}" done="1" personId="{P}"><text>nested</text></threadedComment>
<threadedComment ref="B2" id="{B_REPLY}" parentId="{B}" personId="{Q_REF}" dT="{DATE}"><text>reply to second</text></threadedComment>
<threadedComment ref="B2" id="{A}" personId="{P}" dT="{DATE}" done="1"><text>first &amp; oldest</text></threadedComment>
<threadedComment ref="B2" id="{B}" personId="{Q}"><text>second</text></threadedComment>
<threadedComment ref="B2" id="{C}" personId="{P}" done="0"><text>third_x000D_
line 2</text></threadedComment>
<threadedComment ref="B2" id="{D}" personId="{Q}" done="true"><text>fourth</text></threadedComment>
<threadedComment ref="B2" id="{A_REPLY}" parentId="{A}" personId="{Q}"><text>reply to first</text></threadedComment>
</ThreadedComments>"#
    );
    // Two people with the same display name must not collapse into a single person record.
    let people = format!(
        r#"<personList xmlns="{NS_THREADED}"><person id="{P}" displayName="Same name" userId="office-one" providerId="AD"/><person id="{Q}" displayName="Same name" userId="office-two" providerId="None"/></personList>"#
    );
    let book_rels = format!(r#"<Relationship Id="rId2" Type="{REL_PERSON}" Target="persons/person.xml"/>"#);
    let sheet_rels = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL_THREADED_COMMENT}" Target="../threadedComments/threadedComment1.xml"/></Relationships>"#
    );
    let source = super::minimal(
        "<sheetData/>",
        &[
            ("xl/worksheets/_rels/sheet1.xml.rels", &sheet_rels),
            ("xl/threadedComments/threadedComment1.xml", &threads),
            ("xl/persons/person.xml", &people),
        ],
        &book_rels,
        "",
    );
    read_xlsx(&source).unwrap().0
}

#[test]
fn every_thread_identity_and_exact_parent_survive_two_xlsx_saves() {
    let mut wb = imported();
    let cell = &wb.sheets[0].comments[&AT];
    assert_eq!(
        cell.iter().map(|c| (c.text.as_str(), c.resolved)).collect::<Vec<_>>(),
        [("first & oldest", true), ("second", false), ("third\r\nline 2", false), ("fourth", true),]
    );
    assert_eq!(cell.primary.replies.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(), ["reply to first", "nested"]);
    assert_eq!(cell.get(1).unwrap().replies[0].1, "reply to second");
    let sh = wb.sheet_mut(0).unwrap();
    sh.comments.get_mut(&AT).unwrap().get_mut(1).unwrap().text = "second, edited".into();
    let original = sh.comments[&AT].clone();

    for _ in 0..2 {
        let bytes = write_xlsx(&wb).unwrap();
        let mut pkg = Package::open(&bytes).unwrap();
        let threads = pkg.read_xml("xl/threadedComments/threadedComment1.xml").unwrap().unwrap();
        let entries: BTreeMap<_, _> = threads.kids("threadedComment").map(|t| (t.attr("id").unwrap(), t)).collect();
        assert_eq!(threads.kids("threadedComment").count(), 7);
        for (id, parent, person, done, date, text) in [
            (A, None, P, Some(true), Some(DATE), "first & oldest"),
            (A_REPLY, Some(A), Q, None, None, "reply to first"),
            (A_NESTED, Some(A_REPLY_PARENT), P, Some(true), None, "nested"),
            (B, None, Q, None, None, "second, edited"),
            (B_REPLY, Some(B), Q_REF, None, Some(DATE), "reply to second"),
            (C, None, P, Some(false), None, "third_x000D_\nline 2"),
            (D, None, Q, Some(true), None, "fourth"),
        ] {
            let e = entries[id];
            assert_eq!(e.attr("ref"), Some("B2"));
            assert_eq!(e.attr("parentId"), parent);
            assert_eq!(e.attr("personId"), Some(person));
            assert_eq!(e.attr_bool("done"), done);
            assert_eq!(e.attr("dT"), date);
            assert_eq!(e.child("text").unwrap().text, text);
        }
        let people = pkg.read_xml("xl/persons/person.xml").unwrap().unwrap();
        let ids =
            people.kids("person").map(|p| (p.attr("id").unwrap(), p.attr("userId").unwrap(), p.attr("providerId").unwrap())).collect::<BTreeSet<_>>();
        assert_eq!(ids, BTreeSet::from([(P, "office-one", "AD"), (Q, "office-two", "None")]));

        let notes = pkg.read_xml("xl/comments1.xml").unwrap().unwrap();
        let author = notes.path(&["authors", "author"]).unwrap();
        assert_eq!(author.text, format!("tc={A}"));
        let notes: Vec<_> = notes.child("commentList").unwrap().kids("comment").collect();
        assert_eq!(notes.len(), 1, "one SpreadsheetML fallback note per cell");
        assert_eq!(notes[0].attr("ref"), Some("B2"));
        assert_eq!(notes[0].attr("uid"), Some(A));
        let fallback = &notes[0].path(&["text", "r", "t"]).unwrap().text;
        for text in ["first & oldest", "reply to first", "nested", "second, edited", "reply to second", "third", "fourth"] {
            assert!(fallback.contains(text), "legacy reader lost {text}");
        }
        let vml = pkg.read_xml("xl/drawings/vmlDrawing1.vml").unwrap().unwrap();
        let notes = vml.kids("shape").filter(|s| s.child("ClientData").and_then(|c| c.attr("ObjectType")) == Some("Note"));
        assert_eq!(notes.count(), 1, "one legacy note shape per cell");
        let (reopened, report) = read_xlsx(&bytes).unwrap();
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert_eq!(reopened.sheets[0].comments[&AT], original);
        wb = reopened;
    }
}

#[test]
fn generated_ids_do_not_steal_imported_ids_and_copies_keep_their_own_parent_links() {
    let mut wb = imported();
    let sh = wb.sheet_mut(0).unwrap();
    let new_cell = CellRef::new(0, 0);
    let copy_cell = CellRef::new(2, 2);
    sh.comments.insert(new_cell, Comment { author: "New person".into(), text: "New root".into(), threaded: true, ..Default::default() }.into());
    sh.comments.insert(copy_cell, sh.comments[&AT].clone());
    let (out, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    let sheet = &out.sheets[0];
    let id = |e: &gridcraft_model::ThreadEntry| e.id.clone().unwrap();
    let fresh = sheet.comments[&new_cell].primary.thread_entries[0].as_ref().unwrap();
    assert_ne!(id(fresh), A);
    assert_ne!(fresh.person.as_ref().unwrap().id, P);
    assert_eq!(sheet.comments[&AT], wb.sheets[0].comments[&AT]);
    let original = &sheet.comments[&AT].primary;
    let copy = &sheet.comments[&copy_cell].primary;
    assert_eq!(copy.replies, original.replies);
    let copy_entries: Vec<_> = copy.thread_entries.iter().flatten().collect();
    let original_entries: Vec<_> = original.thread_entries.iter().flatten().collect();
    for (source, duplicate) in original_entries.into_iter().zip(&copy_entries) {
        assert_ne!(id(source), id(duplicate));
    }
    assert_eq!(copy_entries[1].parent_id, copy_entries[0].id);
    assert_eq!(copy_entries[2].parent_id, copy_entries[1].id);
}
