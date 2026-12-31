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
                && let Some(cell) = frames.last_mut().and_then(|f| f.cell.as_mut())
            {
                cell.cell.text.push_str(rest);
            }
            break;
        };
        if ignored_depth == 0
            && let Some(cell) = frames.last_mut().and_then(|f| f.cell.as_mut())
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
                if let Some(cell) = frames.last_mut().and_then(|f| f.cell.as_mut()) {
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
                    frames.push(TableFrame::new(rem_rows, max_cols, budget));
                } else {
                    frames.push(TableFrame::new(max_rows, max_cols, MAX_HTML_CELLS));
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
                    frame.grid.blank_rows = xl_row_span(attrs) - 1;
                }
            }
            ("td" | "th", false) => {
                if let Some(frame) = frames.last_mut() {
                    frame.finish_cell();
                    let num =
                        attr(attrs, "x:num").or_else(|| attr(attrs, "sdval")).and_then(|v| v.trim().parse::<f64>().ok()).filter(|n| n.is_finite());
                    let colspan = span(attrs, "colspan", MAX_SPAN);
                    let rowspan = span(attrs, "rowspan", MAX_ROW_SPAN);
                    frame.cell =
                        Some(OpenCell { cell: HtmlCell { text: String::new(), num, header: name == "th" }, colspan, rowspan, reserve: None });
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
                if let Some(cell) = frames.last_mut().and_then(|f| f.cell.as_mut()) {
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
    // A `<tr>` styled `mso-xlrowspan` also stands for its blank rows when it is the last row.
    frame.grid.open_blank_rows();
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
struct TableFrame {
    grid: Grid,
    cell: Option<OpenCell>,
    pending_nested: Vec<Vec<HtmlCell>>,
    initial_budget: usize,
}

impl TableFrame {
    fn new(max_rows: usize, max_cols: usize, max_budget: usize) -> Self {
        let grid = Grid::new(max_rows, max_cols, max_budget);
        let initial_budget = grid.budget;
        TableFrame { grid, cell: None, pending_nested: Vec::new(), initial_budget }
    }

    fn finish_cell(&mut self) {
        self.grid.finish(&mut self.cell);
    }

    fn flush_nested(&mut self) {
        // Rowspans are kept in outer-row numbers, so nothing needs shifting here.
        for row in self.pending_nested.drain(..) {
            if self.grid.rows.len() >= self.grid.max_rows {
                self.grid.full = true;
                break;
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

/// How many sheet rows a `<tr>` stands for. Excel's Web Page export writes a run of blank rows as
/// one row styled `mso-xlrowspan:N`, and Excel reads it back as N rows (#4327). At least 1, at
/// most the sheet's height.
fn xl_row_span(attrs: &str) -> usize {
    const KEY: &str = "mso-xlrowspan";
    // The browser decodes character references in the attribute before it reads the CSS, so
    // `&quot;` is a quote and `&#59;` is a `;`: decode first, then split.
    let Some(style) = attr(attrs, "style").map(decode) else { return 1 };
    // Only a declaration whose whole name is `mso-xlrowspan` counts: `--x-mso-xlrowspan: 5` does not.
    // A `;` or `:` inside a quoted value (`font-family:'a;b'`) does not end a declaration or name one.
    let Some(value) = unquoted_pieces(&style, ';').find_map(|decl| {
        let (name, value) = unquoted_split_once(decl, ':')?;
        name.trim().eq_ignore_ascii_case(KEY).then_some(value)
    }) else {
        return 1;
    };
    // The whole declaration value must be a count: `2x` or `2.5` is one row, not 2.
    let count = value.trim();
    if count.is_empty() || !count.bytes().all(|b| b.is_ascii_digit()) {
        return 1;
    }
    // A count past `usize` is still a count: it clamps to the sheet's height.
    count.parse::<usize>().unwrap_or(MAX_ROW_SPAN).clamp(1, MAX_ROW_SPAN)
}

/// Byte indexes of each `sep` in `s` that is at the top level: outside a quoted value, outside a
/// CSS comment, and outside any `()`, `[]` or `{}` block, which are single component values. A
/// backslash escapes the next character, so an escaped quote (`"a\";b"`) does not close its string.
fn top_level_seps(s: &str, sep: char) -> Vec<usize> {
    let mut found = Vec::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut depth = 0usize;
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if std::mem::take(&mut escaped) {
            continue;
        }
        if quote.is_none() && c == '/' && chars.peek().is_some_and(|&(_, n)| n == '*') {
            // A comment runs to its `*/`; nothing inside it is a quote, a block or a separator.
            chars.next();
            let mut prev = '\0';
            for (_, n) in chars.by_ref() {
                if prev == '*' && n == '/' {
                    break;
                }
                prev = n;
            }
            continue;
        }
        match (quote, c) {
            (_, '\\') => escaped = true,
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, c) if c == sep && depth == 0 => found.push(i),
            (None, '(' | '[' | '{') => depth = depth.saturating_add(1),
            (None, ')' | ']' | '}') => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    found
}

/// The pieces of `s` cut at each top-level `sep` (see [`top_level_seps`]).
fn unquoted_pieces(s: &str, sep: char) -> std::vec::IntoIter<&str> {
    let mut pieces = Vec::new();
    let mut start = 0;
    for i in top_level_seps(s, sep) {
        pieces.push(s.get(start..i).unwrap_or_default());
        start = i + sep.len_utf8();
    }
    pieces.push(s.get(start..).unwrap_or_default());
    pieces.into_iter()
}

/// Splits `s` at its first top-level `sep` (see [`top_level_seps`]).
fn unquoted_split_once(s: &str, sep: char) -> Option<(&str, &str)> {
    let i = *top_level_seps(s, sep).first()?;
    Some((s.get(..i)?, s.get(i + sep.len_utf8()..)?))
}

/// A cell whose closing tag hasn't been seen yet.
struct OpenCell {
    cell: HtmlCell,
    colspan: usize,
    rowspan: usize,
    /// Cells it will take when it closes ([`Grid::cells_needed`]), counted at its first nested table.
    reserve: Option<usize>,
}

/// The table being read, with its size limits.
struct Grid {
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
    /// Blank rows the last `<tr>` still stands for (`mso-xlrowspan`), opened before the next row or at the table's end.
    blank_rows: usize,
}

impl Grid {
    fn new(max_rows: usize, max_cols: usize, max_budget: usize) -> Self {
        let max_rows = max_rows.min(MAX_ROW_SPAN);
        let max_cols = max_cols.min(MAX_SPAN);
        let budget = max_budget.min(MAX_HTML_CELLS).min(max_rows.saturating_mul(max_cols));
        Grid { rows: Vec::new(), max_rows, max_cols, budget, covered_until: Vec::new(), nested_rows: 0, full: false, blank_rows: 0 }
    }

    /// Opens a new row, after the blank rows the previous one stood for, or marks the grid full
    /// when the pasted text has no more rows.
    fn start_row(&mut self) {
        if !self.open_blank_rows() {
            return;
        }
        if self.rows.len() >= self.max_rows {
            self.full = true;
        } else {
            self.rows.push(Vec::new());
        }
    }

    /// Opens the blank rows the last `<tr>` still stands for; false (and the grid marked full)
    /// when the pasted text has no room for them.
    fn open_blank_rows(&mut self) -> bool {
        for _ in 0..std::mem::take(&mut self.blank_rows) {
            if self.rows.len() >= self.max_rows {
                self.full = true;
                return false;
            }
            self.rows.push(Vec::new());
        }
        true
    }

    /// Appends one cell to the current row; false when the row or the cell budget is used up.
    fn push(&mut self, cell: HtmlCell) -> bool {
        let Some(row) = self.rows.last_mut() else { return false };
        if row.len() >= self.max_cols {
            return false;
        }
        let Some(left) = self.budget.checked_sub(1) else {
            self.full = true;
            return false;
        };
        self.budget = left;
        row.push(cell);
        true
    }

    /// Closes the open cell (if any) into the current row, decoding its text: first past the
    /// columns a `rowspan` above still covers, then the cell, then a placeholder per extra column.
    fn finish(&mut self, open: &mut Option<OpenCell>) {
        let Some(OpenCell { mut cell, colspan, rowspan, .. }) = open.take() else { return };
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
        cell.text = decode(&cell.text);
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
        self.rows.last().map_or(0, Vec::len)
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
        // Searched as bytes: a window that ends inside a multibyte character must still find a `;`
        // before that cut, or the entity in front of it would stop decoding.
        let semi = rest.as_bytes().iter().take(ENTITY_WINDOW).position(|&b| b == b';');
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
    fn an_excel_row_span_of_blank_rows_keeps_later_rows_in_place() {
        // #4327: Excel writes blank rows 3 and 4 as one `<tr>` styled `mso-xlrowspan:2`, and reads
        // the value after them back at row 5.
        let html = "<table><tr><td>one</td></tr><tr><td>two</td></tr>\
            <tr height=40 style='height:30.0pt;mso-xlrowspan:2'><td colspan=2 style='mso-ignore:colspan'></td></tr>\
            <tr><td>five</td><td x:num=\"5\">5</td></tr><tr style='MSO-XLROWSPAN: 3'><td></td></tr><tr><td>nine</td></tr></table>";
        let rows = table_cells(html, 20, 3);
        let first: Vec<&str> = rows.iter().map(|r| r.first().map_or("", |c| c.text.as_str())).collect();
        assert_eq!(first, ["one", "two", "", "", "five", "", "", "", "nine"]);
        assert_eq!(rows[4][1].num, Some(5.0));
        // Without the style, or with a value that isn't a count, a row is one row.
        for style in [
            "",
            " style='height:15pt'",
            " style='mso-xlrowspan:x'",
            " style='mso-xlrowspan:0'",
            " style='mso-xlrowspan:2x'",
            " style='mso-xlrowspan:2.5'",
            " style='mso-xlrowspan:-2'",
            " style='mso-xlrowspan:'",
        ] {
            let html = format!("<table><tr{style}><td></td></tr><tr><td>b</td></tr></table>");
            assert_eq!(table_cells(&html, 5, 1).len(), 2, "{style}");
        }
        // The count ends at the declaration's `;`, with spaces around it.
        let html = "<table><tr style='mso-xlrowspan: 2 ;height:30pt'><td></td></tr><tr><td>b</td></tr></table>";
        assert_eq!(table_cells(html, 5, 1).len(), 3);
        // A hostile span, even one past `usize`, stops at the row limit.
        for n in ["99999999999999", "999999999999999999999999999999"] {
            let html = format!("<table><tr style='mso-xlrowspan:{n}'><td>a</td></tr><tr><td>b</td></tr></table>");
            assert_eq!(table_cells(&html, 10, 1).len(), 10, "{n}");
        }
        // A custom property or other name that only ends in `mso-xlrowspan` is not that declaration.
        for style in ["--my-mso-xlrowspan: 3", "x-mso-xlrowspan:3", "mso-xlrowspan-extra:3"] {
            let html = format!("<table><tr style='{style}'><td>a</td></tr><tr><td>b</td></tr></table>");
            assert_eq!(table_cells(&html, 10, 1).len(), 2, "{style}");
        }
        // The real declaration still counts when a lookalike comes first.
        let html = "<table><tr style='--my-mso-xlrowspan:9;mso-xlrowspan:2'><td>a</td></tr><tr><td>b</td></tr></table>";
        assert_eq!(table_cells(html, 10, 1).len(), 3);
    }

    #[test]
    fn a_row_span_on_the_last_row_still_stands_for_its_blank_rows() {
        // The table ends on a row styled `mso-xlrowspan:3`: it is three rows, its own and two blank.
        let html = "<table><tr><td>one</td></tr><tr style='mso-xlrowspan:3'><td>two</td></tr></table>";
        let rows = table_cells(html, 10, 1);
        let first: Vec<&str> = rows.iter().map(|r| r.first().map_or("", |c| c.text.as_str())).collect();
        assert_eq!(first, ["one", "two", "", ""]);
        // The same when the last row has no cell at all, and the sheet's height still bounds it.
        let html = "<table><tr><td>one</td></tr><tr style='mso-xlrowspan:2'></tr></table>";
        assert_eq!(table_cells(html, 10, 1).len(), 3);
        assert_eq!(table_cells(html, 2, 1).len(), 2);
    }

    #[test]
    fn a_quoted_semicolon_does_not_end_a_style_declaration() {
        // The `;` inside `'a;mso-xlrowspan:7'` is part of one value; the real declaration after it counts.
        let html = "<table><tr style=\"content:'a;mso-xlrowspan:7'; mso-xlrowspan:3\"><td>a</td></tr><tr><td>b</td></tr></table>";
        assert_eq!(table_cells(html, 10, 1).len(), 4);
    }

    #[test]
    fn a_style_value_is_read_as_the_browser_reads_it() {
        // `&quot;` is a quote in the CSS, so the `;` inside it is not a declaration end.
        let html = "<table><tr style='content:&quot;a;mso-xlrowspan:7;b&quot;'><td>a</td></tr><tr><td>b</td></tr></table>";
        assert_eq!(table_cells(html, 10, 1).len(), 2);
        // A double quote inside a single-quoted value opens a string, so its `;` is not a declaration end.
        let html = "<table><tr style='content:\"a;mso-xlrowspan:3;b\"'><td>a</td></tr><tr><td>b</td></tr></table>";
        assert_eq!(table_cells(html, 10, 1).len(), 2);
        // A backslash-escaped quote does not close a CSS string, so the `;` after it stays inside.
        let html = "<table><tr style='font-family:\"a\\\";mso-xlrowspan:3;b\"'><td>a</td></tr><tr><td>b</td></tr></table>";
        assert_eq!(table_cells(html, 10, 1).len(), 2);
    }

    #[test]
    fn an_entity_is_decoded_whatever_multibyte_text_is_near_it() {
        // The 12-byte entity window ends inside the third `é`; the entity before the `;` still decodes,
        // so the span after it counts and `b` lands at row 4 (index 3), not row 2.
        let html = "<table><tr style='font-family:&quot;aééé&quot;;mso-xlrowspan:3'></tr><tr><td>b</td></tr></table>";
        let rows = table_cells(html, 10, 1);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[3][0].text, "b");
    }

    #[test]
    fn a_parenthesized_block_is_not_a_declaration_boundary() {
        // `(a;mso-xlrowspan:3;b)` is one custom-property value: its semicolons are inside a block.
        let html = "<table><tr style='--note:(a;mso-xlrowspan:3;b)'><td>a</td></tr><tr><td>b</td></tr></table>";
        let rows = table_cells(html, 10, 1);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1][0].text, "b");
    }

    #[test]
    fn a_css_comment_is_not_a_declaration() {
        // The comment's contents are not CSS, so the `mso-xlrowspan` inside it counts for nothing.
        let html = "<table><tr style='/* ;mso-xlrowspan:3; */'><td>a</td></tr><tr><td>b</td></tr></table>";
        let rows = table_cells(html, 10, 1);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1][0].text, "b");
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
