//! The read fence, in debug builds only: every cell or block a formula whose graph node is not
//! dynamic reads through the host (`cell_value`, `range_values`, the fast block reads, and the
//! anchor `spill_range` looks at) must lie inside the node's areas, the precedents the graph's
//! walk found for it. A planned round orders its formulas by those areas, so a read outside them
//! is an error that can make a planned round keep a wrong value: the formula may be
//! calculated before what it reads. The block an `A1#` reference resolves to is exempt for the
//! formula reading it: the walk names the anchor, and the planner puts the readers of a spill
//! area after its anchor.
//!
//! Release builds carry no fence, but a planned round treats such a read as a dynamic formula's
//! (`PassHost::note_read`): noted for the round check, or on a worker the formula handed back, so
//! a miss costs speed, not a wrong value. The fence stays so that a miss is found and the walk
//! fixed.
//!
//! A read outside is recorded, not asserted where it happens: a panic on a worker thread would
//! turn into a worker fallback and hide it. The workers of a level record into the main thread's
//! host, and `Calc::calculate_round` reports at the end of each round what was recorded
//! ([`PassHost::report_fenced_reads`]): the calc crate's tests fail on it, and other debug builds
//! log it as an error and go on, the engine's and the XLSX reader's test runs included, which
//! build this crate without `cfg(test)`. Only the desktop app installs a logger, so the report
//! shows in its log; `gridcraft-cli` and those test runs show nothing. Recording is the same in
//! all of them.

use std::sync::Mutex;

use gridcraft_core::RangeRef;

use super::{Key, PassHost, within_precedents};

/// Trips the report shows, in the panic message or the log; the rest are counted.
const SHOWN: usize = 8;

/// What the fence keeps for a host (see the module's documentation).
#[derive(Default)]
pub(super) struct ReadFence {
    /// The formulas being evaluated, innermost last, each with where in its node's areas its last
    /// read was found (the cursor of [`within_precedents`]). Their `A1#` blocks are the host's
    /// (`PassHost::spill_blocks`).
    stack: Vec<(Key, usize)>,
    /// On the main thread's host: the reads found outside (the workers' too), as the count and
    /// the first [`SHOWN`] messages.
    trips: Mutex<(usize, Vec<String>)>,
}

impl PassHost<'_> {
    /// `k` is evaluated from now on: the reads below are its own.
    pub(super) fn fence_enter(&mut self, k: Key) {
        self.fence.stack.push((k, 0));
    }

    /// The innermost formula's evaluation ended.
    pub(super) fn fence_leave(&mut self) {
        self.fence.stack.pop();
    }

    /// Records a read of `range` on `sheet` through the host entry `how` that lies outside the
    /// precedents of the formula being evaluated, unless it is dynamic (or there is no graph:
    /// a one-shot evaluation).
    pub(super) fn fence_read(&mut self, sheet: usize, range: RangeRef, how: &str) {
        let (Some(&(k, cursor)), Some(graph)) = (self.fence.stack.last(), self.graph) else { return };
        if graph.dynamic.contains(&k) {
            return;
        }
        let range = RangeRef::new(range.start, range.end);
        let node = graph.nodes.get(&k);
        if node.is_some_and(|n| n.dynamic) {
            return;
        }
        let areas = node.map_or(&[][..], |n| &n.areas[..]);
        let allowed = &self.spill_blocks;
        let mut cursor = cursor;
        let inside = within_precedents(areas, &mut cursor, allowed, k, sheet, range);
        if let Some(top) = self.fence.stack.last_mut() {
            top.1 = cursor;
        }
        if inside {
            return;
        }
        // Counted always; described only while the list shown has room, under the lock, so a
        // round with many reads outside formats no more than `SHOWN` messages.
        let trips = self.base.map_or(&self.fence.trips, |b| &b.fence.trips);
        let mut held = trips.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        held.0 = held.0.saturating_add(1);
        if held.1.len() >= SHOWN {
            return;
        }
        let place = |sheet: usize, r: RangeRef| match self.wb.sheet(sheet) {
            Some(sh) => format!("'{}'!{}", sh.name, r.a1()),
            None => format!("sheet {sheet}!{}", r.a1()),
        };
        let text = self.wb.sheet(k.0).and_then(|s| s.cell(k.1)).and_then(|c| c.formula.as_ref()).map(|f| f.text.to_string()).unwrap_or_default();
        let listed = match node {
            Some(_) => areas.iter().map(|a| place(a.sheet, a.range)).collect::<Vec<_>>().join(", "),
            None => "none: no graph node".to_string(),
        };
        let blocks: Vec<String> = allowed.iter().filter(|e| e.0 == k).map(|&(_, s, b)| place(s, b)).collect();
        let message = format!(
            "{} ('{text}') read {} through '{how}', outside its precedents [{listed}] and its A1# blocks [{}]",
            place(k.0, RangeRef::cell(k.1)),
            place(sheet, range),
            blocks.join(", ")
        );
        held.1.push(message);
    }

    /// Takes the count of reads outside recorded so far and clears them, for a test that makes a
    /// walk miss of its own (`Calc::walk_miss`).
    #[cfg(test)]
    pub(in crate::recalc) fn take_fenced_reads(&mut self) -> usize {
        std::mem::take(self.fence.trips.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner)).0
    }

    /// Reports the reads by formulas of the round outside their precedents (see the module's
    /// documentation) and clears them: the calc crate's tests panic naming them, other debug
    /// builds log each one shown as an error and the count of the rest, and go on.
    pub(in crate::recalc) fn report_fenced_reads(&mut self) {
        let (count, shown) = std::mem::take(self.fence.trips.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner));
        #[cfg(test)]
        assert!(
            count == 0,
            "read fence: {count} reads by formulas outside the precedents their graph nodes list, so a planned round may order them \
             before what they read; the first {}:\n{}",
            shown.len(),
            shown.join("\n")
        );
        #[cfg(not(test))]
        {
            for message in &shown {
                log::error!(
                    "read fence: a formula read outside the precedents its graph node lists, so a planned round may order it before what it reads: {message}"
                );
            }
            if count > shown.len() {
                log::error!("read fence: {} more reads outside their formulas' precedents in this round", count - shown.len());
            }
        }
    }
}

// End of File //
