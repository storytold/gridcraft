//! A function passed by name (`BYROW(A1:B2,SUM)`) is marked in every formula of the package, and
//! a defined name or table spelled like one never is.

use std::sync::Arc;

use gridcraft_core::{CellRef, RangeRef};
use gridcraft_model::{
    Cell, CfRule, CfValueKind, Color, CondFormat, DefinedName, Formula, Sheet, Style, Table, TableColumn, TotalsFn, Validation, ValidationKind,
    Workbook,
};

use crate::package::Package;
use crate::{FunctionInfo, XlsxKind, read_xlsx, write_xlsx, write_xlsx_with};

const PLAIN: &str = "SUM(BYROW($A$1:$B$2,SUM))";
const MARKED: &str = "SUM(_xlfn.BYROW($A$1:$B$2,_xleta.SUM))";
/// The formulas [`sheet`] puts in the sheet's own part and in its table's part.
const IN_SHEET: usize = 10;
const IN_TABLE: usize = 2;

fn library() -> FunctionInfo {
    FunctionInfo { is_function_name: crate::fmla::test_known_function, ..Default::default() }
}

fn range(s: &str) -> RangeRef {
    RangeRef::parse(s).unwrap()
}

fn define(wb: &mut Workbook, name: &str, scope: Option<usize>, formula: &str) {
    wb.names_mut().push(DefinedName { name: name.into(), scope, formula: formula.into(), comment: String::new(), hidden: false });
}

/// A table with a calculated column and a custom total.
fn table(name: &str) -> Table {
    let column = |name: &str, formula: Option<&str>| TableColumn {
        name: name.into(),
        totals: if formula.is_some() { TotalsFn::Custom } else { TotalsFn::None },
        totals_label: formula.map(str::to_string),
        formula: formula.map(str::to_string),
        unique_name: None,
        query_field_id: None,
        xml: None,
    };
    Table {
        id: 1,
        name: name.into(),
        range: range("F1:G4"),
        header_row: true,
        totals_row: true,
        columns: vec![column("In", None), column("Out", Some(PLAIN))],
        style: String::new(),
        banded_rows: false,
        banded_cols: false,
        first_col: false,
        last_col: false,
        filter_button: false,
        filter: Vec::new(),
        table_type: None,
        connection_id: None,
        query_table: None,
    }
}

/// A sheet with [`PLAIN`] in every place that holds a formula.
fn sheet(name: &str) -> Sheet {
    let mut sheet = Sheet::new(name);
    let formula = || CfValueKind::Formula(PLAIN.into());
    sheet.cells.set(CellRef::parse("D1").unwrap(), Cell::formula(Formula::new(PLAIN)));
    let array = Formula { array: Some(range("D2:D3")), ..Formula::new(PLAIN) };
    sheet.cells.set(CellRef::parse("D2").unwrap(), Cell::formula(array));
    for (priority, rule) in [
        CfRule::Expression { formula: PLAIN.into(), style: Box::new(Style::default()) },
        CfRule::Expression { formula: format!("Other!$A$1>{PLAIN}"), style: Box::new(Style::default()) },
        // A solid bar writes its limits twice.
        CfRule::DataBar { min: formula(), max: formula(), color: Color::Rgb(0x010203), gradient: false, show_value: true },
    ]
    .into_iter()
    .enumerate()
    {
        sheet.cond_formats.push(CondFormat { ranges: vec![range("A1:B2")], rule, priority: priority as u32 + 1, stop_if_true: false });
    }
    sheet.validations.push(Validation {
        ranges: vec![range("A1:B2")],
        kind: ValidationKind::Whole,
        f1: format!("={PLAIN}"),
        f2: Some(PLAIN.into()),
        ..Validation::default()
    });
    sheet.tables.push(table(&format!("{name}Table")));
    sheet
}

fn book() -> Workbook {
    let mut wb = Workbook::new();
    *wb.sheet_mut(0).unwrap() = sheet("First");
    wb.sheets.push(Arc::new(sheet("Second")));
    wb.sheets.push(Arc::new(Sheet::new("Other")));
    define(&mut wb, "RowTotals", None, PLAIN);
    define(&mut wb, "OwnTotals", Some(1), PLAIN);
    wb
}

fn part(bytes: &[u8], name: &str) -> String {
    String::from_utf8(Package::open(bytes).unwrap().read(name).unwrap().unwrap()).unwrap()
}

/// How many formulas of a part mark the function, and how many leave a bare word.
fn spelled(bytes: &[u8], name: &str) -> (usize, usize) {
    let text = part(bytes, name);
    (text.matches(MARKED).count(), text.matches("$A$1:$B$2,SUM)").count())
}

/// The formulas of a sheet outside its cells: conditional formats, validations and table
/// columns, sorted, as reading a file may reorder the rules.
fn formulas_beside_cells(s: &Sheet) -> Vec<String> {
    let of_value = |v: &CfValueKind| if let CfValueKind::Formula(f) = v { f.clone() } else { format!("{v:?}") };
    let of_rule = |cf: &CondFormat| match &cf.rule {
        CfRule::Expression { formula, .. } => vec![formula.clone()],
        CfRule::DataBar { min, max, .. } => vec![of_value(min), of_value(max)],
        other => vec![format!("{other:?}")],
    };
    let of_validation = |v: &Validation| [Some(v.f1.trim_start_matches('=').to_string()), v.f2.clone()];
    let columns = s.tables.iter().flat_map(|t| &t.columns);
    let rules = s.cond_formats.iter().flat_map(of_rule);
    let validations = s.validations.iter().flat_map(of_validation).flatten();
    let columns = columns.flat_map(|c| [c.formula.clone(), c.totals_label.clone()]).flatten();
    let mut formulas: Vec<String> = rules.chain(validations).chain(columns).collect();
    formulas.sort();
    formulas
}

#[test]
fn every_formula_of_a_package_marks_a_function_passed_by_name() {
    let wb = book();
    let bytes = write_xlsx_with(&wb, XlsxKind::Workbook, library()).unwrap();
    for i in [1, 2] {
        assert_eq!(spelled(&bytes, &format!("xl/worksheets/sheet{i}.xml")), (IN_SHEET, 0), "sheet {i}");
        assert_eq!(spelled(&bytes, &format!("xl/tables/table{i}.xml")), (IN_TABLE, 0), "table {i}");
    }
    assert_eq!(spelled(&bytes, "xl/workbook.xml"), (2, 0));
    let (back, _) = read_xlsx(&bytes).unwrap();
    assert_eq!(back.names, wb.names);
    for (read, written) in back.sheets.iter().zip(&wb.sheets) {
        let texts = |s: &Sheet| s.cells.iter().filter_map(|(at, c)| Some((at, c.formula.as_ref()?.text.clone()))).collect::<Vec<_>>();
        assert_eq!(texts(read), texts(written));
        assert_eq!(formulas_beside_cells(read), formulas_beside_cells(written));
    }
    assert_eq!(formulas_beside_cells(back.sheet(0).unwrap()).len(), 8);
    // Without the function library nothing says which names are functions.
    assert_eq!(spelled(&write_xlsx(&wb).unwrap(), "xl/worksheets/sheet1.xml").0, 0);
}

#[test]
fn a_one_word_list_is_not_a_function() {
    let mut wb = book();
    let list = Validation { ranges: vec![range("C1:C2")], kind: ValidationKind::List, f1: "Rate".into(), ..Validation::default() };
    wb.sheet_mut(2).unwrap().validations.push(list);
    let bytes = write_xlsx_with(&wb, XlsxKind::Workbook, library()).unwrap();
    assert!(part(&bytes, "xl/worksheets/sheet3.xml").contains("<formula1>Rate</formula1>"));
}

#[test]
fn a_definition_spelled_like_a_function_is_not_marked_where_it_is_seen() {
    let save = |change: &dyn Fn(&mut Workbook)| {
        let mut wb = book();
        change(&mut wb);
        let bytes = write_xlsx_with(&wb, XlsxKind::Workbook, library()).unwrap();
        ["xl/worksheets/sheet1.xml", "xl/tables/table1.xml", "xl/worksheets/sheet2.xml", "xl/tables/table2.xml", "xl/workbook.xml"]
            .map(|name| spelled(&bytes, name))
    };
    let everywhere = [(0, IN_SHEET), (0, IN_TABLE), (0, IN_SHEET), (0, IN_TABLE), (0, 2)];
    // On the second sheet only, with the definition that sheet holds.
    let on_second = [(IN_SHEET, 0), (IN_TABLE, 0), (0, IN_SHEET), (0, IN_TABLE), (1, 1)];
    assert_eq!(save(&|wb| define(wb, "Sum", None, "LAMBDA(r,MAX(r))")), everywhere);
    assert_eq!(save(&|wb| define(wb, "sum", Some(1), "LAMBDA(r,MAX(r))")), on_second);
    assert_eq!(save(&|wb| wb.sheet_mut(1).unwrap().tables[0].name = "Sum".into()), everywhere);
}
