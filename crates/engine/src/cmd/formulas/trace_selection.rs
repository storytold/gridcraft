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
    let origin_cell = origin.filter(|&cell| ranges.iter().any(|range| range.contains(cell))).map(RangeRef::cell);
    all.extend(origin_cell);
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

    // Sweep source coverage minus touched merges and the origin cell. Emit
    // whole touched merges separately, omitting the one containing the origin.
    let mut cuts: Vec<_> = touched.iter().map(|&i| merges[i]).collect();
    cuts.extend(origin_cell);
    let mut events = Vec::new();
    for (kind, group) in [(0usize, ranges), (1usize, &cuts[..])] {
        for &r in group {
            let (l, h) = span(&cols, r);
            events.push((r.start.row, kind, l, h, 1));
            events.push((r.end.row + 1, kind, l, h, -1));
        }
    }
    events.sort_unstable();
    let mut coverage = Visibility::new(0, cols.len() - 1);
    let mut out = Vec::new();
    // Open maximal horizontal runs, keyed by their compressed left boundary.
    let mut open = BTreeMap::<usize, (usize, u32)>::new();
    let mut pos = 0;
    while pos < events.len() {
        let row = events[pos].0;
        let before = coverage.clone();
        while pos < events.len() && events[pos].0 == row {
            let (_, kind, l, h, delta) = events[pos];
            Visibility::add(&mut coverage, 0, cols.len() - 1, l, h, kind, delta);
            pos += 1;
        }
        let mut changed = Vec::new();
        Visibility::changes(&before, &coverage, (0, cols.len() - 1), 0, 0, &mut changed);
        // Expand changed spans to the old run boundaries, including adjacent
        // runs that may now join. Unchanged distant runs stay open untouched.
        let mut affected = Vec::new();
        for (mut l, mut h) in changed {
            if let Some((&start, &(end, _))) = open.range(..l).next_back()
                && end >= l
            {
                l = start;
            }
            if let Some((_, &(end, _))) = open.range(l..=h).next_back() {
                h = h.max(end);
            }
            append_span(&mut affected, l, h);
        }
        for (l, h) in affected {
            let old: BTreeMap<_, _> = open.range(l..h).map(|(&start, &(end, row))| ((start, end), row)).collect();
            for &(start, _) in old.keys() {
                open.remove(&start);
            }
            let mut current = Vec::new();
            Visibility::runs(&coverage, (0, cols.len() - 1), 0, (l, h), &mut current);
            let current_set: BTreeSet<_> = current.iter().copied().collect();
            for (&(start, end), &first_row) in &old {
                if !current_set.contains(&(start, end)) {
                    out.push((RangeRef::new(CellRef::new(first_row, cols[start]), CellRef::new(row - 1, cols[end] - 1)), false));
                }
            }
            for (start, end) in current {
                open.insert(start, (end, old.get(&(start, end)).copied().unwrap_or(row)));
            }
        }
    }
    // Closed runs may be encountered out of start order, so retain the old
    // first-emission order used to choose the active range.
    out.sort_by_key(|(r, _)| (r.start.row, r.start.col));
    out.extend(cuts.into_iter().filter(|r| origin.is_none_or(|c| !r.contains(c))).map(|r| (r, true)));
    Some(out)
}

fn append_span(out: &mut Vec<(usize, usize)>, l: usize, h: usize) {
    if let Some(last) = out.last_mut()
        && l <= last.1
    {
        last.1 = last.1.max(h);
    } else {
        out.push((l, h));
    }
}

// Persistent column tree. Each node caches visibility for the four possible
// inherited source/cut states. Row updates copy only changed tree paths.
#[derive(Clone)]
struct Visibility {
    counts: [i32; 2],
    states: [u8; 4], // 0 empty, 1 full, 2 mixed
    children: Option<(std::sync::Arc<Self>, std::sync::Arc<Self>)>,
}

impl Visibility {
    fn new(l: usize, h: usize) -> std::sync::Arc<Self> {
        let children = if h - l > 1 {
            let m = (l + h) / 2;
            Some((Self::new(l, m), Self::new(m, h)))
        } else {
            None
        };
        let mut node = Self { counts: [0; 2], states: [0; 4], children };
        node.refresh();
        std::sync::Arc::new(node)
    }

    fn mask(&self) -> usize {
        usize::from(self.counts[0] > 0) | (usize::from(self.counts[1] > 0) << 1)
    }

    fn refresh(&mut self) {
        for inherited in 0..4 {
            let mask = inherited | self.mask();
            self.states[inherited] = if mask & 2 != 0 {
                0
            } else if let Some((left, right)) = &self.children {
                let (a, b) = (left.states[mask], right.states[mask]);
                if a == b { a } else { 2 }
            } else {
                u8::from(mask & 1 != 0)
            };
        }
    }

    fn add(node: &mut std::sync::Arc<Self>, l: usize, h: usize, lo: usize, hi: usize, kind: usize, delta: i32) {
        if hi <= l || h <= lo {
            return;
        }
        let node = std::sync::Arc::make_mut(node);
        if lo <= l && h <= hi {
            node.counts[kind] += delta;
        } else if let Some((left, right)) = &mut node.children {
            let m = (l + h) / 2;
            Self::add(left, l, m, lo, hi, kind, delta);
            Self::add(right, m, h, lo, hi, kind, delta);
        }
        node.refresh();
    }

    fn changes(
        before: &std::sync::Arc<Self>,
        after: &std::sync::Arc<Self>,
        (l, h): (usize, usize),
        a: usize,
        b: usize,
        out: &mut Vec<(usize, usize)>,
    ) {
        let (old, new) = (before.states[a], after.states[b]);
        if (old == new && old != 2) || (a == b && std::sync::Arc::ptr_eq(before, after)) {
            return;
        }
        if old != 2 && new != 2 {
            append_span(out, l, h);
            return;
        }
        if let (Some((al, ar)), Some((bl, br))) = (&before.children, &after.children) {
            let m = (l + h) / 2;
            let (a, b) = (a | before.mask(), b | after.mask());
            Self::changes(al, bl, (l, m), a, b, out);
            Self::changes(ar, br, (m, h), a, b, out);
        }
    }

    fn runs(node: &Self, (l, h): (usize, usize), inherited: usize, (lo, hi): (usize, usize), out: &mut Vec<(usize, usize)>) {
        if hi <= l || h <= lo {
            return;
        }
        match node.states[inherited] {
            0 => (),
            1 => append_span(out, l.max(lo), h.min(hi)),
            _ => {
                if let Some((left, right)) = &node.children {
                    let m = (l + h) / 2;
                    let inherited = inherited | node.mask();
                    Self::runs(left, (l, m), inherited, (lo, hi), out);
                    Self::runs(right, (m, h), inherited, (lo, hi), out);
                }
            }
        }
    }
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
    fn unchanged_runs_keep_their_vertical_extent() {
        let sheet = Sheet::new("Sheet");
        let result = normalize(&sheet, &[range("A1:A20"), range("C1:C20"), range("B10:B11"), range("E5:E8")], None).unwrap();
        let actual: Vec<_> = result.iter().map(|(r, _)| r.a1()).collect();
        let expected: Vec<_> = ["A1:A9", "C1:C9", "E5:E8", "A10:C11", "A12:A20", "C12:C20"].into_iter().map(str::to_string).collect();
        assert_eq!(actual, expected);
        assert!(result.iter().all(|(_, merged)| !merged));
    }

    #[test]
    fn overlapping_references_form_disjoint_compact_areas() {
        let sheet = Sheet::new("Sheet");
        let result = normalize(&sheet, &[range("A1:A3"), range("A2:A4")], None).unwrap();
        assert_eq!(result, vec![(range("A1:A4"), false)]);
    }

    #[test]
    fn excludes_the_origin_inside_an_unmerged_reference() {
        let sheet = Sheet::new("Sheet");
        let origin = CellRef::parse("B1").unwrap();
        let result = normalize(&sheet, &[range("A1:C1")], Some(origin)).unwrap();
        assert_eq!(result, vec![(range("A1"), false), (range("C1"), false)]);
    }

    #[test]
    fn origin_only_merged_reference_normalizes_to_no_candidate() {
        let mut sheet = Sheet::new("Sheet");
        sheet.merges.push(range("A1:B1"));
        assert!(normalize(&sheet, &[range("A1:B1")], Some(CellRef::parse("A1").unwrap())).unwrap().is_empty());
    }
}
