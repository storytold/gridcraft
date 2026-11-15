//! Tests of the plan of a round: areas and reads the wrong way round (#2319's planning
//! commit), in a module of their own rather than `recalc::tests`.

use gridcraft_core::{CellRef, RangeRef, Value};
use gridcraft_model::{Cell, Formula, Workbook};

use super::{Calc, HashMap, Key};

/// A formula `J1` reading `area` and a dirty formula `B2` inside it, on the first sheet: the
/// two in row-major order, and the calculation state that holds them.
fn reader_over(area: RangeRef) -> (Workbook, Calc, Vec<Key>) {
    use super::Node;
    use crate::eval::Area;
    let mut wb = Workbook::new();
    let mut calc = Calc::new();
    let (reader, inside) = ((0, CellRef::new(0, 9)), (0, CellRef::new(1, 1)));
    for k in [reader, inside] {
        if let Some(sh) = wb.sheet_mut(0) {
            sh.cells.set(k.1, Cell::formula(Formula::new("=1")));
        }
    }
    calc.graph.insert(reader, Node::new(vec![Area { sheet: 0, range: area }], false, None));
    calc.graph.insert(inside, Node::new(Vec::new(), false, None));
    (wb, calc, vec![reader, inside])
}

/// The levels of a formula `J1` reading `area`, of dirty formulas at `formulas` that read
/// nothing, and of constants at `constants`, on the first sheet.
fn levels_over(area: RangeRef, formulas: &[CellRef], constants: &[CellRef]) -> Result<Vec<Vec<Key>>, String> {
    use super::Node;
    use crate::eval::Area;
    let mut wb = Workbook::new();
    let mut calc = Calc::new();
    let reader = (0, CellRef::new(0, 9));
    let mut dirty = vec![reader];
    calc.graph.insert(reader, Node::new(vec![Area { sheet: 0, range: area }], false, None));
    for &at in formulas {
        dirty.push((0, at));
        calc.graph.insert((0, at), Node::new(Vec::new(), false, None));
    }
    let sh = wb.sheet_mut(0).ok_or("no sheet")?;
    for &(_, at) in &dirty {
        sh.cells.set(at, Cell::formula(Formula::new("=1")));
    }
    for &at in constants {
        sh.cells.set(at, Cell::value(Value::Number(1.0)));
    }
    dirty.sort_unstable();
    let plan = calc.graph.levels(&wb, &dirty).map_err(|e| format!("{e:?}"))?;
    Ok(plan.levels().map(<[Key]>::to_vec).collect())
}

/// `area` the wrong way round: both corners swapped, the rows only, and the columns only.
fn backward(area: RangeRef) -> [RangeRef; 3] {
    let (top, bottom) = (area.start, area.end);
    [
        RangeRef { start: bottom, end: top },
        RangeRef { start: CellRef::new(bottom.row, top.col), end: CellRef::new(top.row, bottom.col) },
        RangeRef { start: CellRef::new(top.row, bottom.col), end: CellRef::new(bottom.row, top.col) },
    ]
}

/// An area with its corners the wrong way round (start after end), as a range built in memory
/// can be, is planned as the same area in order, whichever of its rows and columns are
/// backward: the column walk took the width as end minus start and overflowed, and the rows
/// taken as they came gave an empty span, so the reader missed the formula inside. A constant
/// at `B3`, under that formula, blocks the spill wait that otherwise held the reader back
/// anyway. A reader of more formulas than get an exact list (counted again as levels complete)
/// waits for them too.
#[test]
fn an_area_the_wrong_way_round_is_planned_as_the_area_in_order() {
    let (reader, inside) = ((0, CellRef::new(0, 9)), (0, CellRef::new(1, 1)));
    let ordered = RangeRef::new(CellRef::new(0, 0), CellRef::new(5, 5));
    for constants in [&[][..], &[CellRef::new(2, 1)]] {
        let levels = |area| levels_over(area, &[inside.1], constants);
        assert_eq!(levels(ordered), Ok(vec![vec![inside], vec![reader]]), "{constants:?}");
        for area in backward(ordered) {
            assert_eq!(levels(area), levels(ordered), "{area:?}, constants {constants:?}");
        }
    }
    let column = RangeRef::new(CellRef::new(0, 0), CellRef::new(99, 0));
    let many: Vec<CellRef> = (1..=70).map(|r| CellRef::new(r, 0)).collect();
    let first: Vec<Key> = many.iter().map(|&c| (0, c)).collect();
    assert_eq!(levels_over(column, &many, &[]), Ok(vec![first, vec![reader]]));
    for area in backward(column) {
        assert_eq!(levels_over(area, &many, &[]), levels_over(column, &many, &[]), "{area:?}");
    }
}

/// A reader of an area the wrong way round waits for the dirty formula above the area, which
/// spills into it, as it would for the area in order: the wait looks at the cell at the top
/// of the area (`B6`, empty here), not at its start as it came (`B10`, which holds a value).
/// With the spans of the area's columns kept, and with the area over more dirty columns than
/// are kept (visited again).
#[test]
fn a_reader_of_an_area_the_wrong_way_round_waits_for_the_spill_above_it() {
    let (reader, above) = ((0, CellRef::new(0, 9)), (0, CellRef::new(2, 1)));
    let bottom = CellRef::new(9, 1);
    for width in [5u32, 75] {
        let ordered = RangeRef::new(CellRef::new(5, 1), CellRef::new(9, width));
        // Below the area, in its columns: they read nothing and have nothing over them.
        let mut formulas: Vec<CellRef> = (2..=width).filter(|&c| c != 9).map(|c| CellRef::new(20, c)).collect();
        formulas.push(above.1);
        let mut first: Vec<Key> = formulas.iter().map(|&c| (0, c)).collect();
        first.sort_unstable();
        assert_eq!(levels_over(ordered, &formulas, &[bottom]), Ok(vec![first, vec![reader]]), "{width} columns");
        for area in backward(ordered) {
            assert_eq!(levels_over(area, &formulas, &[bottom]), levels_over(ordered, &formulas, &[bottom]), "{area:?}");
        }
    }
}

/// The order check looks a read or a reference up as the same range in order, whichever way
/// round its corners came: a backward range made the sorted maps it searches panic ("range
/// start is greater than range end").
#[test]
fn a_read_the_wrong_way_round_is_looked_up_as_the_range_in_order() {
    let ordered = RangeRef::new(CellRef::new(0, 0), CellRef::new(5, 5));
    let backward = RangeRef { start: ordered.end, end: ordered.start };
    let roots = |area: RangeRef, read: RangeRef| {
        let (_, calc, dirty) = reader_over(area);
        let reads = [(dirty[0], 0, read)];
        calc.forcing_roots(&dirty, &reads, &mut 1_000)
    };
    let expected: HashMap<Key, usize> = [((0, CellRef::new(1, 1)), 0)].into_iter().collect();
    assert_eq!(roots(ordered, ordered), Some(expected.clone()));
    // Through the graph's areas, and through the noted reads.
    assert_eq!(roots(backward, ordered), Some(expected.clone()));
    assert_eq!(roots(RangeRef::cell(CellRef::new(0, 9)), backward), Some(expected));
}

/// The order check looks a noted read up among the round's arrays as the same range in
/// order, whichever way round its corners came, as `forcing_roots` does: `J1`, planned before
/// the new array at `D10` and reading its cells, sends the round back. The block walk took a
/// backward read's height as end minus start and overflowed, and in a build without overflow
/// checks the read met no array and the round was kept.
#[test]
fn a_noted_read_the_wrong_way_round_meets_the_array_it_covers() {
    use super::{Node, Redo, RoundOut, SpillIndex, pass_host::Watch};
    let (reader, anchor) = ((0, CellRef::new(0, 9)), (0, CellRef::new(9, 3)));
    let mut calc = Calc::new();
    for k in [reader, anchor] {
        calc.graph.insert(k, Node::new(Vec::new(), false, None));
    }
    let wb = Workbook::new();
    let dirty = [reader, anchor];
    let check = |read: RangeRef| {
        let column = gridcraft_core::Array::new(3, 1, vec![Value::Number(1.0); 3]).ok_or("no array")?;
        let watch = Watch { times: vec![(reader, 0, 1), (anchor, 2, 3)], reads: vec![(reader, 0, read)], ..Default::default() };
        let mut laid = SpillIndex::default();
        laid.insert(anchor, column.rows, column.cols);
        let out = RoundOut {
            results: HashMap::default(),
            spills: [(anchor, std::sync::Arc::new(column))].into_iter().collect(),
            laid,
            cycles: Vec::new(),
            watch,
            reasons: HashMap::default(),
        };
        Ok::<_, String>(calc.agrees_with_row_major(&wb, &dirty, &out, &mut 1_000))
    };
    let ordered = RangeRef::new(CellRef::new(0, 3), CellRef::new(299, 3));
    assert_eq!(check(ordered), Ok(Err(Redo::Order)));
    assert_eq!(check(RangeRef { start: ordered.end, end: ordered.start }), check(ordered));
}

// End of File //
