//! Selecting, resizing, deleting and opening floating objects (charts, pictures, shapes,
//! equations and slicers). Painting and hit-testing live in `chartview`.

use egui::{CursorIcon, Pos2, Rect, Vec2};
use gridcraft_engine::model::{ObjKind, ObjRef, ShapeKind, Sheet};
use serde_json::json;

use crate::SheetApp;

/// One of the eight resize handles on a selected object's frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    TopLeft,
    Top,
    TopRight,
    Left,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl Handle {
    pub const ALL: [Handle; 8] =
        [Handle::TopLeft, Handle::Top, Handle::TopRight, Handle::Left, Handle::Right, Handle::BottomLeft, Handle::Bottom, Handle::BottomRight];

    /// Which edges the handle moves: -1 the left or top edge, 1 the right or bottom edge, 0 neither.
    pub fn sides(self) -> (i8, i8) {
        match self {
            Handle::TopLeft => (-1, -1),
            Handle::Top => (0, -1),
            Handle::TopRight => (1, -1),
            Handle::Left => (-1, 0),
            Handle::Right => (1, 0),
            Handle::BottomLeft => (-1, 1),
            Handle::Bottom => (0, 1),
            Handle::BottomRight => (1, 1),
        }
    }

    /// Where the handle sits on `r`.
    pub fn pos(self, r: Rect) -> Pos2 {
        let (sx, sy) = self.sides();
        let x = match sx {
            -1 => r.left(),
            1 => r.right(),
            _ => r.center().x,
        };
        let y = match sy {
            -1 => r.top(),
            1 => r.bottom(),
            _ => r.center().y,
        };
        Pos2::new(x, y)
    }

    /// The pointer shape over the handle (on a right-to-left sheet the diagonals swap, as the
    /// frame is mirrored on screen).
    pub fn cursor(self, rtl: bool) -> CursorIcon {
        match self {
            Handle::TopLeft | Handle::BottomRight if !rtl => CursorIcon::ResizeNwSe,
            Handle::TopRight | Handle::BottomLeft if rtl => CursorIcon::ResizeNwSe,
            Handle::TopLeft | Handle::BottomRight | Handle::TopRight | Handle::BottomLeft => CursorIcon::ResizeNeSw,
            Handle::Left | Handle::Right => CursorIcon::ResizeHorizontal,
            Handle::Top | Handle::Bottom => CursorIcon::ResizeVertical,
        }
    }
}

/// The handle of `r` under `p`: the nearest one within reach. Corners reach further than edge
/// midpoints, and the reach shrinks on small objects so that their middle still moves them.
pub fn handle_at(r: Rect, p: Pos2) -> Option<Handle> {
    let small = r.width().min(r.height());
    Handle::ALL
        .into_iter()
        .map(|h| {
            let (sx, sy) = h.sides();
            let reach = if sx != 0 && sy != 0 { 10.0f32 } else { 7.0 }.min((small / 3.0).max(4.0));
            (h, (h.pos(r) - p).length(), reach)
        })
        .filter(|(_, d, reach)| d <= reach)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(h, ..)| h)
}

/// The smallest size (points) a resize leaves: lines and arrows may lie flat, every other object
/// keeps some body.
pub fn min_size(sh: &Sheet, o: ObjRef) -> Vec2 {
    let flat = o.kind == ObjKind::Shape && sh.shapes.iter().any(|s| s.id == o.id && matches!(s.kind, ShapeKind::Line | ShapeKind::Arrow));
    if flat { Vec2::new(1.0, 0.0) } else { Vec2::new(8.0, 8.0) }
}

/// The sheet-point rectangle `[x0, y0, x1, y1]` after dragging `handle` by `d` points. Only the
/// grabbed edges move; they never cross the opposite edge (each keeps `min` from it) or leave
/// the sheet's top-left corner.
pub fn resized(orig: [f32; 4], handle: Handle, d: Vec2, min: Vec2) -> [f32; 4] {
    let [mut x0, mut y0, mut x1, mut y1] = orig;
    let (sx, sy) = handle.sides();
    match sx {
        -1 => x0 = (x0 + d.x).min(x1 - min.x).max(0.0),
        1 => x1 = (x1 + d.x).max(x0 + min.x),
        _ => {}
    }
    match sy {
        -1 => y0 = (y0 + d.y).min(y1 - min.y).max(0.0),
        1 => y1 = (y1 + d.y).max(y0 + min.y),
        _ => {}
    }
    [x0, y0, x1, y1]
}

/// What double-clicking an object opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenAction {
    /// Edit a text box's text in place (`text_box.rs`).
    EditText(u32),
    /// The Format Chart pane.
    FormatChart(u32),
    /// A form control's editor: a button's text, else Format Control.
    EditControl(u32),
    /// The equation editor.
    EditEquation(u32),
    /// Nothing beyond selecting it.
    Select,
}

pub fn open_action(sh: &Sheet, o: ObjRef) -> OpenAction {
    match o.kind {
        ObjKind::Chart => OpenAction::FormatChart(o.id),
        ObjKind::Equation => OpenAction::EditEquation(o.id),
        ObjKind::Shape if sh.shapes.iter().any(|s| s.id == o.id && matches!(s.kind, ShapeKind::TextBox | ShapeKind::WordArt)) => {
            OpenAction::EditText(o.id)
        }
        ObjKind::Control => OpenAction::EditControl(o.id),
        ObjKind::Shape | ObjKind::Image | ObjKind::Slicer => OpenAction::Select,
    }
}

impl SheetApp {
    /// Double-click on an object: selects it and opens what edits it (a text box in place, the
    /// Format Chart pane, the equation editor).
    pub fn open_object(&mut self, o: ObjRef) -> OpenAction {
        self.selected_object = Some(o);
        let action = self.session.active().and_then(|d| d.wb.active()).map_or(OpenAction::Select, |sh| open_action(sh, o));
        match action {
            OpenAction::EditText(id) => {
                self.begin_text_box_edit(id);
            }
            OpenAction::FormatChart(_) => self.grid.pane = Some("formatChart".into()),
            OpenAction::EditControl(id) => crate::control_ui::edit(self, id),
            OpenAction::EditEquation(id) => self.open_dialog("equation", json!({"id": id})),
            OpenAction::Select => {}
        }
        action
    }

    /// The selected object's id when it is a chart (the Chart Design tab and Format Chart pane).
    pub fn selected_chart(&self) -> Option<u32> {
        self.selected_object.filter(|o| o.kind == ObjKind::Chart).map(|o| o.id)
    }

    /// The selected object's id when it is an ink stroke. Ink to Math uses it so the conversion
    /// knows exactly which stroke the person picked, and the ribbon keeps its button disabled
    /// for every other selection.
    pub fn selected_ink(&self) -> Option<u32> {
        let object = self.selected_object.filter(|o| o.kind == ObjKind::Shape)?;
        let sheet = self.session.active()?.wb.active()?;
        sheet.shapes.iter().find(|s| s.id == object.id && s.kind == ShapeKind::Ink).map(|s| s.id)
    }

    /// Selects the object with id `id` on the active sheet, whatever its kind; `None` (or an id
    /// that is not there) clears the selection.
    pub fn select_object_id(&mut self, id: Option<u32>) {
        self.selected_object = id.and_then(|id| self.session.active().and_then(|d| d.wb.active()).and_then(|sh| sh.object_ref(id)));
    }

    /// Deletes the selected object (Delete and Backspace). False when nothing on the active
    /// sheet is selected, so the key clears cells instead.
    pub fn delete_selected_object(&mut self) -> bool {
        let Some(o) = self.selected_object.take() else { return false };
        if !self.session.active().and_then(|d| d.wb.active()).is_some_and(|sh| sh.has_object(o)) {
            return false;
        }
        self.run_or_alert("object.delete", json!({"kind": o.kind.name(), "id": o.id}));
        true
    }

    /// Drops the selection when its object is gone from the active sheet (deleted, undone, or
    /// another sheet or workbook became active).
    pub fn prune_selected_object(&mut self) {
        if let Some(o) = self.selected_object
            && !self.session.active().and_then(|d| d.wb.active()).is_some_and(|sh| sh.has_object(o))
        {
            self.selected_object = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2};
    use gridcraft_engine::ink_math::{InkRaster, MathModelStatus, MathRecognizeError, MathRecognizer};

    struct FakeMath(Result<&'static str, &'static str>);
    impl MathRecognizer for FakeMath {
        fn model_name(&self) -> String {
            "Fake math model".into()
        }
        fn status(&self) -> MathModelStatus {
            MathModelStatus::ready("Fake math model", None)
        }
        fn recognize(&self, _ink: &InkRaster) -> Result<String, MathRecognizeError> {
            self.0.map(str::to_string).map_err(|message| MathRecognizeError::Refused(message.into()))
        }
        fn setup_help(&self) -> Option<&'static str> {
            Some("Install Qwen3VL in the model folder.")
        }
    }

    fn sheet_shapes(app: &SheetApp) -> &[gridcraft_engine::model::Shape] {
        &app.session.active().unwrap().wb.active().unwrap().shapes
    }

    fn finish_math(app: &mut SheetApp) {
        for _ in 0..600 {
            app.poll_math_pending();
            if app.math_pending.is_none() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the Ink to Math worker did not finish");
    }

    struct Blocking {
        entered: std::sync::mpsc::Sender<()>,
        release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    }
    impl MathRecognizer for Blocking {
        fn model_name(&self) -> String {
            "Blocking".into()
        }
        fn status(&self) -> MathModelStatus {
            MathModelStatus::ready("Blocking", None)
        }
        fn recognize(&self, _ink: &InkRaster) -> Result<String, MathRecognizeError> {
            let _ = self.entered.send(());
            self.release.lock().unwrap().recv().map_err(|_| MathRecognizeError::Refused("released".into()))?;
            Ok("x + y".into())
        }
    }

    fn blocking_services() -> (crate::Services, std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let services = crate::Services {
            math_recognizer: Some(std::sync::Arc::new(Blocking { entered: entered_tx, release: std::sync::Mutex::new(release_rx) })),
            ..Default::default()
        };
        (services, entered_rx, release_tx)
    }

    #[test]
    fn menu_ink_to_math_recognizes_off_the_ui_thread_and_applies_the_result() {
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let ink =
            session.execute("draw.stroke", json!({"points": [[20.0, 20.0], [80.0, 30.0], [120.0, 50.0]]})).unwrap()["shape"].as_u64().unwrap() as u32;
        let (services, entered, release) = blocking_services();
        let mut app = SheetApp::new(session, services);
        app.select_object_id(Some(ink));

        app.run_or_alert("draw.inkToMath", json!({"id": ink}));
        assert!(app.math_pending.is_some(), "recognition runs on a worker instead of blocking the UI thread");
        assert_eq!(sheet_shapes(&app).len(), 1, "no workbook edit happens while recognition is running");
        entered.recv_timeout(std::time::Duration::from_secs(2)).expect("worker entered recognition");
        release.send(()).unwrap();
        finish_math(&mut app);

        let shapes = sheet_shapes(&app);
        assert_eq!(shapes.len(), 1);
        assert_eq!(shapes[0].kind, ShapeKind::Equation);
        assert_eq!(shapes[0].text, "x + y");
        assert!(
            app.session.journal.iter().any(|(id, params)| id == "draw.inkToMath" && params["id"] == json!(ink)),
            "the asynchronous conversion is journaled: {:?}",
            app.session.journal
        );
        assert!(app.selected_object.is_none(), "the removed ink is pruned from the object selection");
        app.session.execute("edit.undo", json!({})).unwrap();
        let shapes = sheet_shapes(&app);
        assert_eq!(shapes.len(), 1, "one undo restores the ink instead of the equation");
        assert_eq!(shapes[0].kind, ShapeKind::Ink);
        assert_eq!(shapes[0].id, ink);
    }

    #[test]
    fn late_ink_to_math_readiness_error_keeps_a_newer_dialog() {
        struct DelayedError {
            entered: std::sync::mpsc::Sender<()>,
            release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
        }
        impl MathRecognizer for DelayedError {
            fn model_name(&self) -> String {
                "Delayed".into()
            }
            fn status(&self) -> MathModelStatus {
                MathModelStatus::ready("Delayed", None)
            }
            fn recognize(&self, _ink: &InkRaster) -> Result<String, MathRecognizeError> {
                let _ = self.entered.send(());
                let _ = self.release.lock().unwrap().recv();
                Err(MathRecognizeError::ModelNotReady { folder: "/models/qwen3-vl".into(), problem: "late readiness failure".into() })
            }
        }

        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let ink =
            session.execute("draw.stroke", json!({"points": [[20.0, 20.0], [80.0, 30.0], [120.0, 50.0]]})).unwrap()["shape"].as_u64().unwrap() as u32;
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let services = crate::Services {
            math_recognizer: Some(std::sync::Arc::new(DelayedError { entered: entered_tx, release: std::sync::Mutex::new(release_rx) })),
            ..Default::default()
        };
        let mut app = SheetApp::new(session, services);
        app.select_object_id(Some(ink));
        app.run_or_alert("draw.inkToMath", json!({"id": ink}));
        entered_rx.recv_timeout(std::time::Duration::from_secs(2)).expect("worker entered recognition");
        app.open_dialog("about", json!({}));
        release_tx.send(()).unwrap();
        finish_math(&mut app);

        assert_eq!(app.dialog.as_ref().map(|d| d.name()), Some("about"), "the newer dialog stays open");
        assert!(app.message.as_ref().is_some_and(|(_, m)| m.contains("late readiness failure")), "{:?}", app.message);
    }

    #[test]
    fn late_ink_to_math_readiness_error_does_not_target_another_workbook() {
        struct DelayedError {
            entered: std::sync::mpsc::Sender<()>,
            release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
        }
        impl MathRecognizer for DelayedError {
            fn model_name(&self) -> String {
                "Delayed".into()
            }
            fn status(&self) -> MathModelStatus {
                MathModelStatus::ready("Delayed", None)
            }
            fn recognize(&self, _ink: &InkRaster) -> Result<String, MathRecognizeError> {
                let _ = self.entered.send(());
                let _ = self.release.lock().unwrap().recv();
                Err(MathRecognizeError::ModelNotReady { folder: "/models/qwen3-vl".into(), problem: "late readiness failure".into() })
            }
        }

        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let ink =
            session.execute("draw.stroke", json!({"points": [[20.0, 20.0], [80.0, 30.0], [120.0, 50.0]]})).unwrap()["shape"].as_u64().unwrap() as u32;
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let services = crate::Services {
            math_recognizer: Some(std::sync::Arc::new(DelayedError { entered: entered_tx, release: std::sync::Mutex::new(release_rx) })),
            ..Default::default()
        };
        let mut app = SheetApp::new(session, services);
        app.select_object_id(Some(ink));
        app.run_or_alert("draw.inkToMath", json!({"id": ink}));
        entered_rx.recv_timeout(std::time::Duration::from_secs(2)).expect("worker entered recognition");
        app.session.new_workbook();
        release_tx.send(()).unwrap();
        finish_math(&mut app);

        assert!(app.dialog.is_none(), "the model panel does not open for another workbook");
        assert!(app.message.as_ref().is_some_and(|(_, m)| m.contains("could not run for the workbook")), "{:?}", app.message);
    }

    #[test]
    fn menu_ink_to_math_discards_a_result_after_the_selection_changes() {
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let first =
            session.execute("draw.stroke", json!({"points": [[20.0, 20.0], [80.0, 30.0], [120.0, 50.0]]})).unwrap()["shape"].as_u64().unwrap() as u32;
        let second = session.execute("draw.stroke", json!({"points": [[200.0, 20.0], [280.0, 30.0], [320.0, 50.0]]})).unwrap()["shape"]
            .as_u64()
            .unwrap() as u32;
        let (services, entered, release) = blocking_services();
        let mut app = SheetApp::new(session, services);
        app.select_object_id(Some(first));

        app.run_or_alert("draw.inkToMath", json!({"id": first}));
        entered.recv_timeout(std::time::Duration::from_secs(2)).expect("worker entered recognition");
        app.select_object_id(Some(second));
        release.send(()).unwrap();
        finish_math(&mut app);

        assert!(app.message.as_ref().is_some_and(|(_, m)| m.contains("cancelled")), "{:?}", app.message);
        let shapes = sheet_shapes(&app);
        assert_eq!(shapes.len(), 2, "the stale result changes nothing");
        assert!(shapes.iter().all(|s| s.kind == ShapeKind::Ink));
    }

    #[test]
    fn ink_to_math_is_offered_only_for_a_selected_ink_stroke() {
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let ink =
            session.execute("draw.stroke", json!({"points": [[20.0, 20.0], [80.0, 30.0], [120.0, 50.0]]})).unwrap()["shape"].as_u64().unwrap() as u32;
        let rectangle = session.execute("insert.shape", json!({"kind": "rectangle"})).unwrap()["shape"].as_u64().unwrap() as u32;
        let mut app = SheetApp::new(session, Default::default());

        app.select_object_id(Some(ink));
        assert_eq!(app.selected_ink(), Some(ink));
        app.select_object_id(Some(rectangle));
        assert_eq!(app.selected_ink(), None);
        app.selected_object = None;
        assert_eq!(app.selected_ink(), None);
    }

    #[test]
    fn ink_to_math_without_a_model_opens_the_model_panel_and_keeps_the_ink() {
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let ink =
            session.execute("draw.stroke", json!({"points": [[20.0, 20.0], [80.0, 30.0], [120.0, 50.0]]})).unwrap()["shape"].as_u64().unwrap() as u32;
        let missing = std::env::temp_dir().join(format!("gridcraft-ui-ink-math-missing-{}-{ink}", std::process::id()));
        let services = crate::Services { math_model_dir: Some(missing), ..Default::default() };
        let mut app = SheetApp::new(session, services);
        app.select_object_id(Some(ink));

        assert!(app.run("draw.inkToMath", json!({"id": ink})).is_err());
        assert!(app.dialog.is_none(), "programmatic calls do not open the model panel");
        app.run_or_alert("draw.inkToMath", json!({"id": ink}));
        assert_eq!(app.dialog.as_ref().map(|d| d.name()), Some("inkMathModel"));
        let sheet = app.session.active().unwrap().wb.active().unwrap();
        assert_eq!(sheet.shapes.len(), 1);
        assert_eq!(sheet.shapes[0].kind, ShapeKind::Ink);
    }

    #[test]
    fn menu_ink_to_math_uses_the_selected_stroke_and_requires_a_selection() {
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let first =
            session.execute("draw.stroke", json!({"points": [[20.0, 20.0], [80.0, 30.0], [120.0, 50.0]]})).unwrap()["shape"].as_u64().unwrap() as u32;
        let last = session.execute("draw.stroke", json!({"points": [[200.0, 20.0], [280.0, 30.0], [320.0, 50.0]]})).unwrap()["shape"]
            .as_u64()
            .unwrap() as u32;
        let rectangle = session.execute("insert.shape", json!({"kind": "rectangle"})).unwrap()["shape"].as_u64().unwrap() as u32;
        let mut app = SheetApp::new(session, Default::default());
        app.session.set_math_recognizer(Some(std::sync::Arc::new(FakeMath(Ok("x + y")))));

        app.select_object_id(None);
        app.run_or_alert("draw.inkToMath", json!({}));
        assert!(app.message.is_some(), "no selection is refused");
        assert_eq!(sheet_shapes(&app).len(), 3);

        app.select_object_id(Some(rectangle));
        app.message = None;
        app.run_or_alert("draw.inkToMath", json!({}));
        assert!(app.message.is_some(), "a non-ink selection is refused");
        assert_eq!(sheet_shapes(&app).len(), 3);

        app.select_object_id(Some(first));
        app.run_or_alert("draw.inkToMath", json!({}));
        finish_math(&mut app);
        let shapes = sheet_shapes(&app);
        assert_eq!(shapes.len(), 3);
        assert!(shapes.iter().any(|s| s.id == last && s.kind == ShapeKind::Ink), "the last stroke is untouched");
        assert!(!shapes.iter().any(|s| s.id == first), "the selected stroke was converted");
        assert!(shapes.iter().any(|s| s.kind == ShapeKind::Equation), "an equation was inserted");
    }

    #[test]
    fn recognizer_refusal_is_shown_while_the_model_panel_is_open() {
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let ink =
            session.execute("draw.stroke", json!({"points": [[20.0, 20.0], [80.0, 30.0], [120.0, 50.0]]})).unwrap()["shape"].as_u64().unwrap() as u32;
        let missing = std::env::temp_dir().join(format!("gridcraft-ui-ink-math-refused-{}-{ink}", std::process::id()));
        let services = crate::Services { math_model_dir: Some(missing), ..Default::default() };
        let mut app = SheetApp::new(session, services);
        app.select_object_id(Some(ink));
        app.run_or_alert("draw.inkToMath", json!({"id": ink}));
        assert_eq!(app.dialog.as_ref().map(|d| d.name()), Some("inkMathModel"));
        assert!(app.message.is_none());

        // A recognizer refusal that happens to contain the old readiness phrase is still a
        // recognition error and must be shown, not swallowed as a model-panel readiness error.
        app.session.set_math_recognizer(Some(std::sync::Arc::new(FakeMath(Err("but this build has no local handwriting math recognizer")))));
        app.run_or_alert("draw.inkToMath", json!({"id": ink}));
        finish_math(&mut app);
        let message = app.message.as_ref().expect("the recognizer refusal is shown").1.clone();
        assert!(message.contains("couldn't read the ink"), "{message}");
    }

    #[test]
    fn ink_to_math_panel_refreshes_with_the_new_readiness_error() {
        struct NotReady;
        impl MathRecognizer for NotReady {
            fn model_name(&self) -> String {
                "Fake math model".into()
            }
            fn status(&self) -> MathModelStatus {
                MathModelStatus::not_ready("Fake math model", Some(std::path::PathBuf::from("/models/qwen3-vl")), "HTTP 500 from local server")
            }
            fn recognize(&self, _ink: &InkRaster) -> Result<String, MathRecognizeError> {
                Err(MathRecognizeError::Unavailable("not used".into()))
            }
        }

        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let ink =
            session.execute("draw.stroke", json!({"points": [[20.0, 20.0], [80.0, 30.0], [120.0, 50.0]]})).unwrap()["shape"].as_u64().unwrap() as u32;
        let missing = std::env::temp_dir().join(format!("gridcraft-ui-ink-math-refresh-{}-{ink}", std::process::id()));
        let services = crate::Services { math_model_dir: Some(missing), ..Default::default() };
        let mut app = SheetApp::new(session, services);
        app.select_object_id(Some(ink));
        app.run_or_alert("draw.inkToMath", json!({"id": ink}));
        assert_eq!(app.dialog.as_ref().map(|d| d.name()), Some("inkMathModel"));

        app.session.set_math_recognizer(Some(std::sync::Arc::new(NotReady)));
        app.run_or_alert("draw.inkToMath", json!({"id": ink}));
        finish_math(&mut app);
        let d = app.dialog.as_ref().expect("the updated panel is open");
        assert_eq!(d.values.get("folder").and_then(|v| v.as_str()), Some("/models/qwen3-vl"));
        assert_eq!(d.values.get("reason").and_then(|v| v.as_str()), Some("HTTP 500 from local server"));
        assert!(app.message.is_none());
    }

    #[test]
    fn ink_to_math_shows_other_errors_while_the_model_panel_is_open() {
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let ink =
            session.execute("draw.stroke", json!({"points": [[20.0, 20.0], [80.0, 30.0], [120.0, 50.0]]})).unwrap()["shape"].as_u64().unwrap() as u32;
        let missing = std::env::temp_dir().join(format!("gridcraft-ui-ink-math-protected-{}-{ink}", std::process::id()));
        let services = crate::Services { math_model_dir: Some(missing), ..Default::default() };
        let mut app = SheetApp::new(session, services);
        app.select_object_id(Some(ink));

        app.run_or_alert("draw.inkToMath", json!({"id": ink}));
        assert_eq!(app.dialog.as_ref().map(|d| d.name()), Some("inkMathModel"));
        assert!(app.message.is_none(), "the model panel explains the first error");

        app.session.execute("review.protectSheet", json!({})).unwrap();
        app.run_or_alert("draw.inkToMath", json!({"id": ink}));
        let message = app.message.as_ref().expect("the protected-sheet error is shown").1.clone();
        assert!(message.contains("protected sheet"), "{message} explains the protection");
    }

    #[test]
    fn handles_sit_on_the_frame_and_corners_win() {
        let r = Rect::from_min_size(pos2(100.0, 100.0), vec2(200.0, 100.0));
        for h in Handle::ALL {
            assert_eq!(handle_at(r, h.pos(r)), Some(h));
        }
        assert_eq!(handle_at(r, r.center()), None);
        assert_eq!(handle_at(r, pos2(106.0, 106.0)), Some(Handle::TopLeft));
        // A tiny object keeps its middle for moving.
        let tiny = Rect::from_min_size(pos2(0.0, 0.0), vec2(12.0, 12.0));
        assert_eq!(handle_at(tiny, tiny.center()), None);
    }

    #[test]
    fn resizing_moves_only_the_grabbed_edges_and_never_inverts() {
        let o = [10.0, 20.0, 110.0, 70.0];
        let m = vec2(8.0, 8.0);
        assert_eq!(resized(o, Handle::BottomRight, vec2(5.0, 6.0), m), [10.0, 20.0, 115.0, 76.0]);
        assert_eq!(resized(o, Handle::TopLeft, vec2(5.0, 6.0), m), [15.0, 26.0, 110.0, 70.0]);
        assert_eq!(resized(o, Handle::Top, vec2(50.0, 6.0), m), [10.0, 26.0, 110.0, 70.0]);
        assert_eq!(resized(o, Handle::Right, vec2(-500.0, 6.0), m), [10.0, 20.0, 18.0, 70.0]);
        assert_eq!(resized(o, Handle::Left, vec2(-500.0, 0.0), m), [0.0, 20.0, 110.0, 70.0]);
        assert_eq!(resized(o, Handle::BottomLeft, vec2(500.0, 500.0), m), [102.0, 20.0, 110.0, 570.0]);
    }

    #[test]
    fn diagonal_cursors_swap_on_a_mirrored_sheet() {
        assert_eq!(Handle::BottomRight.cursor(false), CursorIcon::ResizeNwSe);
        assert_eq!(Handle::BottomRight.cursor(true), CursorIcon::ResizeNeSw);
        assert_eq!(Handle::TopRight.cursor(false), CursorIcon::ResizeNeSw);
        assert_eq!(Handle::TopRight.cursor(true), CursorIcon::ResizeNwSe);
        assert_eq!(Handle::Left.cursor(true), CursorIcon::ResizeHorizontal);
    }
}
