//! Headless XLSX callers can use saved values while leaving original formulas in the file.

use std::sync::Arc;

use gridcraft_calc::{Calc, SavedFormulaReason};
use gridcraft_core::{CellRef, Value};
use gridcraft_model::{Cell, Formula, Preserved, PreservedPart, PreservedRel, PreservedXml, Workbook};
use gridcraft_xlsx::{read_xlsx, write_xlsx};

#[test]
fn unavailable_saved_formulas_survive_headless_edit_and_xlsx_reopen() {
    let input = CellRef::new(0, 0);
    let linked = CellRef::new(0, 1);
    let addin = CellRef::new(1, 1);
    let output = CellRef::new(0, 2);
    let condition = CellRef::new(1, 0);
    let branch = CellRef::new(1, 2);
    let branch_output = CellRef::new(1, 3);
    let mut source = Workbook::new();
    let sheet = source.sheet_mut(0).unwrap();
    sheet.set_value(input, Value::Number(2.0));
    sheet.cells.set(linked, Cell { value: Value::Number(40.0), ..Cell::formula(Formula::new("=INDEX([1]Output!$K$4:$K$99,A1)")) });
    sheet.cells.set(addin, Cell { value: Value::text("old saved text"), ..Cell::formula(Formula::new("=_xll.Absent(A1)")) });
    sheet.cells.set(output, Cell::formula(Formula::new("=B1+A1")));
    sheet.set_value(condition, Value::Bool(false));
    sheet.cells.set(branch, Cell { value: Value::Number(50.0), ..Cell::formula(Formula::new("=IF(A2,'[1]Output'!$K$4,A1)")) });
    sheet.cells.set(branch_output, Cell::formula(Formula::new("=C2+100")));

    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const PART: &str = "xl/externalLinks/externalLink1.xml";
    source.preserved = Some(Arc::new(Preserved {
        rels: vec![PreservedRel { id: "rId8".into(), rel_type: format!("{REL}/externalLink"), target: PART.into(), external: false }],
        parts: vec![PreservedPart {
            name: PART.into(),
            content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.externalLink+xml".into(),
            data: Arc::from(
                format!(
                    r#"<externalLink xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="{REL}"><externalBook r:id="rId1"><sheetNames><sheetName val="Output"/></sheetNames></externalBook></externalLink>"#
                ).into_bytes(),
            ),
            rels: vec![PreservedRel {
                id: "rId1".into(),
                rel_type: format!("{REL}/externalLinkPath"),
                target: "file:///nonexistent/FormulaSource.xlsx".into(),
                external: true,
            }],
            ..PreservedPart::default()
        }],
        elements: vec![PreservedXml {
            slot: "externalReferences".into(),
            xml: format!(r#"<externalReferences xmlns:r="{REL}"><externalReference r:id="rId8"/></externalReferences>"#),
        }],
        ..Preserved::default()
    }));
    let (mut wb, _) = read_xlsx(&write_xlsx(&source).unwrap()).unwrap();
    let sheet = wb.sheet(0).unwrap();
    let linked_formula = sheet.cell(linked).unwrap().formula.as_ref().unwrap().text.clone();
    let addin_formula = sheet.cell(addin).unwrap().formula.as_ref().unwrap().text.clone();
    assert!(linked_formula.contains("[1]Output"));
    assert!(addin_formula.to_ascii_lowercase().contains("_xll.absent"));

    let mut calc = Calc::new();
    assert_eq!(
        calc.recalc_all_with_saved_unavailable(&mut wb),
        [((0, linked), SavedFormulaReason::ExternalWorkbook), ((0, addin), SavedFormulaReason::UnknownFunction)]
    );
    assert_eq!(wb.sheet(0).unwrap().value(output), Value::Number(42.0));
    assert_eq!(wb.sheet(0).unwrap().value(branch_output), Value::Number(102.0));
    wb.sheet_mut(0).unwrap().set_value(input, Value::Number(4.0));
    calc.cells_changed(&mut wb, &[(0, input)]);
    assert_eq!(wb.sheet(0).unwrap().value(output), Value::Number(44.0));
    assert_eq!(wb.sheet(0).unwrap().value(branch_output), Value::Number(104.0));
    wb.sheet_mut(0).unwrap().set_value(condition, Value::Bool(true));
    calc.cells_changed(&mut wb, &[(0, condition)]);
    assert_eq!(wb.sheet(0).unwrap().value(branch_output), Value::Number(150.0));

    let (reopened, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    let sheet = reopened.sheet(0).unwrap();
    assert_eq!(sheet.value(output), Value::Number(44.0));
    assert_eq!(sheet.value(branch), Value::Number(50.0));
    assert_eq!(sheet.value(branch_output), Value::Number(150.0));
    assert!(sheet.cell(branch).unwrap().formula.as_ref().unwrap().text.contains("[1]Output"));
    assert_eq!(sheet.value(linked), Value::Number(40.0));
    assert_eq!(sheet.value(addin), Value::text("old saved text"));
    assert_eq!(sheet.cell(linked).unwrap().formula.as_ref().unwrap().text, linked_formula);
    assert_eq!(sheet.cell(addin).unwrap().formula.as_ref().unwrap().text, addin_formula);
    assert!(reopened.preserved.as_ref().unwrap().rels.iter().any(|relation| relation.rel_type.ends_with("/externalLink")));
}
