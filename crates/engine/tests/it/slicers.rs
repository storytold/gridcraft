use gridcraft_engine::Session;
use gridcraft_engine::cmd::slicer::{items, selection};
use serde_json::{Value as Json, json};

/// A table of sales on Sheet1!A1:C5.
fn sales() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range": "A1", "values": [["Region", "Product", "Qty"], ["East", "Pen", 2], ["West", "Ink", 5], ["East", "Ink", 3], ["North", "Pad", 1]]}),
    )
    .unwrap();
    s.execute("insert.table", json!({"range": "A1:C5", "name": "Sales"})).unwrap();
    s.execute("selection.set", json!({"range": "A2"})).unwrap();
    s
}

fn ids(r: &Json) -> Vec<u64> {
    r["slicers"].as_array().unwrap().iter().filter_map(Json::as_u64).collect()
}

fn hidden(s: &Session) -> Vec<u32> {
    let sh = s.doc().unwrap().wb.active().unwrap();
    (1..=4).filter(|row| sh.is_row_hidden(*row)).collect()
}

fn reopened(s: &Session) -> (Session, Vec<String>) {
    let bytes = gridcraft_engine::io::save_bytes(&s.doc().unwrap().wb, "a.xlsx").unwrap();
    let (wb, warnings) = gridcraft_engine::io::open_bytes("a.xlsx", &bytes).unwrap();
    let mut out = Session::new();
    out.new_workbook();
    out.doc_mut().unwrap().wb = std::sync::Arc::new(wb);
    (out, warnings)
}

#[test]
fn chosen_fields_each_get_a_slicer_whatever_the_active_cell() {
    let mut s = sales();
    let made = ids(&s.execute("insert.slicer", json!({"fields": ["Qty", "Product"]})).unwrap());
    let columns: Vec<_> = s.doc().unwrap().wb.active().unwrap().slicers.iter().map(|x| x.column.clone()).collect();
    assert_eq!((made.len(), columns), (2, vec!["Qty".to_string(), "Product".to_string()]));
    // A bad list adds nothing.
    assert!(s.execute("insert.slicer", json!({"fields": ["Product", "Nope"]})).is_err());
    assert!(s.execute("insert.slicer", json!({"fields": []})).is_err());
    assert_eq!(s.doc().unwrap().wb.active().unwrap().slicers.len(), 2);
}

#[test]
fn other_filters_dim_the_values_they_leave_without_rows() {
    let mut s = sales();
    let made = ids(&s.execute("insert.slicer", json!({"fields": ["Region", "Product"]})).unwrap());
    s.execute("slicer.toggle", json!({"slicer": made[0], "value": "East"})).unwrap();
    let d = s.doc().unwrap();
    let product = &d.wb.active().unwrap().slicers[1];
    let with_data: Vec<_> = items(&d.wb, 0, product).into_iter().filter(|i| i.has_data).map(|i| i.value).collect();
    assert_eq!(with_data, ["Ink", "Pen"]);
    // Its own filter never dims a slicer's values.
    assert!(items(&d.wb, 0, &d.wb.active().unwrap().slicers[0]).iter().all(|i| i.has_data));
}

#[test]
fn slicers_and_their_filter_survive_saving_as_xlsx() {
    let mut s = sales();
    let made = ids(&s.execute("insert.slicer", json!({"fields": ["Region", "Product"]})).unwrap());
    s.execute(
        "slicer.set",
        json!({"slicer": made[0], "caption": "Area & zone", "style": "SlicerStyleDark3", "columns": 2, "showHeader": false, "descending": true}),
    )
    .unwrap();
    s.execute("slicer.toggle", json!({"slicer": made[0], "value": "East"})).unwrap();

    let (mut back, warnings) = reopened(&s);
    assert!(!warnings.iter().any(|w| w.to_lowercase().contains("slicer") || w.contains("extension")), "{warnings:?}");
    let wb = back.doc().unwrap().wb.clone();
    let sh = wb.active().unwrap();
    let (before, after) = (s.doc().unwrap().wb.active().unwrap().slicers[0].clone(), sh.slicers[0].clone());
    assert_eq!(
        (after.column, after.caption, after.style, after.columns, after.show_header, after.descending),
        (before.column, before.caption, before.style, before.columns, before.show_header, before.descending)
    );
    assert_eq!(sh.slicers.len(), 2);
    assert_eq!(selection(&wb, 0, &sh.slicers[0]), Some(vec!["East".to_string()]));
    // The loaded filter is the table's own: changing it from the slicer replaces it.
    let id = sh.slicers[0].id;
    back.execute("slicer.toggle", json!({"slicer": id, "value": "West"})).unwrap();
    assert_eq!(hidden(&back), [1, 3, 4]);
    back.execute("slicer.clear", json!({"slicer": id})).unwrap();
    assert_eq!(hidden(&back), Vec::<u32>::new());
    // Saving again gives the same slicers once more.
    let (third, _) = reopened(&back);
    assert_eq!(third.doc().unwrap().wb.active().unwrap().slicers.len(), 2);
}

#[test]
fn a_slicer_on_another_sheet_than_its_table_survives_saving() {
    let mut s = sales();
    s.execute("home.insertSheet", json!({"name": "Painel"})).unwrap();
    let painel = s.doc().unwrap().wb.sheet_index("Painel").unwrap();
    s.execute("insert.slicer", json!({"table": "Sales", "column": "Product"})).unwrap();
    // The command puts it on the table's sheet; move it to the other sheet, where Excel allows it.
    let doc = s.doc_mut().unwrap();
    let mut wb = (*doc.wb).clone();
    let home = wb.sheet_index("Sheet1").unwrap();
    let slicer = wb.sheet_mut(home).unwrap().slicers.pop().unwrap();
    wb.sheet_mut(painel).unwrap().slicers.push(slicer);
    doc.wb = std::sync::Arc::new(wb);

    let (back, _) = reopened(&s);
    let wb = &back.doc().unwrap().wb;
    let painel = wb.sheet_index("Painel").unwrap();
    assert_eq!(wb.sheet(painel).unwrap().slicers.first().map(|x| x.column.as_str()), Some("Product"));
}

#[test]
fn several_slicers_take_one_size_and_line_up() {
    let mut s = sales();
    let made = ids(&s.execute("insert.slicer", json!({"fields": ["Region", "Product", "Qty"]})).unwrap());
    s.execute("slicer.set", json!({"ids": made, "height": 120.0, "width": 100.0})).unwrap();
    assert!(s.execute("slicer.set", json!({"ids": [made[0], 999], "height": 90.0})).is_err());
    let anchors = |s: &Session| s.doc().unwrap().wb.active().unwrap().slicers.iter().map(|x| x.anchor).collect::<Vec<_>>();
    assert!(anchors(&s).iter().all(|a| a.width == 100.0 && a.height == 120.0));

    s.execute("arrange.align", json!({"kind": "slicer", "ids": made, "align": "distributeH"})).unwrap();
    s.execute("arrange.align", json!({"kind": "slicer", "ids": made, "align": "top"})).unwrap();
    let sh = s.doc().unwrap().wb.active().unwrap();
    let lefts: Vec<f64> = sh.slicers.iter().map(|x| sh.col_left(x.anchor.cell.col) + f64::from(x.anchor.dx)).collect();
    let tops: Vec<f64> = sh.slicers.iter().map(|x| sh.row_top(x.anchor.cell.row) + f64::from(x.anchor.dy)).collect();
    assert!((lefts[1] - lefts[0] - (lefts[2] - lefts[1])).abs() < 0.5, "equal gaps: {lefts:?}");
    assert!(tops.iter().all(|t| (t - tops[0]).abs() < 0.5), "{tops:?}");
}

#[test]
fn a_slicer_on_another_sheet_filters_its_tables_sheet() {
    let mut s = sales();
    let made = ids(&s.execute("insert.slicer", json!({"fields": ["Region"]})).unwrap());
    // As a file can have it: the slicer is drawn on a second sheet.
    let doc = s.doc_mut().unwrap();
    let wb = std::sync::Arc::make_mut(&mut doc.wb);
    let slicer = wb.sheet_mut(0).unwrap().slicers.remove(0);
    s.execute("home.insertSheet", json!({"name": "Panel"})).unwrap();
    let doc = s.doc_mut().unwrap();
    let wb = std::sync::Arc::make_mut(&mut doc.wb);
    let other = wb.sheet_index("Panel").unwrap();
    wb.sheet_mut(other).unwrap().slicers.push(slicer);
    s.execute("sheet.activate", json!({"sheet": "Panel"})).unwrap();

    s.execute("slicer.toggle", json!({"slicer": made[0], "value": "East"})).unwrap();
    let wb = &s.doc().unwrap().wb;
    let rows: Vec<u32> = (1..=4).filter(|row| wb.sheets[0].is_row_hidden(*row)).collect();
    assert_eq!(rows, [2, 4]);
    assert_eq!(selection(wb, other, &wb.sheets[other].slicers[0]), Some(vec!["East".to_string()]));
    assert_eq!(items(wb, other, &wb.sheets[other].slicers[0]).len(), 3);
}

#[test]
fn a_header_filter_that_starts_right_of_the_table_is_the_one_the_slicer_changes() {
    let mut s = sales();
    s.execute("insert.slicer", json!({"fields": ["Product"]})).unwrap();
    let doc = s.doc_mut().unwrap();
    let wb = std::sync::Arc::make_mut(&mut doc.wb);
    wb.sheet_mut(0).unwrap().autofilter =
        Some(gridcraft_engine::model::AutoFilter { range: gridcraft_engine::core::RangeRef::parse("B1:C5").unwrap(), criteria: vec![] });
    s.execute("data.filterBy", json!({"column": "B", "values": ["Pen"]})).unwrap();
    s.execute("slicer.toggle", json!({"value": "Ink"})).unwrap();
    assert_eq!(hidden(&s), [1, 4], "Ink replaces Pen instead of adding a second filter");
    s.execute("slicer.clear", json!({})).unwrap();
    assert!(hidden(&s).is_empty());
}

#[test]
fn a_table_without_a_header_row_counts_its_first_row() {
    let mut s = sales();
    s.execute("insert.slicer", json!({"fields": ["Region"]})).unwrap();
    let doc = s.doc_mut().unwrap();
    let table = &mut std::sync::Arc::make_mut(&mut doc.wb).sheet_mut(0).unwrap().tables[0];
    table.header_row = false;
    table.range = gridcraft_engine::core::RangeRef::parse("A2:C5").unwrap();
    // North is only in the last row, West only in the second; East is in the first.
    let wb = &s.doc().unwrap().wb;
    let buttons = items(wb, 0, &wb.sheets[0].slicers[0]);
    assert!(buttons.iter().all(|i| i.has_data), "{buttons:?}");
}

#[test]
fn one_button_width_suits_each_slicers_columns() {
    let mut s = sales();
    let made = ids(&s.execute("insert.slicer", json!({"fields": ["Region", "Product"]})).unwrap());
    s.execute("slicer.set", json!({"slicer": made[1], "columns": 2})).unwrap();
    s.execute("slicer.set", json!({"ids": made, "buttonWidth": 50.0})).unwrap();
    let slicers = &s.doc().unwrap().wb.active().unwrap().slicers;
    assert!(slicers.iter().all(|x| (x.button_width() - 50.0).abs() < 0.01));
}

#[test]
fn slicers_that_sort_differently_keep_their_order_when_saved() {
    let mut s = sales();
    s.execute("insert.slicer", json!({"fields": ["Region"]})).unwrap();
    let second = ids(&s.execute("insert.slicer", json!({"fields": ["Region"]})).unwrap());
    s.execute("slicer.set", json!({"slicer": second[0], "descending": true})).unwrap();
    let (back, _) = reopened(&s);
    let order: Vec<bool> = back.doc().unwrap().wb.active().unwrap().slicers.iter().map(|x| x.descending).collect();
    assert_eq!(order, [false, true]);
}

#[test]
fn distributing_keeps_the_first_and_last_objects_in_place() {
    let mut s = sales();
    let made = ids(&s.execute("insert.slicer", json!({"fields": ["Region", "Product", "Qty"]})).unwrap());
    // The first one reaches further right than the last.
    s.execute("slicer.set", json!({"ids": [made[0], made[1]], "width": 200.0})).unwrap();
    s.execute("slicer.set", json!({"slicer": made[2], "width": 100.0})).unwrap();
    let lefts = |s: &Session| {
        let sh = s.doc().unwrap().wb.active().unwrap();
        sh.slicers.iter().map(|x| sh.col_left(x.anchor.cell.col) + f64::from(x.anchor.dx)).collect::<Vec<_>>()
    };
    let before = lefts(&s);
    s.execute("arrange.align", json!({"kind": "slicer", "ids": made, "align": "distributeH"})).unwrap();
    let after = lefts(&s);
    assert!((before[0] - after[0]).abs() < 0.5 && (before[2] - after[2]).abs() < 0.5, "{before:?} {after:?}");
}

#[test]
fn a_percentage_button_is_on_when_the_header_filter_names_its_result() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Share"], ["=1/2"], ["=1/4"]]})).unwrap();
    let doc = s.doc_mut().unwrap();
    let wb = std::sync::Arc::make_mut(&mut doc.wb);
    wb.sheet_mut(0).unwrap().show_formulas = true;
    s.execute("insert.table", json!({"range": "A1:A3", "name": "Parts"})).unwrap();
    s.execute("insert.slicer", json!({"table": "Parts", "fields": ["Share"]})).unwrap();
    s.execute("home.numberFormat", json!({"range": "A2:A3", "format": "0%"})).unwrap();
    s.execute("data.filterBy", json!({"column": "A", "values": ["0.5"]})).unwrap();
    let wb = &s.doc().unwrap().wb;
    let on: Vec<String> = items(wb, 0, &wb.sheets[0].slicers[0]).into_iter().filter(|i| i.selected).map(|i| i.value).collect();
    assert_eq!(on, ["50%"]);
}

#[test]
fn a_table_with_only_its_header_lets_go_of_its_slicer() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Name"]]})).unwrap();
    s.execute("insert.table", json!({"range": "A1:A1", "name": "Empty", "header": true})).unwrap();
    let made = ids(&s.execute("insert.slicer", json!({"table": "Empty", "fields": ["Name"]})).unwrap());
    s.execute("slicer.clear", json!({"slicer": made[0]})).unwrap();
    s.execute("slicer.delete", json!({"slicer": made[0]})).unwrap();
    assert!(s.doc().unwrap().wb.active().unwrap().slicers.is_empty());
}

#[test]
fn distributing_without_room_moves_nothing() {
    let mut s = sales();
    let made = ids(&s.execute("insert.slicer", json!({"fields": ["Region", "Product", "Qty"]})).unwrap());
    s.execute("slicer.set", json!({"slicer": made[1], "width": 3000.0})).unwrap();
    let before = s.doc().unwrap().wb.active().unwrap().slicers.iter().map(|x| x.anchor).collect::<Vec<_>>();
    assert!(s.execute("arrange.align", json!({"kind": "slicer", "ids": made, "align": "distributeH"})).is_err());
    let after = s.doc().unwrap().wb.active().unwrap().slicers.iter().map(|x| x.anchor).collect::<Vec<_>>();
    assert_eq!(before, after);
}

#[test]
fn a_slicer_beside_the_sheet_filter_keeps_its_choice_when_saved() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Name"], ["one"], ["two"]]})).unwrap();
    s.execute("range.setValues", json!({"range": "F1", "values": [["Region"], ["East"], ["West"]]})).unwrap();
    s.execute("insert.table", json!({"range": "F1:F3", "name": "Other", "header": true})).unwrap();
    s.execute("data.filter", json!({"range": "A1:A3"})).unwrap();
    s.execute("insert.slicer", json!({"table": "Other", "fields": ["Region"]})).unwrap();
    s.execute("slicer.toggle", json!({"value": "East"})).unwrap();
    let (back, warnings) = reopened(&s);
    let wb = &back.doc().unwrap().wb;
    let sheet = wb.sheets[0].clone();
    assert!(sheet.autofilter.as_ref().is_none_or(|af| af.criteria.is_empty()), "{warnings:?}");
    assert_eq!(selection(wb, 0, &sheet.slicers[0]), Some(vec!["East".to_string()]));
    assert!(sheet.is_row_hidden(2));
}

#[test]
fn changing_the_header_filter_keeps_the_rows_a_slicer_hides() {
    let mut s = sales();
    s.execute("insert.slicer", json!({"fields": ["Region"]})).unwrap();
    s.execute("slicer.toggle", json!({"value": "East"})).unwrap();
    assert_eq!(hidden(&s), [2, 4]);
    // The table's own filter holds the choice, and a sheet filter covers the same rows.
    let doc = s.doc_mut().unwrap();
    let wb = std::sync::Arc::make_mut(&mut doc.wb);
    let range = gridcraft_engine::core::RangeRef::parse("A1:C5").unwrap();
    let sheet = wb.sheet_mut(0).unwrap();
    let chosen = sheet.autofilter.take().map(|af| af.criteria).unwrap_or_default();
    if !chosen.is_empty() {
        sheet.tables[0].filter = chosen;
    }
    assert!(!sheet.tables[0].filter.is_empty());
    sheet.autofilter = Some(gridcraft_engine::model::AutoFilter { range, criteria: vec![] });
    s.execute("data.filterBy", json!({"column": "B", "values": ["Pen", "Ink"]})).unwrap();
    assert_eq!(hidden(&s), [2, 4]);
    s.execute("data.clearFilter", json!({})).unwrap();
    assert_eq!(hidden(&s), [2, 4]);
}

#[test]
fn distributing_never_makes_objects_pass_each_other() {
    let mut s = sales();
    let made = ids(&s.execute("insert.slicer", json!({"fields": ["Region", "Product", "Qty"]})).unwrap());
    s.execute("slicer.set", json!({"slicer": made[0], "width": 400.0})).unwrap();
    s.execute("slicer.set", json!({"ids": [made[1], made[2]], "width": 168.0})).unwrap();
    assert!(s.execute("arrange.align", json!({"kind": "slicer", "ids": made, "align": "distributeH"})).is_err());
}
