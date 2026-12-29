//! A small self-written rasteriser: every primitive becomes one or more even-odd filled paths,
//! scan-converted with 4 vertical sub-samples and exact horizontal coverage (anti-aliased).
//! Text is not drawn (tests check geometry, the UI draws real glyphs).

use crate::{Prim, Rgba};
use std::collections::BTreeMap;

/// Largest image we allocate (pixels).
const MAX_PIXELS: u64 = 64 * 1024 * 1024;
/// Aggregate decoded-image memory one rasterise call may retain. Work units only bound drawing,
/// not distinct payloads, so many large pictures could otherwise allocate gigabytes.
const MAX_DECODED_IMAGE_BYTES: u64 = 256 * 1024 * 1024;
const SUB: usize = 4;
/// Scan-conversion work one [`rasterize`] call may do: edge tests (an active edge at one
/// sub-sample) plus covered pixels blended. Edges are only tested on the rows they cross, but a
/// caller can still pass enough geometry to keep the rasteriser busy for minutes on a small
/// image; once the allowance is spent the remaining fills are skipped. 2^28 is about a second,
/// far beyond any chart.
const MAX_SCAN_WORK: u64 = 1 << 28;
/// Most points one filled path may have: more is skipped before any edge is built. Chart
/// renderers cap and decimate their paths far below this; it only bounds direct callers.
const MAX_FILL_POINTS: usize = 1 << 22;
/// Aggregate edge allowance for one queued opaque batch. Each edge is 24 bytes, so a batch
/// retains at most ~24 MiB of prepared geometry; the scan-work allowance only counts scanning,
/// not the edge vectors a same-colour run would otherwise hold until its colour changes.
const MAX_OPAQUE_BATCH_EDGES: usize = 1 << 20;
/// Most row-span entries (coalesced runs plus their intervals) a deferred opaque scan may retain.
/// Past this the scan stops like the work allowance does, so a path with a distinct span on every
/// row cannot retain unbounded row state before the colour changes.
const MAX_CARRY_ENTRIES: usize = 1 << 17;
/// Most row-span entries one deferred scan may stage before finishing. This bounds the temporary
/// memory of the staging list on its own, so repeating coverage the carry map already holds does
/// not exhaust the retained allowance before insertion can coalesce it.
const MAX_DEFERRED_ENTRIES: usize = MAX_CARRY_ENTRIES;

/// Most points one stroked polyline may have: more is skipped before any segment path is built
/// (each segment becomes its own quad). Charts hold at most 100,000 points per series and draw far
/// fewer; it only bounds direct callers.
const MAX_STROKE_POINTS: usize = 1 << 17;

type Path = Vec<Vec<[f32; 2]>>;
/// Unioned horizontal intervals per vertical sub-sample for one row.
type RowSpans = [Vec<(f32, f32)>; SUB];

/// One filled path prepared for scan-conversion inside a same-colour opaque batch.
struct BatchPath {
    /// Edges as `[top y, bottom y, x0, y0, x1, y1]`, sorted by top.
    edges: Vec<[f32; 6]>,
    /// Index of the next edge to activate as rows advance.
    next: usize,
    /// Edges crossing the current row.
    active: Vec<[f32; 6]>,
    /// Canvas-clipped bounding box.
    x0: usize,
    x1: usize,
    y0: usize,
    y1: usize,
}

/// Consecutive opaque fills of one colour. Summing per-pixel coverage assumes the fragments are
/// disjoint: adjacent pieces sharing a pixel then reach full coverage, but overlapping pieces
/// double-cover it. Instead the batch is scan-converted together and the paths' horizontal spans
/// are unioned per sub-scanline, which is exact for both adjacent and overlapping fragments.
struct OpaqueBatch {
    color: Rgba,
    paths: Vec<BatchPath>,
    /// Sum of `paths[i].edges.len()`, bounded by [`MAX_OPAQUE_BATCH_EDGES`].
    edges: usize,
}

struct Canvas {
    w: usize,
    h: usize,
    buf: Vec<u8>,
    acc: Vec<f32>,
    /// Scan-conversion work left (see [`MAX_SCAN_WORK`]).
    work: u64,
    /// An opaque scan was refused for want of work: no further fill builds edges or scans, while
    /// the remaining work still blends the accepted carried rows.
    scan_refused: bool,
    /// Same-colour opaque fills waiting to be scan-converted together.
    opaque: Option<OpaqueBatch>,
    /// Coalesced row runs from capacity-flushed chunks of the current same-colour opaque run:
    /// start row -> (exclusive end row, spans shared by every row in the run).
    carry: BTreeMap<usize, (usize, RowSpans)>,
    /// Entries in [`Self::carry`]: one per run plus one per interval it holds.
    carry_entries: usize,
    /// Colour of the carried spans, or `None` when nothing is carried.
    carry_color: Option<Rgba>,
}

impl Canvas {
    /// Blends the union coverage of the pending same-colour opaque batch and any carried
    /// capacity-flush chunks, then clears both.
    fn flush_cover(&mut self) {
        if let Some(batch) = self.opaque.take() {
            self.scan_batch(batch, false);
        }
        if let Some(color) = self.carry_color.take() {
            for (y0, (y1, spans)) in std::mem::take(&mut self.carry) {
                for y in y0..y1 {
                    if self.work == 0 {
                        break;
                    }
                    self.blend_row(y, &spans, color);
                }
            }
        } else {
            self.carry.clear();
        }
        self.carry_entries = 0;
    }

    /// Unions a new constant-span row run into the carried map, splitting existing runs on the
    /// overlap and coalescing identical adjacent pieces so long uniform bands stay one entry.
    /// Returns false (leaving the map unchanged) when the result would exceed
    /// [`MAX_CARRY_ENTRIES`].
    fn insert_carry_run(&mut self, y0: usize, y1: usize, spans: RowSpans) -> bool {
        if y0 >= y1 || spans.iter().all(Vec::is_empty) {
            return true;
        }
        // Runs are disjoint and sorted, so only a run starting in `[y0, y1)` or the one run
        // containing `y0` can overlap.
        let mut keys: Vec<usize> = self.carry.range(y0..y1).map(|(start, _)| *start).collect();
        if let Some((&start, (end, _))) = self.carry.range(..y0).next_back()
            && *end > y0
        {
            keys.insert(0, start);
        }
        let mut overlaps: Vec<(usize, usize, RowSpans)> = Vec::with_capacity(keys.len());
        let mut removed_entries = 0;
        for key in keys {
            if let Some((end, old)) = self.carry.remove(&key) {
                removed_entries += carry_entries(&old);
                overlaps.push((key, end, old));
            }
        }
        let mut bounds = vec![y0, y1];
        for (a, b, _) in &overlaps {
            bounds.push((*a).max(y0).min(y1));
            bounds.push((*b).max(y0).min(y1));
        }
        bounds.sort_unstable();
        bounds.dedup();
        let kept_entries = self.carry_entries.saturating_sub(removed_entries);
        let mut staged_entries = 0usize;
        let mut pieces: Vec<(usize, usize, RowSpans)> = Vec::new();
        // `overlaps` are disjoint runs sorted by start: advance one cursor as the partitions
        // advance instead of rescanning every overlap for each partition (which is quadratic
        // when one uniform run spans many one-row runs).
        let mut cursor = 0usize;
        for pair in bounds.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if a >= b {
                continue;
            }
            let mut piece: RowSpans = std::array::from_fn(|_| Vec::new());
            for (d, s) in piece.iter_mut().zip(spans.iter()) {
                d.extend(s.iter().copied());
            }
            while cursor < overlaps.len() && overlaps[cursor].1 <= a {
                cursor += 1;
            }
            if let Some((ra, rb, rs)) = overlaps.get(cursor)
                && *ra <= a
                && *rb >= b
            {
                for (d, s) in piece.iter_mut().zip(rs.iter()) {
                    d.extend(s.iter().copied());
                }
            }
            for sub in &mut piece {
                merge_intervals(sub);
            }
            if piece.iter().all(Vec::is_empty) {
                continue;
            }
            if let Some(last) = pieces.last_mut()
                && last.1 == a
                && same_spans(&last.2, &piece)
            {
                last.1 = b;
                continue;
            }
            let entries = carry_entries(&piece);
            if kept_entries.saturating_add(staged_entries).saturating_add(entries) > MAX_CARRY_ENTRIES {
                for (ra, rb, rs) in overlaps {
                    self.carry.insert(ra, (rb, rs));
                }
                return false;
            }
            staged_entries += entries;
            pieces.push((a, b, piece));
        }
        for (ra, rb, rs) in &overlaps {
            if *ra < y0 {
                let end = (*rb).min(y0);
                if *ra < end {
                    pieces.push((*ra, end, rs.clone()));
                }
            }
            if *rb > y1 {
                let start = (*ra).max(y1);
                if start < *rb {
                    pieces.push((start, *rb, rs.clone()));
                }
            }
        }
        pieces.sort_by_key(|piece| piece.0);
        let mut coalesced: Vec<(usize, usize, RowSpans)> = Vec::with_capacity(pieces.len());
        for (a, b, piece) in pieces {
            if a >= b || piece.iter().all(Vec::is_empty) {
                continue;
            }
            if let Some(last) = coalesced.last_mut()
                && last.1 == a
                && same_spans(&last.2, &piece)
            {
                last.1 = b;
                continue;
            }
            coalesced.push((a, b, piece));
        }
        let added_entries: usize = coalesced.iter().map(|(_, _, piece)| carry_entries(piece)).sum();
        if kept_entries.saturating_add(added_entries) > MAX_CARRY_ENTRIES {
            for (ra, rb, rs) in overlaps {
                self.carry.insert(ra, (rb, rs));
            }
            return false;
        }
        for (a, b, piece) in coalesced {
            self.carry.insert(a, (b, piece));
        }
        self.carry_entries = kept_entries + added_entries;
        true
    }

    /// Blends one row's already-unioned spans with the row's accumulated coverage. The pixel walk
    /// from the row's leftmost to rightmost span is charged against the scan allowance.
    fn blend_row(&mut self, py: usize, spans: &RowSpans, color: Rgba) {
        if py >= self.h || self.work == 0 {
            return;
        }
        let mut row_x0 = usize::MAX;
        let mut row_x1 = 0usize;
        for sub in spans {
            for &(a, b) in sub {
                row_x0 = row_x0.min(a.floor() as usize);
                row_x1 = row_x1.max((b.ceil() as usize).min(self.w));
            }
        }
        if row_x0 >= row_x1 {
            return;
        }
        let bw = row_x1 - row_x0;
        if bw as u64 > self.work {
            self.work = 0;
            return;
        }
        self.work -= bw as u64;
        if self.acc.len() < bw + 1 {
            self.acc.resize(bw + 1, 0.0);
        }
        for v in self.acc.iter_mut().take(bw) {
            *v = 0.0;
        }
        for sub in spans {
            for &span in sub {
                add_span(&mut self.acc, row_x0, span);
            }
        }
        for px in row_x0..row_x1 {
            let cov = self.acc.get(px - row_x0).copied().unwrap_or(0.0);
            if cov > 0.0 {
                self.blend(px, py, color, cov);
            }
        }
    }

    /// Removes the carried rows overlapping `[min_row, max_row)` and returns those slices, leaving
    /// the rows outside the batch in place.
    fn take_carry_overlaps(&mut self, min_row: usize, max_row: usize) -> Vec<(usize, usize, RowSpans)> {
        let mut keys: Vec<usize> = self.carry.range(min_row..max_row).map(|(start, _)| *start).collect();
        if let Some((&start, (end, _))) = self.carry.range(..min_row).next_back()
            && *end > min_row
        {
            keys.insert(0, start);
        }
        let mut overlap = Vec::with_capacity(keys.len());
        for key in keys {
            if let Some((end, carried)) = self.carry.remove(&key) {
                let cost = carry_entries(&carried);
                self.carry_entries = self.carry_entries.saturating_sub(cost);
                if key < min_row {
                    self.carry_entries += cost;
                    self.carry.insert(key, (min_row, carried.clone()));
                }
                if end > max_row {
                    self.carry_entries += cost;
                    self.carry.insert(max_row, (end, carried.clone()));
                }
                let a = key.max(min_row);
                let b = end.min(max_row);
                if a < b {
                    overlap.push((a, b, carried));
                }
            }
        }
        overlap
    }

    /// Adds one deferred row's spans to the carried run list, coalescing identical adjacent rows.
    /// Returns false when the carry allowance is spent (leaving the scan stopped).
    fn defer_row(
        &mut self,
        py: usize,
        spans: &mut RowSpans,
        deferred_runs: &mut Vec<(usize, usize, RowSpans)>,
        deferred_entries: &mut usize,
    ) -> bool {
        if spans.iter().all(Vec::is_empty) {
            return true;
        }
        if let Some(last) = deferred_runs.last_mut()
            && last.1 == py
            && same_spans(&last.2, spans)
        {
            last.1 = py + 1;
            return true;
        }
        let cost = carry_entries(spans);
        if deferred_entries.saturating_add(cost) > MAX_DEFERRED_ENTRIES {
            self.work = 0;
            return false;
        }
        *deferred_entries += cost;
        // Copy the unioned intervals into compact rows and keep the scanned buffers as scratch:
        // a row can collect thousands of intervals before unioning them down to one, and moving
        // those large allocations into `deferred_runs` would retain capacity far beyond the
        // entry count the staging bound charges.
        let compact: RowSpans = std::array::from_fn(|i| spans[i].to_vec());
        deferred_runs.push((py, py + 1, compact));
        true
    }

    /// Blends one scanned row with the carried rows overlapping it, if any.
    fn blend_carried_row(&mut self, py: usize, spans: &mut RowSpans, overlap: &[(usize, usize, RowSpans)], overlap_index: &mut usize, color: Rgba) {
        while *overlap_index < overlap.len() && overlap[*overlap_index].1 <= py {
            *overlap_index += 1;
        }
        let carried = overlap.get(*overlap_index).filter(|(a, b, _)| *a <= py && py < *b).map(|(_, _, s)| s);
        if spans.iter().all(Vec::is_empty) && carried.is_none() {
            return;
        }
        let mut merged = carried.cloned().unwrap_or_else(|| std::array::from_fn(|_| Vec::new()));
        for (dst, src) in merged.iter_mut().zip(spans.iter_mut()) {
            dst.append(src);
            merge_intervals(dst);
        }
        self.blend_row(py, &merged, color);
    }

    /// Stores the deferred rows or keeps the batch's unreached carried rows, then records the
    /// carry colour for a deferred batch.
    fn finish_carry(
        &mut self,
        defer: bool,
        deferred_runs: Vec<(usize, usize, RowSpans)>,
        overlap: Vec<(usize, usize, RowSpans)>,
        processed_end: usize,
        color: Rgba,
    ) {
        if defer {
            for (y0, y1, carried) in deferred_runs {
                if !self.insert_carry_run(y0, y1, carried) {
                    self.work = 0;
                    break;
                }
            }
            self.carry_color = (!self.carry.is_empty()).then_some(color);
        } else {
            // The batch took the carried overlaps out of the map before scanning; rows past
            // `processed_end` were not blended because the scan stopped early. Blend them
            // directly here instead of re-inserting them: the split tails can fill the carry
            // map, and dropping the unpainted overlap (or later overlaps on `break`) would lose
            // accepted coverage. Progress is still charged by `blend_row`.
            for (a, b, carried) in overlap {
                if b <= processed_end {
                    continue;
                }
                for y in a.max(processed_end)..b {
                    self.blend_row(y, &carried, color);
                }
            }
        }
    }

    /// Scan-converts an opaque same-colour batch. Per row and vertical sub-sample, each path's
    /// spans are unioned across the batch before the pixel coverage is summed and blended once.
    /// `defer` stores the unioned row spans in [`Self::carry`] instead of blending, so a run
    /// split by the geometry allowance still blends one union coverage per pixel.
    fn scan_batch(&mut self, mut batch: OpaqueBatch, defer: bool) {
        if self.scan_refused {
            return;
        }
        let mut paths = std::mem::take(&mut batch.paths);
        if paths.is_empty() {
            return;
        }
        paths.sort_by(|a, b| a.edges[0][0].total_cmp(&b.edges[0][0]));
        let min_row = paths.iter().map(|p| p.y0).min().unwrap_or(0);
        let max_row = paths.iter().map(|p| p.y1).max().unwrap_or(0);
        let mut pending = 0usize;
        let mut active_paths: Vec<usize> = Vec::new();
        let mut spans: RowSpans = std::array::from_fn(|_| Vec::new());
        let mut xs: Vec<f32> = Vec::new();
        let mut deferred_runs: Vec<(usize, usize, RowSpans)> = Vec::new();
        let mut deferred_entries = 0usize;
        let overlap = if defer { Vec::new() } else { self.take_carry_overlaps(min_row, max_row) };
        let mut overlap_index = 0usize;
        let mut processed_end = min_row;
        let mut refused_scan = false;
        for py in min_row..max_row {
            for sub in &mut spans {
                sub.clear();
            }
            while pending < paths.len() && paths[pending].edges[0][0] < py as f32 + 1.0 {
                active_paths.push(pending);
                pending += 1;
            }
            let mut keep = 0usize;
            let mut exhausted = false;
            for k in 0..active_paths.len() {
                let pi = active_paths[k];
                {
                    let path = &mut paths[pi];
                    while path.next < path.edges.len() && path.edges[path.next][0] < py as f32 + 1.0 {
                        path.active.push(path.edges[path.next]);
                        path.next += 1;
                    }
                    path.active.retain(|e| e[1] > py as f32);
                }
                let path = &paths[pi];
                let done = path.active.is_empty() && path.next >= path.edges.len();
                if !done {
                    active_paths[keep] = pi;
                    keep += 1;
                }
                if path.active.is_empty() {
                    continue;
                }
                let cost = (path.active.len() * SUB) as u64 + (path.x1 - path.x0) as u64;
                if cost > self.work {
                    // Keep the remaining work for the accepted carried rows `finish_carry` and
                    // `flush_cover` blend below: zeroing it here drops coverage the carry map no
                    // longer owns.
                    refused_scan = true;
                    exhausted = true;
                    break;
                }
                self.work -= cost;
                for (s, sub) in spans.iter_mut().enumerate() {
                    let sy = py as f32 + (s as f32 + 0.5) / SUB as f32;
                    xs.clear();
                    for e in &path.active {
                        if sy >= e[0] && sy < e[1] {
                            xs.push(e[2] + (sy - e[3]) * (e[4] - e[2]) / (e[5] - e[3]));
                        }
                    }
                    xs.sort_by(f32::total_cmp);
                    for pair in xs.as_chunks::<2>().0 {
                        let a = pair[0].max(path.x0 as f32);
                        let b = pair[1].min(path.x1 as f32);
                        if b <= a {
                            continue;
                        }
                        sub.push((a, b));
                    }
                }
            }
            active_paths.truncate(keep);
            if exhausted {
                break;
            }
            if active_paths.is_empty() {
                // A row no active path crosses still walked it: charge the row visit so a
                // batch spanning a tall canvas cannot iterate empty rows for free.
                if self.work == 0 {
                    break;
                }
                self.work -= 1;
            }
            for sub in &mut spans {
                merge_intervals(sub);
            }
            processed_end = py + 1;
            if defer {
                if !self.defer_row(py, &mut spans, &mut deferred_runs, &mut deferred_entries) {
                    break;
                }
            } else {
                self.blend_carried_row(py, &mut spans, &overlap, &mut overlap_index, batch.color);
            }
        }
        self.finish_carry(defer, deferred_runs, overlap, processed_end, batch.color);
        if refused_scan {
            // Later fills skip building edge lists and new scans stop; the remaining work stays
            // available for the carried rows `flush_cover` drains.
            self.scan_refused = true;
        }
    }

    fn blend(&mut self, x: usize, y: usize, c: Rgba, cov: f32) {
        let a = (cov.clamp(0.0, 1.0) * c[3] as f32 / 255.0).clamp(0.0, 1.0);
        if a <= 0.0 {
            return;
        }
        let i = (y * self.w + x) * 4;
        if let Some(px) = self.buf.get_mut(i..i + 4) {
            let da = px[3] as f32 / 255.0;
            let oa = a + da * (1.0 - a);
            if oa <= 0.0 {
                return;
            }
            for k in 0..3 {
                let s = c[k] as f32;
                let d = px[k] as f32;
                px[k] = ((s * a + d * da * (1.0 - a)) / oa).round().clamp(0.0, 255.0) as u8;
            }
            px[3] = (oa * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }

    /// Fills a multi-contour path with the even-odd rule.
    fn fill(&mut self, path: &Path, color: Rgba) {
        // Out of work, or more geometry than the allowance could ever scan: no edge list is built.
        if self.work == 0 || self.scan_refused || path.iter().map(Vec::len).fold(0usize, usize::saturating_add) > MAX_FILL_POINTS {
            return;
        }
        // Each edge as [top y, bottom y, x0, y0, x1, y1].
        let mut edges: Vec<[f32; 6]> = Vec::new();
        let (mut minx, mut miny, mut maxx, mut maxy) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
        for c in path {
            if c.len() < 3 || !c.iter().all(|p| p[0].is_finite() && p[1].is_finite()) {
                continue;
            }
            for (k, p) in c.iter().enumerate() {
                let q = c.get((k + 1) % c.len()).copied().unwrap_or(*p);
                minx = minx.min(p[0]);
                maxx = maxx.max(p[0]);
                miny = miny.min(p[1]);
                maxy = maxy.max(p[1]);
                if p[1] != q[1] {
                    edges.push([p[1].min(q[1]), p[1].max(q[1]), p[0], p[1], q[0], q[1]]);
                }
            }
        }
        if edges.is_empty() {
            return;
        }
        let x0 = minx.floor().max(0.0) as usize;
        let x1 = (maxx.ceil().max(0.0) as usize).min(self.w);
        let y0 = miny.floor().max(0.0) as usize;
        let y1 = (maxy.ceil().max(0.0) as usize).min(self.h);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        edges.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let prepared = BatchPath { edges, next: 0, active: Vec::new(), x0, x1, y0, y1 };
        let edge_count = prepared.edges.len();
        if color[3] == 255 {
            let color_changed = self.opaque.as_ref().is_some_and(|batch| batch.color != color)
                || (self.opaque.is_none() && self.carry_color.is_some_and(|carried| carried != color));
            if color_changed {
                self.flush_cover();
            }
            if edge_count > MAX_OPAQUE_BATCH_EDGES {
                // A single path over the aggregate allowance is scanned without being queued:
                // the batch never retains more than the allowance. A pending same-colour batch
                // is carried, not blended on its own, so both chunks union before one blend.
                if let Some(batch) = self.opaque.take() {
                    self.scan_batch(batch, true);
                }
                if !self.scan_refused {
                    self.scan_batch(OpaqueBatch { color, paths: vec![prepared], edges: 0 }, true);
                }
            } else {
                if self.opaque.as_ref().is_some_and(|batch| batch.color == color && batch.edges.saturating_add(edge_count) > MAX_OPAQUE_BATCH_EDGES)
                    && let Some(batch) = self.opaque.take()
                {
                    self.scan_batch(batch, true);
                    if self.scan_refused {
                        return;
                    }
                }
                let batch = self.opaque.get_or_insert_with(|| OpaqueBatch { color, paths: Vec::new(), edges: 0 });
                batch.edges += edge_count;
                batch.paths.push(prepared);
            }
        } else {
            self.flush_cover();
            self.scan_batch(OpaqueBatch { color, paths: vec![prepared], edges: 0 }, false);
        }
    }
}

/// Whether two row-span sets cover exactly the same intervals.
fn same_spans(a: &RowSpans, b: &RowSpans) -> bool {
    a.iter().zip(b).all(|(left, right)| left == right)
}

/// Entries one carried row run occupies: the run itself plus each interval it holds.
fn carry_entries(spans: &RowSpans) -> usize {
    1 + spans.iter().map(Vec::len).sum::<usize>()
}

/// Sorts and coalesces overlapping horizontal intervals.
fn merge_intervals(spans: &mut Vec<(f32, f32)>) {
    if spans.len() <= 1 {
        return;
    }
    spans.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut write = 0usize;
    for read in 1..spans.len() {
        if spans[read].0 <= spans[write].1 {
            spans[write].1 = spans[write].1.max(spans[read].1);
        } else {
            write += 1;
            spans[write] = spans[read];
        }
    }
    spans.truncate(write + 1);
    // Release the capacity kept from the pre-merge extensions: the staging/carry budgets count
    // the reduced lengths, not retained slack.
    spans.shrink_to_fit();
}

/// Adds one horizontal span's coverage to the row accumulator.
fn add_span(acc: &mut [f32], row_x0: usize, (a, b): (f32, f32)) {
    let ia = a.floor() as usize;
    let ib = (b.ceil() as usize).max(ia + 1);
    for px in ia..ib {
        let l = a.max(px as f32);
        let r = b.min(px as f32 + 1.0);
        if r > l
            && let Some(v) = acc.get_mut(px - row_x0)
        {
            *v += (r - l) / SUB as f32;
        }
    }
}

fn arc(cx: f32, cy: f32, r: f32, a0: f32, a1: f32) -> Vec<[f32; 2]> {
    let sweep = a1 - a0;
    let n = ((r.abs() * sweep.abs() / 2.0).ceil() as usize).clamp(4, 512);
    (0..=n)
        .map(|k| {
            let a = a0 + sweep * k as f32 / n as f32;
            [cx + r * a.sin(), cy - r * a.cos()]
        })
        .collect()
}

fn circle(cx: f32, cy: f32, r: f32) -> Vec<[f32; 2]> {
    let mut c = arc(cx, cy, r, 0.0, std::f32::consts::TAU);
    c.pop();
    c
}

fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Vec<[f32; 2]> {
    // A negative or NaN extent gives an upper bound of 0 (clamp panics if max < min or NaN).
    let r = r.clamp(0.0, (w.min(h) / 2.0).max(0.0));
    if r < 0.5 {
        return vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
    }
    use std::f32::consts::{FRAC_PI_2, PI};
    let mut v = Vec::new();
    v.extend(arc(x + w - r, y + r, r, 0.0, FRAC_PI_2));
    v.extend(arc(x + w - r, y + h - r, r, FRAC_PI_2, PI));
    v.extend(arc(x + r, y + h - r, r, PI, PI + FRAC_PI_2));
    v.extend(arc(x + r, y + r, r, PI + FRAC_PI_2, 2.0 * PI));
    v
}

/// Thick polyline → one quad per segment (each a separate path so overlaps don't cancel).
fn stroke_paths(pts: &[[f32; 2]], width: f32, dash: bool, closed: bool) -> Vec<Path> {
    if pts.len() > MAX_STROKE_POINTS {
        return Vec::new();
    }
    let width = width.clamp(1.0, 50.0);
    let mut segs: Vec<([f32; 2], [f32; 2])> = pts.windows(2).map(|w| (w[0], w[1])).collect();
    if closed && let (Some(a), Some(b)) = (pts.last(), pts.first()) {
        segs.push((*a, *b));
    }
    if dash {
        // The per-segment dash cap bounds each input line, but a caller-supplied vector of many
        // long dashed lines multiplies: together they would eagerly allocate megabytes of
        // geometry even when nothing of it reaches the canvas, so the total is capped too and
        // the line is drawn solid once the budget is gone.
        let (on, off) = (width * 4.0, width * 3.0);
        let mut out = Vec::new();
        let mut budget = 65_536usize;
        for (a, b) in segs {
            if budget == 0 {
                return vec![vec![pts.to_vec()]];
            }
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len = (dx * dx + dy * dy).sqrt();
            if !(len.is_finite() && len > 0.0) {
                continue;
            }
            let mut t = 0.0;
            while t < len && budget > 0 {
                let e = (t + on).min(len);
                out.push(([a[0] + dx * t / len, a[1] + dy * t / len], [a[0] + dx * e / len, a[1] + dy * e / len]));
                t += on + off;
                budget -= 1;
            }
        }
        segs = out;
    }
    let hw = width / 2.0;
    segs.into_iter()
        .filter_map(|(a, b)| {
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len = (dx * dx + dy * dy).sqrt();
            if !(len.is_finite() && len > 1e-6) {
                return None;
            }
            let (nx, ny) = (-dy / len * hw, dx / len * hw);
            Some(vec![vec![[a[0] + nx, a[1] + ny], [b[0] + nx, b[1] + ny], [b[0] - nx, b[1] - ny], [a[0] - nx, a[1] - ny]]])
        })
        .collect()
}

/// Decodes a picture fill for the rasteriser, honouring its MIME type and bounding the decoder
/// (an untrusted blob must not ask for a gigapixel allocation). `None`, with a logged reason, for
/// formats this build does not decode, such as EMF/WMF.
///
/// Probes a picture's dimensions without decoding its pixels.
fn probe_picture(data: &[u8], mime: &str) -> Option<(u32, u32, image::ImageFormat)> {
    let Some(format) = image::ImageFormat::from_mime_type(mime) else {
        log::warn!("chart picture {mime} cannot be rasterised; leaving it out");
        return None;
    };
    if !format.reading_enabled() {
        log::warn!("chart picture {mime} is not supported by this build; leaving it out");
        return None;
    }
    let mut probe = image::ImageReader::with_format(std::io::Cursor::new(data), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(crate::MAX_PICTURE_SIDE);
    limits.max_image_height = Some(crate::MAX_PICTURE_SIDE);
    limits.max_alloc = Some(crate::MAX_PICTURE_DECODE_BYTES);
    probe.limits(limits);
    let Ok((w, h)) = probe.into_dimensions() else {
        log::warn!("chart picture {mime} has unreadable dimensions; leaving it out");
        return None;
    };
    if (w as u64).saturating_mul(h as u64) > crate::MAX_PICTURE_PIXELS {
        log::warn!("chart picture {mime} is larger than the pixel allowance; leaving it out");
        return None;
    }
    Some((w, h, format))
}

fn decode_probed(data: &[u8], mime: &str, format: image::ImageFormat) -> Option<image::RgbaImage> {
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(data), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(crate::MAX_PICTURE_SIDE);
    limits.max_image_height = Some(crate::MAX_PICTURE_SIDE);
    limits.max_alloc = Some(crate::MAX_PICTURE_DECODE_BYTES);
    reader.limits(limits);
    match reader.decode() {
        Ok(image) => Some(image.to_rgba8()),
        Err(err) => {
            log::warn!("chart picture {mime} could not be decoded for the rasteriser ({err}); leaving it out");
            None
        }
    }
}

/// The even-odd crossings of `clip` with the horizontal line through `scan_y`, sorted and
/// clamped to the canvas columns `x0..x1`. Pairs of consecutive crossings bound the inside spans.
fn clip_spans(clip: &[[f32; 2]], scan_y: f32, x0: usize, x1: usize) -> Vec<f32> {
    let (lo, hi) = (x0 as f32, x1 as f32);
    let mut xs = Vec::new();
    for (k, p) in clip.iter().enumerate() {
        let q = clip.get((k + 1) % clip.len()).copied().unwrap_or(*p);
        if (p[1] > scan_y) != (q[1] > scan_y) {
            let x = p[0] + (scan_y - p[1]) * (q[0] - p[0]) / (q[1] - p[1]);
            if x.is_finite() {
                xs.push(x.clamp(lo, hi));
            }
        }
    }
    xs.sort_by(f32::total_cmp);
    xs
}

/// Composites `image` into the canvas box, sampling it with nearest-neighbour scaling and the
/// normalized `source` crop. `clip` masks the image with an even-odd polygon fill. Consumes one
/// unit of the scan work per drawn pixel, plus one per clip edge and row.
#[allow(clippy::too_many_arguments)]
fn draw_picture(
    cv: &mut Canvas,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    image: &image::RgbaImage,
    alpha: f32,
    source: Option<[f32; 4]>,
    clip: Option<&[[f32; 2]]>,
) {
    if ![x, y, w, h, alpha].iter().all(|v| v.is_finite()) || w <= 0.0 || h <= 0.0 || alpha <= 0.0 {
        return;
    }
    let clip = clip.filter(|c| c.len() >= 3 && c.iter().all(|p| p[0].is_finite() && p[1].is_finite()));
    if cv.work == 0 || cv.scan_refused {
        return;
    }
    let (sw, sh) = (image.width() as usize, image.height() as usize);
    if sw == 0 || sh == 0 {
        return;
    }
    let crop = source.unwrap_or([0.0, 0.0, 1.0, 1.0]);
    let crop = [crop[0].clamp(0.0, 1.0), crop[1].clamp(0.0, 1.0), crop[2].clamp(0.0, 1.0), crop[3].clamp(0.0, 1.0)];
    // A mirrored tile reverses its endpoints (`right < left`), which the sampling below follows
    // back the other way; only a crop with no extent has no pixels.
    if crop[2] == crop[0] || crop[3] == crop[1] {
        return;
    }
    // Pixel centres, not tile edges, decide ownership: an outward-rounded edge would assign the
    // same pixel to two adjacent tiles and blend it twice. Integer-aligned boxes keep their old
    // bounds.
    let x0 = ((x - 0.5).ceil().max(0.0) as usize).min(cv.w);
    let x1 = ((x + w - 0.5).ceil().max(0.0) as usize).min(cv.w);
    let y0 = ((y - 0.5).ceil().max(0.0) as usize).min(cv.h);
    let y1 = ((y + h - 0.5).ceil().max(0.0) as usize).min(cv.h);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let raw = image.as_raw();
    let alpha = alpha.clamp(0.0, 1.0);
    for py in y0..y1 {
        if cv.work == 0 {
            return;
        }
        let spans = if let Some(poly) = clip {
            // One edge test per clip point for this row, charged before any pixel is sampled.
            let cost = poly.len() as u64;
            if cost > cv.work {
                cv.work = 0;
                return;
            }
            cv.work -= cost;
            Some(clip_spans(poly, py as f32 + 0.5, x0, x1))
        } else {
            None
        };
        let v = crop[1] + (crop[3] - crop[1]) * ((py as f32 + 0.5 - y) / h).clamp(0.0, 0.999_999);
        let sy = ((v * sh as f32) as usize).min(sh - 1);
        let mut span = 0;
        for px in x0..x1 {
            if cv.work == 0 {
                return;
            }
            cv.work -= 1;
            let inside = match &spans {
                None => true,
                Some(spans) => {
                    let xc = px as f32 + 0.5;
                    while span + 1 < spans.len() && spans[span + 1] <= xc {
                        span += 2;
                    }
                    span + 1 < spans.len() && spans[span] <= xc
                }
            };
            if !inside {
                continue;
            }
            let u = crop[0] + (crop[2] - crop[0]) * ((px as f32 + 0.5 - x) / w).clamp(0.0, 0.999_999);
            let sx = ((u * sw as f32) as usize).min(sw - 1);
            let Some(p) = raw.get((sy * sw + sx) * 4..(sy * sw + sx) * 4 + 4) else { continue };
            let a = (f32::from(p[3]) * alpha).round().clamp(0.0, 255.0) as u8;
            cv.blend(px, py, [p[0], p[1], p[2], a], 1.0);
        }
    }
}

/// Rasterises primitives to straight RGBA8 (`w*h*4` bytes) over `background`. Empty for a zero
/// or oversized image. Text primitives are skipped.
pub fn rasterize(prims: &[Prim], w: u32, h: u32, background: Rgba) -> Vec<u8> {
    rasterize_with_budget(prims, w, h, background, MAX_DECODED_IMAGE_BYTES)
}

/// `rasterize` with an explicit decoded-image allowance, so tests can drive the limit.
fn rasterize_with_budget(prims: &[Prim], w: u32, h: u32, background: Rgba, image_budget: u64) -> Vec<u8> {
    let px = (w as u64).saturating_mul(h as u64);
    if w == 0 || h == 0 || px > MAX_PIXELS {
        return vec![];
    }
    let (w, h) = (w as usize, h as usize);
    let mut buf = Vec::with_capacity(w * h * 4);
    for _ in 0..w * h {
        buf.extend_from_slice(&background);
    }
    let mut cv = Canvas {
        w,
        h,
        buf,
        acc: Vec::new(),
        work: MAX_SCAN_WORK,
        scan_refused: false,
        opaque: None,
        carry: BTreeMap::new(),
        carry_entries: 0,
        carry_color: None,
    };
    // Tiles of one picture share their encoded bytes; decode each payload once per call.
    let mut retained: u64 = 0;
    let mut pictures: std::collections::HashMap<(usize, String), Option<image::RgbaImage>> = std::collections::HashMap::new();
    for p in prims {
        match p {
            Prim::Rect { x, y, w, h, fill, stroke, radius } => {
                if let Some(f) = fill {
                    cv.fill(&vec![rounded_rect(*x, *y, *w, *h, *radius)], *f);
                }
                if let Some((c, sw)) = stroke {
                    let sw = sw.clamp(0.5, 50.0);
                    let outer = rounded_rect(x - sw / 2.0, y - sw / 2.0, w + sw, h + sw, radius + sw / 2.0);
                    let inner = rounded_rect(x + sw / 2.0, y + sw / 2.0, (w - sw).max(0.0), (h - sw).max(0.0), (radius - sw / 2.0).max(0.0));
                    cv.fill(&vec![outer, inner], *c);
                }
            }
            Prim::Line { pts, color, width, dash } => {
                for path in stroke_paths(pts, *width, *dash, false) {
                    cv.fill(&path, *color);
                }
            }
            Prim::Polygon { pts, fill, stroke } => {
                cv.fill(&vec![pts.clone()], *fill);
                if let Some((c, sw)) = stroke {
                    for path in stroke_paths(pts, *sw, false, true) {
                        cv.fill(&path, *c);
                    }
                }
            }
            Prim::Wedge { cx, cy, r_outer, r_inner, a0, a1, fill, stroke } => {
                let mut c = arc(*cx, *cy, *r_outer, *a0, *a1);
                if *r_inner > 0.0 {
                    let mut inner = arc(*cx, *cy, *r_inner, *a0, *a1);
                    inner.reverse();
                    c.extend(inner);
                } else {
                    c.push([*cx, *cy]);
                }
                cv.fill(&vec![c.clone()], *fill);
                if let Some((sc, sw)) = stroke {
                    for path in stroke_paths(&c, *sw, false, true) {
                        cv.fill(&path, *sc);
                    }
                }
            }
            Prim::Circle { cx, cy, r, fill, stroke } => {
                if let Some(f) = fill {
                    cv.fill(&vec![circle(*cx, *cy, *r)], *f);
                }
                if let Some((c, sw)) = stroke {
                    let sw = sw.clamp(0.5, 50.0);
                    cv.fill(&vec![circle(*cx, *cy, r + sw / 2.0), circle(*cx, *cy, (r - sw / 2.0).max(0.0))], *c);
                }
            }
            Prim::Image { x, y, w, h, data, mime, alpha, source, clip } => {
                // A spent scan budget or a refused scan means this picture cannot paint: do not
                // decode it or fill the decode cache with bytes that will never be sampled.
                if cv.work == 0 || cv.scan_refused {
                    continue;
                }
                cv.flush_cover();
                if cv.work == 0 || cv.scan_refused {
                    continue;
                }
                let key = (std::sync::Arc::as_ptr(data) as usize, mime.clone());
                let decoded = pictures.entry(key).or_insert_with(|| {
                    // A payload already accepted stays cached; a new one needs its decoded RGBA to
                    // fit the remaining allowance, probed from the header before allocating it.
                    let (w, h, format) = probe_picture(data, mime)?;
                    let bytes = u64::from(w).saturating_mul(u64::from(h)).saturating_mul(4);
                    if retained.saturating_add(bytes) > image_budget {
                        return None;
                    }
                    let image = decode_probed(data, mime, format)?;
                    retained = retained.saturating_add(bytes);
                    Some(image)
                });
                if let Some(image) = decoded.as_ref() {
                    draw_picture(&mut cv, *x, *y, *w, *h, image, *alpha, *source, clip.as_deref());
                }
            }
            Prim::Text { .. } => {}
        }
    }
    cv.flush_cover();
    cv.buf
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A refused scan blocks later picture painting even though its leftover work is kept for
    /// carried coverage.
    #[test]
    fn a_refused_scan_does_not_paint_a_later_picture() {
        let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
        let mut cv = Canvas {
            w: 2,
            h: 2,
            buf: vec![0; 16],
            acc: Vec::new(),
            work: 10,
            scan_refused: true,
            opaque: None,
            carry: BTreeMap::new(),
            carry_entries: 0,
            carry_color: None,
        };
        draw_picture(&mut cv, 0.0, 0.0, 2.0, 2.0, &image, 1.0, None, None);
        assert!(cv.buf.iter().all(|&b| b == 0), "the refused scan keeps the picture unpainted");
    }

    /// Distinct decoded payloads share one allowance: once it is spent further payloads are not
    /// retained, while tiles that share one payload keep drawing.
    #[test]
    fn decoded_images_share_one_aggregate_allowance() {
        let png = |shade: u8| {
            let image = image::RgbaImage::from_pixel(8, 8, image::Rgba([shade, 0, 0, 255]));
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(image).write_to(&mut bytes, image::ImageFormat::Png).ok();
            std::sync::Arc::new(bytes.into_inner())
        };
        let prim = |data: &std::sync::Arc<Vec<u8>>, x: f32| Prim::Image {
            x,
            y: 0.0,
            w: 8.0,
            h: 8.0,
            data: data.clone(),
            mime: "image/png".into(),
            alpha: 1.0,
            source: None,
            clip: None,
        };
        let first = png(255);
        let second = png(128);
        let prims = vec![prim(&first, 0.0), prim(&first, 8.0), prim(&second, 16.0)];
        // One 8x8 RGBA payload (256 bytes) fits: both tiles of the first picture draw, the second
        // picture is dropped instead of being decoded and retained.
        let pixels = rasterize_with_budget(&prims, 24, 8, [0, 0, 0, 255], 300);
        let at = |x: usize| x * 4;
        assert_eq!(&pixels[at(2)..at(2) + 4], &[255, 0, 0, 255][..], "the first tile draws");
        assert_eq!(&pixels[at(10)..at(10) + 4], &[255, 0, 0, 255][..], "the shared payload draws again");
        assert_eq!(&pixels[at(18)..at(18) + 4], &[0, 0, 0, 255][..], "the second payload is dropped");
    }

    /// Security: each row tests only the edges crossing it. A polygon of 100,000 tiny edges over
    /// 4,000 rows tested every edge at every sub-sample of every row (1.6 billion tests).
    #[test]
    fn many_short_edges_scan_only_their_rows() {
        let mut pts: Vec<[f32; 2]> = (0..100_000).map(|i| [if i % 2 == 0 { 0.0 } else { 0.5 }, i as f32 * 0.04]).collect();
        pts.push([2.0, 4_000.0]);
        pts.push([2.0, 0.0]);
        let img = rasterize(&[Prim::Polygon { pts, fill: [255, 0, 0, 255], stroke: None }], 2, 4_000, [0, 0, 0, 0]);
        // The right-hand pixel of every row is inside the polygon.
        assert_eq!(img.get(4..8), Some(&[255, 0, 0, 255][..]));
        assert_eq!(img.get(4 * (2 * 3_999 + 1)..4 * (2 * 3_999 + 2)), Some(&[255, 0, 0, 255][..]));
    }

    /// Security: scan conversion stops once the call's work allowance is spent.
    #[test]
    fn fills_stop_when_the_work_allowance_is_spent() {
        let square = vec![vec![[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]]];
        let mut cv = Canvas {
            w: 4,
            h: 4,
            buf: vec![0; 64],
            acc: Vec::new(),
            // One 4x4 fill spends 2 edges * SUB + 4 columns per row scanning, plus the 4-column
            // merged-row blend walk, across its 4 rows.
            work: (2 * SUB as u64 + 4 + 4) * 4,
            scan_refused: false,
            opaque: None,
            carry: BTreeMap::new(),
            carry_entries: 0,
            carry_color: None,
        };
        cv.fill(&square, [255; 4]);
        cv.flush_cover();
        assert!(cv.buf.iter().all(|&b| b == 255));
        cv.buf = vec![0; 64];
        cv.fill(&square, [255; 4]);
        cv.flush_cover();
        assert!(cv.buf.iter().all(|&b| b == 0));
    }

    /// Two pieces of one opaque fill sharing an edge each cover half of the boundary pixel. They
    /// must paint it solidly: blending the partial coverages one after another kept 25% of the
    /// background at a 50/50 split.
    #[test]
    fn adjacent_opaque_polygons_share_a_solid_edge() {
        let left = Prim::Polygon { pts: vec![[0.0, 0.0], [2.5, 0.0], [2.5, 4.0], [0.0, 4.0]], fill: [255, 0, 0, 255], stroke: None };
        let right = Prim::Polygon { pts: vec![[2.5, 0.0], [4.0, 0.0], [4.0, 4.0], [2.5, 4.0]], fill: [255, 0, 0, 255], stroke: None };
        let img = rasterize(&[left, right], 4, 4, [0, 0, 0, 0]);
        let at = (2 + 4 * 2) * 4;
        assert_eq!(&img[at..at + 4], &[255, 0, 0, 255], "the shared-edge pixel is fully covered");
    }

    /// Security: a same-colour opaque run bounds the prepared geometry it queues. Previously one
    /// batch retained every path's complete edge vector until the colour changed, so many copies
    /// of a near-cap polygon held hundreds of megabytes before any scanning started.
    #[test]
    fn opaque_batch_retains_at_most_the_edge_allowance() {
        let n = MAX_OPAQUE_BATCH_EDGES / 2 + 10;
        let pts: Vec<[f32; 2]> = (0..=n).map(|i| [if i % 2 == 0 { 0.0 } else { 1.0 }, i as f32 * 0.01]).collect();
        let path = vec![pts];
        let mut cv = Canvas {
            w: 4,
            h: 4,
            buf: vec![0; 64],
            acc: Vec::new(),
            work: u64::MAX,
            scan_refused: false,
            opaque: None,
            carry: BTreeMap::new(),
            carry_entries: 0,
            carry_color: None,
        };
        cv.fill(&path, [255, 0, 0, 255]);
        cv.fill(&path, [255, 0, 0, 255]);
        let queued = cv.opaque.as_ref().expect("second path is queued");
        assert!(queued.edges <= MAX_OPAQUE_BATCH_EDGES, "queued edges {} exceed allowance", queued.edges);
        assert_eq!(queued.edges, queued.paths.iter().map(|p| p.edges.len()).sum::<usize>());
        cv.flush_cover();
        assert!(cv.buf[3] > 0, "the carried and queued paths unioned and painted their pixels");
    }

    /// A capacity flush and the oversized-path branch must carry union coverage: two identical
    /// half-covered shapes stay at 50% alpha instead of two source-over blends (~75%).
    #[test]
    fn capacity_flushes_preserve_the_opaque_union_coverage() {
        let rect = |x0: f32, x1: f32, n: usize| -> Prim {
            let mut pts = Vec::with_capacity(2 * n + 2);
            pts.push([x1, 0.0]);
            for k in 1..=n {
                pts.push([x1, 4.0 * k as f32 / n as f32]);
            }
            pts.push([x0, 4.0]);
            for k in 1..=n {
                pts.push([x0, 4.0 - 4.0 * k as f32 / n as f32]);
            }
            Prim::Polygon { pts, fill: [255, 0, 0, 255], stroke: None }
        };
        let n = MAX_OPAQUE_BATCH_EDGES / 2 + 1;
        let left = || Prim::Polygon { pts: vec![[0.0, 0.0], [2.5, 0.0], [2.5, 4.0], [0.0, 4.0]], fill: [255, 0, 0, 255], stroke: None };
        let edge = (2 + 4 * 2) * 4;
        let identical = rasterize(&[left(), rect(0.0, 2.5, n)], 4, 4, [0, 0, 0, 0]);
        assert_eq!(&identical[edge..edge + 4], &[255, 0, 0, 128], "identical halves union to half coverage");
        let adjacent = rasterize(&[left(), rect(2.5, 4.0, n)], 4, 4, [0, 0, 0, 0]);
        assert_eq!(&adjacent[edge..edge + 4], &[255, 0, 0, 255], "adjacent halves fill the shared boundary pixel");
    }

    #[test]
    fn deferred_carry_coalesces_uniform_rows() {
        let n = MAX_OPAQUE_BATCH_EDGES / 2 + 1;
        let h = 1_000usize;
        let mut pts = Vec::with_capacity(2 * n + 2);
        pts.push([1.0, 0.0]);
        for k in 1..=n {
            pts.push([1.0, h as f32 * k as f32 / n as f32]);
        }
        pts.push([0.0, h as f32]);
        for k in 1..=n {
            pts.push([0.0, h as f32 - h as f32 * k as f32 / n as f32]);
        }
        let mut cv = Canvas {
            w: 2,
            h,
            buf: vec![0; 2 * h * 4],
            acc: Vec::new(),
            work: u64::MAX,
            scan_refused: false,
            opaque: None,
            carry: BTreeMap::new(),
            carry_entries: 0,
            carry_color: None,
        };
        cv.fill(&vec![pts], [255, 0, 0, 255]);
        assert!(cv.carry.len() <= 2, "uniform rows coalesce into a run: {} entries", cv.carry.len());
        cv.flush_cover();
        assert!(cv.buf[3] > 0, "the coalesced band still paints");
    }

    #[test]
    fn carried_row_state_is_bounded() {
        let mut cv = Canvas {
            w: 1,
            h: 1,
            buf: vec![0; 4],
            acc: Vec::new(),
            work: u64::MAX,
            scan_refused: false,
            opaque: None,
            carry: BTreeMap::new(),
            carry_entries: 0,
            carry_color: None,
        };
        let mut refused = false;
        for y in 0..MAX_CARRY_ENTRIES + 10 {
            let mut spans: RowSpans = std::array::from_fn(|_| Vec::new());
            spans[0].push((y as f32, y as f32 + 1.0));
            if !cv.insert_carry_run(y, y + 1, spans) {
                refused = true;
                break;
            }
        }
        assert!(refused, "distinct row spans stop at the carry allowance");
        assert!(cv.carry_entries <= MAX_CARRY_ENTRIES, "carried entries stay bounded: {}", cv.carry_entries);
        assert_eq!(cv.carry_entries, (cv.carry.len() * 2), "entries track the stored runs");
    }

    /// Identical overlapping opaque fills cover the same half of a boundary pixel twice; their
    /// union is still half a pixel, so the background must stay half visible.
    #[test]
    fn overlapping_opaque_polygons_do_not_double_cover_a_pixel() {
        let fill = Prim::Polygon { pts: vec![[0.0, 0.0], [2.5, 0.0], [2.5, 4.0], [0.0, 4.0]], fill: [255, 0, 0, 255], stroke: None };
        let img = rasterize(&[fill.clone(), fill], 4, 4, [0, 0, 0, 0]);
        let edge = (2 + 4 * 2) * 4;
        assert_eq!(&img[edge..edge + 4], &[255, 0, 0, 128], "the overlapped half pixel stays 50% covered");
        let inside = (1 + 4 * 2) * 4;
        assert_eq!(&img[inside..inside + 4], &[255, 0, 0, 255], "the interior is still opaque");
    }

    /// A reversed crop can sample `u`/`v` == 1.0 exactly at a tile edge; it must clamp to the
    /// last source column/row rather than wrapping to the opposite edge.
    #[test]
    fn a_reversed_crop_at_a_tile_edge_samples_the_last_row_and_column() {
        let mut image = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
        image.put_pixel(1, 1, image::Rgba([0, 0, 255, 255]));
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image).write_to(&mut bytes, image::ImageFormat::Png).ok();
        let prim = Prim::Image {
            x: 2.5,
            y: 2.5,
            w: 1.0,
            h: 1.0,
            data: std::sync::Arc::new(bytes.into_inner()),
            mime: "image/png".into(),
            alpha: 1.0,
            source: Some([1.0, 1.0, 0.0, 0.0]),
            clip: None,
        };
        let img = rasterize(&[prim], 4, 4, [0, 0, 0, 0]);
        let at = (2 + 4 * 2) * 4;
        assert_eq!(&img[at..at + 4], &[0, 0, 255, 255], "the first tile pixel samples the source's last row and column");
    }

    /// Security: a polyline over the point cap builds no segment paths at all, solid or dashed.
    #[test]
    fn oversized_polylines_build_no_segment_paths() {
        let line = |n: usize| -> Vec<[f32; 2]> { (0..n).map(|i| [i as f32, (i % 2) as f32]).collect() };
        assert!(stroke_paths(&line(MAX_STROKE_POINTS + 1), 1.0, false, false).is_empty());
        assert!(stroke_paths(&line(MAX_STROKE_POINTS + 1), 1.0, true, false).is_empty());
        assert_eq!(stroke_paths(&line(MAX_STROKE_POINTS), 1.0, false, false).len(), MAX_STROKE_POINTS - 1);
    }

    /// Two identical deferred scans over distinct rows share one retained allowance: the staging
    /// bound is temporary, and insertion coalesces the duplicate coverage instead of exhausting
    /// scan work before the union is applied.
    #[test]
    fn duplicate_deferred_coverage_keeps_a_separate_staging_budget() {
        let mut cv = Canvas {
            w: 4,
            h: 1,
            buf: vec![0; 16],
            acc: Vec::new(),
            work: u64::MAX,
            scan_refused: false,
            opaque: None,
            carry: BTreeMap::new(),
            carry_entries: 0,
            carry_color: None,
        };
        let rows = MAX_CARRY_ENTRIES / 5;
        let row_spans = |y: usize| -> RowSpans { std::array::from_fn(|s| vec![(s as f32 * 0.01, 1.0 + (y * 4 + s) as f32 * 0.0001)]) };
        for y in 0..rows {
            assert!(cv.insert_carry_run(10 + y, 11 + y, row_spans(y)), "filling the retained map at row {y}");
        }
        let before = cv.carry_entries;
        assert!(before + 5 > MAX_CARRY_ENTRIES, "the map is too full to take another distinct row: {before}");
        let mut deferred: Vec<(usize, usize, RowSpans)> = Vec::new();
        let mut deferred_entries = 0usize;
        for y in 0..rows {
            let mut spans = row_spans(y);
            assert!(
                cv.defer_row(10 + y, &mut spans, &mut deferred, &mut deferred_entries),
                "duplicate coverage must not exhaust the retained allowance at row {y}"
            );
        }
        assert_eq!(cv.work, u64::MAX, "staging duplicate rows spends no scan work");
        cv.finish_carry(true, deferred, Vec::new(), 0, [255, 4, 4, 4]);
        assert_eq!(cv.work, u64::MAX, "inserting duplicate coverage keeps the scan allowance");
        assert_eq!(cv.carry_entries, before, "the union adds no retained entries");
    }

    /// Deferred rows keep compact unioned copies; the scan's large pre-union buffers stay as
    /// reusable scratch instead of being retained with the carried rows.
    #[test]
    fn deferred_rows_copy_compact_intervals_and_reuse_scratch() {
        let mut cv = Canvas {
            w: 2,
            h: 2,
            buf: vec![0; 16],
            acc: Vec::new(),
            work: u64::MAX,
            scan_refused: false,
            opaque: None,
            carry: BTreeMap::new(),
            carry_entries: 0,
            carry_color: None,
        };
        let mut spans: RowSpans = std::array::from_fn(|_| Vec::new());
        spans[0].reserve(10_000);
        spans[0].push((0.0, 1.0));
        let mut deferred = Vec::new();
        let mut deferred_entries = 0usize;
        assert!(cv.defer_row(0, &mut spans, &mut deferred, &mut deferred_entries));
        let stored = &deferred[0].2[0];
        assert_eq!(stored, &vec![(0.0, 1.0)]);
        assert_eq!(stored.capacity(), stored.len(), "the retained copy holds no stale capacity");
        assert!(spans[0].capacity() >= 10_000, "the scanned buffer stays available as scratch");
    }

    /// A refused new scan leaves the remaining work for the accepted carried overlap rows, so a
    /// one-pixel carried row still paints instead of being lost to a zeroed allowance.
    #[test]
    fn accepted_carry_still_blends_when_a_new_scan_is_refused() {
        let mut cv = Canvas {
            w: 2,
            h: 4,
            buf: vec![0; 32],
            acc: Vec::new(),
            work: u64::MAX,
            scan_refused: false,
            opaque: None,
            carry: BTreeMap::new(),
            carry_entries: 0,
            carry_color: None,
        };
        let carried: RowSpans = std::array::from_fn(|_| vec![(0.0, 1.0)]);
        assert!(cv.insert_carry_run(2, 3, carried));
        let rect = vec![vec![[0.0, 0.0], [1.0, 0.0], [1.0, 4.0], [0.0, 4.0]]];
        cv.fill(&rect, [255, 0, 0, 255]);
        // Row 0 scans for 2 edges * 4 sub-samples + 1 column = 9 and blends a 1 px span, leaving
        // 2 of 12: not enough to scan row 1 (9), but enough to blend the carried row at y = 2.
        cv.work = 12;
        cv.flush_cover();
        let at = |x: usize, y: usize| (y * 2 + x) * 4;
        assert_eq!(&cv.buf[at(0, 2)..at(0, 2) + 4], &[255, 0, 0, 255], "the accepted carried row still blends");
        assert!(cv.scan_refused, "the refused scan blocks further scans");
        assert_eq!(cv.work, 1, "the unspent allowance stays for carried rows after the refused scan");
    }

    /// A refused opaque scan keeps the remaining work for carried rows outside its batch, so
    /// `flush_cover` still paints them with the allowance that is left.
    #[test]
    fn a_refused_scan_keeps_the_remaining_work_for_carried_rows() {
        let mut cv = Canvas {
            w: 4,
            h: 4,
            buf: vec![0; 64],
            acc: Vec::new(),
            work: u64::MAX,
            scan_refused: false,
            opaque: None,
            carry: BTreeMap::new(),
            carry_entries: 0,
            carry_color: None,
        };
        let batch = vec![vec![[0.0, 0.0], [4.0, 0.0], [4.0, 1.0], [0.0, 1.0]]];
        cv.fill(&batch, [0, 0, 255, 255]);
        let carried: RowSpans = std::array::from_fn(|_| vec![(0.0, 1.0)]);
        assert!(cv.insert_carry_run(2, 3, carried));
        cv.carry_color = Some([255, 0, 0, 255]);
        cv.work = 2;
        cv.flush_cover();
        assert!(cv.scan_refused, "the refused batch marks the scan allowance spent");
        assert_eq!(&cv.buf[2 * 4 * 4..2 * 4 * 4 + 4], &[255, 0, 0, 255], "the carried row paints with the remaining allowance");
        assert_eq!(&cv.buf[0..4], &[0, 0, 0, 0], "the refused batch does not paint");
        assert_eq!(cv.work, 1, "only the carried row blend is charged");
    }

    /// When the carry map is too full to re-insert the unpainted middle of a split carried run,
    /// the unprocessed rows are blended directly instead of being dropped.
    #[test]
    fn unprocessed_carried_overlap_is_blended_without_reinsertion() {
        let mut cv = Canvas {
            w: 2,
            h: 2,
            buf: vec![0; 16],
            acc: Vec::new(),
            work: 1_000,
            scan_refused: false,
            opaque: None,
            carry: BTreeMap::new(),
            carry_entries: 0,
            carry_color: None,
        };
        let rows = MAX_CARRY_ENTRIES / 5;
        for y in 0..rows {
            let spans: RowSpans = std::array::from_fn(|s| vec![(s as f32 * 0.01, 1.0 + (y * 4 + s) as f32 * 0.0001)]);
            assert!(cv.insert_carry_run(10 + y, 11 + y, spans));
        }
        let carried: RowSpans = std::array::from_fn(|_| vec![(0.0, 2.0)]);
        cv.finish_carry(false, Vec::new(), vec![(0, 1, carried)], 0, [255, 0, 0, 255]);
        assert_eq!(&cv.buf[0..4], &[255, 0, 0, 255], "the unpainted carried row is blended directly");
        assert_eq!(&cv.buf[4..8], &[255, 0, 0, 255], "both columns of the row are painted");
        assert_eq!(cv.work, 998, "the direct blend charges its merged-row width");
    }

    /// The scan allowance charges the merged row width blend_row walks and the empty rows
    /// scan_batch visits, so a crafted same-colour batch cannot spend far more loop work than
    /// its budget allows.
    #[test]
    fn scan_budget_charges_merged_widths_and_empty_rows() {
        let wide = |work: u64| {
            let mut cv = Canvas {
                w: 12,
                h: 1,
                buf: vec![0; 12 * 4],
                acc: Vec::new(),
                work,
                scan_refused: false,
                opaque: None,
                carry: BTreeMap::new(),
                carry_entries: 0,
                carry_color: None,
            };
            for x in [0.0, 11.0] {
                cv.fill(&vec![rounded_rect(x, 0.0, 1.0, 1.0, 0.0)], [255, 0, 0, 255]);
            }
            cv.flush_cover();
            cv
        };
        // Both 1 px paths scan for 9 units each; the merged row walks 12 columns.
        let spent = wide(29);
        assert_eq!(spent.work, 0, "the merged 12-column walk does not fit the remaining allowance");
        assert!(spent.buf.iter().all(|&b| b == 0), "blending stops when the merged-row walk does not fit");
        let fits = wide(30);
        assert_eq!(&fits.buf[0..4], &[255, 0, 0, 255], "the left pixel paints");
        assert_eq!(&fits.buf[11 * 4..12 * 4], &[255, 0, 0, 255], "the right pixel paints");
        assert_eq!(fits.work, 0, "the budget is spent exactly");

        let tall = |work: u64| {
            let mut cv = Canvas {
                w: 1,
                h: 1_000,
                buf: vec![0; 1_000 * 4],
                acc: Vec::new(),
                work,
                scan_refused: false,
                opaque: None,
                carry: BTreeMap::new(),
                carry_entries: 0,
                carry_color: None,
            };
            for y in [0.0, 999.0] {
                cv.fill(&vec![rounded_rect(0.0, y, 1.0, 1.0, 0.0)], [255, 0, 0, 255]);
            }
            cv.flush_cover();
            cv
        };
        let spent = tall(20);
        assert_eq!(spent.work, 0);
        assert_eq!(&spent.buf[0..4], &[255, 0, 0, 255], "row 0 is within the allowance");
        assert_eq!(&spent.buf[999 * 4..1_000 * 4], &[0, 0, 0, 0], "the empty rows consume the allowance before row 999");
        let fits = tall(1_018);
        assert_eq!(&fits.buf[999 * 4..1_000 * 4], &[255, 0, 0, 255], "with room for the empty rows the far fill paints");
    }

    /// One uniform run over many one-row carried runs unions them all in a forward pass.
    #[test]
    fn a_uniform_run_unions_many_carried_one_row_runs() {
        let mut cv = Canvas {
            w: 4,
            h: 1,
            buf: vec![0; 16],
            acc: Vec::new(),
            work: u64::MAX,
            scan_refused: false,
            opaque: None,
            carry: BTreeMap::new(),
            carry_entries: 0,
            carry_color: None,
        };
        let rows = 20_000usize;
        for y in 0..rows {
            let spans: RowSpans = std::array::from_fn(|s| vec![(s as f32 * 0.001, 1.0 + s as f32 * 0.001)]);
            assert!(cv.insert_carry_run(y, y + 1, spans));
        }
        let uniform: RowSpans = std::array::from_fn(|s| vec![(0.0, 2.0 + s as f32 * 0.01)]);
        assert!(cv.insert_carry_run(0, rows, uniform), "a uniform run over 20,000 rows fits the allowance");
        assert_eq!(cv.carry.len(), 1, "the union coalesces into one uniform run");
        let (end, spans) = &cv.carry[&0];
        assert_eq!(*end, rows);
        assert!(spans[0].iter().any(|&(a, b)| a <= 0.0 && b >= 2.0), "every row keeps the union coverage: {spans:?}");
        assert!(cv.carry_entries <= MAX_CARRY_ENTRIES);
    }

    #[test]
    fn dashed_geometry_stays_within_the_dash_budget() {
        // Forty very long dashed lines, each allowed 10_000 dashes per segment: before the
        // shared cap they eagerly allocated ~1.6 MB of segment pairs × points and a like
        // number of quads before any of it reached a 4-pixel canvas (finding: dash expansion).
        let prims: Vec<Prim> =
            (0..40).map(|i| Prim::Line { pts: vec![[0.0, i as f32], [900.0, i as f32]], color: [0, 0, 0, 255], width: 1.0, dash: true }).collect();
        let img = rasterize(&prims, 2, 2, [255, 255, 255, 255]);
        assert_eq!(img.len(), 2 * 2 * 4);
        // And the geometry itself is bounded even for one huge dashed polyline.
        assert!(stroke_paths(&[[0.0, 0.0], [1e6, 0.0]], 1.0, true, false).len() <= 65_536);
        let prim = [Prim::Line { pts: vec![[0.0, 0.0], [10.0, 0.0]], color: [0, 0, 0, 255], width: 1.0, dash: true }];
        assert_eq!(rasterize(&prim, 1, 1, [0, 0, 0, 255]).len(), 4);
    }
}
