//! Tests of a static formula's reads outside the precedents its graph node lists: the read fence
//! (`pass_host/read_fence.rs`) trips on one in debug builds, and a planned round treats one as a
//! dynamic formula's read in every build (`PassHost::note_read`).

use gridcraft_core::{CellRef, RangeRef, Value};
use gridcraft_model::{Cell, Formula, Workbook};

use super::{Area, Calc, Node, Redo};

/// B1's graph node is replaced by one listing C1 only, so B1 reads A1 outside its precedents
/// when an edit of C1 recalculates it.
#[test]
#[should_panic(expected = "read fence")]
fn a_read_outside_the_graphs_precedents_trips_the_fence() {
    let at = |s: &str| CellRef::parse(s).unwrap();
    let mut wb = Workbook::new();
    let sh = wb.sheet_mut(0).unwrap();
    sh.cells.set(at("A1"), Cell::value(Value::Number(1.0)));
    sh.cells.set(at("C1"), Cell::value(Value::Number(5.0)));
    sh.cells.set(at("B1"), Cell::formula(Formula::new("=A1+1")));
    let mut calc = Calc::new();
    calc.recalc_all(&mut wb);
    calc.graph.insert((0, at("B1")), Node::new(vec![Area { sheet: 0, range: RangeRef::cell(at("C1")) }], false, None));
    wb.sheet_mut(0).unwrap().cells.set(at("C1"), Cell::value(Value::Number(6.0)));
    calc.cells_changed(&mut wb, &[(0, at("C1"))]);
}

/// A workbook of an array, `A5 =SEQUENCE(B9)`, sized by B9, a reader of its cells A6:A12 (not its
/// anchor) at `reader`, D20 `=B9*2`, and 600 formulas reading B9 in column F, of several shapes
/// with one irregular one, so the round's first level is wide enough for worker threads.
fn walk_miss_book(reader: (&str, &str)) -> Workbook {
    let at = |s: &str| CellRef::parse(s).unwrap();
    let mut wb = Workbook::new();
    let sh = wb.sheet_mut(0).unwrap();
    sh.cells.set(at("B9"), Cell::value(Value::Number(3.0)));
    sh.cells.set(at("A5"), Cell::formula(Formula::new("=SEQUENCE(B9)")));
    sh.cells.set(at("D20"), Cell::formula(Formula::new("=B9*2")));
    sh.cells.set(at(reader.0), Cell::formula(Formula::new(reader.1)));
    for row in 30..=629u32 {
        let input = match row % 3 {
            _ if row == 377 => "=LEN(\"irregular\")+B9".to_string(),
            0 => format!("=ROW()*3+{row}+B9"),
            1 => "=COLUMN()+ROW()+B9".to_string(),
            _ => format!("=MOD(ROW(),7)+{}+B9", row % 11),
        };
        sh.cells.set(CellRef::new(row - 1, 5), Cell::formula(Formula::new(&input)));
    }
    wb
}

/// `reader`'s graph node is resolved without A6:A12, a miss of the precedent walk, and B9 is
/// edited to sizes in no simple pattern, a text among them (no array). Planned on four threads,
/// each edit's round hands the reader back from its worker (`handed`), or, for a reader on the
/// main thread, is calculated again in row-major order once the check sees its noted read meet
/// the array's new area. With no array (the text), the reader reads the cells as stored in both
/// orders, and that round is kept. Every value and spill equals a row-major round's on one
/// thread, with the same miss. (The in-tree check, `assert_row_major_agrees`, also fails a kept
/// planned round that differs.)
fn a_walk_miss_costs_speed_not_values(reader: (&str, &str), handed: bool) {
    let at = |s: &str| CellRef::parse(s).unwrap();
    let miss = ((0, at(reader.0)), RangeRef::new(at("A6"), at("A12")));
    let calc_on = |threads: usize| {
        let mut calc = Calc::new();
        calc.threads = Some(threads);
        calc.parallel_min = 512;
        calc.walk_miss = Some(miss);
        calc
    };
    let (mut planned, mut row_major) = (walk_miss_book(reader), walk_miss_book(reader));
    let (mut on_four, mut on_one) = (calc_on(4), calc_on(1));
    on_four.recalc_all(&mut planned);
    on_one.recalc_all(&mut row_major);
    for size in [Value::Number(6.0), Value::Number(2.0), Value::Number(9.0), Value::Text("x".into()), Value::Number(6.0)] {
        let laid_out = matches!(size, Value::Number(_));
        for (wb, calc) in [(&mut planned, &mut on_four), (&mut row_major, &mut on_one)] {
            wb.sheet_mut(0).unwrap().cells.set(at("B9"), Cell::value(size.clone()));
            // A round calculated again holds row-major order until a formula changes: each edit
            // is planned afresh.
            calc.row_major_only = false;
            calc.cells_changed(wb, &[(0, at("B9"))]);
        }
        let what = format!("{} after B9 = {size:?}", reader.1);
        assert!(on_four.worker_levels > 0, "{what}: no level ran on worker threads");
        if handed {
            assert!(on_four.handed_back > 0, "{what}: the reader was not handed back");
        } else {
            let redone: &[Redo] = if laid_out { &[Redo::Order] } else { &[] };
            assert_eq!(on_four.redo_reasons, redone, "{what}: the rounds calculated again in row-major order");
        }
        let (a, b) = (planned.sheet(0).unwrap(), row_major.sheet(0).unwrap());
        for (cell, held) in a.cells.iter() {
            assert_eq!(held.value, b.value(cell), "{what}: {}", cell.a1());
        }
        assert_eq!(a.cells.iter().count(), b.cells.iter().count(), "{what}: cell count");
        assert_eq!(a.spill_ranges, b.spill_ranges, "{what}: spills");
    }
    if cfg!(debug_assertions) {
        assert!(on_four.fence_trips > 0, "the read fence saw no read outside the reader's precedents");
    }
}

/// C1 comes before the array's anchor in row-major order and reads D20, so it is planned a level
/// after the array, on the main thread: in row-major order it reads the array's cells as stored,
/// planned as laid out anew.
#[test]
fn a_main_thread_reader_outside_its_precedents_sends_the_round_back_to_row_major_order() {
    a_walk_miss_costs_speed_not_values(("C1", "=SUM(A6:A12)+D20"), false);
}

/// C700 is in the array's level, after its anchor and the formulas of column F, so it is
/// calculated on a worker, which reads the array's cells as stored unless it calculated the
/// anchor itself; one thread reads them laid out anew.
#[test]
fn a_worker_reader_outside_its_precedents_is_handed_back() {
    a_walk_miss_costs_speed_not_values(("C700", "=SUM(A6:A12)+B9"), true);
}

/// The four orders of `count` references `areas_compared_per_read` tries: cells ascending, cells
/// descending, every other column with one pair swapped, and an irregular list that reads its first
/// half again backward (repeats the formula's areas hold once), one cell after a gap, and one cell
/// of its own at the end.
fn reference_orders(count: u32) -> [Vec<CellRef>; 4] {
    let grid = |i: u32| CellRef::new(i / 20, i % 20);
    let ascending: Vec<CellRef> = (0..count).map(grid).collect();
    let descending: Vec<CellRef> = (0..count).rev().map(grid).collect();
    let mut alternate: Vec<CellRef> = (0..count).map(|i| CellRef::new(i / 10, (i % 10) * 2)).collect();
    alternate.swap(1, (count / 2) as usize);
    let half = count / 2;
    let mut irregular: Vec<CellRef> = (0..half).map(grid).collect();
    irregular.extend((0..half).rev().map(grid));
    irregular.insert((count / 4) as usize, grid(3));
    irregular.push(grid(count + 5));
    [ascending, descending, alternate, irregular]
}

/// Areas compared per read checked against the formula's precedents (`within_precedents`, by
/// `note_read` in a planned round on one thread and by the read fence) while a full
/// recalculation calculates `=Z1+SUM(..)+SUM(..)..`, the cells in that order.
fn areas_compared_per_read(cells: &[CellRef]) -> f64 {
    use super::pass_host::{AREAS_COMPARED, PRECEDENT_CHECKS};
    let at = |s: &str| CellRef::parse(s).unwrap();
    let mut wb = Workbook::new();
    let sh = wb.sheet_mut(0).unwrap();
    for (i, &cell) in cells.iter().enumerate() {
        let value = (i * 7 % 13) as f64 + if i % 5 == 3 { 0.5 } else { 0.0 };
        sh.cells.set(cell, Cell::value(Value::Number(value)));
    }
    sh.cells.set(at("Z1"), Cell::value(Value::Number(1.0)));
    // SUM takes at most 255 arguments: one call per 20 references.
    let sums: Vec<String> = cells.chunks(20).map(|part| format!("SUM({})", part.iter().map(CellRef::a1).collect::<Vec<_>>().join(","))).collect();
    sh.cells.set(at("AB2"), Cell::formula(Formula::new(&format!("=Z1+{}", sums.join("+")))));
    let mut calc = Calc::new();
    calc.threads = Some(1);
    calc.plan_one_thread = true;
    PRECEDENT_CHECKS.with(|n| n.set(0));
    AREAS_COMPARED.with(|n| n.set(0));
    calc.recalc_all(&mut wb);
    let (checks, compared) = (PRECEDENT_CHECKS.with(std::cell::Cell::get), AREAS_COMPARED.with(std::cell::Cell::get));
    assert!(calc.plans_made > 0, "the round was not planned, so `note_read` checked nothing");
    assert!(checks > cells.len(), "{checks} reads checked for {} references", cells.len());
    compared as f64 / checks as f64
}

/// A formula's reads mostly come in the order of its areas (its references in reading order), and
/// each check starts where the last read was found: the areas compared per read stay flat from 40
/// to 640 references, in each order `reference_orders` gives. A scan from the start of the list
/// compares about half of them per read.
#[test]
fn a_read_compares_about_as_many_areas_however_many_the_formula_lists() {
    let sizes = [40, 160, 640];
    let per_size: Vec<[f64; 4]> = sizes.iter().map(|&n| reference_orders(n).map(|cells| areas_compared_per_read(&cells))).collect();
    for (order, name) in ["ascending", "descending", "alternate columns", "irregular"].into_iter().enumerate() {
        let (small, large) = (per_size[0][order], per_size[2][order]);
        assert!(
            large <= small * 2.0,
            "{name}: areas compared per read grew from {small:.1} at {} references to {:.1} at 160 and {large:.1} at {}",
            sizes[0],
            per_size[1][order],
            sizes[2]
        );
    }
}

// End of File //
