//! A read that declines its fast path because an array of the round meets its range, and then
//! fails (on the cell's work charge or at the cell limit) before it reads the block: the arrays
//! reaching into the range from outside are still noted for the round check, so a planned round
//! that read them before row-major order would have is calculated again in row-major order.

use super::*;
use crate::recalc::tests::FastRead;

/// Independent formulas below the readers, enough to make the round planned and threaded, in
/// three shapes, with one different formula among them.
fn fillers(rows: std::ops::RangeInclusive<u32>) -> Vec<(String, String)> {
    rows.map(|r| {
        let input = match r % 3 {
            _ if r == 377 => "=LEN(\"irregular\")".to_string(),
            0 => format!("=ROW()*3+{r}"),
            1 => "=COLUMN()+ROW()".to_string(),
            _ => format!("=MOD(ROW(),7)+{}", r % 11),
        };
        (format!("A{r}"), input)
    })
    .collect()
}

/// The workbook `cells` plus `extra`, calculated in row-major order on one thread as outside
/// tests (`threads` `None`), or planned on `threads` threads with every level of at least
/// `parallel_min` formulas on workers. The in-tree check (`assert_row_major_agrees`) panics on a
/// kept planned round that differs from row-major order.
fn book(cells: &[(&str, &str)], extra: &[(String, String)], threads: Option<u32>, parallel_min: usize) -> T {
    let mut t = match threads {
        Some(n) => T::new().threads(n),
        None => T::new().threads(1).planning_as_shipped(),
    };
    t.calc.parallel_min = parallel_min;
    t.load(cells.iter().map(|(at, input)| (at.to_string(), input.to_string())).chain(extra.iter().cloned()));
    t
}

/// Each workbook gives on 1, 2 and 4 planned threads what row-major order gives, with every level
/// threaded and with `PARALLEL_MIN`'s default, whatever `GRIDCRAFT_PARALLEL_MIN` says.
fn agrees_with_row_major(what: &str, cells: &[(&str, &str)], extra: &[(String, String)], reader: &str) {
    let row_major = book(cells, extra, None, 512);
    for parallel_min in [1, 512] {
        for n in [1, 2, 4] {
            let planned = book(cells, extra, Some(n), parallel_min);
            assert_eq!(planned.get(reader), row_major.get(reader), "{what}: {reader} on {n} threads, parallel_min {parallel_min}");
            same_values(&row_major, &planned, &format!("{what} on {n} threads, parallel_min {parallel_min}"));
        }
    }
}

/// COUNT over a block a new array reaches into from its left: the block's remembered count is
/// declined, and the walk fails on the cell's work charge before it reads anything. In the first
/// round in row-major order, A1 is calculated before B2 lays out its array and counts the one
/// number; the planned round lays it out first.
#[test]
fn a_count_declined_for_an_array_beside_it_is_noted_for_the_round_check() {
    let cells = [("A1", "=COUNT(C2:XFD1048576)+A3"), ("B2", "=SEQUENCE(1,2)"), ("A3", "=1"), ("XFD1048576", "1")];
    agrees_with_row_major("COUNT", &cells, &fillers(10..=609), "A1");
}

/// COUNT through INDIRECT over a block holding an array's stored spill, its anchor after the
/// reader in row-major order and recalculated in the same round: no spill of the round meets the
/// block yet, so the count is declined for the stored spilled values, and the walk fails on the
/// cell's work charge before it reads the block. The pair of the reader and the anchor is noted
/// all the same, on any thread count.
#[test]
fn a_count_declined_for_a_stored_spill_in_its_block_notes_the_pair() {
    let mut cells = vec![
        ("A1".to_string(), "=COUNT(INDIRECT(\"C2:XFD1048576\"))+E1".to_string()),
        ("B2".to_string(), "=SEQUENCE(1,E1)".to_string()),
        ("E1".to_string(), "3".to_string()),
        ("H7".to_string(), "9".to_string()),
        ("XFD1048576".to_string(), "1".to_string()),
    ];
    // Formulas that read E1 too, so that the edit's round is wide enough for the workers.
    cells.extend((10..=609u32).map(|r| {
        let input = match r % 3 {
            _ if r == 377 => "=LEN(\"irregular\")+E1".to_string(),
            0 => format!("=ROW()*3+{r}+E1"),
            1 => "=COLUMN()+ROW()+E1".to_string(),
            _ => format!("=MOD(ROW(),7)+{}+E1", r % 11),
        };
        (format!("A{r}"), input)
    }));
    for edit in ["5", "1", "2"] {
        let mut row_major = book(&[], &cells, None, 512);
        row_major.set("E1", edit);
        for parallel_min in [1, 512] {
            for n in [1, 2, 4] {
                let what = format!("E1 = {edit} on {n} threads, parallel_min {parallel_min}");
                let mut planned = book(&[], &cells, Some(n), parallel_min);
                planned.set("E1", edit);
                planned.assert_workers_ran(&what);
                assert!(planned.calc.plans_made > 0, "{what}: the round was planned");
                assert!(planned.calc.unforced_noted > 0, "{what}: the pair of A1 and B2 is noted");
                same_values(&row_major, &planned, &what);
            }
        }
    }
}

/// SUM over a sparse block a new array reaches into from its left: the sparse walk is declined,
/// and reading the block whole fails at the cell limit before it notes the array.
#[test]
fn a_sum_declined_for_an_array_beside_it_is_noted_for_the_round_check() {
    let cells = [("A1", "=SUM(C2:V1000001)+A3"), ("B2", "=SEQUENCE(1,2)"), ("A3", "=1"), ("V1000001", "1")];
    agrees_with_row_major("SUM", &cells, &fillers(10..=609), "A1");
}

/// The same declines with other shapes: AVERAGE and COUNT over blocks an array reaches into from
/// above (anchored in the readers' row, after them), the readers in another column, more than one
/// number in the block, and fewer fillers in another order with one of another shape.
#[test]
fn reads_declined_for_an_array_above_them_are_noted_for_the_round_check() {
    let mut extra: Vec<(String, String)> = fillers(12..=540).into_iter().rev().collect();
    extra.push(("A700".to_string(), "=TEXT(ROW(),\"0\")".to_string()));
    let average = [("B1", "=AVERAGE(D2:W1000001)+B4"), ("D1", "=SEQUENCE(3)*5"), ("B4", "=2"), ("W1000001", "4"), ("W999", "7")];
    agrees_with_row_major("AVERAGE", &average, &extra, "B1");
    let count = [("B1", "=COUNT(D2:XFD1048576)*2+B4"), ("D1", "=SEQUENCE(4,1,9)"), ("B4", "=3"), ("XFD1048576", "1"), ("M70000", "8")];
    agrees_with_row_major("COUNT from above", &count, &extra, "B1");
}

/// TRIMRANGE through INDIRECT over a block holding a formula of the round (D5) and an array's
/// stored spill, its anchor (B2) after the reader in row-major order and recalculated in the same
/// round: the bounds read from the store is declined, and the pair of the reader and the anchor is
/// noted. Asked of the host directly, each fast block read notes the pair when it declines such a
/// block, the bounds read included; in a round, the planned values are row-major order's on any
/// thread count.
#[test]
fn trimmed_bounds_declined_for_a_stored_spill_note_the_pair() {
    let mut cells = vec![
        ("A1".to_string(), "=COLUMNS(TRIMRANGE(INDIRECT(\"C2:H9\")))+E1".to_string()),
        ("B2".to_string(), "=SEQUENCE(1,E1)".to_string()),
        ("D5".to_string(), "=E1*2+1".to_string()),
        ("E1".to_string(), "3".to_string()),
        ("F8".to_string(), "4".to_string()),
    ];
    let pending = [("A1", "=COLUMNS(TRIMRANGE(INDIRECT(\"C2:H9\")))+E1"), ("B2", "=SEQUENCE(1,E1)"), ("D5", "=E1*2+1")];
    let stored = book(&[], &cells, None, 512);
    let pair = ((0, c("A1")), (0, c("B2")));
    let at = |s: &str| gridcraft_core::RangeRef::parse(s).unwrap();
    for (read, block) in [(FastRead::Bounds, "C2:H9"), (FastRead::Sum, "D1:F6"), (FastRead::Visit, "C2:D40")] {
        let (declined, noted) = crate::recalc::tests::probe_declined_read(&stored.wb, &pending, "A1", read, at(block));
        assert!(declined, "{read:?} over {block}: declined for the stored spill");
        assert!(noted.contains(&pair), "{read:?} over {block}: the pair of A1 and B2 is noted, not {noted:?}");
    }
    // Formulas that read E1 too, so that the edit's round is wide enough for the workers.
    cells.extend((10..=609u32).map(|r| {
        let input = match r % 3 {
            _ if r == 451 => "=LEN(\"another\")+E1".to_string(),
            0 => format!("=ROW()*5+{r}+E1"),
            1 => "=COLUMN()*ROW()+E1".to_string(),
            _ => format!("=MOD(ROW(),5)+{}+E1", r % 13),
        };
        (format!("A{r}"), input)
    }));
    for edit in ["7", "1", "4"] {
        let mut row_major = book(&[], &cells, None, 512);
        row_major.set("E1", edit);
        for parallel_min in [1, 512] {
            for n in [1, 2, 4] {
                let what = format!("E1 = {edit} on {n} threads, parallel_min {parallel_min}");
                let mut planned = book(&[], &cells, Some(n), parallel_min);
                planned.set("E1", edit);
                planned.assert_workers_ran(&what);
                assert!(planned.calc.plans_made > 0, "{what}: the round was planned");
                assert!(planned.calc.unforced_noted > 0, "{what}: the pair of A1 and B2 is noted");
                assert_eq!(planned.get("A1"), row_major.get("A1"), "{what}: A1");
                same_values(&row_major, &planned, &what);
            }
        }
    }
}
