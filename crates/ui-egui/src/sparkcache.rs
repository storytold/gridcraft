//! Laid-out in-cell sparklines kept between frames.
//!
//! Each visible sparkline used to evaluate its source formula and lay itself out on every frame,
//! so a dashboard column of a few hundred sparklines cost that many evaluations per frame while
//! scrolling or hovering (#5095). Its primitives depend only on the workbook (source values, cell
//! position, colour and theme), the sparkline's place in it and the size of its cell, so those
//! are what an entry is checked against.
//!
//! The workbook is known to be unchanged the same way as in [`crate::chartcache`]: the cache holds
//! a `Weak` to the document's workbook allocation, and every write to it goes through
//! `Arc::make_mut` or a new `Arc`, which leaves that allocation behind while the `Weak` exists.
//! The one exception, the active sheet, is view state that no sparkline reads: an entry is
//! keyed on the sheet it belongs to.
//!
//! A source that calls `NOW`, `TODAY` or `RAND` (directly, through a defined name, or through
//! `INDIRECT` of a defined name written as text) is evaluated again on every frame, as before;
//! the entry only remembers that it is volatile, so the formula is not scanned again until the
//! workbook changes.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use gridcraft_chart::Prim;
use gridcraft_engine::core::Value;
use gridcraft_engine::model::{Sparkline, Workbook};

use crate::SheetApp;

/// Most sparklines kept, over all documents.
const MAX_ENTRIES: usize = 4096;
/// Most memory kept (estimated from the primitives), over all documents.
const MAX_BYTES: usize = 16 << 20;

struct Entry {
    /// Width and height of the box the primitives were laid out for (`f32::to_bits`).
    size: (u32, u32),
    /// `None`: the source is volatile and is laid out again on every frame.
    prims: Option<Arc<[Prim]>>,
    bytes: usize,
    /// Tick of the last use; the smallest is evicted first.
    used: u64,
}

struct DocSparks {
    /// The workbook the entries were built from.
    wb: Weak<Workbook>,
    /// (sheet index, index in the sheet's `sparklines`).
    sparks: HashMap<(usize, usize), Entry>,
}

#[derive(Default)]
pub(crate) struct SparkCache {
    docs: HashMap<u64, DocSparks>,
    tick: u64,
    entries: usize,
    bytes: usize,
}

fn prim_bytes(p: &Prim) -> usize {
    std::mem::size_of::<Prim>()
        + match p {
            Prim::Line { pts, .. } | Prim::Polygon { pts, .. } => pts.len().saturating_mul(std::mem::size_of::<[f32; 2]>()),
            Prim::Text { text, .. } => text.len(),
            _ => 0,
        }
}

/// Evaluates sparkline `sp` of sheet `si` and lays it out in a `w`×`h` box at the origin.
pub(crate) fn render(wb: &Workbook, si: usize, sp: &Sparkline, (w, h): (f32, f32)) -> Vec<Prim> {
    #[cfg(test)]
    tests::BUILT.with(|b| b.borrow_mut().push(sp.cell));
    let vals: Vec<Option<f64>> = match gridcraft_engine::calc::evaluate(wb, si, sp.cell, &sp.source) {
        Value::Array(a) => a.data.iter().map(Value::as_f64).collect(),
        v => vec![v.as_f64()],
    };
    let col = sp.color.resolve(&wb.theme).unwrap_or([0x2B, 0x7C, 0xD3]);
    gridcraft_chart::render_sparkline(sp.kind, &vals, [col[0], col[1], col[2], 255], sp.markers, w, h)
}

/// `v` rounded to 1/64 px. A cell's on-screen width is the difference of its two edges, so it
/// changes in the last bits as the sheet scrolls; the rounded size stays the same and the
/// difference is far below a pixel. A size under 1 px stays under it: `render_sparkline` draws
/// nothing there, and rounding up to 1 would draw a one-pixel sparkline.
fn quantize(v: f32) -> f32 {
    let q = (v * 64.0).round() / 64.0;
    if v < 1.0 { q.min(1.0 - 1.0 / 64.0) } else { q }
}

/// What the grid painter needs to reach the cache: the cache, and the document whose workbook is
/// painted (`None` when it is not the active document's own, which cannot be tied to a uid).
pub(crate) struct Sparks<'a> {
    cache: &'a Mutex<SparkCache>,
    names: &'a Mutex<crate::namevolatile::NameVolatility>,
    doc: Option<(u64, &'a Arc<Workbook>)>,
}

impl<'a> Sparks<'a> {
    pub(crate) fn of(app: &'a SheetApp, wb: &Workbook) -> Self {
        let doc = app.session.active().filter(|d| std::ptr::eq(Arc::as_ptr(&d.wb), wb)).map(|d| (d.uid, &d.wb));
        Sparks { cache: &app.spark_cache, names: &app.name_volatility, doc }
    }

    /// Calls `paint` with the primitives of sparkline `index` of sheet `si`, laid out for `size`.
    pub(crate) fn with_prims(&self, wb: &Workbook, si: usize, index: usize, sp: &Sparkline, size: (f32, f32), paint: impl FnOnce(&[Prim])) {
        let size = (quantize(size.0), quantize(size.1));
        let Some((uid, doc_wb)) = self.doc else {
            paint(&render(wb, si, sp, size));
            return;
        };
        let prims = self.cache.lock().unwrap_or_else(PoisonError::into_inner).get(
            uid,
            doc_wb,
            (si, index),
            size,
            || {
                let mut names = || self.names.lock().unwrap_or_else(PoisonError::into_inner).get(doc_wb);
                gridcraft_chart::formula_is_volatile_with(wb, si, &sp.source, &mut names)
            },
            || render(wb, si, sp, size),
        );
        paint(&prims);
    }
}

impl SparkCache {
    /// The primitives of sparkline `key` (sheet, index) in document `uid` whose workbook is `wb`,
    /// laid out for `size`. `build` lays it out when there is no valid entry, or always when
    /// `volatile` says the source must be evaluated again.
    pub(crate) fn get(
        &mut self,
        uid: u64,
        wb: &Arc<Workbook>,
        key: (usize, usize),
        size: (f32, f32),
        volatile: impl FnOnce() -> bool,
        build: impl FnOnce() -> Vec<Prim>,
    ) -> Arc<[Prim]> {
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        let doc = self.docs.entry(uid).or_insert_with(|| DocSparks { wb: Arc::downgrade(wb), sparks: HashMap::new() });
        if !std::ptr::eq(doc.wb.as_ptr(), Arc::as_ptr(wb)) {
            // The document changed (or is another one with this uid): nothing built from the old
            // workbook can be trusted.
            let dropped: usize = doc.sparks.values().map(|e| e.bytes).sum();
            self.entries = self.entries.saturating_sub(doc.sparks.len());
            self.bytes = self.bytes.saturating_sub(dropped);
            doc.sparks.clear();
            doc.wb = Arc::downgrade(wb);
        }
        let size = (size.0.to_bits(), size.1.to_bits());
        let volatile = match doc.sparks.get_mut(&key) {
            Some(e) => {
                e.used = tick;
                match &e.prims {
                    None => return build().into(),
                    Some(p) if e.size == size => return p.clone(),
                    // A new cell size: laid out again below, the source is known to be stable.
                    Some(_) => false,
                }
            }
            None => volatile(),
        };
        let prims: Arc<[Prim]> = build().into();
        let bytes = if volatile { 0 } else { prims.iter().map(prim_bytes).fold(0usize, usize::saturating_add) };
        if let Some(old) = doc.sparks.remove(&key) {
            self.entries = self.entries.saturating_sub(1);
            self.bytes = self.bytes.saturating_sub(old.bytes);
        }
        // A sparkline that alone would fill a quarter of the budget is not worth keeping.
        if bytes <= MAX_BYTES / 4 {
            let kept = (!volatile).then(|| prims.clone());
            doc.sparks.insert(key, Entry { size, prims: kept, bytes, used: tick });
            self.entries += 1;
            self.bytes = self.bytes.saturating_add(bytes);
            self.evict();
        }
        prims
    }

    /// Drops least recently used entries when a cap is passed, down to three quarters of the caps,
    /// in one pass: a cache that is full would otherwise look at every entry on each insert.
    fn evict(&mut self) {
        if self.entries <= MAX_ENTRIES && self.bytes <= MAX_BYTES {
            return;
        }
        #[cfg(test)]
        tests::SCANNED.with(|n| n.set(n.get() + self.entries));
        let mut by_age: Vec<(u64, u64, (usize, usize))> =
            self.docs.iter().flat_map(|(uid, d)| d.sparks.iter().map(move |(k, e)| (e.used, *uid, *k))).collect();
        by_age.sort_unstable();
        for (_, uid, key) in by_age {
            if self.entries <= MAX_ENTRIES / 4 * 3 && self.bytes <= MAX_BYTES / 4 * 3 {
                break;
            }
            if let Some(e) = self.docs.get_mut(&uid).and_then(|d| d.sparks.remove(&key)) {
                self.entries = self.entries.saturating_sub(1);
                self.bytes = self.bytes.saturating_sub(e.bytes);
            }
        }
    }

    /// Forgets the documents that are not in `live` (closed workbooks).
    pub(crate) fn retain_docs(&mut self, live: &[u64]) {
        let (entries, bytes) = (&mut self.entries, &mut self.bytes);
        self.docs.retain(|uid, d| {
            let keep = live.contains(uid);
            if !keep {
                *entries = entries.saturating_sub(d.sparks.len());
                *bytes = bytes.saturating_sub(d.sparks.values().map(|e| e.bytes).sum());
            }
            keep
        });
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.docs.values().map(|d| d.sparks.len()).sum()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::RefCell;

    use super::*;
    use egui::{Event, vec2};
    use gridcraft_engine::Session;
    use gridcraft_engine::core::CellRef;
    use serde_json::json;

    thread_local! {
        /// The cells of the sparklines evaluated and laid out on this thread, in order (a test
        /// runs on its own thread).
        pub(crate) static BUILT: RefCell<Vec<CellRef>> = const { RefCell::new(Vec::new()) };
        /// The entries looked at by all evictions on this thread.
        pub(super) static SCANNED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    fn built() -> Vec<CellRef> {
        BUILT.with(|b| b.borrow().clone())
    }

    type Harness = egui_kittest::Harness<'static, SheetApp>;

    fn rect_prim() -> Vec<Prim> {
        vec![Prim::Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0, fill: None, stroke: None, radius: 0.0 }]
    }

    /// Rows 2..=13 hold twelve values each in B:M (some negative, one gap, one formula); N holds
    /// a sparkline of each kind, with and without markers, one over a `TODAY()` source and one
    /// that reads a range the defined name `Clock` picks with `RANDBETWEEN` through a computed
    /// `INDIRECT` target.
    fn corpus() -> Session {
        let mut s = Session::new();
        s.new_workbook();
        for r in 2..=13u32 {
            let row: Vec<serde_json::Value> = (0..12u32)
                .map(|c| match (r + c) % 7 {
                    0 => json!(null),
                    k => json!(i64::from(k) * if (r * c) % 3 == 0 { -3 } else { 5 }),
                })
                .collect();
            s.execute("range.setValues", json!({"range": format!("B{r}"), "values": [row]})).unwrap();
        }
        s.execute("cell.set", json!({"cell": "E4", "input": "=B4*2+C4"})).unwrap();
        for (r, kind, markers) in [
            (2, "line", false),
            (3, "line", true),
            (4, "column", false),
            (5, "winLoss", false),
            (6, "column", true),
            (7, "line", false),
            (8, "winLoss", true),
            (9, "line", true),
        ] {
            s.execute("insert.sparkline", json!({"range": format!("B{r}:M{r}"), "location": format!("N{r}"), "type": kind, "markers": markers}))
                .unwrap();
        }
        s.execute("insert.sparkline", json!({"range": "B10:M10", "location": "N10", "type": "line"})).unwrap();
        s.execute("insert.sparkline", json!({"range": "B11:M11", "location": "N11", "type": "column"})).unwrap();
        let d = s.active_mut().unwrap();
        let wb = Arc::make_mut(&mut d.wb);
        wb.names.push(gridcraft_engine::model::DefinedName {
            name: "Clock".into(),
            scope: None,
            formula: "OFFSET($B$11,0,0,1,RANDBETWEEN(1,12))".into(),
            comment: String::new(),
            hidden: false,
        });
        // Sources that change between evaluations, directly and through a name.
        let sh = wb.sheet_mut(0).unwrap();
        let n = sh.sparklines.len();
        sh.sparklines[n - 2].source = "=B10:M10*(TODAY()>0)".into();
        sh.sparklines[n - 1].source = "=INDIRECT(\"Clo\" & \"ck\")".into();
        s
    }

    #[test]
    fn cached_output_equals_a_fresh_layout_for_a_corpus_of_sparklines() {
        let s = corpus();
        let d = s.doc().unwrap();
        let sh = d.wb.active().unwrap();
        let si = d.wb.active_sheet.get();
        assert_eq!(sh.sparklines.len(), 10);
        let mut cache = SparkCache::default();
        let size = (64.0, 17.0);
        for (i, sp) in sh.sparklines.iter().enumerate() {
            let volatile = || gridcraft_chart::formula_is_volatile(&d.wb, si, &sp.source);
            let expect = render(&d.wb, si, sp, size);
            assert!(!expect.is_empty(), "{:?} at {:?} draws something", sp.kind, sp.cell);
            let first = cache.get(d.uid, &d.wb, (si, i), size, volatile, || render(&d.wb, si, sp, size));
            assert_eq!(&*first, &expect[..], "{:?} at {:?}: built entry", sp.kind, sp.cell);
            let stable = !volatile();
            let second = cache.get(d.uid, &d.wb, (si, i), size, volatile, || {
                assert!(!stable, "a stable sparkline must be a hit");
                render(&d.wb, si, sp, size)
            });
            assert_eq!(&*second, &expect[..], "{:?} at {:?}: second use", sp.kind, sp.cell);
        }
        for sp in &sh.sparklines[8..] {
            assert!(gridcraft_chart::formula_is_volatile(&d.wb, si, &sp.source), "{} is volatile", sp.source);
        }
        // Another cell size is laid out again, for that size.
        let sp = &sh.sparklines[0];
        let wide = cache.get(
            d.uid,
            &d.wb,
            (si, 0),
            (120.0, 17.0),
            || panic!("the volatile check runs once per sparkline"),
            || render(&d.wb, si, sp, (120.0, 17.0)),
        );
        assert_eq!(&*wide, &render(&d.wb, si, sp, (120.0, 17.0))[..]);
        assert_ne!(&*wide, &render(&d.wb, si, sp, size)[..]);
    }

    #[test]
    fn rounding_the_size_never_lifts_a_box_over_the_one_pixel_cut_off() {
        for v in [0.0, 0.5, 0.99, 0.992, 0.9999, 0.999_999_9] {
            assert!(quantize(v) < 1.0, "{v} stays under 1 px");
            let drawn = gridcraft_chart::render_sparkline(
                gridcraft_engine::model::SparklineKind::Line,
                &[Some(1.0), Some(2.0), Some(3.0)],
                [0, 0, 0, 255],
                false,
                quantize(v),
                17.0,
            );
            assert!(drawn.is_empty(), "{v} draws nothing, as before rounding");
        }
        assert!(quantize(1.0) >= 1.0 && quantize(1.001) >= 1.0);
    }

    #[test]
    fn a_workbook_written_after_caching_is_never_taken_for_the_cached_one() {
        let mut cache = SparkCache::default();
        let mut w = Arc::new(Workbook::new());
        let mut built = 0;
        let mut get = |cache: &mut SparkCache, w: &Arc<Workbook>| {
            cache.get(
                1,
                w,
                (0, 0),
                (10.0, 10.0),
                || false,
                || {
                    built += 1;
                    rect_prim()
                },
            );
        };
        get(&mut cache, &w);
        get(&mut cache, &w);
        // Sole owner of the Arc: without the Weak this write would happen in place.
        Arc::make_mut(&mut w).active_sheet.set(0);
        get(&mut cache, &w);
        let snapshot = w.clone();
        Arc::make_mut(&mut w).active_sheet.set(0);
        get(&mut cache, &w);
        drop(snapshot);
        get(&mut cache, &w);
        assert_eq!(built, 3, "a hit, then one build per write, then a hit");
    }

    #[test]
    fn the_cache_is_capped_and_drops_the_least_recently_used() {
        let mut cache = SparkCache::default();
        let w = Arc::new(Workbook::new());
        for i in 0..MAX_ENTRIES + 10 {
            cache.get(1, &w, (0, i), (10.0, 10.0), || false, rect_prim);
            cache.get(1, &w, (0, 0), (10.0, 10.0), || false, rect_prim);
        }
        assert!((MAX_ENTRIES / 4 * 3..=MAX_ENTRIES).contains(&cache.len()), "the cache was cut back: {}", cache.len());
        assert_eq!(cache.len(), cache.entries);
        cache.get(1, &w, (0, 0), (10.0, 10.0), || false, || panic!("the busy sparkline is kept"));
        cache.get(1, &w, (0, MAX_ENTRIES + 9), (10.0, 10.0), || false, || panic!("the newest sparkline is kept"));
        let mut built = 0;
        cache.get(
            1,
            &w,
            (0, 1),
            (10.0, 10.0),
            || false,
            || {
                built += 1;
                rect_prim()
            },
        );
        assert_eq!(built, 1, "the oldest sparkline was dropped");
        cache.retain_docs(&[]);
        assert_eq!((cache.len(), cache.entries, cache.bytes), (0, 0, 0));
    }

    #[test]
    fn painting_more_sparklines_than_fit_does_not_scan_the_cache_for_each_insert() {
        let mut cache = SparkCache::default();
        let w = Arc::new(Workbook::new());
        let visible = MAX_ENTRIES + MAX_ENTRIES / 2;
        SCANNED.with(|n| n.set(0));
        for _ in 0..4 {
            // The same order on every frame, as the grid paints.
            for i in 0..visible {
                cache.get(1, &w, (0, i), (10.0, 10.0), || false, rect_prim);
            }
        }
        let scanned = SCANNED.with(std::cell::Cell::get);
        assert!(scanned <= 8 * 4 * visible, "{scanned} entries looked at for {} inserts", 4 * visible);
        assert!(cache.len() <= MAX_ENTRIES);
    }

    // --- frames ---

    fn harness(s: Session) -> Harness {
        let mut h =
            egui_kittest::Harness::builder().with_size(vec2(1400.0, 900.0)).with_context_setup(crate::framework::install_headless).build_ui_state(
                |ui, app: &mut SheetApp| {
                    let ctx = ui.ctx().clone();
                    app.logic(&ctx);
                    app.ui(ui);
                },
                SheetApp::new(s, Default::default()),
            );
        h.run_steps(8);
        h
    }

    /// Runs `change`, lets four frames pass and returns the stable sparklines and the number of
    /// times each volatile one (N10 and N11) were laid out meanwhile.
    fn built_after(h: &mut Harness, change: impl FnOnce(&mut Harness)) -> (Vec<CellRef>, [usize; 2]) {
        let before = built().len();
        change(h);
        h.run_steps(4);
        let (volatile, stable): (Vec<CellRef>, Vec<CellRef>) = built()[before..].iter().partition(|c| c.row >= 9);
        (stable, [9, 10].map(|r| volatile.iter().filter(|c| c.row == r).count()))
    }

    fn exec(h: &mut Harness, id: &str, params: serde_json::Value) {
        h.state_mut().session.execute(id, params).unwrap();
    }

    #[test]
    fn repaints_reuse_sparklines_until_an_input_changes_and_volatile_ones_recompute() {
        let mut h = harness(corpus());
        assert_eq!(built().iter().filter(|c| c.col == 13).count(), built().len(), "only column N holds sparklines");
        assert!(built().len() >= 9, "the sparklines were drawn");
        // Idle frames, hover and wheel scrolling change no workbook: only the volatile sources are evaluated again.
        let scroll_before = h.state().view().scroll;
        let (stable, volatile) = built_after(&mut h, |h| {
            for i in 0..10 {
                h.input_mut().events.push(Event::PointerMoved(egui::pos2(300.0 + i as f32 * 7.0, 300.0)));
                h.input_mut().events.push(Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    source: egui::MouseWheelSource::Unknown,
                    delta: vec2(-1.7, -0.3),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                });
                h.run_steps(1);
            }
        });
        let scroll = h.state().view().scroll;
        assert!(scroll.x != scroll_before.x && scroll.y != scroll_before.y, "the sheet did scroll both ways");
        assert_eq!(stable, [], "no stable sparkline is laid out again");
        for (cell, n) in ["N10 (TODAY())", "N11 (computed INDIRECT)"].iter().zip(volatile) {
            assert!(n >= 14, "{cell} is laid out on each of 14 frames, got {n}");
        }
        // An edit of one source cell changes the workbook: each sparkline is laid out once more.
        let (mut stable, _) = built_after(&mut h, |h| exec(h, "cell.set", json!({"cell": "C2", "input": "500"})));
        stable.sort();
        let mut each: Vec<CellRef> = (1..9).map(|r| CellRef::new(r, 13)).collect();
        each.sort();
        assert_eq!(stable, each, "each stable sparkline once after the edit");
        let (stable, _) = built_after(&mut h, |h| h.run_steps(5));
        assert_eq!(stable, [], "and then from the cache again");
        // A new zoom writes the workbook (a new allocation), so every entry is built again; the
        // cell size key is tested by the corpus test above.
        let (stable, _) = built_after(&mut h, |h| exec(h, "view.zoom", json!({"percent": 150})));
        assert_eq!(stable.len(), 8, "laid out for the new size");
    }
}
