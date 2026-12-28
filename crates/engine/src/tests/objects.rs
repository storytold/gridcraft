//! Floating objects of every kind: found, moved, listed, stacked and deleted by `{kind, id}`.

use gridcraft_core::CellRef;
use gridcraft_model::{Anchor, AnchorMode, ObjKind, ObjRef, Sheet};
use serde_json::json;

use super::s;
use crate::Session;

fn at(a: &str) -> CellRef {
    CellRef::parse(a).unwrap()
}

fn sheet(s: &Session, i: usize) -> &Sheet {
    s.doc().unwrap().wb.sheet(i).unwrap()
}

fn id_of(v: &serde_json::Value, key: &str) -> u32 {
    v[key].as_u64().unwrap() as u32
}

/// A table with one object of each kind on the first sheet: a chart, a picture, a shape, a
/// slicer, an equation and a form control, in `ObjKind::ALL` order.
fn every_kind(s: &mut Session) -> [ObjRef; 6] {
    s.execute("range.setValues", json!({"range": "A1", "values": [["Region", "Qty"], ["East", 3], ["West", 5], ["East", 2], ["North", 8]]})).unwrap();
    s.execute("insert.table", json!({"range": "A1:B5", "name": "Sales"})).unwrap();
    let chart = id_of(&s.execute("insert.chart", json!({"range": "B1:B5", "type": "column", "at": "D2"})).unwrap(), "chart");
    let image = super::add_image(s, "D18", AnchorMode::MoveAndSize);
    let shape = id_of(&s.execute("insert.shape", json!({"kind": "ellipse", "at": "H18"})).unwrap(), "shape");
    s.execute("selection.set", json!({"cell": "A2"})).unwrap();
    let slicer = id_of(&s.execute("insert.slicer", json!({"column": "Region", "at": "L2"})).unwrap(), "slicer");
    let equation = id_of(&s.execute("insert.equation", json!({"latex": "x^2", "cell": "L18"})).unwrap(), "equation");
    let control = id_of(&s.execute("insert.slider", json!({"at": "P18", "link": "$B$7"})).unwrap(), "control");
    [
        ObjRef::new(ObjKind::Chart, chart),
        ObjRef::new(ObjKind::Image, image),
        ObjRef::new(ObjKind::Shape, shape),
        ObjRef::new(ObjKind::Slicer, slicer),
        ObjRef::new(ObjKind::Equation, equation),
        ObjRef::new(ObjKind::Control, control),
    ]
}

#[test]
fn every_kind_is_found_moved_and_deleted_by_kind_and_id() {
    let mut s = s();
    let objs = every_kind(&mut s);
    for o in objs {
        assert_eq!(sheet(&s, 0).object_ref(o.id), Some(o), "the id finds its kind");
        assert_eq!(ObjKind::parse(o.kind.name()), Some(o.kind));
        s.execute("object.move", json!({"kind": o.kind.name(), "id": o.id, "at": "M20", "width": 50, "height": 30})).unwrap();
        let a = sheet(&s, 0).object_anchor(o).unwrap();
        assert_eq!((a.cell, a.width, a.height), (at("M20"), 50.0, 30.0));
        s.execute("object.setAnchorMode", json!({"kind": o.kind.name(), "id": o.id, "mode": "absolute"})).unwrap();
        assert_eq!(sheet(&s, 0).object_anchor(o).unwrap().mode, AnchorMode::Absolute);
    }
    // An equation is a shape too; a plain shape is not an equation.
    assert!(sheet(&s, 0).has_object(ObjRef::new(ObjKind::Shape, objs[4].id)));
    assert!(s.execute("object.delete", json!({"kind": "equation", "id": objs[2].id})).is_err());
    // A kind that does not match the id, an unknown id or kind, and a missing kind are refused.
    assert!(s.execute("object.delete", json!({"kind": "slicer", "id": objs[0].id})).is_err());
    assert!(s.execute("object.delete", json!({"kind": "chart", "id": 9999})).is_err());
    assert!(s.execute("object.delete", json!({"kind": "widget", "id": objs[0].id})).is_err());
    assert!(s.execute("object.delete", json!({"id": objs[0].id})).is_err(), "kind is required");
    for (n, o) in objs.into_iter().enumerate() {
        let out = s.execute("object.delete", json!({"kind": o.kind.name(), "id": o.id})).unwrap();
        assert_eq!(out["deleted"], json!({"kind": o.kind.name(), "id": o.id}));
        assert!(!sheet(&s, 0).has_object(o));
        for later in &objs[n + 1..] {
            assert!(sheet(&s, 0).has_object(*later), "deleting {o:?} leaves {later:?}");
        }
    }
    // One undo step per delete brings the control, deleted last, back.
    s.execute("edit.undo", json!({})).unwrap();
    assert!(sheet(&s, 0).has_object(objs[5]));
}

#[test]
fn selection_pane_lists_and_stacks_slicers() {
    let mut s = s();
    let objs = every_kind(&mut s);
    let second = id_of(&s.execute("insert.slicer", json!({"column": "Qty", "at": "P2"})).unwrap(), "slicer");
    let list = s.execute("arrange.selectionPane", json!({})).unwrap();
    let items = list.as_array().unwrap();
    let kinds: Vec<&str> = items.iter().map(|o| o["kind"].as_str().unwrap()).collect();
    for k in ObjKind::ALL {
        assert!(kinds.contains(&k.name()), "{k:?} listed in {kinds:?}");
    }
    assert_eq!(kinds.last(), Some(&"control"), "form controls stack on top");
    assert_eq!(kinds.get(kinds.len() - 2), Some(&"slicer"), "slicers stack above charts, pictures and shapes");
    let names: Vec<&str> = items.iter().map(|o| o["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"Region") && names.contains(&"Qty"), "{names:?}");
    assert!(names.contains(&format!("Slider {}", objs[5].id).as_str()), "{names:?}");
    assert_eq!(sheet(&s, 0).slicers.first().map(|c| c.id), Some(objs[3].id));
    s.execute("arrange.sendBackward", json!({"kind": "slicer", "id": second, "toBack": true})).unwrap();
    assert_eq!(sheet(&s, 0).slicers.first().map(|c| c.id), Some(second));
}

#[test]
fn hostile_object_params_are_refused() {
    let mut s = s();
    let objs = every_kind(&mut s);
    for p in [
        json!({}),
        json!({"kind": "chart"}),
        json!({"kind": "chart", "id": -1}),
        json!({"kind": "chart", "id": u64::MAX}),
        json!({"kind": 7, "id": objs[0].id}),
        json!({"kind": null, "id": objs[0].id}),
    ] {
        for cmd in ["object.delete", "object.move", "object.setAnchorMode"] {
            assert!(s.execute(cmd, p.clone()).is_err(), "{cmd} {p}");
        }
    }
    let o = objs[3];
    s.execute("object.move", json!({"kind": o.kind.name(), "id": o.id, "dx": 1e300, "dy": -1e300, "width": 1e300, "height": -5})).unwrap();
    let a = sheet(&s, 0).object_anchor(o).unwrap();
    assert!(a.dx.is_finite() && a.dy.is_finite() && a.width <= 10000.0 && a.height >= 0.0, "{a:?}");
}

fn cell_of(s: &Session, o: ObjRef) -> String {
    sheet(s, 0).object_anchor(o).unwrap().cell.a1()
}

#[test]
fn every_kind_follows_row_and_column_edits_and_sorts() {
    let mut s = s();
    let objs = every_kind(&mut s);
    // Anchors: chart D2, picture D18, shape H18, slicer L2, equation L18, slider P18.
    s.execute("object.setAnchorMode", json!({"kind": "shape", "id": objs[2].id, "mode": "absolute"})).unwrap();
    let cells = |s: &Session| objs.map(|o| cell_of(s, o));
    assert_eq!(cells(&s), ["D2", "D18", "H18", "L2", "L18", "P18"]);
    s.execute("home.insertRows", json!({"rows": "10:11"})).unwrap();
    assert_eq!(cells(&s), ["D2", "D20", "H18", "L2", "L20", "P20"], "rows inserted above move the objects below them; an absolute shape stays");
    s.execute("home.insertColumns", json!({"cols": "C:C"})).unwrap();
    assert_eq!(cells(&s), ["E2", "E20", "H18", "M2", "M20", "Q20"]);
    s.execute("home.deleteColumns", json!({"cols": "C:C"})).unwrap();
    s.execute("home.deleteRows", json!({"rows": "10:11"})).unwrap();
    assert_eq!(cells(&s), ["D2", "D18", "H18", "L2", "L18", "P18"]);
    // Sorting moves a picture anchored inside the sorted block with its row.
    s.execute("range.setValues", json!({"range": "T1", "values": [["k"], [3], [1], [2]]})).unwrap();
    let pic = ObjRef::new(ObjKind::Image, super::add_image(&mut s, "T2", AnchorMode::MoveAndSize));
    s.execute("selection.set", json!({"range": "T1:T4"})).unwrap();
    s.execute("data.sortAscending", json!({"header": true, "column": "T"})).unwrap();
    assert_eq!(cell_of(&s, pic), "T4", "the row holding 3 sorts last");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(cell_of(&s, pic), "T2");
}

/// A picture at `cell` with anchor `mode`, offset `(dx, dy)` and size `(width, height)`, added
/// straight to the model like `add_image`, so a sort that follows is the only step to undo.
fn picture(s: &mut Session, cell: &str, mode: AnchorMode, dx: f32, dy: f32, width: f32, height: f32) -> ObjRef {
    let id = super::add_image(s, cell, mode);
    let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    if let Some(img) = wb.sheet_mut(0).unwrap().images.iter_mut().find(|i| i.id == id) {
        img.anchor = Anchor { dx, dy, width, height, ..img.anchor };
    }
    ObjRef::new(ObjKind::Image, id)
}

/// The anchor of `o` as (cell, dx, dy, width, height).
fn anchor_of(s: &Session, o: ObjRef) -> (String, f32, f32, f32, f32) {
    let a = sheet(s, 0).object_anchor(o).unwrap();
    (a.cell.a1(), a.dx, a.dy, a.width, a.height)
}

/// Sorting rows under a picture follows its anchor mode, as Excel's "Move and size with cells",
/// "Move but don't size with cells" and "Don't move or size with cells" do.
#[test]
fn sorting_rows_under_a_picture_follows_its_anchor_mode() {
    let mut s = s();
    // Rows 2..5 hold 3, 1, 4, 2; sorted ascending they read 1, 2, 3, 4, so row 2 moves to row 4,
    // row 3 to row 2, row 4 to row 5 and row 5 to row 3. Default rows are 20 pt tall.
    s.execute("range.setValues", json!({"range": "A1", "values": [["k"], [3], [1], [4], [2]]})).unwrap();
    // Three pictures inside one row each (3 pt down, 12 pt tall), one per anchor mode.
    let sized = picture(&mut s, "A2", AnchorMode::MoveAndSize, 5.0, 3.0, 30.0, 12.0);
    let moved = picture(&mut s, "A3", AnchorMode::MoveOnly, 5.0, 3.0, 30.0, 12.0);
    let pinned = picture(&mut s, "A4", AnchorMode::Absolute, 5.0, 3.0, 30.0, 12.0);
    // A "move and size" picture spanning rows 2 and 3: its top is 10 pt into row 2 (y 30) and
    // its bottom 15 pt into row 3 (y 55). The sort puts row 3 above row 2.
    let tall = picture(&mut s, "A2", AnchorMode::MoveAndSize, 5.0, 10.0, 30.0, 25.0);
    let before: Vec<_> = [sized, moved, pinned, tall].iter().map(|&o| anchor_of(&s, o)).collect();
    s.execute("selection.set", json!({"range": "A1:A5"})).unwrap();
    s.execute("data.sortAscending", json!({"header": true, "column": "A"})).unwrap();
    assert_eq!(
        anchor_of(&s, sized),
        ("A4".into(), 5.0, 3.0, 30.0, 12.0),
        "move and size: travels with row 2 to row 4, re-fitted to the same 20 pt row"
    );
    assert_eq!(anchor_of(&s, moved), ("A2".into(), 5.0, 3.0, 30.0, 12.0), "move only: travels with row 3 to row 2 at its own size");
    assert_eq!(anchor_of(&s, pinned), ("A4".into(), 5.0, 3.0, 30.0, 12.0), "absolute: stays while the cells move under it");
    // The tall picture's bottom row now sorts above its top row, so there is nothing to stretch
    // it between: it travels with its top-left row and keeps its size instead of collapsing.
    assert_eq!(anchor_of(&s, tall), ("A4".into(), 5.0, 10.0, 30.0, 25.0), "two rows swapped: moves with its top row at its old size");
    s.execute("edit.undo", json!({})).unwrap();
    let after: Vec<_> = [sized, moved, pinned, tall].iter().map(|&o| anchor_of(&s, o)).collect();
    assert_eq!(after, before, "undo restores every anchor");
}

/// A sort by columns follows the anchor mode the same way.
#[test]
fn sorting_columns_under_a_picture_follows_its_anchor_mode() {
    let mut s = s();
    // Row 10 holds a header in A and 3, 1, 2 in B..D; sorted ascending, column B moves to D,
    // C to B and D to C. Default columns are 64 pt wide.
    s.execute("range.setValues", json!({"range": "A10", "values": [["k", 3, 1, 2]]})).unwrap();
    let sized = picture(&mut s, "B10", AnchorMode::MoveAndSize, 5.0, 3.0, 30.0, 12.0);
    let moved = picture(&mut s, "C10", AnchorMode::MoveOnly, 5.0, 3.0, 30.0, 12.0);
    let pinned = picture(&mut s, "D10", AnchorMode::Absolute, 5.0, 3.0, 30.0, 12.0);
    // A "move and size" picture spanning columns B and C: from x 104 (40 pt into B) to x 154
    // (26 pt into C). The sort puts column C before column B.
    let wide = picture(&mut s, "B10", AnchorMode::MoveAndSize, 40.0, 3.0, 50.0, 12.0);
    let before: Vec<_> = [sized, moved, pinned, wide].iter().map(|&o| anchor_of(&s, o)).collect();
    s.execute("data.sort", json!({"range": "A10:D10", "header": true, "orientation": "columns", "keys": [{"row": 10}]})).unwrap();
    assert_eq!(anchor_of(&s, sized), ("D10".into(), 5.0, 3.0, 30.0, 12.0), "move and size: travels with column B to D at the same width");
    assert_eq!(anchor_of(&s, moved), ("B10".into(), 5.0, 3.0, 30.0, 12.0), "move only: travels with column C to B at its own size");
    assert_eq!(anchor_of(&s, pinned), ("D10".into(), 5.0, 3.0, 30.0, 12.0), "absolute: stays");
    assert_eq!(anchor_of(&s, wide), ("D10".into(), 40.0, 3.0, 50.0, 12.0), "two columns swapped: moves with its left column at its old size");
    s.execute("edit.undo", json!({})).unwrap();
    let after: Vec<_> = [sized, moved, pinned, wide].iter().map(|&o| anchor_of(&s, o)).collect();
    assert_eq!(after, before, "undo restores every anchor");
}

#[test]
fn slicers_follow_inserted_rows_like_other_objects() {
    let mut s = s();
    let objs = every_kind(&mut s);
    s.execute("home.insertRows", json!({"rows": "1:2"})).unwrap();
    assert_eq!(cell_of(&s, objs[3]), "L4");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(cell_of(&s, objs[3]), "L2");
}

#[test]
fn chart_series_follow_cut_moves_renames_and_sheet_deletes() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [[3], [5], [2], [8]]})).unwrap();
    let chart = id_of(&s.execute("insert.chart", json!({"range": "A1:A4", "type": "column"})).unwrap(), "chart");
    let values = |s: &Session| sheet(s, 0).charts.iter().find(|c| c.id == chart).map(|c| c.series[0].values.clone()).unwrap_or_default();
    s.execute("edit.cut", json!({"range": "A1:A4"})).unwrap();
    s.execute("edit.paste", json!({"at": "F2"})).unwrap();
    assert!(values(&s).contains("$F$2:$F$5"), "a cut-move takes the series with the cells: {}", values(&s));
    s.execute("home.insertSheet", json!({"name": "Other"})).unwrap();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1], [2], [3]]})).unwrap();
    s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb).sheet_mut(0).unwrap().charts[0].series[0].values = "Other!$A$1:$A$3".into();
    s.execute("sheet.rename", json!({"sheet": 1, "name": "Inputs"})).unwrap();
    assert_eq!(values(&s), "Inputs!$A$1:$A$3");
    s.execute("home.deleteSheet", json!({"sheet": 1})).unwrap();
    assert!(values(&s).contains("#REF!"), "a series into a deleted sheet becomes #REF!: {}", values(&s));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(values(&s), "Inputs!$A$1:$A$3");
}

/// A series name that is a bare word is a label, as a chart reads it: renaming a table of that
/// name leaves it be, while a series named by a defined name follows the name's rename.
#[test]
fn chart_series_names_follow_names_but_not_labels() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["v"], [5], [2]]})).unwrap();
    s.execute("insert.table", json!({"range": "A1:A3", "name": "Sales"})).unwrap();
    s.execute("formulas.defineName", json!({"name": "Title", "refersTo": "=Sheet1!$A$1"})).unwrap();
    let chart = id_of(&s.execute("insert.chart", json!({"range": "A2:A3", "type": "column"})).unwrap(), "chart");
    let set = |s: &mut Session, label: &str, named: &str| {
        let ch = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb).sheet_mut(0).unwrap().charts.iter_mut().find(|c| c.id == chart).unwrap();
        ch.series.truncate(1);
        let mut second = ch.series[0].clone();
        ch.series[0].name = Some(label.into());
        second.name = Some(named.into());
        ch.series.push(second);
    };
    let names = |s: &Session| -> Vec<String> {
        sheet(s, 0).charts.iter().find(|c| c.id == chart).map(|c| c.series.iter().filter_map(|se| se.name.clone()).collect()).unwrap_or_default()
    };
    // A name another sheet holds isn't one this chart sees.
    s.execute("home.insertSheet", json!({"name": "Two"})).unwrap();
    s.execute("formulas.defineName", json!({"name": "Sales", "refersTo": "=Two!$A$1", "scope": "Two"})).unwrap();
    set(&mut s, "Sales", "Title");
    s.execute("table.rename", json!({"table": "Sales", "name": "Revenue"})).unwrap();
    assert_eq!(names(&s), ["Sales", "Title"], "a label isn't the table");
    s.execute("formulas.defineName", json!({"name": "Heading", "refersTo": "=Sheet1!$A$1", "oldName": "Title"})).unwrap();
    assert_eq!(names(&s), ["Sales", "Heading"], "a defined name follows its rename");
    // A label shaped like a cell is a label too.
    set(&mut s, "Q1", "Sheet1!$A$1");
    s.execute("home.insertRows", json!({"rows": "1:1", "sheet": "Sheet1"})).unwrap();
    assert_eq!(names(&s), ["Q1", "Sheet1!$A$2"]);
}

/// A sheet may be named `#REF!`: a chart's source on it is not taken for one that's gone.
#[test]
fn a_chart_source_on_a_sheet_named_ref_error_is_kept() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [[3], [5]]})).unwrap();
    s.execute("insert.chart", json!({"range": "A1:A2", "type": "column"})).unwrap();
    s.execute("sheet.rename", json!({"sheet": 0, "name": "#REF!"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Other"})).unwrap();
    s.execute("sheet.rename", json!({"sheet": "Other", "name": "Else"})).unwrap();
    let source = sheet(&s, s.doc().unwrap().wb.sheet_index("#REF!").unwrap()).charts[0].source.clone();
    assert_eq!(source.as_deref(), Some("'#REF!'!A1:A2"));
}

#[test]
fn a_copied_sheet_gives_its_objects_fresh_ids() {
    let mut s = s();
    let objs = every_kind(&mut s);
    s.execute("sheet.move", json!({"sheet": 0, "to": 1, "copy": true})).unwrap();
    let wb = &s.doc().unwrap().wb;
    let ids_of = |sh: &Sheet| -> Vec<u32> {
        sh.charts
            .iter()
            .map(|c| c.id)
            .chain(sh.images.iter().map(|c| c.id))
            .chain(sh.shapes.iter().map(|c| c.id))
            .chain(sh.slicers.iter().map(|c| c.id))
            .chain(sh.controls.iter().map(|c| c.id))
            .collect()
    };
    let mut ids: Vec<u32> = wb.sheets.iter().flat_map(|sh| ids_of(sh)).collect();
    assert_eq!(ids.len(), 2 * objs.len());
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 2 * objs.len(), "every object id stays unique across the workbook");
    let copy = sheet(&s, 1);
    let mut kinds: Vec<&str> = ids_of(copy).into_iter().filter_map(|id| copy.object_ref(id)).map(|o| o.kind.name()).collect();
    let mut want: Vec<&str> = objs.iter().map(|o| o.kind.name()).collect();
    kinds.sort_unstable();
    want.sort_unstable();
    assert_eq!(kinds, want, "the copies keep their kinds");
    assert!(s.doc().unwrap().wb.next_object_id() > *ids.last().unwrap_or(&0));
}

#[test]
fn bubble_sizes_follow_edits_like_the_other_series_references() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1, 3, 10], [2, 5, 20], [3, 2, 30]]})).unwrap();
    let chart = id_of(&s.execute("insert.chart", json!({"range": "A1:B3", "type": "bubble"})).unwrap(), "chart");
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb).sheet_mut(0).unwrap().charts.iter_mut().find(|c| c.id == chart).unwrap().series[0]
        .bubble_sizes = Some("Sheet1!$C$1:$C$3".into());
    let sizes = |s: &Session| sheet(s, 0).charts.iter().find(|c| c.id == chart).and_then(|c| c.series[0].bubble_sizes.clone()).unwrap_or_default();
    s.execute("home.insertRows", json!({"rows": "1:1"})).unwrap();
    assert_eq!(sizes(&s), "Sheet1!$C$2:$C$4", "an inserted row moves the bubble sizes with their cells");
    s.execute("edit.cut", json!({"range": "C2:C4"})).unwrap();
    s.execute("edit.paste", json!({"at": "F2"})).unwrap();
    assert_eq!(sizes(&s), "Sheet1!$F$2:$F$4", "a cut-move takes the bubble sizes with the cells");
    s.execute("sheet.rename", json!({"sheet": 0, "name": "Data"})).unwrap();
    assert_eq!(sizes(&s), "Data!$F$2:$F$4", "a renamed sheet is renamed in the bubble sizes");
}

/// A file can carry an object with the largest id. New objects and a copied sheet's objects then
/// take free ids instead of the largest one again, so `{kind, id}` still names one object.
#[test]
fn object_ids_stay_unique_when_a_file_used_the_largest_id() {
    let mut s = s();
    let first = id_of(&s.execute("insert.shape", json!({"kind": "rectangle", "at": "B2"})).unwrap(), "shape");
    // The file's shape carries the largest id (set on the model, as a loaded file would).
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb).sheet_mut(0).unwrap().shapes.iter_mut().find(|o| o.id == first).unwrap().id = u32::MAX;
    let second = id_of(&s.execute("insert.shape", json!({"kind": "ellipse", "at": "D2"})).unwrap(), "shape");
    let third = id_of(&s.execute("insert.shape", json!({"kind": "triangle", "at": "F2"})).unwrap(), "shape");
    assert!(second != u32::MAX && third != u32::MAX && second != third, "new shapes take free ids, not the largest again: {second}, {third}");
    s.execute("sheet.move", json!({"sheet": 0, "to": 1, "copy": true})).unwrap();
    let wb = &s.doc().unwrap().wb;
    let mut ids: Vec<u32> = wb.sheets.iter().flat_map(|sh| sh.shapes.iter().map(|o| o.id)).collect();
    assert_eq!(ids.len(), 6);
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 6, "every shape id is distinct across both sheets");
}

/// A copied sheet's form controls take free ids like its other objects: a file's control can
/// carry the largest id, and the ids the copy asks for count the controls.
#[test]
fn a_copied_sheets_form_controls_take_free_ids_too() {
    let mut s = s();
    let slider = id_of(&s.execute("insert.slider", json!({"at": "B2", "link": "$A$1"})).unwrap(), "control");
    s.execute("insert.button", json!({"at": "B6"})).unwrap();
    s.execute("insert.shape", json!({"kind": "rectangle", "at": "D2"})).unwrap();
    // The file's slider carries the largest id (set on the model, as a loaded file would).
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb).sheet_mut(0).unwrap().controls.iter_mut().find(|o| o.id == slider).unwrap().id = u32::MAX;
    s.execute("sheet.move", json!({"sheet": 0, "to": 1, "copy": true})).unwrap();
    let wb = &s.doc().unwrap().wb;
    let mut ids: Vec<u32> = wb.sheets.iter().flat_map(|sh| sh.controls.iter().map(|o| o.id).chain(sh.shapes.iter().map(|o| o.id))).collect();
    assert_eq!(ids.len(), 6);
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 6, "every control and shape id is distinct across both sheets: {ids:?}");
    assert_eq!(ids.iter().filter(|&&i| i == u32::MAX).count(), 1, "only the file's slider keeps the largest id");
}

/// A file's anchors are not held to the 10,000 points `object.move` gives a new size. A picture
/// a file made 12,000 wide keeps that width when it is moved, shrinks by what a resize asks
/// (11,990 stays 11,990, no jump to 10,000) and never grows further; a dimension the file kept
/// within the limit is still capped there.
#[test]
fn an_oversized_imported_object_keeps_its_size_when_moved_and_shrinks_only_by_a_resize() {
    let mut s = s();
    let image = super::add_image(&mut s, "B2", AnchorMode::MoveOnly);
    // The file's picture is 12,000 by 300: set on the model, then written and read back as a file.
    {
        let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        let a = wb.sheet_mut(0).unwrap().object_anchor_mut(ObjRef::new(ObjKind::Image, image)).unwrap();
        a.width = 12_000.0;
        a.height = 300.0;
    }
    let saved = s.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
    s.execute("file.open", json!({"name": "wide.xlsx", "base64": saved["base64"]})).unwrap();
    let o = ObjRef::new(ObjKind::Image, sheet(&s, 0).images[0].id);
    let size = |s: &Session| {
        let a = sheet(s, 0).object_anchor(o).unwrap();
        (a.width.round(), a.height.round())
    };
    assert_eq!(size(&s), (12_000.0, 300.0), "the reader keeps the file's size");
    s.execute("object.move", json!({"kind": "image", "id": o.id, "at": "D5", "dx": 3, "dy": 4})).unwrap();
    let a = sheet(&s, 0).object_anchor(o).unwrap();
    assert_eq!((a.cell, a.dx, a.dy), (at("D5"), 3.0, 4.0));
    assert_eq!(size(&s), (12_000.0, 300.0), "a move without a size keeps the file's size");
    s.execute("object.move", json!({"kind": "image", "id": o.id, "width": 12_010})).unwrap();
    assert_eq!(size(&s), (12_000.0, 300.0), "the object does not grow past what the file gave");
    s.execute("object.move", json!({"kind": "image", "id": o.id, "width": 11_990})).unwrap();
    assert_eq!(size(&s), (11_990.0, 300.0), "a resize shrinks by what it asks, with no jump to 10,000");
    s.execute("object.move", json!({"kind": "image", "id": o.id, "width": 50_000, "height": 50_000})).unwrap();
    assert_eq!(size(&s), (11_990.0, 10_000.0), "hostile sizes are capped: at the current width, and at 10,000 for a height the file kept within it");
}

/// `chart.set` follows the same rule: the Format Chart pane's Size fields send the unchanged
/// dimension back with the edited one, so a chart a file made 12,000 wide keeps that width when
/// its height is edited, shrinks by what is asked and never grows further.
#[test]
fn chart_set_keeps_a_chart_size_a_file_made_larger_than_the_limit() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1], [2], [3]]})).unwrap();
    let chart = id_of(&s.execute("insert.chart", json!({"range": "A1:A3", "type": "column", "at": "C2"})).unwrap(), "chart");
    // The file's chart is 12,000 wide (set on the model, as a loaded file would).
    let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    wb.sheet_mut(0).unwrap().charts.iter_mut().find(|c| c.id == chart).unwrap().anchor.width = 12_000.0;
    let size = |s: &Session| {
        let c = sheet(s, 0).charts.iter().find(|c| c.id == chart).unwrap();
        (c.anchor.width, c.anchor.height)
    };
    s.execute("chart.set", json!({"chart": chart, "width": 12_000, "height": 250})).unwrap();
    assert_eq!(size(&s), (12_000.0, 250.0), "the unchanged width sent back with a new height stays");
    s.execute("chart.set", json!({"chart": chart, "width": 11_990})).unwrap();
    assert_eq!(size(&s), (11_990.0, 250.0), "a resize shrinks by what it asks");
    s.execute("chart.set", json!({"chart": chart, "width": 50_000, "height": 50_000})).unwrap();
    assert_eq!(size(&s), (11_990.0, 10_000.0), "hostile sizes are capped at the current width and at 10,000");
}

#[test]
fn arrange_and_align_match_a_shape_id_to_its_kind() {
    // `arrange.*` and `arrange.align` under `kind: "equation"` act on equations only: an
    // ordinary shape's id given as an equation is refused by `arrange` and left in place by
    // `align`, as `object.delete` refuses it. An equation is a shape too, so its id works under
    // `shape`, as for the other object commands; an unknown kind, and an id of no object of the
    // kind, are refused instead of acting on whatever shape has the id.
    let mut s = s();
    let objs = every_kind(&mut s);
    let (shape, equation) = (objs[2], objs[4]);
    let order = |s: &Session| -> Vec<u32> { sheet(s, 0).shapes.iter().map(|c| c.id).collect() };
    assert_eq!(order(&s), vec![shape.id, equation.id]);
    assert!(s.execute("arrange.bringForward", json!({"kind": "equation", "id": shape.id, "toFront": true})).is_err());
    assert_eq!(order(&s), vec![shape.id, equation.id], "the shape is not reordered as an equation");
    s.execute("arrange.sendBackward", json!({"kind": "equation", "id": equation.id, "toBack": true})).unwrap();
    assert_eq!(order(&s), vec![equation.id, shape.id]);
    s.execute("arrange.bringForward", json!({"kind": "shape", "id": equation.id, "toFront": true})).unwrap();
    assert_eq!(order(&s), vec![shape.id, equation.id], "an equation is a shape too");
    assert!(s.execute("arrange.bringForward", json!({"kind": "widget", "id": shape.id})).is_err());
    assert!(s.execute("arrange.bringForward", json!({"kind": "chart", "id": 9999})).is_err());
    assert!(s.execute("arrange.bringForward", json!({"kind": "shape", "id": objs[0].id})).is_err(), "a chart's id is not a shape");
    // Align: the shape's id given as an equation is refused and nothing moves; the two equations
    // line up on their own.
    let second = ObjRef::new(ObjKind::Equation, id_of(&s.execute("insert.equation", json!({"latex": "y", "cell": "B30"})).unwrap(), "equation"));
    let before = (anchor_of(&s, shape), anchor_of(&s, equation));
    assert!(s.execute("arrange.align", json!({"kind": "equation", "ids": [shape.id, equation.id, second.id], "align": "left"})).is_err());
    assert_eq!((anchor_of(&s, shape), anchor_of(&s, equation)), before, "nothing is aligned with a refused id");
    s.execute("arrange.align", json!({"kind": "equation", "ids": [equation.id, second.id], "align": "left"})).unwrap();
    let (a, b) = (sheet(&s, 0).object_anchor(equation).unwrap(), sheet(&s, 0).object_anchor(second).unwrap());
    assert_eq!((a.cell.col, a.dx), (b.cell.col, b.dx), "the equations line up");
    assert!(s.execute("arrange.align", json!({"kind": "widget", "ids": [shape.id, equation.id], "align": "left"})).is_err());
}

#[test]
fn arrange_refuses_a_kind_that_is_present_but_not_a_name() {
    // `kind` is `shape` only when the parameter is absent: `null`, a number or another non-name
    // is refused, so a shape's id is not reordered or aligned under it. The `object.*` commands
    // refuse the same values, their kind being required.
    let mut s = s();
    let objs = every_kind(&mut s);
    let (shape, equation) = (objs[2], objs[4]);
    let order = |s: &Session| -> Vec<u32> { sheet(s, 0).shapes.iter().map(|c| c.id).collect() };
    let before = (order(&s), anchor_of(&s, shape));
    for kind in [json!(null), json!(7), json!(["shape"]), json!({"kind": "shape"}), json!(true)] {
        assert!(s.execute("arrange.bringForward", json!({"kind": kind, "id": shape.id, "toFront": true})).is_err(), "{kind}");
        assert!(s.execute("arrange.align", json!({"kind": kind, "ids": [shape.id, equation.id], "align": "left"})).is_err(), "{kind}");
        assert!(s.execute("object.move", json!({"kind": kind, "id": shape.id, "at": "A1"})).is_err(), "{kind}");
    }
    assert_eq!((order(&s), anchor_of(&s, shape)), before, "nothing moved");
    // Absent, the kind is `shape`, as before.
    s.execute("arrange.bringForward", json!({"id": shape.id, "toFront": true})).unwrap();
    assert_eq!(order(&s).last(), Some(&shape.id));
}

#[test]
fn align_refuses_an_id_that_is_not_an_object_of_the_kind() {
    // `arrange.align` and `arrange.group` refuse an id in `ids` that is not an object of the
    // kind, or not a number, as `arrange` and the `object.*` commands refuse it, instead of
    // aligning the rest and reporting success; nothing moves. With fewer than two ids they
    // change nothing and succeed.
    let mut s = s();
    let objs = every_kind(&mut s);
    let (shape, equation) = (objs[2], objs[4]);
    let second = ObjRef::new(ObjKind::Equation, id_of(&s.execute("insert.equation", json!({"latex": "y", "cell": "B30"})).unwrap(), "equation"));
    let before = (anchor_of(&s, shape), anchor_of(&s, equation), anchor_of(&s, second));
    for ids in [
        json!([shape.id, equation.id, second.id]),
        json!([equation.id, second.id, 9999]),
        json!([equation.id, second.id, -1]),
        json!([equation.id, second.id, "x"]),
        json!([equation.id, second.id, 1e12]),
        json!([equation.id, second.id, null]),
    ] {
        assert!(s.execute("arrange.align", json!({"kind": "equation", "ids": ids, "align": "left"})).is_err(), "{ids}");
        assert!(s.execute("arrange.group", json!({"kind": "equation", "ids": ids})).is_err(), "{ids}");
    }
    assert_eq!((anchor_of(&s, shape), anchor_of(&s, equation), anchor_of(&s, second)), before, "nothing moved");
    s.execute("arrange.align", json!({"kind": "equation", "ids": [equation.id], "align": "left"})).unwrap();
    s.execute("arrange.align", json!({"kind": "equation", "align": "left"})).unwrap();
    assert_eq!(anchor_of(&s, equation), before.1, "fewer than two ids change nothing");
    s.execute("arrange.align", json!({"kind": "equation", "ids": [equation.id, second.id], "align": "left"})).unwrap();
    let (a, b) = (sheet(&s, 0).object_anchor(equation).unwrap(), sheet(&s, 0).object_anchor(second).unwrap());
    assert_eq!((a.cell.col, a.dx), (b.cell.col, b.dx), "the equations line up");
}

#[test]
fn align_refuses_ids_that_are_not_an_array() {
    // `ids` may be absent (nothing to align) but, present, must be an array of object ids: `null`,
    // a number, a string or an object is refused by `arrange.align` and `arrange.group`, and
    // nothing moves.
    let mut s = s();
    let objs = every_kind(&mut s);
    let (shape, equation) = (objs[2], objs[4]);
    let before = (anchor_of(&s, shape), anchor_of(&s, equation));
    for ids in [json!(null), json!(7), json!("x"), json!({"ids": [1]})] {
        assert!(s.execute("arrange.align", json!({"kind": "shape", "ids": ids, "align": "left"})).is_err(), "{ids}");
        assert!(s.execute("arrange.group", json!({"kind": "shape", "ids": ids})).is_err(), "{ids}");
    }
    s.execute("arrange.align", json!({"kind": "shape", "align": "left"})).unwrap();
    s.execute("arrange.group", json!({"kind": "shape"})).unwrap();
    assert_eq!((anchor_of(&s, shape), anchor_of(&s, equation)), before, "nothing moved");
}

fn refs_of(v: &serde_json::Value) -> Vec<ObjRef> {
    v["objects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| ObjRef::new(ObjKind::parse(o["kind"].as_str().unwrap()).unwrap(), o["id"].as_u64().unwrap() as u32))
        .collect()
}

fn objects_json(refs: &[ObjRef]) -> serde_json::Value {
    json!(refs.iter().map(|o| json!({"kind": o.kind.name(), "id": o.id})).collect::<Vec<_>>())
}

#[test]
fn duplicate_copies_several_mixed_objects_as_one_step() {
    let mut s = s();
    let objs = every_kind(&mut s);
    let before: Vec<_> = objs.iter().map(|o| anchor_of(&s, *o)).collect();
    let out = s.execute("object.duplicate", json!({"objects": objects_json(&objs), "dx": 30, "dy": -5})).unwrap();
    let made = refs_of(&out);
    assert_eq!(made.len(), objs.len());
    for (o, copy, was) in objs.iter().zip(&made).zip(&before).map(|((o, c), w)| (o, c, w)) {
        assert_eq!(copy.kind, o.kind, "the copy keeps its kind");
        assert_ne!(copy.id, o.id, "the copy has a fresh id");
        assert!(sheet(&s, 0).has_object(*copy));
        let a = anchor_of(&s, *copy);
        assert_eq!(a.0, was.0, "the copy anchors at the same cell");
        assert_eq!((a.1 - was.1, a.2 - was.2), (30.0, -5.0), "offset by dx/dy, so relative positions hold");
        assert_eq!((a.3, a.4), (was.3, was.4), "the copy keeps its size");
    }
    // The chart copy still plots the same data and the shape copy keeps its kind.
    let chart = sheet(&s, 0).charts.iter().find(|c| c.id == made[0].id).unwrap();
    assert_eq!(chart.series.len(), sheet(&s, 0).charts[0].series.len());
    // One undo step removes every copy and leaves the originals.
    s.execute("edit.undo", json!({})).unwrap();
    for (o, copy) in objs.iter().zip(&made) {
        assert!(sheet(&s, 0).has_object(*o));
        assert!(!sheet(&s, 0).has_object(*copy));
    }
    // The single {kind, id} form duplicates one object, offset by the default.
    let out = s.execute("object.duplicate", json!({"kind": "shape", "id": objs[2].id})).unwrap();
    let copy = refs_of(&out)[0];
    let (a, was) = (anchor_of(&s, copy), before[2].clone());
    assert!(a.1 > was.1 && a.2 > was.2, "the default offset moves the copy off the original: {a:?} vs {was:?}");
}

#[test]
fn duplicate_refuses_a_bad_reference_without_copying_anything() {
    let mut s = s();
    let objs = every_kind(&mut s);
    let count = |s: &Session| {
        let sh = sheet(s, 0);
        sh.charts.len() + sh.images.len() + sh.shapes.len() + sh.slicers.len() + sh.controls.len()
    };
    let before = count(&s);
    for objects in [
        json!([{"kind": "shape", "id": objs[2].id}, {"kind": "chart", "id": 9999}]),
        json!([{"kind": "equation", "id": objs[2].id}]),
        json!([{"kind": "widget", "id": objs[2].id}]),
        json!([{"id": objs[2].id}]),
        json!([]),
        json!(null),
        json!("shape"),
    ] {
        assert!(s.execute("object.duplicate", json!({"objects": objects})).is_err(), "{objects}");
        assert!(s.execute("object.copy", json!({"objects": objects})).is_err(), "{objects}");
        assert!(s.execute("object.delete", json!({"objects": objects})).is_err(), "{objects}");
    }
    assert_eq!(count(&s), before, "nothing was copied or deleted");
    assert!(s.object_clipboard.is_none(), "a refused copy holds nothing");
}

#[test]
fn copy_and_paste_objects_repeatedly_and_cut_once() {
    let mut s = s();
    let objs = every_kind(&mut s);
    let picked = [objs[0], objs[2]];
    s.execute("object.copy", json!({"objects": objects_json(&picked)})).unwrap();
    // Deleting an original after copying does not lose the copy.
    s.execute("object.delete", json!({"kind": "shape", "id": objs[2].id})).unwrap();
    let first = refs_of(&s.execute("object.paste", json!({})).unwrap());
    let second = refs_of(&s.execute("object.paste", json!({})).unwrap());
    assert_eq!(first.len(), 2);
    for (a, b) in first.iter().zip(&second) {
        assert_ne!(a.id, b.id);
        let (x, y) = (anchor_of(&s, *a), anchor_of(&s, *b));
        assert!(y.1 > x.1 && y.2 > x.2, "each paste lands further from the original: {x:?} then {y:?}");
    }
    // Copying cells replaces the object copy.
    s.execute("selection.set", json!({"cell": "A1"})).unwrap();
    s.execute("edit.copy", json!({})).unwrap();
    assert!(s.execute("object.paste", json!({})).is_err(), "the cell copy replaced the object copy");
    // A cut removes the originals and pastes once, back where they were.
    let was = anchor_of(&s, objs[1]);
    s.execute("object.copy", json!({"kind": "image", "id": objs[1].id, "cut": true})).unwrap();
    assert!(!sheet(&s, 0).has_object(objs[1]));
    let pasted = refs_of(&s.execute("object.paste", json!({})).unwrap());
    assert_eq!(anchor_of(&s, pasted[0]), was, "a cut pastes at the copied position");
    assert!(s.execute("object.paste", json!({})).is_err(), "a cut pastes only once");
}

#[test]
fn delete_and_move_several_objects_as_one_step() {
    let mut s = s();
    let objs = every_kind(&mut s);
    let picked = [objs[1], objs[2], objs[4]];
    s.execute(
        "object.move",
        json!({"objects": [
            {"kind": "image", "id": objs[1].id, "at": "E19", "dx": 3, "dy": 4},
            {"kind": "shape", "id": objs[2].id, "at": "I19", "dx": 3, "dy": 4},
            {"kind": "equation", "id": objs[4].id, "at": "M19", "dx": 3, "dy": 4},
        ]}),
    )
    .unwrap();
    for o in picked {
        let a = sheet(&s, 0).object_anchor(o).unwrap();
        assert_eq!((a.dx, a.dy), (3.0, 4.0));
    }
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(cell_of(&s, objs[1]), "D18", "one undo puts every object back");
    // A bad reference in the list moves and deletes nothing.
    let before: Vec<_> = picked.iter().map(|o| anchor_of(&s, *o)).collect();
    assert!(
        s.execute("object.move", json!({"objects": [{"kind": "image", "id": objs[1].id, "at": "Z9"}, {"kind": "chart", "id": 9999, "at": "Z9"}]}),)
            .is_err()
    );
    assert_eq!(picked.iter().map(|o| anchor_of(&s, *o)).collect::<Vec<_>>(), before);
    let out = s.execute("object.delete", json!({"objects": objects_json(&picked)})).unwrap();
    assert_eq!(out["deleted"].as_array().unwrap().len(), picked.len());
    for o in picked {
        assert!(!sheet(&s, 0).has_object(o));
    }
    s.execute("edit.undo", json!({})).unwrap();
    for o in picked {
        assert!(sheet(&s, 0).has_object(o), "one undo brings them all back");
    }
}

#[test]
fn a_locked_control_on_a_protected_sheet_blocks_the_whole_set() {
    let mut s = s();
    let objs = every_kind(&mut s);
    s.execute("review.protectSheet", json!({})).unwrap();
    let picked = [objs[2], objs[5]];
    for cmd in ["object.duplicate", "object.copy", "object.delete"] {
        assert!(s.execute(cmd, json!({"objects": objects_json(&picked)})).is_err(), "{cmd}");
    }
    assert!(
        s.execute(
            "object.move",
            json!({"objects": [{"kind": "shape", "id": objs[2].id, "at": "Z9"}, {"kind": "control", "id": objs[5].id, "at": "Z9"}]}),
        )
        .is_err()
    );
    assert!(sheet(&s, 0).has_object(objs[2]) && sheet(&s, 0).has_object(objs[5]), "nothing changed");
    assert_eq!(cell_of(&s, objs[2]), "H18", "the shape did not move either");
}

#[test]
fn a_pasted_button_carries_its_source_trust() {
    let mut s = s();
    let button = id_of(
        &s.execute("insert.button", json!({"at": "B2", "text": "Run", "command": "cell.set", "params": {"cell": "A1", "input": "7"}})).unwrap(),
        "control",
    );
    let shape = id_of(&s.execute("insert.shape", json!({"kind": "rectangle", "at": "B6"})).unwrap(), "shape");
    // As if this workbook had been opened from a file someone else made.
    s.doc_mut().unwrap().trust = crate::Trust::FromFile;
    // A passive object carries nothing that runs: the destination stays trusted.
    s.execute("object.copy", json!({"kind": "shape", "id": shape})).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().trust, crate::Trust::Local, "a pasted shape leaves the trust alone");
    // The button's action came from the file: pressing the pasted copy asks first.
    s.set_active(0);
    s.execute("object.copy", json!({"kind": "control", "id": button})).unwrap();
    s.new_workbook();
    let pasted = refs_of(&s.execute("object.paste", json!({})).unwrap());
    assert_eq!(s.doc().unwrap().trust, crate::Trust::FromFile, "a pasted button carries its source trust");
    assert!(
        matches!(s.execute("control.press", json!({"id": pasted[0].id})), Err(crate::EngineError::Approve(_))),
        "pressing it asks before running"
    );
}

#[test]
fn a_nested_objects_list_cannot_smuggle_a_move_past_validation() {
    let mut s = s();
    let objs = every_kind(&mut s);
    s.execute("review.protectSheet", json!({})).unwrap();
    // The outer reference is a shape; the nested list names the locked control.
    let nested = json!({"objects": [{"kind": "shape", "id": objs[2].id, "objects": [{"kind": "control", "id": objs[5].id}], "at": "Z9"}]});
    assert!(s.execute("object.move", nested).is_err(), "a nested objects list is refused");
    assert_eq!(cell_of(&s, objs[5]), "P18", "the locked control did not move");
    assert_eq!(cell_of(&s, objs[2]), "H18", "the shape did not move either");
}

#[test]
fn a_slicer_pastes_only_onto_the_sheet_with_its_table() {
    let mut s = s();
    let objs = every_kind(&mut s);
    let picked = [objs[3], objs[2]]; // the slicer and a shape
    s.execute("object.copy", json!({"objects": objects_json(&picked)})).unwrap();
    s.execute("home.insertSheet", json!({})).unwrap();
    let err = s.execute("object.paste", json!({})).unwrap_err().to_string();
    assert!(err.contains("Sales"), "the refusal names the table: {err}");
    let dest = sheet(&s, s.doc().unwrap().wb.active_sheet());
    assert!(dest.slicers.is_empty() && dest.shapes.is_empty(), "nothing of the set was pasted");
    assert!(s.object_clipboard.is_some(), "the copy is kept for the right sheet");
    // Back on the table's sheet the same copy pastes, and duplicating there works too.
    s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
    let pasted = refs_of(&s.execute("object.paste", json!({})).unwrap());
    assert_eq!(pasted.len(), 2);
    let dup = refs_of(&s.execute("object.duplicate", json!({"kind": "slicer", "id": objs[3].id})).unwrap());
    assert!(sheet(&s, 0).has_object(dup[0]), "a duplicate on the table's sheet is fine");
}

#[test]
fn a_pasted_chart_does_not_inherit_a_removed_charts_kept_part() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Qty"], [3], [5]]})).unwrap();
    let first = id_of(&s.execute("insert.chart", json!({"range": "A1:A3", "type": "column", "at": "C2"})).unwrap(), "chart");
    let second = id_of(&s.execute("insert.chart", json!({"range": "A1:A3", "type": "column", "at": "C18"})).unwrap(), "chart");
    // As if both charts came from a file, each with its kept chart part.
    {
        let sh = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb).sheet_mut(0).unwrap();
        let kept: Vec<_> = sh
            .charts
            .iter()
            .map(|c| gridcraft_model::PreservedChart { id: c.id, chart: c.clone(), part: format!("charts/chart{}.xml", c.id), parts: Vec::new() })
            .collect();
        std::sync::Arc::make_mut(sh.preserved.get_or_insert_with(Default::default)).charts = kept;
    }
    s.execute("object.copy", json!({"kind": "chart", "id": first})).unwrap();
    // Removing the second chart leaves its kept part behind, and its id is the next free one.
    s.execute("object.delete", json!({"kind": "chart", "id": second})).unwrap();
    let pasted = refs_of(&s.execute("object.paste", json!({})).unwrap());
    assert_eq!(pasted[0].id, second, "the freed id is reused");
    let records: Vec<_> = sheet(&s, 0).preserved.as_ref().unwrap().charts.iter().filter(|k| k.id == pasted[0].id).map(|k| k.part.clone()).collect();
    assert_eq!(records, [format!("charts/chart{first}.xml")], "only the copied chart's own kept part holds the id");
}

#[test]
fn a_macro_preview_does_not_spend_a_cut_object_copy() {
    let mut s = s();
    let objs = every_kind(&mut s);
    s.execute("macro.save", json!({"name": "CopyCells", "steps": [{"command": "edit.copy", "params": {}}]})).unwrap();
    s.execute("object.copy", json!({"kind": "shape", "id": objs[2].id, "cut": true})).unwrap();
    assert!(!sheet(&s, 0).has_object(objs[2]), "the cut removed the shape");
    // The preview runs edit.copy on the live session; it must put the cut back.
    s.execute("macro.check", json!({"name": "CopyCells"})).unwrap();
    let pasted = refs_of(&s.execute("object.paste", json!({})).unwrap());
    assert_eq!(pasted.len(), 1, "the cut objects still paste after the preview");
    assert!(sheet(&s, 0).has_object(pasted[0]));
}

#[test]
fn undoing_an_object_cut_cancels_the_pending_cut_and_redo_restores_it() {
    let mut s = s();
    let objs = every_kind(&mut s);
    s.execute("object.copy", json!({"kind": "shape", "id": objs[2].id, "cut": true})).unwrap();
    assert!(!sheet(&s, 0).has_object(objs[2]));
    // Undo brings the shape back; the pending cut must not paste a duplicate of it.
    s.execute("edit.undo", json!({})).unwrap();
    assert!(sheet(&s, 0).has_object(objs[2]), "the original is back");
    assert!(s.execute("object.paste", json!({})).is_err(), "the cut was cancelled with its undo");
    // Redo cuts it again and the paste is pending again.
    s.execute("edit.redo", json!({})).unwrap();
    assert!(!sheet(&s, 0).has_object(objs[2]), "redo removed it again");
    let pasted = refs_of(&s.execute("object.paste", json!({})).unwrap());
    assert_eq!(pasted.len(), 1);
    assert!(sheet(&s, 0).has_object(pasted[0]));
}

#[test]
fn rolling_back_a_group_cancels_a_cut_made_inside_it() {
    let mut s = s();
    let objs = every_kind(&mut s);
    let token = s.group_begin("Cut").unwrap();
    s.execute("object.copy", json!({"kind": "shape", "id": objs[2].id, "cut": true})).unwrap();
    assert!(!sheet(&s, 0).has_object(objs[2]));
    s.group_rollback(token).unwrap();
    assert!(sheet(&s, 0).has_object(objs[2]), "the rollback brought the shape back");
    assert!(s.execute("object.paste", json!({})).is_err(), "the rolled-back cut does not paste a duplicate");
}

#[test]
fn undoing_a_later_edit_keeps_the_cut_pending_and_a_discarded_branch_drops_it() {
    let mut s = s();
    let objs = every_kind(&mut s);
    s.execute("object.copy", json!({"kind": "shape", "id": objs[2].id, "cut": true})).unwrap();
    s.execute("cell.set", json!({"cell": "A10", "input": "later"})).unwrap();
    // Undoing the later edit leaves the cut applied and pending.
    s.execute("edit.undo", json!({})).unwrap();
    assert!(!sheet(&s, 0).has_object(objs[2]), "the cut is still applied");
    assert!(s.object_clipboard.is_some(), "the cut is still pending");
    // Undoing the cut itself suspends it; a new edit discards the redo branch, so the
    // suspended cut is gone for good and no later Redo revives it.
    s.execute("edit.undo", json!({})).unwrap();
    assert!(sheet(&s, 0).has_object(objs[2]), "the original is back");
    s.execute("cell.set", json!({"cell": "A11", "input": "branch"})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("edit.redo", json!({})).unwrap();
    assert!(s.execute("object.paste", json!({})).is_err(), "the discarded cut does not paste a duplicate");
    assert!(sheet(&s, 0).has_object(objs[2]));
}

#[test]
fn rolling_back_a_group_restores_a_cut_it_spent_and_keeps_an_outer_cut() {
    let mut s = s();
    let objs = every_kind(&mut s);
    // A cut from before the group, spent by a paste inside it: the rollback brings both
    // the sheet and the pending cut back.
    s.execute("object.copy", json!({"kind": "shape", "id": objs[2].id, "cut": true})).unwrap();
    let token = s.group_begin("Paste").unwrap();
    s.execute("object.paste", json!({})).unwrap();
    assert!(s.object_clipboard.is_none(), "the paste spent the cut");
    s.group_rollback(token).unwrap();
    assert!(!sheet(&s, 0).has_object(objs[2]), "the rollback took the paste back");
    let pasted = refs_of(&s.execute("object.paste", json!({})).unwrap());
    assert_eq!(pasted.len(), 1, "the cut is pending again after the rollback");
    // An inner group's rollback does not cancel a cut made in the outer group.
    let outer = s.group_begin("Outer").unwrap();
    s.execute("object.copy", json!({"kind": "image", "id": objs[1].id, "cut": true})).unwrap();
    let inner = s.group_begin("Inner").unwrap();
    s.execute("cell.set", json!({"cell": "A12", "input": "inner"})).unwrap();
    s.group_rollback(inner).unwrap();
    assert!(s.object_clipboard.is_some(), "the outer cut survives the inner rollback");
    s.group_rollback(outer).unwrap();
    assert!(sheet(&s, 0).has_object(objs[1]), "the outer rollback brought the picture back");
    assert!(s.execute("object.paste", json!({})).is_err(), "the outer cut went with its rollback");
}

#[test]
fn a_macro_preview_keeps_a_suspended_cut() {
    let mut s = s();
    let objs = every_kind(&mut s);
    s.execute("macro.save", json!({"name": "CopyCells", "steps": [{"command": "edit.copy", "params": {}}]})).unwrap();
    s.execute("object.copy", json!({"kind": "shape", "id": objs[2].id, "cut": true})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert!(sheet(&s, 0).has_object(objs[2]), "the cut is suspended");
    // The preview runs edit.copy on the live session; the suspended cut must survive it.
    s.execute("macro.check", json!({"name": "CopyCells"})).unwrap();
    s.execute("edit.redo", json!({})).unwrap();
    assert!(!sheet(&s, 0).has_object(objs[2]), "redo cut it again");
    let pasted = refs_of(&s.execute("object.paste", json!({})).unwrap());
    assert_eq!(pasted.len(), 1, "the suspended cut still pastes after the preview and redo");
}

#[test]
fn a_picture_or_equation_does_not_paste_onto_a_protected_sheet() {
    let mut s = s();
    let objs = every_kind(&mut s);
    // Copy a picture and a shape together, then protect the sheet: the set is refused
    // whole, as inserting the picture there would be, and the copy is kept.
    let picked = [objs[1], objs[2]];
    s.execute("object.copy", json!({"objects": objects_json(&picked)})).unwrap();
    s.execute("review.protectSheet", json!({})).unwrap();
    let images = sheet(&s, 0).images.len();
    let shapes = sheet(&s, 0).shapes.len();
    assert!(s.execute("object.paste", json!({})).is_err(), "the paste is refused");
    assert_eq!(sheet(&s, 0).images.len(), images, "no picture was added");
    assert_eq!(sheet(&s, 0).shapes.len(), shapes, "the shape was not added either");
    assert!(s.object_clipboard.is_some(), "the copy is kept");
    assert!(s.execute("object.duplicate", json!({"kind": "image", "id": objs[1].id})).is_err(), "duplicating the picture is refused");
    assert!(s.execute("object.duplicate", json!({"kind": "equation", "id": objs[4].id})).is_err(), "duplicating the equation is refused");
    s.execute("review.unprotectSheet", json!({})).unwrap();
    let pasted = refs_of(&s.execute("object.paste", json!({})).unwrap());
    assert_eq!(pasted.len(), 2, "the kept copy pastes once unprotected");
}

#[test]
fn rolling_back_a_group_keeps_an_independent_cut_from_another_workbook() {
    let mut s = s();
    let objs = every_kind(&mut s);
    // A group opens on this workbook (a paused debugger, say); meanwhile another
    // workbook is cut from, independently.
    let token = s.group_begin("Debug").unwrap();
    s.new_workbook();
    let shape = id_of(&s.execute("insert.shape", json!({ "kind": "rectangle", "at": "B2" })).unwrap(), "shape");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    assert!(sheet(&s, 0).shapes.is_empty(), "the cut removed the shape");
    // Rolling the first workbook's group back must not discard the second's cut.
    s.group_rollback(token).unwrap();
    let pasted = refs_of(&s.execute("object.paste", json!({})).unwrap());
    assert_eq!(pasted.len(), 1, "the independent cut still pastes");
    assert!(sheet(&s, 0).has_object(pasted[0]));
    // And the first workbook is as it was.
    s.set_active(0);
    assert!(sheet(&s, 0).has_object(objs[2]));
}

#[test]
fn rolling_back_a_group_restores_a_coherent_clipboard_pair() {
    let mut s = s();
    let objs = every_kind(&mut s);
    // An object cut pending, then a cell copy inside the group: the rollback brings
    // the cut back and takes the cell copy away with it, as one pair.
    s.execute("object.copy", json!({ "kind": "shape", "id": objs[2].id, "cut": true })).unwrap();
    let token = s.group_begin("CopyCells").unwrap();
    s.execute("selection.set", json!({ "cell": "A2" })).unwrap();
    s.execute("edit.copy", json!({})).unwrap();
    assert!(s.clipboard.is_some() && s.object_clipboard.is_none(), "the cell copy replaced the cut");
    s.group_rollback(token).unwrap();
    assert!(s.clipboard.is_none(), "the group's cell copy went with its rollback");
    let pasted = refs_of(&s.execute("object.paste", json!({})).unwrap());
    assert_eq!(pasted.len(), 1, "the cut is pending again");
    // The reverse: a cell copy before the group, an object copy inside it.
    s.execute("selection.set", json!({ "cell": "A2" })).unwrap();
    s.execute("edit.copy", json!({})).unwrap();
    let token = s.group_begin("CopyObject").unwrap();
    s.execute("object.copy", json!({ "kind": "image", "id": objs[1].id })).unwrap();
    assert!(s.clipboard.is_none() && s.object_clipboard.is_some(), "the object copy replaced the cells");
    s.group_rollback(token).unwrap();
    assert!(s.object_clipboard.is_none(), "the group's object copy went with its rollback");
    assert!(s.clipboard.is_some(), "the cell copy from before is back");
}

#[test]
fn undoing_a_paste_re_arms_the_cut_and_redo_spends_it_again() {
    let mut s = s();
    let objs = every_kind(&mut s);
    s.execute("object.copy", json!({ "kind": "shape", "id": objs[2].id, "cut": true })).unwrap();
    s.new_workbook();
    let pasted = refs_of(&s.execute("object.paste", json!({})).unwrap());
    assert!(sheet(&s, 0).has_object(pasted[0]));
    assert!(s.object_clipboard.is_none(), "the paste spent the cut");
    // Undoing the paste takes the destination shape back and makes the cut pending
    // again, so the move can continue to another destination.
    s.execute("edit.undo", json!({})).unwrap();
    assert!(!sheet(&s, 0).has_object(pasted[0]), "the pasted shape is gone");
    assert!(s.object_clipboard.is_some(), "the cut is pending again");
    // Redoing the paste spends it again.
    s.execute("edit.redo", json!({})).unwrap();
    assert!(sheet(&s, 0).has_object(pasted[0]), "redo pasted it again");
    assert!(s.object_clipboard.is_none(), "redo spent the cut again");
    // Undo once more, but copy something else first: that copy is not replaced.
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.object_clipboard.is_some(), "the cut is pending again");
    s.execute("object.paste", json!({})).unwrap();
    s.execute("selection.set", json!({ "cell": "A1" })).unwrap();
    s.execute("cell.set", json!({ "cell": "A1", "input": "x" })).unwrap();
    s.execute("edit.copy", json!({})).unwrap();
    s.execute("edit.undo", json!({})).unwrap(); // the cell.set
    s.execute("edit.undo", json!({})).unwrap(); // the paste
    assert!(s.clipboard.is_some() && s.object_clipboard.is_none(), "the newer cell copy stays");
}

#[test]
fn a_pasted_button_brings_its_macro_with_it() {
    let mut s = s();
    let save = |s: &mut Session, input: &str| {
        s.execute("macro.save", json!({ "name": "Mark", "steps": [{ "command": "cell.set", "params": { "cell": "A1", "input": input } }] })).unwrap()
    };
    save(&mut s, "source");
    let button = id_of(&s.execute("insert.button", json!({ "at": "B2", "text": "Mark", "macro": "Mark" })).unwrap(), "control");
    s.execute("object.copy", json!({ "kind": "control", "id": button })).unwrap();
    // Another workbook with a different macro of the same name: the button must run
    // the macro it referred to, installed under a fresh name, not the namesake.
    s.new_workbook();
    save(&mut s, "destination");
    let pasted = refs_of(&s.execute("object.paste", json!({})).unwrap());
    let names: Vec<_> = s.doc().unwrap().wb.macros.iter().map(|m| m.name.clone()).collect();
    assert_eq!(names, ["Mark", "Mark (2)"], "the source macro came with the button");
    s.execute("control.press", json!({ "id": pasted[0].id })).unwrap();
    assert_eq!(
        s.doc().unwrap().wb.sheet(0).unwrap().cell(at("A1")).map(|c| c.value.clone()),
        Some(gridcraft_core::Value::text("source")),
        "pressing it ran the source macro"
    );
    // A workbook without the macro gets it under its own name; pasting again does
    // not install a second copy.
    s.set_active(0);
    s.execute("object.copy", json!({ "kind": "control", "id": button })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    s.execute("object.paste", json!({})).unwrap();
    let names: Vec<_> = s.doc().unwrap().wb.macros.iter().map(|m| m.name.clone()).collect();
    assert_eq!(names, ["Mark"], "installed once, under its own name");
}

fn insert_shape(s: &mut Session, at: &str) -> u32 {
    id_of(&s.execute("insert.shape", json!({ "kind": "rectangle", "at": at })).unwrap(), "shape")
}

fn shape_count(s: &Session) -> usize {
    sheet(s, 0).shapes.len()
}

#[test]
fn undoing_a_cut_and_its_paste_together_leaves_the_cut_suspended() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the cut pasted back");
    // Undoing both steps restores the original; the cut must not also be pending
    // beside it.
    s.execute("edit.undo", json!({ "steps": 2 })).unwrap();
    assert_eq!(shape_count(&s), 1, "the original is back");
    assert!(s.object_clipboard.is_none(), "the cut is suspended, not pending");
    assert!(s.execute("object.paste", json!({})).is_err(), "no duplicate pastes beside the original");
    // Redoing both cuts and pastes again, still one shape.
    s.execute("edit.redo", json!({ "steps": 2 })).unwrap();
    assert_eq!(shape_count(&s), 1);
    assert!(s.execute("object.paste", json!({})).is_err(), "the cut was spent by the redo");
}

#[test]
fn a_rolled_back_paste_leaves_no_record_for_an_unrelated_step() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    let token = s.group_begin("Paste").unwrap();
    s.execute("object.paste", json!({})).unwrap();
    s.group_rollback(token).unwrap();
    assert_eq!(shape_count(&s), 0, "the rollback took the paste back");
    assert!(s.object_clipboard.is_some(), "the cut is pending again");
    // An unrelated edit, undone and redone, must not spend the restored cut.
    s.execute("cell.set", json!({ "cell": "A1", "input": "x" })).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("edit.redo", json!({})).unwrap();
    assert!(s.object_clipboard.is_some(), "the unrelated redo did not spend the cut");
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the cut still pastes");
}

#[test]
fn redirecting_a_cut_after_undo_blocks_redo_in_the_first_destination() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "pasted into the first destination");
    // Undo there re-arms the cut; pasting into a second destination spends it.
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.object_clipboard.is_some(), "the cut is pending again");
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "pasted into the second destination");
    // Redo in the first destination must not recreate its copy as well.
    s.set_active(1);
    assert!(s.execute("edit.redo", json!({})).is_err(), "the redirected paste cannot redo");
    assert_eq!(shape_count(&s), 0, "the first destination stays empty");
    // Undoing the second paste frees the transfer: the first redo works again.
    s.set_active(2);
    s.execute("edit.undo", json!({})).unwrap();
    s.set_active(1);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "redo pastes once the transfer is free");
    s.set_active(2);
    assert!(s.execute("edit.redo", json!({})).is_err(), "and now the second destination cannot redo");
    assert_eq!(shape_count(&s), 0);
}

#[test]
fn undoing_an_older_paste_does_not_re_arm_it_over_a_newer_transfer() {
    let mut s = s();
    let first = insert_shape(&mut s, "B2");
    let second = insert_shape(&mut s, "B6");
    s.execute("object.copy", json!({ "kind": "shape", "id": first, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    // A second cut, pasted into a third workbook: the clipboard is empty again,
    // just as the first paste left it, but it is a newer transfer.
    s.set_active(0);
    s.execute("object.copy", json!({ "kind": "shape", "id": second, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1);
    // Undoing the older destination does not re-arm the older cut.
    s.set_active(1);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 0, "the older paste is undone");
    assert!(s.object_clipboard.is_none(), "the older cut is not pending again");
    assert!(s.execute("object.paste", json!({})).is_err());
    // Undoing the newer paste still re-arms its own cut.
    s.set_active(2);
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.object_clipboard.is_some(), "the newer cut is pending again");
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1);
}

#[test]
fn a_macro_pastes_only_objects_copied_from_its_own_workbook() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    // Another workbook's macro must not import the pending cut: approving the
    // macro never authorised whatever happens to be copied on a later run.
    s.new_workbook();
    s.execute("macro.save", json!({ "name": "PasteIt", "steps": [{ "command": "object.paste", "params": {} }] })).unwrap();
    assert!(s.execute("macro.run", json!({ "name": "PasteIt" })).is_err(), "the macro cannot import the cut");
    assert_eq!(shape_count(&s), 0, "nothing was pasted");
    assert!(s.object_clipboard.is_some(), "the cut is still pending for the person");
    // The person can still paste it there themselves.
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1);
    // A copy made in the macro's own workbook pastes in the macro, and undoing
    // the macro re-arms a cut it spent (the metadata is on the macro's step).
    let own = insert_shape(&mut s, "B6");
    s.execute("object.copy", json!({ "kind": "shape", "id": own, "cut": true })).unwrap();
    s.execute("macro.run", json!({ "name": "PasteIt" })).unwrap();
    assert_eq!(shape_count(&s), 2, "the macro pasted its own workbook's cut");
    assert!(s.object_clipboard.is_none(), "the macro spent the cut");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "undoing the macro took its paste back");
    assert!(s.object_clipboard.is_some(), "and re-armed the cut");
    // A macro that copies and pastes in one run works too. `own` was cut and is
    // pending, not on the sheet; paste it back first.
    s.execute("object.paste", json!({})).unwrap();
    let back = sheet(&s, 0).shapes.last().unwrap().id;
    s.execute(
        "macro.save",
        json!({ "name": "CopyPaste", "steps": [
            { "command": "object.copy", "params": { "kind": "shape", "id": back } },
            { "command": "object.paste", "params": {} },
        ] }),
    )
    .unwrap();
    let before = shape_count(&s);
    s.execute("macro.run", json!({ "name": "CopyPaste" })).unwrap();
    assert_eq!(shape_count(&s), before + 1, "the macro copied and pasted within its workbook");
}

#[test]
fn a_macro_preview_does_not_spend_a_cut_it_would_paste() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("macro.save", json!({ "name": "PasteIt", "steps": [{ "command": "object.paste", "params": {} }] })).unwrap();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.execute("macro.check", json!({ "name": "PasteIt" })).unwrap();
    assert_eq!(shape_count(&s), 0, "the preview pasted nothing");
    assert!(s.object_clipboard.is_some(), "the cut is still pending after the preview");
    s.execute("macro.run", json!({ "name": "PasteIt" })).unwrap();
    assert_eq!(shape_count(&s), 1, "the run pasted it");
}

#[test]
fn a_refused_range_move_keeps_a_pending_object_cut() {
    let mut s = s();
    let shape = insert_shape(&mut s, "D2");
    s.execute("range.setValues", json!({ "range": "A1", "values": [["a", "b"]] })).unwrap();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    // B1 is occupied: the move asks first and changes nothing, clipboard included.
    assert!(s.execute("range.move", json!({ "range": "A1", "to": "B1" })).is_err());
    assert!(s.object_clipboard.is_some(), "the pending cut survived the refused move");
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the cut still pastes");
}

fn button_with_macro(s: &mut Session, input: &str) -> u32 {
    s.execute("macro.save", json!({ "name": "Mark", "steps": [{ "command": "cell.set", "params": { "cell": "A1", "input": input } }] })).unwrap();
    id_of(&s.execute("insert.button", json!({ "at": "B2", "text": "Mark", "macro": "Mark" })).unwrap(), "control")
}

#[test]
fn repeated_pastes_reuse_the_macro_installed_under_a_conflict_name() {
    let mut s = s();
    let button = button_with_macro(&mut s, "source");
    s.execute("object.copy", json!({ "kind": "control", "id": button })).unwrap();
    s.new_workbook();
    s.execute("macro.save", json!({ "name": "Mark", "steps": [{ "command": "cell.set", "params": { "cell": "A1", "input": "destination" } }] }))
        .unwrap();
    s.execute("object.paste", json!({})).unwrap();
    s.execute("object.paste", json!({})).unwrap();
    s.execute("object.paste", json!({})).unwrap();
    let names: Vec<_> = s.doc().unwrap().wb.macros.iter().map(|m| m.name.clone()).collect();
    assert_eq!(names, ["Mark", "Mark (2)"], "the identical installed macro is reused, not installed again");
    assert_eq!(sheet(&s, 0).controls.len(), 3, "every paste landed");
}

#[test]
fn a_pasted_macro_avoids_a_name_kept_in_a_newer_format() {
    let mut s = s();
    let button = button_with_macro(&mut s, "source");
    s.execute("object.copy", json!({ "kind": "control", "id": button })).unwrap();
    s.new_workbook();
    // As if this workbook held a macro called Mark in a format this build keeps
    // unread: the name is taken, so the button's macro installs under a fresh one.
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb).macros_unread = std::sync::Arc::new(vec![json!({ "name": "Mark", "v": 999 })]);
    let pasted = refs_of(&s.execute("object.paste", json!({})).unwrap());
    let names: Vec<_> = s.doc().unwrap().wb.macros.iter().map(|m| m.name.clone()).collect();
    assert_eq!(names, ["Mark (2)"], "installed beside the kept macro, not over its name");
    s.execute("control.press", json!({ "id": pasted[0].id })).unwrap();
    assert_eq!(
        s.doc().unwrap().wb.sheet(0).unwrap().cell(at("A1")).map(|c| c.value.clone()),
        Some(gridcraft_core::Value::text("source")),
        "pressing it ran the source macro"
    );
}

#[test]
fn macros_kept_in_a_newer_format_count_towards_the_paste_limit() {
    let mut s = s();
    let button = button_with_macro(&mut s, "source");
    s.execute("object.copy", json!({ "kind": "control", "id": button })).unwrap();
    s.new_workbook();
    let kept: Vec<_> = (0..gridcraft_model::MAX_MACROS).map(|i| json!({ "name": format!("Future{i}"), "v": 999 })).collect();
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb).macros_unread = std::sync::Arc::new(kept);
    assert!(s.execute("object.paste", json!({})).is_err(), "no room beside the kept macros");
    assert!(sheet(&s, 0).controls.is_empty(), "nothing was pasted");
    assert!(s.doc().unwrap().wb.macros.is_empty(), "no macro was installed");
    assert!(s.object_clipboard.is_some(), "the copy is kept");
}

#[test]
fn a_macro_that_only_fits_under_its_own_name_is_refused_on_rename() {
    let mut s = s();
    // A source macro serialising to exactly the largest item a save can hold:
    // renaming it for a conflict would push it past the limit.
    let step = |input: String| gridcraft_model::Step {
        kind: gridcraft_model::StepKind::Command { id: "cell.set".into(), params: json!({ "cell": "A1", "input": input }) },
        enabled: true,
        breakpoint: false,
        note: String::new(),
    };
    let mut mac = gridcraft_model::Macro { name: "Mark".into(), steps: vec![step(String::new())], ..Default::default() };
    let base = crate::macros::macro_json(&mac).to_string().chars().count();
    mac.steps = vec![step("x".repeat(crate::cmd::stash::MAX_ITEM_CHARS - base))];
    assert_eq!(crate::macros::macro_json(&mac).to_string().chars().count(), crate::cmd::stash::MAX_ITEM_CHARS);
    assert!(crate::macros::check(&mac).is_ok(), "it fits under its own name");
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb).macros.push(mac);
    let button = id_of(&s.execute("insert.button", json!({ "at": "B2", "text": "Mark", "macro": "Mark" })).unwrap(), "control");
    s.execute("object.copy", json!({ "kind": "control", "id": button })).unwrap();
    s.new_workbook();
    s.execute("macro.save", json!({ "name": "Mark", "steps": [{ "command": "cell.set", "params": { "cell": "A1", "input": "destination" } }] }))
        .unwrap();
    assert!(s.execute("object.paste", json!({})).is_err(), "the renamed macro would not save, so the paste is refused");
    assert!(sheet(&s, 0).controls.is_empty(), "nothing was pasted");
    assert_eq!(s.doc().unwrap().wb.macros.len(), 1, "no oversized macro was installed");
    assert!(s.object_clipboard.is_some(), "the copy is kept");
}

#[test]
fn undoing_a_macro_that_cut_and_pasted_does_not_re_arm_the_cut() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute(
        "macro.save",
        json!({ "name": "MoveIt", "steps": [
            { "command": "object.copy", "params": { "kind": "shape", "id": shape, "cut": true } },
            { "command": "object.paste", "params": { "dx": 24, "dy": 24 } },
        ] }),
    )
    .unwrap();
    s.execute("macro.run", json!({ "name": "MoveIt", "overwrite": true })).unwrap();
    assert_eq!(shape_count(&s), 1, "the macro cut and pasted in one group");
    assert!(s.object_clipboard.is_none(), "the paste spent the cut");
    // Undoing the single macro step restores the original; the consumed cut
    // must not also be pending beside it.
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the original is back");
    assert!(s.object_clipboard.is_none(), "the cut is suspended, not pending");
    assert!(s.execute("object.paste", json!({})).is_err(), "no duplicate pastes beside the original");
    // Redoing the macro step cuts and pastes again, still one shape.
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1);
    assert!(s.execute("object.paste", json!({})).is_err(), "the cut was spent by the redo");
}

#[test]
fn a_command_button_pastes_only_its_own_workbooks_objects() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    // Another workbook's button must not import the pending cut: its command
    // and parameters are fixed, but what it would paste is chosen later.
    s.new_workbook();
    let button =
        id_of(&s.execute("insert.button", json!({ "at": "B2", "text": "Paste", "command": "object.paste", "params": {} })).unwrap(), "control");
    assert!(s.execute("control.press", json!({ "id": button })).is_err(), "the button cannot import the cut");
    assert_eq!(shape_count(&s), 0, "nothing was pasted");
    assert!(s.object_clipboard.is_some(), "the cut is still pending for the person");
    // The person can still paste it there themselves.
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1);
    // A copy made in the button's own workbook pastes by pressing it.
    let own = insert_shape(&mut s, "B6");
    s.execute("object.copy", json!({ "kind": "shape", "id": own, "cut": true })).unwrap();
    s.execute("control.press", json!({ "id": button })).unwrap();
    assert_eq!(shape_count(&s), 2, "the button pasted its own workbook's cut");
    assert!(s.object_clipboard.is_none(), "the button spent the cut");
}

#[test]
fn redoing_the_source_cut_does_not_clear_a_committed_destinations_acknowledgment() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    // Paste back into the source, undo that paste, then paste into a second
    // workbook, which now holds the group for good.
    s.execute("object.paste", json!({})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.object_clipboard.is_some(), "the cut is pending again");
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "pasted into the second workbook");
    // Undo and redo the source cut step: replaying the deletion must not
    // erase the second workbook's acknowledgment.
    s.set_active(0);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "undoing the cut restored the original");
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 0, "redoing the cut removed it again");
    assert!(s.execute("edit.redo", json!({})).is_err(), "the first paste cannot redo beside the second workbook's copy");
    assert_eq!(shape_count(&s), 0, "the source stays empty");
    s.set_active(1);
    assert_eq!(shape_count(&s), 1, "the second workbook keeps the group");
    // Undoing the second paste frees the transfer: the source redo works.
    s.execute("edit.undo", json!({})).unwrap();
    s.set_active(0);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "redo pastes once the transfer is free");
}

#[test]
fn a_cut_made_inside_a_paused_debug_run_is_not_transferable_until_it_commits() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute(
        "macro.save",
        json!({ "name": "CutIt", "steps": [
            { "command": "object.copy", "params": { "kind": "shape", "id": shape, "cut": true } },
            { "command": "cell.set", "params": { "cell": "A1", "input": "done" } },
        ] }),
    )
    .unwrap();
    // Paused before the second step: the cut is made, but the run has not
    // committed it, so another workbook must not accept it yet.
    s.execute("macro.debug", json!({ "action": "start", "name": "CutIt", "breakpoints": ["2"], "overwrite": true })).unwrap();
    s.execute("macro.debug", json!({ "action": "step" })).unwrap();
    assert_eq!(shape_count(&s), 0, "the paused run cut the shape");
    s.new_workbook();
    assert!(s.execute("object.paste", json!({})).is_err(), "the uncommitted cut does not paste elsewhere");
    assert_eq!(shape_count(&s), 0, "nothing was pasted");
    assert!(s.object_clipboard.is_some(), "the cut is still pending");
    // Stopping without keeping changes restores the original, and the cut
    // goes with the run: neither workbook holds a second copy.
    s.set_active(0);
    s.execute("macro.debug", json!({ "action": "stop" })).unwrap();
    assert_eq!(shape_count(&s), 1, "the original is back");
    assert!(s.execute("object.paste", json!({})).is_err(), "the rolled-back cut does not paste");
    // A group that commits publishes its cut: after it ends, the cut pastes
    // into another workbook as usual.
    let token = s.group_begin("Cut").unwrap();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.set_active(1);
    assert!(s.execute("object.paste", json!({})).is_err(), "still uncommitted while the group is open");
    s.set_active(0);
    s.group_end(token).unwrap();
    s.set_active(1);
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the committed cut pastes");
}

#[test]
fn undoing_a_cut_marks_it_spent_even_after_a_cell_copy_replaced_it() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.object_clipboard.is_some(), "the cut is pending again");
    // A cell copy replaces the pending cut, so undoing the cut step no longer
    // finds it on the clipboard — it must still mark it spent.
    s.execute("selection.set", json!({ "cell": "A1" })).unwrap();
    s.execute("edit.copy", json!({})).unwrap();
    assert!(s.object_clipboard.is_none(), "the cell copy replaced the cut");
    s.set_active(0);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the original is back");
    s.set_active(1);
    assert!(s.execute("edit.redo", json!({})).is_err(), "the paste cannot redo beside the restored original");
    assert_eq!(shape_count(&s), 0);
    // Redoing the cut frees the transfer again.
    s.set_active(0);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 0, "the cut is applied again");
    s.set_active(1);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "redo pastes once the originals are gone again");
}

#[test]
fn rolling_back_a_group_preserves_paste_recovery_and_independent_copies() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the cut pasted back");
    // A rolled-back group that copied cells must leave the clipboard standing
    // as the paste left it, sequence included.
    let token = s.group_begin("CopyCells").unwrap();
    s.execute("selection.set", json!({ "cell": "A2" })).unwrap();
    s.execute("edit.copy", json!({})).unwrap();
    s.group_rollback(token).unwrap();
    assert!(s.clipboard.is_none() && s.object_clipboard.is_none(), "the group's copy went with its rollback");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 0, "undoing the paste took it back");
    assert!(s.object_clipboard.is_some(), "the cut is pending again");
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the recovered cut pastes");
    // An independent copy made while a group is open survives its rollback,
    // even when the group changed the clipboard again after it.
    let token = s.group_begin("Debug").unwrap();
    s.new_workbook();
    let other = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": other })).unwrap();
    s.set_active(0);
    s.execute("selection.set", json!({ "cell": "A3" })).unwrap();
    s.execute("edit.copy", json!({})).unwrap();
    assert!(s.clipboard.is_some() && s.object_clipboard.is_none(), "the group's cell copy is current");
    s.group_rollback(token).unwrap();
    assert!(s.clipboard.is_none() && s.object_clipboard.is_some(), "the independent object copy is back");
    s.set_active(1);
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 2, "the independent copy still pastes");
}

#[test]
fn undoing_both_sides_of_a_move_does_not_re_arm_the_cut() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "pasted into the second workbook");
    // Source undo first: the original is back while the destination still
    // holds its copy. Destination undo then removes that copy, but must not
    // re-arm the cut beside the restored original.
    s.set_active(0);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the original is back");
    s.set_active(1);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 0, "the pasted copy is gone");
    assert!(s.object_clipboard.is_none(), "the cut is not pending again");
    s.new_workbook();
    assert!(s.execute("object.paste", json!({})).is_err(), "no second copy lands elsewhere");
    assert_eq!(shape_count(&s), 0);
    // Nor can the destination redo recreate it beside the restored original.
    s.set_active(1);
    assert!(s.execute("edit.redo", json!({})).is_err(), "the paste redo is blocked while the cut is restored");
    assert_eq!(shape_count(&s), 0);
    // Redoing the source cut deletes the original again, and the destination
    // paste can then redo: the move completes exactly once.
    s.set_active(0);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 0, "the cut is applied again");
    s.set_active(1);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the paste redoes once the originals are gone");
}

#[test]
fn a_workbook_action_cannot_discard_another_workbooks_pending_cut() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    // Another workbook's macro copying cells, or its own objects, would
    // replace the session clipboard and orphan the deleted original: the
    // approval never authorised disposing of that transfer.
    s.new_workbook();
    let own = insert_shape(&mut s, "B6");
    s.execute("macro.save", json!({ "name": "CopyCells", "steps": [{ "command": "edit.copy", "params": { "range": "A1" } }] })).unwrap();
    assert!(s.execute("macro.run", json!({ "name": "CopyCells" })).is_err(), "the macro cannot discard the cut by copying cells");
    assert!(s.object_clipboard.is_some(), "the cut is still pending");
    s.execute("macro.save", json!({ "name": "CopyOwn", "steps": [{ "command": "object.copy", "params": { "kind": "shape", "id": own } }] })).unwrap();
    assert!(s.execute("macro.run", json!({ "name": "CopyOwn" })).is_err(), "nor by copying its own objects");
    assert!(s.object_clipboard.is_some(), "the cut is still pending");
    // The person can still paste it themselves.
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 2, "the cut pastes by hand");
    // A macro in the cut's own workbook may replace its own pending cut.
    s.set_active(0);
    let again = insert_shape(&mut s, "B6");
    s.execute("object.copy", json!({ "kind": "shape", "id": again, "cut": true })).unwrap();
    s.execute("macro.save", json!({ "name": "CopyCells", "steps": [{ "command": "edit.copy", "params": { "range": "A1" } }] })).unwrap();
    s.execute("macro.run", json!({ "name": "CopyCells" })).unwrap();
    assert!(s.clipboard.is_some() && s.object_clipboard.is_none(), "its own cut was replaced");
}

#[test]
fn rolling_back_a_later_group_does_not_revive_a_canceled_cut() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    // The source group cuts; a later group in another workbook opens while
    // that cut is pending and snapshots its payload.
    let source = s.group_begin("Cut").unwrap();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    let later = s.group_begin("Later").unwrap();
    // Rolling the source back restores the original and cancels the cut.
    s.set_active(0);
    s.group_rollback(source).unwrap();
    assert_eq!(shape_count(&s), 1, "the original is back");
    // Rolling the later group back must not restore the stale snapshot.
    s.set_active(1);
    s.group_rollback(later).unwrap();
    assert!(s.object_clipboard.is_none(), "the canceled cut is not pending again");
    assert!(s.execute("object.paste", json!({})).is_err(), "no duplicate pastes beside the original");
    assert_eq!(shape_count(&s), 0);
}

#[test]
fn rolling_back_a_group_does_not_restore_a_cut_whose_source_was_undone() {
    let mut s = s();
    s.new_workbook();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    // Paste the cut into a group in the first workbook, then undo the source
    // cut: the original is back, and the clipboard stood empty, so no newer
    // clipboard state was logged.
    s.set_active(0);
    let token = s.group_begin("Paste").unwrap();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "pasted into the group");
    s.set_active(1);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the original is back");
    // Rolling the group back removes the insertion without making the
    // restored original pasteable again.
    s.set_active(0);
    s.group_rollback(token).unwrap();
    assert_eq!(shape_count(&s), 0, "the grouped insertion is gone");
    assert!(s.object_clipboard.is_none(), "the obsolete cut is not pending");
    assert!(s.execute("object.paste", json!({})).is_err(), "no duplicate pastes");
}

#[test]
fn an_open_group_retains_only_bounded_clipboard_snapshots() {
    let mut s = s();
    s.execute("range.setValues", json!({ "range": "A1", "values": [["x"]] })).unwrap();
    let token = s.group_begin("Copying").unwrap();
    for _ in 0..50 {
        s.execute("edit.copy", json!({ "range": "A1" })).unwrap();
    }
    assert!(s.clipboard_log.len() <= 2, "superseded snapshots coalesce, kept {}", s.clipboard_log.len());
    s.group_rollback(token).unwrap();
    assert!(s.clipboard.is_none(), "the group's copies went with its rollback");
}

#[test]
fn a_redirected_move_can_still_finish_after_both_sides_undo() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    // Paste back into the source, undo it, then redirect the cut to B.
    s.execute("object.paste", json!({})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "redirected into the second workbook");
    // Undo the source cut, then B's paste: no destination holds the shape,
    // and the original is back, so nothing may paste or redo yet.
    s.set_active(0);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the original is back");
    s.set_active(1);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 0, "B's copy is gone");
    assert!(s.execute("edit.redo", json!({})).is_err(), "not beside the restored original");
    // Redoing the source cut deletes the original again; one destination
    // paste can then redo, and the other stays blocked.
    s.set_active(0);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 0, "the cut is applied again");
    s.set_active(1);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "B's paste redoes once the originals are gone");
    s.set_active(0);
    assert!(s.execute("edit.redo", json!({})).is_err(), "the first destination cannot also recreate it");
    assert_eq!(shape_count(&s), 0);
}

#[test]
fn rolling_back_two_groups_keeps_an_independent_pending_cut() {
    let mut s = s();
    // Group A opens with an empty clipboard.
    let group_a = s.group_begin("A").unwrap();
    // In workbook B a shape is cut independently, then group B opens and
    // copies cells, superseding the pending cut in the clipboard log.
    s.new_workbook();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    let group_b = s.group_begin("B").unwrap();
    s.execute("edit.copy", json!({ "range": "A1" })).unwrap();
    // Rolling B back exposes the pending cut again; rolling A back right
    // after, with no command between, must not lose it.
    s.group_rollback(group_b).unwrap();
    assert!(s.object_clipboard.is_some(), "the pending cut is exposed again");
    s.set_active(0);
    s.group_rollback(group_a).unwrap();
    assert!(s.object_clipboard.is_some(), "the independent cut survives both rollbacks");
    s.set_active(1);
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the cut still pastes");
}

#[test]
fn redoing_a_source_cut_after_a_group_rollback_restores_its_pending_cut() {
    let mut s = s();
    s.new_workbook();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    // Paste inside a group in the first workbook, undo the source cut, then
    // roll the group back: the insertion and the pending cut both go, but
    // the source deletion can still redo.
    s.set_active(0);
    let token = s.group_begin("Paste").unwrap();
    s.execute("object.paste", json!({})).unwrap();
    s.set_active(1);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the original is back");
    s.set_active(0);
    s.group_rollback(token).unwrap();
    assert_eq!(shape_count(&s), 0, "the grouped insertion is gone");
    assert!(s.object_clipboard.is_none(), "not pasteable beside the original");
    // Redoing the source cut deletes the original and makes the cut pending
    // again, so the move can still finish.
    s.set_active(1);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 0, "the cut is applied again");
    assert!(s.object_clipboard.is_some(), "the cut is pending again");
    s.set_active(0);
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the recovered cut pastes");
}

#[test]
fn redoing_a_source_cut_after_the_destination_undo_restores_its_pending_cut() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    // Undo the source cut, then the destination paste: the payload is
    // suppressed beside the restored original, not discarded.
    s.set_active(0);
    s.execute("edit.undo", json!({})).unwrap();
    s.set_active(1);
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.object_clipboard.is_none(), "not pasteable beside the original");
    // Redoing the source cut makes it pending again.
    s.set_active(0);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 0, "the cut is applied again");
    assert!(s.object_clipboard.is_some(), "the cut is pending again");
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the recovered cut pastes exactly once");
    s.set_active(1);
    assert!(s.execute("edit.redo", json!({})).is_err(), "the old destination cannot also recreate it");
    assert_eq!(shape_count(&s), 0);
}

#[test]
fn closing_an_unsaved_destination_returns_the_cut() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "pasted into the destination");
    // Closing it without saving discards the insertion: the acceptance was
    // never durable, so the cut is pending again rather than acknowledged
    // by a workbook that no longer holds the shape.
    s.execute("file.close", json!({ "force": true })).unwrap();
    assert!(s.object_clipboard.is_some(), "the cut returned with the discard");
    // Undoing and redoing the source cut still recovers it, exactly once.
    s.set_active(0);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the original is back");
    assert!(s.execute("object.paste", json!({})).is_err(), "not beside the restored original");
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 0, "the cut is applied again");
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the returned cut pastes exactly once");
    assert!(s.execute("object.paste", json!({})).is_err(), "and only once");
    // A destination that saved the paste accepted it durably: closing it
    // does not return the cut.
    s.set_active(0);
    let again = insert_shape(&mut s, "B6");
    s.execute("object.copy", json!({ "kind": "shape", "id": again, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("file.close", json!({ "force": true })).unwrap();
    assert!(s.object_clipboard.is_none(), "the saved acceptance stands");
    assert!(s.execute("object.paste", json!({})).is_err(), "no second copy from a saved destination");
}

#[test]
fn a_workbook_action_cannot_discard_another_workbooks_suspended_cut() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the original is back, the cut suspended");
    // Another workbook's macro clearing the clipboard would discard the
    // suspended payload: redoing the deletion would then remove the
    // original with nothing left to paste.
    s.new_workbook();
    s.execute("macro.save", json!({ "name": "ClearIt", "steps": [{ "command": "edit.clearClipboard", "params": {} }] })).unwrap();
    assert!(s.execute("macro.run", json!({ "name": "ClearIt" })).is_err(), "the macro cannot discard the suspended cut");
    s.execute("macro.save", json!({ "name": "CopyCells", "steps": [{ "command": "edit.copy", "params": { "range": "A1" } }] })).unwrap();
    assert!(s.execute("macro.run", json!({ "name": "CopyCells" })).is_err(), "nor by copying cells over it");
    // The suspended cut survives: redoing the deletion makes it pending.
    s.set_active(0);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 0, "the cut is applied again");
    assert!(s.object_clipboard.is_some(), "the cut is pending again");
    s.set_active(1);
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the suspended cut still pastes");
}

#[test]
fn a_pasted_macro_does_not_activate_an_existing_button() {
    let mut s = s();
    let button = button_with_macro(&mut s, "source");
    s.execute("object.copy", json!({ "kind": "control", "id": button })).unwrap();
    // The destination already has a button naming Mark, but no such macro:
    // installing the carried macro under that name would silently activate
    // a button the person neither pasted nor reassigned.
    s.new_workbook();
    let existing = id_of(&s.execute("insert.button", json!({ "at": "B6", "text": "Mark", "macro": "Mark" })).unwrap(), "control");
    let pasted = refs_of(&s.execute("object.paste", json!({})).unwrap());
    let names: Vec<_> = s.doc().unwrap().wb.macros.iter().map(|m| m.name.clone()).collect();
    assert_eq!(names, ["Mark (2)"], "installed under a fresh name, not the dangling one");
    assert!(s.execute("control.press", json!({ "id": existing })).is_err(), "the existing button still names a missing macro");
    s.execute("control.press", json!({ "id": pasted[0].id })).unwrap();
    assert_eq!(
        s.doc().unwrap().wb.sheet(0).unwrap().cell(at("A1")).map(|c| c.value.clone()),
        Some(gridcraft_core::Value::text("source")),
        "the pasted button runs the macro it brought"
    );
}

#[test]
fn clearing_the_clipboard_is_not_undone_by_a_destination_undo() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    // The original comes back, the person explicitly clears the clipboard,
    // and only then is the destination paste undone: that undo must not
    // recover the cleared cut as a suspended payload.
    s.set_active(0);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the original is back");
    s.execute("edit.clearClipboard", json!({})).unwrap();
    s.set_active(1);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 0, "the pasted copy is gone");
    s.set_active(0);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 0, "the cut is applied again");
    assert!(s.object_clipboard.is_none(), "the explicit clear stands");
    s.new_workbook();
    assert!(s.execute("object.paste", json!({})).is_err(), "the cleared cut does not paste");
    assert_eq!(shape_count(&s), 0);
}

#[test]
fn closing_after_pasting_back_into_the_saved_source_returns_the_cut() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    // The deletion is saved; only the paste back is not. Closing without
    // saving discards the insertion, and the saved workbook lacks the
    // original, so the payload must return instead of vanishing.
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "pasted back into the source");
    s.execute("file.close", json!({ "force": true })).unwrap();
    assert!(s.object_clipboard.is_some(), "the cut returned with the discard");
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the returned cut pastes exactly once");
    assert!(s.execute("object.paste", json!({})).is_err(), "and only once");
}

#[test]
fn closing_an_unsaved_destination_returns_every_cut_it_accepted() {
    let mut s = s();
    let first = insert_shape(&mut s, "B2");
    let second = insert_shape(&mut s, "B6");
    s.new_workbook();
    // Two unsaved moves into one destination, clipboard empty at the end.
    s.set_active(0);
    s.execute("object.copy", json!({ "kind": "shape", "id": first, "cut": true })).unwrap();
    s.set_active(1);
    s.execute("object.paste", json!({})).unwrap();
    s.set_active(0);
    s.execute("object.copy", json!({ "kind": "shape", "id": second, "cut": true })).unwrap();
    s.set_active(1);
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 2, "both moves landed");
    s.execute("file.close", json!({ "force": true })).unwrap();
    // Each payload recovers, one paste at a time: neither source is left
    // with its deletion saved-away and nothing to paste.
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the most recent cut pastes");
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 2, "the earlier cut pastes next");
    assert!(s.execute("object.paste", json!({})).is_err(), "and no third copy");
}

#[test]
fn closing_the_source_first_does_not_re_arm_a_consumed_cut() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    // Close the source without saving: its saved original returns, so the
    // transfer is over even though the payload was already consumed.
    s.set_active(0);
    s.execute("file.close", json!({ "force": true })).unwrap();
    // Closing the destination unsaved must not return the payload beside
    // that restored original.
    s.set_active(0);
    s.execute("file.close", json!({ "force": true })).unwrap();
    assert!(s.object_clipboard.is_none(), "no payload beside the restored original");
    s.new_workbook();
    assert!(s.execute("object.paste", json!({})).is_err(), "the consumed cut does not paste again");
    assert_eq!(shape_count(&s), 0);
}

#[test]
fn clearing_the_clipboard_is_not_undone_by_closing_the_destination() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    s.execute("edit.clearClipboard", json!({})).unwrap();
    s.execute("file.close", json!({ "force": true })).unwrap();
    assert!(s.object_clipboard.is_none(), "the explicit clear stands");
    s.new_workbook();
    assert!(s.execute("object.paste", json!({})).is_err(), "the cleared cut does not paste");
    assert_eq!(shape_count(&s), 0);
}

#[test]
fn a_saved_destination_holds_its_claim_until_the_removal_is_saved() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 0, "the paste is undone, unsaved");
    // Redirecting into a third workbook now would leave the transfer in
    // the second workbook's saved file as well.
    s.new_workbook();
    assert!(s.execute("object.paste", json!({})).is_err(), "the saved destination still claims the cut");
    assert_eq!(shape_count(&s), 0);
    // Closing the second workbook discards its undo, restoring the saved
    // insertion and consuming the re-armed payload.
    s.set_active(1);
    s.execute("file.close", json!({ "force": true })).unwrap();
    assert!(s.object_clipboard.is_none(), "the saved acceptance consumed the payload");
    s.set_active(1);
    assert!(s.execute("object.paste", json!({})).is_err(), "no copy beside the saved one");
    assert_eq!(shape_count(&s), 0);
}

#[test]
fn another_workbooks_macro_cannot_invalidate_a_completed_pastes_recovery() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    // The source undo restores the original; the payload now lives only in
    // the destination's history and both clipboard slots are empty.
    s.set_active(0);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the original is back");
    // A third workbook's macro clearing the empty clipboard would move
    // the sequence on and invalidate the recovery, owning neither side.
    s.new_workbook();
    s.execute("macro.save", json!({ "name": "ClearIt", "steps": [{ "command": "edit.clearClipboard", "params": {} }] })).unwrap();
    assert!(s.execute("macro.run", json!({ "name": "ClearIt" })).is_err(), "the macro cannot invalidate the recovery");
    // Recovery still works: destination undo, source redo, paste once.
    s.set_active(1);
    s.execute("edit.undo", json!({})).unwrap();
    s.set_active(0);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 0, "the cut is applied again");
    assert!(s.object_clipboard.is_some(), "the cut is pending again");
    s.set_active(2);
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the recovered cut pastes exactly once");
}

#[test]
fn a_pasted_buttons_macro_brings_no_keyboard_shortcut() {
    let mut s = s();
    s.execute(
        "macro.save",
        json!({ "name": "Mark", "shortcut": "Ctrl+Shift+Q", "steps": [{ "command": "cell.set", "params": { "cell": "A1", "input": "source" } }] }),
    )
    .unwrap();
    let button = id_of(&s.execute("insert.button", json!({ "at": "B2", "text": "Mark", "macro": "Mark" })).unwrap(), "control");
    s.execute("object.copy", json!({ "kind": "control", "id": button })).unwrap();
    s.new_workbook();
    let pasted = refs_of(&s.execute("object.paste", json!({})).unwrap());
    let installed = &s.doc().unwrap().wb.macros[0];
    assert_eq!(installed.name, "Mark");
    assert_eq!(installed.shortcut, None, "the shortcut was not assigned in this workbook");
    s.execute("control.press", json!({ "id": pasted[0].id })).unwrap();
    assert_eq!(
        s.doc().unwrap().wb.sheet(0).unwrap().cell(at("A1")).map(|c| c.value.clone()),
        Some(gridcraft_core::Value::text("source")),
        "the pasted button still runs the macro it brought"
    );
}

#[test]
fn discarding_the_source_deletion_does_not_leave_the_transfer_in_two_files() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    let pasted = refs_of(&s.execute("object.paste", json!({})).unwrap());
    // Closing the source without saving puts the original back in its
    // file. The destination still holds the insertion, but saving it now
    // would leave the transfer durably in both files.
    s.set_active(0);
    s.execute("file.close", json!({ "force": true })).unwrap();
    s.set_active(0);
    assert_eq!(shape_count(&s), 1, "the destination still holds the insertion");
    assert!(s.execute("file.saveBytes", json!({ "format": "xlsx" })).is_err(), "saving it beside the restored original is refused");
    // Deleting the pasted copy releases the save.
    s.execute("object.delete", json!({ "kind": "shape", "id": pasted[0].id })).unwrap();
    s.execute("file.saveBytes", json!({ "format": "xlsx" })).unwrap();

    // A destination that already saved the insertion blocks the source
    // close instead: discarding the deletion would restore the original
    // in its file beside the saved copy.
    let mut s = super::s();
    let shape = insert_shape(&mut s, "B2");
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.set_active(0);
    assert!(s.execute("file.close", json!({ "force": true })).is_err(), "closing discarding the deletion is refused");
    assert_eq!(s.documents().len(), 2, "the source stays open");
    // Undoing the cut instead brings the original back in memory; saving
    // the source then is refused until the original is deleted again.
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the original is back");
    assert!(s.execute("file.saveBytes", json!({ "format": "xlsx" })).is_err(), "saving the restored original is refused");
    s.execute("object.delete", json!({ "kind": "shape", "id": shape })).unwrap();
    s.execute("file.saveBytes", json!({ "format": "xlsx" })).unwrap();
}

#[test]
fn a_refused_range_move_keeps_recovered_cuts() {
    let mut s = s();
    let first = insert_shape(&mut s, "B2");
    let second = insert_shape(&mut s, "B6");
    s.new_workbook();
    s.set_active(0);
    s.execute("object.copy", json!({ "kind": "shape", "id": first, "cut": true })).unwrap();
    s.set_active(1);
    s.execute("object.paste", json!({})).unwrap();
    s.set_active(0);
    s.execute("object.copy", json!({ "kind": "shape", "id": second, "cut": true })).unwrap();
    s.set_active(1);
    s.execute("object.paste", json!({})).unwrap();
    s.execute("file.close", json!({ "force": true })).unwrap();
    // One recovered cut is pending, the other queued behind it. A refused
    // cell drag must not discard the queue.
    s.set_active(0);
    s.execute("range.setValues", json!({ "range": "A1", "values": [["a", "b"]] })).unwrap();
    assert!(s.execute("range.move", json!({ "range": "A1", "to": "B1" })).is_err());
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 2, "both recovered cuts survived the refused move");
    assert!(s.execute("object.paste", json!({})).is_err(), "and no third copy");
}

#[test]
fn rolling_back_a_group_restores_queued_cuts_and_the_clear_sequence() {
    let mut s = s();
    let first = insert_shape(&mut s, "B2");
    let second = insert_shape(&mut s, "B6");
    s.new_workbook();
    s.set_active(0);
    s.execute("object.copy", json!({ "kind": "shape", "id": first, "cut": true })).unwrap();
    s.set_active(1);
    s.execute("object.paste", json!({})).unwrap();
    s.set_active(0);
    s.execute("object.copy", json!({ "kind": "shape", "id": second, "cut": true })).unwrap();
    s.set_active(1);
    s.execute("object.paste", json!({})).unwrap();
    s.execute("file.close", json!({ "force": true })).unwrap();
    // Copying cells inside a group clears the queue; rolling the group
    // back restores it with the active cut.
    s.set_active(0);
    let token = s.group_begin("CopyCells").unwrap();
    s.execute("edit.copy", json!({ "range": "A1" })).unwrap();
    s.group_rollback(token).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 2, "both recovered cuts survived the rollback");

    // A clear inside a rolled-back group does not block close recovery.
    let mut s = super::s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    let token = s.group_begin("ClearIt").unwrap();
    s.execute("edit.clearClipboard", json!({})).unwrap();
    s.group_rollback(token).unwrap();
    s.execute("file.close", json!({ "force": true })).unwrap();
    assert!(s.object_clipboard.is_some(), "the rolled-back clear does not block recovery");
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the recovered cut pastes");
}

#[test]
fn a_reused_object_id_does_not_mark_an_unsaved_paste_saved() {
    let mut s = s();
    // Destination B: a saved shape, deleted without saving.
    s.new_workbook();
    let old = insert_shape(&mut s, "B2");
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("object.delete", json!({ "kind": "shape", "id": old })).unwrap();
    // Cut a different shape from A, save the deletion, close A.
    s.set_active(0);
    let shape = insert_shape(&mut s, "B6");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("file.close", json!({ "force": true })).unwrap();
    // Pasting into B must not reuse the saved shape's id, or closing B
    // unsaved would take the paste for a saved acceptance.
    s.set_active(0);
    let pasted = refs_of(&s.execute("object.paste", json!({})).unwrap());
    assert_ne!(pasted[0].id, old, "the paste does not reuse the saved shape's id");
    s.execute("file.close", json!({ "force": true })).unwrap();
    assert!(s.object_clipboard.is_some(), "the discarded transfer returns");
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the transferred shape pastes exactly once");
    assert!(s.execute("object.paste", json!({})).is_err(), "and only once");
}

#[test]
fn redoing_a_paste_keeps_the_saved_destination_claim() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    // Undo before saving, redo, save, undo again: the saved destination
    // still claims the cut, so redirecting it elsewhere is refused.
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("edit.redo", json!({})).unwrap();
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 0, "the paste is undone, unsaved");
    s.new_workbook();
    let err = s.execute("object.paste", json!({})).unwrap_err().to_string();
    assert!(err.contains("save that workbook"), "the refusal names saving, not closing: {err}");
    assert_eq!(shape_count(&s), 0, "nothing landed beside the saved copy");
    // Saving the removal releases the claim.
    s.set_active(1);
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.set_active(2);
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the cut pastes once the removal is saved");
}

#[test]
fn another_workbooks_macro_cannot_invalidate_an_unsaved_moves_recovery() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    // The deletion is saved; only the destination's insertion is not, so
    // its record is the payload's only remaining custody.
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "pasted into the destination");
    // A third workbook's macro clearing or copying over the empty
    // clipboard would authorise abandoning that payload when the
    // destination is discarded, although it owns neither side.
    s.new_workbook();
    s.execute("macro.save", json!({ "name": "ClearIt", "steps": [{ "command": "edit.clearClipboard", "params": {} }] })).unwrap();
    assert!(s.execute("macro.run", json!({ "name": "ClearIt" })).is_err(), "the macro cannot invalidate the recovery by clearing");
    s.execute("macro.save", json!({ "name": "CopyCells", "steps": [{ "command": "edit.copy", "params": { "range": "A1" } }] })).unwrap();
    assert!(s.execute("macro.run", json!({ "name": "CopyCells" })).is_err(), "nor by copying cells over it");
    // Discarding the destination therefore still returns the cut.
    s.set_active(1);
    s.execute("file.close", json!({ "force": true })).unwrap();
    assert!(s.object_clipboard.is_some(), "the cut returned with the discard");
    s.set_active(1);
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the recovered cut pastes exactly once");
    assert!(s.execute("object.paste", json!({})).is_err(), "and only once");

    // Once the destination saves the insertion, no recovery is needed
    // and the third workbook's macro may clear again.
    let mut s = super::s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.new_workbook();
    s.execute("macro.save", json!({ "name": "ClearIt", "steps": [{ "command": "edit.clearClipboard", "params": {} }] })).unwrap();
    s.execute("macro.run", json!({ "name": "ClearIt" })).unwrap();
}

#[test]
fn a_successor_object_does_not_revive_an_earlier_transfer() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    let pasted = refs_of(&s.execute("object.paste", json!({})).unwrap());
    // Undo the unsaved paste and redirect the cut to a third workbook.
    s.execute("edit.undo", json!({})).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "redirected into the third workbook");
    // A new shape in the first destination must not reuse the freed
    // insertion id the transfer record still cites, or discarding that
    // workbook would return the old payload beside the redirected copy.
    s.set_active(1);
    let successor = insert_shape(&mut s, "B6");
    assert_ne!(successor, pasted[0].id, "the successor does not reuse the cited insertion id");
    s.execute("file.close", json!({ "force": true })).unwrap();
    assert!(s.object_clipboard.is_none(), "the earlier transfer does not return again");
    s.set_active(1);
    assert!(s.execute("object.paste", json!({})).is_err(), "no second copy beside the redirected one");
    assert_eq!(shape_count(&s), 1, "the redirected copy stands alone");
}

#[test]
fn an_already_accepted_cut_does_not_paste_again() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    let payload = s.object_clipboard.clone();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "pasted into the destination");
    // However the payload reaches the clipboard again, the insertion
    // still present there is the transfer standing: no second paste.
    s.object_clipboard = payload;
    s.new_workbook();
    assert!(s.execute("object.paste", json!({})).is_err(), "the accepted cut does not paste beside itself");
    assert_eq!(shape_count(&s), 0);
}

#[test]
fn a_saved_destination_claim_survives_the_destination_closing() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("file.close", json!({ "force": true })).unwrap();
    // The destination is gone, but its file holds the insertion: the
    // source can neither close discarding its deletion nor, after
    // undoing the cut, save or close with the original back.
    s.set_active(0);
    assert!(s.execute("file.close", json!({ "force": true })).is_err(), "closing discarding the deletion is refused");
    assert_eq!(s.documents().len(), 1, "the source stays open");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the original is back");
    assert!(s.execute("file.saveBytes", json!({ "format": "xlsx" })).is_err(), "saving the restored original is refused");
    assert!(s.execute("file.close", json!({ "force": true })).is_err(), "closing with the original in its file is refused");
    // Deleting the original and saving the deletion releases both.
    s.execute("object.delete", json!({ "kind": "shape", "id": shape })).unwrap();
    s.execute("file.saveBytes", json!({ "format": "xlsx" })).unwrap();
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("file.close", json!({ "force": true })).unwrap();
    assert!(s.documents().is_empty(), "the source closes once the deletion is saved");
}

#[test]
fn a_same_workbook_transfer_does_not_block_saving() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "pasted back into the same workbook");
    // Undo the paste and the cut: the original stands again, and the
    // paste record on the redo stack names that same object. One
    // workbook cannot leave the transfer in two files.
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the original is back");
    s.execute("file.saveBytes", json!({ "format": "xlsx" })).unwrap();
}

#[test]
fn guarded_save_formats_follow_the_writer_classifier() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    // Closing the source without saving puts the original back in its
    // file, so saving the destination insertion is refused in every
    // full-fidelity format the writer resolves, however it is spelled.
    s.set_active(0);
    s.execute("file.close", json!({ "force": true })).unwrap();
    s.set_active(0);
    for format in ["xlsx", "XLSX", "xlsm", "xltx", "json"] {
        assert!(s.execute("file.saveBytes", json!({ "format": format })).is_err(), "format {format} is guarded");
    }
    // CSV carries no floating objects and stays unguarded.
    s.execute("file.saveBytes", json!({ "format": "csv" })).unwrap();
}

#[test]
fn an_equation_named_as_shape_and_equation_is_one_object() {
    let mut s = s();
    let equation = id_of(&s.execute("insert.equation", json!({ "latex": "x^2", "cell": "B2" })).unwrap(), "equation");
    // The same equation under both kinds duplicates, cuts and pastes once.
    let made = refs_of(
        &s.execute("object.duplicate", json!({ "objects": [{ "kind": "shape", "id": equation }, { "kind": "equation", "id": equation }] })).unwrap(),
    );
    assert_eq!(made.len(), 1, "one duplicate for one equation");
    s.execute("object.copy", json!({ "objects": [{ "kind": "shape", "id": equation }, { "kind": "equation", "id": equation }], "cut": true }))
        .unwrap();
    assert_eq!(shape_count(&s), 1, "only the duplicate remains after the cut");
    s.new_workbook();
    let pasted = refs_of(&s.execute("object.paste", json!({})).unwrap());
    assert_eq!(pasted.len(), 1, "one pasted equation for one cut object");
    assert_eq!(shape_count(&s), 1);
    // The single-object shape alias stays valid.
    s.set_active(0);
    let remaining = sheet(&s, 0).shapes[0].id;
    s.execute("object.delete", json!({ "kind": "shape", "id": remaining })).unwrap();
    assert_eq!(shape_count(&s), 0, "the alias still deletes the equation");
}

#[test]
fn a_pasted_button_does_not_bind_to_a_same_named_destination_macro() {
    let mut s = s();
    // The source button names a macro the source workbook does not define.
    let button = id_of(&s.execute("insert.button", json!({ "at": "B2", "text": "Ghost", "macro": "Ghost" })).unwrap(), "control");
    s.execute("object.copy", json!({ "kind": "control", "id": button })).unwrap();
    s.new_workbook();
    s.execute("macro.save", json!({ "name": "Ghost", "steps": [{ "command": "cell.set", "params": { "cell": "A1", "input": "destination" } }] }))
        .unwrap();
    let pasted = refs_of(&s.execute("object.paste", json!({})).unwrap());
    let control = sheet(&s, 0).controls.iter().find(|c| c.id == pasted[0].id).unwrap();
    match &control.action {
        Some(gridcraft_model::ControlAction::Macro { name, .. }) => {
            assert!(!name.eq_ignore_ascii_case("Ghost"), "the pasted button does not name the destination macro: {name}");
            assert!(!s.doc().unwrap().wb.macros.iter().any(|m| m.name.eq_ignore_ascii_case(name)), "its binding stays unresolved");
        }
        other => panic!("expected a macro action, got {other:?}"),
    }
    assert!(s.execute("control.press", json!({ "id": pasted[0].id })).is_err(), "pressing it runs nothing");
    assert_eq!(sheet(&s, 0).cell(at("A1")), None, "the destination macro did not run");
}

#[test]
fn no_claim_is_retained_after_the_source_closed_with_its_deletion_saved() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    // The deletion is saved and the source closes before the paste.
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("file.close", json!({ "force": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("file.close", json!({ "force": true })).unwrap();
    assert!(s.saved_destination_claims.is_empty(), "the completed transfer retains no payload");
    assert!(s.object_clipboard.is_none());
}

#[test]
fn reopening_the_destination_and_saving_the_removal_releases_the_claim() {
    let dir = std::env::temp_dir().join(format!("gridcraft-claim-release-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("destination.xlsx").to_string_lossy().into_owned();
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    s.execute("file.save", json!({ "path": path })).unwrap();
    s.execute("file.close", json!({ "force": true })).unwrap();
    // The retained claim guards the source while the file holds the copy.
    s.set_active(0);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the original is back");
    assert!(s.execute("file.saveBytes", json!({ "format": "xlsx" })).is_err(), "saving it beside the saved copy is refused");
    s.execute("edit.redo", json!({})).unwrap();
    // Reopen the destination file, delete the copy there and save that
    // removal: the claim releases and the restored source saves.
    s.execute("file.open", json!({ "path": path })).unwrap();
    assert_eq!(shape_count(&s), 1, "the reopened file holds the copy");
    let copy = sheet(&s, 0).shapes[0].id;
    s.execute("object.delete", json!({ "kind": "shape", "id": copy })).unwrap();
    s.execute("file.save", json!({})).unwrap();
    s.set_active(0);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the original is back again");
    s.execute("file.saveBytes", json!({ "format": "xlsx" })).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn queue_only_recovery_survives_an_unrelated_group_rollback() {
    let mut s = s();
    // Cut Y from S, save the deletion, close S, paste into B unsaved.
    let y = insert_shape(&mut s, "B2");
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("object.copy", json!({ "kind": "shape", "id": y, "cut": true })).unwrap();
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("file.close", json!({ "force": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    // In A, cut X and begin a group with an empty recovery queue.
    s.new_workbook();
    let x = insert_shape(&mut s, "B6");
    s.execute("object.copy", json!({ "kind": "shape", "id": x, "cut": true })).unwrap();
    let token = s.group_begin("Debug").unwrap();
    // Closing B queues Y behind X without changing the active clipboard.
    s.set_active(0);
    s.execute("file.close", json!({ "force": true })).unwrap();
    assert_eq!(s.recovered_object_cuts.len(), 1, "Y queued behind X");
    // Rolling A's group back must not restore the empty starting queue.
    s.group_rollback(token).unwrap();
    assert_eq!(s.recovered_object_cuts.len(), 1, "Y survives the unrelated rollback");
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 2, "both X and Y paste exactly once");
    assert!(s.execute("object.paste", json!({})).is_err(), "and no third copy");
}

#[test]
fn a_cell_copy_does_not_cost_a_discarded_destination_its_recovery() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    // The source deletion is saved; the destination insertion is not, so
    // discarding the destination is the move's only recovery.
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    // An ordinary cell copy is current when the destination is discarded.
    s.execute("range.setValues", json!({ "range": "A1", "values": [["cells"]] })).unwrap();
    s.execute("edit.copy", json!({ "range": "A1" })).unwrap();
    s.execute("file.close", json!({ "force": true })).unwrap();
    assert!(s.clipboard.is_some(), "the cell copy is preserved");
    assert_eq!(s.recovered_object_cuts.len(), 1, "the unfinished move queues behind it");
    // Ending the cell copy promotes the recovered cut instead of
    // abandoning it with the Escape.
    s.set_active(0);
    s.execute("edit.clearClipboard", json!({})).unwrap();
    assert!(s.object_clipboard.is_some(), "the recovered cut is pending");
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the recovered cut pastes exactly once");
    assert!(s.execute("object.paste", json!({})).is_err(), "and only once");
}

#[test]
fn an_acknowledged_download_claims_the_insertion_it_holds() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    // Encoding alone records nothing: undoing and redirecting still works.
    s.execute("file.saveBytes", json!({ "format": "xlsx" })).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "redirected after a plain encode");

    // An acknowledged download is a durable copy: the cut cannot be
    // redirected beside it, and the restored originals cannot save.
    let mut s = super::s();
    let shape = insert_shape(&mut s, "B2");
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    s.execute("file.saveBytes", json!({ "format": "xlsx", "acknowledge": true })).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 0, "the paste is undone in the live workbook");
    s.new_workbook();
    assert!(s.execute("object.paste", json!({})).is_err(), "no second copy beside the downloaded one");
    assert_eq!(shape_count(&s), 0);
    s.set_active(0);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the original is back");
    assert!(s.execute("file.saveBytes", json!({ "format": "xlsx" })).is_err(), "saving it beside the downloaded copy is refused");
    // Discarding the destination does not return the payload either:
    // the downloaded copy is the acceptance standing.
    s.set_active(1);
    s.execute("file.close", json!({ "force": true })).unwrap();
    assert!(s.object_clipboard.is_none(), "the payload does not return beside the download");
}

#[test]
fn a_cancelled_download_leaves_no_claim_and_a_completed_one_claims_the_encoded_insertion() {
    // Cancelled: the picker was open while the paste was undone, and
    // cancelling it leaves the cut redirectable, with no claim.
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    let token = s.execute("file.saveBytes", json!({ "format": "xlsx", "prepareAcknowledge": true })).unwrap()["acknowledgment"].as_u64().unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    s.new_workbook();
    assert!(s.execute("object.paste", json!({})).is_err(), "while delivery is unanswered the cut cannot redirect beside a copy that may still land");
    s.execute("file.acknowledgeSaveBytes", json!({ "acknowledgment": token, "delivered": false })).unwrap();
    assert!(s.saved_destination_claims.is_empty(), "a cancelled save records no claim");
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the cut redirects after the cancellation");
    assert!(
        s.execute("file.acknowledgeSaveBytes", json!({ "acknowledgment": token, "delivered": true })).is_err(),
        "an answered token cannot be answered again"
    );

    // Completed: the claim is for the bytes as encoded, so undoing
    // the paste before the answer does not remove the insertion
    // from the delivered copy.
    let mut s = super::s();
    let shape = insert_shape(&mut s, "B2");
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    let token = s.execute("file.saveBytes", json!({ "format": "xlsx", "prepareAcknowledge": true })).unwrap()["acknowledgment"].as_u64().unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("file.acknowledgeSaveBytes", json!({ "acknowledgment": token, "delivered": true })).unwrap();
    s.new_workbook();
    assert!(s.execute("object.paste", json!({})).is_err(), "no second copy beside the delivered one");
    assert_eq!(shape_count(&s), 0);
}

#[test]
fn a_macro_cannot_acknowledge_a_download() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("file.close", json!({ "force": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    // The macro runner discards the bytes a step returns, so a macro
    // asserting delivery would record a copy nobody received.
    for (name, params) in
        [("Ack", json!({ "format": "xlsx", "acknowledge": true })), ("Prepare", json!({ "format": "xlsx", "prepareAcknowledge": true }))]
    {
        s.execute("macro.save", json!({ "name": name, "steps": [{ "command": "file.saveBytes", "params": params }] })).unwrap();
        assert!(s.execute("macro.run", json!({ "name": name })).is_err(), "{name} cannot acknowledge delivery");
    }
    // Ordinary encoding inside the macro stays available.
    s.execute("macro.save", json!({ "name": "Encode", "steps": [{ "command": "file.saveBytes", "params": { "format": "xlsx" } }] })).unwrap();
    s.execute("macro.run", json!({ "name": "Encode" })).unwrap();
    assert!(s.saved_destination_claims.is_empty() && s.pending_exported_claims.is_empty(), "no claim was recorded");
    // Closing the unsaved destination still returns the payload.
    s.execute("file.close", json!({ "force": true })).unwrap();
    assert!(s.object_clipboard.is_some(), "the unfinished move returns");
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "and pastes exactly once");
}

#[test]
fn saving_an_undone_destination_to_another_file_keeps_the_first_files_claim() {
    let dir = std::env::temp_dir().join(format!("gridcraft-save-as-claim-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let first = dir.join("first.xlsx").to_string_lossy().into_owned();
    let second = dir.join("second.xlsx").to_string_lossy().into_owned();
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    s.execute("file.save", json!({ "path": first })).unwrap();
    // Undo the paste and save the removal to a different file: the
    // first file still holds the insertion, so the cut cannot
    // redirect beside it.
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("file.saveAs", json!({ "path": second })).unwrap();
    s.new_workbook();
    assert!(s.execute("object.paste", json!({})).is_err(), "the first file's copy still claims the transfer");
    assert_eq!(shape_count(&s), 0);
    // Deleting the copy in the first file and saving there releases it.
    s.execute("file.open", json!({ "path": first })).unwrap();
    assert_eq!(shape_count(&s), 1, "the first file still holds the copy");
    let copy = sheet(&s, 0).shapes[0].id;
    s.execute("object.delete", json!({ "kind": "shape", "id": copy })).unwrap();
    s.execute("file.save", json!({})).unwrap();
    s.set_active(2);
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the cut redirects once the first file's copy is gone");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reopening_a_destination_keeps_its_claim_until_the_copy_is_removed_and_saved() {
    let dir = std::env::temp_dir().join(format!("gridcraft-renumbered-claim-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("destination.xlsx").to_string_lossy().into_owned();
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    // The destination's saved shape is deleted unsaved, so the paste
    // takes the next id; saving and closing records that id.
    s.new_workbook();
    let existing = insert_shape(&mut s, "B6");
    s.execute("file.save", json!({ "path": path })).unwrap();
    s.execute("object.delete", json!({ "kind": "shape", "id": existing })).unwrap();
    let pasted = refs_of(&s.execute("object.paste", json!({})).unwrap());
    assert_ne!(pasted[0].id, existing, "the insertion does not reuse the saved shape's id");
    s.execute("file.save", json!({})).unwrap();
    s.execute("file.close", json!({ "force": true })).unwrap();
    s.set_active(0);
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.execute("file.saveBytes", json!({ "format": "xlsx" })).is_err(), "the saved copy guards the restored original");
    s.execute("edit.redo", json!({})).unwrap();
    // Reopening keeps the insertion's identity: the claim stands
    // until the copy is deleted there and that removal saved.
    s.execute("file.open", json!({ "path": path })).unwrap();
    assert_eq!(sheet(&s, 0).shapes[0].id, pasted[0].id, "reopening does not renumber the insertion");
    s.set_active(0);
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.execute("file.saveBytes", json!({ "format": "xlsx" })).is_err(), "renumbering alone does not release the claim");
    s.execute("edit.redo", json!({})).unwrap();
    s.set_active(1);
    s.execute("object.delete", json!({ "kind": "shape", "id": pasted[0].id })).unwrap();
    s.execute("file.save", json!({})).unwrap();
    s.set_active(0);
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("file.saveBytes", json!({ "format": "xlsx" })).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_stale_snapshot_of_the_destination_path_does_not_release_the_claim() {
    let dir = std::env::temp_dir().join(format!("gridcraft-stale-claim-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("shared.xlsx").to_string_lossy().into_owned();
    let source_path = dir.join("source.xlsx").to_string_lossy().into_owned();
    let mut s = s();
    // An empty workbook stays open at the destination path.
    s.execute("file.save", json!({ "path": path })).unwrap();
    s.new_workbook();
    let shape = insert_shape(&mut s, "B2");
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    // Saving the destination over the shared path and closing it
    // leaves the first workbook's empty snapshot stale.
    s.execute("file.save", json!({ "path": path })).unwrap();
    s.execute("file.close", json!({ "force": true })).unwrap();
    s.set_active(1);
    // Saving the source (its deletion standing) must not take the
    // stale snapshot as evidence the insertion was removed.
    s.execute("file.save", json!({ "path": source_path })).unwrap();
    s.execute("file.open", json!({ "path": path })).unwrap();
    assert_eq!(s.active_index(), 0, "the shared path is already open");
    s.set_active(1);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the original is back");
    assert!(s.execute("file.saveBytes", json!({ "format": "xlsx" })).is_err(), "the copy in the shared file still guards it");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn closing_the_source_without_its_originals_returns_the_destination_payload() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    // Save the deletion in the source, undo the cut there, then close
    // it discarding that undo: its saved file lacks the originals.
    s.set_active(0);
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the original is back in the live source");
    s.execute("file.close", json!({ "force": true })).unwrap();
    // The destination closing unsaved returns the payload as pending,
    // not suspended behind the closed source's redo step.
    s.set_active(0);
    s.execute("file.close", json!({ "force": true })).unwrap();
    assert!(s.object_clipboard.is_some(), "the payload returns");
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "and pastes exactly once");
    assert!(s.execute("object.paste", json!({})).is_err(), "and only once");
}

#[test]
fn a_download_of_a_same_workbook_cut_claims_it_before_redirection() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.doc_mut().unwrap().saved = s.doc().unwrap().wb.clone();
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    s.execute("object.paste", json!({})).unwrap();
    s.execute("file.saveBytes", json!({ "format": "xlsx", "acknowledge": true })).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    s.new_workbook();
    assert!(s.execute("object.paste", json!({})).is_err(), "the downloaded copy holds the insertion");
    assert_eq!(shape_count(&s), 0);
    // Restoring the originals in the source cannot save beside it either.
    s.set_active(0);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shape_count(&s), 1, "the original is back");
    assert!(s.execute("file.saveBytes", json!({ "format": "xlsx" })).is_err(), "saving it beside the downloaded copy is refused");
}

#[test]
fn recoverable_cut_ids_names_each_held_cut_once() {
    let mut s = s();
    let shape = insert_shape(&mut s, "B2");
    s.execute("object.copy", json!({ "kind": "shape", "id": shape, "cut": true })).unwrap();
    let copy_id = s.object_clipboard.as_ref().unwrap().copy_id();
    s.new_workbook();
    s.execute("object.paste", json!({})).unwrap();
    assert_eq!(s.recoverable_cut_ids(), [copy_id], "the committed paste's cut is recoverable, named once");
}

#[test]
fn deleting_an_equation_by_its_shape_alias_replies_with_the_supplied_reference() {
    let mut s = s();
    let equation = id_of(&s.execute("insert.equation", json!({ "latex": "x^2", "cell": "B2" })).unwrap(), "equation");
    let out = s.execute("object.delete", json!({ "kind": "shape", "id": equation })).unwrap();
    assert_eq!(out["deleted"], json!({ "kind": "shape", "id": equation }), "the reply keeps the reference as supplied");
    assert!(sheet(&s, 0).shapes.is_empty(), "the equation is deleted");
}
