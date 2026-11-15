//! Tests of a round's levels on worker threads: arrays beside the workers' reads, their
//! copied blocks, and the name lookups the precedent walk counts (#2319's threads commit), in
//! a module of their own rather than `recalc::tests`.

use gridcraft_core::{CellRef, RangeRef, Value};
use gridcraft_model::{Cell, Formula, Workbook};

use super::tests::rng;
use super::{Calc, HashMap, Host, Key, PassHost};

/// A thousand formulas in row 1 (`=SEQUENCE(2)+$DLM$1`) and 20,000 readers of two-cell blocks
/// in rows 11 to 1,010 that none of the arrays reach. The readers vary: a plain SUM, which
/// sums the block's constants, and reads that take the block's values (`range_values`).
fn arrays_beside_readers() -> Workbook {
    let mut wb = Workbook::new();
    if let Some(sh) = wb.sheet_mut(0) {
        for col in 0..1_000 {
            sh.cells.set(CellRef::new(0, col), Cell::formula(Formula::new("=SEQUENCE(2)+$DLM$1")));
        }
        for row in 10..1_010 {
            for col in 0..20 {
                let block = RangeRef::new(CellRef::new(row, 100 + 2 * col), CellRef::new(row, 101 + 2 * col)).a1();
                let read = match (row + col) % 4 {
                    _ if row == 500 && col == 7 => format!("=INDEX({block},1,2)+$DLM$1"),
                    0 => format!("=SUM({block})+$DLM$1"),
                    1 => format!("=SUM({block}*1)+$DLM$1"),
                    2 => format!("=COUNTA({block})+$DLM$1"),
                    _ => format!("=MAX({block}*2)+$DLM$1"),
                };
                sh.cells.set(CellRef::new(row, col), Cell::formula(Formula::new(&read)));
            }
        }
    }
    wb
}

/// Opens `wb` and edits `at` once, on `threads` threads.
fn open_and_edit(wb: &Workbook, at: CellRef, threads: usize) -> (Workbook, Calc) {
    let mut wb = wb.clone();
    let mut calc = Calc::new();
    calc.threads = Some(threads);
    calc.parallel_min = 512;
    calc.recalc_all(&mut wb);
    if let Some(sh) = wb.sheet_mut(0) {
        sh.cells.set(at, Cell::value(Value::Number(17.0)));
    }
    calc.cells_changed(&mut wb, &[(0, at)]);
    // On several threads the edit's level runs on the workers (a hold left by opening, or a
    // skipped plan, would run it in row-major order and leave the counters below at zero).
    if threads > 1 {
        assert!(!calc.row_major_only, "the edit left row-major order held");
        assert!(calc.worker_levels > 0, "the edit calculated no level on worker threads");
    }
    (wb, calc)
}

#[test]
fn range_reads_beside_many_arrays_lay_over_only_the_arrays_that_reach_them() {
    // Each range read lays the pass's arrays over the block, found through the pass's index:
    // only the arrays reaching the block are laid over. Laying every array of the pass over
    // each read would cost the arrays times the reads: here a thousand per read.
    let dlm = CellRef::parse("DLM1").unwrap();
    let wb = arrays_beside_readers();
    let mut opened = wb.clone();
    let mut calc = Calc::new();
    calc.threads = Some(1);
    calc.recalc_all(&mut opened);
    if let Some(sh) = opened.sheet_mut(0) {
        sh.cells.set(dlm, Cell::value(Value::Number(17.0)));
    }
    crate::recalc::ARRAYS_LAID_OVER.with(|n| n.set(0));
    calc.cells_changed(&mut opened, &[(0, dlm)]);
    let laid_over = crate::recalc::ARRAYS_LAID_OVER.with(std::cell::Cell::get);
    assert_eq!(opened.sheet(0).map(|s| s.value(CellRef::new(1, 3))), Some(Value::Number(19.0)), "the arrays were laid out anew");
    assert_eq!(opened.sheet(0).map(|s| s.value(CellRef::new(10, 0))), Some(Value::Number(17.0)), "a reader was calculated");
    assert!(laid_over < 1_000, "{laid_over} arrays laid over the blocks of 20,000 reads beside a thousand arrays");
}

#[test]
fn arrays_with_new_values_in_their_place_leave_the_workers_results_standing() {
    // A thousand arrays with new values in the area they had: none of the readers in their
    // level reads them, so the workers' results stand and the main thread calculates none of
    // the level again, nor runs out of the budget for looking up the arrays' readers; with a
    // dynamic formula after the arrays it alone is calculated on the main thread, and it shows
    // the edit (A1 is 1 + 17 at its top).
    let dlm = CellRef::parse("DLM1").unwrap();
    let mut with_dynamic = arrays_beside_readers();
    if let Some(sh) = with_dynamic.sheet_mut(0) {
        sh.cells.set(CellRef::new(5_000, 0), Cell::formula(Formula::new("=INDIRECT(\"A1\")+$DLM$1")));
    }
    for (what, wb, dynamic) in [("no dynamic formula", arrays_beside_readers(), 0), ("a dynamic formula after them", with_dynamic, 1)] {
        let (edited, calc) = open_and_edit(&wb, dlm, 8);
        assert!(
            calc.level_formulas_on_main == dynamic && calc.marking_given_up == 0,
            "{what}: {} formulas of threaded levels calculated on the main thread ({} redone, {} handed back), marking given up in {} levels",
            calc.level_formulas_on_main,
            calc.level_formulas_redone,
            calc.handed_back,
            calc.marking_given_up
        );
        if dynamic > 0 {
            assert_eq!(
                edited.sheet(0).map(|s| s.value(CellRef::new(5_000, 0))),
                Some(Value::Number(35.0)),
                "{what}: the dynamic formula read the new A1"
            );
        }
    }
}

#[test]
fn new_arrays_at_the_top_of_a_wide_level_leave_the_workers_results_standing() {
    // Opening lays every array out anew. 200 arrays above 100,000 formulas of the same level
    // that don't read them: the formulas keep their worker results, and the main thread
    // calculates none of the level again.
    let mut wb = Workbook::new();
    if let Some(sh) = wb.sheet_mut(0) {
        for col in 0..200 {
            sh.cells.set(CellRef::new(0, col), Cell::formula(Formula::new("=SEQUENCE(2)+$ZZ$1")));
        }
        for row in 10..10_010 {
            for col in 0..10 {
                sh.cells.set(CellRef::new(row, col), Cell::formula(Formula::new("=ROW()*2+$ZZ$1")));
            }
        }
    }
    let mut calc = Calc::new();
    calc.threads = Some(8);
    calc.parallel_min = 512;
    calc.recalc_all(&mut wb);
    assert!(!calc.row_major_only, "opening left row-major order held");
    assert!(calc.worker_levels > 0, "opening calculated no level on worker threads");
    assert!(
        calc.level_formulas_on_main == 0 && calc.marking_given_up == 0,
        "{} formulas of threaded levels calculated on the main thread ({} redone), marking given up in {} levels",
        calc.level_formulas_on_main,
        calc.level_formulas_redone,
        calc.marking_given_up
    );
}

#[test]
fn two_arrays_over_one_cell_read_as_the_one_anchored_first() {
    // Two 3x3 arrays of the pass, the second anchored one row and one column after the
    // first, overlap over four cells. Where neither held a spill before, the write-back keeps
    // the array anchored first in row-major order, so a read of one cell and a read of a
    // block get the first array's values there and the second's where only it reaches,
    // whatever order the pass's map holds them in: over several pairs of anchors the map
    // yields the later one first for some of them, which the test checks it has met.
    let wb = Workbook::new();
    let exprs = HashMap::default();
    let array =
        |base: f64| std::sync::Arc::new(gridcraft_core::Array::new(3, 3, (0..9).map(|i| Value::Number(base + f64::from(i))).collect()).unwrap());
    let area = |a: CellRef| RangeRef::new(a, CellRef::new(a.row + 2, a.col + 2));
    let mut later_first = 0;
    for (row, col) in [(0, 0), (1, 1), (2, 2), (1, 0), (0, 1), (0, 3), (4, 0), (4, 4), (7, 2), (3, 6)] {
        let first = CellRef::new(row, col);
        let later = CellRef::new(row + 1, col + 1);
        let mut host = PassHost::new(&wb, &exprs, None, 1, 0.0);
        host.insert_spill((0, first), array(0.0));
        host.insert_spill((0, later), array(100.0));
        if host.spills.keys().next() == Some(&(0, later)) {
            later_first += 1;
        }
        let want = |c: CellRef| {
            let (f, l) = (area(first), area(later));
            if f.contains(c) {
                Value::Number(f64::from((c.row - first.row) * 3 + c.col - first.col))
            } else if l.contains(c) {
                Value::Number(100.0 + f64::from((c.row - later.row) * 3 + c.col - later.col))
            } else {
                Value::Empty
            }
        };
        let around = RangeRef::new(first, CellRef::new(later.row + 3, later.col + 3));
        for c in around.iter() {
            assert_eq!(host.cell_value(0, c), want(c), "anchors {} and {}: {}", first.a1(), later.a1(), c.a1());
        }
        // A block leaves out the anchor of the array it reads (that cell is the formula's), and
        // the later anchor lies under the first array, so it reads the first array's value.
        let parts = [around, RangeRef::new(later, CellRef::new(later.row + 1, later.col + 1)), area(later), RangeRef::new(first, first)];
        for block in parts {
            let values = host.range_values(0, block);
            let cells: Vec<Value> = block.iter().map(|c| if c == first { Value::Empty } else { want(c) }).collect();
            assert_eq!(values, cells, "anchors {} and {}: block {}", first.a1(), later.a1(), block.a1());
        }
    }
    assert!(later_first > 0, "the map yielded the later anchor first for none of the pairs, so the pick wasn't tested");
}

/// On a worker, an array of its own and one the main thread laid out can cover the same
/// cell. A read of that cell gets the array anchored first in row-major order, whichever
/// host holds it: here two 3x3 arrays anchored at A1 and B2 overlap over B2:C3, and C3 reads
/// the A1 array's last value, once with the main thread's array first and once with the
/// worker's own first.
#[test]
fn a_worker_reads_one_cell_under_its_own_array_and_the_main_threads_from_the_one_anchored_first() {
    let wb = Workbook::new();
    let exprs = HashMap::default();
    let array =
        |base: f64| std::sync::Arc::new(gridcraft_core::Array::new(3, 3, (0..9).map(|i| Value::Number(base + f64::from(i))).collect()).unwrap());
    let (first, later) = (CellRef::new(0, 0), CellRef::new(1, 1));
    let target = CellRef::parse("C3").unwrap();
    for main_first in [true, false] {
        let (on_main, on_worker) = if main_first { (first, later) } else { (later, first) };
        let (main_base, worker_base) = if main_first { (0.0, 100.0) } else { (100.0, 0.0) };
        let mut host = PassHost::new(&wb, &exprs, None, 1, 0.0);
        host.insert_spill((0, on_main), array(main_base));
        let mut worker = host.worker(0);
        worker.insert_spill((0, on_worker), array(worker_base));
        let layout = if main_first { "main thread's array first" } else { "worker's own array first" };
        assert_eq!(worker.cell_value(0, target), Value::Number(8.0), "{layout}: one cell");
        assert_eq!(worker.range_values(0, RangeRef::new(target, target)), vec![Value::Number(8.0)], "{layout}: a block of that cell");
    }
}

/// Only a formula or Python cell of the pass is ever pending or has a result, so a read of
/// any other cell asks no more than whether it is one (`read_cell`, the hottest path of a
/// pass, and `spill_range` for an anchor). A result planted for such a cell, which a pass
/// never stores, is not read: the cell gives the value and the spill area the workbook
/// holds, on the main thread and on a worker. A formula of the pass with a result gives that
/// result.
#[test]
fn a_cell_that_is_no_formula_of_the_pass_is_read_from_the_store_whatever_the_results_hold() {
    let mut wb = Workbook::new();
    let (constant, formula) = (CellRef::parse("A1").unwrap(), CellRef::parse("B1").unwrap());
    let stored_area = RangeRef::parse("A1:A3").unwrap();
    let sheet = wb.sheet_mut(0).unwrap();
    sheet.set_cell(constant, Cell::value(Value::Number(5.0)));
    sheet.set_cell(formula, Cell::formula(Formula::new("=A1*2")));
    sheet.spill_ranges.insert(constant, stored_area);
    let exprs: HashMap<Key, std::sync::Arc<gridcraft_formula::Expr>> =
        [((0, formula), std::sync::Arc::new(gridcraft_formula::parser::parse("=A1*2").unwrap()))].into_iter().collect();
    let mut host = PassHost::new(&wb, &exprs, None, 1, 0.0);
    host.results.insert((0, constant), Value::Number(99.0));
    host.results.insert((0, formula), Value::Number(42.0));
    assert_eq!(host.cell_value(0, constant), Value::Number(5.0), "main thread: a constant");
    assert_eq!(host.spill_range(0, constant), Some(stored_area), "main thread: an anchor not of the pass");
    assert_eq!(host.cell_value(0, formula), Value::Number(42.0), "main thread: a formula done");
    let mut worker = host.worker(0);
    assert_eq!(worker.cell_value(0, constant), Value::Number(5.0), "worker: a constant");
    assert_eq!(worker.spill_range(0, constant), Some(stored_area), "worker: an anchor not of the pass");
    assert_eq!(worker.cell_value(0, formula), Value::Number(42.0), "worker: a formula the main thread has done");
}

/// A formula of the pass is pending exactly while it has no result: no other record of it is
/// kept. Read before its turn, it is calculated first, inside the reader; read again, its
/// result is read. When its result is taken away, as iterative calculation does before each
/// pass (`iterate_loops`), the next read calculates it again rather than reading what the
/// workbook stores (-1), and draws the number its first calculation drew (a draw is keyed to
/// the calculation and the formula).
#[test]
fn a_formula_of_the_pass_is_pending_exactly_while_it_has_no_result() {
    let mut wb = Workbook::new();
    let (reader, read) = (CellRef::parse("A1").unwrap(), CellRef::parse("B1").unwrap());
    let sheet = wb.sheet_mut(0).unwrap();
    sheet.set_cell(reader, Cell::formula(Formula::new("=B1+RAND()")));
    let mut stored = Cell::formula(Formula::new("=RAND()"));
    stored.value = Value::Number(-1.0);
    sheet.set_cell(read, stored);
    let parse = |text: &str| std::sync::Arc::new(gridcraft_formula::parser::parse(text).unwrap());
    let exprs: HashMap<Key, std::sync::Arc<gridcraft_formula::Expr>> =
        [((0, reader), parse("=B1+RAND()")), ((0, read), parse("=RAND()"))].into_iter().collect();
    let mut host = PassHost::new(&wb, &exprs, None, 7, 0.0);
    let total = host.compute((0, reader)).as_f64().unwrap_or(f64::NAN);
    let drawn = host.results.get(&(0, read)).and_then(Value::as_f64).unwrap_or(f64::NAN);
    assert!((0.0..1.0).contains(&drawn), "B1 was calculated inside A1, not read as stored: {drawn}");
    let own = total - drawn;
    assert!((0.0..1.0).contains(&own) && own != drawn, "A1 adds a draw of its own to B1's: {total}");
    assert_eq!(host.cell_value(0, read), Value::Number(drawn), "done: its result");
    host.results.remove(&(0, read));
    assert_eq!(host.cell_value(0, read), Value::Number(drawn), "its result taken away: calculated again, not read as stored");
    assert_eq!(host.results.get(&(0, read)), Some(&Value::Number(drawn)));
}

/// A sum over a block of constants is remembered for the pass (`range_sum`), which a block
/// an array of the pass reaches can't use: on a worker, an array the main thread laid out
/// counts as much as its own, or the sum would leave the array's values out.
#[test]
fn a_worker_sums_a_block_with_the_main_threads_array_in_it() {
    let mut wb = Workbook::new();
    wb.sheet_mut(0).unwrap().set_cell(CellRef::new(4, 0), Cell::value(Value::Number(10.0)));
    let exprs = HashMap::default();
    let mut host = PassHost::new(&wb, &exprs, None, 1, 0.0);
    let column = gridcraft_core::Array::new(3, 1, vec![Value::Number(1.0), Value::Number(2.0), Value::Number(3.0)]).unwrap();
    host.insert_spill((0, CellRef::new(0, 0)), std::sync::Arc::new(column));
    let block = RangeRef::parse("A2:A10").unwrap();
    assert_eq!(host.range_sum(0, block), None, "the main thread's own array");
    let mut worker = host.worker(0);
    assert_eq!(worker.range_sum(0, block), None, "the main thread's array, read on a worker");
    let sum = gridcraft_formula::parser::parse("=SUM(A2:A10)").unwrap();
    let v = crate::eval::Evaluator::new(&mut worker, 0, CellRef::new(0, 5)).value(&sum);
    assert_eq!(v, Value::Number(2.0 + 3.0 + 10.0));
}

/// The sums a level's workers work out are merged into the main thread's, and the workers of
/// the levels after it read them there; an array the main thread lays out over the block in
/// between turns them off for the workers, as it does for the main thread itself, so the
/// second level gives on four threads what it gives on one. Counted: COUNT reads a block's remembered sum and count; SUM and AVERAGE walk every block, so that SUM can snap its last addition.
#[test]
fn a_block_sum_from_an_earlier_level_is_not_read_over_an_array_laid_out_since() {
    let mut wb = Workbook::new();
    for r in 0..990 {
        wb.sheet_mut(0).unwrap().set_cell(CellRef::new(r, 1), Cell::value(Value::Number(1.0)));
    }
    let sum = std::sync::Arc::new(gridcraft_formula::parser::parse("=COUNT($B$1:$B$1000)+ROW()").unwrap());
    let first: Vec<Key> = (0..600).map(|r| (0, CellRef::new(r, 3))).collect();
    let second: Vec<Key> = (0..600).map(|r| (0, CellRef::new(r, 4))).collect();
    let exprs: HashMap<Key, std::sync::Arc<gridcraft_formula::Expr>> = first.iter().chain(&second).map(|k| (*k, sum.clone())).collect();
    // Spilled from A996 across B996, inside the summed block.
    let array = std::sync::Arc::new(gridcraft_core::Array::new(1, 2, vec![Value::Number(5.0), Value::Number(7.0)]).unwrap());
    let run = |threads: usize| {
        let mut host = PassHost::new(&wb, &exprs, None, 1, 0.0);
        host.run_level(&first, threads, 1);
        let walks = host.block_walks;
        host.insert_spill((0, CellRef::parse("A996").unwrap()), array.clone());
        host.run_level(&second, threads, 1);
        let values: Vec<Option<Value>> = second.iter().map(|k| host.results.get(k).cloned()).collect();
        (values, walks, host.worker_levels)
    };
    let (one, one_walks, _) = run(1);
    let (four, four_walks, levels) = run(4);
    assert_eq!(levels, 2, "both levels on workers");
    assert_eq!(one_walks, 1);
    assert!(four_walks <= 4, "the first level summed the block {four_walks} times");
    assert_eq!(one.first(), Some(&Some(Value::Number(990.0 + 1.0 + 1.0))));
    assert!(four == one, "the second level on four threads: D1 {:?}, on one thread {:?}", four.first(), one.first());
}

#[test]
fn a_workers_record_of_blocks_read_once_stays_within_its_share() {
    // A worker notes each large block it reads once, so that a second read copies it. The
    // table of those blocks is charged to the worker's share of the bytes it may keep: past
    // the share, a block read for the first time is not noted (nor copied), and its reads
    // still give its values.
    let mut wb = Workbook::new();
    for row in 0..200u32 {
        wb.sheet_mut(0).unwrap().cells.set(CellRef::new(row, 0), Cell::value(Value::Number(f64::from(row))));
    }
    let exprs = HashMap::default();
    let host = PassHost::new(&wb, &exprs, None, 1, 0.0);
    let share = 4_096;
    let mut w = host.worker(share);
    let blocks = 5_000u32;
    for first in 0..blocks {
        let block = RangeRef::new(CellRef::new(first % 100, 0), CellRef::new(first % 100 + 63, first / 100));
        let values = w.range_values(0, block);
        assert_eq!(values.first(), Some(&Value::Number(f64::from(first % 100))));
        assert!(w.cached_bytes + w.seen_bytes <= share, "{} + {} past {share}", w.cached_bytes, w.seen_bytes);
    }
    assert!(w.seen_bytes > 0 && w.seen.len() < usize::try_from(blocks).unwrap(), "{} blocks noted in {} bytes", w.seen.len(), w.seen_bytes);
    let entry = std::mem::size_of::<(usize, RangeRef)>() + 1;
    assert!(w.seen.capacity() * entry <= share && w.seen_bytes == w.seen.capacity() * entry);
    // A share with room for two entries, less than the table's first allocation holds: the
    // table goes again each time, and the share holds.
    drop(w);
    let tiny = 2 * entry;
    let mut w = host.worker(tiny);
    for first in 0..10u32 {
        let block = RangeRef::new(CellRef::new(first, 0), CellRef::new(first + 63, 0));
        assert_eq!(w.range_values(0, block).first(), Some(&Value::Number(f64::from(first))));
        assert!(w.seen.capacity() * entry <= tiny && w.cached_bytes + w.seen_bytes <= tiny, "a table of {} entries", w.seen.capacity());
    }
}

#[test]
fn a_workers_copied_block_is_dropped_by_its_own_spill() {
    let mut wb = Workbook::new();
    let mut exprs = HashMap::default();
    let anchor = CellRef::parse("A2").unwrap();
    wb.sheet_mut(0).unwrap().cells.set(anchor, Cell::formula(Formula::new("=SEQUENCE(1,200)")));
    exprs.insert((0, anchor), std::sync::Arc::new(gridcraft_formula::parse("SEQUENCE(1,200)").unwrap()));
    let host = PassHost::new(&wb, &exprs, None, 1, 0.0);
    let mut w = host.worker(1 << 20);
    let block = RangeRef::parse("B2:CW2").unwrap();
    // The first read only notes the (empty) block; the second copies it, and the copy
    // serves the reads after that.
    assert!(w.range_values(0, block).iter().all(Value::is_empty));
    assert_eq!((w.copied_blocks().len(), w.seen.len(), w.cached_bytes), (0, 1, 0));
    assert!(w.range_values(0, block).iter().all(Value::is_empty));
    assert_eq!((w.copied_blocks().len(), w.cached_bytes), (1, 100 * std::mem::size_of::<Value>()));
    // The worker's own spill lands in it: the copy goes, the next read sees the array.
    w.blocked = false;
    w.compute((0, anchor));
    assert!(!w.blocked && w.spills.contains_key(&(0, anchor)));
    assert!(w.copied_blocks().is_empty() && w.cached_bytes == 0);
    let fresh = w.range_values(0, block);
    assert_eq!((fresh.first(), fresh.last()), (Some(&Value::Number(2.0)), Some(&Value::Number(101.0))));
    // A block holding a formula not done yet: the read is handed back, nothing is copied.
    let reader = CellRef::parse("D1").unwrap();
    let mut second_book = Workbook::new();
    second_book.sheet_mut(0).unwrap().cells.set(reader, Cell::formula(Formula::new("=5")));
    let mut second_exprs = HashMap::default();
    second_exprs.insert((0, reader), std::sync::Arc::new(gridcraft_formula::parse("5").unwrap()));
    let second_host = PassHost::new(&second_book, &second_exprs, None, 1, 0.0);
    let mut second_worker = second_host.worker(1 << 20);
    second_worker.depth = 1;
    let _ = second_worker.range_values(0, RangeRef::parse("B1:CW1").unwrap());
    let _ = second_worker.range_values(0, RangeRef::parse("B1:CW1").unwrap());
    assert!(second_worker.blocked && second_worker.copied_blocks().is_empty());
    // A block of long text past the worker's share of the byte budget is not copied.
    let mut third_book = Workbook::new();
    for col in 0..100u32 {
        third_book.sheet_mut(0).unwrap().cells.set(CellRef::new(0, col), Cell::value(Value::Text("x".repeat(20_000).into())));
    }
    let third_exprs = HashMap::default();
    let third_host = PassHost::new(&third_book, &third_exprs, None, 1, 0.0);
    let mut third_worker = third_host.worker(1 << 20);
    let wide = RangeRef::parse("A1:CV1").unwrap();
    let _ = third_worker.range_values(0, wide);
    let _ = third_worker.range_values(0, wide);
    assert!(third_worker.copied_blocks().is_empty() && third_worker.cached_bytes == 0);
}

#[test]
fn an_array_away_from_a_workers_copied_blocks_does_not_look_at_them() {
    // Three arrays one row tall on Sheet1, at A2, A3 and A4, and three blocks a worker copies:
    // one in row 2, one in B5:B100 below the arrays, one on another sheet. The array at A2
    // looks only at the block starting in its rows and drops it; the block below starts
    // after every array's last row and the third is on another sheet, so no array looks at
    // either, and both stay copied.
    let mut wb = Workbook::new();
    wb.sheets.push(std::sync::Arc::new(gridcraft_model::Sheet::new("Data")));
    let mut exprs = HashMap::default();
    let anchors = ["A2", "A3", "A4"].map(|at| CellRef::parse(at).unwrap());
    for anchor in anchors {
        wb.sheet_mut(0).unwrap().cells.set(anchor, Cell::formula(Formula::new("=SEQUENCE(1,200)")));
        exprs.insert((0, anchor), std::sync::Arc::new(gridcraft_formula::parse("SEQUENCE(1,200)").unwrap()));
    }
    let host = PassHost::new(&wb, &exprs, None, 1, 0.0);
    let mut w = host.worker(1 << 20);
    let blocks = [(0, "B2:CW2"), (0, "B5:B100"), (1, "A1:A64")].map(|(sheet, at)| (sheet, RangeRef::parse(at).unwrap()));
    for (sheet, block) in blocks {
        let _ = w.range_values(sheet, block);
        let _ = w.range_values(sheet, block);
    }
    assert_eq!(w.copied_blocks().len(), 3);
    let mut checked = Vec::new();
    for anchor in anchors {
        w.blocked = false;
        w.compute((0, anchor));
        assert!(!w.blocked && w.spills.contains_key(&(0, anchor)), "{anchor:?}");
        checked.push(w.blocks_checked);
    }
    assert_eq!(checked, [1, 1, 1], "only the array at A2 looks at a copied block, the one in row 2");
    let copied = w.copied_blocks();
    assert!(!copied.contains(&blocks[0]) && copied.contains(&blocks[1]) && copied.contains(&blocks[2]));
}

#[test]
fn a_workers_copied_blocks_far_apart_are_each_dropped_by_an_array_landing_in_them() {
    // A worker copies two tall blocks far apart on Sheet1, B2:B100 and Z2:Z100, then a block
    // one row tall, D150:CY150, which the array at C150 drops. The arrays anchored at A60 and
    // Y40, beside the tall blocks, each spill one cell into one of them, well below its top:
    // both blocks must go, or the reads after the arrays get the copies from before them.
    let mut wb = Workbook::new();
    let mut exprs = HashMap::default();
    let arrays =
        [("C150", "SEQUENCE(1,200)"), ("A60", "SEQUENCE(1,2)"), ("Y40", "SEQUENCE(1,2)")].map(|(at, text)| (CellRef::parse(at).unwrap(), text));
    for (anchor, text) in arrays {
        wb.sheet_mut(0).unwrap().cells.set(anchor, Cell::formula(Formula::new(&format!("={text}"))));
        exprs.insert((0, anchor), std::sync::Arc::new(gridcraft_formula::parse(text).unwrap()));
    }
    let host = PassHost::new(&wb, &exprs, None, 1, 0.0);
    let mut w = host.worker(1 << 20);
    let blocks = ["B2:B100", "Z2:Z100", "D150:CY150"].map(|at| RangeRef::parse(at).unwrap());
    for block in blocks {
        let _ = w.range_values(0, block);
        let _ = w.range_values(0, block);
    }
    assert_eq!(w.copied_blocks().len(), 3);
    let mut checked = Vec::new();
    for (anchor, _) in arrays {
        w.blocked = false;
        w.compute((0, anchor));
        assert!(!w.blocked && w.spills.contains_key(&(0, anchor)), "{anchor:?}");
        checked.push(w.blocks_checked);
    }
    assert_eq!(checked, [1, 3, 4], "C150 looks at the block in its row, A60 at both tall blocks, Y40 at the one left");
    assert!(w.copied_blocks().is_empty(), "every block was dropped by the array landing in it");
    let (first, second) = (w.range_values(0, blocks[0]), w.range_values(0, blocks[1]));
    assert_eq!(first.get(58), Some(&Value::Number(2.0)), "B60 read after the array at A60");
    assert_eq!(second.get(38), Some(&Value::Number(2.0)), "Z40 read after the array at Y40");
}

#[test]
fn a_workers_tall_copied_block_does_not_make_each_array_look_at_the_blocks_within_its_height() {
    // A worker copies Z1:Z5000, then, row by row, the block B:BM of that row, and lays out a
    // one-cell array in column A of the row, which meets no copied block. Each array looks at
    // the tall block and the block of its own row, not at the rows above it within the tall
    // block's height: two blocks an array, however many rows are copied.
    let rows = 400u32;
    let mut wb = Workbook::new();
    let mut exprs = HashMap::default();
    for row in 0..rows {
        let anchor = CellRef::new(row, 0);
        wb.sheet_mut(0).unwrap().cells.set(anchor, Cell::formula(Formula::new("=SEQUENCE(1,1)")));
        exprs.insert((0, anchor), std::sync::Arc::new(gridcraft_formula::parse("SEQUENCE(1,1)").unwrap()));
    }
    let host = PassHost::new(&wb, &exprs, None, 1, 0.0);
    let mut w = host.worker(1 << 30);
    let tall = RangeRef::new(CellRef::new(0, 25), CellRef::new(4_999, 25));
    let _ = w.range_values(0, tall);
    let _ = w.range_values(0, tall);
    for row in 0..rows {
        let block = RangeRef::new(CellRef::new(row, 1), CellRef::new(row, 64));
        let _ = w.range_values(0, block);
        let _ = w.range_values(0, block);
        w.blocked = false;
        w.compute((0, CellRef::new(row, 0)));
        assert!(!w.blocked && w.spills.contains_key(&(0, CellRef::new(row, 0))), "row {row}");
    }
    assert_eq!(w.copied_blocks().len(), rows as usize + 1, "no array meets a copied block");
    assert_eq!(w.blocks_checked, 2 * rows as usize, "each array looks at the tall block and its own row's");
}

#[test]
fn an_array_beside_a_workers_copied_blocks_in_other_columns_does_not_look_at_them() {
    // A worker copies, row by row, the block EA:GL of that row (columns 131 to 194), and lays
    // out a one-cell array in column A of the row: the blocks share its rows but not its
    // columns, and no array looks at any of them, however many rows are copied. Then the
    // array at CW6 (columns 101 to 140) lands in row 6's block and drops it, looking at that
    // block alone.
    let rows = 400u32;
    let mut wb = Workbook::new();
    let mut exprs = HashMap::default();
    let wide = CellRef::new(5, 100);
    let arrays = (0..rows).map(|row| (CellRef::new(row, 0), "SEQUENCE(1,1)")).chain([(wide, "SEQUENCE(1,40)")]);
    for (anchor, text) in arrays {
        wb.sheet_mut(0).unwrap().cells.set(anchor, Cell::formula(Formula::new(&format!("={text}"))));
        exprs.insert((0, anchor), std::sync::Arc::new(gridcraft_formula::parse(text).unwrap()));
    }
    let host = PassHost::new(&wb, &exprs, None, 1, 0.0);
    let mut w = host.worker(1 << 30);
    let block = |row: u32| RangeRef::new(CellRef::new(row, 130), CellRef::new(row, 193));
    for row in 0..rows {
        let _ = w.range_values(0, block(row));
        let _ = w.range_values(0, block(row));
        w.blocked = false;
        w.compute((0, CellRef::new(row, 0)));
        assert!(!w.blocked && w.spills.contains_key(&(0, CellRef::new(row, 0))), "row {row}");
    }
    assert_eq!(w.copied_blocks().len(), rows as usize, "no array meets a copied block");
    assert_eq!(w.blocks_checked, 0, "no array looks at a block in other columns");
    w.blocked = false;
    w.compute((0, wide));
    assert!(!w.blocked && w.spills.contains_key(&(0, wide)));
    assert_eq!(w.blocks_checked, 1, "the array at CW6 looks at the block it lands in");
    let copied = w.copied_blocks();
    assert!(copied.len() == rows as usize - 1 && !copied.contains(&(0, block(5))), "row 6's block was dropped");
}

/// A workbook defining names whose spellings or definitions mention RAND, or don't.
fn drawing_names_book() -> Workbook {
    let mut wb = Workbook::new();
    for (name, formula) in
        [("Seed", "RAND()"), ("BrandName", "1"), ("Total", "A1+1"), ("RandomPick", "LAMBDA(x,x+1)"), ("Shift", "LAMBDA(x,RAND()+x)")]
    {
        wb.names_mut().push(gridcraft_model::DefinedName {
            name: name.into(),
            scope: None,
            formula: formula.into(),
            comment: String::new(),
            hidden: false,
        });
    }
    wb
}

/// One formula text from a small grammar that reaches the parts of a tree the precedent walk
/// visits and those it doesn't (LAMBDA parameters, LET variables, LET pairs not starting with a
/// name), with functions and names spelled with RAND in them or not.
fn drawing_formula(state: &mut u64, depth: u32) -> String {
    const FUNCTIONS: [&str; 16] = [
        "RAND",
        "rand",
        "RANDBETWEEN",
        "randBetween",
        "RANDARRAY",
        "_xlfn.RANDARRAY",
        "_xlfn._xlfn.RANDARRAY",
        "_xlws._xlfn.RANDBETWEEN",
        "_xlfn.rand",
        "OPERAND",
        "BRAND",
        "Randomize",
        "RandomPick",
        "SUM",
        "ABS",
        "Shift",
    ];
    const NAMES: [&str; 9] = ["Seed", "BrandName", "Total", "Operands", "randy", "RANDARRAY", "RANDBETWEEN", "SUM", "Shift"];
    const VARIABLES: [&str; 5] = ["randVar", "item", "Brand", "operand_value", "total"];
    let mut pick = |n: usize| (rng(state) % n as u64) as usize;
    let leaf = pick(4);
    if depth == 0 {
        return match leaf {
            0 => "1".to_string(),
            1 => "A1".to_string(),
            2 => "B2:C3".to_string(),
            _ => NAMES[pick(NAMES.len())].to_string(),
        };
    }
    let shape = pick(11);
    let variable = VARIABLES[pick(VARIABLES.len())];
    let other = VARIABLES[pick(VARIABLES.len())];
    let uses = pick(2) == 0;
    match shape {
        0 => {
            let function = FUNCTIONS[pick(FUNCTIONS.len())];
            let count = pick(3);
            let args: Vec<String> = (0..count).map(|_| drawing_formula(state, depth - 1)).collect();
            format!("{function}({})", args.join(","))
        }
        1 => format!("({}+{})", drawing_formula(state, depth - 1), drawing_formula(state, depth - 1)),
        2 => {
            let value = drawing_formula(state, depth - 1);
            let result = if uses { variable.to_string() } else { drawing_formula(state, depth - 1) };
            format!("LET({variable},{value},{result})")
        }
        3 => {
            let (first, second) = (drawing_formula(state, depth - 1), drawing_formula(state, depth - 1));
            let result = if uses { format!("{variable}+{other}") } else { drawing_formula(state, depth - 1) };
            format!("LET({variable},{first},{other},{second},{result})")
        }
        // A pair whose first part is not a name, which the walk doesn't visit.
        4 => format!("LET({},{},{})", drawing_formula(state, depth - 1), drawing_formula(state, depth - 1), drawing_formula(state, depth - 1)),
        5 => {
            let body = if uses { format!("{variable}*2") } else { drawing_formula(state, depth - 1) };
            format!("LAMBDA({variable},{body})({})", drawing_formula(state, depth - 1))
        }
        // A parameter that is not a name.
        6 => format!("LAMBDA({},{})", drawing_formula(state, depth - 1), drawing_formula(state, depth - 1)),
        7 => format!("MAKEARRAY(1,1,{})", ["RANDARRAY", "RANDBETWEEN", "SUM", "Shift", "LAMBDA(r,c,RAND())"][pick(5)]),
        8 => format!("A1:INDEX(B1:B3,{})", drawing_formula(state, depth - 1)),
        9 => "{1,2;3,4}".to_string(),
        _ => format!("-{}%", drawing_formula(state, depth - 1)),
    }
}

/// The name lookups taken from the precedent walk are those `name_lookups` gives for the same
/// tree, over generated formulas, a few fixed ones and a tree past the walk's node bound; and
/// the graph's nodes keep them, for a full build and for formulas entered later.
#[test]
fn the_name_lookups_from_the_precedent_walk_match_a_walk_of_their_own() {
    use crate::eval::{NameCache, precedents_counted};
    use gridcraft_formula::Expr;

    let wb = drawing_names_book();
    let folded = |text: &str| {
        let tree = gridcraft_formula::parse(text).unwrap_or_else(|e| panic!("{text:?}: {e:?}"));
        let (_, _, lookups) = precedents_counted(&wb, 0, &tree, &mut NameCache::default());
        assert_eq!(usize::from(lookups), super::name_lookups(&tree, crate::eval::NAME_LOOKUPS_SCANNED), "{text:?}");
        lookups
    };
    for text in ["RAND()", "SUM(A1:B2)", "Seed", "Seed+BrandName", "RandomPick(1)", "LET(x,1,randVar,2,x)", "LAMBDA(x,Seed)(1)", "INDIRECT(\"A1\")"] {
        folded(text);
    }

    // Generated formulas: formulas with no lookup and with some come up many times.
    let mut state = 0x2545_F491_4F6C_DD1D_u64;
    let mut texts = Vec::new();
    let mut kinds = [0usize; 2];
    for _ in 0..4_000 {
        let depth = 1 + (rng(&mut state) % 4) as u32;
        let text = drawing_formula(&mut state, depth);
        let Ok(tree) = gridcraft_formula::parse(&text) else { continue };
        let (_, _, lookups) = precedents_counted(&wb, 0, &tree, &mut NameCache::default());
        assert_eq!(usize::from(lookups), super::name_lookups(&tree, crate::eval::NAME_LOOKUPS_SCANNED), "{text:?}");
        kinds[usize::from(lookups > 0)] += 1;
        texts.push(text);
    }
    assert!(texts.len() > 3_500, "{} of 4000 generated formulas parsed", texts.len());
    assert!(kinds.iter().all(|&n| n > 300), "no lookup, some: {kinds:?}");

    // Past the node bound the walk stops visiting (the formula is dynamic), and the name
    // lookups come from a walk of the whole tree: the name after the bound counts.
    let mut args = vec![Expr::Number(1.0); 1_000_001];
    args.push(Expr::Call("RAND".into(), Vec::new()));
    args.push(Expr::Name("Seed".into()));
    let long = Expr::Call("SUM".into(), args);
    let (_, dynamic, lookups) = precedents_counted(&wb, 0, &long, &mut NameCache::default());
    assert!(dynamic, "the tree is past the node bound");
    assert_eq!(lookups, 1);

    // The graph's nodes: a full build, then formulas entered over the first ones.
    let mut book = drawing_names_book();
    let cells: Vec<CellRef> = (0..texts.len().min(600) as u32).map(|i| CellRef::new(i, 0)).collect();
    for (at, text) in cells.iter().zip(&texts) {
        book.sheet_mut(0).unwrap().cells.set(*at, Cell::formula(Formula::new(text)));
    }
    // A formula keeping no parsed tree is not counted.
    let bare = CellRef::new(0, 2);
    book.sheet_mut(0).unwrap().cells.set(bare, Cell::formula(Formula { text: "RAND()".into(), expr: None, array: None, dynamic: false }));
    let mut calc = Calc::new();
    calc.recalc_all(&mut book);
    let check = |calc: &Calc, book: &Workbook| {
        for at in &cells {
            let node = calc.graph.nodes.get(&(0, *at)).unwrap_or_else(|| panic!("{at:?} has a node"));
            let tree = book.sheet(0).unwrap().cell(*at).unwrap().formula.as_ref().unwrap().expr.clone().unwrap();
            let walked = super::name_lookups(&tree, crate::eval::NAME_LOOKUPS_SCANNED);
            assert_eq!(node.name_lookups.map(usize::from), Some(walked), "{at:?}");
        }
        let node = calc.graph.nodes.get(&(0, bare)).unwrap();
        assert_eq!(node.name_lookups, None, "no parsed tree");
    };
    check(&calc, &book);
    let mut changed = Vec::new();
    for (at, text) in cells.iter().zip(texts.iter().rev()) {
        book.sheet_mut(0).unwrap().cells.set(*at, Cell::formula(Formula::new(text)));
        changed.push((0, *at));
    }
    calc.cells_changed(&mut book, &changed);
    check(&calc, &book);
}

// End of File //
