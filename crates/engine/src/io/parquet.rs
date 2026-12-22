
use super::{open_bytes, save_bytes};
use gridcraft_core::{CellRef, Value};
use gridcraft_model::Sheet;
use gridcraft_model::Workbook;
use std::sync::Arc;

#[test]
fn export_uses_the_active_sheet_and_preserves_literal_text() {
    let mut wb = Workbook::new();
    let mut selected = Sheet::new("Selected");
    selected.set_value(CellRef::new(0, 0), Value::Text("Comment".into()));
    let value = Value::Text("=1+2".into());
    selected.set_value(CellRef::new(1, 0), value.clone());
    wb.sheets.push(Arc::new(selected));
    wb.set_active_sheet(1);
    let (reopened, _) = open_bytes("table.parquet", &save_bytes(&wb, "table.parquet").unwrap()).unwrap();
    assert_eq!(reopened.active().unwrap().value(CellRef::new(1, 0)), value);
}
