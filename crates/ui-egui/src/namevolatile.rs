//! Whether the active workbook has a volatile defined name, worked out once per workbook.
//!
//! A chart or sparkline whose source has a computed `INDIRECT` target is stable only while no
//! defined name of the workbook is volatile, which takes a scan of every name. Charts check this
//! on every frame and each sparkline on its first paint after a change, so the answer is kept
//! here and shared between them. It is tied to the workbook the way [`crate::chartcache`] ties its
//! entries: a `Weak` to the allocation, which every write leaves behind (`Arc::make_mut` or a new
//! `Arc`), so a pointer match means the names are as they were.

use std::sync::{Arc, Weak};

use gridcraft_engine::model::Workbook;

#[derive(Default)]
pub(crate) struct NameVolatility {
    /// The workbook the answer was worked out for, and the answer.
    known: Option<(Weak<Workbook>, bool)>,
    /// Scans made so far; for tests.
    #[cfg(test)]
    pub(crate) scans: usize,
}

impl NameVolatility {
    /// Whether some defined name of `wb` is volatile or cannot be shown stable.
    pub(crate) fn get(&mut self, wb: &Arc<Workbook>) -> bool {
        if let Some((known, volatile)) = &self.known
            && std::ptr::eq(known.as_ptr(), Arc::as_ptr(wb))
        {
            return *volatile;
        }
        #[cfg(test)]
        {
            self.scans += 1;
        }
        let volatile = gridcraft_chart::has_volatile_name(wb);
        self.known = Some((Arc::downgrade(wb), volatile));
        volatile
    }
}
