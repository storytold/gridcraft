//! What IMAGE fetches across recalculations: one copy of each URL's bytes, a cap on what the
//! cache and one pass may hold, and the URL each cell's picture came from.

use std::sync::{Arc, Weak};

use super::graph::HashMap;
use gridcraft_core::{CellError, Value};
use gridcraft_formula::Expr;
use gridcraft_functions::{ImageFetcher, ImagePicture};
use gridcraft_model::CellPicture;

/// Bytes the cache keeps across recalculations; a URL past it is fetched again when asked for.
const MAX_CACHED_BYTES: usize = 128 * 1024 * 1024;
/// Fetched picture bytes one recalculation may hand to cells, counting every cell's copy. IMAGE
/// past it is `#VALUE!`, as a file's stored pictures past the same total are left out. A picture a
/// cell already shows is not counted again when the cell keeps it.
pub(super) const MAX_PASS_BYTES: usize = 128 * 1024 * 1024;

#[derive(Clone, Debug, Default)]
pub(crate) struct ImageCache {
    by_url: HashMap<Arc<str>, Arc<Vec<u8>>>,
    cached: usize,
    /// The URL each picture IMAGE put in a cell came from, by the picture's address. The picture
    /// stays with its URL through undo and redo, which bring back earlier pictures; one missing
    /// here came with the file.
    sources: HashMap<usize, (Weak<CellPicture>, Arc<str>)>,
    /// URLs whose fetch failed during this recalculation, so other cells asking for them don't
    /// wait on the same failure. They are asked again on the next recalculation.
    failed: HashMap<Arc<str>, CellError>,
    /// Fetched picture bytes handed to cells during this recalculation, over all its rounds.
    pub(super) handed: usize,
}

impl ImageCache {
    /// Forgets every fetched picture (a new fetcher may answer differently). The cells' sources stay.
    pub(super) fn clear_fetched(&mut self) {
        self.by_url.clear();
        self.cached = 0;
    }

    /// Starts a recalculation: earlier failures may be asked again, and the byte budget is fresh.
    pub(super) fn begin_recalc(&mut self) {
        self.failed.clear();
        self.handed = 0;
        self.sources.retain(|_, (picture, _)| picture.strong_count() > 0);
    }

    /// Records that `picture`, just put in a cell, came from `url`.
    pub(super) fn record(&mut self, picture: &Arc<CellPicture>, url: Arc<str>) {
        self.sources.insert(Arc::as_ptr(picture) as usize, (Arc::downgrade(picture), url));
    }

    /// The URL `picture` came from, `None` when it came with the file.
    fn source_of(&self, picture: &Arc<CellPicture>) -> Option<&str> {
        let (weak, url) = self.sources.get(&(Arc::as_ptr(picture) as usize))?;
        weak.upgrade().filter(|p| Arc::ptr_eq(p, picture)).map(|_| &**url)
    }

    /// The bytes at `url` for an IMAGE: from the cache, else from `fetcher`. When
    /// the fetch fails (or there is no fetcher), the picture the cell already shows is kept if it
    /// came from this URL or from the file, so opening a workbook without a fetcher keeps its
    /// pictures. `shown` is that picture. The flag is true for fetched bytes, false for
    /// the picture the cell already had.
    pub(super) fn get(
        &mut self,
        url: &str,
        fetcher: Option<&dyn ImageFetcher>,
        shown: Option<&Arc<CellPicture>>,
    ) -> Result<(Arc<Vec<u8>>, bool), CellError> {
        if let Some(bytes) = self.by_url.get(url) {
            return Ok((Arc::clone(bytes), true));
        }
        let fetched = match (self.failed.get(url), fetcher) {
            (Some(e), _) => Err(*e),
            (None, Some(f)) => f.get(url).map_err(CellError::from),
            (None, None) => Err(CellError::Blocked),
        };
        match fetched {
            Ok(data) => {
                let data = Arc::new(data);
                if self.cached + data.len() <= MAX_CACHED_BYTES {
                    self.cached += data.len();
                    self.by_url.insert(url.into(), Arc::clone(&data));
                }
                Ok((data, true))
            }
            Err(e) => {
                self.failed.insert(url.into(), e);
                match shown {
                    Some(p) if self.source_of(p).is_none_or(|s| s == url) => Ok((Arc::new(p.data.clone()), false)),
                    _ => Err(e),
                }
            }
        }
    }
}

/// Whether a formula's result is the picture IMAGE produced while it was evaluated: the formula is
/// an IMAGE call, or passes one through (`IF`, `LET`, `IFERROR` and the like), and returns the
/// picture's alt text as a single value. `=SUM(IMAGE(...))` or `=IMAGE(...)="x"` use the call's
/// value and show no picture, nor does an IMAGE given arrays, whose result is several values.
pub(super) fn shows_picture(expr: &Expr, value: &Value, picture: &ImagePicture) -> bool {
    let mut e = expr;
    while let Expr::Paren(inner) = e {
        e = inner;
    }
    let passes =
        matches!(e, Expr::Call(name, _) if matches!(name.as_str(), "IMAGE" | "IF" | "IFS" | "IFERROR" | "IFNA" | "LET" | "CHOOSE" | "SWITCH"));
    passes && matches!(value, Value::Text(t) if &**t == picture.alt.as_str())
}
