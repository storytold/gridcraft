//! Ink to Math: the recognizer seam, the installed-model policy and the equation it inserts.

use std::sync::Arc;

use gridcraft_engine::Session;
use gridcraft_engine::ink_math::{InkRaster, MathModelStatus, MathRecognizeError, MathRecognizer};
use gridcraft_engine::model::{ObjKind, ShapeKind};
use serde_json::{Value as Json, json};

fn workbook() -> Session {
    let mut session = Session::new();
    session.new_workbook();
    session
}

struct FakeRecognizer {
    latex: String,
    status: MathModelStatus,
}

impl FakeRecognizer {
    fn ready(latex: &str) -> Self {
        Self { latex: latex.to_string(), status: MathModelStatus::ready("Fake math model", None) }
    }
}

impl MathRecognizer for FakeRecognizer {
    fn model_name(&self) -> String {
        self.status.name.clone()
    }

    fn status(&self) -> MathModelStatus {
        self.status.clone()
    }

    fn recognize(&self, ink: &InkRaster) -> Result<String, MathRecognizeError> {
        assert!(ink.width >= 8 && ink.height >= 8);
        assert_eq!(ink.luma.len(), (ink.width * ink.height) as usize);
        assert!(ink.luma.iter().any(|&p| p < 128), "the raster has ink on it");
        Ok(self.latex.clone())
    }
}

fn install_fake(session: &mut Session, latex: &str) {
    session.set_math_recognizer(Some(Arc::new(FakeRecognizer::ready(latex))));
}

fn shapes(session: &Session) -> &[gridcraft_engine::model::Shape] {
    &session.doc().unwrap().wb.active().unwrap().shapes
}

fn workbook_json(session: &Session) -> Json {
    serde_json::to_value(&*session.doc().unwrap().wb).unwrap()
}

fn draw_ink(session: &mut Session) -> u32 {
    session.execute("draw.stroke", json!({"points": [[120.0, 80.0], [170.0, 92.0], [210.0, 110.0]], "color": "#A12BCD", "width": 4})).unwrap()["shape"]
        .as_u64()
        .and_then(|id| u32::try_from(id).ok())
        .unwrap()
}

#[test]
fn a_prepared_points_job_recomputes_its_anchor_after_a_column_resize() {
    let points = json!({"points": [[100.0, 40.0], [160.0, 60.0]]});
    let mut session = workbook();
    install_fake(&mut session, "x + y");
    let job = session.prepare_ink_math(&points).unwrap();
    session.execute("home.columnWidth", json!({"cols": "A:A", "width": 140})).unwrap();
    session.apply_ink_math(&job, "x + y").unwrap();
    let applied = session.doc().unwrap().wb.active().unwrap().shapes[0].anchor;

    let mut fresh = workbook();
    install_fake(&mut fresh, "x + y");
    fresh.execute("home.columnWidth", json!({"cols": "A:A", "width": 140})).unwrap();
    let fresh_job = fresh.prepare_ink_math(&points).unwrap();
    fresh.apply_ink_math(&fresh_job, "x + y").unwrap();
    let expected = fresh.doc().unwrap().wb.active().unwrap().shapes[0].anchor;
    assert_eq!(applied, expected, "apply recomputes the cell and offset from the requested points");
    assert_eq!(applied.cell.col, 0, "100px sits inside column A once it grows to 140px");

    // A resize of the anchor's own column after apply keeps the stored anchor and the x position
    // it resolves to: the equation stays where it was placed.
    session.execute("home.columnWidth", json!({"cols": "A:A", "width": 200})).unwrap();
    let sh = session.doc().unwrap().wb.active().unwrap();
    let placed = sh.shapes[0].anchor;
    assert_eq!(placed, applied, "a resize after apply keeps the stored anchor");
    assert_eq!(sh.col_left(placed.cell.col) + f64::from(placed.dx), 100.0, "the equation keeps the x it was placed at");
}

#[test]
fn a_prepared_job_is_refused_after_its_sheet_is_replaced() {
    let mut session = workbook();
    session.execute("home.insertSheet", json!({"name": "Other"})).unwrap();
    session.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    let id = draw_ink(&mut session);
    install_fake(&mut session, "x + y");
    let job = session.prepare_ink_math(&json!({"id": id})).unwrap();
    // A replacement sheet with the same name and index is a different sheet.
    session.execute("home.deleteSheet", json!({"sheet": "Sheet1"})).unwrap();
    session.execute("home.insertSheet", json!({"name": "Sheet1", "before": 0})).unwrap();
    session.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    let err = session.apply_ink_math(&job, "x + y").unwrap_err().to_string();
    assert!(err.contains("cancelled"), "{err}");
}

#[test]
fn applying_a_prepared_job_refuses_a_recolored_ink_stroke() {
    let mut session = workbook();
    let id = draw_ink(&mut session);
    install_fake(&mut session, "x + y");
    let job = session.prepare_ink_math(&json!({"id": id})).unwrap();
    session.execute("chart.shapeOutline", json!({"id": id, "color": "#FF0000"})).unwrap();
    let err = session.apply_ink_math(&job, "x + y").unwrap_err().to_string();
    assert!(err.contains("changed while the model was reading it"), "{err}");
}

#[test]
fn applying_a_prepared_job_refuses_an_ink_stroke_that_moved() {
    let mut session = workbook();
    let id = draw_ink(&mut session);
    install_fake(&mut session, "x + y");
    let job = session.prepare_ink_math(&json!({"id": id})).unwrap();
    session.execute("object.move", json!({"kind": "shape", "id": id, "at": "D5"})).unwrap();
    let err = session.apply_ink_math(&job, "x + y").unwrap_err().to_string();
    assert!(err.contains("changed while the model was reading it"), "{err}");
}

#[test]
fn ink_math_prepare_and_apply_obey_the_debugger_lock() {
    let mut session = workbook();
    let id = draw_ink(&mut session);
    install_fake(&mut session, "x + y");
    let job = session.prepare_ink_math(&json!({"id": id})).unwrap();
    session
        .execute(
            "macro.save",
            json!({"name": "Lock", "steps": [
                {"command": "cell.set", "params": {"cell": "B1", "input": "1"}},
                {"command": "cell.set", "params": {"cell": "B2", "input": "2"}}
            ]}),
        )
        .unwrap();
    session.execute("macro.debug", json!({"action": "start", "name": "Lock"})).unwrap();
    let err = session.prepare_ink_math(&json!({"id": id})).unwrap_err().to_string();
    assert!(err.contains("Finish or stop the macro first"), "{err}");
    let err = session.apply_ink_math(&job, "x + y").unwrap_err().to_string();
    assert!(err.contains("Finish or stop the macro first"), "{err}");
    session.execute("automate.stopAction", json!({})).unwrap();
    let out = session.apply_ink_math(&job, "x + y").unwrap();
    assert_eq!(out["latex"], "x + y");
}

#[test]
fn a_rootless_automation_session_needs_the_inference_grant() {
    let mut session = workbook();
    let id = draw_ink(&mut session);
    install_fake(&mut session, "x + y");
    session.set_automation_session(true);
    let before = workbook_json(&session);
    let err = session.execute("draw.inkToMath", json!({"id": id})).unwrap_err().to_string();
    assert!(err.contains("hasn't granted inference"), "{err}");
    assert_eq!(workbook_json(&session), before);
    session.set_math_automation_allowed(true);
    let r = session.execute("draw.inkToMath", json!({"id": id})).unwrap();
    assert_eq!(r["latex"], "x + y");
}

#[test]
fn confined_automation_needs_an_explicit_inference_grant() {
    let dir = tempfile::tempdir().unwrap();
    let roots = gridcraft_engine::file_access::AutomationRoots::new(Some(dir.path()), None).unwrap();
    let mut session = workbook();
    let id = draw_ink(&mut session);
    install_fake(&mut session, "x + y");
    let before = workbook_json(&session);

    let err =
        gridcraft_engine::file_access::confine(roots.as_ref(), || session.execute("draw.inkToMath", json!({"id": id}))).unwrap_err().to_string();
    assert!(err.contains("hasn't granted inference"), "{err}");
    assert_eq!(workbook_json(&session), before, "the ungranted automation call changes nothing");

    session.set_math_automation_allowed(true);
    let r = gridcraft_engine::file_access::confine(roots.as_ref(), || session.execute("draw.inkToMath", json!({"id": id}))).unwrap();
    assert_eq!(r["latex"], "x + y");
}

#[test]
fn an_explicit_color_overrides_stored_ink_for_both_stored_ink_paths() {
    let mut session = workbook();
    let first = draw_ink(&mut session);
    let second = draw_ink(&mut session);
    install_fake(&mut session, "x");

    // {id, color} uses the explicit color and preserves the stroke's own line when color is omitted.
    let result = session.execute("draw.inkToMath", json!({"id": first, "color": "#008060"})).unwrap();
    let equation = shapes(&session).iter().find(|s| s.id == result["equation"].as_u64().unwrap() as u32).unwrap();
    assert_eq!(equation.line, gridcraft_engine::model::Color::from_hex("#008060").unwrap());

    // The last-stroke fallback also honors an explicit color, and keeps ink.line without one.
    let result = session.execute("draw.inkToMath", json!({"color": "#123456"})).unwrap();
    let equation = shapes(&session).iter().find(|s| s.id == result["equation"].as_u64().unwrap() as u32).unwrap();
    assert_eq!(equation.line, gridcraft_engine::model::Color::from_hex("#123456").unwrap());
    assert!(shapes(&session).iter().all(|s| s.id != second));
}

#[test]
fn a_fake_recognizer_turns_selected_ink_into_an_equation_in_one_undo_step() {
    let mut session = workbook();
    let id = draw_ink(&mut session);
    let ink = shapes(&session)[0].clone();
    install_fake(&mut session, "$$\\frac{x^2}{2}$$");
    let undo_len = session.doc().unwrap().undo.len();

    let result = session.execute("draw.inkToMath", json!({"id": id})).unwrap();
    assert_eq!(result["latex"], "\\frac{x^2}{2}");
    assert_eq!(result["model"], "Fake math model");

    let converted = shapes(&session);
    assert_eq!(converted.len(), 1, "the ink is gone and one equation remains");
    assert_eq!(converted[0].kind, ShapeKind::Equation);
    assert_eq!(converted[0].text, "\\frac{x^2}{2}");
    assert_eq!(converted[0].line, ink.line);
    assert_eq!(converted[0].anchor.cell, ink.anchor.cell);
    assert_eq!(converted[0].anchor.dx, ink.anchor.dx);
    assert_eq!(converted[0].anchor.dy, ink.anchor.dy);
    assert_eq!(converted[0].id, result["equation"].as_u64().unwrap() as u32);
    assert_eq!(session.doc().unwrap().undo.len(), undo_len + 1, "one undo step for the conversion");

    session.execute("edit.undo", json!({})).unwrap();
    let after = shapes(&session);
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].kind, ShapeKind::Ink);
    assert_eq!(after[0].id, id);
}

#[test]
fn points_without_an_existing_stroke_insert_at_their_own_anchor() {
    let mut session = workbook();
    install_fake(&mut session, "x + y = 7");

    let result = session.execute("draw.inkToMath", json!({"points": [[300.0, 220.0], [380.0, 240.0], [420.0, 280.0]], "color": "#008060"})).unwrap();
    assert_eq!(result["latex"], "x + y = 7");
    assert_eq!(shapes(&session).len(), 1);
    let equation = &shapes(&session)[0];
    assert_eq!(equation.kind, ShapeKind::Equation);
    assert_eq!(equation.text, "x + y = 7");
    assert_eq!(equation.line, gridcraft_engine::model::Color::from_hex("#008060").unwrap());
    // The stroke's top-left decides the cell, exactly as `draw.stroke` anchors ink.
    let sheet = session.doc().unwrap().wb.active().unwrap();
    assert_eq!(equation.anchor.cell, gridcraft_engine::core::CellRef::new(sheet.row_at(220.0), sheet.col_at(300.0)));
}

#[test]
fn negative_points_anchor_at_the_sheet_origin_like_draw_stroke() {
    let mut session = workbook();
    install_fake(&mut session, "x = y");

    let result = session.execute("draw.inkToMath", json!({"points": [[-10.0, 20.0], [30.0, 30.0]]})).unwrap();
    assert_eq!(result["latex"], "x = y");
    let equation = &shapes(&session)[0];
    assert_eq!(equation.kind, ShapeKind::Equation);
    assert!(equation.anchor.dx >= 0.0, "the anchor offset must not be negative");
    assert!(equation.anchor.dy >= 0.0, "the anchor offset must not be negative");
    let sheet = session.doc().unwrap().wb.active().unwrap();
    assert_eq!(equation.anchor.cell, gridcraft_engine::core::CellRef::new(sheet.row_at(20.0), sheet.col_at(0.0)));
}

#[test]
fn no_model_and_hostile_results_leave_the_workbook_unchanged() {
    // Without a recognizer at all, the command names the folder the build would use.
    let missing = std::env::temp_dir().join(format!("gridcraft-ink-math-missing-{}", std::process::id()));
    let mut session = workbook();
    let id = draw_ink(&mut session);
    session.set_math_model_dir(Some(missing.clone()));
    let before = workbook_json(&session);
    let undo_len = session.doc().unwrap().undo.len();
    let error = session.execute("draw.inkToMath", json!({"id": id})).unwrap_err();
    assert!(matches!(error, gridcraft_engine::EngineError::MathRecognizerUnavailable { .. }), "{error}");
    assert_eq!(workbook_json(&session), before);
    assert_eq!(session.doc().unwrap().undo.len(), undo_len);

    // A recognizer whose verified model status is not ready refuses before any image is built.
    let folder = std::env::temp_dir().join(format!("gridcraft-ink-math-absent-{}", std::process::id()));
    let mut session = workbook();
    let id = draw_ink(&mut session);
    session.set_math_recognizer(Some(Arc::new(FakeRecognizer {
        latex: "x".into(),
        status: MathModelStatus::not_ready("Fake math model", Some(folder.clone()), "the model folder is empty"),
    })));
    let before = workbook_json(&session);
    let undo_len = session.doc().unwrap().undo.len();
    let error = session.execute("draw.inkToMath", json!({"id": id})).unwrap_err();
    assert!(matches!(error, gridcraft_engine::EngineError::MathModelMissing { .. }), "{error}");
    assert!(error.to_string().contains(&folder.display().to_string()), "{error} names the model folder");
    assert_eq!(workbook_json(&session), before);
    assert_eq!(session.doc().unwrap().undo.len(), undo_len);

    // A model that returns something no equation can hold, nothing at all, or far too much is
    // refused before the ink is touched.
    for (tag, latex) in
        [("invalid", "\\frac{1}{".to_string()), ("empty", "   ".to_string()), ("huge", "x".repeat(gridcraft_engine::math::MAX_SOURCE_BYTES + 1))]
    {
        let mut session = workbook();
        let id = draw_ink(&mut session);
        install_fake(&mut session, &latex);
        let before = workbook_json(&session);
        let undo_len = session.doc().unwrap().undo.len();
        let err = session.execute("draw.inkToMath", json!({"id": id})).unwrap_err().to_string();
        assert!(err.contains("sent to the local recognizer"), "{tag}: {err}");
        assert_eq!(workbook_json(&session), before, "{tag} changed the workbook");
        assert_eq!(session.doc().unwrap().undo.len(), undo_len, "{tag} left an undo step");
    }

    // A stroke with no extent is not sent to a model at all.
    let mut session = workbook();
    install_fake(&mut session, "x");
    let before = workbook_json(&session);
    assert!(session.execute("draw.inkToMath", json!({"points": [[5.0, 5.0], [5.0, 5.0]]})).is_err());
    assert_eq!(workbook_json(&session), before);
}

#[test]
fn an_id_beyond_u32_is_refused_instead_of_clamped() {
    let mut session = workbook();
    install_fake(&mut session, "x");
    let err = session.execute("draw.inkToMath", json!({"id": 4_294_967_296u64})).unwrap_err().to_string();
    assert!(err.contains("`id` must be an ink shape id"), "{err}");
}

#[test]
fn a_model_that_is_not_ready_is_reported_with_its_folder() {
    let folder = std::env::temp_dir().join(format!("gridcraft-ink-math-broken-{}", std::process::id()));
    let mut session = workbook();
    let id = draw_ink(&mut session);
    session.set_math_recognizer(Some(Arc::new(FakeRecognizer {
        latex: "x".into(),
        status: MathModelStatus::not_ready("Fake math model", Some(folder.clone()), "one of two model files is missing"),
    })));
    let before = workbook_json(&session);
    let error = session.execute("draw.inkToMath", json!({"id": id})).unwrap_err();
    let text = error.to_string();
    assert!(text.contains(&folder.display().to_string()), "{text} names the model folder");
    assert!(text.contains("one of two model files is missing"), "{text} says what is wrong");
    assert_eq!(workbook_json(&session), before);
}

#[test]
fn an_equation_made_from_ink_survives_an_xlsx_save_and_open() {
    let mut session = workbook();
    let id = draw_ink(&mut session);
    install_fake(&mut session, "\\sum_{i=1}^{n} i = \\frac{n(n+1)}{2}");
    session.execute("draw.inkToMath", json!({"id": id})).unwrap();
    assert_eq!(shapes(&session)[0].kind, ShapeKind::Equation);

    let saved = session.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
    let mut reopened = Session::new();
    reopened.execute("file.open", json!({"name": "ink-math.xlsx", "base64": saved["base64"]})).unwrap();
    let sheet = reopened.doc().unwrap().wb.active().unwrap();
    assert_eq!(sheet.shapes.len(), 1);
    assert_eq!(sheet.shapes[0].kind, ShapeKind::Equation);
    assert_eq!(sheet.shapes[0].text, "\\sum_{i=1}^{n} i = \\frac{n(n+1)}{2}");
    assert_eq!(sheet.object_ref(sheet.shapes[0].id).map(|o| o.kind), Some(ObjKind::Equation));
}
