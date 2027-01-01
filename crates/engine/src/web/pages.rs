//! The tables of a web page, for Data › From Web.
//!
//! The clipboard reader ([`crate::clip_html`]) reads the first table of pasted HTML; this reads
//! every table of a page with the same grid, spans and limits. A table inside a cell is a table of
//! its own, as pages lay out data tables inside others.

use craft_html::{Lexer, Limits, Options, Tag, Token};
use gridcraft_core::{MAX_COLS, MAX_ROWS, MAX_TEXT_CHARS};

use super::read::{LONG_NAME, LONG_TEXT, MAX_NAME_CHARS};
use crate::clip_html::{Filled, Grid, HtmlCell, MAX_ROW_SPAN, MAX_SPAN, OpenCell, normalized};

/// Most cells the tables of one page hold together, span placeholders included. A table past it
/// is cut short, and so not read.
const MAX_PAGE_CELLS: usize = 1_000_000;
/// Deepest nested table read; deeper ones are skipped.
const MAX_DEPTH: usize = 8;
/// Most tables looked at on one page.
const MAX_TABLES: usize = 1_000;
/// Most attributes read of one tag. A table with a longer one isn't read: what was left out could
/// have hidden a text or widened a cell.
const MAX_ATTRS: usize = 1_000;

/// One table of a page.
pub(super) struct PageTable {
    /// Its `id`, else `Table N`, where N counts the page's tables in the order they start.
    pub name: String,
    /// Which of the page's tables with that name this is, from 0.
    pub occurrence: u32,
    grid: Grid,
    /// Its closing tag was read and no limit left a row or cell out.
    pub whole: bool,
    /// It holds characters that couldn't be read.
    pub garbled: bool,
}

/// A table whose closing tag has not been read.
struct Open {
    /// Its place among the page's tables, from 0.
    order: usize,
    id: Option<String>,
    grid: Grid,
    cell: Option<OpenCell>,
    /// The element whose text the page hides (`hidden`, `display:none`), and how many of its name are open.
    hidden: Option<(String, u32)>,
    initial: usize,
}

impl Open {
    fn close(mut self, whole: bool) -> (usize, Option<String>, Grid, bool) {
        self.grid.finish(&mut self.cell);
        let whole = whole && !self.grid.full && !self.grid.cut;
        (self.order, self.id, self.grid, whole)
    }

    /// Adds text to the open cell, unless the page hides it.
    fn push(&mut self, text: &str) {
        if self.hidden.is_none()
            && let Some(cell) = self.cell.as_mut()
        {
            cell.cell.text.push_str(text);
        }
    }

    /// Follows the element the page hides inside a cell, such as a key it sorts the column by.
    fn hide(&mut self, tag: &Tag) {
        match &mut self.hidden {
            Some((hidden, depth)) if *hidden == tag.name => *depth = depth.saturating_add(1),
            Some(_) => {}
            None => {
                let style = || tag.attr("style").map(|s| s.replace(char::is_whitespace, "").to_ascii_lowercase());
                if self.cell.is_some() && (tag.has("hidden") || style().is_some_and(|s| s.contains("display:none"))) {
                    self.hidden = Some((tag.name.clone(), 1));
                }
            }
        }
    }

    /// Follows an end tag: text shows again once every element of the hidden one's name is closed.
    fn unhide(&mut self, name: &str) {
        if let Some((_, depth)) = self.hidden.as_mut().filter(|(hidden, _)| hidden == name) {
            *depth = depth.saturating_sub(1);
            self.hidden.take_if(|(_, depth)| *depth == 0);
        }
    }
}

/// Blocks, which separate the words before and after them.
fn separates(name: &str) -> bool {
    matches!(name, "p" | "div" | "li")
}

/// The tables of `html` that have cells, in the order they start.
pub(super) fn tables(html: &str) -> Vec<PageTable> {
    let mut open: Vec<Open> = Vec::new();
    let mut done = Vec::new();
    let (mut started, mut skipped, mut left) = (0usize, 0usize, MAX_PAGE_CELLS);
    // What a `template` holds isn't on the page, nor is what one inside it holds.
    let mut templates = 0usize;
    let limits = Limits { max_attrs: MAX_ATTRS, ..Limits::DEFAULT };
    let mut lexer = Lexer::with(html, Options { limits, drop: &["script", "style"], ..Options::default() });
    while let Some(token) = lexer.next() {
        match token {
            Token::Start(tag) if tag.name == "template" => templates += 1,
            Token::End(name) if name == "template" => templates = templates.saturating_sub(1),
            _ if templates > 0 => {}
            Token::Text(text) => {
                if skipped == 0
                    && let Some(t) = open.last_mut()
                {
                    t.push(text);
                }
            }
            Token::Start(tag) if tag.name == "table" => {
                started += 1;
                if skipped > 0 || open.len() >= MAX_DEPTH || started > MAX_TABLES {
                    skipped += 1;
                    continue;
                }
                // The host cell's text before and after the table inside it stays apart.
                if let Some(t) = open.last_mut() {
                    t.push(" ");
                }
                // A table inside another takes from what the outer one has left, so a page's
                // tables together stay inside its limit.
                let mut grid = Grid::new(MAX_ROWS as usize, MAX_COLS as usize, open.last().map_or(left, |t| t.grid.budget));
                grid.filled = Some(Default::default());
                grid.cut = tag.attrs.len() >= MAX_ATTRS;
                open.push(Open { order: started - 1, id: tag.attr("id"), initial: grid.budget, grid, cell: None, hidden: None });
            }
            Token::End(name) if name == "table" => {
                if skipped > 0 {
                    skipped -= 1;
                    continue;
                }
                let Some(t) = open.pop() else { continue };
                let initial = t.initial;
                // A page that broke off inside the closing tag may have lost what came before it.
                let closed = t.close(html.as_bytes().get(..lexer.pos()).is_some_and(|read| read.ends_with(b">")));
                let used = initial.saturating_sub(closed.2.budget);
                match open.last_mut() {
                    Some(outer) => {
                        outer.grid.budget = outer.grid.budget.saturating_sub(used);
                        outer.grid.full |= outer.grid.budget == 0;
                    }
                    None => left = left.saturating_sub(used),
                }
                done.push(closed);
            }
            _ if skipped > 0 => {}
            Token::Start(tag) => {
                let Some(t) = open.last_mut() else { continue };
                t.grid.cut |= tag.attrs.len() >= MAX_ATTRS;
                match tag.name.as_str() {
                    "tr" | "td" | "th" => {
                        t.grid.finish(&mut t.cell);
                        t.hidden = None;
                        if tag.name == "tr" {
                            t.grid.start_row();
                            continue;
                        }
                        let span = |name, max| tag.attr(name).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1).clamp(1, max);
                        let cell = HtmlCell { header: tag.name == "th", ..Default::default() };
                        let (colspan, rowspan) = (span("colspan", MAX_SPAN), span("rowspan", MAX_ROW_SPAN));
                        t.cell = Some(OpenCell { cell, colspan, rowspan, reserve: None });
                    }
                    // These hold no text and have no end tag.
                    "br" => t.push(" "),
                    "img" | "input" | "wbr" | "hr" => {}
                    name => {
                        if separates(name) {
                            t.push(" ");
                        }
                        t.hide(&tag);
                    }
                }
            }
            Token::End(name) => {
                let Some(t) = open.last_mut() else { continue };
                match name.as_str() {
                    "tr" | "td" | "th" => t.grid.finish(&mut t.cell),
                    name => {
                        if separates(name) {
                            t.push(" ");
                        }
                        t.unhide(name);
                    }
                }
            }
        }
    }
    done.extend(open.into_iter().map(|t| t.close(false)));
    done.sort_unstable_by_key(|t| t.0);
    let mut seen: std::collections::HashMap<String, u32> = Default::default();
    done.into_iter()
        .map(|(order, id, grid, whole)| {
            let name = id.filter(|id| gridcraft_model::WebConnection::is_name(id)).unwrap_or_else(|| format!("Table {}", order + 1));
            let count = seen.entry(name.clone()).or_default();
            let occurrence = *count;
            *count += 1;
            PageTable { name, occurrence, grid, whole, garbled: false }
        })
        .filter(|t| t.grid.rows.iter().any(|r| r.iter().any(|c| c.text.chars().any(|c| !c.is_whitespace()))))
        .collect()
}

impl PageTable {
    /// The cell the markup gives at `r`, `c`; `None` where a span fills in or the row is shorter.
    fn cell(&self, r: usize, c: usize) -> Option<&HtmlCell> {
        self.grid.rows.get(r)?.get(c).filter(|_| self.filled(r, c).is_none())
    }

    fn filled(&self, r: usize, c: usize) -> Option<Filled> {
        self.grid.filled.as_ref()?.get(&(r, c)).copied()
    }

    /// The text of a cell on one line, blank where there is none.
    fn text(&self, r: usize, c: usize) -> String {
        self.cell(r, c).map(|x| normalized(&x.text)).unwrap_or_default()
    }

    /// Whether any of its text holds `c`.
    pub fn holds(&self, c: char) -> bool {
        self.grid.rows.iter().any(|r| r.iter().any(|x| x.text.contains(c)))
    }

    /// The columns from the first to the last that holds anything.
    fn kept(&self) -> Option<std::ops::RangeInclusive<usize>> {
        let mut kept: Option<(usize, usize)> = None;
        for (r, row) in self.grid.rows.iter().enumerate() {
            for c in 0..row.len() {
                if kept.is_none_or(|(first, last)| c < first || c > last) && !self.text(r, c).is_empty() {
                    kept = Some(kept.map_or((c, c), |(first, last)| (first.min(c), last.max(c))));
                }
            }
        }
        kept.map(|(first, last)| first..=last)
    }

    /// How many cells [`PageTable::data`] makes of it, every row as wide as the widest.
    pub fn cells(&self) -> usize {
        self.kept().map_or(0, |kept| kept.count().saturating_mul(self.grid.rows.len()))
    }

    /// Its column names and data rows, every row as wide as the names, as the page shows them; or
    /// why a worksheet can't take them.
    ///
    /// Columns that are empty in every row at either edge are left out. The first row names the
    /// columns, or the first two when both hold only header cells (`<th>`; one with
    /// blank data cells after it names a row instead): a column is then named
    /// by the first row's cell a `rowspan` carries down, or by its own cell under the group a
    /// `colspan` widens over it, the group on a line of its own. So two columns called `1 USD`
    /// under different groups stay apart, and a group that moves shows up as another name.
    pub fn data(&self) -> Result<(Vec<String>, Vec<Vec<String>>), &'static str> {
        let rows = &self.grid.rows;
        let too_long = |x: &HtmlCell| x.text.len() > MAX_TEXT_CHARS && x.text.encode_utf16().count() > MAX_TEXT_CHARS;
        if rows.iter().flatten().any(too_long) {
            return Err(LONG_TEXT);
        }
        let kept = self.kept().ok_or("the page's table is blank")?;
        let heading = |r: usize| {
            kept.clone().all(|c| self.cell(r, c).is_none_or(|x| x.header) || self.text(r, c).is_empty())
                && kept.clone().any(|c| self.cell(r, c).is_some_and(|x| x.header) && !self.text(r, c).is_empty())
        };
        // Blank data cells before the first heading are the table's corner; after it, they are data.
        let named = |c: &usize| self.cell(1, *c).is_some_and(|x| x.header) && !self.text(1, *c).is_empty();
        let columns = kept.clone().skip_while(|c| !named(c)).all(|c| self.cell(1, c).is_none_or(|x| x.header));
        let head_rows = if rows.len() > 2 && heading(0) && heading(1) && columns { 2 } else { 1 };
        let (mut names, mut group) = (Vec::new(), String::new());
        for c in 0..=*kept.end() {
            if self.filled(0, c) != Some(Filled::Beside) {
                group = self.text(0, c);
                // Before it is repeated for every column under it.
                if group.chars().count() > MAX_NAME_CHARS {
                    return Err(LONG_NAME);
                }
            }
            if c < *kept.start() {
                continue;
            }
            names.push(if head_rows == 1 || self.filled(1, c) == Some(Filled::Below) {
                self.text(0, c)
            } else {
                match self.text(1, c) {
                    name if group.is_empty() || name.is_empty() => format!("{group}{name}"),
                    name => format!("{group}\n{name}"),
                }
            });
        }
        let data = (head_rows..rows.len()).map(|r| kept.clone().map(|c| self.text(r, c)).collect()).collect();
        Ok((names, data))
    }
}
