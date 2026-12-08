//! The five scenarios the collaboration branch ran with two replicas and a server, re-run here
//! as an in-process room: the ordered change sets are the seam, so a test can deliver them
//! directly. The names and the assertions are the branch's; only the transport is gone.

use gridcraft_collab_adapter::{ApplyError, CellInput, ChangeSet, EditError, Op, Origin, Replica, Role, SheetKey};
use gridcraft_core::{CellError, CellRef, RangeRef, Value};
use gridcraft_model::{CellPicture, Workbook};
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
fn a_reversed_range_is_refused_before_it_can_underflow() {
    let mut bob = Replica::blank("bob", Role::Editor);
    let reversed = RangeRef { start: CellRef::new(1, 0), end: CellRef::new(0, 0) };
    let merge = ChangeSet { version: 1, actor: "ann".into(), origin: Origin::Edit, ops: vec![Op::Merge { sheet: key(0), range: reversed }] };
    assert_eq!(bob.apply_remote(&merge), Err(ApplyError::InvalidRange(reversed)));
    let unmerge = ChangeSet { version: 1, actor: "ann".into(), origin: Origin::Edit, ops: vec![Op::Unmerge { sheet: key(0), range: reversed }] };
    assert_eq!(bob.apply_remote(&unmerge), Err(ApplyError::InvalidRange(reversed)));
    assert_eq!(bob.workbook().sheet(0).map(|sheet| sheet.merges.len()), Some(0));
}
