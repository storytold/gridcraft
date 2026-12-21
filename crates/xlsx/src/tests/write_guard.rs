//! Saving refuses a workbook whose Data Model the reader could not keep: writing it back would
//! lose the model and every PivotTable built on it.

use gridcraft_model::Workbook;
use gridcraft_model::preserved::DroppedPart;

#[test]
fn saving_refuses_a_workbook_whose_data_model_was_dropped() {
    let mut wb = Workbook::default();
    wb.dropped_model = Some(DroppedPart { name: "xl/model/item.data".into(), size: None, reason: "over the keep budget".into() });
    let err = crate::write_xlsx(&wb).unwrap_err();
    assert!(matches!(err, crate::IoError::DroppedPart { .. }), "{err}");
    assert!(err.to_string().contains("xl/model/item.data"), "{err}");
}
