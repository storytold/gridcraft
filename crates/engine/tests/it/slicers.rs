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
