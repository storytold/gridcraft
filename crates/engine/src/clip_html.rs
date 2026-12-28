//! Reading the HTML flavour of the system clipboard on paste.
//!
//! Spreadsheets put an HTML table on the clipboard next to the tab-separated text. The text holds
//! what each cell *shows* ("Rp10,000.00"), which en-US input parsing can't always turn back into a
//! number. The HTML of the common sources also carries the underlying number as a cell attribute:
//! `x:num="10000"` (Excel, Excel for the web) and `sdval="10000"` (LibreOffice Calc). Paste uses
//! it to keep such cells numeric (#257). Only the table structure, the cell text and these two
//! attributes are read; everything else in the markup is ignored.

/// Largest clipboard HTML we look at; past this the paste uses the plain text alone.
const MAX_HTML: usize = 16 * 1024 * 1024;
/// Widest `colspan` honoured (the sheet's column count).
const MAX_SPAN: usize = gridcraft_core::MAX_COLS as usize;
/// Tallest `rowspan` honoured (the sheet's row count).
const MAX_ROW_SPAN: usize = gridcraft_core::MAX_ROWS as usize;
/// Most cells, span placeholders included, one paste reads from the HTML. Past it the rest of the
/// table is ignored: the HTML only refines cells of the tab-separated text, which stays the source.
const MAX_HTML_CELLS: usize = 1_000_000;
/// Deepest nested `<table>` stack we materialize; deeper tables are skipped so hostile markup
/// cannot grow the frame stack without bound.
const MAX_TABLE_DEPTH: usize = 64;

/// One table cell: its visible text, the number the source recorded for it, if any, and whether
/// it is a header cell (`<th>`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct HtmlCell {
    pub text: String,
    pub num: Option<f64>,
    pub header: bool,
}

/// The cells of the first table in `html`, row by row, read no further than `max_rows` rows of
/// `max_cols` cells (the pasted text's shape, itself clamped to the sheet) and [`MAX_HTML_CELLS`]
/// in all. A cell spanning columns is followed by empty cells, and a column covered by a `rowspan`
/// from above holds an empty cell, so positions line up with the tab-separated text. A nested
/// table's rows become rows of their own, placed after the outer row that holds it and starting in
/// the first column; they get no `rowspan` padding, and outer rowspans count outer rows only.
/// Empty when there is no table.
pub(crate) fn table_cells(html: &str, max_rows: usize, max_cols: usize) -> Vec<Vec<HtmlCell>> {
    parse_table(html, max_rows, max_cols, None)
}

/// Clipboard metadata is bounded to each pasted row, including ragged rows. File imports
/// still use the rectangular reader, as they have no separate plain-text shape.
pub(crate) fn table_cells_for_rows(html: &str, row_widths: &[usize]) -> Vec<Vec<HtmlCell>> {
    let max_cols = row_widths.iter().copied().max().unwrap_or(0);
    parse_table(html, row_widths.len(), max_cols, Some(row_widths))
}

/// Parse the first table within the shared HTML and logical-cell work budgets.
/// Per-row widths limit retained metadata while spans keep their logical positions.
fn parse_table(html: &str, max_rows: usize, max_cols: usize, row_widths: Option<&[usize]>) -> Vec<Vec<HtmlCell>> {
    if html.len() > MAX_HTML {
        return Vec::new();
    }
    let mut frames: Vec<TableFrame> = Vec::new();
    let mut ignored_depth = 0usize;
    let mut rest = html;
    while !rest.is_empty() {
        if frames.len() == 1 && frames.first().is_some_and(|f| f.grid.full) {
            break;
        }
        let Some(lt) = rest.find('<') else {
            if ignored_depth == 0
                && let Some(cell) = frames.last_mut().and_then(|f| f.cell.as_mut()).filter(|c| c.collect_text)
            {
                cell.cell.text.push_str(rest);
            }
            break;
        };
        if ignored_depth == 0
            && let Some(cell) = frames.last_mut().and_then(|f| f.cell.as_mut()).filter(|c| c.collect_text)
        {
            cell.cell.text.push_str(rest.get(..lt).unwrap_or_default());
        }
        rest = rest.get(lt..).unwrap_or_default();
        if let Some(after) = rest.strip_prefix("<!--") {
            rest = after.find("-->").and_then(|e| after.get(e + 3..)).unwrap_or_default();
            continue;
        }
        let Some(gt) = tag_end(rest) else { break };
        let tag = rest.get(1..gt).unwrap_or_default();
        rest = rest.get(gt + 1..).unwrap_or_default();
        let closing = tag.starts_with('/');
        let body = tag.trim_start_matches('/');
        let name_end = body.find(|c: char| c.is_whitespace() || c == '/').unwrap_or(body.len());
        let name = body.get(..name_end).unwrap_or_default().to_ascii_lowercase();
        let attrs = body.get(name_end..).unwrap_or_default();
        if ignored_depth > 0 {
            match (name.as_str(), closing) {
                ("style" | "script", false) => {
                    rest = find_end_tag(rest, &name).and_then(|i| rest.get(i..)).unwrap_or_default();
                }
                ("table", false) => ignored_depth = ignored_depth.saturating_add(1),
                ("table", true) => ignored_depth -= 1,
                _ => {}
            }
            continue;
        }
        match (name.as_str(), closing) {
            ("style" | "script", false) => {
                // Raw text: skip to the closing tag.
                rest = find_end_tag(rest, &name).and_then(|i| rest.get(i..)).unwrap_or_default();
            }
            ("table", false) => {
                // Keep the host cell's text before and after the nested table apart.
                if let Some(cell) = frames.last_mut().and_then(|f| f.cell.as_mut()).filter(|c| c.collect_text) {
                    cell.cell.text.push(' ');
                }
                if frames.len() >= MAX_TABLE_DEPTH {
                    ignored_depth = 1;
                } else if let Some(parent) = frames.last_mut() {
                    // An open cell with no row yet will open one when it closes: reserve it.
                    let host_row = usize::from(parent.grid.rows.is_empty() && parent.cell.is_some());
                    let used_rows = parent.grid.rows.len().saturating_add(parent.pending_nested.len()).saturating_add(host_row);
                    let rem_rows = parent.grid.max_rows.saturating_sub(used_rows);
                    // Hold back what the open host cell still needs so the nested table can't drop it.
                    // Its row, column and the rowspans above can't change while it stays open, so the
                    // count is worked out once per host cell, not at every nested table. A full
                    // table drops its host cell anyway, so it reserves nothing and counts nothing.
                    let grid = &parent.grid;
                    let reserve = match parent.cell.as_mut() {
                        Some(c) if !grid.full => *c.reserve.get_or_insert_with(|| grid.cells_needed(c.colspan)),
                        _ => 0,
                    };
                    let budget = parent.grid.budget.saturating_sub(reserve);
                    // Nested rows follow the host row and any earlier nested tables.
                    let widths = grid.row_widths.map(|w| w.get(used_rows..).unwrap_or_default());
                    frames.push(TableFrame::new(rem_rows, max_cols, budget, widths));
                } else {
                    frames.push(TableFrame::new(max_rows, max_cols, MAX_HTML_CELLS, row_widths));
                }
            }
            ("table", true) => {
                let Some(frame) = frames.pop() else { continue };
                let rows = close_frame(frame, frames.last_mut());
                if frames.is_empty() && !rows.is_empty() {
                    return rows;
                }
            }
            ("tr", false) => {
                if let Some(frame) = frames.last_mut() {
                    frame.finish_cell();
                    frame.flush_nested();
                    frame.grid.start_row();
                }
            }
            ("td" | "th", false) => {
                if let Some(frame) = frames.last_mut() {
                    frame.finish_cell();
                    let num =
                        attr(attrs, "x:num").or_else(|| attr(attrs, "sdval")).and_then(|v| v.trim().parse::<f64>().ok()).filter(|n| n.is_finite());
                    let colspan = span(attrs, "colspan", MAX_SPAN);
                    let rowspan = span(attrs, "rowspan", MAX_ROW_SPAN);
                    frame.cell = Some(OpenCell {
                        collect_text: frame.grid.collect_text(),
                        cell: HtmlCell { text: String::new(), num, header: name == "th" },
                        colspan,
                        rowspan,
                        reserve: None,
                    });
                }
            }
            ("td" | "th", true) => {
                if let Some(frame) = frames.last_mut() {
                    frame.finish_cell();
                }
            }
            ("tr", true) => {
                // Nested rows wait for the next `<tr>` or the table's end, so a stray cell after
                // `</tr>` still joins this outer row.
                if let Some(frame) = frames.last_mut() {
                    frame.finish_cell();
                }
            }
            ("br", _) => {
                if let Some(cell) = frames.last_mut().and_then(|f| f.cell.as_mut()).filter(|c| c.collect_text) {
                    cell.cell.text.push(' ');
                }
            }
            _ => {}
        }
    }
    while let Some(frame) = frames.pop() {
        let rows = close_frame(frame, frames.last_mut());
        if frames.is_empty() {
            return rows;
        }
    }
    Vec::new()
}

/// Closes `frame` and either merges its rows into `parent.pending_nested` (charging its cell
/// budget against `parent`) or returns the finished outer-table rows.
fn close_frame(mut frame: TableFrame, parent: Option<&mut TableFrame>) -> Vec<Vec<HtmlCell>> {
    frame.finish_cell();
    frame.flush_nested();
    let used_budget = frame.initial_budget.saturating_sub(frame.grid.budget);
    if let Some(parent) = parent {
        parent.grid.budget = parent.grid.budget.saturating_sub(used_budget);
        if parent.grid.budget == 0 {
            parent.grid.full = true;
        }
        parent.pending_nested.extend(frame.grid.rows);
        Vec::new()
    } else {
        frame.grid.rows
    }
}

/// One open `<table>` on the parser stack, with its own open cell and any nested tables' rows
/// waiting to be placed after the current row finishes.
struct TableFrame<'a> {
    grid: Grid<'a>,
    cell: Option<OpenCell>,
    pending_nested: Vec<Vec<HtmlCell>>,
    initial_budget: usize,
}

impl<'a> TableFrame<'a> {
    fn new(max_rows: usize, max_cols: usize, max_budget: usize, row_widths: Option<&'a [usize]>) -> Self {
        let grid = Grid::new(max_rows, max_cols, max_budget, row_widths);
        let initial_budget = grid.budget;
        TableFrame { grid, cell: None, pending_nested: Vec::new(), initial_budget }
    }

    fn finish_cell(&mut self) {
        self.grid.finish(&mut self.cell);
    }

    fn flush_nested(&mut self) {
        // Rowspans are kept in outer-row numbers, so nothing needs shifting here.
        for mut row in self.pending_nested.drain(..) {
            if self.grid.rows.len() >= self.grid.max_rows {
                self.grid.full = true;
                break;
            }
            // A stray cell after a nested table can have inserted an implicit host row.
            if let Some(widths) = self.grid.row_widths {
                row.truncate(widths.get(self.grid.rows.len()).copied().unwrap_or_default());
            }
            self.grid.rows.push(row);
            self.grid.nested_rows = self.grid.nested_rows.saturating_add(1);
        }
    }
}

/// A `colspan`/`rowspan` attribute: at least 1, at most `max` (the sheet's extent), so a hostile
/// "999999999999" is clamped before anything is expanded.
fn span(attrs: &str, name: &str, max: usize) -> usize {
    attr(attrs, name).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1).clamp(1, max)
}

/// A cell whose closing tag hasn't been seen yet.
struct OpenCell {
    collect_text: bool,
    cell: HtmlCell,
    colspan: usize,
    rowspan: usize,
    /// Cells it will take when it closes ([`Grid::cells_needed`]), counted at its first nested table.
    reserve: Option<usize>,
}

/// The table being read, with its size limits.
struct Grid<'a> {
    row_widths: Option<&'a [usize]>,
    /// Logical column, including cells beyond this TSV row's width.
    column: usize,
    rows: Vec<Vec<HtmlCell>>,
    max_rows: usize,
    max_cols: usize,
    /// Cells still allowed before the table is cut short.
    budget: usize,
    /// Per column: the outer-row index (exclusive) down to which a `rowspan` from above covers it.
    /// Outer-row indexes don't count the rows nested tables inserted.
    covered_until: Vec<usize>,
    /// Rows from nested tables placed in `rows` so far.
    nested_rows: usize,
    /// The row or cell budget ran out: this table takes no more cells. Reading stops only when the
    /// outermost table is full; a full nested table is still read to its end.
    full: bool,
}

impl<'a> Grid<'a> {
    fn new(max_rows: usize, max_cols: usize, max_budget: usize, row_widths: Option<&'a [usize]>) -> Self {
        let max_rows = max_rows.min(MAX_ROW_SPAN);
        let max_cols = max_cols.min(MAX_SPAN);
        let budget = max_budget.min(MAX_HTML_CELLS).min(max_rows.saturating_mul(max_cols));
        Grid { rows: Vec::new(), max_rows, max_cols, budget, covered_until: Vec::new(), nested_rows: 0, full: false, row_widths, column: 0 }
    }

    /// Opens a new row, or marks the grid full when the pasted text has no more rows.
    fn start_row(&mut self) {
        if self.rows.len() >= self.max_rows {
            self.full = true;
        } else {
            self.rows.push(Vec::new());
            self.column = 0;
        }
    }

    /// Appends one cell to the current row; false when the row or the cell budget is used up.
    fn push(&mut self, cell: HtmlCell) -> bool {
        let keep = self.column < self.row_width();
        let Some(row) = self.rows.last_mut() else { return false };
        if self.column >= self.max_cols {
            return false;
        }
        let Some(left) = self.budget.checked_sub(1) else {
            self.full = true;
            return false;
        };
        self.budget = left;
        if keep {
            row.push(cell);
        }
        self.column += 1;
        true
    }

    /// Closes the open cell (if any) into the current row, decoding its text: first past the
    /// columns a `rowspan` above still covers, then the cell, then a placeholder per extra column.
    fn finish(&mut self, open: &mut Option<OpenCell>) {
        let Some(OpenCell { mut cell, colspan, rowspan, collect_text, .. }) = open.take() else { return };
        if self.full {
            // A rejected row's cells must not land in the last accepted row.
            return;
        }
        if self.rows.is_empty() {
            self.start_row();
        }
        let Some(r) = self.outer_row() else { return };
        while self.covered_until.get(self.col()).is_some_and(|&until| until > r) {
            if !self.push(HtmlCell::default()) {
                return;
            }
        }
        let start = self.col();
        if collect_text {
            cell.text = decode(&cell.text);
        }
        if !self.push(cell) {
            return;
        }
        for _ in 1..colspan {
            if !self.push(HtmlCell::default()) {
                break;
            }
        }
        if rowspan > 1 {
            let (end, until) = (self.col(), r.saturating_add(rowspan));
            if self.covered_until.len() < end {
                self.covered_until.resize(end, 0);
            }
            for u in self.covered_until.get_mut(start..end).into_iter().flatten() {
                *u = (*u).max(until);
            }
        }
    }

    /// The current row's index among outer rows (rows from nested tables not counted).
    fn outer_row(&self) -> Option<usize> {
        self.rows.len().checked_sub(1).map(|r| r.saturating_sub(self.nested_rows))
    }

    /// Cells an open cell of `colspan` columns will take when it closes: the columns a `rowspan`
    /// above still covers before it, then its own columns, no more than the row has left.
    fn cells_needed(&self, colspan: usize) -> usize {
        #[cfg(test)]
        RESERVE_SCANS.with(|n| n.set(n.get() + 1));
        let start = self.col();
        let r = self.outer_row().unwrap_or(0);
        let covered = self.covered_until.get(start..).unwrap_or_default().iter().take_while(|&&until| until > r).count();
        covered.saturating_add(colspan).min(self.max_cols.saturating_sub(start))
    }

    /// The column the next cell of the current row lands in.
    fn col(&self) -> usize {
        self.column
    }

    fn row_width(&self) -> usize {
        let row = self.rows.len().saturating_sub(1);
        self.row_widths.and_then(|widths| widths.get(row)).copied().unwrap_or(self.max_cols).min(self.max_cols)
    }

    /// Collect text only if the next uncovered column falls inside the pasted row.
    fn collect_text(&self) -> bool {
        if self.full {
            return false;
        }
        let row = self.outer_row().unwrap_or(0);
        let width = self.row_width();
        let mut column = self.column;
        while column < width && self.covered_until.get(column).is_some_and(|&until| until > row) {
            column += 1;
        }
        column < width
    }
}

/// Byte index of the `>` that closes the tag `rest` starts with; a `>` inside a quoted attribute
/// value (an inline `mso-number-format` condition such as `[>=1000]`) doesn't end it.
fn tag_end(rest: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (i, c) in rest.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '>') => return Some(i),
            _ => {}
        }
    }
    None
}

/// Case-insensitive ASCII search.
fn find_ci(hay: &str, needle: &str) -> Option<usize> {
    let (h, n) = (hay.as_bytes(), needle.as_bytes());
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    (0..=h.len() - n.len()).find(|&i| h.get(i..i + n.len()).is_some_and(|w| w.eq_ignore_ascii_case(n)))
}

/// Byte index of the end tag `</name>` in `hay`: the name must end there (whitespace, `/` or `>`
/// follows, or the input ends), so `</scripture>` does not end a `<script>`.
fn find_end_tag(hay: &str, name: &str) -> Option<usize> {
    let needle = format!("</{name}");
    let mut from = 0usize;
    while let Some(i) = hay.get(from..).and_then(|h| find_ci(h, &needle)) {
        let at = from.saturating_add(i);
        let after = at.saturating_add(needle.len());
        match hay.as_bytes().get(after) {
            None => return Some(at),
            Some(b) if b.is_ascii_whitespace() || *b == b'/' || *b == b'>' => return Some(at),
            Some(_) => from = after,
        }
    }
    None
}

/// The value of attribute `name` in a tag's attribute text (quoted or bare). A bare attribute
/// without `=` has no value.
fn attr<'a>(attrs: &'a str, name: &str) -> Option<&'a str> {
    let mut s = attrs;
    loop {
        s = s.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
        if s.is_empty() {
            return None;
        }
        let key_end = s.find(|c: char| c.is_whitespace() || c == '=' || c == '/').unwrap_or(s.len());
        let key = s.get(..key_end).unwrap_or_default();
        s = s.get(key_end..).unwrap_or_default().trim_start();
        let mut value = None;
        if let Some(after) = s.strip_prefix('=') {
            let after = after.trim_start();
            let (v, next) = match after.chars().next() {
                Some(q @ ('"' | '\'')) => {
                    let inner = after.get(1..).unwrap_or_default();
                    let end = inner.find(q).unwrap_or(inner.len());
                    (inner.get(..end).unwrap_or_default(), inner.get(end + 1..).unwrap_or_default())
                }
                _ => {
                    let end = after.find(char::is_whitespace).unwrap_or(after.len());
                    (after.get(..end).unwrap_or_default(), after.get(end..).unwrap_or_default())
                }
            };
            value = Some(v);
            s = next;
        }
        if key.eq_ignore_ascii_case(name) {
            return value;
        }
        if key.is_empty() && value.is_none() {
            // Stray character (e.g. a lone '='): skip it so the loop always advances.
            let mut chars = s.chars();
            chars.next();
            s = chars.as_str();
        }
    }
}

/// Entities are at most `&` + 8 chars + `;` (a decimal code point at most 7 digits deep), so
/// the semicolon is only looked for in the first 12 bytes — and `unwrap_or(rest)` never falls
/// back to scanning the remainder of the text either (that turn re-scans per `&`, quadratic
/// when a paste holds many bare `&`).
const ENTITY_WINDOW: usize = 12;

/// HTML text to plain text: entities decoded, whitespace runs (and `<br>`) collapsed to one
/// space, trimmed. The text only serves to match a cell with the tab-separated text.
fn decode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(rest.get(..amp).unwrap_or_default());
        rest = rest.get(amp..).unwrap_or_default();
        // `.min(len)` (not an `unwrap_or(rest)`) — a `get(..12)` that fails on a multibyte
        // boundary used to fall back to the complete suffix, re-scanning per '&'.
        let semi = rest.get(..ENTITY_WINDOW.min(rest.len())).and_then(|w| w.find(';'));
        let entity = semi.and_then(|e| rest.get(1..e));
        let ch = entity.and_then(|e| match e {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            _ => {
                let n = e
                    .strip_prefix("#x")
                    .or_else(|| e.strip_prefix("#X"))
                    .map(|h| u32::from_str_radix(h, 16))
                    .or_else(|| e.strip_prefix('#').map(str::parse::<u32>));
                n.and_then(Result::ok).and_then(char::from_u32)
            }
        });
        match (ch, semi) {
            (Some(c), Some(e)) => {
                out.push(c);
                rest = rest.get(e + 1..).unwrap_or_default();
            }
            _ => {
                out.push('&');
                rest = rest.get(1..).unwrap_or_default();
            }
        }
    }
    out.push_str(rest);
    let mut text = String::with_capacity(out.len());
    let mut space = false;
    for c in out.chars() {
        if c.is_whitespace() && c != '\u{a0}' {
            space = true;
            continue;
        }
        if space && !text.is_empty() {
            text.push(' ');
        }
        space = false;
        text.push(c);
    }
    text
}

/// Same-looking text: non-breaking spaces as spaces, whitespace runs collapsed, trimmed.
pub(crate) fn normalized(s: &str) -> String {
    s.replace('\u{a0}', " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A number format that shows `n` exactly as `shown` ("Rp10,000.00" for 10000 →
/// `"Rp"#,##0.00`), inferred from the text around the digits. `None` unless the format renders
/// `shown` back character for character.
pub(crate) fn format_for(shown: &str, n: f64) -> Option<String> {
    let shown = normalized(shown);
    let start = shown.find(|c: char| c.is_ascii_digit())?;
    let end = shown.rfind(|c: char| c.is_ascii_digit()).map(|i| i + 1)?;
    let core = shown.get(start..end)?;
    let mut prefix = shown.get(..start)?.to_string();
    let suffix = shown.get(end..)?;
    if core.chars().any(|c| !(c.is_ascii_digit() || c == ',' || c == '.')) {
        return None;
    }
    if n < 0.0 {
        // A one-section format shows the minus sign itself, in front of everything.
        prefix = prefix.strip_prefix('-')?.to_string();
    }
    let decimals = core.split_once('.').map_or(0, |(_, f)| f.len());
    let mut code = String::new();
    let quote = |s: &str| if s.is_empty() { String::new() } else { format!("\"{}\"", s.replace('"', "")) };
    code.push_str(&quote(&prefix));
    code.push_str(if core.contains(',') { "#,##0" } else { "0" });
    if decimals > 0 {
        code.push('.');
        code.push_str(&"0".repeat(decimals.min(30)));
    }
    code.push_str(&quote(suffix));
    let rendered = gridcraft_numfmt::text_function(&gridcraft_core::Value::number(n), &code, gridcraft_core::date::DateSystem::D1900).ok()?;
    (normalized(&rendered) == shown).then_some(code)
}

// How many times this thread counted a host cell's reserve; tests assert it to catch a rescan.
#[cfg(test)]
thread_local! {
    static RESERVE_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_excel_and_libreoffice_cell_values() {
        let excel = r#"<html><head><style>td{mso-number-format:General}</style></head><body><table>
            <!--StartFragment--><tr height=20><td class=xl65 x:num="10000">Rp10,000.00</td><td x:str>Name</td></tr>
            <tr><td colspan=2 x:num="2.5">2.50 &amp; up</td><td>x</td></tr><!--EndFragment--></table></body></html>"#;
        let rows = table_cells(excel, 2, 3);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][0], HtmlCell { text: "Rp10,000.00".into(), num: Some(10000.0), ..HtmlCell::default() });
        assert_eq!(rows[0][1], HtmlCell { text: "Name".into(), num: None, ..HtmlCell::default() });
        assert_eq!(rows[1].len(), 3, "colspan keeps the next cell in its column");
        assert_eq!(rows[1][0].text, "2.50 & up");
        assert_eq!(rows[1][2].text, "x");

        let calc = r#"<table cellspacing="0" border="0"><colgroup width="85"></colgroup><tr>
            <td height="17" align="right" sdval="10000" sdnum="1033;0;[$Rp-421]#,##0.00"><font face="Liberation Sans">Rp10,000.00</font></td></tr></table>"#;
        assert_eq!(table_cells(calc, 1, 1), vec![vec![HtmlCell { text: "Rp10,000.00".into(), num: Some(10000.0), ..HtmlCell::default() }]]);

        let quoted_gt = r#"<table><tr><td style='mso-number-format:"\[>=1000\]0"' x:num="1500">1500</td></tr></table>"#;
        assert_eq!(table_cells(quoted_gt, 1, 1), vec![vec![HtmlCell { text: "1500".into(), num: Some(1500.0), ..HtmlCell::default() }]]);
    }

    #[test]
    fn entities_recognized_only_within_the_twelve_byte_window() {
        // The window never scans the rest of the text for a semicolon: a bare '&' followed by
        // long plain text stays a bare '&', and one '&' after another is linear.
        assert_eq!(decode("a&amplifier; b"), "a&amplifier; b");
        assert_eq!(decode("&ampampampampAMP;"), "&ampampampampAMP;");
        // Inside the window the usual forms still decode, and a trailing bare '&' too.
        assert_eq!(decode("&#38;"), "&");
        assert_eq!(decode("&#x266A;"), "\u{266A}");
        assert_eq!(decode("a&amp;b&nbsp;c"), "a&b\u{a0}c");
        assert_eq!(decode("amp&"), "amp&");
    }

    #[test]
    fn hostile_markup_does_not_panic() {
        for html in [
            "",
            "<",
            "<td",
            "<table><td x:num=>",
            "<table><tr><td colspan=999999999>a",
            "&#xFFFFFFFF;&",
            "<table><td x:num='1e999'>1</td>",
            "<!--",
            "<style>",
            "<table><table><td>",
        ] {
            let _ = table_cells(html, MAX_ROW_SPAN, MAX_SPAN);
        }
        assert_eq!(table_cells("<table><td x:num='1e999'>1</td></table>", 1, 1)[0][0].num, None);
        assert!(table_cells("<table><tr><td colspan=999999999>a</td></tr></table>", 1, usize::MAX)[0].len() <= MAX_SPAN);
        let deep = format!("{}<tr><td>deep</td></tr>{}", "<table>".repeat(100), "</table>".repeat(100));
        assert!(table_cells(&format!("<table><tr><td>outer{}after</td></tr></table>", deep), 10, 10)[0][0].text.contains("outer"));
    }

    #[test]
    fn huge_spans_stay_within_the_cell_budget() {
        // #2171: 100,000 rows of `colspan=16384` once expanded to ~1.6 billion cells (OOM). Even
        // with the sheet's full extent as the limit, at most MAX_HTML_CELLS are materialized.
        let row = "<tr><td colspan=16384 rowspan=99999999999 x:num='1'>1</td><td colspan=4294967296>2</td></tr>";
        let html = format!("<table>{}</table>", row.repeat(100_000));
        let rows = table_cells(&html, usize::MAX, usize::MAX);
        let cells: usize = rows.iter().map(Vec::len).sum();
        assert!(cells <= MAX_HTML_CELLS, "{cells} cells");
        assert!(rows.iter().all(|r| r.len() <= MAX_SPAN));
        assert_eq!(rows[0].len(), MAX_SPAN, "the first span fills the sheet's width");
        assert_eq!(rows[0][0], HtmlCell { text: "1".into(), num: Some(1.0), ..HtmlCell::default() });

        // Bounded by the pasted text's shape, the same markup yields just that shape.
        let rows = table_cells(&html, 3, 2);
        assert_eq!(rows.iter().map(Vec::len).collect::<Vec<_>>(), [2, 2, 2]);
        assert_eq!(rows[0][0].num, Some(1.0));
        assert!(table_cells(&html, 0, 5).is_empty());
        assert!(table_cells(&html, 4, 0).iter().all(Vec::is_empty));
    }

    #[test]
    fn rowspan_keeps_later_rows_in_their_columns() {
        // A merged A1:A2 is one `rowspan=2` cell; row 2 omits it, and its text has an empty field there.
        let html = r#"<table><tr><td rowspan=2 colspan=2>Merged</td><td x:num="1">1</td></tr>
            <tr><td x:num="2">2</td></tr><tr><td x:num="3">3</td><td>c</td></tr></table>"#;
        let rows = table_cells(html, 3, 3);
        assert_eq!(rows.iter().map(Vec::len).collect::<Vec<_>>(), [3, 3, 2]);
        assert_eq!(rows[0][2].num, Some(1.0));
        assert_eq!((rows[1][0].clone(), rows[1][1].clone()), (HtmlCell::default(), HtmlCell::default()));
        assert_eq!(rows[1][2].num, Some(2.0));
        assert_eq!(rows[2][0].num, Some(3.0), "the span ends after its second row");
    }

    fn texts(rows: &[Vec<HtmlCell>]) -> Vec<Vec<&str>> {
        rows.iter().map(|r| r.iter().map(|c| c.text.as_str()).collect()).collect()
    }

    #[test]
    fn a_full_nested_table_drops_the_rejected_rows_cells() {
        // The 2x2 outer table leaves the nested table one row: its second row must not be
        // appended to the first.
        let html = "<table><tr><td>A<table><tr><td>X</td></tr><tr><td>Y</td></tr></table></td></tr></table>";
        assert_eq!(texts(&table_cells(html, 2, 2)), [vec!["A"], vec!["X"]]);
    }

    #[test]
    fn a_nested_table_leaves_room_for_its_implicit_host_row() {
        // `<td>A` with no `<tr>` still opens a row of its own when it closes.
        let html = "<table><td>A<table><tr><td>X</td></tr><tr><td>Y</td><td>Z</td></tr></table></td><td>B</td></table>";
        assert_eq!(texts(&table_cells(html, 2, 2)), [vec!["A", "B"], vec!["X"]]);
    }

    #[test]
    fn raw_text_ends_only_at_its_own_end_tag() {
        let html = r#"<table><tr><td>a<script>s="</scripture><td>bad</td>"</script></td><td>b</td></tr></table>"#;
        assert_eq!(texts(&table_cells(html, 1, 3)), [vec!["a", "b"]]);

        // Inside a table too deep to read, a `</table>` in the script text doesn't end the skip.
        let skipped = r#"<table><script>s="</scripture></table>"</script></table>"#;
        let deep = format!("{}{skipped}{}", "<table>".repeat(MAX_TABLE_DEPTH - 1), "</table>".repeat(MAX_TABLE_DEPTH - 1));
        let html = format!("<table><tr><td>A{deep}</td><td>B</td></tr><tr><td>C</td></tr></table>");
        assert_eq!(texts(&table_cells(&html, 2, 2)), [vec!["A", "B"], vec!["C"]]);
    }

    #[test]
    fn nested_rows_shift_only_rowspans_that_continue() {
        // A continuing rowspan moves below the nested row and still covers the next outer row.
        let html = "<table><tr><td rowspan=2>M</td><td>A<table><tr><td>X</td></tr></table></td></tr><tr><td>B</td></tr></table>";
        assert_eq!(texts(&table_cells(html, 3, 2)), [vec!["M", "A"], vec!["X"], vec!["", "B"]]);

        // An expired sheet-width rowspan has nothing to move: later nested rows skip the scan.
        let row = "<tr><td>o<table><tr><td>n</td></tr></table></td></tr>";
        let html = format!("<table><tr><td colspan=16384 rowspan=2>W</td></tr><tr><td>c</td></tr>{}</table>", row.repeat(50_000));
        let rows = table_cells(&html, usize::MAX, usize::MAX);
        assert_eq!(rows.len(), 2 + 100_000);
        assert_eq!(rows[1].len(), MAX_SPAN, "the span covers its second row");
        assert_eq!((texts(&rows[2..3]), texts(&rows[rows.len() - 1..])), (vec![vec!["o"]], vec![vec!["n"]]));
    }

    #[test]
    fn nested_rows_under_an_open_sheet_wide_rowspan_need_no_rescan() {
        // Spans count outer rows only, so each nested row costs the same while one stays open.
        let html = format!("<table><tr><td colspan=16384 rowspan=1048576>W</td></tr>{}</table>", "<tr><table><tr></table>".repeat(100_000));
        let rows = table_cells(&html, usize::MAX, usize::MAX);
        assert_eq!(rows.len(), 1 + 200_000);
        assert_eq!(rows[0][0].text, "W");
    }

    #[test]
    fn nested_tables_in_one_open_host_cell_count_its_reserve_once() {
        // The host cell sits past 16,383 covered columns; empty nested tables use no budget, so
        // only the cached reserve keeps this from rescanning the coverage at every table.
        let html =
            format!("<table><tr><td colspan=16383 rowspan=1048576>W</td></tr><tr><td>H{}</td></tr></table>", "<table><tr></table>".repeat(100_000));
        RESERVE_SCANS.with(|n| n.set(0));
        let rows = table_cells(&html, usize::MAX, usize::MAX);
        assert_eq!(RESERVE_SCANS.with(|n| n.get()), 1, "one host cell, one count");
        assert_eq!(rows.len(), 2 + 100_000);
        assert_eq!(rows[1].len(), 16_384);
        assert_eq!(rows[1][16_383].text.trim(), "H");
    }

    #[test]
    fn nested_tables_in_a_full_table_need_no_reserve_scan() {
        // The inner table spends its budget on a sheet-wide rowspan, then goes on reading: its host
        // cells are dropped, so none of the nested tables below them may rescan the coverage.
        let filler = "<tr><td>x</td></tr>".repeat(70);
        let hosts = "<tr><td>H<table></table></td></tr>".repeat(100_000);
        let html = format!("<table><tr><td>O<table><tr><td colspan=16384 rowspan=1048576>W</td></tr>{filler}{hosts}</table></td></tr></table>");
        RESERVE_SCANS.with(|n| n.set(0));
        let rows = table_cells(&html, usize::MAX, usize::MAX);
        assert_eq!(RESERVE_SCANS.with(|n| n.get()), 1, "only the open outer host cell counts a reserve; the full table's host cells count none");
        assert_eq!(rows[0][0].text, "O");
        assert_eq!(rows[1][0].text, "W");
        assert!(rows.iter().map(Vec::len).sum::<usize>() <= MAX_HTML_CELLS);
    }

    #[test]
    fn a_nested_table_leaves_budget_for_its_host_cell() {
        let nested = "<tr><td colspan=16384>n</td></tr>".repeat(62);
        let html = format!("<table><tr><td>first</td></tr><tr><td>HOST<table>{nested}</table></td></tr></table>");
        let rows = table_cells(&html, usize::MAX, usize::MAX);
        assert_eq!(texts(&rows[..2]), [vec!["first"], vec!["HOST"]]);
        assert_eq!(rows[2][0].text, "n");
        assert!(rows.iter().map(Vec::len).sum::<usize>() <= MAX_HTML_CELLS);
    }

    #[test]
    fn text_around_a_nested_table_stays_apart() {
        let html = "<table><tr><td>Total<table><tr><td>X</td></tr></table>100</td></tr></table>";
        assert_eq!(texts(&table_cells(html, 2, 2)), [vec!["Total 100"], vec!["X"]]);
    }

    #[test]
    fn a_cell_after_a_row_end_stays_in_the_outer_row() {
        let html = "<table><tr><td>A<table><tr><td>X</td></tr></table></td></tr><td>B</td></table>";
        assert_eq!(texts(&table_cells(html, 2, 2)), [vec!["A", "B"], vec!["X"]]);
    }

    #[test]
    fn infers_a_format_that_shows_the_same_text() {
        assert_eq!(format_for("Rp10,000.00", 10000.0).as_deref(), Some("\"Rp\"#,##0.00"));
        assert_eq!(format_for("1 234 kr", 1234.0), None, "space grouping is not reproduced");
        assert_eq!(format_for("10.000,00 €", 10000.0), None, "comma decimals don't render back in en-US");
        assert_eq!(format_for("-Rp5", -5.0).as_deref(), Some("\"Rp\"0"));
        assert_eq!(format_for("12 EUR", 12.0).as_deref(), Some("0\" EUR\""));
    }
}

#[cfg(test)]
mod shape_tests {
    use super::*;

    /// Ragged TSV widths bound both cell metadata and colspan placeholders.
    #[test]
    fn ragged_rows_never_materialize_extra_html_cells() {
        let html = "<table><tr><td colspan=16384>one</td></tr><tr><td>two</td><td>unused &amp;</td></tr><tr><td>unused row</td></tr></table>";
        let rows = table_cells_for_rows(html, &[2, 1]);
        assert_eq!(rows.iter().map(Vec::len).collect::<Vec<_>>(), [2, 1]);
        assert_eq!(rows[1][0].text, "two");
        assert!(table_cells_for_rows(html, &[]).is_empty());
    }

    /// A span omitted from a short row still occupies its logical columns below.
    #[test]
    fn a_rowspan_outside_a_short_row_still_aligns_the_next_row() {
        let html = "<table><tr><td>a</td><td rowspan=2>hidden</td></tr><tr><td>b</td><td x:num='3'>3</td></tr></table>";
        let rows = table_cells_for_rows(html, &[1, 3]);
        assert_eq!(rows.iter().map(Vec::len).collect::<Vec<_>>(), [1, 3]);
        assert_eq!(rows[1][1], HtmlCell::default());
        assert_eq!(rows[1][2].num, Some(3.0));
    }

    #[test]
    fn nested_tables_follow_tsv_widths_while_rowspans_count_outer_rows() {
        let html = "<table><td>host</td><td rowspan=2>unused<table><tr><td>a</td><td>b</td></tr></table>\
                    <table><tr><th>c</th><td>unused</td></tr></table></td>\
                    <tr><td>d</td><td x:num='3'>3</td></tr></table>";
        let rows = table_cells_for_rows(html, &[1, 2, 1, 3]);
        assert_eq!(rows.iter().map(Vec::len).collect::<Vec<_>>(), [1, 2, 1, 3]);
        assert_eq!(rows[1][1].text, "b");
        assert!(rows[2][0].header);
        assert_eq!(rows[3][1], HtmlCell::default());
        assert_eq!(rows[3][2].num, Some(3.0));
    }
}
