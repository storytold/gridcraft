//! The references a formula writes, in reading order, which Trace Error takes one link at a time.

use super::*;
use crate::eval::Area;
use gridcraft_core::RangeRef;

/// `=ROWS(<chain>)` where the chain is a range operation over about `links` distinct cells of A to
/// Z, joined by `:` (which the parser nests to the left, each link closing over all before it),
/// with three irregular links: one on the sheet `Other` about a third of the way (in parentheses,
/// which keep `A1:Other!B1` from reading as a span of sheets), one INDEX result
/// about halfway, and a repeat of the first cell about two thirds of the way.
fn chain(links: usize) -> String {
    let cells = (1..=99u32).flat_map(|row| (b'A'..=b'Z').map(move |col| format!("{}{row}", col as char)));
    let mut written: Vec<String> = cells.take(links + 1).collect();
    if let Some(at) = written.get_mut(links / 3) {
        *at = format!("(Other!{at})");
    }
    if let Some(at) = written.get_mut(links / 2) {
        *at = "INDEX(B5:B9,3)".to_string();
    }
    if let Some(at) = written.get_mut(2 * links / 3) {
        *at = "A1".to_string();
    }
    format!("=ROWS({})", written.join(":"))
}

#[test]
fn the_references_in_order_of_a_range_chain_take_work_in_proportion_to_its_links() {
    // Each link of a chain closes one range around all the links before it. Each range keeps its
    // own boxes, and hands them to the enclosing range when it closes, so placing the areas into
    // boxes takes a few looks per link at any length. Closing each range over all the areas listed
    // before it, as the walk did, looked about 2,000 times per link at the longest chain here.
    let mut t = T::new();
    t.wb.sheets.push(std::sync::Arc::new(gridcraft_model::Sheet::new("Other")));
    let mut per_link = Vec::new();
    for links in [200, 700, 2_000] {
        let text = chain(links);
        assert!(text.len() <= gridcraft_formula::MAX_FORMULA_LEN, "the chain of {links} links fits in a formula");
        let e = gridcraft_formula::parse(&text).unwrap();
        crate::eval::BOXES_LOOKED_AT.with(|n| n.set(0));
        let areas = crate::eval::references_in_order(&t.wb, 0, &e);
        let looked_at = crate::eval::BOXES_LOOKED_AT.with(std::cell::Cell::get);
        // The last range closes into one box per sheet, Sheet1's first: from A1 to the chain's last
        // cell, in column Z, and down to row 9 at least for the INDEX range; and Other's around its
        // one cell.
        let cell = |at: usize| CellRef::new(u32::try_from(at / 26).unwrap(), u32::try_from(at % 26).unwrap());
        let last = CellRef::new(cell(links).row.max(8), 25);
        let other = cell(links / 3);
        let ends = [Area { sheet: 0, range: RangeRef::new(c("A1"), last) }, Area { sheet: 1, range: RangeRef::new(other, other) }];
        assert_eq!(areas.get(areas.len().saturating_sub(2)..), Some(&ends[..]), "{links} links");
        per_link.push((links, looked_at as f64 / links as f64));
    }
    let (fewest, most) = per_link.iter().fold((f64::MAX, 0.0f64), |(lo, hi), &(_, each)| (lo.min(each), hi.max(each)));
    assert!(most <= 1.5 * fewest, "looks per link grow with the chain: {per_link:?}");
}
