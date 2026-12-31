//! The eyedropper of the Fill Color and Font Color menus: the next click on a cell takes its fill
//! or text color for the selected cells. Escape, typing or a right-click cancels.

use egui::{CursorIcon, Pos2, Response};
use gridcraft_engine::Selection;
use serde_json::json;

use super::cell_paint::{display_text, look};
use super::geo::Geo;
use super::{CellRef, CfCache, Color, Color32, Sheet, SheetApp, Workbook};

/// The color the eyedropper takes from a cell and sets on the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickedColor {
    Fill,
    Font,
}

impl PickedColor {
    /// The color the `ui.eyedropper` command names.
    pub(crate) fn parse(id: &str) -> Option<Self> {
        match id {
            "fill" => Some(Self::Fill),
            "font" => Some(Self::Font),
            _ => None,
        }
    }

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Fill => "fill",
            Self::Font => "font",
        }
    }
}

/// An armed eyedropper.
#[derive(Clone, Debug)]
pub struct Eyedropper {
    color: PickedColor,
    target: Target,
    /// The button went down on a cell and is still down.
    pressed: bool,
    /// Escape or typing came while the button was down: its release must not pick or select.
    cancelled: bool,
    /// The folders of the agent that armed it: whoever clicks, the color is the agent's for AutoSave.
    #[cfg(not(target_arch = "wasm32"))]
    agent: Option<crate::AgentRoots>,
}

/// The cells to color: a selection on a sheet of an open workbook.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    workbook: u64,
    sheet: u64,
    selection: Selection,
}

impl Target {
    fn current(app: &SheetApp) -> Option<Target> {
        let d = app.session.active()?;
        Some(Target { workbook: d.uid, sheet: d.wb.active()?.uid.get(), selection: d.selection.clone() })
    }
}

/// Makes the next click on a cell pick `color`, in place of any other tool waiting for a click.
pub(crate) fn arm(app: &mut SheetApp, color: PickedColor) {
    if app.editor.is_some() && !app.commit_edit(0, 0, false, false) {
        return;
    }
    app.grid.placing = None;
    app.session.format_painter = None;
    app.session.draw_tool.clear();
    app.grid.eyedropper = Target::current(app).map(|target| Eyedropper {
        color,
        target,
        pressed: false,
        cancelled: false,
        #[cfg(not(target_arch = "wasm32"))]
        agent: gridcraft_engine::file_access::current(),
    });
}

/// Handles the pointer and Escape for an armed eyedropper. True when it used them.
pub(super) fn interact(app: &mut SheetApp, resp: &Response, geo: &Geo, sh: &Sheet, wb: &Workbook, pos: Option<Pos2>) -> bool {
    let Some(mut armed) = app.grid.eyedropper.take() else { return false };
    let escape = crate::framework::escape_pressed(&resp.ctx);
    let typed = typed(&resp.ctx) && !super::keyboard::keyboard_elsewhere(app, &resp.ctx, resp);
    if !armed.pressed && (escape || typed) {
        // Typing goes on to the cell, also when a protected one refuses it.
        return escape;
    }
    armed.cancelled |= escape || typed;
    let pointer = resp.ctx.input(|i| i.pointer.clone());
    if other_work_started(app, &armed) || resp.contains_pointer() && pointer.secondary_pressed() {
        return false;
    }
    let pointed = pos.filter(|p| geo.in_cells(*p));
    let pressed = armed.pressed || pointed.is_some() && resp.contains_pointer() && pointer.primary_pressed();
    armed.pressed = pressed && pointer.primary_down();
    if pressed && !armed.pressed && armed.cancelled {
        return true;
    }
    match pointed.filter(|p| pressed && !armed.pressed && !under_object(app, geo, sh, *p)) {
        Some(p) => {
            // `wb` can be older: a zoom still gliding changed the workbook earlier in this frame.
            #[cfg(not(target_arch = "wasm32"))]
            let before = app.session.active().map(|d| d.wb.clone());
            apply(app, armed.color, shown_color(wb, sh, geo.cell_at(sh, p), armed.color));
            #[cfg(not(target_arch = "wasm32"))]
            keep_in_agent_folders(app, before.as_deref(), armed.agent);
        }
        None => app.grid.eyedropper = Some(armed),
    }
    pressed
}

fn typed(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Text(_))))
}

/// The cursor at `p` in the cells while the eyedropper is armed.
pub(super) fn cursor(app: &SheetApp, geo: &Geo, sh: &Sheet, p: Pos2) -> Option<CursorIcon> {
    app.grid.eyedropper.as_ref()?;
    Some(if under_object(app, geo, sh, p) { CursorIcon::NotAllowed } else { CursorIcon::Crosshair })
}

/// Whether a chart, picture, shape or control covers the cell at `p`, whose color is not visible.
fn under_object(app: &SheetApp, geo: &Geo, sh: &Sheet, p: Pos2) -> bool {
    crate::chartview::hit(app, geo, sh, p).is_some()
}

/// Whether the user moved the selection or started something else that takes clicks on cells.
fn other_work_started(app: &SheetApp, armed: &Eyedropper) -> bool {
    app.editor.is_some()
        || app.dialog.as_ref().is_some_and(|d| d.ref_box_picks() || d.picks_references())
        || app.grid.placing.is_some()
        || app.session.format_painter.is_some()
        || !app.session.draw_tool.is_empty()
        || Target::current(app).as_ref() != Some(&armed.target)
}

/// The color `cell` shows, with table styles, conditional formats and number format colors, or
/// `None` for No Fill and the automatic text color.
fn shown_color(wb: &Workbook, sh: &Sheet, cell: CellRef, color: PickedColor) -> Option<Color32> {
    let cell = sh.merge_at(cell).map_or(cell, |merged| merged.start);
    let (shown, _) = look(wb, wb.active_sheet(), sh, cell, &mut CfCache::default());
    match color {
        PickedColor::Fill => shown.fill,
        PickedColor::Font => {
            // The width only matters to how many digits show.
            let (_, format_color, ..) = display_text(wb, sh, cell, &sh.value(cell), &shown.style, 1000.0, 10.0);
            format_color.or_else(|| (shown.style.font.color != Color::Auto).then_some(shown.text_color))
        }
    }
}

/// Sets `picked` on the selection, and on the menu's button for the next cells.
fn apply(app: &mut SheetApp, color: PickedColor, picked: Option<Color32>) {
    let hex = picked.map(|c| format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b()));
    let (command, none, last) = match color {
        PickedColor::Fill => ("home.fillColor", "none", &mut app.grid.last_fill),
        PickedColor::Font => ("home.fontColor", "auto", &mut app.grid.last_font_color),
    };
    if let Some(hex) = &hex {
        last.clone_from(hex);
    }
    app.run_or_alert(command, json!({"color": hex.as_deref().unwrap_or(none)}));
}

/// When an agent armed the eyedropper and the pick changed the workbook from `before`, AutoSave
/// writes it only inside that agent's folders, as it does for the agent's other changes.
#[cfg(not(target_arch = "wasm32"))]
fn keep_in_agent_folders(app: &mut SheetApp, before: Option<&Workbook>, agent: Option<crate::AgentRoots>) {
    let (Some(roots), Some(before), Some(doc)) = (agent, before, app.session.active()) else { return };
    if doc.is_dirty() && !std::ptr::eq(&*doc.wb, before) {
        app.agent_changed.insert(doc.uid, roots);
    }
}
