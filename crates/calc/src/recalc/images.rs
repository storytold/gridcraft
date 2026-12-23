//! What IMAGE fetches across recalculations: one copy of each URL's bytes, a cap on what the
//! cache and one pass may hold, and the URL each cell's picture came from.

use std::sync::Arc;

use super::graph::{HashMap, Key};
use gridcraft_core::{CellError, Value};
use gridcraft_formula::Expr;
use gridcraft_functions::{ImageFetcher, ImagePicture};

/// Bytes the cache keeps across recalculations; a URL past it is fetched again when asked for.
const MAX_CACHED_BYTES: usize = 128 * 1024 * 1024;
/// Picture bytes one recalculation may hand to cells, counting every cell's copy. IMAGE past it is
/// `#VALUE!`, as a file's stored pictures past the same total are left out.
pub(super) const MAX_PASS_BYTES: usize = 128 * 1024 * 1024;

#[derive(Clone, Debug, Default)]
pub(crate) struct ImageCache {
    by_url: HashMap<Arc<str>, Arc<Vec<u8>>>,
    cached: usize,
    /// The URL each cell's picture was last fetched from. A cell missing here holds a picture that
    /// came with the file (or none).
    sources: HashMap<Key, Arc<str>>,
}

impl ImageCache {
    /// Forgets every fetched picture (a new fetcher may answer differently). The cells' sources stay.
    pub(super) fn clear_fetched(&mut self) {
        self.by_url.clear();
        self.cached = 0;
    }

    /// The bytes at `url` for the IMAGE in cell `key`: from the cache, else from `fetcher`. When
    /// the fetch fails (or there is no fetcher), the picture the cell already shows is kept if it
    /// came from this URL or from the file, so opening a workbook without a fetcher keeps its
    /// pictures. `shown` is that picture's bytes.
    pub(super) fn get(&mut self, key: Key, url: &str, fetcher: Option<&dyn ImageFetcher>, shown: Option<&[u8]>) -> Result<Arc<Vec<u8>>, CellError> {
        if let Some(bytes) = self.by_url.get(url) {
            let bytes = Arc::clone(bytes);
            self.sources.insert(key, url.into());
            return Ok(bytes);
        }
        let fetched = match fetcher {
            Some(f) => f.get(url).map_err(CellError::from),
            None => Err(CellError::Blocked),
        };
        match fetched {
            Ok(data) => {
                let data = Arc::new(data);
                if self.cached + data.len() <= MAX_CACHED_BYTES {
                    self.cached += data.len();
                    self.by_url.insert(url.into(), Arc::clone(&data));
                }
                self.sources.insert(key, url.into());
                Ok(data)
            }
            Err(e) => {
                let same_source = self.sources.get(&key).is_none_or(|s| &**s == url);
                match shown {
                    Some(bytes) if same_source => {
                        self.sources.insert(key, url.into());
                        Ok(Arc::new(bytes.to_vec()))
                    }
                    _ => Err(e),
                }
            }
        }
    }
}

/// Whether a formula's result is the picture IMAGE produced while it was evaluated: the formula is
/// an IMAGE call, or passes one through (`IF`, `LET`, `IFERROR` and the like) and returns its alt
/// text. `=SUM(IMAGE(...))` or `=IMAGE(...)="x"` use the call's value, and show no picture.
pub(super) fn shows_picture(expr: &Expr, value: &Value, picture: &ImagePicture) -> bool {
    let mut e = expr;
    while let Expr::Paren(inner) = e {
        e = inner;
    }
    match e {
        Expr::Call(name, _) if name == "IMAGE" => true,
        Expr::Call(name, _) if matches!(name.as_str(), "IF" | "IFS" | "IFERROR" | "IFNA" | "LET" | "CHOOSE" | "SWITCH") => {
            matches!(value, Value::Text(t) if &**t == picture.alt.as_str())
        }
        _ => false,
    }
}
