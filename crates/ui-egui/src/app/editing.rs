use super::{SheetApp, clean_error, editor, formula_bar, formula_locale, json, now_ms};

/// Why a draft whose sheet was deleted while it was open is dropped.
pub(crate) const DRAFT_SHEET_GONE: &str = "The sheet of the cell being edited was deleted, so the entry was discarded.";

/// Why a draft of Python code that sheet protection hid while it was open is dropped.
pub(crate) const DRAFT_CODE_HIDDEN: &str = "Sheet protection now hides the code of the cell being edited, so the entry was discarded.";

impl SheetApp {
    /// Starts editing the active cell. `text` replaces the content (typing) or pre-fills it.
    pub fn begin_edit(&mut self, text: Option<String>, from_formula_bar: bool) {
        // The source formula is display-only on spill children. Grid replacement keeps its
        // existing behavior, but no formula-bar entry path may edit that displayed formula.
        if from_formula_bar && formula_bar::active_spill_anchor(self).is_some() {
            return;
        }
        if let Err(e) = self.commit_text_box_edit() {
            self.message = Some(("Text Box".into(), clean_error(&e)));
            return;
        }
        // Editing a cell ends Extend and Add mode, as in Excel.
        self.grid.set_selection_mode(crate::grid::SelectionMode::Off);
        let Some(d) = self.session.active() else { return };
        let Some(sh) = d.wb.active() else { return };
        let at = sh.merge_at(d.selection.active).map(|m| m.start).unwrap_or(d.selection.active);
        // A locked cell on a protected sheet can't be entered (Excel's warning, and the engine
        // refuses `cell.set` anyway): refuse before a draft exists, rather than leaving one that
        // can never be committed and blocks Save (#2945).
        if let Some(m) = self.session.locked_cell_message(d.wb.active_sheet(), at) {
            self.message = Some(("GridCraft".into(), m));
            return;
        }
        // A picture has no editable scalar text. Selecting it, F2, or clicking
        // the formula bar must not turn its fallback value into a text edit.
        // Typing still starts an intentional replacement.
        if text.is_none() && sh.cell_pictures.contains_key(&at) {
            return;
        }
        // Editing a Python cell edits its code, in Python mode; typing replaces it as in Excel.
        if text.is_none()
            && let Some(py) = sh.cell(at).and_then(|c| c.py.as_deref())
        {
            // Code hidden on a protected sheet isn't loaded into an edit, and a blank edit would
            // write over it on commit: no edit starts. Typing still replaces the cell.
            if gridcraft_engine::display::formula_hidden(&d.wb, sh, at) {
                return;
            }
            let mut ed = editor::EditState::python(d.uid, d.wb.active_sheet(), at, py.code.clone()).on_sheet(&d.wb);
            ed.numbers = self.session.regional_number_entry().then_some(d.wb.region);
            ed.py_cell = true;
            ed.window = self.session.active_window();
            self.editor = Some(ed);
            self.session.mode = gridcraft_engine::Mode::Edit;
            return;
        }
        // A hidden formula's source isn't loaded into an edit (a blank edit would also write over
        // it on commit): no edit starts. Typing still replaces the cell.
        if text.is_none() && gridcraft_engine::display::formula_hidden(&d.wb, sh, at) {
            return;
        }
        let locale = self.ui.language.formula_locale();
        let current = if sh.cell_pictures.contains_key(&at) {
            String::new()
        } else {
            match sh.cell(at) {
                Some(c) if c.formula.is_some() => formula_locale::display(&c.input_text(), locale, &d.wb, d.wb.active_sheet()),
                _ => gridcraft_engine::display::edit_text(&d.wb, sh, at),
            }
        };
        let (text, replace) = match text {
            Some(t) => (t, true),
            None => (current.clone(), false),
        };
        let mut ed = editor::EditState::new(d.uid, d.wb.active_sheet(), at, text, replace, from_formula_bar).on_sheet(&d.wb);
        ed.window = self.session.active_window();
        ed.locale = locale;
        // The marks the editor text was shown in: the workbook's, so seeding and reading agree.
        ed.numbers = self.session.regional_number_entry().then_some(d.wb.region);
        // A list validation with an in-cell dropdown is searched as the user types; its list
        // replaces column AutoComplete.
        let list = sh
            .validations
            .iter()
            .find(|v| v.kind == gridcraft_engine::model::ValidationKind::List && v.in_cell_dropdown && v.ranges.iter().any(|r| r.contains(at)));
        if let Some(dv) = list {
            // Read within a budget: a list from a huge range must not stall the edit it opens.
            let budget = gridcraft_engine::cmd::data::LIST_SOURCE_BUDGET;
            ed.set_list_source(gridcraft_engine::cmd::data::list_search_source(&d.wb, d.wb.active_sheet(), at, dv, budget), replace);
        } else if replace && self.ui.autocomplete && !ed.is_formula() {
            ed.completion = editor::column_completion(sh, at, &ed.text);
        }
        // Typing over an open dropdown list hands over to the searched list the edit shows; the
        // entries it read (and the workbook version they pin) go with it.
        self.grid.list_picker = None;
        self.grid.list_picker_items = None;
        self.editor = Some(ed);
        self.session.mode = if replace { gridcraft_engine::Mode::Enter } else { gridcraft_engine::Mode::Edit };
    }

    /// Commits the edit; `then` moves the selection (dr, dc) afterwards.
    ///
    /// The draft goes into the window and workbook it was typed in. If another window is
    /// showing, that window stays active afterwards; a draft its own workbook refuses
    /// (validation, a bad formula) brings its window back to the front with the draft still open.
    pub fn commit_edit(&mut self, dr: i64, dc: i64, array: bool, fill_selection: bool) -> bool {
        let Some((doc, window)) = self.editor.as_ref().map(|ed| (ed.doc, ed.window)) else { return true };
        if !self.draft_elsewhere() {
            return self.commit_edit_here(dr, dc, array, fill_selection);
        }
        // Its window, or (when that window closed) its workbook's most recent one.
        let Some(owner) = window.filter(|w| self.session.window(*w).is_some()).or_else(|| self.session.doc_window(doc)) else {
            self.cancel_edit();
            return true;
        };
        let back = self.session.active_window();
        self.session.activate_window(owner);
        if !self.commit_edit_here(dr, dc, array, fill_selection) {
            // Refused: its window stays in front with the draft open and the reason shown.
            return false;
        }
        if let Some(back) = back {
            self.session.activate_window(back);
        }
        true
    }

    /// Function Arguments is open: it mirrors its draft into the cell edit, and only its OK enters it.
    pub(crate) fn function_arguments_open(&self) -> bool {
        self.dialog.as_ref().is_some_and(|d| d.name == "functionArguments")
    }

    /// The cell draft belongs to a window or workbook other than the one showing.
    pub(super) fn draft_elsewhere(&self) -> bool {
        self.editor.as_ref().is_some_and(|ed| {
            self.session.active().map(|d| d.uid) != Some(ed.doc) || ed.window.is_some_and(|w| self.session.active_window() != Some(w))
        })
    }

    /// Commits the cell and text-box drafts, as Enter would, before a command that can show
    /// another workbook or write this one to a file, so a draft never lands in another workbook.
    /// A draft its workbook refuses stays open with the reason shown, and the command doesn't run.
    pub(crate) fn settle_drafts(&mut self) -> Result<(), String> {
        if !self.commit_edit(0, 0, false, false) {
            return Err(self.message.as_ref().map(|(_, m)| m.clone()).unwrap_or_else(|| "The cell being edited can't be entered.".into()));
        }
        self.commit_text_box_edit()
    }

    fn commit_edit_here(&mut self, dr: i64, dc: i64, array: bool, fill_selection: bool) -> bool {
        // Python code goes in through `python.set`, whichever way the edit is committed (the
        // formula bar's Enter button, a click on the sheet).
        if self.editor.as_ref().is_some_and(|e| e.python) {
            let ok = self.commit_python_edit();
            if ok && (dr != 0 || dc != 0) {
                self.move_after_enter(dr, dc);
            }
            return ok;
        }
        let Some(mut ed) = self.editor.take() else { return true };
        self.session.mode = gridcraft_engine::Mode::Ready;
        if !self.follow_draft_sheet(&mut ed) {
            return true;
        }
        // Only an explicit acceptance takes the list's entry; a failed commit asks again.
        let accepted = std::mem::take(&mut ed.list_accept);
        // A list entry is spelled canonically by the list, not typed in the edit's number marks.
        let listed = accepted && ed.list_choice().is_some();
        let text = match (ed.list_choice().filter(|_| accepted), &ed.completion) {
            // The searched validation list's highlighted entry, as the list spells it.
            (Some(choice), _) => choice.to_string(),
            // A code edit commits the code as typed, whatever a completion holds.
            (None, Some(full)) if !ed.python && full.to_lowercase().starts_with(&ed.text.to_lowercase()) => full.clone(),
            _ => ed.text.clone(),
        };
        // F2 then Enter (or a file command) on an untouched draft: nothing to write.
        if !fill_selection && !array && ed.original.as_ref() == Some(&text) {
            if dr != 0 || dc != 0 {
                self.move_after_enter(dr, dc);
            }
            return true;
        }
        // A draft on a cell sheet protection now locks (the sheet was protected while it was
        // open) can't be entered: drop it with the warning instead of keeping it, which would
        // block Save with a draft that can never be committed (#2945).
        if let Some(m) = self.session.locked_cell_message(ed.sheet, ed.cell) {
            self.message = Some(("GridCraft".into(), m));
            return true;
        }
        let text = match self
            .session
            .active()
            .filter(|_| !listed)
            .map(|d| formula_locale::canonical(&text, ed.locale, &d.wb, ed.sheet, ed.cell, ed.numbers))
        {
            Some(Ok(text)) => text,
            Some(Err(error)) => {
                self.message = Some(("GridCraft".into(), formula_locale::entry_error(&text, &error, ed.locale, self.ui.language)));
                self.editor = Some(ed);
                self.session.mode = gridcraft_engine::Mode::Edit;
                return false;
            }
            None => text,
        };
        // Data validation.
        if let Some(d) = self.session.active()
            && let Some((dv, msg)) = gridcraft_engine::cmd::data::check_validation(&d.wb, ed.sheet, ed.cell, &text)
        {
            if dv.error_style == gridcraft_engine::model::ErrorStyle::Stop {
                let title = if dv.error_title.is_empty() { "GridCraft".to_string() } else { dv.error_title.clone() };
                self.message = Some((title, msg));
                self.editor = Some(ed);
                self.session.mode = gridcraft_engine::Mode::Edit;
                return false;
            }
            self.toast = Some((msg, now_ms()));
        }
        // Point mode can leave another sheet active; the edit belongs to the sheet it started on.
        if self.session.active().is_some_and(|d| d.wb.active_sheet() != ed.sheet)
            && let Err(e) = self.session.run("sheet.activate", json!({"sheet": ed.sheet}))
        {
            self.message = Some(("GridCraft".into(), clean_error(&e)));
            self.editor = Some(ed);
            self.session.mode = gridcraft_engine::Mode::Edit;
            return false;
        }
        // Committing nothing into an empty cell changes nothing: no undo step (#1855, Backspace has
        // already cleared the cell as its own step).
        let unchanged = !fill_selection
            && !array
            && text.is_empty()
            && self.session.active().and_then(|d| d.wb.sheet(ed.sheet)).is_some_and(|sh| {
                sh.cell(ed.cell).is_none_or(|c| c.formula.is_none() && c.py.is_none() && c.value == gridcraft_engine::core::Value::Empty)
            });
        let r = if unchanged {
            Ok(json!({}))
        } else if fill_selection {
            self.session.run("range.fill", json!({"input": text}))
        } else {
            self.session.run("cell.set", json!({"cell": ed.cell.a1(), "input": text, "array": array}))
        };
        match r {
            Ok(_) => {
                if dr != 0 || dc != 0 {
                    self.move_after_enter(dr, dc);
                }
                self.after_engine();
                true
            }
            Err(e) => {
                self.message = Some(("GridCraft".into(), clean_error(&e)));
                self.editor = Some(ed);
                self.session.mode = gridcraft_engine::Mode::Edit;
                false
            }
        }
    }

    /// After a command, keeps the open draft on its own sheet: a sheet inserted, deleted or moved
    /// before it (an undo or a macro too) changes which sheet sits at its index. The draft is then
    /// drawn, pointed from and committed on its sheet, and the point-mode anchor, held by sheet
    /// index, is let go. A draft is dropped at once with a message when its sheet is gone, or when
    /// it holds Python code that sheet protection now hides (a draft in Python mode, or one that
    /// began on a Python cell's code): neither editor shows hidden code, as the Python editor
    /// window closes then too. A draft typed over a Python cell holds only what was typed, so it
    /// stays open.
    pub(crate) fn follow_open_draft(&mut self) {
        let Some(ed) = self.editor.as_ref() else { return };
        let Some(d) = self.session.documents().iter().find(|d| d.uid == ed.doc) else { return };
        let order = editor::sheet_order(&d.wb);
        let moved = ed.sheet_uid != 0 && order != ed.sheet_order;
        let found = if moved { ed.sheet_in(&d.wb) } else { Some(ed.sheet) };
        let hidden = found
            .and_then(|i| d.wb.sheet(i))
            .is_some_and(|sh| (ed.python || ed.py_cell) && gridcraft_engine::display::formula_hidden(&d.wb, sh, ed.cell));
        let why = match found {
            None => Some(DRAFT_SHEET_GONE),
            Some(_) if hidden => Some(DRAFT_CODE_HIDDEN),
            Some(_) => None,
        };
        if let Some(why) = why {
            self.editor = None;
            self.session.mode = gridcraft_engine::Mode::Ready;
            self.message = Some(("GridCraft".into(), why.into()));
            return;
        }
        if let (true, Some(sheet), Some(ed)) = (moved, found, self.editor.as_mut()) {
            ed.sheet = sheet;
            ed.sheet_order = order;
            ed.point_anchor = None;
        }
    }

    /// Points a draft being committed at its sheet, found by identity: commands (a sheet inserted
    /// or deleted before it, a move, an undo, a macro) change which sheet sits at its index while
    /// it is open. A draft whose sheet is gone is dropped with a message, as one whose cell
    /// protection locks is, rather than being entered on whichever sheet took its place; `false`
    /// then.
    fn follow_draft_sheet(&mut self, ed: &mut editor::EditState) -> bool {
        let Some(d) = self.session.active() else { return true };
        match ed.sheet_in(&d.wb) {
            Some(sheet) => {
                ed.sheet = sheet;
                true
            }
            None => {
                self.message = Some(("GridCraft".into(), DRAFT_SHEET_GONE.into()));
                false
            }
        }
    }

    /// Commits the edit with an arrow key. The arrow is an ordinary move, so it ends a run of Tabs
    /// instead of continuing it (Right) or going back to its column like Enter (Down), as in Excel.
    pub fn commit_edit_arrow(&mut self, dr: i64, dc: i64) -> bool {
        let run = self.tab_run.take();
        let ok = self.commit_edit(dr, dc, false, false);
        self.tab_run = if ok { None } else { run };
        ok
    }

    pub fn cancel_edit(&mut self) {
        self.editor = None;
        self.session.mode = gridcraft_engine::Mode::Ready;
    }

    /// Starts editing the active cell in Python mode, in the formula bar: its code, or no code
    /// yet for a cell that isn't a Python cell. A cell inside a spill isn't edited, as with the
    /// formula bar's other entry paths.
    pub fn begin_python_edit(&mut self) {
        if formula_bar::active_spill_anchor(self).is_some() {
            return;
        }
        if let Err(e) = self.commit_text_box_edit() {
            self.message = Some(("Text Box".into(), clean_error(&e)));
            return;
        }
        let Some(d) = self.session.active() else { return };
        let Some(sh) = d.wb.active() else { return };
        let at = sh.merge_at(d.selection.active).map(|m| m.start).unwrap_or(d.selection.active);
        // A locked cell on a protected sheet is refused before a draft exists, as `begin_edit`
        // refuses it (#2945).
        if let Some(m) = self.session.locked_cell_message(d.wb.active_sheet(), at) {
            self.message = Some(("GridCraft".into(), m));
            return;
        }
        let py = sh.cell(at).and_then(|c| c.py.as_deref());
        // A Python cell's code hidden on a protected sheet stays out of view, and Python mode
        // doesn't start on it with no code, which a commit would write over the hidden code.
        if py.is_some() && gridcraft_engine::display::formula_hidden(&d.wb, sh, at) {
            return;
        }
        let code = py.map(|py| py.code.clone()).unwrap_or_default();
        // The draft belongs to this window, as `begin_edit`'s do: switching windows commits it here.
        let mut ed = editor::EditState::python(d.uid, d.wb.active_sheet(), at, code).on_sheet(&d.wb);
        ed.numbers = self.session.regional_number_entry().then_some(d.wb.region);
        ed.py_cell = py.is_some();
        ed.window = self.session.active_window();
        self.editor = Some(ed);
        self.session.mode = gridcraft_engine::Mode::Edit;
    }

    /// Ctrl+Alt+Shift+P (and the PY badge): Python mode on or off. An edit in progress keeps its
    /// text; with no edit, Python mode starts on the active cell.
    pub fn toggle_python_mode(&mut self) {
        if self.editor.as_ref().is_some_and(|ed| !ed.python && self.draft_in_spill(ed)) {
            return;
        }
        match self.editor.as_mut() {
            Some(ed) if ed.python => ed.leave_python(),
            Some(ed) => ed.enter_python(),
            None => return self.begin_python_edit(),
        }
        self.session.mode = gridcraft_engine::Mode::Edit;
    }

    /// Whether a draft's cell lies inside another cell's spill. A draft typed there stays an
    /// ordinary entry: Python mode starts on no cell inside a spill, as the formula bar's entry
    /// paths don't.
    pub(crate) fn draft_in_spill(&self, ed: &editor::EditState) -> bool {
        let doc = self.session.documents().iter().find(|d| d.uid == ed.doc);
        doc.and_then(|d| d.wb.sheet(ed.sheet)).is_some_and(|sh| sh.spill_anchor(ed.cell).is_some())
    }

    /// Why Python mode didn't start where a command asked for it: the cell lies inside another
    /// cell's spill, it is locked on a protected sheet, or its code is hidden there.
    pub(crate) fn python_mode_refused(&self) -> String {
        let in_spill = match self.editor.as_ref() {
            Some(ed) => self.draft_in_spill(ed),
            None => formula_bar::active_spill_anchor(self).is_some(),
        };
        if in_spill {
            return "Python mode doesn't start on a cell inside another cell's spill.".into();
        }
        let locked = self.session.active().and_then(|d| {
            let at = d.wb.active().and_then(|sh| sh.merge_at(d.selection.active)).map(|m| m.start).unwrap_or(d.selection.active);
            self.session.locked_cell_message(d.wb.active_sheet(), at)
        });
        locked.unwrap_or_else(|| "Python mode can't start on this cell: its code is hidden on a protected sheet.".into())
    }

    /// Commits a Python mode edit through `python.set`, on the sheet the edit started on; with no
    /// code left, a Python cell is cleared through `cell.set`. When the command refuses (code
    /// longer than a cell holds), its message shows and the edit stays open with the code as
    /// typed.
    pub fn commit_python_edit(&mut self) -> bool {
        let Some(mut ed) = self.editor.take() else { return true };
        self.session.mode = gridcraft_engine::Mode::Ready;
        if !self.follow_draft_sheet(&mut ed) {
            return true;
        }
        // The code of a Python cell committed unchanged: nothing to write (no undo step, the
        // workbook stays clean), as with F2 then Enter on any other cell.
        let code = gridcraft_engine::model::python::normalize_code(&ed.text);
        let old = self.session.active().and_then(|d| d.wb.sheet(ed.sheet)).and_then(|sh| sh.cell(ed.cell)).and_then(|c| c.py.as_deref());
        let python_cell = old.is_some();
        if old.is_some_and(|py| py.code == code) {
            return true;
        }
        // A draft on a cell sheet protection now locks can never be entered: it is dropped with
        // the warning, as `commit_edit_here` drops an ordinary one (#2945).
        if let Some(m) = self.session.locked_cell_message(ed.sheet, ed.cell) {
            self.message = Some(("GridCraft".into(), m));
            return true;
        }
        // No code at all: a Python cell is cleared through cell.set, as an empty entry clears any
        // other cell (code of spaces is still code). On another cell there is nothing to write.
        let r = match (ed.text.is_empty(), python_cell) {
            (true, false) => return true,
            (true, true) => self.session.run("cell.set", json!({"sheet": ed.sheet, "cell": ed.cell.a1(), "input": ""})),
            (false, _) => self.session.run("python.set", json!({"sheet": ed.sheet, "cell": ed.cell.a1(), "code": ed.text})),
        };
        match r {
            Ok(_) => {
                self.after_engine();
                true
            }
            Err(e) => {
                self.message = Some(("GridCraft".into(), clean_error(&e)));
                self.editor = Some(ed);
                self.session.mode = gridcraft_engine::Mode::Edit;
                false
            }
        }
    }

    /// Enter/Tab move inside a multi-cell selection, otherwise to the next cell.
    pub fn move_after_enter(&mut self, dr: i64, dc: i64) {
        // A selection that is just one merged cell moves like one cell (Enter leaves it).
        let multi = self
            .session
            .active()
            .is_some_and(|d| !d.selection.is_single_cell() && !d.wb.active().is_some_and(|sh| d.selection.is_one_merged_cell(sh)));
        // Any other move (arrows, clicks, another sheet) leaves the selection off the cell the
        // last Tab landed on, which ends the run.
        let here = self.session.active().map(|d| (d.uid, d.wb.active_sheet(), d.selection.active));
        let run = self.tab_run.take().filter(|&(uid, sheet, _, at)| here == Some((uid, sheet, at)));
        if multi {
            let fwd = dr > 0 || dc > 0;
            let _ = self.session.run("selection.next", json!({"forward": fwd, "byRow": dc != 0}));
        } else if let (Some((_, _, col, at)), 1, 0) = (run, dr, dc) {
            let back = i64::from(col) - i64::from(at.col);
            let _ = self.session.run("selection.move", json!({"dr": 1, "dc": back}));
        } else {
            let _ = self.session.run("selection.move", json!({"dr": dr, "dc": dc}));
            if dr == 0 && dc != 0 {
                let start = run.map(|r| r.2);
                self.tab_run = self.session.active().and_then(|d| {
                    let (uid, sheet) = (d.uid, d.wb.active_sheet());
                    let col = start.or(here.map(|h| h.2.col))?;
                    Some((uid, sheet, col, d.selection.active))
                });
            }
        }
        self.grid.ensure_visible = true;
    }
}

#[cfg(test)]
mod protected_cell_tests {
    use super::*;
    use gridcraft_engine::Session;
    use gridcraft_engine::core::{CellRef, Value};

    /// A protected sheet whose C2 is unlocked; C2 holds "keep" as the last undo step.
    fn protected_book() -> SheetApp {
        let mut session = Session::new();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        app.run("cell.set", json!({"cell": "C2", "input": "keep"})).unwrap();
        app.run("home.formatCells", json!({"range": "C2", "style": {"protection": {"locked": false}}})).unwrap();
        app.run("review.protectSheet", json!({})).unwrap();
        app
    }

    fn value(app: &SheetApp, a1: &str) -> Value {
        let at = CellRef::parse(a1).unwrap();
        app.session.active().and_then(|d| d.wb.sheet(0)).map(|sh| sh.value(at)).unwrap_or_default()
    }

    fn protected_message(app: &SheetApp) -> Option<&str> {
        app.message.as_ref().map(|(_, m)| m.as_str())
    }

    #[test]
    fn typing_in_a_locked_cell_does_not_leave_a_draft_that_blocks_undo_and_save() {
        let mut app = protected_book();
        assert_eq!(app.session.active().unwrap().selection.active.a1(), "A1", "the locked A1 is the active cell");
        let undo = app.session.active().unwrap().undo.len();
        let dirty = app.session.active().unwrap().is_dirty();

        app.begin_edit(Some("locked".into()), false);

        assert!(app.editor.is_none(), "a locked cell must not open an editor");
        assert!(protected_message(&app).is_some_and(|m| m.contains("protected sheet")), "the warning names the protected sheet");
        assert_eq!(app.session.active().unwrap().undo.len(), undo, "a refused edit adds no undo step");
        assert_eq!(app.session.active().unwrap().is_dirty(), dirty, "a refused edit leaves the workbook as it was");
        assert!(app.run("file.saveBytes", json!({"format": "xlsx"})).is_ok(), "Save is not blocked by a draft that can never be entered");
    }

    #[test]
    fn an_unlocked_cell_on_a_protected_sheet_still_edits_undoes_and_saves() {
        let mut app = protected_book();
        app.run("selection.set", json!({"cell": "C2"})).unwrap();
        app.begin_edit(Some("typed".into()), false);
        assert!(app.editor.is_some(), "an unlocked cell opens its editor");
        assert!(app.commit_edit(0, 0, false, false));
        assert_eq!(value(&app, "C2"), Value::text("typed"));

        assert!(app.run("edit.undo", json!({})).is_ok());
        assert_eq!(value(&app, "C2"), Value::text("keep"), "Undo of the typed edit still works");
        assert!(app.run("file.saveBytes", json!({"format": "xlsx"})).is_ok());
    }

    #[test]
    fn a_draft_that_becomes_locked_is_cancelled_instead_of_staying_open() {
        let mut app = protected_book();
        app.run("selection.set", json!({"cell": "C2"})).unwrap();
        app.begin_edit(Some("typed".into()), false);
        // The sheet is unprotected, C2 locked, and the sheet protected again while the draft is open.
        app.run("review.unprotectSheet", json!({})).unwrap();
        app.run("home.formatCells", json!({"range": "C2", "style": {"protection": {"locked": true}}})).unwrap();
        app.run("review.protectSheet", json!({})).unwrap();

        assert!(app.commit_edit(0, 0, false, false), "the refused draft is handled, not left open");
        assert!(app.editor.is_none());
        assert!(protected_message(&app).is_some_and(|m| m.contains("protected sheet")));
        assert_eq!(value(&app, "C2"), Value::text("keep"));
        assert!(app.run("file.saveBytes", json!({"format": "xlsx"})).is_ok());
    }
}

#[cfg(test)]
mod localized_formula_entry_tests {
    use super::*;
    use egui_kittest::kittest::{NodeT as _, Queryable as _};
    use gridcraft_engine::Session;

    #[test]
    fn formula_parse_message_is_accessible_and_keeps_the_original_draft() {
        let mut session = Session::new();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        app.ui.language = crate::i18n::Language::Es;
        let formula = "=SUMA(1,2,3)";

        app.begin_edit(Some(formula.into()), false);
        assert!(!app.commit_edit(0, 0, false, false));
        assert_eq!(app.editor.as_ref().map(|ed| ed.text.as_str()), Some(formula));
        let message = app.message.as_ref().map(|(_, text)| text.clone()).expect("failed entry shows a message");
        assert!(message.starts_with("Hay un problema con esta fórmula:"), "{message}");
        assert!(message.contains("“=SUMA(1,2,3)”"), "{message}");
        assert!(message.contains("“;” entre los argumentos de función"), "{message}");

        // The existing message modal exposes its displayed text as an accessible label, while
        // the editor remains open so keyboard and assistive-technology users can correct it.
        let harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(500.0, 300.0))
            .with_context_setup(|ctx| {
                let _guard = crate::fonts::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                ctx.set_fonts(crate::theme::pinned_font_definitions());
                crate::theme::apply(ctx, false);
            })
            .build_ui_state(|ui, app: &mut SheetApp| crate::widgets::message_box(app, ui.ctx()), app);
        harness.check_accessibility();
        let _ = harness.get_by_label(&message).accesskit_node().locate();
        assert_eq!(harness.state().editor.as_ref().map(|ed| ed.text.as_str()), Some(formula));
    }
}

#[cfg(test)]
mod merged_cell_enter_tests {
    use super::*;
    use gridcraft_engine::Session;

    #[test]
    fn enter_and_tab_leave_a_selected_merged_cell_and_keep_the_tab_run() {
        let mut session = Session::new();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        app.run("selection.set", json!({"range": "B2:C3"})).unwrap();
        app.run("home.mergeCells", json!({})).unwrap();
        let sel = |app: &SheetApp| app.session.active().map(|d| d.selection.a1()).unwrap_or_default();
        for ((dr, dc), want) in [((1, 0), "B4"), ((-1, 0), "B1"), ((0, 1), "D2"), ((0, -1), "A2")] {
            app.run("selection.set", json!({"cell": "B2"})).unwrap();
            assert_eq!(sel(&app), "B2:C3");
            app.move_after_enter(dr, dc);
            assert_eq!(sel(&app), want, "Enter/Tab ({dr},{dc}) from the merged cell B2:C3");
        }
        // A Tab run through the merged cell goes on past it: Enter then goes back to the column
        // the run started in, on the next row.
        app.tab_run = None; // the Shift+Tab above ended on A2 and started a run there
        app.run("selection.set", json!({"cell": "A2"})).unwrap();
        app.move_after_enter(0, 1);
        assert_eq!(sel(&app), "B2:C3");
        app.move_after_enter(0, 1);
        assert_eq!(sel(&app), "D2");
        app.move_after_enter(1, 0);
        assert_eq!(sel(&app), "A3");
        // Enter straight from the merged cell in a Tab run leaves it below its bottom edge and
        // still goes back to the run's start column.
        app.tab_run = None;
        app.run("selection.set", json!({"cell": "A2"})).unwrap();
        app.move_after_enter(0, 1);
        assert_eq!(sel(&app), "B2:C3");
        app.move_after_enter(1, 0);
        assert_eq!(sel(&app), "A4");
    }

    #[test]
    fn enter_from_a_merged_cell_in_a_tab_run_skips_a_hidden_row_and_keeps_the_column() {
        let mut session = Session::new();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        app.run("selection.set", json!({"range": "D2:E3"})).unwrap();
        app.run("home.mergeCells", json!({})).unwrap();
        app.run("selection.set", json!({"range": "A4"})).unwrap();
        app.run("home.hideRows", json!({})).unwrap();
        let sel = |app: &SheetApp| app.session.active().map(|d| d.selection.a1()).unwrap_or_default();
        app.run("selection.set", json!({"cell": "C2"})).unwrap();
        app.move_after_enter(0, 1);
        assert_eq!(sel(&app), "D2:E3");
        // Row 4 is hidden: Enter lands on C5, the run's column, not B5.
        app.move_after_enter(1, 0);
        assert_eq!(sel(&app), "C5");
    }
}

#[cfg(test)]
mod regional_number_tests {
    use super::*;
    use gridcraft_engine::core::{CellRef, Region, Value, region::EN_US};

    static CUSTOM: Region = Region { decimal: ',', group: '\u{202f}', ..EN_US };

    #[test]
    fn custom_system_marks_round_trip_between_cell_and_editor() {
        let mut session = gridcraft_engine::Session::new();
        session.set_system_region(&CUSTOM);
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        app.begin_edit(Some("1\u{202f}234,50".into()), false);
        assert!(app.commit_edit(0, 0, false, false));
        let at = CellRef::new(0, 0);
        {
            let d = app.session.doc().unwrap();
            let sh = d.wb.active().unwrap();
            assert_eq!(sh.value(at), Value::Number(1234.5));
            assert_eq!(gridcraft_engine::display::cell_text(&d.wb, sh, at), "1\u{202f}234,50");
        }
        app.begin_edit(None, true);
        assert_eq!(app.editor.as_ref().map(|ed| ed.text.as_str()), Some("1234,5"));
        assert!(app.commit_edit(0, 0, false, false));
        // Automation is deliberately still canonical. A user who types the wrong mark does not
        // get a plausible but different number by falling through to that parser.
        app.run("cell.set", json!({"cell": "B1", "input": "12.5"})).unwrap();
        app.begin_edit(Some("1.234".into()), false);
        assert!(app.commit_edit(0, 0, false, false));
        let d = app.session.doc().unwrap();
        let sh = d.wb.active().unwrap();
        assert_eq!(sh.value(at), Value::text("1.234"));
        assert_eq!(sh.value(CellRef::new(0, 1)), Value::Number(12.5));
    }

    #[test]
    fn typed_dates_follow_the_region_the_grid_shows() {
        for (tag, typed, (y, m, d)) in [("en-GB", "01/02/2024", (2024, 2, 1)), ("de-DE", "05.12.2026", (2026, 12, 5))] {
            let mut session = gridcraft_engine::Session::new();
            session.set_system_region(gridcraft_engine::core::region::find(tag).unwrap());
            session.new_workbook();
            let mut app = SheetApp::new(session, Default::default());
            app.begin_edit(Some(typed.into()), false);
            assert!(app.commit_edit(0, 0, false, false), "{:?}", app.message);
            let serial = gridcraft_engine::core::date::serial_from_ymd(gridcraft_engine::core::DateSystem::D1900, y, m, d).unwrap();
            assert_eq!(a1(&app), Value::Number(serial), "{typed} in {tag}");
            let doc = app.session.doc().unwrap();
            let sh = doc.wb.active().unwrap();
            assert_eq!(gridcraft_engine::display::cell_text(&doc.wb, sh, CellRef::new(0, 0)), typed, "shown as typed");
            // F2 shows it the same way and Enter keeps it.
            assert_eq!(gridcraft_engine::display::edit_text(&doc.wb, sh, CellRef::new(0, 0)), typed);
        }
    }

    #[test]
    fn year_less_typed_dates_follow_the_region_and_survive_f2() {
        use gridcraft_engine::core::{DateSystem, date::datetime_from_serial, parse::current_year};
        // 11/12 is 11 December where the day comes first and 12 November where the month does.
        for (tag, typed, (month, day)) in
            [("it-IT", "11/12", (12, 11)), ("en-GB", "11/12", (12, 11)), ("de-DE", "11.12", (12, 11)), ("en-US", "11/12", (11, 12))]
        {
            let mut session = gridcraft_engine::Session::new();
            session.set_system_region(gridcraft_engine::core::region::find(tag).unwrap());
            session.new_workbook();
            let mut app = SheetApp::new(session, Default::default());
            // The clock decides the year, so it is read on both sides of the entry.
            let before = current_year();
            app.begin_edit(Some(typed.into()), false);
            // Enter in the Tab direction: the selection moves to B1 for the second entry below.
            assert!(app.commit_edit(0, 1, false, false), "{:?}", app.message);
            let after = current_year();
            assert_eq!(app.session.doc().unwrap().selection.active, CellRef::new(0, 1), "{typed} in {tag}");
            let Value::Number(serial) = a1(&app) else { panic!("{typed} in {tag} is {:?}", a1(&app)) };
            let date = datetime_from_serial(DateSystem::D1900, serial).unwrap();
            assert_eq!((date.month, date.day), (month, day), "{typed} in {tag}");
            assert!((before..=after).contains(&i64::from(date.year)), "{typed} in {tag}: year {}", date.year);
            // F2 shows text that, entered again, is the same date. The text itself is not pinned.
            let shown = {
                let doc = app.session.doc().unwrap();
                gridcraft_engine::display::edit_text(&doc.wb, doc.wb.active().unwrap(), CellRef::new(0, 0))
            };
            app.begin_edit(Some(shown.clone()), false);
            assert!(app.commit_edit(0, 0, false, false), "{:?}", app.message);
            let doc = app.session.doc().unwrap();
            assert_eq!(doc.wb.active().unwrap().value(CellRef::new(0, 1)), Value::Number(serial), "{typed} in {tag}, F2 text {shown:?}");
        }
    }

    #[test]
    fn a_signed_formula_language_decimal_stays_text_under_regional_marks() {
        // Spanish formulas write 1,5; an en-US regional format writes 1.5. Neither -1,5 nor 1,5 is a number.
        let mut session = gridcraft_engine::Session::new();
        session.set_system_region(&EN_US);
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        app.ui.language = crate::i18n::Language::Es;
        app.begin_edit(Some("-1,5".into()), false);
        assert!(app.commit_edit(0, 0, false, false), "{:?}", app.message);
        assert_eq!(a1(&app), Value::text("-1,5"));
    }

    fn custom_app() -> SheetApp {
        let mut session = gridcraft_engine::Session::new();
        session.set_system_region(&CUSTOM);
        session.new_workbook();
        SheetApp::new(session, Default::default())
    }

    fn a1(app: &SheetApp) -> Value {
        app.session.doc().unwrap().wb.active().unwrap().value(CellRef::new(0, 0))
    }

    #[test]
    fn a_region_change_neither_commits_nor_reinterprets_an_open_edit() {
        // From the desktop command layer: the draft stays open, the user still decides.
        let mut app = custom_app();
        app.begin_edit(Some("1,5".into()), false);
        app.run("app.region", json!({"region": "en-US"})).unwrap();
        assert!(app.editor.is_some(), "changing the region does not enter the draft");
        assert!(app.commit_edit(0, 0, false, false));
        assert_eq!(a1(&app), Value::Number(1.5), "typed with a decimal comma, read with one");
        // From a script, which reaches the engine directly.
        let mut app = custom_app();
        app.begin_edit(Some("2,5".into()), false);
        app.session.execute("app.region", json!({"region": "en-US"})).unwrap();
        assert!(app.commit_edit(0, 0, false, false));
        assert_eq!(a1(&app), Value::Number(2.5));
    }

    #[test]
    fn an_accepted_list_entry_keeps_its_canonical_number() {
        let mut app = custom_app();
        app.run("range.setValues", json!({"range": "H1", "values": [[1.5], [2]]})).unwrap();
        app.run("data.validation", json!({"range": "A1", "type": "list", "formula1": "=$H$1:$H$2", "dropdown": true, "errorStyle": "stop"})).unwrap();
        app.run("selection.set", json!({"cell": "A1"})).unwrap();
        app.begin_edit(Some("1".into()), false);
        let ed = app.editor.as_mut().unwrap();
        assert_eq!(ed.list_choice(), Some("1.5"));
        ed.list_accept = true;
        assert!(app.commit_edit(0, 0, false, false), "{:?}", app.message);
        assert_eq!(a1(&app), Value::Number(1.5));
    }

    #[test]
    fn an_accepted_list_entry_is_not_converted_by_the_formula_language() {
        // Spanish formula syntax reads `1,5` as a number; the list's text entry must stay as is.
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        app.run("range.setValues", json!({"range": "H1", "values": [["1,5"], ["2,5"]]})).unwrap();
        app.run("data.validation", json!({"range": "A1", "type": "list", "formula1": "=$H$1:$H$2", "dropdown": true, "errorStyle": "stop"})).unwrap();
        app.run("selection.set", json!({"cell": "A1"})).unwrap();
        app.ui.language = crate::i18n::Language::Es;
        app.begin_edit(Some("1".into()), false);
        let ed = app.editor.as_mut().unwrap();
        assert_eq!(ed.list_choice(), Some("1,5"));
        ed.list_accept = true;
        assert!(app.commit_edit(0, 0, false, false), "{:?}", app.message);
        assert_eq!(a1(&app), Value::text("1,5"));
    }

    #[test]
    fn an_edit_reads_back_in_the_marks_its_text_was_shown_in() {
        // A failed script can restore a workbook's old region while the session keeps the new one.
        let mut app = custom_app();
        app.run("cell.set", json!({"cell": "A1", "input": "1.5"})).unwrap();
        std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().wb).region = &EN_US;
        app.begin_edit(None, false);
        let ed = app.editor.as_mut().unwrap();
        assert_eq!(ed.text, "1.5", "seeded in the workbook's marks");
        ed.text = "2.5".into();
        assert!(app.commit_edit(0, 0, false, false), "{:?}", app.message);
        assert_eq!(a1(&app), Value::Number(2.5));
    }

    #[test]
    fn a_draft_started_in_python_mode_keeps_the_regional_marks() {
        let mut app = custom_app();
        app.begin_python_edit();
        app.toggle_python_mode();
        let ed = app.editor.as_mut().unwrap();
        assert!(!ed.python);
        ed.text = "1,5".into();
        assert!(app.commit_edit(0, 0, false, false), "{:?}", app.message);
        assert_eq!(a1(&app), Value::Number(1.5));
    }
}
