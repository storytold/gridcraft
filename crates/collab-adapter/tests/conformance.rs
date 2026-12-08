//! The five scenarios the collaboration branch ran with two replicas and a server, re-run here
//! as an in-process room: the ordered change sets are the seam, so a test can deliver them
//! directly. The names and the assertions are the branch's; only the transport is gone.

use gridcraft_collab_adapter::{
    ApplyError, Axis, CellInput, ChangeSet, DocumentImage, EditError, Op, Origin, Presence, PresenceKind, PresenceValue, Replica, Role, Room,
    SheetKey,
};
use gridcraft_core::{CellError, CellRef, RangeRef, Value};
use gridcraft_model::{
    Anchor, AnchorMode, Cell, CellPicture, Chart, ChartKind, LegendPos, PivotTable, Preserved, PreservedPart, PyCode, Series, Table, TableColumn,
    TotalsFn, Workbook,
};
use std::sync::Arc;

fn key(index: u64) -> SheetKey {
    SheetKey(index)
}

fn at(a1: &str) -> CellRef {
    CellRef::parse(a1).expect("a cell address")
}

fn address(range: &str) -> RangeRef {
    RangeRef::parse(range).expect("a range address")
}

fn cell(sheet: u64, a1: &str, input: &str) -> Op {
    Op::Cell { sheet: key(sheet), at: at(a1), input: CellInput::Auto(input.to_string()) }
}

/// The authored set is applied by its author and delivered to the peer, as the room does.
fn commit(from: &mut Replica, to: &mut Replica, ops: Vec<Op>) {
    let change = from.author(ops).expect("the author commits");
    let applied = to.apply_remote(&change).expect("the peer applies");
    assert_eq!(applied.version, change.version);
}

fn undo(from: &mut Replica, to: &mut Replica) {
    let change = from.undo().expect("undo");
    assert_eq!(change.origin, Origin::Undo);
    to.apply_remote(&change).expect("the peer applies the undo");
}

fn redo(from: &mut Replica, to: &mut Replica) {
    let change = from.redo().expect("redo");
    assert_eq!(change.origin, Origin::Redo);
    to.apply_remote(&change).expect("the peer applies the redo");
}

#[test]
fn two_replicas_converge_on_cells_and_formulas() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);

    commit(&mut ann, &mut bob, vec![cell(0, "A1", "42")]);
    assert_eq!(ann.value(key(0), "A1"), Some(Value::Number(42.0)), "the author sees it at once");
    assert_eq!(bob.value(key(0), "A1"), Some(Value::Number(42.0)));
    assert_eq!(ann.version(), 1);
    assert_eq!(bob.version(), 1);

    commit(&mut bob, &mut ann, vec![cell(0, "B1", "=A1*2")]);
    assert_eq!(ann.value(key(0), "B1"), Some(Value::Number(84.0)));
    assert_eq!(bob.value(key(0), "B1"), Some(Value::Number(84.0)));

    commit(&mut ann, &mut bob, vec![cell(0, "A1", "10")]);
    assert_eq!(ann.value(key(0), "B1"), Some(Value::Number(20.0)), "the dependent formula follows");
    assert_eq!(bob.value(key(0), "B1"), Some(Value::Number(20.0)));
    assert_eq!(ann.version(), 3);
    assert_eq!(bob.version(), 3);
}

#[test]
fn a_structural_command_lands_on_both_replicas() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);

    commit(&mut ann, &mut bob, vec![cell(0, "A1", "3"), cell(0, "B1", "=Sheet1!A1*2")]);
    assert_eq!(bob.value(key(0), "B1"), Some(Value::Number(6.0)));

    commit(&mut ann, &mut bob, vec![Op::RenameSheet { sheet: key(0), name: "Renamed".into() }]);
    assert_eq!(ann.sheet_name(key(0)), Some("Renamed"));
    assert_eq!(bob.sheet_name(key(0)), Some("Renamed"));
    assert_eq!(ann.value(key(0), "B1"), Some(Value::Number(6.0)), "the formula follows the rename");
    assert_eq!(bob.value(key(0), "B1"), Some(Value::Number(6.0)));
    let formula = ann.workbook().sheet(0).and_then(|sheet| sheet.cell(at("B1"))).and_then(|cell| cell.formula.clone());
    assert_eq!(formula.map(|formula| formula.text.clone()), Some("Renamed!A1*2".into()));
    assert_eq!(ann.version(), 2);
    assert_eq!(bob.version(), 2);
}

#[test]
fn a_viewer_is_refused_locally_and_still_receives() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut vic = Replica::blank("vic", Role::Viewer);

    assert_eq!(vic.author(vec![cell(0, "A1", "1")]), Err(EditError::Viewer));
    commit(&mut ann, &mut vic, vec![cell(0, "A1", "7")]);
    assert_eq!(vic.value(key(0), "A1"), Some(Value::Number(7.0)));
    assert_eq!(vic.version(), 1);
}

#[test]
fn undo_reverses_only_the_actors_own_step() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);

    commit(&mut ann, &mut bob, vec![cell(0, "A1", "5")]);
    commit(&mut bob, &mut ann, vec![cell(0, "B2", "9")]);
    assert_eq!(ann.value(key(0), "A1"), Some(Value::Number(5.0)));

    undo(&mut ann, &mut bob);
    assert_eq!(ann.value(key(0), "A1"), Some(Value::Empty));
    assert_eq!(bob.value(key(0), "A1"), Some(Value::Empty));
    assert_eq!(bob.value(key(0), "B2"), Some(Value::Number(9.0)), "bob's edit stays");
    assert_eq!(ann.version(), 3);

    // Nothing left to undo: the replica refuses and does not change.
    assert_eq!(ann.undo(), Err(EditError::NothingToUndo));
}

#[test]
fn redo_puts_the_step_back_on_every_replica() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);

    commit(&mut ann, &mut bob, vec![cell(0, "A1", "5")]);
    undo(&mut ann, &mut bob);
    assert_eq!(ann.value(key(0), "A1"), Some(Value::Empty));
    assert_eq!(bob.value(key(0), "A1"), Some(Value::Empty));
    redo(&mut ann, &mut bob);
    assert_eq!(ann.value(key(0), "A1"), Some(Value::Number(5.0)));
    assert_eq!(bob.value(key(0), "A1"), Some(Value::Number(5.0)));
    assert_eq!(ann.version(), 3);
}

#[test]
fn a_merge_clears_every_cell_but_the_anchor_and_converges() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    commit(&mut ann, &mut bob, vec![cell(0, "A1", "1"), cell(0, "B1", "2"), cell(0, "A2", "3"), cell(0, "B2", "4")]);

    let range = address("A1:B2");
    commit(&mut ann, &mut bob, vec![Op::Merge { sheet: key(0), range }]);
    assert_eq!(ann.value(key(0), "A1"), Some(Value::Number(1.0)), "the upper-left value survives");
    for address in ["B1", "A2", "B2"] {
        assert_eq!(ann.value(key(0), address), Some(Value::Empty));
        assert_eq!(bob.value(key(0), address), Some(Value::Empty));
    }
    assert_eq!(ann.workbook().sheet(0).map(|sheet| sheet.merges.clone()), Some(vec![range]));
    assert_eq!(bob.workbook().sheet(0).map(|sheet| sheet.merges.clone()), Some(vec![range]));

    commit(&mut ann, &mut bob, vec![Op::Unmerge { sheet: key(0), range }]);
    assert_eq!(ann.workbook().sheet(0).map(|sheet| sheet.merges.len()), Some(0));
    assert_eq!(bob.workbook().sheet(0).map(|sheet| sheet.merges.len()), Some(0));
}

#[test]
fn an_added_sheet_keeps_its_key_and_both_replicas_address_it() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    let data = ann.next_sheet_key();
    commit(&mut ann, &mut bob, vec![Op::AddSheet { key: data, name: "Data".into() }]);
    assert_eq!(ann.sheet_name(data), Some("Data"));
    assert_eq!(bob.sheet_name(data), Some("Data"));
    assert_eq!(bob.sheet_key("Data"), Some(data));

    commit(&mut ann, &mut bob, vec![cell(data.0, "A1", "7")]);
    assert_eq!(ann.value(data, "A1"), Some(Value::Number(7.0)));
    assert_eq!(bob.value(data, "A1"), Some(Value::Number(7.0)));
}

#[test]
fn a_replayed_change_set_changes_nothing() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    let change = ann.author(vec![cell(0, "A1", "5")]).expect("the author commits");
    bob.apply_remote(&change).expect("the peer applies");
    let replay = bob.apply_remote(&change).expect("a replay is ignored, not an error");
    assert!(replay.duplicate);
    assert_eq!(replay.version, 1);
    assert_eq!(bob.value(key(0), "A1"), Some(Value::Number(5.0)));
}

#[test]
fn a_version_gap_is_refused() {
    let mut bob = Replica::blank("bob", Role::Editor);
    let ahead = ChangeSet { version: 2, actor: "ann".into(), origin: Origin::Edit, ops: vec![cell(0, "A1", "5")] };
    assert_eq!(bob.apply_remote(&ahead), Err(ApplyError::VersionGap { current: 0, got: 2 }));
    assert_eq!(bob.value(key(0), "A1"), Some(Value::Empty));
}

#[test]
fn undo_refuses_a_cell_a_peer_changed_since() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    commit(&mut ann, &mut bob, vec![cell(0, "A1", "5")]);
    commit(&mut bob, &mut ann, vec![cell(0, "A1", "6")]);
    assert_eq!(ann.undo(), Err(EditError::CellChanged { sheet: key(0), at: at("A1") }));
    assert_eq!(ann.value(key(0), "A1"), Some(Value::Number(6.0)));
    assert_eq!(bob.value(key(0), "A1"), Some(Value::Number(6.0)));
}

#[test]
fn a_change_set_survives_the_wire() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    let change = ann.author(vec![cell(0, "A1", "=1+2"), cell(0, "B1", "hello")]).expect("the author commits");
    let wire = serde_json::to_string(&change).expect("serialise");
    let received: ChangeSet = serde_json::from_str(&wire).expect("deserialise");
    bob.apply_remote(&received).expect("the peer applies the wire form");
    assert_eq!(bob.value(key(0), "A1"), Some(Value::Number(3.0)));
    assert_eq!(bob.value(key(0), "B1"), Some(Value::Text("hello".into())));
}

#[test]
fn undo_survives_a_recalculated_formula_result() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    commit(&mut ann, &mut bob, vec![cell(0, "A1", "3")]);
    commit(&mut ann, &mut bob, vec![cell(0, "B1", "=A1*2")]);
    assert_eq!(ann.value(key(0), "B1"), Some(Value::Number(6.0)));

    commit(&mut bob, &mut ann, vec![cell(0, "A1", "4")]);
    assert_eq!(ann.value(key(0), "B1"), Some(Value::Number(8.0)), "only the cached result moved");

    undo(&mut ann, &mut bob);
    assert_eq!(ann.value(key(0), "B1"), Some(Value::Empty));
    assert_eq!(bob.value(key(0), "B1"), Some(Value::Empty));
    assert_eq!(ann.value(key(0), "A1"), Some(Value::Number(4.0)), "bob's edit stays");
}

#[test]
fn undo_refuses_a_peer_write_that_returned_to_the_recorded_value() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    commit(&mut ann, &mut bob, vec![cell(0, "A1", "5")]);
    commit(&mut bob, &mut ann, vec![cell(0, "A1", "6")]);
    commit(&mut bob, &mut ann, vec![cell(0, "A1", "5")]);

    assert_eq!(ann.undo(), Err(EditError::CellChanged { sheet: key(0), at: at("A1") }));
    assert_eq!(ann.value(key(0), "A1"), Some(Value::Number(5.0)), "bob's write stays");
}

#[test]
fn a_remote_rename_starts_a_new_history() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    commit(&mut ann, &mut bob, vec![cell(0, "A1", "3"), cell(0, "B1", "=Sheet1!A1*2")]);
    commit(&mut bob, &mut ann, vec![Op::RenameSheet { sheet: key(0), name: "Data".into() }]);

    assert_eq!(ann.undo(), Err(EditError::NothingToUndo), "the saved references would come back as #REF!");
    assert_eq!(ann.value(key(0), "B1"), Some(Value::Number(6.0)));
    let formula = ann.workbook().sheet(0).and_then(|sheet| sheet.cell(at("B1"))).and_then(|cell| cell.formula.clone());
    assert_eq!(formula.map(|formula| formula.text.clone()), Some("Data!A1*2".into()));
}

#[test]
fn undo_restores_a_cell_picture_the_write_removed() {
    let picture = Arc::new(CellPicture { data: vec![1, 2, 3], mime: "image/png".into(), alt: "a chart".into() });
    let mut wb = Workbook::new();
    wb.sheet_mut(0).expect("the blank workbook has a sheet").set_picture(at("A1"), Arc::clone(&picture));
    let mut ann = Replica::new("ann", Role::Editor, wb.clone());
    let mut bob = Replica::new("bob", Role::Editor, wb);

    commit(&mut ann, &mut bob, vec![cell(0, "A1", "9")]);
    assert_eq!(ann.value(key(0), "A1"), Some(Value::Number(9.0)));
    assert!(ann.workbook().sheet(0).is_some_and(|sheet| sheet.cell_pictures.is_empty()), "the write removes the picture");

    undo(&mut ann, &mut bob);
    assert_eq!(ann.value(key(0), "A1"), Some(Value::Error(CellError::Value)), "the picture's fallback is back");
    assert_eq!(ann.workbook().sheet(0).and_then(|sheet| sheet.cell_pictures.get(&at("A1"))), Some(&picture));
    assert_eq!(bob.workbook().sheet(0).and_then(|sheet| sheet.cell_pictures.get(&at("A1"))), Some(&picture));
}

#[test]
fn inserted_rows_shift_cells_and_references_on_both_replicas() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    commit(&mut ann, &mut bob, vec![cell(0, "A1", "7"), cell(0, "B2", "=A1*2")]);
    assert_eq!(bob.value(key(0), "B2"), Some(Value::Number(14.0)));

    commit(&mut ann, &mut bob, vec![Op::InsertLines { sheet: key(0), axis: Axis::Rows, at: 0, count: 1 }]);
    for replica in [&ann, &bob] {
        assert_eq!(replica.value(key(0), "A1"), Some(Value::Empty), "the inserted row is blank");
        assert_eq!(replica.value(key(0), "A2"), Some(Value::Number(7.0)), "the content moved down");
        assert_eq!(replica.value(key(0), "B3"), Some(Value::Number(14.0)), "the formula followed its cell and reference");
    }
    let formula = bob.workbook().sheet(0).and_then(|sheet| sheet.cell(at("B3"))).and_then(|cell| cell.formula.clone());
    assert_eq!(formula.map(|formula| formula.text.clone()), Some("A2*2".into()));
    assert_eq!(ann.version(), 2);
    assert_eq!(bob.version(), 2);
}

#[test]
fn deleted_rows_remove_content_and_shrink_references() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    commit(&mut ann, &mut bob, vec![cell(0, "A1", "1"), cell(0, "A2", "2"), cell(0, "A3", "3"), cell(0, "B1", "=SUM(A1:A3)")]);
    assert_eq!(bob.value(key(0), "B1"), Some(Value::Number(6.0)));

    commit(&mut ann, &mut bob, vec![Op::DeleteLines { sheet: key(0), axis: Axis::Rows, at: 1, count: 1 }]);
    for replica in [&ann, &bob] {
        assert_eq!(replica.value(key(0), "A2"), Some(Value::Number(3.0)), "the row below moved up");
        assert_eq!(replica.value(key(0), "A3"), Some(Value::Empty));
        assert_eq!(replica.value(key(0), "B1"), Some(Value::Number(4.0)), "the deleted row left the sum");
    }
    let formula = ann.workbook().sheet(0).and_then(|sheet| sheet.cell(at("B1"))).and_then(|cell| cell.formula.clone());
    assert_eq!(formula.map(|formula| formula.text.clone()), Some("SUM(A1:A2)".into()));
}

#[test]
fn inserted_columns_shift_cells_and_references_on_both_replicas() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    commit(&mut ann, &mut bob, vec![cell(0, "A1", "1"), cell(0, "B1", "2"), cell(0, "C1", "=A1+B1")]);
    commit(&mut ann, &mut bob, vec![Op::InsertLines { sheet: key(0), axis: Axis::Cols, at: 1, count: 1 }]);
    for replica in [&ann, &bob] {
        assert_eq!(replica.value(key(0), "B1"), Some(Value::Empty));
        assert_eq!(replica.value(key(0), "C1"), Some(Value::Number(2.0)));
        assert_eq!(replica.value(key(0), "D1"), Some(Value::Number(3.0)));
    }
    let formula = bob.workbook().sheet(0).and_then(|sheet| sheet.cell(at("D1"))).and_then(|cell| cell.formula.clone());
    assert_eq!(formula.map(|formula| formula.text.clone()), Some("A1+C1".into()));
}

#[test]
fn a_deleted_sheet_leaves_a_reference_error_and_keeps_the_other_keys() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    let data = ann.next_sheet_key();
    commit(&mut ann, &mut bob, vec![Op::AddSheet { key: data, name: "Data".into() }]);
    commit(&mut ann, &mut bob, vec![cell(data.0, "A1", "5"), cell(0, "B1", "=Data!A1")]);
    assert_eq!(bob.value(key(0), "B1"), Some(Value::Number(5.0)));

    commit(&mut ann, &mut bob, vec![Op::DeleteSheet { sheet: data }]);
    for replica in [&ann, &bob] {
        assert_eq!(replica.value(key(0), "B1"), Some(Value::Error(CellError::Ref)));
        assert_eq!(replica.sheet_name(data), None);
    }
    assert_eq!(bob.sheet_key("Data"), None);
    assert_eq!(bob.sheet_key("Sheet1"), Some(key(0)), "the remaining sheet keeps its key");
    assert_eq!(bob.value(key(0), "B1"), Some(Value::Error(CellError::Ref)));
}

#[test]
fn a_moved_sheet_keeps_its_key_and_its_references() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    let data = ann.next_sheet_key();
    commit(&mut ann, &mut bob, vec![Op::AddSheet { key: data, name: "Data".into() }]);
    commit(&mut ann, &mut bob, vec![cell(data.0, "A1", "5"), cell(0, "B1", "=Data!A1")]);

    commit(&mut ann, &mut bob, vec![Op::MoveSheet { sheet: data, to: 0 }]);
    for replica in [&ann, &bob] {
        assert_eq!(replica.document().sheet_key_at(0), Some(data));
        assert_eq!(replica.sheet_key("Data"), Some(data), "the key, not the index, addresses the sheet");
        assert_eq!(replica.value(key(0), "B1"), Some(Value::Number(5.0)), "a move does not rewrite references");
    }
}

#[test]
fn a_structural_undo_restores_the_deleted_row_on_every_replica() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    commit(&mut ann, &mut bob, vec![cell(0, "A1", "1"), cell(0, "A2", "2")]);
    commit(&mut ann, &mut bob, vec![Op::DeleteLines { sheet: key(0), axis: Axis::Rows, at: 0, count: 1 }]);
    assert_eq!(bob.value(key(0), "A1"), Some(Value::Number(2.0)));

    undo(&mut ann, &mut bob);
    for replica in [&ann, &bob] {
        assert_eq!(replica.value(key(0), "A1"), Some(Value::Number(1.0)));
        assert_eq!(replica.value(key(0), "A2"), Some(Value::Number(2.0)));
    }

    redo(&mut ann, &mut bob);
    for replica in [&ann, &bob] {
        assert_eq!(replica.value(key(0), "A1"), Some(Value::Number(2.0)));
        assert_eq!(replica.value(key(0), "A2"), Some(Value::Empty));
    }
}

#[test]
fn a_structural_undo_is_refused_after_a_peer_write() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    commit(&mut ann, &mut bob, vec![cell(0, "A1", "1"), cell(0, "A2", "2")]);
    commit(&mut ann, &mut bob, vec![Op::DeleteLines { sheet: key(0), axis: Axis::Rows, at: 0, count: 1 }]);
    commit(&mut bob, &mut ann, vec![cell(0, "B1", "9")]);

    assert_eq!(ann.undo(), Err(EditError::StructureChanged));
    assert_eq!(ann.value(key(0), "A1"), Some(Value::Number(2.0)), "bob's document stays as it is");
    assert_eq!(ann.value(key(0), "B1"), Some(Value::Number(9.0)));
}

#[test]
fn a_structural_change_set_and_its_undo_survive_the_wire() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    commit(&mut ann, &mut bob, vec![cell(0, "A1", "1"), cell(0, "A2", "2")]);

    let insert = ann.author(vec![Op::InsertLines { sheet: key(0), axis: Axis::Rows, at: 1, count: 1 }]).expect("insert");
    let wire = serde_json::to_string(&insert).expect("serialise");
    let received: ChangeSet = serde_json::from_str(&wire).expect("deserialise");
    bob.apply_remote(&received).expect("the peer applies the structural set");

    let undo = ann.undo().expect("undo the insert");
    let wire = serde_json::to_string(&undo).expect("serialise the image");
    let received: ChangeSet = serde_json::from_str(&wire).expect("deserialise the image");
    bob.apply_remote(&received).expect("the peer applies the structural undo");
    for replica in [&ann, &bob] {
        assert_eq!(replica.value(key(0), "A1"), Some(Value::Number(1.0)));
        assert_eq!(replica.value(key(0), "A2"), Some(Value::Number(2.0)));
    }
}

#[test]
fn the_last_visible_sheet_cannot_be_deleted() {
    let mut bob = Replica::blank("bob", Role::Editor);
    let delete = ChangeSet { version: 1, actor: "ann".into(), origin: Origin::Edit, ops: vec![Op::DeleteSheet { sheet: key(0) }] };
    assert_eq!(bob.apply_remote(&delete), Err(ApplyError::LastSheet));
    assert_eq!(bob.sheet_key("Sheet1"), Some(key(0)));
    assert_eq!(bob.version(), 0);
}

#[test]
fn a_reversed_range_is_refused_before_it_can_underflow() {
    let mut bob = Replica::blank("bob", Role::Editor);
    let reversed = RangeRef { start: CellRef::new(1, 0), end: CellRef::new(0, 0) };
    let merge = ChangeSet { version: 1, actor: "ann".into(), origin: Origin::Edit, ops: vec![Op::Merge { sheet: key(0), range: reversed }] };
    assert_eq!(bob.apply_remote(&merge), Err(ApplyError::InvalidRange(reversed)));
    let unmerge = ChangeSet { version: 1, actor: "ann".into(), origin: Origin::Edit, ops: vec![Op::Unmerge { sheet: key(0), range: reversed }] };
    assert_eq!(bob.apply_remote(&unmerge), Err(ApplyError::InvalidRange(reversed)));
    assert_eq!(bob.workbook().sheet(0).map(|sheet| sheet.merges.len()), Some(0));
}

#[test]
fn presence_is_latest_wins_per_peer_and_kind() {
    let mut room = Room::new();
    room.join("ann", Role::Editor);
    room.join("bob", Role::Viewer);

    room.announce("ann", PresenceValue::Cursor(at("A1"))).expect("a cursor");
    room.announce("ann", PresenceValue::Cursor(at("B2"))).expect("a newer cursor replaces it");
    room.announce("ann", PresenceValue::Selection(address("A1:C3"))).expect("a selection is its own kind");
    room.announce("bob", PresenceValue::Cursor(at("C3"))).expect("a viewer has presence");

    assert_eq!(room.presence().get("ann", PresenceKind::Cursor), Some(&PresenceValue::Cursor(at("B2"))));
    assert_eq!(room.presence().get("ann", PresenceKind::Selection), Some(&PresenceValue::Selection(address("A1:C3"))));
    assert_eq!(room.presence().get("bob", PresenceKind::Cursor), Some(&PresenceValue::Cursor(at("C3"))));
    assert_eq!(room.presence().peers(), vec!["ann", "bob"]);
}

#[test]
fn presence_never_touches_the_document_or_its_version() {
    let mut room = Room::new();
    room.join("ann", Role::Editor);
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    commit(&mut ann, &mut bob, vec![cell(0, "A1", "1")]);

    let image = ann.document().image();
    room.announce("ann", PresenceValue::Sheet(key(0))).expect("presence");
    room.announce("ann", PresenceValue::Viewport { top: at("A1"), rows: 20, cols: 8 }).expect("presence");

    assert_eq!(ann.version(), 1, "presence does not advance the document version");
    assert_eq!(ann.document().image(), image, "presence never enters the document");
}

#[test]
fn a_viewer_has_presence_but_the_relay_refuses_its_write() {
    let mut room = Room::new();
    room.join("ann", Role::Editor);
    room.join("vic", Role::Viewer);
    room.announce("vic", PresenceValue::Cursor(at("D4"))).expect("a viewer may send presence");

    let forged = ChangeSet { version: 1, actor: "ann".into(), origin: Origin::Edit, ops: vec![cell(0, "A1", "9")] };
    assert_eq!(room.submit("vic", forged), Err(ApplyError::Forbidden("vic".into())));
    assert_eq!(room.presence().get("vic", PresenceKind::Cursor), Some(&PresenceValue::Cursor(at("D4"))), "the viewer stays visible");
}

#[test]
fn the_relay_takes_the_author_from_the_session_not_the_change_set() {
    let mut room = Room::new();
    room.join("ann", Role::Editor);
    room.join("vic", Role::Viewer);

    let change = ChangeSet { version: 1, actor: "vic".into(), origin: Origin::Edit, ops: vec![cell(0, "A1", "7")] };
    let accepted = room.submit("ann", change).expect("the session author writes");
    assert_eq!(accepted.actor, "ann", "the body's author is not trusted");
}

#[test]
fn a_revoked_peer_loses_its_write_and_its_presence() {
    let mut room = Room::new();
    room.join("ann", Role::Editor);
    room.announce("ann", PresenceValue::Cursor(at("A1"))).expect("presence");

    room.revoke("ann");
    assert_eq!(room.role("ann"), None);
    assert!(room.presence().peers().is_empty(), "revocation clears presence");

    let change = ChangeSet { version: 1, actor: "ann".into(), origin: Origin::Edit, ops: vec![cell(0, "A1", "1")] };
    assert_eq!(room.submit("ann", change), Err(ApplyError::NotInSession("ann".into())));
    assert_eq!(room.announce("ann", PresenceValue::Cursor(at("A2"))), Err(ApplyError::NotInSession("ann".into())));
}

#[test]
fn a_joining_peer_receives_the_presence_of_the_others() {
    let mut room = Room::new();
    room.join("ann", Role::Editor);
    room.join("bob", Role::Editor);
    room.join("vic", Role::Viewer);
    room.announce("ann", PresenceValue::Cursor(at("A1"))).expect("presence");
    room.announce("ann", PresenceValue::Selection(address("A1:B2"))).expect("presence");
    room.announce("bob", PresenceValue::Sheet(key(0))).expect("presence");

    let snapshot = room.snapshot_for("vic").expect("a viewer is handed presence on join");
    assert_eq!(snapshot.len(), 3);
    assert!(snapshot.iter().all(|(peer, _)| peer != "vic"), "a joiner does not receive its own stale entries");
    assert!(snapshot.contains(&("ann".into(), PresenceValue::Cursor(at("A1")))));
    assert!(snapshot.contains(&("bob".into(), PresenceValue::Sheet(key(0)))));
}

#[test]
fn a_silent_peer_expires_after_the_ttl() {
    let mut presence = Presence::default();
    presence.announce("ann", PresenceValue::Cursor(at("A1")));
    presence.announce("bob", PresenceValue::Cursor(at("B1")));
    presence.touch("ann", 10);
    presence.touch("bob", 20);

    presence.expire(39, 30);
    assert!(presence.get("ann", PresenceKind::Cursor).is_some(), "under the ttl");
    presence.expire(40, 30);
    assert!(presence.get("ann", PresenceKind::Cursor).is_none(), "silent for the full ttl");
    assert!(presence.get("bob", PresenceKind::Cursor).is_some(), "bob is newer");
}

#[test]
fn the_relay_refuses_a_reserved_op_from_an_editor() {
    let mut room = Room::new();
    room.join("ann", Role::Editor);
    let change = ChangeSet {
        version: 1,
        actor: "ann".into(),
        origin: Origin::Undo,
        ops: vec![Op::RestoreCell { sheet: key(0), at: at("A1"), cell: None, picture: None }],
    };
    assert_eq!(room.submit("ann", change), Err(ApplyError::ReservedOp));
}

#[test]
fn a_rename_after_undo_rewrites_the_restored_formula() {
    // An undo restores a formula whose parsed tree was stripped by normalization; `Formula::expr`
    // re-parses the text, so a later rename still follows the sheet on every replica.
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    commit(&mut ann, &mut bob, vec![cell(0, "A1", "5")]);
    commit(&mut ann, &mut bob, vec![cell(0, "B1", "=Sheet1!A1*2")]);
    commit(&mut ann, &mut bob, vec![cell(0, "B1", "99")]);
    undo(&mut ann, &mut bob);
    assert_eq!(ann.value(key(0), "B1"), Some(Value::Number(10.0)));

    commit(&mut ann, &mut bob, vec![Op::RenameSheet { sheet: key(0), name: "Data".into() }]);
    let text = |replica: &Replica| {
        replica.workbook().sheet(0).and_then(|sheet| sheet.cell(at("B1"))).and_then(|cell| cell.formula.clone()).map(|formula| formula.text.clone())
    };
    assert_eq!(text(&ann), Some("Data!A1*2".into()));
    assert_eq!(text(&bob), Some("Data!A1*2".into()));
}

#[test]
fn a_commit_round_trips_values_formulas_merges_and_sheet_keys() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    commit(&mut ann, &mut bob, vec![cell(0, "A1", "42"), cell(0, "B1", "=A1*2")]);
    commit(&mut ann, &mut bob, vec![Op::Merge { sheet: key(0), range: address("C1:D1") }]);
    commit(&mut ann, &mut bob, vec![Op::AddSheet { key: key(7), name: "Data".into() }]);

    let saved = ann.commit().expect("the workbook saves as .xlsx");
    assert_eq!(saved.version, 3);
    assert_eq!(saved.keys, vec![key(0), key(7)]);

    let joiner = Replica::from_commit("cat", Role::Editor, saved).expect("the snapshot opens");
    assert_eq!(joiner.version(), 3);
    assert_eq!(joiner.sheet_key("Data"), Some(key(7)), "sheet keys travel beside the file");
    assert_eq!(joiner.value(key(0), "A1"), Some(Value::Number(42.0)));
    assert_eq!(joiner.value(key(0), "B1"), Some(Value::Number(84.0)), "the formula recalculates");
    assert_eq!(joiner.workbook().sheet(0).map(|sheet| sheet.merges.clone()), Some(vec![address("C1:D1")]));
}

#[test]
fn a_reconnecting_replica_applies_only_the_missed_sets() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    let c1 = ann.author(vec![cell(0, "A1", "1")]).expect("v1");
    bob.apply_remote(&c1).expect("v1");
    let c2 = ann.author(vec![cell(0, "A2", "2")]).expect("v2");
    let c3 = ann.author(vec![cell(0, "A3", "3")]).expect("v3");

    let applied = bob.reconnect(&[c2.clone(), c3.clone()]).expect("catch up");
    assert_eq!(applied.iter().map(|applied| applied.version).collect::<Vec<_>>(), vec![2, 3]);
    assert_eq!(bob.version(), 3);
    assert_eq!(bob.value(key(0), "A3"), Some(Value::Number(3.0)));

    let replay = bob.reconnect(&[c1, c2, c3]).expect("a replay is safe");
    assert!(replay.iter().all(|applied| applied.duplicate));
    assert_eq!(bob.version(), 3, "a replay never advances the version");
    assert_eq!(bob.value(key(0), "A1"), Some(Value::Number(1.0)));
}

#[test]
fn a_reconnect_stops_at_a_version_gap() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    let c1 = ann.author(vec![cell(0, "A1", "1")]).expect("v1");
    bob.apply_remote(&c1).expect("v1");
    let _c2 = ann.author(vec![cell(0, "A2", "2")]).expect("v2 is lost");
    let c3 = ann.author(vec![cell(0, "A3", "3")]).expect("v3");

    assert_eq!(bob.reconnect(&[c3]), Err(ApplyError::VersionGap { current: 1, got: 3 }));
    assert_eq!(bob.version(), 1, "a gap leaves the replica where it was");
    assert_eq!(bob.value(key(0), "A3"), Some(Value::Empty));
}

#[test]
fn a_snapshot_and_its_tail_reach_the_same_document() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    commit(&mut ann, &mut bob, vec![cell(0, "A1", "5")]);
    let snapshot = ann.commit().expect("the snapshot saves");
    let c2 = ann.author(vec![cell(0, "B1", "=A1*3")]).expect("v2");
    bob.apply_remote(&c2).expect("bob catches up before writing");
    let c3 = bob.author(vec![cell(0, "C1", "shared"), cell(0, "D1", "4")]).expect("v3");
    ann.apply_remote(&c3).expect("ann receives v3");

    let mut restored = Replica::from_commit("cat", Role::Editor, snapshot).expect("the snapshot opens");
    restored.reconnect(&[c2, c3]).expect("the tail applies");
    assert_eq!(restored.version(), 3);
    assert_eq!(restored.sheet_keys(), ann.sheet_keys());
    for (sheet, a1) in [(key(0), "A1"), (key(0), "B1"), (key(0), "C1"), (key(0), "D1")] {
        assert_eq!(restored.value(sheet, a1), ann.value(sheet, a1), "{a1}");
    }
}

#[test]
fn a_reconnect_keeps_the_replicas_own_history() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    commit(&mut ann, &mut bob, vec![cell(0, "A1", "1")]);
    let own = bob.author(vec![cell(0, "B1", "2")]).expect("bob writes");
    ann.apply_remote(&own).expect("ann receives");
    let missed = ann.author(vec![cell(0, "C1", "3")]).expect("ann writes while bob is away");
    bob.reconnect(&[missed]).expect("bob catches up");

    let undo = bob.undo().expect("the local step survives the reconnect");
    assert_eq!(undo.origin, Origin::Undo);
    assert_eq!(bob.value(key(0), "B1"), Some(Value::Empty));
    assert_eq!(bob.value(key(0), "C1"), Some(Value::Number(3.0)));
}

// ---------------------------------------------------------------- increment 5: structural limits

fn chart(id: u32, cell: &str, mode: AnchorMode, width: f32, height: f32) -> Chart {
    Chart {
        id,
        kind: ChartKind::ColumnClustered,
        anchor: Anchor { cell: at(cell), dx: 0.0, dy: 0.0, width, height, mode },
        title: None,
        series: vec![Series { values: "Sheet1!$A$1:$A$5".into(), ..Default::default() }],
        legend: LegendPos::Bottom,
        data_labels: false,
        data_table: None,
        gridlines: true,
        style: 10,
        hole_size: 75,
        first_slice_angle: 0,
        x_title: None,
        y_title: None,
        source: Some("Sheet1!$A$1:$A$5".into()),
        by_rows: false,
        pivot: None,
    }
}

fn table() -> Table {
    let column =
        |name: &str| TableColumn { name: name.into(), totals: TotalsFn::None, totals_label: None, formula: None, unique_name: None, xml: None };
    Table {
        id: 1,
        name: "Table1".into(),
        range: address("A1:C5"),
        header_row: true,
        totals_row: false,
        columns: vec![column("Alpha"), column("Beta"), column("Gamma")],
        style: "TableStyleMedium2".into(),
        banded_rows: true,
        banded_cols: false,
        first_col: false,
        last_col: false,
        filter_button: true,
        filter: vec![],
        table_type: None,
        connection_id: None,
    }
}

fn python_at(workbook: &mut Workbook, cell: &str, code: &str) {
    let sheet = workbook.sheet_mut(0).expect("a sheet");
    sheet.cells.set(at(cell), Cell { value: Value::Empty, formula: None, style: Default::default(), py: Some(Arc::new(PyCode::new(code))) });
}

fn chart_anchor(replica: &Replica, id: u32) -> Anchor {
    replica.workbook().sheet(0).and_then(|sheet| sheet.charts.iter().find(|chart| chart.id == id)).map(|chart| chart.anchor).expect("the chart")
}

#[test]
fn a_chart_follows_the_lines_it_is_pinned_to() {
    let mut workbook = Workbook::new();
    {
        let sheet = workbook.sheet_mut(0).expect("a sheet");
        sheet.charts.push(chart(1, "B4", AnchorMode::MoveAndSize, 120.0, 60.0));
        sheet.charts.push(chart(2, "C8", AnchorMode::MoveOnly, 120.0, 60.0));
        sheet.charts.push(chart(3, "D4", AnchorMode::Absolute, 120.0, 60.0));
    }
    let mut ann = Replica::new("ann", Role::Editor, workbook.clone());
    let mut bob = Replica::new("bob", Role::Editor, workbook);

    commit(&mut ann, &mut bob, vec![Op::InsertLines { sheet: key(0), axis: Axis::Rows, at: 1, count: 2 }]);

    for replica in [&ann, &bob] {
        let moved = chart_anchor(replica, 1);
        assert_eq!(moved.cell, at("B6"), "a two-cell anchor moves with its rows");
        assert_eq!((moved.width, moved.height), (120.0, 60.0), "and keeps its size when the grid below did not change");
        assert_eq!(chart_anchor(replica, 2).cell, at("C10"), "a one-cell anchor moves but does not size");
        assert_eq!(chart_anchor(replica, 3), chart_anchor(&ann, 3), "an absolute anchor stays put");
        assert_eq!(chart_anchor(replica, 3).cell, at("D4"));
    }
    // A chart's series move with the lines its data lives on.
    assert_eq!(ann.workbook().sheet(0).map(|sheet| sheet.charts[0].series[0].values.clone()), Some("Sheet1!$A$1:$A$7".into()));
    assert_eq!(bob.workbook().sheet(0).map(|sheet| sheet.charts[0].series[0].values.clone()), Some("Sheet1!$A$1:$A$7".into()));
}

#[test]
fn a_table_gains_a_column_when_columns_are_inserted_inside_it() {
    let mut workbook = Workbook::new();
    workbook.sheet_mut(0).expect("a sheet").tables.push(table());
    let mut ann = Replica::new("ann", Role::Editor, workbook.clone());
    let mut bob = Replica::new("bob", Role::Editor, workbook);

    commit(&mut ann, &mut bob, vec![Op::InsertLines { sheet: key(0), axis: Axis::Cols, at: 1, count: 1 }]);

    for replica in [&ann, &bob] {
        let table = &replica.workbook().sheet(0).expect("a sheet").tables[0];
        assert_eq!(table.range, address("A1:D5"), "the table widens with the inserted column");
        let names: Vec<&str> = table.columns.iter().map(|column| column.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "Column4", "Beta", "Gamma"], "the new column is named like the app names it");
    }
}

#[test]
fn a_pivot_table_follows_its_source_and_report_cells() {
    let mut workbook = Workbook::new();
    {
        let sheet = workbook.sheet_mut(0).expect("a sheet");
        sheet.pivots.push(PivotTable {
            id: 1,
            name: "PivotTable1".into(),
            source: "Sheet1!$A$1:$C$5".into(),
            anchor: at("E1"),
            last_range: Some(address("E1:G6")),
            ..Default::default()
        });
    }
    let mut ann = Replica::new("ann", Role::Editor, workbook.clone());
    let mut bob = Replica::new("bob", Role::Editor, workbook);

    commit(&mut ann, &mut bob, vec![Op::InsertLines { sheet: key(0), axis: Axis::Rows, at: 0, count: 2 }]);

    for replica in [&ann, &bob] {
        let pivot = &replica.workbook().sheet(0).expect("a sheet").pivots[0];
        assert_eq!(pivot.anchor, at("E3"), "the report moves with the rows above it");
        assert_eq!(pivot.last_range, Some(address("E3:G8")), "and so does the area it last wrote");
        assert_eq!(pivot.source, "Sheet1!$A$3:$C$7", "a range source grows with the inserted rows");
    }
}

#[test]
fn a_python_literal_is_rewritten_and_a_lost_reference_blocks_the_cell() {
    let mut workbook = Workbook::new();
    workbook.sheets.push(Arc::new(gridcraft_model::Sheet::new("Sheet2")));
    python_at(&mut workbook, "D1", "xl(\"A1:A4\")");
    python_at(&mut workbook, "E1", "xl(\"Sheet2!A1:A3\")");
    let mut ann = Replica::new("ann", Role::Editor, workbook.clone());
    let mut bob = Replica::new("bob", Role::Editor, workbook);

    commit(&mut ann, &mut bob, vec![Op::InsertLines { sheet: key(0), axis: Axis::Rows, at: 1, count: 1 }]);
    let code = |replica: &Replica, cell: &str| {
        replica.workbook().sheet(0).and_then(|sheet| sheet.cell(at(cell))).and_then(|cell| cell.py.as_ref()).map(|py| py.code.clone())
    };
    assert_eq!(code(&ann, "D1").as_deref(), Some("xl(\"A1:A5\")"), "the literal grows with the inserted row");
    assert_eq!(code(&bob, "D1").as_deref(), Some("xl(\"A1:A5\")"));
    assert_eq!(code(&ann, "E1").as_deref(), Some("xl(\"Sheet2!A1:A3\")"), "a reference on another sheet stays");

    // Deleting the sheet the literal reads leaves a stale result: the cell becomes new code.
    commit(&mut bob, &mut ann, vec![Op::DeleteSheet { sheet: key(1) }]);
    for replica in [&ann, &bob] {
        let blocked = replica.workbook().sheet(0).and_then(|sheet| sheet.cell(at("E1")));
        assert_eq!(blocked.map(|cell| cell.value.clone()), Some(Value::Error(CellError::Blocked)), "the cached result is stale and dropped");
        let code = code(replica, "E1").unwrap_or_default();
        assert!(code.contains("#REF!"), "the literal names the lost sheet: {code}");
        assert_eq!(code(replica, "D1").as_deref(), Some("xl(\"A1:A5\")"), "the literal on the living sheet is untouched");
    }
}

#[test]
fn a_python_rewrite_that_would_not_fit_refuses_the_whole_set() {
    // The largest code that still fits one cell, so that the one character the rewrite adds
    // ("A1:A9" becoming "A1:A10") is exactly what pushes it over the limit.
    let base = "xl(\"A1:A9\")";
    let mut filler = gridcraft_model::python::MAX_FORMULA_CHARS;
    while !PyCode::new(&format!("{base}{}", "#".repeat(filler))).fits() {
        filler -= 1;
    }
    let code = format!("{base}{}", "#".repeat(filler));
    let mut workbook = Workbook::new();
    python_at(&mut workbook, "C1", &code);
    let before = workbook.sheet(0).and_then(|sheet| sheet.cell(at("C1"))).and_then(|cell| cell.py.as_ref()).map(|py| py.code.clone());
    let mut ann = Replica::new("ann", Role::Editor, workbook);

    let refused = ann.author(vec![Op::InsertLines { sheet: key(0), axis: Axis::Rows, at: 5, count: 1 }]);
    assert!(matches!(refused, Err(EditError::Apply(ApplyError::Unsupported(_)))), "a rewrite that would overflow the cell refuses the set");
    assert_eq!(ann.version(), 0, "the document did not move");
    let after = ann.workbook().sheet(0).and_then(|sheet| sheet.cell(at("C1"))).and_then(|cell| cell.py.as_ref()).map(|py| py.code.clone());
    assert_eq!(after, before, "the code is unchanged, so nothing keeps a reference the edit moved");
}

#[test]
fn a_sheet_with_kept_controls_refuses_a_line_edit() {
    let mut workbook = Workbook::new();
    {
        let sheet = workbook.sheet_mut(0).expect("a sheet");
        sheet.preserved = Some(Arc::new(Preserved {
            vml: Some(PreservedPart {
                name: "xl/drawings/vmlDrawing1.vml".into(),
                content_type: "application/vnd.openxmlformats-officedocument.vmlDrawing".into(),
                data: Vec::new().into(),
                rels: vec![],
            }),
            ..Default::default()
        }));
    }
    let mut ann = Replica::new("ann", Role::Editor, workbook);

    let refused = ann.author(vec![Op::DeleteLines { sheet: key(0), axis: Axis::Rows, at: 0, count: 1 }]);
    assert!(matches!(refused, Err(EditError::Apply(ApplyError::Unsupported(_)))), "raw VML anchors cannot follow a line edit");
    assert_eq!(ann.version(), 0);
}

#[test]
fn a_structural_undo_keeps_the_receivers_kept_file_content() {
    let mut bob_workbook = Workbook::new();
    {
        let sheet = bob_workbook.sheet_mut(0).expect("a sheet");
        sheet.file_id = 7;
        sheet.preserved = Some(Arc::new(Preserved {
            elements: vec![gridcraft_model::PreservedXml { slot: "pageSetup".into(), xml: "rId1".into() }],
            ..Default::default()
        }));
    }
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::new("bob", Role::Editor, bob_workbook);
    commit(&mut ann, &mut bob, vec![cell(0, "A1", "1")]);
    commit(&mut ann, &mut bob, vec![Op::InsertLines { sheet: key(0), axis: Axis::Rows, at: 0, count: 1 }]);
    undo(&mut ann, &mut bob);

    let sheet = bob.workbook().sheet(0).expect("a sheet");
    assert_eq!(sheet.file_id, 7, "the sheet keeps its file id across a peer's structural undo");
    assert!(sheet.preserved.is_some(), "and the unmodelled parts this replica read from the file");
    assert_eq!(bob.value(key(0), "A1"), Some(Value::Number(1.0)), "the undo put the document back");
}

#[test]
fn a_structural_image_recorded_at_or_after_its_set_is_stale() {
    let mut ann = Replica::blank("ann", Role::Editor);
    let mut bob = Replica::blank("bob", Role::Editor);
    commit(&mut ann, &mut bob, vec![cell(0, "A1", "1")]);

    let forced = ChangeSet {
        version: 2,
        actor: "ann".into(),
        origin: Origin::Undo,
        ops: vec![Op::RestoreStructure { image: Box::new(DocumentImage { workbook: Workbook::new(), keys: vec![key(0)], version: 5 }) }],
    };
    assert_eq!(bob.apply_remote(&forced), Err(ApplyError::Stale { image: 5, set: 2 }), "an image cannot be a state the set has not reached");
    assert_eq!(bob.version(), 1, "the document did not move");
    assert_eq!(bob.value(key(0), "A1"), Some(Value::Number(1.0)));
}
