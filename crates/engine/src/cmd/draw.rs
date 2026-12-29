//! Draw tab: pen and eraser tools, ink strokes, Ink to Shape, Ink to Math.

use gridcraft_core::CellRef;
use gridcraft_model::{Anchor, AnchorMode, Color, Shape, ShapeKind};
use serde_json::{Value as Json, json};

use crate::ink_math::{self, MathRecognizeError};

use super::{CommandSpec, EngineError, PROTECTED, Result, Session, bad, bool_param, cmd, edit, f64_param, has_doc, ok, str_param, u32_param};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(noundo "draw.pen", "Pen", ["Draw", "Tools"], None, "{on?: bool, color?: hex, width?: 2}", has_doc, pen),
        cmd!(noundo "draw.eraser", "Eraser", ["Draw", "Tools"], None, "{on?: bool}", has_doc, eraser),
        cmd!(noundo "draw.lasso", "Lasso Select", ["Draw", "Tools"], None, "{} (selects ink by dragging; same as Select Objects)", has_doc, |s, _| {
            s.draw_tool = String::new();
            ok()
        }),
        cmd!("draw.stroke", "Ink Stroke", [], None, "{points: [[x,y],…] in sheet points, color?: hex, width?: 2}", has_doc, stroke),
        cmd!(
            "draw.inkToShape",
            "Ink to Shape",
            ["Draw", "Convert"],
            None,
            "{id?} converts an ink stroke (default: the last) into a rectangle, ellipse, triangle or line",
            has_doc,
            ink_to_shape
        ),
        cmd!(
            "draw.inkToMath",
            "Ink to Math",
            ["Draw", "Convert"],
            None,
            "{id?|points?: [[x,y],…], color?: hex} converts ink (default: the selected stroke, or the last) into an equation with the installed local handwriting math model; replaying this command re-runs recognition",
            has_doc,
            ink_to_math
        ),
    ]
}

fn pen(s: &mut Session, p: &Json) -> Result<Json> {
    let on = bool_param(p, "on").unwrap_or(s.draw_tool != "pen");
    s.draw_tool = if on { "pen".into() } else { String::new() };
    if let Some(c) = str_param(p, "color") {
        s.draw_color = c.to_string();
    }
    if let Some(w) = f64_param(p, "width") {
        s.draw_width = w.clamp(0.5, 40.0) as f32;
    }
    Ok(json!({"tool": s.draw_tool, "color": s.draw_color, "width": s.draw_width}))
}

fn eraser(s: &mut Session, p: &Json) -> Result<Json> {
    let on = bool_param(p, "on").unwrap_or(s.draw_tool != "eraser");
    s.draw_tool = if on { "eraser".into() } else { String::new() };
    Ok(json!({"tool": s.draw_tool}))
}

fn parse_points(t: &str) -> Vec<[f32; 2]> {
    t.split(';').filter_map(|pt| pt.split_once(',').and_then(|(x, y)| Some([x.parse().ok()?, y.parse().ok()?]))).collect()
}

fn stroke(s: &mut Session, p: &Json) -> Result<Json> {
    let pts: Vec<[f64; 2]> = p
        .get("points")
        .and_then(Json::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|q| Some([q.get(0)?.as_f64()?, q.get(1)?.as_f64()?]))
                .filter(|q| q[0].is_finite() && q[1].is_finite())
                .take(20_000)
                .collect()
        })
        .unwrap_or_default();
    if pts.len() < 2 {
        return Err(bad("draw.stroke", "a stroke needs at least two points"));
    }
    let minx = pts.iter().map(|q| q[0]).fold(f64::INFINITY, f64::min).max(0.0);
    let miny = pts.iter().map(|q| q[1]).fold(f64::INFINITY, f64::min).max(0.0);
    let maxx = pts.iter().map(|q| q[0]).fold(f64::NEG_INFINITY, f64::max);
    let maxy = pts.iter().map(|q| q[1]).fold(f64::NEG_INFINITY, f64::max);
    let color =
        str_param(p, "color").map(str::to_string).unwrap_or_else(|| if s.draw_color.is_empty() { "#1F5FC9".into() } else { s.draw_color.clone() });
    let width = f64_param(p, "width").map(|w| w as f32).unwrap_or(if s.draw_width <= 0.0 { 2.0 } else { s.draw_width }).clamp(0.5, 40.0);
    let d = s.doc()?;
    let si = d.wb.active_sheet();
    let sh = d.wb.sheet(si).ok_or(EngineError::NoDocument)?;
    let cell = CellRef::new(sh.row_at(miny), sh.col_at(minx));
    let dx = (minx - sh.col_left(cell.col)) as f32;
    let dy = (miny - sh.row_top(cell.row)) as f32;
    let text = pts.iter().map(|q| format!("{:.1},{:.1}", q[0] - minx, q[1] - miny)).collect::<Vec<_>>().join(";");
    let id = d.wb.next_object_id();
    let shape = Shape {
        math: Default::default(),
        id,
        kind: ShapeKind::Ink,
        anchor: Anchor {
            cell,
            dx,
            dy,
            width: (maxx - minx).max(1.0) as f32,
            height: (maxy - miny).max(1.0) as f32,
            // Ink is a freehand mark: pinned where it was drawn, it does not follow cells.
            mode: gridcraft_model::AnchorMode::Absolute,
        },
        fill: Color::from_hex(&format!("#{:02X}0000", width.round().clamp(0.0, 255.0) as u8)).unwrap_or_default(),
        line: Color::from_hex(&color).unwrap_or(Color::rgb(0x1F, 0x5F, 0xC9)),
        text,
        format: Default::default(),
        rotation: 0.0,
    };
    edit(s, |cx| {
        cx.sheet_mut(si)?.shapes.push(shape);
        Ok(json!({"shape": id}))
    })
}

/// Ink width is stored in the red channel of `fill` (shapes have no width field).
pub fn ink_width(sh: &Shape) -> f32 {
    match sh.fill {
        Color::Rgb(v) => ((v >> 16) & 0xFF).max(1) as f32,
        _ => 2.0,
    }
}

pub fn ink_points(sh: &Shape) -> Vec<[f32; 2]> {
    parse_points(&sh.text)
}

fn ink_to_shape(s: &mut Session, p: &Json) -> Result<Json> {
    let si = s.doc()?.wb.active_sheet();
    let id = u32_param(p, "id");
    edit(s, |cx| {
        let sh = cx.sheet_mut(si)?;
        let idx = match id {
            Some(id) => sh.shapes.iter().position(|x| x.id == id && x.kind == ShapeKind::Ink),
            None => sh.shapes.iter().rposition(|x| x.kind == ShapeKind::Ink),
        }
        .ok_or_else(|| bad("draw.inkToShape", "no ink stroke to convert"))?;
        let ink = sh.shapes.get_mut(idx).ok_or_else(|| bad("draw.inkToShape", "gone"))?;
        let pts = parse_points(&ink.text);
        let (w, h) = (ink.anchor.width.max(1.0), ink.anchor.height.max(1.0));
        let closed = match (pts.first(), pts.last()) {
            (Some(a), Some(b)) => ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt() < 0.25 * w.max(h),
            _ => false,
        };
        let kind = if !closed {
            ShapeKind::Line
        } else {
            // Corners hugging the bounding box mean a rectangle; one apex at the top a triangle.
            let near = |cx: f32, cy: f32| pts.iter().any(|q| ((q[0] - cx).powi(2) + (q[1] - cy).powi(2)).sqrt() < 0.15 * w.min(h).max(8.0));
            let corners = [near(0.0, 0.0), near(w, 0.0), near(0.0, h), near(w, h)].iter().filter(|b| **b).count();
            let apex = near(w / 2.0, 0.0);
            if corners >= 3 {
                ShapeKind::Rectangle
            } else if apex && near(0.0, h) && near(w, h) {
                ShapeKind::Triangle
            } else {
                ShapeKind::Ellipse
            }
        };
        let color = ink.line;
        ink.kind = kind;
        ink.fill = if kind == ShapeKind::Line { color } else { Color::Auto };
        ink.text = String::new();
        if kind == ShapeKind::Line && pts.first().zip(pts.last()).is_some_and(|(a, b)| a[1] > b[1]) {
            // Lines are drawn top-left to bottom-right; keep the stroke direction simple.
        }
        Ok(json!({"kind": format!("{kind:?}")}))
    })
}

/// The ink a conversion will use, already detached from the workbook so recognition can run
/// without touching it.
struct InkSource {
    /// The stroke to remove once an equation has been inserted; `None` for `{points}` input.
    id: Option<u32>,
    /// Points relative to the stroke's own top-left, as ink shapes store them.
    points: Vec<[f32; 2]>,
    anchor: Anchor,
    /// For `{points}` input, the requested sheet-point origin (top-left of the bounds).
    points_origin: Option<(f32, f32)>,
    line: Color,
    /// The stored stroke's own colour for a stroke-derived source; `None` for `{points}`.
    stroke_line: Option<Color>,
}

fn ink_to_math(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "draw.inkToMath";
    {
        let d = s.doc()?;
        let sheet = d.wb.active_sheet();
        if d.wb.sheet(sheet).is_some_and(|sh| sh.is_protected()) {
            return Err(EngineError::Other(PROTECTED.into()));
        }
    }
    if s.in_script() {
        return Err(EngineError::Other(
            "scripts can't run `draw.inkToMath`: it sends handwriting to the host recognizer, outside the workbook".into(),
        ));
    }
    if (crate::file_access::current().is_some() || s.automation_session()) && !s.math_automation_allowed() {
        return Err(EngineError::Other(
            "automation can't run `draw.inkToMath`: the host hasn't granted inference (set GRIDCRAFT_INK_MATH_AUTOMATION=1 to allow it)".into(),
        ));
    }
    let source = ink_source(s, p, CMD)?;
    let Some(recognizer) = s.math_recognizer().cloned() else {
        let folder = ink_math::session_model_folder(s);
        return Err(EngineError::MathRecognizerUnavailable { folder });
    };
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::disallowed_methods)] // never on wasm (see `elapsed_ms`)
    let step_started = Some(std::time::Instant::now());
    #[cfg(target_arch = "wasm32")]
    let step_started: Option<std::time::Instant> = None;
    let status = recognizer.status_within(s.math_deadline_ms.map(|ms| std::time::Duration::from_secs_f64((ms / 1000.0).max(0.0))));
    if status.expired {
        return Err(EngineError::Other("the macro deadline expired before the handwriting model could be checked".into()));
    }
    if !status.ready {
        let folder = status.folder_display();
        let problem = status.problem_text();
        return Err(EngineError::MathModelMissing { folder, problem });
    }
    let raster = ink_math::rasterise(&source.points).map_err(|e| bad(CMD, e))?;
    const SENT: &str = " (the handwriting was sent to the local recognizer)";
    // Verification and rasterising are part of the step: they come out of the macro's budget.
    let spent = elapsed_ms(step_started);
    let budget = s.math_deadline_ms.map(|ms| std::time::Duration::from_secs_f64(((ms - spent) / 1000.0).max(0.0)));
    s.math_inference_calls = s.math_inference_calls.saturating_add(1);
    let latex = match recognizer.recognize_within(&raster, budget) {
        Ok(latex) => latex,
        Err(MathRecognizeError::Unavailable(m)) => {
            return Err(bad(CMD, format!("the handwriting math recognizer is unavailable: {m}")));
        }
        Err(MathRecognizeError::Refused(m)) => {
            return Err(bad(CMD, format!("the handwriting math model couldn't read the ink: {m}")));
        }
        Err(MathRecognizeError::ModelNotReady { folder, problem }) => {
            return Err(EngineError::MathModelMissing { folder, problem });
        }
    };
    let model_name = recognizer.model_name();
    commit_ink_math(s, CMD, source.id, source.anchor, source.line, &latex, &model_name, SENT)
}

/// Prepares an Ink to Math conversion without recognizing: validates the target, script and
/// access rules, and rasterises the stroke for a UI worker.
impl Session {
    /// Whether a prepared job still belongs to the currently active workbook.
    pub fn ink_math_target_is_active(&self, job: &ink_math::InkMathJob) -> bool {
        self.active().is_some_and(|d| d.uid == job.doc)
    }

    /// Whether Ink to Math may run now: a macro debugger that locks the workbook must finish
    /// first, like any other command the lock does not allow.
    pub fn ink_math_admitted(&self) -> Result<()> {
        let locked = self.active().is_some_and(|d| self.macro_debug.as_ref().is_some_and(|m| m.locks(d.uid) && !m.stepping()));
        if locked {
            return Err(EngineError::Disabled("draw.inkToMath".into(), crate::macros::debug::BUSY.into()));
        }
        Ok(())
    }

    pub fn prepare_ink_math(&self, p: &Json) -> Result<ink_math::InkMathJob> {
        const CMD: &str = "draw.inkToMath";
        self.ink_math_admitted()?;
        {
            let d = self.doc()?;
            let sheet = d.wb.active_sheet();
            if d.wb.sheet(sheet).is_some_and(|sh| sh.is_protected()) {
                return Err(EngineError::Other(PROTECTED.into()));
            }
        }
        if self.in_script() {
            return Err(EngineError::Other(
                "scripts can't run `draw.inkToMath`: it sends handwriting to the host recognizer, outside the workbook".into(),
            ));
        }
        if (crate::file_access::current().is_some() || self.automation_session()) && !self.math_automation_allowed() {
            return Err(EngineError::Other(
                "automation can't run `draw.inkToMath`: the host hasn't granted inference (set GRIDCRAFT_INK_MATH_AUTOMATION=1 to allow it)".into(),
            ));
        }
        let source = ink_source(self, p, CMD)?;
        let Some(recognizer) = self.math_recognizer() else {
            let folder = ink_math::session_model_folder(self);
            return Err(EngineError::MathRecognizerUnavailable { folder });
        };
        let raster = ink_math::rasterise(&source.points).map_err(|e| bad(CMD, e))?;
        let d = self.doc()?;
        let sheet = d.wb.active_sheet();
        let sheet_name = d.wb.sheet(sheet).map(|sh| sh.name.clone()).unwrap_or_default();
        let sheet_uid = d.wb.sheet(sheet).map(|sh| sh.uid.get()).unwrap_or_default();
        Ok(ink_math::InkMathJob {
            raster,
            doc: d.uid,
            sheet,
            sheet_name,
            sheet_uid,
            selection: d.selection.clone(),
            ink_id: source.id,
            stroke: source.points.clone(),
            anchor: source.anchor,
            points_origin: source.points_origin,
            line: source.line,
            model_name: recognizer.model_name(),
            stroke_line: source.stroke_line,
            journal_params: p.clone(),
        })
    }

    /// Applies a recognized LaTeX result on the calling (UI) thread after rechecking the active
    /// workbook, sheet, selection and ink stroke. The removal and insertion stay one undo step.
    pub fn apply_ink_math(&mut self, job: &ink_math::InkMathJob, latex: &str) -> Result<Json> {
        const CMD: &str = "draw.inkToMath";
        self.ink_math_admitted()?;
        let (doc, sheet, sheet_name, sheet_uid, selection) = {
            let d = self.doc()?;
            let sheet = d.wb.active_sheet();
            (
                d.uid,
                sheet,
                d.wb.sheet(sheet).map(|sh| sh.name.clone()).unwrap_or_default(),
                d.wb.sheet(sheet).map(|sh| sh.uid.get()).unwrap_or_default(),
                d.selection.clone(),
            )
        };
        if doc != job.doc || sheet != job.sheet || sheet_name != job.sheet_name || sheet_uid != job.sheet_uid || selection != job.selection {
            return Err(EngineError::Other("Ink to Math was cancelled because the active workbook, sheet or selection changed".into()));
        }
        if let Some(ink) = job.ink_id {
            let d = self.doc()?;
            let sh = d.wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
            let Some(stroke) = sh.shapes.iter().find(|x| x.id == ink && x.kind == ShapeKind::Ink) else {
                return Err(bad(CMD, "the ink stroke is gone"));
            };
            if ink_points(stroke) != job.stroke || stroke.anchor != job.anchor || job.stroke_line.is_some_and(|line| stroke.line != line) {
                return Err(bad(CMD, "the ink stroke changed while the model was reading it"));
            }
        }
        if self.doc()?.wb.sheet(sheet).is_some_and(|sh| sh.is_protected()) {
            return Err(EngineError::Other(PROTECTED.into()));
        }
        // A `{points}` anchor is derived from the sheet layout: recompute it so a column or row
        // resize while recognition ran still places the equation where the requested points are.
        let anchor = match job.points_origin {
            Some((origin_x, origin_y)) => {
                let d = self.doc()?;
                let sh = d.wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
                let cell = CellRef::new(sh.row_at(f64::from(origin_y)), sh.col_at(f64::from(origin_x)));
                let dx = (f64::from(origin_x) - sh.col_left(cell.col)) as f32;
                let dy = (f64::from(origin_y) - sh.row_top(cell.row)) as f32;
                Anchor { cell, dx, dy, width: job.anchor.width, height: job.anchor.height, mode: AnchorMode::Absolute }
            }
            None => job.anchor,
        };
        const SENT: &str = " (the handwriting was sent to the local recognizer)";
        // One undo step: removing the ink and inserting the equation undo together.
        let result = self.grouped("Ink to Math", |s| commit_ink_math(s, CMD, job.ink_id, anchor, job.line, latex, &job.model_name, SENT))?;
        self.journal_from_host(CMD, &job.journal_params);
        Ok(result)
    }
}

/// Milliseconds since `t0`, or 0 where there is no clock (wasm).
fn elapsed_ms(t0: Option<std::time::Instant>) -> f64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        t0.map_or(0.0, |t0| t0.elapsed().as_secs_f64() * 1000.0)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = t0;
        0.0
    }
}

/// Validates the returned LaTeX and turns the source ink into an equation in one undo step.
#[allow(clippy::too_many_arguments)]
fn commit_ink_math(
    s: &mut Session,
    cmd: &str,
    removed: Option<u32>,
    anchor: Anchor,
    line: Color,
    raw_latex: &str,
    model_name: &str,
    sent: &str,
) -> Result<Json> {
    let latex = normalise_latex(raw_latex);
    if latex.is_empty() {
        return Err(bad(cmd, format!("the handwriting math model didn't recognize an equation in the selected ink{sent}")));
    }
    if latex.len() > gridcraft_math::MAX_SOURCE_BYTES {
        return Err(bad(cmd, format!("the recognized equation is longer than {} bytes{sent}", gridcraft_math::MAX_SOURCE_BYTES)));
    }
    // Lay it out before editing: a model (or the person's custom fake) can return anything, and
    // the workbook must stay exactly as it was when the source is not an equation.
    let list = super::equation::lay_out(cmd, &latex).map_err(|e| match e {
        EngineError::BadParams { cmd, msg } => EngineError::BadParams { cmd, msg: format!("{msg}{sent}") },
        other => other,
    })?;
    let (width, height) = super::equation::frame_for(&list, (super::equation::DEFAULT_SIZE_PT * super::equation::PX_PER_PT) as f32);
    let sheet = s.doc()?.wb.active_sheet();
    let id = s.doc()?.wb.next_object_id();
    let mut equation = Shape {
        id,
        kind: ShapeKind::Equation,
        anchor: Anchor { cell: anchor.cell, dx: anchor.dx, dy: anchor.dy, width, height, mode: AnchorMode::MoveOnly },
        fill: Color::Auto,
        line,
        text: latex.clone(),
        format: Default::default(),
        math: Default::default(),
        rotation: 0.0,
    };
    equation.math.refresh(&latex);
    edit(s, |cx| {
        let sh = cx.sheet_mut(sheet)?;
        if let Some(ink) = removed {
            let idx = sh.shapes.iter().position(|x| x.id == ink && x.kind == ShapeKind::Ink).ok_or_else(|| bad(cmd, "the ink stroke is gone"))?;
            sh.shapes.remove(idx);
        }
        sh.shapes.push(equation);
        Ok(json!({"equation": id, "latex": latex, "model": model_name}))
    })
}

/// Validates and detaches the ink a conversion reads: `{id}` (the selected stroke), `{points}`
/// (a stroke supplied by an automation caller), or else the last ink stroke on the sheet.
fn ink_source(s: &Session, p: &Json, cmd: &str) -> Result<InkSource> {
    let d = s.doc()?;
    let sheet = d.wb.active_sheet();
    let sh = d.wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    let id = match p.get("id") {
        None | Some(Json::Null) => None,
        Some(value) => Some(value.as_u64().and_then(|n| u32::try_from(n).ok()).ok_or_else(|| bad(cmd, "`id` must be an ink shape id"))?),
    };
    if let Some(id) = id {
        let ink = sh.shapes.iter().find(|x| x.id == id && x.kind == ShapeKind::Ink).ok_or_else(|| bad(cmd, format!("no ink stroke with id {id}")))?;
        let points = ink_points(ink);
        if points.len() > ink_math::MAX_POINTS {
            return Err(bad(cmd, "the ink stroke has too many points"));
        }
        if points.len() < 2 {
            return Err(bad(cmd, "the ink stroke has no points to recognize"));
        }
        return Ok(InkSource {
            id: Some(id),
            points,
            anchor: ink.anchor,
            points_origin: None,
            line: ink_line(p, cmd, ink.line)?,
            stroke_line: Some(ink.line),
        });
    }
    if let Some(points) = points_param(p, cmd)? {
        let (min_x, min_y, max_x, max_y) = bounds(&points);
        // Match draw.stroke: the sheet anchor never starts before the sheet's origin. Keeping
        // the offset non-negative also keeps XLSX placement in step when the file is reopened.
        let (origin_x, origin_y) = (min_x.max(0.0), min_y.max(0.0));
        let cell = CellRef::new(sh.row_at(f64::from(origin_y)), sh.col_at(f64::from(origin_x)));
        let dx = (f64::from(origin_x) - sh.col_left(cell.col)) as f32;
        let dy = (f64::from(origin_y) - sh.row_top(cell.row)) as f32;
        let local = points.iter().map(|q| [q[0] - origin_x, q[1] - origin_y]).collect();
        let line = ink_line(p, cmd, Color::from_hex(&s.draw_color).unwrap_or(Color::rgb(0x1F, 0x5F, 0xC9)))?;
        return Ok(InkSource {
            id: None,
            points: local,
            anchor: Anchor { cell, dx, dy, width: (max_x - origin_x).max(1.0), height: (max_y - origin_y).max(1.0), mode: AnchorMode::Absolute },
            points_origin: Some((origin_x, origin_y)),
            line,
            stroke_line: None,
        });
    }
    let ink = sh.shapes.iter().rfind(|x| x.kind == ShapeKind::Ink).ok_or_else(|| bad(cmd, "select an ink stroke to convert to an equation"))?;
    let points = ink_points(ink);
    if points.len() > ink_math::MAX_POINTS {
        return Err(bad(cmd, "the ink stroke has too many points"));
    }
    if points.len() < 2 {
        return Err(bad(cmd, "the ink stroke has no points to recognize"));
    }
    Ok(InkSource {
        id: Some(ink.id),
        points,
        anchor: ink.anchor,
        points_origin: None,
        line: ink_line(p, cmd, ink.line)?,
        stroke_line: Some(ink.line),
    })
}

/// The equation's line colour: an explicit `color` (hex or `auto`) overrides the default, which
/// is the stored stroke's own line for `{id}`/last-stroke input or the pen colour for `{points}`.
fn ink_line(p: &Json, cmd: &str, default: Color) -> Result<Color> {
    match str_param(p, "color") {
        Some("auto") => Ok(Color::Auto),
        Some(c) => Color::from_hex(c).ok_or_else(|| bad(cmd, "`color` must be a hex colour such as \"#1F4E79\", or \"auto\"")),
        None => Ok(default),
    }
}

fn points_param(p: &Json, cmd: &str) -> Result<Option<Vec<[f32; 2]>>> {
    let Some(value) = p.get("points") else { return Ok(None) };
    let Some(items) = value.as_array() else {
        return Err(bad(cmd, "`points` must be an array of [x, y] pairs"));
    };
    if items.len() > ink_math::MAX_POINTS {
        return Err(bad(cmd, "`points` has too many entries"));
    }
    let mut points = Vec::with_capacity(items.len());
    for item in items {
        let (Some(x), Some(y)) = (item.get(0).and_then(Json::as_f64), item.get(1).and_then(Json::as_f64)) else {
            return Err(bad(cmd, "`points` must be an array of [x, y] pairs"));
        };
        if !x.is_finite() || !y.is_finite() || x.abs() > 1_000_000.0 || y.abs() > 1_000_000.0 {
            return Err(bad(cmd, "`points` must hold finite coordinates within one million points"));
        }
        points.push([x as f32, y as f32]);
    }
    if points.len() < 2 {
        return Err(bad(cmd, "`points` needs at least two [x, y] pairs"));
    }
    Ok(Some(points))
}

fn bounds(points: &[[f32; 2]]) -> (f32, f32, f32, f32) {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for p in points {
        min_x = min_x.min(p[0]);
        min_y = min_y.min(p[1]);
        max_x = max_x.max(p[0]);
        max_y = max_y.max(p[1]);
    }
    (min_x, min_y, max_x, max_y)
}

/// A recognizer usually returns display math (`$$…$$`, `\[…\]`) or a fenced block; the equation
/// stores bare source, as `insert.equation` takes it.
fn normalise_latex(text: &str) -> String {
    let text = text.trim();
    let text = text
        .strip_prefix("```latex")
        .or_else(|| text.strip_prefix("```tex"))
        .or_else(|| text.strip_prefix("```"))
        .and_then(|rest| rest.strip_suffix("```"))
        .map(str::trim)
        .unwrap_or(text);
    for (open, close) in [("$$", "$$"), ("\\[", "\\]"), ("\\(", "\\)"), ("$", "$")] {
        if text.len() >= open.len() + close.len() && text.starts_with(open) && text.ends_with(close) {
            return text[open.len()..text.len() - close.len()].trim().to_string();
        }
    }
    text.to_string()
}
