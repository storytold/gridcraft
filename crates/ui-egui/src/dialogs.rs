//! Dialogs. Simple dialogs are forms (fields → a command with params); Format Cells, Insert
//! Function, Find & Replace, Sort, Name Manager and the command palette are custom.
//!
//! Every dialog is also reachable programmatically: `ui.dialog {name}` opens one,
//! `ui.dialog.set {field, value}` edits a field and `ui.dialog.confirm` presses OK.

use egui::{Color32, Key, Sense, Stroke, StrokeKind, vec2};

use crate::icons::{self, Icon};
use gridcraft_engine::core::{CellRef, RangeRef};
use gridcraft_engine::model::Orientation;
use serde_json::{Map, Value as Json, json};

use crate::SheetApp;
use crate::theme;

mod about;
mod analysis;
mod charts;
mod command_search;
mod cond_format_rules;
mod data;
mod find;
mod format_cells;
mod function_arguments;
mod insert_function;
mod names;
mod paste;
mod ref_edit;
mod reports;
mod show;
mod sort_dialog;
mod spelling;
mod zoom;

use analysis::toolpak_defaults;
use charts::select_chart;
use data::{abs, data_validation_fields, from_clipboard_form, remove_duplicates_range, validation_defaults};
use find::go_to_entries;
pub(crate) use names::insert_name;
use names::pasteable_names;
pub(crate) use ref_edit::SHEET_DELETED;
pub(crate) use show::build_params;
pub use show::show;
pub(crate) use sort_dialog::{grid_sense, refuse_sheet_change};
use zoom::zoom_preset;

/// A form field. `Ref` is a range reference that can also be picked by selecting on the grid
/// (a RefEdit box).
#[derive(Clone, Debug, PartialEq)]
pub enum Field {
    Text { key: &'static str, label: &'static str },
    Ref { key: &'static str, label: &'static str },
    Password { key: &'static str, label: &'static str },
    Number { key: &'static str, label: &'static str },
    Choice { key: &'static str, label: &'static str, options: Vec<(&'static str, &'static str)> },
    Check { key: &'static str, label: &'static str },
    Note(String),
}

#[derive(Clone, Debug)]
pub struct Dialog {
    pub name: String,
    pub title: String,
    pub fields: Vec<Field>,
    pub values: Map<String, Json>,
    /// Command to run on OK (params = values, transformed by `build`).
    pub command: Option<&'static str>,
    pub tab: String,
    pub search: String,
    pub list_index: usize,
    /// Custom Sort's own state: the selection to restore and the column choices.
    sort: sort_dialog::State,
    pub result: Option<Json>,
    /// "Show password" is ticked: password fields show their text.
    pub show_password: bool,
    /// The first text or number field still has to take keyboard focus (set when a form opens,
    /// used once): like Excel, Column Width opens ready to type, its value selected.
    focus_first_field: bool,
    picture_inbox: Option<crate::Inbox>,
    /// The workbook and sheet that a dialog with a fixed target was opened on.
    /// The worksheet the dialog was opened on, by its identity (document uid, sheet uid): an index
    /// would name a different sheet once one before it is deleted.
    view_target: Option<(u64, u64)>,
    /// Create from Selection's original workbook and worksheet identity.
    name_selection_target: Option<(u64, u64)>,
    /// Page Setup's original workbook and worksheet identity.
    page_setup_target: Option<(u64, u64)>,
    /// The dialog this one was opened from (Name Manager › New…): it comes back when this closes.
    back: Option<Box<Dialog>>,
    /// Open Hyperlink: the address the prompt shows, which OK opens. Private, unlike `values`, so
    /// `ui.dialog.set` can't swap it behind the text the user reads (#2181).
    link: Option<String>,
    /// Save Workbook: the save the question holds back. Not in `values`, as for `link`.
    save: Option<crate::state::PendingSave>,
    pub(crate) focus_initialized: bool,
    /// The formula box that takes references clicked or dragged on the grid (New Formatting Rule).
    pick: Option<RefPick>,
    /// The linked cell's initial display text; unchanged text must not replace a number or formula.
    original_link_text: Option<String>,
    /// The state of the dialog's reference boxes (RefEdit).
    refs: ref_edit::RefBoxes,
    /// Defaults that name the worksheet the dialog was opened on, by identity: an untouched
    /// value follows that sheet's current name, while an edited one stays as typed.
    sheet_defaults: Vec<SheetDefault>,
}

/// A sheet-qualified value captured from the worksheet a dialog opened on.
#[derive(Clone, Debug)]
struct SheetDefault {
    key: &'static str,
    sheet: (u64, u64),
    /// The last value this resolver wrote (initially the dialog's opening default): an untouched
    /// default still equals it after a failed confirmation, so a retry keeps following the sheet.
    value: String,
    target: SheetDefaultTarget,
}

#[derive(Clone, Debug)]
enum SheetDefaultTarget {
    /// A range body qualified by the worksheet's current name.
    Range(String),
    /// A named table bound to the table it was when the dialog opened.
    Table { uid: u64, id: u32, range: RangeRef, headers: Vec<String> },
}

/// A formula box in point mode, as in Excel: a click on the grid writes the cell's absolute
/// reference at the caret instead of selecting it, and a drag grows it into a range.
#[derive(Clone, Debug)]
struct RefPick {
    key: &'static str,
    /// The sheet the dialog was opened on, by name: its index changes when sheets are inserted or
    /// moved while the dialog is open. References to another sheet carry that sheet's name.
    sheet: String,
    /// Caret (char index), mirrored from the text box while it has the keyboard.
    caret: usize,
    /// The reference last inserted (byte span), replaced by the next click or the drag.
    point: Option<(usize, usize)>,
    anchor: CellRef,
    /// Give the box the keyboard back, caret after the reference, on the next frame.
    refocus: bool,
    /// The selection the rule applies to, fixed when the dialog opened as Excel's "Applies to":
    /// pointing on another sheet must not move the rule there.
    applies_to: String,
}

impl Dialog {
    pub fn name(&self) -> &str {
        &self.name
    }

    fn name_selection_edge_counts(&self) -> Option<(u32, u32)> {
        let checked = |key: &str| self.values.get(key).and_then(Json::as_bool).map(u32::from);
        Some((checked("top")? + checked("bottom")?, checked("left")? + checked("right")?))
    }

    fn has_name_selection_edge(&self) -> bool {
        self.name_selection_edge_counts().is_some_and(|counts| counts != (0, 0))
    }

    /// The worksheet the dialog was opened on, when it targets one: a picture dialog must not be
    /// confirmed after the user switches sheets.
    pub(crate) fn targets_view(&self) -> Option<(u64, u64)> {
        self.view_target
    }

    /// Re-qualifies untouched sheet-qualified defaults with their worksheet's current name: a
    /// rename while the dialog stays open must not redirect the command to another sheet that
    /// took the old name. Values the user edited are kept as typed.
    fn resolve_sheet_defaults(&mut self, app: &SheetApp) -> Result<(), String> {
        let Dialog { values, sheet_defaults, .. } = self;
        for def in sheet_defaults {
            if values.get(def.key).and_then(Json::as_str) != Some(def.value.as_str()) {
                continue;
            }
            let Some(doc) = app.session.documents().iter().find(|d| d.uid == def.sheet.0) else {
                return Err(SHEET_DELETED.into());
            };
            let Some(sh) = doc.wb.sheets.iter().find(|s| s.uid.get() == def.sheet.1) else {
                return Err(SHEET_DELETED.into());
            };
            let resolved = match &def.target {
                SheetDefaultTarget::Range(body) => {
                    format!("{}!{}", gridcraft_engine::formula::quote_sheet(&sh.name), body)
                }
                SheetDefaultTarget::Table { uid, id, range, headers } => {
                    let Some(table) = sh.tables.iter().find(|t| {
                        t.uid.get() == *uid
                            && t.id == *id
                            && t.range == *range
                            && t.columns.iter().map(|c| c.name.as_str()).eq(headers.iter().map(String::as_str))
                    }) else {
                        return Err("The table this dialog listed is no longer the same: open Recommended PivotTables again.".into());
                    };
                    table.name.clone()
                }
            };
            values.insert(def.key.into(), json!(resolved.clone()));
            def.value = resolved;
        }
        Ok(())
    }

    /// Refuses a PivotChart selection whose report changed while the chooser stayed open: a report
    /// deleted and replaced with the same numeric id must not be charted as the displayed one.
    fn validate_pivot_chart(&self, app: &mut SheetApp) -> Result<(), String> {
        // The empty chooser registers no command and refuses confirmation with that message.
        if self.name != "pivotChart" || self.command.is_none() {
            return Ok(());
        }
        let Some(selected) = self.values.get("pivot").filter(|v| !v.is_null()) else {
            return Err("Choose a PivotTable to chart, or cancel the dialog.".into());
        };
        let Some(shown) = self.result.as_ref().and_then(Json::as_array).and_then(|rows| rows.iter().find(|p| p.get("id") == Some(selected))) else {
            return Err("The selected PivotTable is no longer in the list: open PivotChart again.".into());
        };
        let live = app.session.run("pivot.list", json!({})).map_err(|e| format!("PivotTables could not be read: {e}"))?;
        let now = live.as_array().and_then(|rows| rows.iter().find(|p| p.get("id") == Some(selected)));
        if now != Some(shown) {
            return Err("The selected PivotTable changed or was deleted: open PivotChart again.".into());
        }
        Ok(())
    }

    /// Resolves sheet-qualified defaults and checks chooser choices before the dialog's command
    /// runs: both the window's OK and `ui.dialog.confirm` call this.
    pub(crate) fn validate_confirm(&mut self, app: &mut SheetApp) -> Result<(), String> {
        self.resolve_sheet_defaults(app)?;
        self.validate_pivot_chart(app)
    }

    pub(crate) fn validate_name_selection(&self, app: &SheetApp) -> Result<(), String> {
        if self.name != "createFromSelection" {
            return Ok(());
        }
        if self.name_selection_target.is_none() || self.name_selection_target != app.sheet_key() {
            return Err("Return to the original worksheet to create names, or cancel and choose another range.".into());
        }
        let Some((rows, cols)) = self.name_selection_edge_counts() else {
            return Err("Label edge options must be true or false.".into());
        };
        if (rows, cols) == (0, 0) {
            return Err("Select an edge to create names.".into());
        }
        let Some(range) = self.values.get("range").and_then(Json::as_str).and_then(RangeRef::parse) else {
            return Err("Select a valid range to create names.".into());
        };
        if range.height() <= rows || range.width() <= cols {
            return Err("Choose label edges that leave at least one data cell.".into());
        }
        Ok(())
    }

    /// Sets a form value. In Zoom, a Magnification choice is also the percentage `view.zoom`
    /// stores, a typed percentage selects Custom, and Fit selection makes OK run
    /// `view.zoomToSelection` (its view size was captured when the dialog opened).
    pub(crate) fn set_value(&mut self, key: &str, value: Json) {
        if self.name == "zoom" {
            match key {
                "preset" => match value.as_str() {
                    Some("fit") => self.command = Some("view.zoomToSelection"),
                    Some(s) => {
                        self.command = Some("view.zoom");
                        if let Ok(p) = s.parse::<f64>() {
                            self.values.insert("percent".into(), json!(p));
                        }
                    }
                    None => {}
                },
                "percent" => {
                    self.command = Some("view.zoom");
                    self.values.insert("preset".into(), json!(zoom_preset(value.as_f64().unwrap_or(0.0))));
                }
                _ => {}
            }
        }
        // Typing a separator in From Clipboard's Other box chooses Other.
        if self.name == "fromClipboard" && key == "other" && value.as_str().is_some_and(|s| !s.is_empty()) {
            self.values.insert("separator".into(), json!("other"));
        }
        // The Recommended PivotTables pin and source are what the dialog listed: a control sets the
        // row (`apply`), never the pin or source behind the shown suggestions.
        if self.name == "recommendedPivotTables" && matches!(key, "suggestion" | "source") {
            return;
        }
        // Recommended PivotTables applies the suggestion it shows: choosing another index re-pins
        // the suggestion from the list, so OK never applies the one that was first.
        if self.name == "recommendedPivotTables" && key == "apply" {
            // Only an index naming a suggestion in the dialog's list is a choice: a truncated value
            // or one past the list registers neither the index nor a pin, so OK cannot apply a
            // recipe the list never showed.
            let picked = value.as_u64().and_then(|v| usize::try_from(v).ok()).and_then(|i| {
                self.result.as_ref().and_then(|r| r.get("suggestions")).and_then(Json::as_array).and_then(|l| l.get(i)).cloned().map(|sug| (i, sug))
            });
            match picked {
                Some((i, sug)) => {
                    self.list_index = i;
                    self.values.insert("apply".into(), value);
                    self.values.insert("suggestion".into(), sug);
                }
                None => {
                    // No row is the choice any more: the list highlights nothing and OK sends none.
                    self.values.remove("apply");
                    self.values.remove("suggestion");
                    self.list_index = usize::MAX;
                }
            }
            return;
        }
        self.values.insert(key.into(), value);
    }

    /// The reference box the dialog is collapsed to, if any.
    pub fn collapsed(&self) -> Option<&str> {
        self.refs.collapsed.as_deref()
    }

    /// Collapses the dialog to its reference box `key` and starts picking into it, as the box's
    /// collapse button does.
    pub fn collapse_to(&mut self, app: &SheetApp, key: &str) {
        ref_edit::begin_pick(app, self, key);
        self.refs.collapsed = Some(key.to_string());
    }

    /// Ends picking into the dialog's reference boxes and puts back the sheet and selection from
    /// before picking began, as closing the dialog does. Fails when the dialog's sheet could not
    /// be shown again (a text-box draft on the picked sheet could not be saved): a dialog about
    /// to run its command must then stay open instead.
    pub(crate) fn end_pick(&mut self, app: &mut SheetApp) -> Result<(), String> {
        ref_edit::end_pick(app, self)
    }

    /// Whether the dialog's own sheet is protected, for a dialog with reference boxes and while
    /// that sheet exists (the sheet [`Self::end_pick`] shows again); `None` otherwise.
    pub(crate) fn home_sheet_protected(&self, app: &SheetApp) -> Option<bool> {
        ref_edit::home_sheet_protected(app, self)
    }

    /// Whether the sheet a dialog with reference boxes was opened on was deleted while it was
    /// open: OK is then refused with [`SHEET_DELETED`], since references without a sheet name
    /// have nothing to refer to.
    pub(crate) fn home_sheet_deleted(&mut self, app: &SheetApp) -> bool {
        ref_edit::home_sheet_deleted(app, self)
    }

    /// A press on the grid that selects cells: the reference box being picked into takes the
    /// selection on this frame even when it is unchanged (a click on the cell already selected).
    pub(crate) fn note_selecting_press(&mut self) {
        ref_edit::note_selecting_press(self);
    }

    /// Whether a reference box is the one grid selections fill: a click on the grid is then a
    /// pick, and a second click on the same cell does not edit the cell.
    pub(crate) fn ref_box_picks(&self) -> bool {
        ref_edit::picks(self)
    }

    /// Whether a click on the grid goes to a formula box of this dialog rather than the selection.
    pub fn picks_references(&self) -> bool {
        self.pick.is_some()
    }

    /// A click (`extend` false) or a drag reaching `cell`: writes the absolute reference at the
    /// formula box's caret, replacing the reference the press inserted, as in the formula bar's
    /// point mode. An empty box starts with `=`. After an operand there is no place for a
    /// reference, so nothing changes. `active_sheet` names the sheet shown when it is not the
    /// dialog's own.
    pub fn pick_reference(&mut self, cell: CellRef, active_sheet: &str, extend: bool) {
        let Some(pick) = self.pick.as_mut() else { return };
        let text = self.values.get(pick.key).and_then(Json::as_str).unwrap_or("").to_string();
        let mut ed = crate::editor::EditState::new(0, 0, cell, text, true, false);
        ed.caret = pick.caret.min(ed.text.chars().count());
        ed.point = pick.point;
        if ed.text.trim().is_empty() {
            ed.text = "=".into();
            ed.caret = 1;
            ed.point = None;
        }
        if !ed.can_point() {
            return;
        }
        if !extend {
            pick.anchor = cell;
        }
        let range = abs(&RangeRef::new(pick.anchor, cell));
        let reference = if active_sheet.eq_ignore_ascii_case(&pick.sheet) {
            range
        } else {
            format!("{}!{range}", gridcraft_engine::formula::quote_sheet(active_sheet))
        };
        ed.insert_ref(&reference);
        pick.caret = ed.caret;
        pick.point = ed.point;
        pick.refocus = true;
        self.values.insert(pick.key.into(), json!(ed.text));
    }

    /// Creates a command-backed form with its initial field values.
    fn form(name: &str, title: &str, command: &'static str, fields: Vec<Field>, defaults: Json) -> Dialog {
        Dialog {
            name: name.into(),
            title: title.into(),
            fields,
            values: defaults.as_object().cloned().unwrap_or_default(),
            command: Some(command),
            tab: String::new(),
            search: String::new(),
            list_index: 0,
            sort: Default::default(),
            result: None,
            show_password: false,
            focus_first_field: true,
            picture_inbox: None,
            view_target: None,
            name_selection_target: None,
            page_setup_target: None,
            back: None,
            link: None,
            save: None,
            focus_initialized: false,
            pick: None,
            original_link_text: None,
            refs: ref_edit::RefBoxes::default(),
            sheet_defaults: Vec::new(),
        }
    }

    /// Creates a dialog whose body handles its own controls instead of a standard form.
    pub(crate) fn custom(name: &str, title: &str, defaults: Json) -> Dialog {
        Dialog {
            name: name.into(),
            title: title.into(),
            fields: vec![],
            values: defaults.as_object().cloned().unwrap_or_default(),
            command: None,
            tab: String::new(),
            search: String::new(),
            list_index: 0,
            sort: Default::default(),
            result: None,
            show_password: false,
            focus_first_field: false,
            picture_inbox: None,
            view_target: None,
            name_selection_target: None,
            page_setup_target: None,
            back: None,
            link: None,
            save: None,
            focus_initialized: false,
            pick: None,
            original_link_text: None,
            refs: ref_edit::RefBoxes::default(),
            sheet_defaults: Vec::new(),
        }
    }

    /// Opens the named dialog with defaults from the active workbook, including a cell's stored hyperlink.
    /// The save the Save Workbook question holds back.
    pub(crate) fn pending_save(&self) -> Option<crate::state::PendingSave> {
        self.save.clone()
    }

    /// The question a save asks first about what it would lose.
    pub(crate) fn save_loss(pending: crate::state::PendingSave) -> Dialog {
        Dialog { save: Some(pending), ..Dialog::custom("saveLoss", "Save Workbook", json!({})) }
    }

    pub(crate) fn validate_page_setup_target(&self, app: &SheetApp) -> Result<(), String> {
        if self.name == "pageSetup" && (self.page_setup_target.is_none() || self.page_setup_target != app.sheet_key()) {
            return Err("Return to the original worksheet to apply page setup, or cancel and reopen Page Setup.".into());
        }
        Ok(())
    }

    fn page_setup(app: &SheetApp) -> Dialog {
        use Field::{Choice, Number};

        // Open on the active sheet's saved settings and apply them in one undo step.
        let (margins, order, orientation, draft) = app
            .session
            .active()
            .and_then(|d| d.wb.active())
            .map(|s| (s.print.margins, s.print.page_order, s.print.orientation, s.print.draft))
            .unwrap_or(([0.7, 0.7, 0.75, 0.75, 0.3, 0.3], Default::default(), Orientation::Portrait, false));
        let orientation = match orientation {
            Orientation::Portrait => "portrait",
            Orientation::Landscape => "landscape",
        };
        // Round off f32 noise so the form shows 0.1, not 0.10000000149.
        let [left, right, top, bottom, header, footer] = margins.map(|v| (f64::from(v) * 1e4).round() / 1e4);
        let mut dialog = Dialog::form(
            "pageSetup",
            "Page Setup",
            "pageLayout.pageSetup",
            vec![
                Number { key: "left", label: "Left margin (in):" },
                Number { key: "right", label: "Right margin (in):" },
                Number { key: "top", label: "Top margin (in):" },
                Number { key: "bottom", label: "Bottom margin (in):" },
                Number { key: "header", label: "Header (in):" },
                Number { key: "footer", label: "Footer (in):" },
                Choice { key: "orientation", label: "Orientation", options: vec![("portrait", "Portrait"), ("landscape", "Landscape")] },
                Choice {
                    key: "pageOrder",
                    label: "Page order",
                    options: vec![("downThenOver", "Down, then over"), ("overThenDown", "Over, then down")],
                },
                Field::Check { key: "draft", label: "Draft quality" },
            ],
            json!({"left": left, "right": right, "top": top, "bottom": bottom, "header": header, "footer": footer,
                "orientation": orientation, "pageOrder": order.id(), "draft": draft}),
        );
        dialog.page_setup_target = app.sheet_key();
        dialog
    }

    pub fn open(app: &mut SheetApp, name: &str, params: Json) -> Option<Dialog> {
        let sel = app.session.active().map(|d| d.selection.current().a1()).unwrap_or_default();
        let active = app.session.active().map(|d| d.selection.active.a1()).unwrap_or_default();
        let p = |k: &str| params.get(k).cloned().unwrap_or(Json::Null);
        use Field::*;
        if matches!(name, "addIns" | "queriesConnections" | "thesaurus" | "allScripts" | "customViews") {
            return result_dialog(app, name);
        }
        if name == "insertFunction"
            && p("category").is_null()
            && let Some(d) = function_arguments::open(app, &json!({}))
        {
            return Some(d);
        }
        let mut d = match name {
            "insertCells" => Dialog::form(
                "insertCells",
                "Insert",
                "home.insertCells",
                vec![Choice {
                    key: "shift",
                    label: "Insert",
                    options: vec![("right", "Shift cells right"), ("down", "Shift cells down"), ("row", "Entire row"), ("column", "Entire column")],
                }],
                json!({"shift": "down"}),
            ),
            "arrangeAll" => Dialog::form(
                "arrangeAll",
                "Arrange Windows",
                "view.arrangeAll",
                vec![
                    Choice {
                        key: "arrange",
                        label: "Arrange",
                        options: vec![("tiled", "Tiled"), ("horizontal", "Horizontal"), ("vertical", "Vertical"), ("cascade", "Cascade")],
                    },
                    Check { key: "activeWorkbook", label: "Windows of active workbook" },
                ],
                json!({"arrange": "tiled", "activeWorkbook": false}),
            ),
            "insertPaste" => Dialog::form(
                "insertPaste",
                "Insert Paste",
                "home.insertCopiedCells",
                vec![Choice { key: "shift", label: "Insert", options: vec![("right", "Shift cells right"), ("down", "Shift cells down")] }],
                json!({"shift": "down"}),
            ),
            "deleteCells" => Dialog::form(
                "deleteCells",
                "Delete",
                "home.deleteCells",
                vec![Choice {
                    key: "shift",
                    label: "Delete",
                    options: vec![("left", "Shift cells left"), ("up", "Shift cells up"), ("row", "Entire row"), ("column", "Entire column")],
                }],
                json!({"shift": "up"}),
            ),
            "rowHeight" => Dialog::form(
                "rowHeight",
                "Row Height",
                "home.rowHeight",
                vec![Number { key: "points", label: "Row height (points):" }],
                json!({"points": app.session.active().and_then(|d| d.wb.active().map(|s| s.row_height(d.selection.active.row) as f64 * 0.75)).unwrap_or(15.0)}),
            ),
            "columnWidth" => Dialog::form(
                "columnWidth",
                "Column Width",
                "home.columnWidth",
                vec![Number { key: "chars", label: "Column width (characters):" }],
                json!({"chars": app.session.active().and_then(|d| d.wb.active().map(|s| gridcraft_engine::cmd::format::points_to_chars(s.col_width(d.selection.active.col) as f64))).unwrap_or(8.43)}),
            ),
            "defaultWidth" => Dialog::form(
                "defaultWidth",
                "Standard Width",
                "home.defaultWidth",
                vec![Number { key: "width", label: "Standard column width (pixels):" }],
                json!({"width": 64}),
            ),
            "renameSheet" => Dialog::form(
                "renameSheet",
                "Rename Sheet",
                "sheet.rename",
                vec![Text { key: "name", label: "Name:" }],
                json!({"name": app.session.active().and_then(|d| d.wb.active().map(|s| s.name.clone()))}),
            ),
            "moveSheet" => {
                let sheets: Vec<String> = app.session.active().map(|d| d.wb.sheets.iter().map(|s| s.name.clone()).collect()).unwrap_or_default();
                let mut d = Dialog::form(
                    "moveSheet",
                    "Move or Copy",
                    "sheet.move",
                    vec![
                        Number { key: "to", label: "Before sheet (position, 0 = first):" },
                        Check { key: "copy", label: "Create a copy" },
                        Note(app.ui.language.tr_fill("Sheets: {sheets}", &[("sheets", &sheets.join(", "))])),
                    ],
                    json!({"to": 0, "copy": false}),
                );
                if let Some(s) = params.get("sheet") {
                    d.values.insert("sheet".into(), s.clone());
                }
                d
            }
            "protectSheet" => Dialog::form(
                "protectSheet",
                "Protect Sheet",
                "review.protectSheet",
                vec![
                    Password { key: "password", label: "Password (optional):" },
                    Note("Allow all users of this sheet to:".into()),
                    Check { key: "selectLockedCells", label: "Select locked cells" },
                    Check { key: "selectUnlockedCells", label: "Select unlocked cells" },
                    Check { key: "formatCells", label: "Format cells" },
                    Check { key: "formatColumns", label: "Format columns" },
                    Check { key: "formatRows", label: "Format rows" },
                    Check { key: "insertColumns", label: "Insert columns" },
                    Check { key: "insertRows", label: "Insert rows" },
                    Check { key: "deleteColumns", label: "Delete columns" },
                    Check { key: "deleteRows", label: "Delete rows" },
                    Check { key: "sort", label: "Sort" },
                    Check { key: "autofilter", label: "Use AutoFilter" },
                ],
                json!({"selectLockedCells": true, "selectUnlockedCells": true}),
            ),
            "allowEditRanges" => {
                let list = app.session.run("review.allowEditRanges", json!({})).unwrap_or(Json::Null);
                let rows: Vec<String> = list
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|r| {
                                let lock = match (r["password"].as_bool(), r["unlocked"].as_bool()) {
                                    (Some(true), Some(true)) => " (password, unlocked)",
                                    (Some(true), _) => " (password)",
                                    _ => "",
                                };
                                format!("{}: {}{lock}", r["title"].as_str().unwrap_or(""), r["range"].as_str().unwrap_or(""))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let summary = if rows.is_empty() { "No ranges yet.".to_string() } else { rows.join("\n") };
                Dialog::form(
                    "allowEditRanges",
                    "Allow Edit Ranges",
                    "review.allowEditRanges",
                    vec![
                        Note(format!("Ranges that stay editable when the sheet is protected:\n{summary}")),
                        Choice {
                            key: "action",
                            label: "Action",
                            options: vec![("add", "New"), ("modify", "Modify"), ("delete", "Delete"), ("unlock", "Unlock with password")],
                        },
                        Text { key: "title", label: "Title:" },
                        Text { key: "range", label: "Refers to cells:" },
                        Text { key: "password", label: "Range password:" },
                        Text { key: "newTitle", label: "New title (Modify):" },
                        Check { key: "removePassword", label: "Remove the password (Modify)" },
                    ],
                    json!({"action": "add", "range": sel}),
                )
            }
            "protectWorkbook" => Dialog::form(
                "protectWorkbook",
                "Protect Structure and Windows",
                "review.protectWorkbook",
                vec![
                    Password { key: "password", label: "Password (optional):" },
                    Note("Protect workbook for: Structure (sheets can't be added, moved, renamed, hidden or deleted).".into()),
                ],
                json!({"on": true}),
            ),
            "unprotectWorkbook" => Dialog::form(
                "unprotectWorkbook",
                "Unprotect Workbook",
                "review.protectWorkbook",
                vec![Password { key: "password", label: "Password:" }],
                json!({"on": false}),
            ),
            "openPassword" => {
                // The file rides along in the values (`path` on the desktop, `name` and `base64`
                // on the web) and goes back to `file.open` with the password.
                let source = p("path").as_str().or(p("name").as_str()).map(str::to_string).unwrap_or_default();
                let file = std::path::Path::new(&source).file_name().and_then(std::ffi::OsStr::to_str).unwrap_or("This workbook").to_string();
                // An empty password from the start, so OK on the untouched field says "incorrect"
                // rather than asking for the password again.
                let mut values = params.clone();
                // A workbook with a password to modify asks for that, or a read-only open.
                if p("modify").as_bool().unwrap_or(false) {
                    values["modifyPassword"] = json!("");
                    values["readOnly"] = json!(false);
                    return Some(Dialog::form(
                        "openPassword",
                        "Password",
                        "file.open",
                        vec![
                            Note(format!("'{file}' is reserved by its author. Enter the password to modify it, or open it read-only.")),
                            Password { key: "modifyPassword", label: "Password:" },
                            Check { key: "readOnly", label: "Read Only" },
                        ],
                        values,
                    ));
                }
                values["password"] = json!("");
                Dialog::form(
                    "openPassword",
                    "Password",
                    "file.open",
                    vec![Note(format!("'{file}' is protected.")), Password { key: "password", label: "Password:" }],
                    values,
                )
            }
            "unprotectSheet" => Dialog::form(
                "unprotectSheet",
                "Unprotect Sheet",
                "review.unprotectSheet",
                vec![Password { key: "password", label: "Password:" }],
                json!({}),
            ),
            "unhideSheet" => {
                let opts: Vec<String> =
                    p("sheets").as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
                let first = opts.first().cloned().unwrap_or_default();
                let mut d = Dialog::form(
                    "unhideSheet",
                    "Unhide",
                    "sheet.unhide",
                    vec![
                        Text { key: "sheet", label: "Unhide sheet:" },
                        Note(app.ui.language.tr_fill("Hidden: {sheets}", &[("sheets", &opts.join(", "))])),
                    ],
                    json!({"sheet": first}),
                );
                d.values.insert("sheet".into(), json!(first));
                d
            }
            "pasteSpecial" => Dialog::form(
                "pasteSpecial",
                "Paste Special",
                "edit.pasteSpecial",
                vec![
                    Choice {
                        key: "what",
                        label: "Paste",
                        options: vec![
                            ("all", "All"),
                            ("formulas", "Formulas (F)"),
                            ("values", "Values (V)"),
                            ("formats", "Formats (T)"),
                            ("comments", "Comments and notes (C)"),
                            ("validation", "Validation"),
                            ("allExceptBorders", "All except borders"),
                            ("columnWidths", "Column widths"),
                            ("formulasAndNumberFormats", "Formulas and number formats"),
                            ("valuesAndNumberFormats", "Values and number formats"),
                        ],
                    },
                    Choice {
                        key: "operation",
                        label: "Operation",
                        options: vec![
                            ("none", "None"),
                            ("add", "Paste Special|Add"),
                            ("subtract", "Subtract"),
                            ("multiply", "Multiply"),
                            ("divide", "Divide"),
                        ],
                    },
                    Check { key: "skipBlanks", label: "Skip blanks" },
                    Check { key: "transpose", label: "Transpose (E)" },
                    Check { key: "link", label: "Paste Link" },
                ],
                json!({"what": "all", "operation": "none"}),
            ),
            "series" => Dialog::form(
                "series",
                "Series",
                "edit.fillSeries",
                vec![
                    Choice { key: "direction", label: "Series in", options: vec![("columns", "Columns"), ("rows", "Rows")] },
                    Choice { key: "type", label: "Type", options: vec![("linear", "Linear"), ("growth", "Growth"), ("date", "Date")] },
                    Choice {
                        key: "dateUnit",
                        label: "Date unit",
                        options: vec![("day", "Day"), ("weekday", "Weekday"), ("month", "Month"), ("year", "Year")],
                    },
                    Number { key: "step", label: "Step value:" },
                    Text { key: "stop", label: "Stop value:" },
                ],
                json!({"direction": if p("direction") == "rows" { "rows" } else { "columns" }, "type": "linear", "dateUnit": "day", "step": 1}),
            ),
            "comment" => {
                let threaded = p("threaded").as_bool().unwrap_or(true);
                let existing = app
                    .session
                    .active()
                    .and_then(|d| d.wb.active().and_then(|s| s.comments.get(&d.selection.active).map(|c| c.text.clone())))
                    .unwrap_or_default();
                Dialog::form(
                    if threaded { "comment" } else { "note" },
                    if threaded { "New Comment" } else { "New Note" },
                    if threaded { "review.newComment" } else { "review.newNote" },
                    vec![Text { key: "text", label: if threaded { "Start a conversation:" } else { "Note:" } }],
                    json!({"text": existing}),
                )
            }
            // Asks before a web or e-mail link leaves the workbook. OK opens it through
            // `Session::open_confirmed_link` (which refuses anything but http, https and mailto),
            // not a command: `link.open` refuses web addresses for programmatic callers, and a
            // dialog without a command can't be confirmed over the control channel (#2181).
            "openLink" => {
                let url = params.get("url").and_then(Json::as_str).unwrap_or_default().to_string();
                let mut d = Dialog::custom("openLink", "Open Hyperlink", json!({"url": url}));
                d.fields = vec![Note(format!(
                    "This workbook asks to open the address below. Links can lead to harmful sites or start other programs: open it only if you trust the workbook.\n\n{url}"
                ))];
                d.link = Some(url);
                d
            }
            "insertLink" => {
                let mut d = Dialog::form(
                    "insertLink",
                    "Insert Hyperlink",
                    "insert.link",
                    vec![
                        Text { key: "text", label: "Display:" },
                        Text { key: "target", label: "Link to (web address, e-mail or Sheet!A1):" },
                        Text { key: "tooltip", label: "ScreenTip:" },
                    ],
                    json!({"target": "https://"}),
                );
                if let Some(doc) = app.session.active()
                    && let Some(sheet) = doc.wb.active()
                    && let Some(link) = sheet.hyperlinks.get(&doc.selection.active)
                {
                    let text = gridcraft_engine::display::cell_text(&doc.wb, sheet, doc.selection.active);
                    d.values.insert("target".into(), json!(link.target));
                    d.values.insert("text".into(), json!(text));
                    d.values.insert("tooltip".into(), json!(link.tooltip));
                    d.original_link_text = Some(text);
                    // As in Excel, the dialog on a linked cell edits that link.
                    d.title = "Edit Hyperlink".into();
                }
                d
            }
            "sparkline" => Dialog::form(
                "sparkline",
                "Create Sparklines",
                "insert.sparkline",
                vec![
                    Text { key: "range", label: "Data Range:" },
                    Text { key: "location", label: "Location Range:" },
                    Check { key: "markers", label: "Markers" },
                ],
                json!({"range": sel, "location": active, "type": p("type")}),
            ),
            "headerFooter" => Dialog::form(
                "headerFooter",
                "Header & Footer",
                "pageLayout.headerFooter",
                vec![
                    Text { key: "header", label: "Header (&L left, &C center, &R right; &P page, &N pages, &D date, &A sheet):" },
                    Text { key: "footer", label: "Footer:" },
                ],
                {
                    let sheet = app.session.active().and_then(|d| d.wb.active());
                    let (header, footer) = sheet.map(|s| (s.print.header.clone(), s.print.footer.clone())).unwrap_or_default();
                    json!({"header": header, "footer": footer})
                },
            ),
            "pageSetup" => Self::page_setup(app),
            "textToColumns" => Dialog::form(
                "textToColumns",
                "Convert Text to Columns",
                "data.textToColumns",
                vec![
                    Check { key: "tab", label: "Tab" },
                    Check { key: "semicolon", label: "Semicolon" },
                    Check { key: "comma", label: "Text to Columns|Comma" },
                    Check { key: "space", label: "Space" },
                    Text { key: "other", label: "Other:" },
                    Check { key: "treatConsecutive", label: "Treat consecutive delimiters as one" },
                    Text { key: "destination", label: "Destination:" },
                ],
                json!({"tab": true, "comma": true, "destination": active}),
            ),
            "fromClipboard" => from_clipboard_form(app, p("at").as_str())?,
            "removeDuplicates" => Dialog::form(
                "removeDuplicates",
                "Remove Duplicates",
                "data.removeDuplicates",
                vec![
                    Text { key: "range", label: "Range:" },
                    Check { key: "header", label: "My data has headers" },
                    Text { key: "columnsText", label: "Columns (blank = all, e.g. A,C):" },
                ],
                json!({"range": remove_duplicates_range(app, &sel), "header": true}),
            ),
            "advancedFilter" => {
                let list = app
                    .session
                    .active()
                    .and_then(|d| d.wb.active().map(|sh| gridcraft_engine::selection::current_region(sh, d.selection.active).a1()))
                    .unwrap_or(sel.clone());
                let mut d = Dialog::form(
                    "advancedFilter",
                    "Advanced Filter",
                    "data.advancedFilter",
                    vec![],
                    json!({"action": "inPlace", "range": list, "criteria": "", "copyTo": "", "unique": false}),
                );
                for key in ["action", "range", "criteria", "copyTo", "unique"] {
                    if let Some(value) = params.get(key) {
                        d.set_value(key, value.clone());
                    }
                }
                d
            }
            "equation" => return crate::equation::open_editor(app, &params),
            "goalSeek" => Dialog::custom("goalSeek", "Goal Seek", json!({"set": active, "to": "0", "changing": ""})),
            "forecastSheet" => Dialog::form(
                "forecastSheet",
                "Create Forecast Worksheet",
                "data.forecastSheet",
                vec![
                    Text { key: "timeline", label: "Timeline range (blank: first column of the selection):" },
                    Text { key: "values", label: "Values range (blank: second column of the selection):" },
                    Text { key: "end", label: "Forecast end (date or number; blank: a third of the history):" },
                    Text { key: "forecastStart", label: "Forecast start (a date or number in the history; blank: after the last point):" },
                    Check { key: "confidenceInterval", label: "Confidence interval" },
                    Text { key: "confidence", label: "Confidence level (%):" },
                    Text { key: "seasonality", label: "Seasonality (auto, 0 for none, or a season length):" },
                    Choice {
                        key: "fillMissing",
                        label: "Fill missing points using",
                        options: vec![("interpolate", "Interpolation"), ("zeros", "Zeros")],
                    },
                    Choice {
                        key: "aggregate",
                        label: "Aggregate duplicates using",
                        options: vec![
                            ("average", "Average"),
                            ("count", "Count"),
                            ("counta", "CountA"),
                            ("max", "Max"),
                            ("median", "Median"),
                            ("min", "Min"),
                            ("sum", "Sum"),
                        ],
                    },
                    Check { key: "statistics", label: "Include forecast statistics" },
                    Choice { key: "chart", label: "Chart", options: vec![("line", "Line chart"), ("column", "Column chart")] },
                ],
                json!({"confidenceInterval": true, "confidence": "95", "seasonality": "auto", "fillMissing": "interpolate", "aggregate": "average", "chart": "line"}),
            ),
            "analysisToolPak" => {
                // Opened with a known `tool`, it goes straight to that tool's form.
                let tool = params.get("tool").and_then(Json::as_str).unwrap_or("");
                let mut d = Dialog::custom("analysisToolPak", "Data Analysis", json!({"tool": "", "pick": tool}));
                if gridcraft_engine::cmd::analysis::TOOLS.iter().any(|(id, _)| *id == tool) {
                    d.values = toolpak_defaults(&sel, tool);
                }
                d.command = Some("data.analysisToolPak");
                d
            }
            "solver" => {
                // Starts from the sheet's saved model, else the active cell as objective; fields
                // given when opening it go over either.
                let saved = app.session.active().and_then(|doc| gridcraft_engine::cmd::solver::saved_model(&doc.wb, doc.wb.active_sheet()));
                let mut values = json!({"objective": active, "goal": "max", "value": "0", "variables": "", "constraints": [], "nonNegative": true, "method": "grg"});
                for m in [saved.as_ref(), Some(&params)].into_iter().flatten().filter_map(Json::as_object) {
                    if let Some(v) = values.as_object_mut() {
                        for (k, x) in m {
                            v.insert(
                                k.clone(),
                                if k == "value" { json!(x.as_str().map_or_else(|| x.to_string(), str::to_string)) } else { x.clone() },
                            );
                        }
                    }
                }
                if let Some(v) = values.as_object_mut() {
                    v.insert("newOp".into(), json!("<="));
                }
                let options = values.get("optionsView").and_then(Json::as_bool) == Some(true);
                let mut d = Dialog::custom("solver", "Solver Parameters", values);
                d.command = Some("data.solver");
                // Straight into the Solver Options: the same setup as the Options button, so the
                // fields show their defaults and Cancel restores what was there.
                if options {
                    analysis::open_solver_options(&mut d);
                }
                d
            }
            "solverResults" => Dialog::custom("solverResults", "Solver Results", params.clone()),
            "subtotal" => Dialog::form(
                "subtotal",
                "Subtotal",
                "data.subtotal",
                vec![
                    Text { key: "groupBy", label: "At each change in (column letter):" },
                    Choice {
                        key: "function",
                        label: "Use function",
                        options: vec![
                            ("sum", "Sum"),
                            ("count", "Count"),
                            ("average", "Average"),
                            ("max", "Max"),
                            ("min", "Min"),
                            ("product", "Product"),
                        ],
                    },
                    Text { key: "columnsText", label: "Add subtotal to (columns, e.g. C,D):" },
                ],
                json!({"groupBy": "A", "function": "sum"}),
            ),
            "outlineSettings" => {
                let (below, right) =
                    app.session.active().and_then(|d| d.wb.active().map(|s| (s.summary_below, s.summary_right))).unwrap_or((true, true));
                Dialog::form(
                    "outlineSettings",
                    "Settings",
                    "data.outlineSettings",
                    vec![
                        Check { key: "summaryBelow", label: "Summary rows below detail" },
                        Check { key: "summaryRight", label: "Summary columns to right of detail" },
                    ],
                    json!({"summaryBelow": below, "summaryRight": right}),
                )
            }
            "zoom" => {
                // The current zoom is pre-selected (Custom when it matches no preset). Fit
                // selection needs the grid's size, so it is captured here for `view.zoomToSelection`.
                let zoom = app.session.active().and_then(|d| d.wb.active().map(|s| s.zoom)).unwrap_or(100);
                let view = app.grid.cells_rect.unwrap_or(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(1200.0, 700.0)));
                Dialog::form(
                    "zoom",
                    "Zoom",
                    "view.zoom",
                    vec![],
                    json!({"percent": zoom, "preset": zoom_preset(zoom as f64), "viewWidth": view.width(), "viewHeight": view.height()}),
                )
            }
            "defineName" => {
                // Name Manager › Edit… passes the name being edited (`oldName`, `oldScope`) and
                // its current fields; New… and Define Name start from the selection.
                let editing = params.get("oldName").and_then(Json::as_str).is_some();
                let selection = app.session.active().and_then(|d| {
                    d.wb.active().map(|s| format!("={}!{}", gridcraft_engine::formula::quote_sheet(&s.name), abs(&d.selection.current())))
                });
                let mut defaults = json!({"scope": "Workbook", "refersTo": selection});
                for key in ["name", "scope", "comment", "refersTo", "oldName", "oldScope"] {
                    if let Some(v) = params.get(key).filter(|v| v.is_string()) {
                        defaults[key] = v.clone();
                    }
                }
                Dialog::form(
                    "defineName",
                    if editing { "Edit Name" } else { "New Name" },
                    "formulas.defineName",
                    vec![
                        Text { key: "name", label: "Name:" },
                        Text { key: "scope", label: "Scope (Workbook or sheet name):" },
                        Text { key: "comment", label: "Comment:" },
                        Text { key: "refersTo", label: "Refers to:" },
                    ],
                    defaults,
                )
            }
            "tableResize" => {
                let (table, range) = app
                    .session
                    .active()
                    .and_then(|d| {
                        let sh = d.wb.active()?;
                        let t = sh.table_at(d.selection.active)?;
                        Some((t.name.clone(), t.range.a1()))
                    })
                    .unwrap_or_default();
                Dialog::form(
                    "tableResize",
                    "Resize Table",
                    "table.resize",
                    vec![Text { key: "range", label: "New range for the table:" }],
                    json!({"table": table, "range": range}),
                )
            }
            "dataValidation" => Dialog::form(
                "dataValidation",
                "Data Validation",
                "data.validation",
                data_validation_fields("any", "between"),
                validation_defaults(app),
            ),
            "cfQuick" => {
                let ty = p("type").as_str().unwrap_or("cellIs").to_string();
                let title = p("title").as_str().unwrap_or("Conditional Formatting").to_string();
                let mut fields = vec![];
                match ty.as_str() {
                    "cellIs" => {
                        fields.push(Text { key: "value", label: "Format cells that are (value):" });
                        if p("operator").as_str() == Some("between") {
                            fields.push(Text { key: "value2", label: "and:" });
                        }
                    }
                    "containsText" => fields.push(Text { key: "text", label: "Format cells that contain the text:" }),
                    "timePeriod" => fields.push(Choice {
                        key: "period",
                        label: "Format cells that contain a date occurring:",
                        options: vec![
                            ("yesterday", "Yesterday"),
                            ("today", "Today"),
                            ("tomorrow", "Tomorrow"),
                            ("last7Days", "In the last 7 days"),
                            ("lastWeek", "Last week"),
                            ("thisWeek", "This week"),
                            ("nextWeek", "Next week"),
                            ("lastMonth", "Last month"),
                            ("thisMonth", "This month"),
                            ("nextMonth", "Next month"),
                        ],
                    }),
                    _ => fields.push(Text { key: "formula", label: "Format values where this formula is true:" }),
                }
                fields.push(Choice {
                    key: "preset",
                    label: "with",
                    options: vec![
                        ("lightRedFillDarkRedText", "Light Red Fill with Dark Red Text"),
                        ("yellowFillDarkYellowText", "Yellow Fill with Dark Yellow Text"),
                        ("greenFillDarkGreenText", "Green Fill with Dark Green Text"),
                        ("lightRedFill", "Light Red Fill"),
                        ("redText", "Red Text"),
                        ("redBorder", "Red Border"),
                    ],
                });
                let mut d = Dialog::form(
                    "cfQuick",
                    &title,
                    "home.conditionalFormat",
                    fields,
                    json!({"preset": "lightRedFillDarkRedText", "period": "today"}),
                );
                if ty == "expression" {
                    let (sheet, applies_to) = app
                        .session
                        .active()
                        .map(|doc| {
                            (
                                doc.wb.active().map(|sh| sh.name.clone()).unwrap_or_default(),
                                doc.selection.ranges.iter().map(RangeRef::a1).collect::<Vec<_>>().join(","),
                            )
                        })
                        .unwrap_or_default();
                    d.pick = Some(RefPick { key: "formula", sheet, caret: 0, point: None, anchor: CellRef::new(0, 0), refocus: false, applies_to });
                }
                d.values.insert("type".into(), json!(ty));
                d.values.insert("operator".into(), p("operator"));
                d
            }
            "formatCells" => {
                let mut d = Dialog::custom("formatCells", "Format Cells", json!({}));
                d.tab = p("tab").as_str().unwrap_or("Number").to_string();
                if let Ok(st) = app.session.run("cell.get", json!({})) {
                    d.values.insert("style".into(), st["style"].clone());
                }
                d
            }
            "functionArguments" => function_arguments::open(app, &params)?,
            "insertFunction" => {
                // A Function Library menu opens it on its own category.
                let category = p("category").as_str().unwrap_or(crate::function_library::MOST_RECENTLY_USED).to_string();
                let mut d = Dialog::custom("insertFunction", "Insert Function", json!({"category": category}));
                d.focus_first_field = true;
                d
            }
            "find" => {
                let mut d = Dialog::custom("find", "Find and Replace", json!({"what": "", "with": "", "within": "sheet", "lookIn": "formulas"}));
                d.tab = if p("replace").as_bool() == Some(true) { "Replace".into() } else { "Find".into() };
                d
            }
            "goTo" => {
                let mut dialog = Dialog::custom("goTo", "Go To", json!({"reference": ""}));
                // Listed once, when the dialog opens.
                dialog.result = Some(json!(go_to_entries(app)));
                dialog
            }
            "pivotCalculatedField" => Dialog::form(
                "pivotCalculatedField",
                "Insert Calculated Field",
                "pivot.calculatedField",
                vec![Text { key: "name", label: "Name:" }, Text { key: "formula", label: "Formula:" }],
                json!({"pivot": p("pivot"), "name": p("name"), "formula": p("formula")}),
            ),
            "goToSpecial" => Dialog::form(
                "goToSpecial",
                "Go To Special",
                "edit.goToSpecial",
                vec![Choice {
                    key: "kind",
                    label: "Select",
                    options: vec![
                        ("blanks", "Blanks"),
                        ("constants", "Constants"),
                        ("formulas", "Formulas"),
                        ("notes", "Notes"),
                        ("errors", "Errors"),
                        ("numbers", "Numbers"),
                        ("text", "Text"),
                        ("currentRegion", "Current region"),
                        ("currentArray", "Current array"),
                        ("lastCell", "Last cell"),
                        ("visible", "Visible cells only"),
                        ("conditionalFormats", "Conditional formats"),
                        ("dataValidation", "Data validation"),
                    ],
                }],
                json!({"kind": "blanks"}),
            ),
            "sort" => sort_dialog::open(app, &params)?,
            "nameManager" => Dialog::custom("nameManager", "Name Manager", json!({})),
            "createFromSelection" => names::open_create_from_selection(app)?,
            "pasteName" => {
                // F3 opens it only when the workbook has names to paste, as in Excel.
                let names = pasteable_names(app);
                if p("shortcut") == json!(true) && names.is_empty() {
                    return None;
                }
                // OK runs `formulas.pasteName` with the selected `name`, so `ui.dialog.confirm` does too.
                let mut dialog = Dialog::custom("pasteName", "Paste Name", json!({"name": names.first()}));
                dialog.command = Some("formulas.pasteName");
                // Listed once, when the dialog opens.
                dialog.result = Some(json!(names));
                dialog
            }
            "manageRules" => Dialog::custom("manageRules", "Conditional Formatting Rules Manager", json!({})),
            "newFormattingRule" => cond_format_rules::new_rule_dialog(app, &params),
            "commandSearch" => Dialog::custom("commandSearch", "Search Commands", json!({})),
            "agents" => Dialog::custom("agents", "Agent Control", json!({})),
            "about" => {
                let mut d = Dialog::custom("about", "About GridCraft", json!({}));
                d.tab = match p("tab").as_str() {
                    Some(t @ ("Contributors" | "Models")) => t.to_string(),
                    _ => "About".into(),
                };
                d
            }
            "recommendedCharts" => {
                // Insert › Recommended Charts: chart types for the selected data, with previews.
                let recs = match app.session.run("insert.chartRecommendations", json!({})) {
                    Ok(r) => r,
                    Err(e) => {
                        app.message = Some(("Insert Chart".into(), crate::clean_error(&e)));
                        return None;
                    }
                };
                let mut d = Dialog::custom("recommendedCharts", "Insert Chart", json!({}));
                d.tab = if p("tab").as_str() == Some("All Charts") { "All Charts".into() } else { "Recommended Charts".into() };
                d.result = Some(recs);
                select_chart(&mut d, 0);
                d
            }
            "recommendedPivotTables" => return recommended_pivot_tables_dialog(app),
            "selectData" => {
                // Chart Design › Select Data: data range, series to keep, category axis labels.
                let id = p("chart").as_u64();
                let found = app.session.active().and_then(|doc| {
                    let si = doc.wb.active_sheet();
                    let sh = doc.wb.sheet(si)?;
                    let ch = sh.charts.iter().find(|c| Some(u64::from(c.id)) == id)?;
                    let data = gridcraft_chart::resolve(&doc.wb, si, ch);
                    let names: Vec<String> = data.series.iter().map(|x| x.name.clone()).collect();
                    let cats = ch.series.first().and_then(|x| x.categories.clone()).unwrap_or_default();
                    Some((ch.source.clone().unwrap_or_default(), cats, names))
                });
                let Some((range, cats, names)) = found else {
                    app.message = Some(("Select Data".into(), "Select a chart first.".into()));
                    return None;
                };
                let eq = |t: &str| if t.is_empty() { String::new() } else { format!("={t}") };
                Dialog::custom(
                    "selectData",
                    "Select Data Source",
                    json!({"chart": id, "range": eq(&range), "range0": eq(&range), "categories": eq(&cats), "categories0": eq(&cats), "names": names, "remove": []}),
                )
            }
            "journal" => Dialog::custom("journal", "Action Journal", json!({})),
            "macros" => crate::macro_ui::open_dialog(app, &params),
            "recordMacro" => return crate::macro_ui::open_record(app, &params),
            "macroEditor" => return crate::macro_editor::open(app, &params),
            "statistics" => {
                let mut d = Dialog::custom("statistics", "Workbook Statistics", json!({}));
                d.result = app.session.run("review.workbookStatistics", json!({})).ok();
                d
            }
            "accessibility" => {
                let mut d = Dialog::custom("accessibility", "Accessibility", json!({}));
                d.result = app.session.run("review.checkAccessibility", json!({})).ok();
                d
            }
            "errorChecking" => {
                let mut d = Dialog::custom("errorChecking", "Error Checking", json!({}));
                d.result = app.session.run("formulas.errorChecking", json!({})).ok();
                d
            }
            "evaluateFormula" => {
                let mut d = Dialog::custom("evaluateFormula", "Evaluate Formula", json!({}));
                d.result = app.session.run("formulas.evaluateFormula", json!({})).ok();
                d
            }
            "spelling" => {
                let mut d = Dialog::custom("spelling", "Spelling", json!({}));
                d.result = Some(app.session.run("review.spelling", json!({})).unwrap_or_else(|e| json!({"error": e})));
                d
            }
            "chartTitle" => Dialog::form(
                "chartTitle",
                "Chart Title",
                "chart.set",
                vec![
                    Text { key: "title", label: "Title:" },
                    Text { key: "xTitle", label: "Horizontal axis title:" },
                    Text { key: "yTitle", label: "Vertical axis title:" },
                ],
                json!({"chart": p("chart")}),
            ),
            "insertPicture" => {
                let mut dialog = picture_dialog(&params, &active);
                dialog.view_target = app.sheet_key();
                dialog
            }
            "pickList" => Dialog::custom("pickList", "Pick From List", json!({})),
            "assignAction" => return crate::control_ui::open_assign(app, &params),
            "formatControl" => return crate::control_ui::open_format(app, &params),
            "controlQuestion" => return crate::control_ui::open_question(&params),
            "saveCopy" => Dialog::custom("saveCopy", "Save a Copy", json!({"format": p("format")})),
            "saveChanges" => Dialog::custom("saveChanges", "Save Changes?", json!({"title": p("title"), "quit": p("quit")})),
            "start" => Dialog::custom("start", "GridCraft", json!({})),
            "pivotChart" => pivot_chart_dialog(app),
            "consolidate" => consolidate_dialog(app),
            "comments" => {
                app.grid.pane = None;
                app.run_or_alert("review.showComments", json!({"on": true}));
                return None;
            }
            "watch" | "selectionPane" | "formatChart" => {
                app.grid.pane = Some(
                    match name {
                        "watch" => "watch",
                        "selectionPane" => "selection",
                        _ => "formatChart",
                    }
                    .into(),
                );
                return None;
            }
            _ => return None,
        };
        ref_edit::record_home(app, &mut d);
        Some(d)
    }
}

/// Insert › Consolidate: the destination defaults to the active cell, qualified by the sheet it
/// opened on; both the destination's sheet identity and the dialog's view are pinned.
fn consolidate_dialog(app: &SheetApp) -> Dialog {
    // The destination is written on the active sheet, so it is qualified: a bare `E5` would be
    // taken for whichever sheet is active when OK runs, not the one shown. The source references
    // have no home of their own, so the dialog names its sheet: a confirmation after switching
    // sheets is refused instead of reading the other one.
    let sheet = app.sheet_key();
    let active = app.session.active().and_then(|d| {
        let sh = d.wb.active()?;
        Some((sh.name.clone(), d.selection.active.a1()))
    });
    let (cell, default) = match (sheet, active) {
        (Some(key), Some((name, a1))) => {
            let initial = format!("{}!{}", gridcraft_engine::formula::quote_sheet(&name), a1);
            (initial.clone(), Some(SheetDefault { key: "destination", sheet: key, value: initial, target: SheetDefaultTarget::Range(a1) }))
        }
        _ => ("A1".into(), None),
    };
    let mut d = Dialog::form(
        "consolidate",
        "Consolidate",
        "data.consolidate",
        vec![
            Field::Choice {
                key: "function",
                label: "Function:",
                options: vec![
                    ("sum", "Sum"),
                    ("count", "Count"),
                    ("countNums", "Count Numbers"),
                    ("average", "Average"),
                    ("max", "Max"),
                    ("min", "Min"),
                    ("product", "Product"),
                ],
            },
            Field::Text { key: "sources", label: "Reference (separate ranges with ;):" },
            Field::Text { key: "destination", label: "Destination:" },
            Field::Check { key: "topRow", label: "Top row" },
            Field::Check { key: "leftColumn", label: "Left column" },
        ],
        json!({"function": "sum", "sources": "", "destination": cell, "topRow": false, "leftColumn": false}),
    );
    if let Some(def) = default {
        d.sheet_defaults.push(def);
    }
    d.view_target = sheet;
    d
}

/// Insert › PivotChart without a PivotTable at the active cell: Excel asks which report to chart
/// ("Create PivotChart") instead of failing.
fn pivot_chart_dialog(app: &mut SheetApp) -> Dialog {
    let mut d = Dialog::custom(
        "pivotChart",
        "Create PivotChart",
        json!({"pivot": crate::pivot_pane::active_pivot(app).unwrap_or_default(), "type": "column"}),
    );
    let list = app.session.run("pivot.list", json!({})).unwrap_or_else(|e| json!({"error": e}));
    // A client can confirm the dialog without a rendering pass, which is what fills the
    // selection; preselect the active report here, else the first, so OK has a target.
    // The value submitted is always the row's numeric `id`: the engine reads a string
    // `pivot` as a name or a cell, so a report named `A1` would be taken for a cell.
    // An empty list registers no report: the command then says it needs one instead of applying a
    // chooser entry that was never offered.
    if let Some(pivots) = list.as_array().filter(|l| !l.is_empty()) {
        // A recorded numeric choice is an id: comparing it with a row's name first could match a
        // row that has no name at all. Ids govern; a name is only for a caller that sent one.
        let matched = d.values.get("pivot").and_then(|sel| match sel {
            Json::Number(_) => pivots.iter().find(|p| p.get("id") == Some(sel)),
            _ => pivots.iter().find(|p| p.get("name") == Some(sel) || p.get("id") == Some(sel)),
        });
        if let Some(id) = matched.or_else(|| pivots.first()).and_then(|p| p.get("id")).cloned() {
            d.values.insert("pivot".into(), id);
        }
        d.command = Some("insert.pivotChart");
    }
    d.result = Some(list);
    d
}
/// The controls whose commands only report data: the dialog runs the command and shows what it
/// returned, so the button never does something invisible.
fn result_dialog(app: &mut SheetApp, name: &str) -> Option<Dialog> {
    if name == "thesaurus" {
        let word = reports::selected_word(app);
        let mut d = Dialog::custom("thesaurus", "Thesaurus", json!({"word": word}));
        d.result = Some(reports::thesaurus_result(app, &word));
        return Some(d);
    }
    let (command, title, values) = match name {
        "addIns" => ("home.addIns", "Add-ins", json!({})),
        "queriesConnections" => ("data.queriesConnections", "Queries & Connections", json!({})),
        "allScripts" => ("automate.allScripts", "All Scripts", json!({})),
        "customViews" => ("view.customViews", "Custom Views", json!({"name": ""})),
        _ => return None,
    };
    let mut d = Dialog::custom(name, title, values);
    d.result = Some(app.session.run(command, json!({})).unwrap_or_else(|e| json!({"error": e})));
    Some(d)
}
/// Insert › Recommended PivotTables: the engine's suggestions for the selected data, listed by the
/// dialog, which OK applies by index. Errors (no range, nothing to suggest) show as a message
/// instead of a dialog.
fn recommended_pivot_tables_dialog(app: &mut SheetApp) -> Option<Dialog> {
    let recs = match app.session.run("insert.recommendedPivotTables", json!({})) {
        Ok(r) => r,
        Err(e) => {
            app.message = Some(("Recommended PivotTables".into(), crate::clean_error(&e)));
            return None;
        }
    };
    // OK applies an index into a list the engine recomputes from the range it was asked about, so
    // the dialog pins that range: a selection change while it stays open then applies the same
    // suggestion the user saw instead of one from a different list.
    let source = recs.get("source").cloned().unwrap_or(Json::Null);
    let mut d = Dialog::custom("recommendedPivotTables", "Recommended PivotTables", json!({"source": source.clone()}));
    // The range's worksheet is pinned by identity too: a rename or a replacement sheet taking its
    // name must not redirect OK to different data.
    if let Some(def) = app.session.active().and_then(|doc| {
        let initial = source.as_str()?;
        let (sheet_name, body) = gridcraft_engine::core::split_sheet(initial);
        if let Some(sheet_name) = sheet_name {
            let sh = doc.wb.sheets.iter().find(|s| s.name.eq_ignore_ascii_case(&sheet_name))?;
            return Some(SheetDefault {
                key: "source",
                sheet: (doc.uid, sh.uid.get()),
                value: initial.to_string(),
                target: SheetDefaultTarget::Range(body.to_string()),
            });
        }
        let (si, ti) = doc.wb.table(initial)?;
        let sh = doc.wb.sheets.get(si)?;
        let table = sh.tables.get(ti)?;
        Some(SheetDefault {
            key: "source",
            sheet: (doc.uid, sh.uid.get()),
            value: initial.to_string(),
            target: SheetDefaultTarget::Table {
                uid: table.uid.get(),
                id: table.id,
                range: table.range,
                headers: table.columns.iter().map(|c| c.name.clone()).collect(),
            },
        })
    }) {
        d.sheet_defaults.push(def);
    }
    // A list with no suggestion registers no choice: OK then asks the engine for the list instead
    // of applying index 0, which names nothing. Otherwise the dialog pins what it shows, not only
    // its index, so a type change while it stays open cannot make OK apply another suggestion.
    if let Some(suggestions) = recs.get("suggestions").and_then(Json::as_array).filter(|l| !l.is_empty()) {
        d.values.insert("apply".into(), json!(0));
        if let Some(first) = suggestions.first().cloned() {
            d.values.insert("suggestion".into(), first);
        }
    }
    d.command = Some("insert.recommendedPivotTables");
    d.result = Some(recs);
    Some(d)
}

/// The picture dialog the Insert tab's Pictures and Page Layout's Background pick a file through.
/// A background request carries `background`, so its OK runs `pageLayout.background` (which marks
/// the picture and puts it at A1) instead of inserting an unmarked floating picture.
fn picture_dialog(params: &Json, active: &str) -> Dialog {
    let placement = params.get("placement").and_then(Json::as_str).unwrap_or("overCells");
    let background = params.get("background").and_then(Json::as_bool).unwrap_or(false);
    let title = if background {
        "Sheet Background"
    } else if placement == "cell" {
        "Place Picture in Cell"
    } else {
        "Place Picture over Cells"
    };
    Dialog::form(
        "insertPicture",
        title,
        if background { "pageLayout.background" } else { "insert.picture" },
        vec![],
        json!({"path": "", "placement": placement, "at": active}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text of the dialog's note.
    fn note(d: &Dialog) -> String {
        d.fields.iter().find_map(|f| if let Field::Note(text) = f { Some(text.clone()) } else { None }).unwrap_or_default()
    }

    #[test]
    fn sheet_notes_follow_the_interface_language() {
        use crate::i18n::Language;
        let mut session = gridcraft_engine::Session::default();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        app.run("home.insertSheet", json!({})).unwrap();
        let unhide = json!({"sheets": ["Sheet2"]});
        assert_eq!(note(&Dialog::open(&mut app, "moveSheet", json!({})).unwrap()), "Sheets: Sheet1, Sheet2");
        assert_eq!(note(&Dialog::open(&mut app, "unhideSheet", unhide.clone()).unwrap()), "Hidden: Sheet2");
        let it = Language::It;
        app.ui.language = it;
        let moved = note(&Dialog::open(&mut app, "moveSheet", json!({})).unwrap());
        assert_eq!(moved, it.tr("Sheets: {sheets}").replace("{sheets}", "Sheet1, Sheet2"));
        assert!(!moved.starts_with("Sheets"));
        let hidden = note(&Dialog::open(&mut app, "unhideSheet", unhide).unwrap());
        assert_eq!(hidden, it.tr("Hidden: {sheets}").replace("{sheets}", "Sheet2"));
        assert!(!hidden.starts_with("Hidden"));
    }

    #[test]
    fn goal_seek_success_toast_follows_the_interface_language() {
        use crate::i18n::Language;
        let mut session = gridcraft_engine::Session::default();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        app.run("cell.set", json!({"cell": "B1", "input": "=A1*2"})).unwrap();
        let it = Language::It;
        app.ui.language = it;
        let mut d = Dialog::custom("goalSeek", "Goal Seek", json!({"set": "B1", "to": "10", "changing": "A1"}));
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| analysis::goal_seek(&mut app, ui, &mut d, &mut true, &mut true));
        out.textures_delta.clear();
        assert_eq!(app.message, None);
        // The value is shown as before (the JSON number the command returns).
        let want = it.tr("Goal Seeking found a solution: {value}").replace("{value}", "5.0");
        assert_eq!(app.toast.map(|t| t.0), Some(want.clone()));
        assert!(!want.starts_with("Goal Seeking"));
    }
    #[test]
    fn remove_duplicates_prefills_the_selection_and_submits_the_edited_range() {
        let mut session = gridcraft_engine::Session::default();
        session.new_workbook();
        session.execute("selection.set", json!({"range": "B2:C5"})).unwrap();
        let mut app = SheetApp::new(session, Default::default());
        let mut dialog = Dialog::open(&mut app, "removeDuplicates", json!({})).unwrap();
        assert_eq!(dialog.values.get("range"), Some(&json!("B2:C5")));
        assert!(dialog.fields.iter().any(|field| matches!(field, Field::Text { key: "range", .. })));
        assert_eq!(build_params(&dialog)["range"], "B2:C5");
        dialog.set_value("range", json!("D2:E6"));
        assert_eq!(build_params(&dialog)["range"], "D2:E6");
    }

    #[test]
    fn remove_duplicates_with_only_the_cursor_prefills_the_current_region() {
        let mut session = gridcraft_engine::Session::default();
        session.new_workbook();
        session.execute("range.setValues", json!({"range": "B2:C4", "values": [["a", 1], ["a", 1], ["b", 2]]})).unwrap();
        session.execute("selection.set", json!({"range": "C3"})).unwrap();
        let mut app = SheetApp::new(session, Default::default());
        let dialog = Dialog::open(&mut app, "removeDuplicates", json!({})).unwrap();
        assert_eq!(dialog.values.get("range"), Some(&json!("B2:C4")));
    }

    #[test]
    fn create_names_dialog_prefills_the_label_edge_and_commits_one_undoable_batch() {
        let mut session = gridcraft_engine::Session::default();
        session.new_workbook();
        session.execute("range.setValues", json!({"range": "A1:B2", "values": [["Revenue", 42], ["Expense", 17]]})).unwrap();
        session.execute("range.setValues", json!({"range": "D1:E2", "values": [["Apples", "Pears"], [5, 6]]})).unwrap();
        session.execute("selection.set", json!({"range": "A1:B2"})).unwrap();
        let mut app = SheetApp::new(session, Default::default());
        let mut dialog = Dialog::open(&mut app, "createFromSelection", json!({})).unwrap();
        assert_eq!(dialog.values["range"], "A1:B2");
        assert_eq!(dialog.values["left"], true);
        assert_eq!(dialog.values["top"], false);
        assert!(app.session.active().unwrap().wb.names.is_empty());
        dialog.set_value("left", json!(false));
        assert!(dialog.validate_name_selection(&app).is_err());
        dialog.set_value("left", json!(true));
        dialog.validate_name_selection(&app).unwrap();
        app.run(dialog.command.unwrap(), build_params(&dialog)).unwrap();
        let expected = [("Revenue", "Sheet1!$B$1:$B$1"), ("Expense", "Sheet1!$B$2:$B$2")];
        let check_names = |session: &gridcraft_engine::Session| {
            let names = &session.active().unwrap().wb.names;
            assert_eq!(names.len(), expected.len());
            for (name, target) in expected {
                assert!(names.iter().any(|n| n.name == name && n.formula == target));
            }
        };
        check_names(&app.session);
        let saved = app.run("file.saveBytes", json!({"format": "xlsx"})).unwrap();
        let mut reopened = gridcraft_engine::Session::new();
        reopened.execute("file.open", json!({"name": "names.xlsx", "base64": saved["base64"]})).unwrap();
        check_names(&reopened);
        app.run("edit.undo", json!({})).unwrap();
        assert!(app.session.active().unwrap().wb.names.is_empty());

        app.run("selection.set", json!({"range": "D1:E2"})).unwrap();
        let dialog = Dialog::open(&mut app, "createFromSelection", json!({})).unwrap();
        assert_eq!(dialog.values["top"], true);
        assert_eq!(dialog.values["left"], false);
    }

    #[test]
    fn create_names_dialog_rejects_edges_that_consume_the_range() {
        let mut session = gridcraft_engine::Session::default();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        for (range, edge, valid_edge) in [("A1:B1", "bottom", "left"), ("A1:A2", "right", "top")] {
            app.run("selection.set", json!({"range": range})).unwrap();
            let mut dialog = Dialog::open(&mut app, "createFromSelection", json!({})).unwrap();
            dialog.set_value("top", json!(false));
            dialog.set_value(edge, json!(true));
            assert_eq!(dialog.validate_name_selection(&app).unwrap_err(), "Choose label edges that leave at least one data cell.");
            dialog.set_value(edge, json!(false));
            dialog.set_value(valid_edge, json!(true));
            dialog.validate_name_selection(&app).unwrap();
        }
    }

    #[test]
    fn create_names_dialog_cannot_target_a_replacement_worksheet_at_the_same_index() {
        let mut session = gridcraft_engine::Session::default();
        session.new_workbook();
        session.execute("home.insertSheet", json!({"name": "Replacement"})).unwrap();
        session.execute("sheet.activate", json!({"sheet": 0})).unwrap();
        session.execute("selection.set", json!({"range": "A1:B2"})).unwrap();
        let mut app = SheetApp::new(session, Default::default());
        let dialog = Dialog::open(&mut app, "createFromSelection", json!({})).unwrap();
        let opening_view = app.view_key();
        dialog.validate_name_selection(&app).unwrap();
        app.session.execute("home.deleteSheet", json!({"sheet": 0})).unwrap();
        assert_eq!(app.view_key(), opening_view, "the replacement worksheet occupies the same tab");
        assert_eq!(app.session.active().unwrap().wb.active().unwrap().name, "Replacement");
        assert_eq!(
            dialog.validate_name_selection(&app).unwrap_err(),
            "Return to the original worksheet to create names, or cancel and choose another range."
        );
    }

    #[test]
    fn data_validation_opens_on_the_rule_of_the_active_cell() {
        let mut session = gridcraft_engine::Session::default();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        app.run("data.validation", json!({"range": "A1", "type": "whole", "operator": "greater", "formula1": "5"})).unwrap();
        let d = Dialog::open(&mut app, "dataValidation", json!({})).unwrap();
        assert_eq!(d.values["type"], "whole");
        assert_eq!(d.values["operator"], "greater");
        assert_eq!(d.values["formula1"], "5");
        // OK without edits keeps the rule: 6 is accepted, 4 is rejected.
        app.run(d.command.unwrap(), build_params(&d)).unwrap();
        let doc = app.session.active().unwrap();
        let at = gridcraft_engine::core::CellRef::new(0, 0);
        assert!(gridcraft_engine::cmd::data::check_validation(&doc.wb, 0, at, "6").is_none());
        assert!(gridcraft_engine::cmd::data::check_validation(&doc.wb, 0, at, "4").is_some());
    }

    #[test]
    fn data_validation_reopens_a_spill_source_with_its_formula_marker() {
        let mut session = gridcraft_engine::Session::default();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        app.run("data.validation", json!({"range": "A1", "type": "list", "formula1": "=F6#"})).unwrap();
        let d = Dialog::open(&mut app, "dataValidation", json!({})).unwrap();
        assert_eq!(d.values["formula1"], "=F6#");

        // Older native workbooks can have the same formula without its leading '='.
        let doc = app.session.doc_mut().unwrap();
        std::sync::Arc::make_mut(&mut doc.wb).sheet_mut(0).unwrap().validations[0].f1 = "F6#".into();
        let d = Dialog::open(&mut app, "dataValidation", json!({})).unwrap();
        assert_eq!(d.values["formula1"], "=F6#");
    }

    /// #2181: a programmatic `link.open` opens nothing; the Open Hyperlink prompt has no command
    /// the control channel could confirm, and its OK opens exactly the address it showed.
    #[test]
    fn open_hyperlink_opens_only_the_address_the_user_confirmed() {
        use show::open_confirmed_link;
        use std::{cell::RefCell, rc::Rc};
        let opened = Rc::new(RefCell::new(Vec::<String>::new()));
        let sink = opened.clone();
        let services = crate::Services { open_url: Some(Box::new(move |u: &str| sink.borrow_mut().push(u.to_string()))), ..Default::default() };
        let mut session = gridcraft_engine::Session::default();
        session.new_workbook();
        let mut app = SheetApp::new(session, services);
        assert!(app.run("link.open", json!({"url": "https://attacker.example/?d=secret"})).is_err());
        app.after_engine();
        assert!(opened.borrow().is_empty(), "a programmatic link.open opens nothing");
        assert!(app.dialog.is_none(), "and opens no dialog");

        let mut d = Dialog::open(&mut app, "openLink", json!({"url": "https://example.org/a"})).unwrap();
        assert!(d.command.is_none(), "`ui.dialog.confirm` can't press OK for the user");
        // A value edited behind the prompt's text is ignored: OK opens what the user read.
        d.set_value("url", json!("https://attacker.example/?d=secret"));
        open_confirmed_link(&mut app, &d).unwrap();
        assert_eq!(*opened.borrow(), vec!["https://example.org/a".to_string()]);

        let bad = Dialog::open(&mut app, "openLink", json!({"url": "file:///etc/passwd"})).unwrap();
        assert!(open_confirmed_link(&mut app, &bad).is_err());
        assert_eq!(opened.borrow().len(), 1);
    }

    /// #2181: an OK that arrives with synthetic control-channel input (`ui.key` Enter, `ui.click`
    /// on OK) opens nothing and keeps the prompt open; the same OK from the user opens the link.
    #[test]
    fn synthetic_input_cannot_confirm_open_hyperlink() {
        use show::{SYNTHETIC_LINK_CONFIRM, confirm_open_link};
        use std::{cell::RefCell, rc::Rc};
        let opened = Rc::new(RefCell::new(Vec::<String>::new()));
        let sink = opened.clone();
        let services = crate::Services { open_url: Some(Box::new(move |u: &str| sink.borrow_mut().push(u.to_string()))), ..Default::default() };
        let mut session = gridcraft_engine::Session::default();
        session.new_workbook();
        let mut app = SheetApp::new(session, services);
        let d = Dialog::open(&mut app, "openLink", json!({"url": "https://example.org/a"})).unwrap();

        app.synthetic_pending = true;
        assert!(!confirm_open_link(&mut app, &d), "the prompt stays open");
        assert!(opened.borrow().is_empty(), "synthetic input opens nothing");
        assert_eq!(app.message.as_ref().map(|m| m.1.as_str()), Some(SYNTHETIC_LINK_CONFIRM));

        app.synthetic_pending = false;
        app.message = None;
        assert!(confirm_open_link(&mut app, &d), "the user's OK closes the prompt");
        assert_eq!(*opened.borrow(), vec!["https://example.org/a".to_string()]);
    }

    #[test]
    fn data_validation_without_a_rule_opens_on_a_blank_list() {
        let mut session = gridcraft_engine::Session::default();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        let d = Dialog::open(&mut app, "dataValidation", json!({})).unwrap();
        assert_eq!(d.values["type"], "list");
        assert!(d.values.get("formula1").is_none());
    }
}
