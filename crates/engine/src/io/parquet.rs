//! Bridge the native file picker and CLI to the flat-table codec.
use gridcraft_model::Workbook;

use crate::{EngineError, Result};

pub(super) fn read(bytes: &[u8]) -> Result<(Workbook, Vec<String>)> {
    gridcraft_parquet::read(bytes)
        .map(|(workbook, report)| (workbook, report.warnings))
        .map_err(|err| EngineError::Other(format!("Cannot import Parquet: {err}")))
}

pub(super) fn write(wb: &Workbook) -> Result<Vec<u8>> {
    let sheet = wb.active().ok_or_else(|| EngineError::Other("No active sheet to export to Parquet.".into()))?;
    gridcraft_parquet::write(sheet).map_err(|err| EngineError::Other(format!("Cannot export Parquet: {err}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gridcraft_core::{CellRef, Value};
    use gridcraft_model::Sheet;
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
        let (reopened, _) = read(&write(&wb).unwrap()).unwrap();
        assert_eq!(reopened.active().unwrap().value(CellRef::new(1, 0)), value);
    }
}
