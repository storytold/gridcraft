//! Compact selection geometry for dependency tracing.
use std::collections::{BTreeMap, BTreeSet};

use gridcraft_core::{CellRef, RangeRef};
use gridcraft_model::Sheet;

// Range-add coverage on compressed column boundaries. A node's count covers its
// entire span; any records whether any descendant has coverage.
struct Coverage {
    n: usize,
    count: Vec<i32>,
    any: Vec<bool>,
}

impl Coverage {
    fn new(n: usize) -> Self {
        Self { n, count: vec![0; 4 * n.max(1)], any: vec![false; 4 * n.max(1)] }
    }

    fn add(&mut self, lo: usize, hi: usize, delta: i32) {
        self.update(1, 0, self.n, lo, hi, delta);
    }

    fn update(&mut self, i: usize, l: usize, r: usize, lo: usize, hi: usize, delta: i32) {
        if hi <= l || r <= lo {
            return;
        }
        if lo <= l && r <= hi {
            self.count[i] += delta;
        } else {
            let m = (l + r) / 2;
            self.update(i * 2, l, m, lo, hi, delta);
            self.update(i * 2 + 1, m, r, lo, hi, delta);
        }
        self.any[i] = self.count[i] > 0 || (r - l > 1 && (self.any[i * 2] || self.any[i * 2 + 1]));
    }

    fn intersects(&self, lo: usize, hi: usize) -> bool {
        self.query(1, 0, self.n, lo, hi)
    }

    fn query(&self, i: usize, l: usize, r: usize, lo: usize, hi: usize) -> bool {
        if hi <= l || r <= lo || !self.any[i] {
            return false;
        }
        if self.count[i] > 0 || (lo <= l && r <= hi) {
            return true;
        }
        let m = (l + r) / 2;
        self.query(i * 2, l, m, lo, hi) || self.query(i * 2 + 1, m, r, lo, hi)
    }
}

fn columns(ranges: &[RangeRef]) -> Vec<u32> {
    let mut cols = BTreeSet::new();
    for r in ranges {
        cols.insert(r.start.col);
        cols.insert(r.end.col + 1);
    }
    cols.into_iter().collect()
}

fn span(cols: &[u32], r: RangeRef) -> (usize, usize) {
    (cols.partition_point(|&c| c < r.start.col), cols.partition_point(|&c| c <= r.end.col))
}

// Return disjoint normalized rectangles and whether each is an indivisible merge.
// Invalid overlapping merges are rejected instead of producing an ambiguous selection.
pub(super) fn normalize(sheet: &Sheet, ranges: &[RangeRef], origin: Option<CellRef>) -> Option<Vec<(RangeRef, bool)>> {
    if ranges.is_empty() {
        return Some(Vec::new());
    }
    let bounds = ranges.iter().copied().reduce(|a, b| a.union(&b))?;
    let merges: Vec<_> = sheet.merges.iter().copied().filter(|r| r.intersects(&bounds)).collect();
    let mut all = ranges.to_vec();
    all.extend_from_slice(&merges);
    let cols = columns(&all);
    let mut events = Vec::new();
    // End events precede starts on the same row.
    for (i, r) in ranges.iter().enumerate() {
        events.push((r.start.row, 2u8, i));
        events.push((r.end.row + 1, 0u8, i));
    }
    for (i, r) in merges.iter().enumerate() {
        events.push((r.start.row, 3u8, i));
        events.push((r.end.row + 1, 1u8, i));
    }
    events.sort_unstable();
    let mut source = Coverage::new(cols.len() - 1);
    let mut active = BTreeMap::<u32, usize>::new();
    let mut pending = BTreeMap::<u32, usize>::new();
    let mut touched = BTreeSet::new();
    for (_, kind, i) in events {
        match kind {
            0 => {
                let (l, r) = span(&cols, ranges[i]);
                source.add(l, r, -1);
            }
            1 => {
                let col = merges[i].start.col;
                active.remove(&col);
                pending.remove(&col);
            }
            2 => {
                let r = ranges[i];
                let (l, h) = span(&cols, r);
                source.add(l, h, 1);
                // Pending merges are disjoint on this row. Remove each on its
                // first intersection, so it is visited at most once here.
                let mut hits = Vec::new();
                if let Some((_, &j)) = pending.range(..r.start.col).next_back()
                    && merges[j].end.col >= r.start.col
                {
                    hits.push(j);
                }
                hits.extend(pending.range(r.start.col..=r.end.col).map(|(_, &j)| j));
                for j in hits {
                    pending.remove(&merges[j].start.col);
                    touched.insert(j);
                }
            }
            _ => {
                let r = merges[i];
                if active.range(..=r.end.col).next_back().is_some_and(|(_, &j)| merges[j].end.col >= r.start.col) {
                    return None;
                }
                active.insert(r.start.col, i);
                let (l, h) = span(&cols, r);
                if source.intersects(l, h) {
                    touched.insert(i);
                } else {
                    pending.insert(r.start.col, i);
                }
            }
        }
    }

    // Sweep source coverage minus touched merges. Emit the whole touched
    // merges separately, omitting the one containing the origin.
    let cuts: Vec<_> = touched.iter().map(|&i| merges[i]).collect();
    let mut events = Vec::new();
    for (kind, group) in [(0usize, ranges), (1usize, &cuts[..])] {
        for &r in group {
            let (l, h) = span(&cols, r);
            events.push((r.start.row, kind, l, h, 1));
            events.push((r.end.row + 1, kind, l, h, -1));
        }
    }
    events.sort_unstable();
    let mut source = Coverage::new(cols.len() - 1);
    let mut cuts_tree = Coverage::new(cols.len() - 1);
    let mut out: Vec<(RangeRef, bool)> = Vec::new();
    let mut previous = BTreeMap::<(u32, u32), usize>::new();
    let mut pos = 0;
    while pos < events.len() {
        let row = events[pos].0;
        while pos < events.len() && events[pos].0 == row {
            let (_, kind, l, h, delta) = events[pos];
            if kind == 0 {
                source.add(l, h, delta);
            } else {
                cuts_tree.add(l, h, delta);
            }
            pos += 1;
        }
        let Some(&(next, ..)) = events.get(pos) else { break };
        let mut spans = Vec::new();
        collect(&source, &cuts_tree, (1, 0, cols.len() - 1), false, false, &mut spans);
        let mut current = BTreeMap::new();
        for (l, h) in spans {
            let key = (cols[l], cols[h] - 1);
            let index = if let Some(&index) = previous.get(&key)
                && out[index].0.end.row + 1 == row
            {
                out[index].0.end.row = next - 1;
                index
            } else {
                let index = out.len();
                out.push((RangeRef::new(CellRef::new(row, key.0), CellRef::new(next - 1, key.1)), false));
                index
            };
            current.insert(key, index);
        }
        previous = current;
    }
    out.extend(cuts.into_iter().filter(|r| origin.is_none_or(|c| !r.contains(c))).map(|r| (r, true)));
    Some(out)
}

fn collect(src: &Coverage, cut: &Coverage, (i, l, r): (usize, usize, usize), covered: bool, excluded: bool, out: &mut Vec<(usize, usize)>) {
    let covered = covered || src.count[i] > 0;
    let excluded = excluded || cut.count[i] > 0;
    if excluded || (!covered && !src.any[i]) {
        return;
    }
    if covered && !cut.any[i] {
        if let Some(last) = out.last_mut()
            && last.1 == l
        {
            last.1 = r;
        } else {
            out.push((l, r));
        }
        return;
    }
    if r - l <= 1 {
        return;
    }
    let m = (l + r) / 2;
    collect(src, cut, (i * 2, l, m), covered, excluded, out);
    collect(src, cut, (i * 2 + 1, m, r), covered, excluded, out);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(a: &str) -> RangeRef {
        RangeRef::parse(a).unwrap()
    }

    #[test]
    fn many_independent_merges_remain_independent() {
        let mut sheet = Sheet::new("Sheet");
        sheet.merges = (0..256).map(|i| RangeRef::new(CellRef::new(i * 2, 0), CellRef::new(i * 2, 1))).collect();
        let source = RangeRef::new(CellRef::new(0, 0), CellRef::new(511, 0));
        let result = normalize(&sheet, &[source], None).unwrap();
        assert_eq!(result.len(), 512);
        assert!(result.iter().filter(|(_, merged)| *merged).map(|(r, _)| *r).eq(sheet.merges.iter().copied()));
        assert!(result.iter().filter(|(_, merged)| !*merged).map(|(r, _)| *r).eq((0..256).map(|i| RangeRef::cell(CellRef::new(i * 2 + 1, 0)))));
        let without_origin = normalize(&sheet, &[source], Some(CellRef::new(4, 0))).unwrap();
        assert_eq!(without_origin.len(), 511);
    }

    #[test]
    fn overlapping_references_form_disjoint_compact_areas() {
        let sheet = Sheet::new("Sheet");
        let result = normalize(&sheet, &[range("A1:A3"), range("A2:A4")], None).unwrap();
        assert_eq!(result, vec![(range("A1:A4"), false)]);
    }

    #[test]
    fn origin_only_merged_reference_normalizes_to_no_candidate() {
        let mut sheet = Sheet::new("Sheet");
        sheet.merges.push(range("A1:B1"));
        assert!(normalize(&sheet, &[range("A1:B1")], Some(CellRef::parse("A1").unwrap())).unwrap().is_empty());
    }
}
