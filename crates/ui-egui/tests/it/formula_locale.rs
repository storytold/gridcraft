//! Language selection must affect UI entry, never the canonical engine/file boundary.
use gridcraft_engine::{
    Session,
    core::{CellError, CellRef, Value},
};
use gridcraft_ui_egui::{SheetApp, UiState, i18n::Language};
use serde_json::json;

fn app() -> SheetApp {
    let mut session = Session::new();
    session.new_workbook();
    let mut app = crate::common::app(session);
    app.ui.language = Language::En;
    app
}
fn formula(app: &SheetApp) -> String {
    app.session.active().unwrap().wb.active().unwrap().cell(CellRef::new(0, 0)).unwrap().formula.as_ref().unwrap().text.to_string()
}

/// Unchanged numeric-looking text keeps its type on Ctrl+Enter without a quote in the editor.
#[test]
fn localized_text_fills_without_adding_an_apostrophe() {
    for code in ["en", "es", "ru"] {
        for text in ["1,5", "12,5%", " -1,5e2 "] {
            let mut app = app();
            app.run("app.language.set", json!({"language":code})).unwrap();
            app.run("range.setValues", json!({"range":"A1", "values":[[text]], "parse":false})).unwrap();
            app.run("home.numberFormat", json!({"range":"B1", "format":"@"})).unwrap();
            app.run("selection.set", json!({"range":"A1:B1"})).unwrap();
            // The engine already quotes some spellings (for example signed scientific text).
            // Localization must not add another prefix to the existing editor representation.
            let doc = app.session.active().unwrap();
            let expected = gridcraft_engine::display::edit_text(&doc.wb, doc.wb.active().unwrap(), CellRef::new(0, 0));
            if matches!(text, "1,5" | "12,5%") {
                assert_eq!(expected, text);
            }
            app.begin_edit(None, false);
            assert_eq!(app.editor.as_ref().unwrap().text, expected);
            assert!(app.commit_edit(0, 0, false, true));
            let sheet = app.session.active().unwrap().wb.active().unwrap();
            for col in 0..2 {
                assert_eq!(sheet.value(CellRef::new(0, col)), Value::text(text), "{code}: {text}");
            }
        }
    }
}

/// Ctrl+Shift+Enter preserves stored text without adding a prefix, and still enters array formulas.
#[test]
fn localized_array_commit_preserves_unchanged_text() {
    let mut app = app();
    app.run("app.language.set", json!({"language":"ru"})).unwrap();
    app.run("range.setValues", json!({"range":"A1", "values":[["1,5"]], "parse":false})).unwrap();
    app.begin_edit(None, false);
    assert_eq!(app.editor.as_ref().unwrap().text, "1,5");
    assert!(app.commit_edit(0, 0, true, false));
    let at = CellRef::new(0, 0);
    let sh = app.session.active().unwrap().wb.active().unwrap();
    assert_eq!(sh.value(at), Value::text("1,5"));
    assert!(sh.cell(at).unwrap().formula.is_none());

    app.begin_edit(Some("=СУММ(1,5;2,5)".into()), false);
    assert!(app.commit_edit(0, 0, true, false));
    let sh = app.session.active().unwrap().wb.active().unwrap();
    assert_eq!(sh.value(at), Value::Number(4.0));
    assert!(sh.cell(at).unwrap().formula.as_ref().unwrap().array.is_some());
}

/// Filling uses the text from the open draft even when a command changes the source cell.
#[test]
fn fill_uses_the_text_captured_when_the_draft_opened() {
    let mut app = app();
    app.run("range.setValues", json!({"range":"A1", "values":[["1,5"]], "parse":false})).unwrap();
    app.run("selection.set", json!({"range":"A1:B1"})).unwrap();
    app.begin_edit(None, false);
    app.run("cell.set", json!({"cell":"A1", "input":"new text"})).unwrap();
    assert!(app.commit_edit(0, 0, false, true));
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    assert_eq!(sheet.value(CellRef::new(0, 1)), Value::text("1,5"));
}

/// A decimal rule checks the type that the literal fill actually writes.
#[test]
fn numeric_validation_rejects_an_unchanged_text_fill() {
    let mut app = app();
    app.run("range.setValues", json!({"range":"A1", "values":[["123"]], "parse":false})).unwrap();
    app.run("data.validation", json!({"range":"B1", "type":"decimal", "operator":"greater", "formula1":"0"})).unwrap();
    app.run("selection.set", json!({"range":"A1:B1"})).unwrap();
    app.begin_edit(None, false);
    assert!(!app.commit_edit(0, 0, false, true));
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    assert_eq!(sheet.value(CellRef::new(0, 1)), Value::Empty);
}

/// Freshly typed localized numbers still become numbers when filling a selection.
#[test]
fn fresh_localized_numbers_still_fill_as_numbers() {
    for code in ["es", "ru"] {
        for (input, expected) in [("1,5", 1.5), ("12,5%", 0.125), ("-1,5e2", -150.0)] {
            let mut app = app();
            app.run("app.language.set", json!({"language":code})).unwrap();
            app.run("selection.set", json!({"range":"A1:B1"})).unwrap();
            app.begin_edit(Some(input.into()), false);
            assert!(app.commit_edit(0, 0, false, true));
            let sheet = app.session.active().unwrap().wb.active().unwrap();
            for col in 0..2 {
                assert_eq!(sheet.value(CellRef::new(0, col)), Value::number(expected), "{code}: {input}");
            }
        }
    }
}

/// Editing existing text into a different number uses numeric parsing, not the unchanged-text path.
#[test]
fn changed_localized_text_fills_as_a_number() {
    for code in ["es", "ru"] {
        let mut app = app();
        app.run("app.language.set", json!({"language":code})).unwrap();
        app.run("range.setValues", json!({"range":"A1", "values":[["1,5"]], "parse":false})).unwrap();
        app.run("selection.set", json!({"range":"A1:B1"})).unwrap();
        app.begin_edit(None, false);
        app.editor.as_mut().unwrap().text = "2,5".into();
        assert!(app.commit_edit(0, 0, false, true));
        let sheet = app.session.active().unwrap().wb.active().unwrap();
        for col in 0..2 {
            assert_eq!(sheet.value(CellRef::new(0, col)), Value::number(2.5), "{code}");
        }
    }
}

#[test]
fn insert_function_keeps_the_open_drafts_language() {
    use egui_kittest::kittest::Queryable as _;
    let mut application = app();
    application.ui.language = Language::Ru;
    application.begin_edit(Some("=1+".into()), false);
    application.ui.language = Language::En;
    application.open_dialog("insertFunction", json!({}));
    let mut h = crate::common::harness_with(crate::common::builder(), application, 3);
    h.state_mut().dialog.as_mut().unwrap().search = "СУММ".into();
    h.run_steps(2);
    h.get_by_label("СУММ (Math & Trig)").click();
    h.run_steps(2);
    h.get_by_label("   OK   ").click();
    h.run_steps(2);
    let args = h.state_mut().dialog.as_mut().unwrap();
    args.values["args"] = json!(["2", "3"]);
    h.run_steps(2);
    h.get_by_label("   OK   ").click();
    h.run_steps(2);
    let application = h.state_mut();
    assert!(application.editor.is_none(), "the completed function call was committed");
    assert_eq!(formula(application), "1+SUM(2,3)");
    assert_eq!(application.session.active().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::Number(6.0));
}

/// The current function-library dialog searches Russian aliases, their е/ё variants and English names.
#[test]
fn russian_insert_function_search_preserves_locale_matching() {
    use egui_kittest::kittest::Queryable as _;
    let mut application = app();
    application.ui.language = Language::Ru;
    application.open_dialog("insertFunction", json!({}));
    let mut h = crate::common::harness_with(crate::common::builder(), application, 3);
    let label = format!("СЧЁТ ({})", Language::Ru.tr("Statistical"));
    for query in ["счет", "СЧЁТ", "count"] {
        h.state_mut().dialog.as_mut().unwrap().search = query.into();
        h.run_steps(2);
        assert!(h.query_by_label(&label).is_some(), "{query}");
        assert_eq!(h.state().dialog.as_ref().unwrap().values.get("category"), Some(&json!("All")));
    }
}

/// Localized error literals do not hide reference spans used by colouring, F4 and point mode.
#[test]
fn localized_errors_preserve_reference_spans_in_the_draft_language() {
    use gridcraft_engine::formula::FormulaLocale;
    use gridcraft_ui_egui::editor::{formula_refs, formula_refs_in};
    let source = "=ЕСЛИОШИБКА(#ССЫЛКА!;СУММ(A1;B2:C3;1,5;{1\\2;3\\4};'Лист'!A1))";
    let refs = formula_refs_in(source, FormulaLocale::Ru);
    assert_eq!(refs.iter().map(|r| r.2.a1()).collect::<Vec<_>>(), ["A1", "B2:C3", "A1"]);
    assert_eq!(refs.iter().map(|r| &source[r.0..r.1]).collect::<Vec<_>>(), ["A1", "B2:C3", "'Лист'!A1"]);
    assert_eq!(refs.last().unwrap().3.as_deref(), Some("Лист"));
    // Changing the interface does not change an existing draft's captured syntax.
    let mut app = app();
    app.run("app.language.set", json!({"language":"ru"})).unwrap();
    app.begin_edit(Some(source.to_string()), false);
    app.run("app.language.set", json!({"language":"en"})).unwrap();
    let draft = app.editor.as_ref().unwrap();
    assert_eq!(formula_refs_in(&draft.text, draft.locale), refs);
    let english = "=IFERROR(#REF!,A1+B2:C3)";
    assert_eq!(formula_refs(english), formula_refs_in(english, FormulaLocale::En));
}
fn enter(app: &mut SheetApp, text: &str) -> bool {
    app.begin_edit(Some(text.into()), false);
    app.commit_edit(0, 0, false, false)
}

#[test]
fn language_controls_entry_display_persistence_and_xlsx_roundtrip() {
    let mut app = app();
    assert!(!enter(&mut app, "=SUM(1;2)"));
    app.run("app.language.set", json!({"language":"es"})).unwrap();
    assert!(enter(&mut app, "=SI(VERDADERO;SUMA(1,5;2,25);0)"));
    assert_eq!(formula(&app), "IF(TRUE,SUM(1.5,2.25),0)");
    let saved = app.run("file.save", json!({"format":"xlsx"})).unwrap();
    app.run("file.open", json!({"name":"locale.xlsx", "base64":saved["base64"]})).unwrap();
    app.begin_edit(None, true);
    assert_eq!(app.editor.as_ref().unwrap().text, "=SI(VERDADERO;SUMA(1,5;2,25);0)");
    assert!(app.commit_edit(0, 0, false, false));
    assert_eq!(formula(&app), "IF(TRUE,SUM(1.5,2.25),0)");
    let state: UiState = serde_json::from_str(&serde_json::to_string(&app.ui).unwrap()).unwrap();
    assert_eq!(state.language, Language::Es);
    app.run("app.language.set", json!({"language":"en"})).unwrap();
    app.begin_edit(None, false);
    assert_eq!(app.editor.as_ref().unwrap().text, "=IF(TRUE,SUM(1.5,2.25),0)");
}

#[test]
fn language_does_not_change_api_syntax_or_an_edit_already_in_progress() {
    let mut app = app();
    app.run("app.language.set", json!({"language":"es"})).unwrap();
    assert!(app.run("cell.set", json!({"cell":"A1","input":"=SUM(1,2)"})).is_ok());
    assert!(app.run("cell.set", json!({"cell":"A2","input":"=SUMA(1;2)"})).is_err());
    app.begin_edit(Some("=SUMA(1,5;2)".into()), false);
    app.run("app.language.set", json!({"language":"en"})).unwrap();
    assert!(app.commit_edit(0, 0, false, false));
    assert_eq!(formula(&app), "SUM(1.5,2)");
}

#[test]
fn defined_and_local_names_survive_localized_editing() {
    let mut app = app();
    app.run("formulas.defineName", json!({"name":"FALSO", "refersTo":"=7"})).unwrap();
    app.run("app.language.set", json!({"language":"es"})).unwrap();
    assert!(enter(&mut app, "=LET(SUMA;LAMBDA(x;x+1);SUMA(2))+FALSO"));
    let original = formula(&app);
    app.begin_edit(None, false);
    assert_eq!(app.editor.as_ref().unwrap().text, "=LET(SUMA;LAMBDA(x;x+1);SUMA(2))+FALSO");
    assert!(app.commit_edit(0, 0, false, false));
    assert_eq!(formula(&app), original);
    assert_eq!(app.session.active().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::Number(10.0));
}

#[test]
fn localized_argument_hints_ignore_decimal_commas_arrays_and_nested_calls() {
    let mut app = app();
    app.run("app.language.set", json!({"language":"es"})).unwrap();
    for (text, expected) in [("=SI(1,5;SUMA(2;3);", 2), ("=SUMA({1,5\\2;3\\4};", 1), ("=SUMA(Table1[[a],[b]];", 1)] {
        app.begin_edit(Some(text.into()), false);
        assert_eq!(app.editor.as_ref().unwrap().current_function().unwrap().1, expected);
    }
}

#[test]
/// Spanish autocomplete offers `SUMA` instead of `SUM`; accepting it inserts `=SUMA(`, and English switches back.
fn localized_autocomplete_is_rendered_and_inserts_the_selected_name() {
    let mut app = app();
    app.run("app.language.set", json!({"language":"es"})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    h.state_mut().begin_edit(Some("=SU".into()), true);
    h.run_steps(4);
    h.input_mut().events.push(egui::Event::Text("M".into()));
    h.run_steps(4);
    assert!(h.state().editor.as_ref().unwrap().autocomplete.iter().any(|n| n == "SUMA"));
    assert!(!h.state().editor.as_ref().unwrap().autocomplete.iter().any(|n| n == "SUM"));
    if let Ok(path) = std::env::var("GRIDCRAFT_LOCALE_SCREENSHOT") {
        h.render().unwrap().save(path).unwrap();
    }
    let ed = h.state_mut().editor.as_mut().unwrap();
    ed.ac_index = ed.autocomplete.iter().position(|n| n == "SUMA").unwrap();
    assert!(ed.accept_autocomplete());
    assert_eq!(ed.text, "=SUMA(");
    h.run_steps(4);
    h.input_mut().events.push(egui::Event::Text("1,5;".into()));
    h.run_steps(4);
    assert_eq!(h.state().editor.as_ref().unwrap().current_function(), Some(("SUMA".into(), 1)));
    if let Ok(path) = std::env::var("GRIDCRAFT_LOCALE_SCREENSHOT") {
        h.render().unwrap().save(std::path::Path::new(&path).with_file_name("spanish-hints.png")).unwrap();
        h.state_mut().cancel_edit();
        h.state_mut().ui.ribbon_tab = "View".into();
        h.run_steps(4);
        h.render().unwrap().save(std::path::Path::new(&path).with_file_name("spanish-setting.png")).unwrap();
    }
    h.state_mut().cancel_edit();
    h.state_mut().run("app.language.set", json!({"language":"en"})).unwrap();
    h.state_mut().begin_edit(Some("=SU".into()), true);
    h.run_steps(4);
    h.input_mut().events.push(egui::Event::Text("M".into()));
    h.run_steps(4);
    assert!(h.state().editor.as_ref().unwrap().autocomplete.iter().any(|n| n == "SUM"));
    assert!(!h.state().editor.as_ref().unwrap().autocomplete.iter().any(|n| n == "SUMA"));
}

#[test]
fn locale_preserves_text_cells_and_existing_entry_conveniences() {
    let mut app = app();
    app.run("app.language.set", json!({"language":"es"})).unwrap();
    assert!(enter(&mut app, "=SUMA(1,5;2"));
    assert_eq!(formula(&app), "SUM(1.5,2)");
    assert!(enter(&mut app, "-1,5"));
    assert_eq!(app.session.active().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::Number(-1.5));
    app.run("home.numberFormat", json!({"format":"@"})).unwrap();
    assert!(enter(&mut app, "=SUM(1,2)"));
    assert_eq!(app.session.active().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::text("=SUM(1,2)"));
    app.begin_edit(None, true);
    assert_eq!(app.editor.as_ref().unwrap().text, "=SUM(1,2)");
}

#[test]
fn empty_cell_autosum_places_caret_inside_parentheses() {
    let mut app = app();
    app.run("formulas.autoSum", json!({"enter": false})).unwrap();
    let ed = app.editor.as_ref().unwrap();
    assert_eq!(ed.text, "=SUM()");
    assert_eq!(ed.caret, ed.text.chars().count() - 1);
}

#[test]
/// Insert Function and AutoSum use `=SUMA(`, while user-supplied formula text is not translated twice.
fn canonical_engine_templates_enter_the_selected_formula_language() {
    let mut app = app();
    app.run("app.language.set", json!({"language":"es"})).unwrap();
    app.run("formulas.insertFunction", json!({"name":"SUM"})).unwrap();
    assert_eq!(app.editor.as_ref().unwrap().text, "=SUMA(");
    app.cancel_edit();
    app.run("cell.set", json!({"cell":"A1","input":"2"})).unwrap();
    app.run("selection.set", json!({"range":"A2"})).unwrap();
    app.run("formulas.autoSum", json!({"enter":false})).unwrap();
    assert!(app.editor.as_ref().unwrap().text.starts_with("=SUMA("));
    app.cancel_edit();
    // Text supplied by the user is already in the selected UI syntax; do not translate it twice.
    app.begin_edit(Some("=SUMA(1,5;2)".into()), false);
    assert_eq!(app.editor.as_ref().unwrap().text, "=SUMA(1,5;2)");
    assert!(app.commit_edit(0, 0, false, false));
    if let Ok(path) = std::env::var("GRIDCRAFT_LOCALE_SCREENSHOT") {
        app.ui.ribbon_tab = "Formulas".into();
        app.run("formulas.insertFunction", json!({"name":"SUM"})).unwrap();
        let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
            |ui, app: &mut SheetApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
        h.run_steps(5);
        h.render().unwrap().save(std::path::Path::new(&path).with_file_name("spanish-ribbon-template.png")).unwrap();
    }
}

/// Localized formula syntax is reversible through the canonical XLSX writer and reader.
#[test]
fn french_german_italian_portuguese_and_turkish_formulas_round_trip_through_xlsx() {
    for (language, ui_language, localized) in [
        ("fr", Language::Fr, "=SIERREUR(SOMME(1,5;2,25);#VALEUR!)"),
        ("de", Language::De, "=WENNFEHLER(SUMME(1,5;2,25);#WERT!)"),
        ("it", Language::It, "=SE.ERRORE(SOMMA(1,5;2,25);#VALORE!)"),
        ("pt-BR", Language::PtBr, "=SEERRO(SOMA(1,5;2,25);#VALOR!)"),
        ("tr", Language::Tr, "=EĞERHATA(TOPLA(1,5;2,25);#DEĞER!)"),
    ] {
        let mut app = app();
        app.run("app.language.set", json!({"code":language})).unwrap();
        assert_eq!(app.ui.language, ui_language);
        assert!(enter(&mut app, &localized.to_lowercase()), "{language}");
        assert_eq!(formula(&app), "IFERROR(SUM(1.5,2.25),#VALUE!)");
        let saved = app.run("file.save", json!({"format":"xlsx"})).unwrap();
        app.run("file.open", json!({"name":"localized.xlsx","base64":saved["base64"]})).unwrap();
        assert_eq!(formula(&app), "IFERROR(SUM(1.5,2.25),#VALUE!)");
        app.begin_edit(None, false);
        assert_eq!(app.editor.as_ref().unwrap().text, localized);
        assert_eq!(app.session.active().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::Number(3.75));
        let restored: UiState = serde_json::from_str(&serde_json::to_string(&app.ui).unwrap()).unwrap();
        assert_eq!(restored.language, ui_language);
    }
}

/// Structured-reference keywords are local in the editor and canonical on disk.
#[test]
fn spanish_structured_references_round_trip_through_xlsx() {
    let mut app = app();
    app.run("cell.set", json!({"cell":"D1","input":"Importe"})).unwrap();
    app.run("cell.set", json!({"cell":"D2","input":"7"})).unwrap();
    app.run("insert.table", json!({"range":"D1:D2","header":true,"name":"Ventas"})).unwrap();
    app.run("app.language.set", json!({"code":"es"})).unwrap();
    let localized = "=SUMA(Ventas[[#Datos];[Importe]])";
    let canonical = "SUM(Ventas[[#Data],[Importe]])";
    assert!(enter(&mut app, localized));
    assert_eq!(formula(&app), canonical);
    let saved = app.run("file.save", json!({"format":"xlsx"})).unwrap();
    app.run("file.open", json!({"name":"table.xlsx","base64":saved["base64"]})).unwrap();
    assert_eq!(formula(&app), canonical);
    assert_eq!(app.session.active().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::Number(7.0));
    app.begin_edit(None, false);
    assert_eq!(app.editor.as_ref().unwrap().text, localized);
}

#[test]
fn czech_interface_retains_its_canonical_formula_fallback() {
    // The Czech table translates interface labels only: formulas keep canonical English names,
    // `,` separators and `.` decimals until a Czech formula locale exists.
    let mut app = app();
    app.run("app.language.set", json!({"code":"cs-CZ"})).unwrap();
    assert_eq!(app.ui.language, Language::Cs);
    assert!(enter(&mut app, "=SUM(1.5,2.25)"));
    app.begin_edit(None, true);
    assert_eq!(app.editor.as_ref().unwrap().text, "=SUM(1.5,2.25)");
    assert!(!enter(&mut app, "=SUMA(1;2)"));
    let restored: UiState = serde_json::from_str(&serde_json::to_string(&app.ui).unwrap()).unwrap();
    assert_eq!(restored.language, Language::Cs);
}

#[test]
fn ambiguous_user_defined_prefix_is_visible_while_editing() {
    // Explicit qualifiers preserve user-defined calls while the draft is edited.
    let mut app = app();
    app.run("cell.set", json!({"cell":"A1","input":"=_xludf.EOMONTH()&_xludf.CONCAT(\"_xludf.x\")"})).unwrap();
    app.begin_edit(None, true);
    assert_eq!(app.editor.as_ref().unwrap().text, "=_xludf.EOMONTH()&_xludf.CONCAT(\"_xludf.x\")");
    assert!(app.commit_edit(0, 0, false, false));
    assert_eq!(formula(&app), "_xludf.EOMONTH()&_xludf.CONCAT(\"_xludf.x\")");
    assert_eq!(app.session.active().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::Error(CellError::Name));
    app.run("app.language.set", json!({"language":"es"})).unwrap();
    app.begin_edit(None, true);
    assert_eq!(app.editor.as_ref().unwrap().text, "=_xludf.EOMONTH()&_xludf.CONCAT(\"_xludf.x\")");
    assert!(app.commit_edit(0, 0, false, false));
    assert_eq!(formula(&app), "_xludf.EOMONTH()&_xludf.CONCAT(\"_xludf.x\")");
}

#[test]
fn deleting_either_same_named_call_preserves_the_other() {
    for (remaining, expected) in [("=_xludf.SUM(2)", "_xludf.SUM(2)"), ("=SUM(1)", "SUM(1)")] {
        let mut app = app();
        app.run("cell.set", json!({"cell":"A1","input":"=SUM(1)+_xludf.SUM(2)"})).unwrap();
        app.begin_edit(None, true);
        let draft = app.editor.as_mut().unwrap();
        assert_eq!(draft.text, "=SUM(1)+_xludf.SUM(2)");
        draft.text = remaining.into();
        assert!(app.commit_edit(0, 0, false, false));
        assert_eq!(formula(&app), expected);
    }
}

#[test]
fn editing_an_explicit_udf_does_not_rebind_it_to_a_builtin() {
    let mut app = app();
    app.run("cell.set", json!({"cell":"A1","input":"=_xludf.SUM(1,2)"})).unwrap();
    app.begin_edit(None, true);
    assert_eq!(app.editor.as_ref().unwrap().text, "=_xludf.SUM(1,2)");
    app.editor.as_mut().unwrap().text = "=_xludf.SUM(2,2)".into();
    assert!(app.commit_edit(0, 0, false, false));
    assert_eq!(formula(&app), "_xludf.SUM(2,2)");

    app.run("app.language.set", json!({"language":"ru"})).unwrap();
    app.run("cell.set", json!({"cell":"A1","input":"=_xludf.SUM(1,2)"})).unwrap();
    app.begin_edit(None, true);
    assert_eq!(app.editor.as_ref().unwrap().text, "=_xludf.SUM(1;2)");
    app.editor.as_mut().unwrap().text = "=_xludf.SUM(2;2)".into();
    assert!(app.commit_edit(0, 0, false, false));
    assert_eq!(formula(&app), "_xludf.SUM(2,2)");
}

#[test]
fn turkish_complex_aliases_follow_excel_arithmetic() {
    let mut app = app();
    app.ui.language = Language::Tr;
    for (input, value) in [("=SANTOPLA(5;2)", "3"), ("=SANÇIKAR(5;2)", "7")] {
        assert!(enter(&mut app, input));
        assert_eq!(app.session.active().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::text(value));
    }
}

#[test]
fn turkish_interface_localizes_formula_entry_and_display() {
    let mut app = app();
    app.run("app.language.set", json!({"code":"tr-TR"})).unwrap();
    assert_eq!(app.ui.language, Language::Tr);
    assert!(enter(&mut app, "=topla(1,5;2,25)"));
    assert_eq!(formula(&app), "SUM(1.5,2.25)");
    app.begin_edit(None, true);
    assert_eq!(app.editor.as_ref().unwrap().text, "=TOPLA(1,5;2,25)");
    let restored: UiState = serde_json::from_str(&serde_json::to_string(&app.ui).unwrap()).unwrap();
    assert_eq!(restored.language, Language::Tr);
}
/// Checks Russian editor entry and display survive XLSX round trips while engine/API syntax stays canonical.
#[test]
fn russian_entry_roundtrips_through_xlsx_and_keeps_api_canonical() {
    let mut app = app();
    app.run("app.language.set", json!({"language":"ru"})).unwrap();
    assert!(enter(&mut app, "=если(истина;сумм(1,5;2,25);0)"));
    assert_eq!(formula(&app), "IF(TRUE,SUM(1.5,2.25),0)");
    let saved = app.run("file.save", json!({"format":"xlsx"})).unwrap();
    app.run("file.open", json!({"name":"russian.xlsx","base64":saved["base64"]})).unwrap();
    app.begin_edit(None, false);
    assert_eq!(app.editor.as_ref().unwrap().text, "=ЕСЛИ(ИСТИНА;СУММ(1,5;2,25);0)");
    assert!(app.commit_edit(0, 0, false, false));
    assert!(app.run("cell.set", json!({"cell":"A2","input":"=SUM(1,2)"})).is_ok());
    assert!(app.run("cell.set", json!({"cell":"A3","input":"=СУММ(1;2)"})).is_err());
    assert!(enter(&mut app, "=ЕСЛИОШИБКА(#ССЫЛКА!;42)"));
    assert_eq!(formula(&app), "IFERROR(#REF!,42)");
    assert_eq!(app.session.active().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::Number(42.0));
}

/// Checks localized Boolean/error values and similar literal text retain their types through editing.
#[test]
fn russian_constants_and_literal_text_do_not_change_type_when_edited() {
    let mut app = app();
    app.run("app.language.set", json!({"language":"ru"})).unwrap();
    for (typed, expected) in [("#ССЫЛКА!", Value::Error(CellError::Ref)), ("истина", Value::Bool(true)), ("ложь", Value::Bool(false))]
    {
        assert!(enter(&mut app, typed));
        assert_eq!(app.session.active().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), expected);
        app.begin_edit(None, false);
        assert!(app.commit_edit(0, 0, false, false));
        assert_eq!(app.session.active().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), expected);
    }
    for text in ["#ССЫЛКА!", "ИСТИНА", "ЛОЖЬ", "+сумм(1)"] {
        app.run("cell.set", json!({"cell":"A1","input":format!("'{text}")})).unwrap();
        app.begin_edit(None, false);
        assert!(app.editor.as_ref().unwrap().text.starts_with('\''));
        assert!(app.commit_edit(0, 0, false, false));
        assert_eq!(app.session.active().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::text(text));
    }
}

/// Checks Russian autocomplete and argument insertion place the caret at valid Unicode positions.
#[test]
fn russian_autocomplete_and_argument_insertion_use_unicode_caret_positions() {
    use gridcraft_engine::formula::FormulaLocale;
    use gridcraft_ui_egui::editor::EditState;
    let mut editor = EditState::new(0, 0, CellRef::new(0, 0), "=сче".into(), true, false);
    editor.locale = FormulaLocale::Ru;
    editor.update_autocomplete(&[("СЧЁТ".into(), vec!["СЧЁТ".into()]), ("СЧЁТЕСЛИ".into(), vec!["СЧЁТЕСЛИ".into()])]);
    assert_eq!(editor.autocomplete, vec!["СЧЁТ", "СЧЁТЕСЛИ"]);
    assert!(editor.accept_autocomplete());
    assert_eq!(editor.text, "=СЧЁТ(");
    assert_eq!(editor.caret, editor.text.chars().count());
    assert_eq!(editor.current_function(), Some(("СЧЁТ".into(), 0)));
    assert!(editor.insert_argument_names(Language::Ru));
    let value = Language::Ru.function_argument("value").unwrap();
    assert_eq!(editor.text, format!("=СЧЁТ({value}1;{value}2;...)"));
}

/// Checks explicit Text formatting protects localized-looking input in both supported translated syntaxes.
#[test]
fn localized_value_editing_respects_explicit_text_format_in_both_languages() {
    for code in ["es", "ru"] {
        let mut app = app();
        app.run("app.language.set", json!({"language":code})).unwrap();
        app.run("home.numberFormat", json!({"format":"@"})).unwrap();
        let locale = app.ui.language.formula_locale();
        for text in [locale.function_name("TRUE"), locale.error_name(CellError::Ref)] {
            assert!(enter(&mut app, text));
            app.begin_edit(None, false);
            assert_eq!(app.editor.as_ref().unwrap().text, text);
            app.editor.as_mut().unwrap().text.push('!');
            assert!(app.commit_edit(0, 0, false, false));
            assert_eq!(app.session.active().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::text(format!("{text}!")));
        }
    }
}

/// Polish input stays canonical in XLSX and displays in Polish after reopening.
#[test]
fn polish_formula_round_trips_through_xlsx() {
    let mut app = app();
    app.run("app.language.set", json!({"language":"pl"})).unwrap();
    assert!(enter(&mut app, "=jeżeli.błąd(suma(1,5;2,25);#DZIEL/0!)"));
    assert_eq!(formula(&app), "IFERROR(SUM(1.5,2.25),#DIV/0!)");
    let saved = app.run("file.save", json!({"format":"xlsx"})).unwrap();
    app.run("file.open", json!({"name":"polish.xlsx","base64":saved["base64"]})).unwrap();
    assert_eq!(formula(&app), "IFERROR(SUM(1.5,2.25),#DIV/0!)");
    app.begin_edit(None, false);
    assert_eq!(app.editor.as_ref().unwrap().text, "=JEŻELI.BŁĄD(SUMA(1,5;2,25);#DZIEL/0!)");
    assert_eq!(app.session.active().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::Number(3.75));
}

#[test]
fn unchanged_array_literal_checks_the_top_left_destination() {
    let mut app = app();
    app.run("range.setValues", json!({"range":"B1","values":[["text"]],"parse":false})).unwrap();
    app.run("data.validation", json!({"range":"A1","type":"custom","formula1":"=FALSE"})).unwrap();
    app.run("selection.set", json!({"range":"A1:B1","active":"B1"})).unwrap();
    app.begin_edit(None, false);
    assert!(!app.commit_edit(0, 0, true, false));
    assert!(app.editor.is_some());
    assert_eq!(app.session.active().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::Empty);
}

#[test]
fn unchanged_literal_array_checks_every_filled_destination() {
    let mut app = app();
    app.run("range.setValues", json!({"range":"A1","values":[["x"]],"parse":false})).unwrap();
    app.run("data.validation", json!({"range":"A1","type":"custom","formula1":"=ISBLANK($B$1)"})).unwrap();
    app.run("selection.set", json!({"range":"A1:B1","active":"A1"})).unwrap();
    app.begin_edit(None, false);
    assert!(!app.commit_edit(0, 0, true, false));
    assert_eq!(app.session.active().unwrap().wb.active().unwrap().value(CellRef::new(1, 0)), Value::Empty);
}

#[test]
fn prepending_a_builtin_keeps_the_existing_udf() {
    let mut app = app();
    app.run("cell.set", json!({"cell":"A1","input":"=_xludf.SUM(2)"})).unwrap();
    app.begin_edit(None, true);
    let draft = app.editor.as_mut().unwrap();
    draft.text = format!("=SUM(1)+{}", draft.text.trim_start_matches('='));
    assert!(app.commit_edit(0, 0, false, false));
    assert_eq!(formula(&app), "SUM(1)+_xludf.SUM(2)");
}

/// Literal array validation sees both the new anchor value and cleared neighbours.
#[test]
fn unchanged_literal_array_validation_uses_completed_cells() {
    for (rule, accepted) in [("=B1=\"keep\"", true), ("=AND(A1=\"keep\",ISBLANK(B1),C1=\"cleared\")", false)] {
        let mut app = app();
        app.run("range.setValues", json!({"range":"A1","values":[["old","keep"]],"parse":false})).unwrap();
        app.run("cell.set", json!({"cell":"C1","input":"=IF(ISBLANK(B1),\"cleared\",B1)"})).unwrap();
        app.run("data.validation", json!({"range":"A1","type":"custom","formula1":rule})).unwrap();
        app.run("selection.set", json!({"range":"A1:B1","active":"B1"})).unwrap();
        app.begin_edit(None, false);
        assert_eq!(app.commit_edit(0, 0, true, false), accepted, "{rule}");
        let sh = app.session.active().unwrap().wb.active().unwrap();
        assert_eq!(sh.value(CellRef::new(0, 0)), Value::from(if accepted { "keep" } else { "old" }));
        assert_eq!(sh.value(CellRef::new(0, 1)), Value::from("keep"));
        assert_eq!(sh.value(CellRef::new(0, 2)), Value::from("keep"));
        assert_eq!(app.editor.is_none(), accepted);
    }
}

#[test]
fn whitespace_around_localized_constants_matches_engine_entry() {
    let mut app = app();
    app.ui.language = Language::Ru;
    for (input, value) in [(" ИСТИНА ", Value::Bool(true)), (" #ССЫЛКА! ", Value::Error(CellError::Ref))] {
        assert!(enter(&mut app, input));
        assert_eq!(app.session.active().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), value);
    }
}

#[test]
fn localized_function_callbacks_work_in_every_formula_language() {
    for language in [Language::De, Language::Es, Language::Fr, Language::It, Language::Pl, Language::PtBr, Language::Ru, Language::Tr] {
        let mut app = app();
        app.ui.language = language;
        app.run("range.setValues", json!({"range":"A1","values":[[1],[4]]})).unwrap();
        app.run("selection.set", json!({"cell":"B1"})).unwrap();
        let locale = language.formula_locale();
        let text = format!("=MAP(A1:A2{}{})", locale.list_separator(), locale.function_name("SQRT"));
        assert!(enter(&mut app, &text), "{language:?}");
        let sheet = app.session.active().unwrap().wb.active().unwrap();
        assert_eq!(sheet.value(CellRef::new(0, 1)), Value::Number(1.0), "{language:?}");
        assert_eq!(sheet.value(CellRef::new(1, 1)), Value::Number(2.0), "{language:?}");
    }
}
