//! In-cell / formula-bar editing state: point mode, reference colouring, function
//! autocomplete and argument hints.

use gridcraft_engine::core::{CellRef, RangeRef};

/// How many distinct reference colours a formula cycles through (`Tokens::ref_colors`).
pub const REF_COLOR_COUNT: usize = 8;

#[derive(Clone, Debug)]
pub struct EditState {
    /// The workbook (`DocState::uid`) the draft belongs to: it is drawn and committed only there.
    pub doc: u64,
    /// The window it was typed in: switching to another window, even on the same workbook,
    /// commits it there first (`None` until the app sets it).
    pub window: Option<u64>,
    /// The sheet's index when the draft was last resolved; [`EditState::sheet_in`] finds it again
    /// by `sheet_uid` after sheets are inserted, deleted or moved.
    pub sheet: usize,
    /// The sheet's identity while the app runs (`model::SheetUid`), recorded when the draft is
    /// created ([`EditState::on_sheet`]); 0 (never given out) when none was.
    pub sheet_uid: u64,
    /// The draft began on a Python cell, with its code as the text. Kept so the code stays out of
    /// view once the cell can't be looked at, its sheet gone.
    pub py_cell: bool,
    /// The order of the workbook's sheets ([`sheet_order`]) when the draft was last resolved: a
    /// change after a command points the draft at its sheet again and lets go of
    /// `point_anchor`, which holds a sheet index.
    pub sheet_order: u64,
    /// Syntax of this edit, captured when it starts (prevents a language switch reinterpreting it).
    pub locale: gridcraft_engine::formula::FormulaLocale,
    /// Number marks of this edit, captured when it starts, so a region change while it is open
    /// (from automation or a script) doesn't reinterpret what was typed. `None`: canonical entry.
    pub numbers: Option<&'static gridcraft_engine::core::Region>,
    pub cell: CellRef,
    pub text: String,
    /// Started by typing (Enter mode: arrows commit) rather than F2 (Edit mode: arrows move the caret).
    pub enter_mode: bool,
    pub from_formula_bar: bool,
    /// Caret position (char index), mirrored from the text widget.
    pub caret: usize,
    /// The other end of the selected text (char index), mirrored like `caret`; equal to `caret`
    /// when nothing is selected.
    pub anchor: usize,
    /// The reference most recently inserted by point mode (byte range) — arrows/clicks replace it.
    pub point: Option<(usize, usize)>,
    /// Where point mode's keyboard cursor is.
    pub point_cell: Option<CellRef>,
    /// The fixed range anchor and its sheet while pointing with the mouse or keyboard.
    pub point_anchor: Option<(usize, CellRef)>,
    pub autocomplete: Vec<String>,
    pub ac_index: usize,
    pub request_focus: bool,
    /// The text changed programmatically: push `caret` into the widget on the next frame.
    pub sync_caret: bool,
    /// A dialog opened over the edit has the keyboard: when the editor takes it back without a
    /// change to the caret, the selected text (`anchor`..`caret`) stays selected.
    pub keep_selection: bool,
    /// Column AutoComplete: the full entry the typed text completes to.
    pub completion: Option<String>,
    /// Move the caret to the end on the next frame.
    pub caret_to_end: bool,
    /// Select from this char index to `caret` when the caret is next pushed into the widget.
    pub select_from: Option<usize>,
    /// The cell's text when an F2-style edit began. Committing it unchanged leaves the cell alone
    /// (no undo step, the workbook stays clean). `None` for an edit started by typing.
    pub original: Option<String>,
    /// The searchable list of a cell with an in-cell list validation dropdown.
    pub list: Option<ListSearch>,
    /// The user accepted the list's highlighted entry (Enter, Tab or a click on it). Any other
    /// commit (clicking elsewhere, a ribbon command, saving) keeps the typed text.
    pub list_accept: bool,
    /// Python mode: the text is a Python cell's code, edited in the formula bar's code editor and
    /// committed with Ctrl+Enter (Cmd+Enter on macOS) through `python.set`.
    pub python: bool,
}

/// Entries of a list validation, searched as the user types (Excel's searchable dropdown).
#[derive(Clone, Debug, Default)]
pub struct ListSearch {
    pub items: Vec<String>,
    /// `items` folded for search once, so each keystroke only compares.
    folded: Vec<String>,
    /// Indices into `items` of the entries matching the typed text, in list order.
    pub matches: Vec<usize>,
    /// The highlighted entry, an index into `matches`.
    pub index: usize,
    /// Closed with Escape: hidden until the text changes again.
    pub closed: bool,
    /// First visible row of the popup (an index into `matches`).
    pub top: usize,
    /// The highlight moved: scroll the popup so it shows.
    pub reveal: bool,
    /// The list's source was longer than its read budget: `items` holds only its beginning.
    pub truncated: bool,
    /// Width of the longest of the first matches as the popup measured it, so it is laid out once
    /// per search rather than every frame. `None` until measured, and again when the matches change.
    pub text_width: Option<f32>,
}

impl ListSearch {
    /// Rows the popup shows at once.
    pub const VISIBLE: usize = 8;

    /// Scrolls `top` just enough to show the highlighted row.
    fn keep_visible(&mut self) {
        if self.index < self.top {
            self.top = self.index;
        } else if self.index >= self.top.saturating_add(Self::VISIBLE) {
            self.top = self.index.saturating_add(1).saturating_sub(Self::VISIBLE);
        }
        self.reveal = true;
    }
}

/// A digest of the order of `wb`'s sheets by identity: it changes when a sheet is inserted,
/// deleted or moved, not when one is renamed or edited.
pub fn sheet_order(wb: &gridcraft_engine::model::Workbook) -> u64 {
    wb.sheets.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, sh| (h ^ sh.uid.get()).wrapping_mul(0x0000_0100_0000_01b3))
}

impl EditState {
    pub fn new(doc: u64, sheet: usize, cell: CellRef, text: String, enter_mode: bool, from_formula_bar: bool) -> EditState {
        let caret = text.chars().count();
        let original = (!enter_mode).then(|| text.clone());
        EditState {
            doc,
            window: None,
            sheet,
            sheet_uid: 0,
            py_cell: false,
            sheet_order: 0,
            locale: Default::default(),
            numbers: None,
            cell,
            text,
            enter_mode,
            from_formula_bar,
            caret,
            anchor: caret,
            point: None,
            point_cell: None,
            point_anchor: None,
            autocomplete: vec![],
            ac_index: 0,
            request_focus: true,
            sync_caret: true,
            keep_selection: false,
            caret_to_end: true,
            completion: None,
            select_from: None,
            original,
            list: None,
            list_accept: false,
            python: false,
        }
    }

    /// Gives this edit the entries of its cell's list validation. `search_now` filters them
    /// against the text right away (an edit started by typing); otherwise the list waits for
    /// the first change (F2 on an existing value).
    pub fn set_list_items(&mut self, items: Vec<String>, search_now: bool) {
        let folded = items.iter().map(|i| gridcraft_engine::cmd::data::search_fold(i)).collect();
        self.list = Some(ListSearch { items, folded, ..Default::default() });
        if search_now {
            self.update_list();
        }
    }

    /// Gives this edit a list read within the source budget
    /// ([`gridcraft_engine::cmd::data::list_search_source`]), remembering whether it was cut short.
    pub fn set_list_source(&mut self, source: gridcraft_engine::cmd::data::ListSource, search_now: bool) {
        self.set_list_items(source.items, search_now);
        if let Some(l) = self.list.as_mut() {
            l.truncated = source.truncated;
        }
    }

    /// Refilters the list against the typed text (call when the text changes).
    pub fn update_list(&mut self) {
        let typed = if self.is_formula() || self.text.trim().is_empty() { None } else { Some(self.text.as_str()) };
        let Some(list) = self.list.as_mut() else { return };
        list.matches.clear();
        list.text_width = None;
        list.index = 0;
        list.top = 0;
        list.reveal = true;
        list.closed = false;
        let Some(typed) = typed else { return };
        let term = gridcraft_engine::cmd::data::search_term(typed);
        let cap = gridcraft_engine::cmd::data::LIST_MATCH_CAP;
        // Text naming an entry exactly highlights that entry rather than the first match. The
        // kept matches stay the first `cap` in list order (as `data.validationList` returns), so
        // an exact entry past the cap isn't shown.
        let whole = gridcraft_engine::cmd::data::search_fold(typed.trim());
        let mut exact = None;
        for (i, f) in list.folded.iter().enumerate() {
            if list.matches.len() >= cap {
                break;
            }
            if !gridcraft_engine::cmd::data::search_matches(f, &term) {
                continue;
            }
            if exact.is_none() && *f == whole {
                exact = Some(list.matches.len());
            }
            list.matches.push(i);
        }
        if let Some(pos) = exact {
            list.index = pos;
            list.keep_visible();
        }
    }

    /// Whether the searched list is showing (it has matches and wasn't closed).
    pub fn list_open(&self) -> bool {
        self.list.as_ref().is_some_and(|l| !l.closed && !l.matches.is_empty())
    }

    /// The highlighted entry of the open list: what Enter or Tab commits (see `list_accept`).
    pub fn list_choice(&self) -> Option<&str> {
        let l = self.list.as_ref().filter(|_| self.list_open())?;
        l.matches.get(l.index).and_then(|&i| l.items.get(i)).map(String::as_str)
    }

    /// Moves the highlight down (or up), wrapping around.
    pub fn list_step(&mut self, down: bool) {
        if let Some(l) = self.list.as_mut()
            && !l.matches.is_empty()
        {
            let n = l.matches.len();
            l.index = if down { (l.index + 1) % n } else { (l.index + n - 1) % n };
            l.keep_visible();
        }
    }

    /// Hides the list until the text changes (Escape).
    pub fn close_list(&mut self) {
        if let Some(l) = self.list.as_mut() {
            l.closed = true;
        }
    }

    /// An edit of a cell's Python code, in the formula bar.
    pub fn python(doc: u64, sheet: usize, cell: CellRef, code: String) -> EditState {
        let mut ed = EditState::new(doc, sheet, cell, code, false, true);
        ed.python = true;
        ed
    }

    /// Records the identity of the draft's sheet, from the workbook it is typed in.
    pub fn on_sheet(mut self, wb: &gridcraft_engine::model::Workbook) -> EditState {
        self.sheet_uid = wb.sheet(self.sheet).map_or(0, |sh| sh.uid.get());
        self.sheet_order = sheet_order(wb);
        self
    }

    /// The draft's sheet's index now, found by its identity, since commands insert, delete and
    /// move sheets under an open draft; `None` once the sheet is gone (or none was recorded).
    pub fn sheet_in(&self, wb: &gridcraft_engine::model::Workbook) -> Option<usize> {
        if self.sheet_uid == 0 {
            return None;
        }
        if wb.sheet(self.sheet).is_some_and(|sh| sh.uid.get() == self.sheet_uid) {
            return Some(self.sheet);
        }
        wb.sheets.iter().position(|sh| sh.uid.get() == self.sheet_uid)
    }

    /// Whether the text is the `=PY` that Tab turns into Python mode, as in Excel (`=PY(` too,
    /// in any letter case).
    pub fn is_py_trigger(&self) -> bool {
        let t = self.text.trim();
        !self.python && (t.eq_ignore_ascii_case("=PY") || t.eq_ignore_ascii_case("=PY("))
    }

    /// Switches the edit to Python mode, in the formula bar. The `=PY` trigger becomes empty code;
    /// other text is kept as the code, so the shortcut pressed mid-edit loses nothing.
    pub fn enter_python(&mut self) {
        if self.is_py_trigger() {
            self.text.clear();
        }
        self.python = true;
        self.from_formula_bar = true;
        self.enter_mode = false;
        self.point = None;
        self.point_cell = None;
        self.point_anchor = None;
        self.autocomplete.clear();
        self.completion = None;
        self.list = None;
        self.caret = self.text.chars().count();
        self.anchor = self.caret;
        self.caret_to_end = false;
        self.request_focus = true;
        self.sync_caret = true;
    }

    /// Leaves Python mode: the edit goes on as an ordinary entry of the same text.
    pub fn leave_python(&mut self) {
        self.python = false;
        self.caret = self.text.chars().count();
        self.anchor = self.caret;
        self.request_focus = true;
        self.sync_caret = true;
    }

    /// Whether the text is a formula (never in Python mode: there it is code).
    ///
    /// Uses the shared [`gridcraft_engine::core::parse::starts_formula`] rule, plus a bare `+` or
    /// `-` while typing so point mode starts immediately on the first keypad press (as after `=`);
    /// committing a bare `+` or `-` without pointing still enters text in the engine.
    pub fn is_formula(&self) -> bool {
        !self.python
            && (self.text == "+" || self.text == "-" || {
                // `starts_formula` reads numbers the en-US way, so a signed decimal-comma
                // entry (`-1,`, `-1,5`) in such a locale would look like a formula and enter
                // point mode. Read it with the locale's decimal separator replaced by `.`
                // first, the same normalisation `formula_locale::canonical` applies.
                let sep = self.locale.decimal_separator();
                // A grouped en-US number (`-1,234,567`) is a number in every locale:
                // replacing its grouping commas with `.` would mangle it into
                // `-1.234.567`, which no longer parses. Check the raw text first.
                if gridcraft_engine::core::parse::parse_number_text(&self.text).is_some() {
                    false
                } else if sep == '.' {
                    gridcraft_engine::core::parse::starts_formula(&self.text)
                } else {
                    gridcraft_engine::core::parse::starts_formula(&self.text.replace(sep, "."))
                }
            })
    }

    fn byte_caret(&self) -> usize {
        self.text.char_indices().nth(self.caret).map(|(i, _)| i).unwrap_or(self.text.len())
    }

    /// Point mode: the caret follows an operator, `(`, `,` or `=` in a formula, so clicking a
    /// cell or pressing an arrow inserts a reference.
    pub fn can_point(&self) -> bool {
        if !self.is_formula() {
            return false;
        }
        if self.point_at_caret() {
            return true;
        }
        let before = self.text.get(..self.byte_caret()).unwrap_or("");
        let last = before.trim_end().chars().last();
        matches!(last, Some('=' | '(' | ',' | '+' | '-' | '*' | '/' | '^' | '&' | '<' | '>' | ':' | ';' | '{'))
    }

    pub fn point_at_caret(&self) -> bool {
        self.point.is_some_and(|(start, end)| end == self.byte_caret() && self.text.get(start..end).is_some())
    }

    /// Inserts (or replaces the last pointed) reference text at the caret.
    pub fn insert_ref(&mut self, r: &str) {
        let caret_b = self.byte_caret();
        let (start, end) = match self.point {
            Some((s, e)) if e == caret_b => (s, e),
            _ => (caret_b, caret_b),
        };
        let (Some(a), Some(b)) = (self.text.get(..start), self.text.get(end..)) else { return };
        self.text = format!("{a}{r}{b}");
        let new_end = start + r.len();
        self.point = Some((start, new_end));
        self.caret = self.text.get(..new_end).map(|s| s.chars().count()).unwrap_or(0);
        self.caret_to_end = false;
        self.sync_caret = true;
    }

    /// Inserts `t` at the caret as typed text (Paste Names), in place of the selected text: the
    /// caret ends after it, and point mode starts afresh.
    pub fn insert_at_caret(&mut self, t: &str) {
        // When code moved the caret this frame (`sync_caret`), the widget has not yet stored it, so `anchor` is out of
        // date and the name goes in at the caret.
        let (from, to) = if self.sync_caret { (self.caret, self.caret) } else { (self.anchor.min(self.caret), self.anchor.max(self.caret)) };
        let byte = |c: usize| self.text.char_indices().nth(c).map(|(i, _)| i).unwrap_or(self.text.len());
        let (Some(a), Some(b)) = (self.text.get(..byte(from)), self.text.get(byte(to)..)) else { return };
        self.text = format!("{a}{t}{b}");
        self.point = None;
        self.caret = from + t.chars().count();
        self.anchor = self.caret;
        // A function suggestion shown before the name went in no longer fits the text.
        self.autocomplete.clear();
        self.ac_index = 0;
        self.completion = None;
        self.caret_to_end = false;
        self.sync_caret = true;
        self.request_focus = true;
    }

    /// Add another argument after the current pointed reference. Keep only the new reference
    /// replaceable, so a subsequent plain click does not remove earlier arguments or the separator.
    pub fn append_ref(&mut self, r: &str) {
        let separator = if self.point_at_caret() { self.locale.list_separator().to_string() } else { String::new() };
        self.point = None;
        self.insert_ref(&format!("{separator}{r}"));
        if let Some((start, end)) = self.point {
            self.point = Some((start + separator.len(), end));
        }
    }

    /// Updates function autocomplete for the word before the caret.
    pub fn update_autocomplete(&mut self, names: &[String]) {
        self.autocomplete.clear();
        if self.python || !self.is_formula() {
            return;
        }
        let before = self.text.get(..self.byte_caret()).unwrap_or("");
        let word: String =
            before.chars().rev().take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '_').collect::<String>().chars().rev().collect();
        if word.is_empty() || word.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return;
        }
        let u = word.to_ascii_uppercase();
        // Not after a column letter of a reference like A1 (digits follow) – fine either way.
        self.autocomplete = names.iter().filter(|n| n.starts_with(&u)).take(12).cloned().collect();
        if self.autocomplete.len() == 1 && self.autocomplete[0] == u {
            self.autocomplete.clear();
        }
        self.ac_index = self.ac_index.min(self.autocomplete.len().saturating_sub(1));
    }

    /// Accepts the highlighted autocomplete entry: replaces the word and adds `(`.
    pub fn accept_autocomplete(&mut self) -> bool {
        let Some(name) = self.autocomplete.get(self.ac_index).cloned() else { return false };
        let caret_b = self.byte_caret();
        let before = self.text.get(..caret_b).unwrap_or("");
        let wlen: usize = before.chars().rev().take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '_').map(char::len_utf8).sum();
        let start = caret_b - wlen;
        let (Some(a), Some(b)) = (self.text.get(..start), self.text.get(caret_b..)) else { return false };
        self.text = format!("{a}{name}({b}");
        self.caret = self.text.get(..start + name.len() + 1).map(|s| s.chars().count()).unwrap_or(0);
        self.autocomplete.clear();
        self.caret_to_end = false;
        self.sync_caret = true;
        true
    }

    /// Ctrl+Shift+A, as in Excel: right after a function name, or after its `(`, inserts the
    /// argument names (optional ones without their brackets) and the closing parenthesis, and
    /// the `(` too when missing. Anywhere else nothing changes and it returns false.
    pub fn insert_argument_names(&mut self, language: crate::i18n::Language) -> bool {
        if !self.is_formula() {
            return false;
        }
        let caret_b = self.byte_caret();
        let (Some(before), Some(after)) = (self.text.get(..caret_b), self.text.get(caret_b..)) else { return false };
        // An odd number of quotes before the caret: it is inside a text literal.
        if before.matches('"').count() % 2 == 1 {
            return false;
        }
        let open = before.ends_with('(');
        if !open && after.starts_with('(') {
            return false;
        }
        let head = before.strip_suffix('(').unwrap_or(before);
        let name: String =
            head.chars().rev().take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '_').collect::<String>().chars().rev().collect();
        if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) {
            return false;
        }
        let Some(signature) = crate::formula_locale::signature(&name, self.locale, language) else { return false };
        let sep = self.locale.list_separator();
        let inner = signature.split_once('(').map(|(_, rest)| rest.trim_end().trim_end_matches(')')).unwrap_or("");
        let args: Vec<&str> = inner.split(sep).map(|a| a.trim().trim_start_matches('[').trim_end_matches(']')).filter(|a| !a.is_empty()).collect();
        let close = if open && after.starts_with(')') { "" } else { ")" };
        let inserted = format!("{}{}{close}", if open { "" } else { "(" }, args.join(&sep.to_string()));
        self.text = format!("{before}{inserted}{after}");
        self.caret += inserted.chars().count();
        self.autocomplete.clear();
        self.completion = None;
        self.caret_to_end = false;
        self.sync_caret = true;
        true
    }

    /// The function call the caret is inside and the argument index (for the hint tooltip).
    pub fn current_function(&self) -> Option<(String, usize)> {
        if self.python || !self.is_formula() {
            return None;
        }
        let before = self.text.get(..self.byte_caret())?;
        let mut depth = 0i32;
        let mut arg = 0usize;
        let chars: Vec<char> = before.chars().collect();
        let mut in_str = false;
        let mut i = chars.len();
        while i > 0 {
            i -= 1;
            let c = chars[i];
            if c == '"' {
                in_str = !in_str;
                continue;
            }
            if in_str {
                continue;
            }
            match c {
                ')' | '}' | ']' => depth += 1,
                '{' | '[' => depth -= 1,
                '(' => {
                    if depth == 0 {
                        let name: String = chars[..i]
                            .iter()
                            .rev()
                            .take_while(|c| c.is_ascii_alphanumeric() || **c == '.' || **c == '_')
                            .collect::<String>()
                            .chars()
                            .rev()
                            .collect();
                        if name.is_empty() {
                            return None;
                        }
                        return Some((name.to_ascii_uppercase(), arg));
                    }
                    depth -= 1;
                }
                c if c == self.locale.list_separator() && depth == 0 => arg += 1,
                _ => {}
            }
        }
        None
    }

    /// Points and selects the argument of the call that ends the text, as AutoSum proposes it
    /// (`=SUM(B1:B3)`): a click, drag, arrow key or typing replaces `B1:B3`. An arrow key moves
    /// from the range's first cell, as in Excel: ↑ on `=SUM(A2:A4)` gives `=SUM(A1)`. With no
    /// argument (`=SUM()`) the caret goes between the parentheses.
    pub fn point_last_argument(&mut self) {
        let Some(open) = self.text.rfind('(') else { return };
        let Some(close) = self.text.len().checked_sub(1).filter(|&c| c > open && self.text.ends_with(')')) else { return };
        let chars = |byte: usize| self.text.get(..byte).map_or(0, |t| t.chars().count());
        let (start, end) = (open + 1, close);
        self.caret = chars(end);
        self.point = (start < end).then_some((start, end));
        self.select_from = (start < end).then(|| chars(start));
        self.point_cell = self.text.get(start..end).and_then(RangeRef::parse).map(|r| r.start);
        self.caret_to_end = false;
        self.sync_caret = true;
    }
}

/// References in formula text with their byte spans and colour index (same reference text ⇒
/// same colour), for colouring the editor and outlining ranges on the grid.
pub fn formula_refs(text: &str) -> Vec<(usize, usize, RangeRef, Option<String>, usize)> {
    let body = text.strip_prefix('=').or_else(|| text.strip_prefix('+')).unwrap_or(text);
    let offset = text.len() - body.len();
    let Ok(toks) = gridcraft_engine::formula::lexer::tokenize(body) else { return vec![] };
    let mut out: Vec<(usize, usize, RangeRef, Option<String>, usize)> = Vec::new();
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut i = 0;
    while i < toks.len() {
        use gridcraft_engine::formula::lexer::Tok;
        let (sheet, start, j) = match &toks[i].tok {
            Tok::Sheet(a, _) => (Some(a.clone()), toks[i].start, i + 1),
            _ => (None, toks[i].start, i),
        };
        if let Some(Tok::Word(w)) = toks.get(j).map(|t| &t.tok) {
            let range_end = if matches!(toks.get(j + 1).map(|t| &t.tok), Some(Tok::Colon | Tok::Trim(_))) {
                toks.get(j + 2).and_then(|token| {
                    let end = match &token.tok {
                        Tok::Word(w) => Some(w.clone()),
                        Tok::Number(n) if n.fract() == 0.0 && *n >= 1.0 => Some(format!("{n}")),
                        _ => None,
                    }?;
                    RangeRef::parse(&format!("{w}:{end}")).map(|range| (range, token.end))
                })
            } else {
                None
            };
            let (range, end) = if let Some(range_end) = range_end {
                i = j + 3;
                range_end
            } else if let Some(c) = CellRef::parse(w) {
                i = j + 1;
                (RangeRef::cell(c), toks[j].end)
            } else {
                i += 1;
                continue;
            };
            let key = body.get(start..end).unwrap_or("").replace('$', "").to_ascii_uppercase();
            let next = seen.len();
            let idx = *seen.entry(key).or_insert(next);
            out.push((start + offset, end + offset, range, sheet, idx % REF_COLOR_COUNT));
            continue;
        }
        i += 1;
    }
    out
}

/// Whether a reference of the formula being edited belongs on the sheet shown: a reference with a
/// sheet name is on that sheet, one without is on the sheet the edit started on, even while
/// pointing at another sheet.
pub fn ref_is_on_sheet(ref_sheet: Option<&str>, origin: &str, shown: &str) -> bool {
    ref_sheet.unwrap_or(origin).eq_ignore_ascii_case(shown)
}

/// Excel-style AutoComplete: the one distinct text entry in the same column (contiguous data
/// above and below) that starts with `typed` (case-insensitive). `None` when ambiguous.
pub fn column_completion(
    sheet: &gridcraft_engine::model::Sheet,
    at: CellRef,
    typed: &str,
    locale: gridcraft_engine::formula::FormulaLocale,
    text_cell: bool,
) -> Option<String> {
    // Numeric detection must match what commit will accept, from both sides.
    // `parse_number_text` on the typed text itself catches the en-US forms the
    // engine accepts even in a decimal-comma locale (grouped `1,234,567`),
    // whose commas are grouping, not the decimal separator — normalising them
    // first would mangle them into `1.234.567`. A local entry (`-,5`) is a
    // number too, but only in the forms `formula_locale::canonical`
    // normalises: its number test is a plain f64 parse of the
    // separator-normalised text, so an accounting `(1,2)` stays text there
    // and keeps its completion here. A Text-formatted (`@`) target cell stores
    // the typed text verbatim on commit, so the two locale/commit-based checks
    // do not apply there: completion a text commit would use stays offered.
    // (The digit/dot/minus check above predates this and applies everywhere.)
    let sep = locale.decimal_separator();
    let normalized;
    let typed_as_en = if sep == '.' {
        typed
    } else {
        normalized = typed.replace(sep, ".");
        &normalized
    };
    let canonical_number = sep != '.' && {
        let n = typed_as_en.trim();
        n.strip_suffix('%').unwrap_or(n).parse::<f64>().is_ok_and(f64::is_finite)
    };
    if typed.is_empty()
        || typed.starts_with(['=', '+'])
        || typed.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '-')
        || (!text_cell && gridcraft_engine::core::parse::parse_number_text(typed).is_some())
        || (!text_cell && canonical_number)
    {
        return None;
    }
    let lower = typed.to_lowercase();
    let mut found: Option<String> = None;
    let mut ambiguous = false;
    let mut scan = |row: u32| -> bool {
        match sheet.value(CellRef::new(row, at.col)) {
            gridcraft_engine::core::Value::Empty => false,
            gridcraft_engine::core::Value::Text(t) => {
                let folded = t.to_lowercase();
                if folded.starts_with(&lower) && folded.len() > lower.len() {
                    match &found {
                        Some(f) if f.to_lowercase() != folded => ambiguous = true,
                        None => found = Some(t.to_string()),
                        _ => {}
                    }
                }
                true
            }
            _ => true,
        }
    };
    let mut r = at.row;
    let mut n = 0;
    while r > 0 && n < 5000 {
        r -= 1;
        n += 1;
        if !scan(r) {
            break;
        }
    }
    let mut r = at.row + 1;
    n = 0;
    while n < 5000 && scan(r) {
        r += 1;
        n += 1;
    }
    if ambiguous { None } else { found }
}

/// The part of `full` after the `typed` prefix, counted in characters: case folding can change
/// a character's byte length ("ß" is two bytes, "ẞ" three).
pub fn completion_rest<'a>(full: &'a str, typed: &str) -> Option<&'a str> {
    let start = full.char_indices().nth(typed.chars().count())?.0;
    full.get(start..)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_mode() {
        let mut e = EditState::new(1, 0, CellRef::new(0, 0), "=SUM(".into(), true, false);
        assert!(e.can_point());
        e.insert_ref("A1");
        assert_eq!(e.text, "=SUM(A1");
        e.insert_ref("A2");
        assert_eq!(e.text, "=SUM(A2");
        e.text.push(':');
        e.caret += 1;
        e.point = None;
        assert!(e.can_point());
        let e2 = EditState::new(1, 0, CellRef::new(0, 0), "hello".into(), true, false);
        assert!(!e2.can_point());
    }

    #[test]
    fn lone_plus_or_minus_starts_point_mode() {
        // #5598: Excel inserts a reference when an arrow key follows a lone + or -.
        for (lead, want) in [("+", "+A1"), ("-", "-A1")] {
            let mut e = EditState::new(1, 0, CellRef::new(1, 0), lead.into(), true, false);
            assert!(e.is_formula());
            assert!(e.can_point());
            e.insert_ref("A1");
            assert_eq!(e.text, want);
        }
        let e = EditState::new(1, 0, CellRef::new(1, 0), "-5".into(), true, false);
        assert!(!e.is_formula());
        assert!(!e.can_point());
    }

    #[test]
    fn autosum_points_and_selects_its_proposed_range() {
        // #1834: Excel leaves AutoSum's range ready to be replaced by pointing or typing.
        let mut e = EditState::new(1, 0, CellRef::new(3, 0), "=SUM(A1:A3)".into(), true, false);
        e.point_last_argument();
        assert!(e.can_point());
        assert_eq!((e.caret, e.select_from, e.point), (10, Some(5), Some((5, 10))));
        assert_eq!(e.point_cell, Some(CellRef::new(0, 0)), "arrow keys move from the range's first cell");
        e.insert_ref("A2");
        assert_eq!(e.text, "=SUM(A2)");
        // No proposal: the caret waits between the parentheses.
        let mut e = EditState::new(1, 0, CellRef::new(3, 0), "=SUMA()".into(), true, false);
        e.point_last_argument();
        assert!(e.can_point());
        assert_eq!((e.caret, e.select_from, e.point), (6, None, None));
        e.insert_ref("B2");
        assert_eq!(e.text, "=SUMA(B2)");
        // Text without a closing call is left alone.
        let mut e = EditState::new(1, 0, CellRef::new(3, 0), "=SUM(".into(), true, false);
        e.point_last_argument();
        assert_eq!((e.caret, e.point), (5, None));
    }

    #[test]
    fn a_pasted_name_replaces_the_selected_text() {
        let mut e = EditState::new(1, 0, CellRef::new(0, 0), "=OldName+1".into(), false, false);
        e.sync_caret = false;
        (e.anchor, e.caret) = (8, 1);
        e.autocomplete = vec!["SUM".into()];
        e.insert_at_caret("Sales");
        assert_eq!((e.text.as_str(), e.caret, e.anchor), ("=Sales+1", 6, 6));
        assert!(e.autocomplete.is_empty(), "the earlier function suggestion is gone");
        // Nothing selected: the name goes in at the caret.
        e.sync_caret = false;
        e.insert_at_caret("Rate");
        assert_eq!((e.text.as_str(), e.caret), ("=SalesRate+1", 10));
    }

    #[test]
    fn autocomplete_and_hints() {
        let names: Vec<String> = ["SUM", "SUMIF", "SUMPRODUCT", "AVERAGE"].iter().map(|s| s.to_string()).collect();
        let mut e = EditState::new(1, 0, CellRef::new(0, 0), "=su".into(), true, false);
        e.update_autocomplete(&names);
        assert_eq!(e.autocomplete.len(), 3);
        assert!(e.accept_autocomplete());
        assert_eq!(e.text, "=SUM(");
        let e = EditState::new(1, 0, CellRef::new(0, 0), "=IF(A1>0,SUM(B1,".into(), true, false);
        assert_eq!(e.current_function(), Some(("SUM".into(), 1)));
    }

    #[test]
    fn ref_spans() {
        let r = formula_refs("=A1+B2:C3*a1+Sheet2!D4");
        assert_eq!(r.len(), 4);
        assert_eq!(r[0].4, r[2].4); // A1 and a1 share a colour
        assert_eq!(r[1].2.a1(), "B2:C3");
        assert_eq!(r[3].3.as_deref(), Some("Sheet2"));
    }

    #[test]
    fn refs_are_outlined_on_their_own_sheet_only() {
        // Pointing at Sheet2 while the edit started on Sheet1: `A1` stays on Sheet1, `Sheet2!B2` shows on Sheet2.
        assert!(ref_is_on_sheet(None, "Sheet1", "Sheet1"));
        assert!(!ref_is_on_sheet(None, "Sheet1", "Sheet2"));
        assert!(ref_is_on_sheet(Some("Sheet2"), "Sheet1", "Sheet2"));
        assert!(!ref_is_on_sheet(Some("Sheet2"), "Sheet1", "Sheet1"));
        assert!(ref_is_on_sheet(Some("sheet2"), "Sheet1", "Sheet2"), "sheet names compare ignoring case");
    }

    fn cities() -> Vec<String> {
        ["Dubai - United Arab Emirates", "Paris - France", "London - United Kingdom", "Boston - United States", "Los Angeles - United States"]
            .iter()
            .map(|s| s.to_string())
            .collect()
    }

    fn typed(text: &str) -> EditState {
        let mut e = EditState::new(1, 0, CellRef::new(0, 0), text.into(), true, false);
        e.set_list_items(cities(), true);
        e
    }

    #[test]
    fn list_search_filters_as_typed_and_picks_the_first_match() {
        let mut e = typed("u");
        assert!(e.list_open());
        e.text = "United".into();
        e.update_list();
        assert_eq!(e.list.as_ref().map(|l| l.matches.clone()), Some(vec![0, 2, 3, 4]));
        assert_eq!(e.list_choice(), Some("Dubai - United Arab Emirates"));
        e.text = "united st".into();
        e.update_list();
        assert_eq!(e.list_choice(), Some("Boston - United States"));
        e.list_step(true);
        assert_eq!(e.list_choice(), Some("Los Angeles - United States"));
        e.list_step(true);
        assert_eq!(e.list_choice(), Some("Boston - United States"), "the highlight wraps");
        e.list_step(false);
        assert_eq!(e.list_choice(), Some("Los Angeles - United States"));
    }

    #[test]
    fn list_search_hides_without_matches_formulas_or_text() {
        assert!(!typed("Tokyo").list_open());
        assert!(!typed("=A1").list_open());
        assert!(!typed("  ").list_open());
        assert_eq!(typed("Tokyo").list_choice(), None);
    }

    #[test]
    fn list_search_escape_closes_until_the_text_changes() {
        let mut e = typed("Par");
        e.close_list();
        assert!(!e.list_open());
        assert_eq!(e.list_choice(), None, "a closed list commits the typed text");
        e.text = "Pari".into();
        e.update_list();
        assert_eq!(e.list_choice(), Some("Paris - France"));
    }

    #[test]
    fn list_search_prefers_an_exact_entry() {
        let mut e = EditState::new(1, 0, CellRef::new(0, 0), "paris".into(), true, false);
        e.set_list_items(vec!["Paris - France".into(), "Paris".into()], true);
        assert_eq!(e.list_choice(), Some("Paris"));
    }

    #[test]
    fn list_search_waits_for_a_change_when_editing_an_existing_value() {
        let mut e = EditState::new(1, 0, CellRef::new(0, 0), "Paris - France".into(), false, false);
        e.set_list_items(cities(), false);
        assert!(!e.list_open(), "F2 doesn't pop the list up");
        e.text = "Paris".into();
        e.update_list();
        assert!(e.list_open());
    }

    #[test]
    fn list_search_keeps_the_highlight_in_view() {
        let items: Vec<String> = (0..20).map(|i| format!("Item {i}")).collect();
        let mut e = EditState::new(1, 0, CellRef::new(0, 0), "item".into(), true, false);
        e.set_list_items(items, true);
        for _ in 0..10 {
            e.list_step(true);
        }
        let l = e.list.as_ref().map(|l| (l.index, l.top)).unwrap_or_default();
        assert_eq!(l, (10, 10 + 1 - ListSearch::VISIBLE));
        e.list_step(false);
        e.list_step(false);
        e.list_step(false);
        e.list_step(false);
        e.list_step(false);
        e.list_step(false);
        e.list_step(false);
        let l = e.list.as_ref().map(|l| (l.index, l.top)).unwrap_or_default();
        assert_eq!(l, (3, 3));
    }

    #[test]
    fn list_search_keeps_list_order_when_the_exact_entry_is_past_the_cap() {
        let cap = gridcraft_engine::cmd::data::LIST_MATCH_CAP;
        let mut items: Vec<String> = (0..cap + 5).map(|i| format!("Item {i}")).collect();
        items.push("Item".into());
        let mut e = EditState::new(1, 0, CellRef::new(0, 0), "item".into(), true, false);
        e.set_list_items(items, true);
        let (matches, index) = e.list.as_ref().map(|l| (l.matches.clone(), l.index)).unwrap_or_default();
        assert_eq!(matches, (0..cap).collect::<Vec<_>>(), "the first `cap` matches, in list order");
        assert_eq!(index, 0, "the first match stays highlighted");
        assert_eq!(e.list_choice(), Some("Item 0"));
    }

    #[test]
    fn list_search_highlights_an_exact_entry_within_the_cap() {
        let items: Vec<String> = (0..20).map(|i| format!("Item {i}")).chain(["Item".to_string()]).collect();
        let mut e = EditState::new(1, 0, CellRef::new(0, 0), "item".into(), true, false);
        e.set_list_items(items, true);
        let (index, top) = e.list.as_ref().map(|l| (l.index, l.top)).unwrap_or_default();
        assert_eq!(index, 20);
        assert_eq!(top, 21 - ListSearch::VISIBLE, "scrolled into view");
        assert_eq!(e.list_choice(), Some("Item"));
    }

    #[test]
    fn whole_row_and_column_ref_spans() {
        let refs = formula_refs("=SUM(C:C,4:6,$D:$E,Sheet2!7:8)");
        assert_eq!(refs.len(), 4);
        assert_eq!(refs[0].2.a1(), "C:C");
        assert_eq!(refs[1].2.a1(), "4:6");
        assert_eq!(refs[2].2.a1(), "D:E");
        assert_eq!(refs[3].2.a1(), "7:8");
        assert_eq!(refs[3].3.as_deref(), Some("Sheet2"));
    }

    #[test]
    fn inserting_a_union_keeps_each_reference_separately_pointed() {
        let mut edit = EditState::new(1, 0, CellRef::new(0, 0), "=SUM(".into(), true, false);
        edit.insert_ref("C:C");
        edit.append_ref("E:E");
        assert_eq!(edit.text, "=SUM(C:C,E:E");
        assert_eq!(formula_refs(&edit.text).iter().map(|r| r.2.a1()).collect::<Vec<_>>(), ["C:C", "E:E"]);
        assert_eq!(edit.point, Some((9, 12)));
        assert!(edit.can_point());
    }

    #[test]
    fn leading_plus_and_minus_enter_point_mode_immediately() {
        // #4945: keypad entry starts with `+` and points to cells before any second character is typed.
        let mut e = EditState::new(1, 0, CellRef::new(0, 2), "+".into(), true, false);
        assert!(e.is_formula());
        assert!(e.can_point());
        e.insert_ref("A1");
        assert_eq!(e.text, "+A1");
        e.text.push('+');
        e.caret += 1;
        e.point = None;
        assert!(e.can_point());
        e.insert_ref("B1");
        assert_eq!(e.text, "+A1+B1");
        assert_eq!(formula_refs(&e.text).iter().map(|r| r.2.a1()).collect::<Vec<_>>(), ["A1", "B1"]);

        // Bare `-` and signed-number expressions like `-5+` also point; standalone signed numbers do not.
        let minus = EditState::new(1, 0, CellRef::new(0, 2), "-".into(), true, false);
        assert!(minus.is_formula() && minus.can_point());
        let neg_expr = EditState::new(1, 0, CellRef::new(0, 2), "-5+".into(), true, false);
        assert!(neg_expr.is_formula() && neg_expr.can_point());
        for num in ["+5", "-5"] {
            let s = EditState::new(1, 0, CellRef::new(0, 2), num.into(), true, false);
            assert!(!s.is_formula(), "{num}");
            assert!(!s.can_point(), "{num}");
        }
        // Leading `+` never triggers column text AutoComplete.
        let mut sh = gridcraft_engine::model::Sheet::new("Sheet1");
        sh.set_cell(CellRef::new(0, 0), gridcraft_engine::model::Cell::value(gridcraft_engine::core::Value::text("+Total")));
        assert_eq!(column_completion(&sh, CellRef::new(1, 0), "+", gridcraft_engine::formula::FormulaLocale::En, false), None);
    }

    #[test]
    fn signed_decimal_comma_numbers_do_not_enter_point_mode() {
        // In a decimal-comma locale, `-1,` / `-1,5` are number prefixes, not formulas:
        // point mode must not start, or an arrow key would insert a reference instead of
        // committing the number. Signed expressions still point.
        for num in ["-1,", "-1,5", "+1,"] {
            let mut s = EditState::new(1, 0, CellRef::new(0, 2), num.into(), true, false);
            s.locale = gridcraft_engine::formula::FormulaLocale::Es;
            assert!(!s.is_formula(), "{num}");
            assert!(!s.can_point(), "{num}");
        }
        for expr in ["-5+", "+A1+"] {
            let mut s = EditState::new(1, 0, CellRef::new(0, 2), expr.into(), true, false);
            s.locale = gridcraft_engine::formula::FormulaLocale::Es;
            assert!(s.is_formula() && s.can_point(), "{expr}");
        }
    }

    #[test]
    fn grouped_signed_numbers_do_not_enter_point_mode_in_a_decimal_comma_locale() {
        // The commas of `-1,234,567` are en-US grouping, not the locale's decimal
        // separator: commit stores the number as written (-1234567), so the entry is
        // not a formula and must not point — not even with the caret immediately
        // after a grouping comma, where a click would insert a reference into the
        // middle of the number.
        for num in ["-1,234,567", "-1,234", "1,234,567"] {
            let mut s = EditState::new(1, 0, CellRef::new(0, 2), num.into(), true, false);
            s.locale = gridcraft_engine::formula::FormulaLocale::Es;
            assert!(!s.is_formula(), "{num}");
            assert!(!s.can_point(), "{num}");
        }
        let mut s = EditState::new(1, 0, CellRef::new(0, 2), "-1,234,567".into(), true, false);
        s.locale = gridcraft_engine::formula::FormulaLocale::Es;
        s.caret = 3; // immediately after the first grouping comma
        assert!(!s.can_point());
    }

    #[test]
    fn signed_numeric_entries_do_not_trigger_column_completion() {
        // `-$5` typed under a text `-$50` must commit as -5, not complete to -50; the
        // same for a signed percent prefix. Ordinary text still completes.
        let mut sh = gridcraft_engine::model::Sheet::new("Sheet1");
        sh.set_cell(CellRef::new(0, 0), gridcraft_engine::model::Cell::value(gridcraft_engine::core::Value::text("-$50")));
        assert_eq!(column_completion(&sh, CellRef::new(1, 0), "-$5", gridcraft_engine::formula::FormulaLocale::En, false), None);
        let mut sh = gridcraft_engine::model::Sheet::new("Sheet1");
        sh.set_cell(CellRef::new(0, 0), gridcraft_engine::model::Cell::value(gridcraft_engine::core::Value::text("-.5% off")));
        assert_eq!(column_completion(&sh, CellRef::new(1, 0), "-.5%", gridcraft_engine::formula::FormulaLocale::En, false), None);
        let mut sh = gridcraft_engine::model::Sheet::new("Sheet1");
        sh.set_cell(CellRef::new(0, 0), gridcraft_engine::model::Cell::value(gridcraft_engine::core::Value::text("Apple")));
        assert_eq!(column_completion(&sh, CellRef::new(1, 0), "App", gridcraft_engine::formula::FormulaLocale::En, false), Some("Apple".to_string()));
    }

    #[test]
    fn decimal_comma_numbers_do_not_trigger_column_completion() {
        // In a decimal-comma locale, `-,5` is the number -0.5: it must not complete
        // to the text `-,55` stored above it (committing would enter -0.55 instead).
        // Ordinary text in the same locale still completes.
        let es = gridcraft_engine::formula::FormulaLocale::Es;
        let mut sh = gridcraft_engine::model::Sheet::new("Sheet1");
        sh.set_cell(CellRef::new(0, 0), gridcraft_engine::model::Cell::value(gridcraft_engine::core::Value::text("-,55")));
        assert_eq!(column_completion(&sh, CellRef::new(1, 0), "-,5", es, false), None);
        let mut sh = gridcraft_engine::model::Sheet::new("Sheet1");
        sh.set_cell(CellRef::new(0, 0), gridcraft_engine::model::Cell::value(gridcraft_engine::core::Value::text("Manzana")));
        assert_eq!(column_completion(&sh, CellRef::new(1, 0), "Man", es, false), Some("Manzana".to_string()));
    }

    #[test]
    fn decimal_comma_guard_matches_what_commit_accepts() {
        // The guard must read the typed text the way commit will. En-US grouped
        // input (`1,234,567`) is a number even in a decimal-comma locale — its
        // commas are grouping, not the decimal separator — so it must not
        // complete to a longer stored grouped text. `(1,2)` is text in this
        // locale: `formula_locale::canonical`'s number test is a plain f64
        // parse, which rejects parentheses, so its text completion stays.
        let es = gridcraft_engine::formula::FormulaLocale::Es;
        let mut sh = gridcraft_engine::model::Sheet::new("Sheet1");
        sh.set_cell(CellRef::new(0, 0), gridcraft_engine::model::Cell::value(gridcraft_engine::core::Value::text("1,234,567,890")));
        assert_eq!(column_completion(&sh, CellRef::new(1, 0), "1,234,567", es, false), None);
        let mut sh = gridcraft_engine::model::Sheet::new("Sheet1");
        sh.set_cell(CellRef::new(0, 0), gridcraft_engine::model::Cell::value(gridcraft_engine::core::Value::text("(1,2) coordinates")));
        assert_eq!(column_completion(&sh, CellRef::new(1, 0), "(1,2)", es, false), Some("(1,2) coordinates".to_string()));
    }
    #[test]
    fn grouped_signed_numbers_do_not_enter_point_mode() {
        // `-1,234,567` is an en-US grouped number even in a decimal-comma locale:
        // commit stores -1234567. Replacing its grouping commas with `.` would
        // mangle it into `-1.234.567`, which no longer parses as a number, so
        // point mode must not start — a click after a comma would insert a
        // reference instead of committing the number.
        let mut s = EditState::new(1, 0, CellRef::new(0, 2), "-1,234,567".into(), true, false);
        s.locale = gridcraft_engine::formula::FormulaLocale::Es;
        assert!(!s.is_formula());
        s.caret = 3; // just after the first comma
        s.anchor = 3;
        assert!(!s.can_point());
        // The unsigned grouped form and a signed decimal-comma expression behave as before.
        let mut s = EditState::new(1, 0, CellRef::new(0, 2), "-5+".into(), true, false);
        s.locale = gridcraft_engine::formula::FormulaLocale::Es;
        assert!(s.is_formula() && s.can_point());
    }

    #[test]
    fn text_formatted_cells_keep_numeric_column_completion() {
        // In a Text-formatted (`@`) cell, commit stores the typed text verbatim,
        // so numeric-looking input keeps the completion a text commit would use.
        let en = gridcraft_engine::formula::FormulaLocale::En;
        let mut sh = gridcraft_engine::model::Sheet::new("Sheet1");
        sh.set_cell(CellRef::new(0, 0), gridcraft_engine::model::Cell::value(gridcraft_engine::core::Value::text("-$50")));
        assert_eq!(column_completion(&sh, CellRef::new(1, 0), "-$5", en, true), Some("-$50".to_string()));
        assert_eq!(column_completion(&sh, CellRef::new(1, 0), "-$5", en, false), None);
        // The same holds for the locale-canonical check in a decimal-comma locale.
        let es = gridcraft_engine::formula::FormulaLocale::Es;
        let mut sh = gridcraft_engine::model::Sheet::new("Sheet1");
        sh.set_cell(CellRef::new(0, 0), gridcraft_engine::model::Cell::value(gridcraft_engine::core::Value::text("-,55")));
        assert_eq!(column_completion(&sh, CellRef::new(1, 0), "-,5", es, true), Some("-,55".to_string()));
        assert_eq!(column_completion(&sh, CellRef::new(1, 0), "-,5", es, false), None);
    }
}
