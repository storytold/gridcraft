use gridcraft_core::CellRef;
use gridcraft_engine::Session;
use gridcraft_model::{Color, Sparkline, SparklineAxis, SparklineGroup, SparklineKind};
use serde_json::{Value as Json, json};

fn run(s: &mut Session, command: &str, params: Json) {
    s.execute(command, params).unwrap();
}

/// Numbers in A1:C4 of `Sheet1`.
fn workbook() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    run(&mut s, "range.setValues", json!({"range": "A1", "values": [[1, 3, 2], [4, 6, 5], [9, 7, 8], [3, 2, 1]]}));
    s
}

fn insert(s: &mut Session, range: &str, location: &str) {
    run(s, "insert.sparkline", json!({"range": range, "location": location, "type": "column", "markers": true}));
}

fn sheet<'a>(s: &'a Session, name: &str) -> &'a gridcraft_model::Sheet {
    let wb = &s.doc().unwrap().wb;
    wb.sheet(wb.sheet_index(name).unwrap()).unwrap()
}

/// `cell=data range` of every sparkline on the sheet, sorted by cell.
fn sparklines(s: &Session, name: &str) -> String {
    let mut found: Vec<&Sparkline> = sheet(s, name).sparklines.iter().collect();
    found.sort_by_key(|sp| sp.cell);
    found.iter().map(|sp| format!("{}={}", sp.cell.a1(), sp.source)).collect::<Vec<_>>().join(" ")
}

#[test]
fn a_fill_repeats_the_sparkline_of_its_source() {
    for (source, at, command, params, expected) in [
        ("A1:C1", "D1", "edit.fillDown", json!({"range": "D1:D3"}), "D1=A1:C1 D2=A2:C2 D3=A3:C3"),
        ("A3:C3", "D3", "edit.fillUp", json!({"range": "D1:D3"}), "D1=A1:C1 D2=A2:C2 D3=A3:C3"),
        ("A1:A3", "A4", "edit.fillRight", json!({"range": "A4:C4"}), "A4=A1:A3 B4=B1:B3 C4=C1:C3"),
        ("C1:C3", "C4", "edit.fillLeft", json!({"range": "A4:C4"}), "A4=A1:A3 B4=B1:B3 C4=C1:C3"),
        ("$A$1:$C$1", "D1", "edit.fillDown", json!({"range": "D1:D2"}), "D1=$A$1:$C$1 D2=$A$1:$C$1"),
        ("Sheet1!A1:C1", "D1", "edit.fillDown", json!({"range": "D1:D2"}), "D1=Sheet1!A1:C1 D2=Sheet1!A2:C2"),
        ("=Sheet1!A1:C1", "D1", "edit.fillDown", json!({"range": "D1:D2"}), "D1==Sheet1!A1:C1 D2==Sheet1!A2:C2"),
        // A whole column or row fills as far as the sheet has content.
        ("A1:C1", "D1", "edit.fillDown", json!({"range": "D:D"}), "D1=A1:C1 D2=A2:C2 D3=A3:C3 D4=A4:C4"),
        ("A1:A4", "A5", "edit.fillRight", json!({"range": "5:5"}), "A5=A1:A4 B5=B1:B4 C5=C1:C4"),
        // The data of a copy one column to the left would start outside the sheet.
        ("A1:C1", "D1", "edit.fillLeft", json!({"range": "C1:D1"}), "D1=A1:C1"),
        ("A1:C1", "D1", "edit.autoFill", json!({"source": "D1", "target": "D1:D2"}), "D1=A1:C1 D2=A2:C2"),
        ("A1:C1", "D1", "edit.autoFill", json!({"source": "D1", "target": "D1:D2", "mode": "copy"}), "D1=A1:C1 D2=A2:C2"),
        ("A1:C1", "D1", "edit.autoFill", json!({"source": "D1:D2", "target": "D1:D4"}), "D1=A1:C1 D3=A3:C3"),
        ("A4:C4", "D4", "edit.autoFill", json!({"source": "D3:D4", "target": "D1:D4"}), "D2=A2:C2 D4=A4:C4"),
        ("A1:C1", "D1", "edit.autoFill", json!({"source": "D1", "target": "D1:D2", "mode": "formats"}), "D1=A1:C1"),
        ("A1:C1", "D1", "edit.autoFill", json!({"source": "D1", "target": "D1:D2", "mode": "values"}), "D1=A1:C1"),
    ] {
        let mut s = workbook();
        insert(&mut s, source, at);
        let before = sparklines(&s, "Sheet1");
        run(&mut s, command, params.clone());
        assert_eq!(sparklines(&s, "Sheet1"), expected, "{command} {params}");
        if expected != before {
            run(&mut s, "edit.undo", json!({}));
        }
        assert_eq!(sparklines(&s, "Sheet1"), before, "undo of {command} {params}");
    }
}

#[test]
fn a_filled_sparkline_replaces_the_one_there_and_skips_filtered_rows() {
    let mut s = workbook();
    insert(&mut s, "A1:C1", "E1");
    insert(&mut s, "A3:B3", "E3");
    insert(&mut s, "A4:B4", "E4");
    run(&mut s, "data.filter", json!({"range": "A1:E4"}));
    run(&mut s, "data.filterBy", json!({"column": "A", "values": ["4", "3"]}));
    run(&mut s, "edit.fillDown", json!({"range": "E1:E4"}));
    assert_eq!(sparklines(&s, "Sheet1"), "E1=A1:C1 E2=A2:C2 E3=A3:B3 E4=A4:C4");
}

#[test]
fn a_paste_brings_the_sparklines_of_the_copied_cells() {
    for (copied, select, paste, expected) in [
        ("D1", "D2", json!({}), "D1=A1:C1 D2=A2:C2 F3=A1:B1"),
        // Every cell of a larger selection.
        ("D1", "D2:D4", json!({}), "D1=A1:C1 D2=A2:C2 D3=A3:C3 D4=A4:C4 F3=A1:B1"),
        ("A1:D1", "A2:D3", json!({}), "D1=A1:C1 D2=A2:C2 D3=A3:C3 F3=A1:B1"),
        // A block with its data, and a whole column.
        ("A1:D2", "E3", json!({}), "D1=A1:C1 H3=E3:G3"),
        ("D:D", "F1", json!({}), "D1=A1:C1 F1=C1:E1"),
        // The pasted cell replaces the sparkline that was there, also when it has none itself.
        ("D1", "F3", json!({}), "D1=A1:C1 F3=C3:E3"),
        ("A1", "F3", json!({}), "D1=A1:C1"),
        ("A1", "F3", json!({"what": "allExceptBorders"}), "D1=A1:C1"),
        ("D1", "D2", json!({"what": "allExceptBorders"}), "D1=A1:C1 D2=A2:C2 F3=A1:B1"),
        // Skip Blanks: an empty cell takes nothing away, an empty cell with a sparkline brings it.
        ("E1", "F3", json!({"skipBlanks": true}), "D1=A1:C1 F3=A1:B1"),
        ("A1", "F3", json!({"skipBlanks": true}), "D1=A1:C1"),
        ("D1", "F3", json!({"skipBlanks": true}), "D1=A1:C1 F3=C3:E3"),
        ("A1:D1", "A6", json!({"transpose": true}), "D1=A1:C1 A9=A6:A8 F3=A1:B1"),
        // Data that would lie outside the sheet.
        ("D1", "A2", json!({}), "D1=A1:C1 F3=A1:B1"),
        // Pastes of something else than whole cells leave sparklines alone.
        ("D1", "F3", json!({"what": "values"}), "D1=A1:C1 F3=A1:B1"),
        ("D1", "F3", json!({"what": "formulas"}), "D1=A1:C1 F3=A1:B1"),
        ("D1", "F3", json!({"what": "formats"}), "D1=A1:C1 F3=A1:B1"),
        ("D1", "F3", json!({"what": "comments"}), "D1=A1:C1 F3=A1:B1"),
        ("D1", "F3", json!({"operation": "add"}), "D1=A1:C1 F3=A1:B1"),
        ("D1", "F3", json!({"link": true}), "D1=A1:C1 F3=A1:B1"),
    ] {
        let mut s = workbook();
        insert(&mut s, "A1:C1", "D1");
        insert(&mut s, "A1:B1", "F3");
        run(&mut s, "edit.copy", json!({"range": copied}));
        run(&mut s, "selection.set", json!({"range": select}));
        run(&mut s, "edit.pasteSpecial", paste.clone());
        let mut expected: Vec<&str> = expected.split(' ').collect();
        expected.sort_by_key(|x| CellRef::parse(x.split('=').next().unwrap()));
        assert_eq!(sparklines(&s, "Sheet1"), expected.join(" "), "{copied} to {select} {paste}");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(sparklines(&s, "Sheet1"), "D1=A1:C1 F3=A1:B1", "undo of {copied} to {select} {paste}");
    }
}

#[test]
fn a_copy_on_another_sheet_reads_that_sheet() {
    for (source, on_sheet2, on_new_sheet1) in
        [("A1:C1", "B5:D5", "A3:C3"), ("Sheet1!A1:C1", "Sheet2!B5:D5", "Sheet1!A3:C3"), ("sheet1!$A1:C1", "Sheet2!$A5:D5", "Sheet1!$A3:C3")]
    {
        let mut s = workbook();
        insert(&mut s, source, "D1");
        insert(&mut s, "Other!A1:C1", "D2");
        run(&mut s, "edit.copy", json!({"range": "A1:D2"}));
        run(&mut s, "home.insertSheet", json!({"name": "Sheet2"}));
        run(&mut s, "edit.paste", json!({"at": "B5"}));
        assert_eq!(sparklines(&s, "Sheet2"), format!("E5={on_sheet2} E6=Other!B5:D5"), "{source}");

        s.new_workbook();
        run(&mut s, "edit.paste", json!({"at": "A3"}));
        assert_eq!(sparklines(&s, "Sheet1"), format!("D3={on_new_sheet1} D4=Other!A3:C3"), "{source} to another workbook");
    }
}

#[test]
fn a_copy_of_several_areas_brings_their_sparklines() {
    for (areas, at, expected) in [
        ("A1:A4,D1:D4", "F1", "D1=A1:C1 G1=D1:F1 D4=A4:C4 G4=D4:F4"),
        // Out of order, and stacked: rows 1 and 4 land in rows 6 and 7.
        ("D1:D4,A1:A4", "F1", "D1=A1:C1 G1=D1:F1 D4=A4:C4 G4=D4:F4"),
        ("A4:D4,A1:D1", "A6", "D1=A1:C1 D4=A4:C4 D6=A6:C6 D7=A7:C7"),
    ] {
        let mut s = workbook();
        insert(&mut s, "A1:C1", "D1");
        insert(&mut s, "A4:C4", "D4");
        run(&mut s, "selection.set", json!({"range": areas}));
        run(&mut s, "edit.copy", json!({}));
        run(&mut s, "edit.paste", json!({"at": at}));
        assert_eq!(sparklines(&s, "Sheet1"), expected, "{areas}");
    }
}

#[test]
fn copying_a_filtered_list_leaves_the_hidden_rows_sparklines_behind() {
    let mut s = workbook();
    for row in 2..=4 {
        insert(&mut s, &format!("A{row}:C{row}"), &format!("D{row}"));
    }
    run(&mut s, "data.filter", json!({"range": "A1:C4"}));
    run(&mut s, "data.filterBy", json!({"column": "A", "values": ["4", "3"]}));
    for (copied, name) in [("A1:D4", "Sheet2"), ("A:D", "Sheet3"), ("1:4", "Sheet4")] {
        run(&mut s, "sheet.activate", json!({"sheet": "Sheet1"}));
        run(&mut s, "edit.copy", json!({"range": copied}));
        run(&mut s, "home.insertSheet", json!({"name": name}));
        run(&mut s, "edit.paste", json!({"at": "A1"}));
        assert_eq!(sparklines(&s, name), "D2=A2:C2 D3=A3:C3", "{copied}");
    }
}

#[test]
fn whole_columns_leave_the_sparklines_of_rows_hidden_below_behind() {
    for copied in ["A:D", "D:D", "1:4"] {
        let mut s = workbook();
        for row in 2..=4 {
            insert(&mut s, &format!("$A${row}:$C${row}"), &format!("D{row}"));
        }
        run(&mut s, "data.filter", json!({"range": "A1:C4"}));
        run(&mut s, "data.filterBy", json!({"column": "A", "values": ["4"]}));
        run(&mut s, "edit.copy", json!({"range": copied}));
        run(&mut s, "home.insertSheet", json!({"name": "Sheet2"}));
        run(&mut s, "edit.paste", json!({"at": "A1"}));
        let column = if copied == "D:D" { "A" } else { "D" };
        assert_eq!(sparklines(&s, "Sheet2"), format!("{column}2=$A$2:$C$2"), "{copied}");
    }
}

#[test]
fn pasted_sparklines_form_their_own_group_and_filled_ones_join_theirs() {
    let mut s = workbook();
    insert(&mut s, "A1:C1", "D1");
    insert(&mut s, "A2:C2", "D2");
    let shared =
        SparklineGroup { id: 4, minimum: Some(SparklineAxis::Group), maximum: Some(SparklineAxis::Group), empty: None, display_hidden: None };
    let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    wb.sheet_mut(0).unwrap().sparklines.iter_mut().for_each(|sp| sp.group = Some(shared));
    run(&mut s, "edit.autoFill", json!({"source": "D1:D2", "target": "D1:D3"}));
    for at in ["H1", "H5"] {
        run(&mut s, "edit.copy", json!({"range": "D1:D2"}));
        run(&mut s, "edit.paste", json!({"at": at}));
    }
    let look = |s: &Session| -> Vec<(String, usize)> {
        let mut all: Vec<_> = sheet(s, "Sheet1").sparklines.iter().map(|sp| (sp.cell.a1(), sp.group.unwrap().id)).collect();
        all.sort();
        all
    };
    let group = |cell: &str, id| (cell.to_string(), id);
    assert_eq!(look(&s), [group("D1", 4), group("D2", 4), group("D3", 4), group("H1", 5), group("H2", 5), group("H5", 6), group("H6", 6)]);

    // The look and the groups are in the saved file.
    let saved = s.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
    run(&mut s, "file.open", json!({"name": "copied.xlsx", "base64": saved["base64"]}));
    let ids: Vec<usize> = look(&s).into_iter().map(|(_, id)| id).collect();
    assert!(ids[0] == ids[1] && ids[1] == ids[2] && ids[3] == ids[4] && ids[5] == ids[6], "{ids:?}");
    assert!(ids[0] != ids[3] && ids[3] != ids[5] && ids[0] != ids[5], "{ids:?}");
    let copied = sheet(&s, "Sheet1").sparklines.iter().find(|sp| sp.cell.a1() == "H5").unwrap();
    assert_eq!((copied.kind, copied.color, copied.markers), (SparklineKind::Column, Color::Theme(4, 0), true));
    assert_eq!(copied.group.unwrap().maximum, Some(SparklineAxis::Group));
}

#[test]
fn locked_cells_keep_their_sparklines_and_get_none() {
    for (command, params) in [
        ("edit.fillDown", json!({"range": "D1:D2"})),
        ("edit.fillDown", json!({"range": "E1:E2"})),
        ("edit.paste", json!({"at": "D3"})),
        ("edit.paste", json!({"at": "E1"})),
    ] {
        let mut s = workbook();
        insert(&mut s, "A1:C1", "D1");
        insert(&mut s, "A2:C2", "E2");
        run(&mut s, "edit.copy", json!({"range": "D1"}));
        run(&mut s, "review.protectSheet", json!({}));
        let before = sparklines(&s, "Sheet1");
        assert!(s.execute(command, params.clone()).is_err(), "{command} {params}");
        assert_eq!(sparklines(&s, "Sheet1"), before, "{command} {params}");
    }
}

#[test]
fn a_locked_cell_may_be_given_the_sparkline_it_has() {
    for (command, params) in [("edit.fillDown", json!({"range": "A1:D2"})), ("edit.paste", json!({"at": "A2"})), ("edit.paste", json!({"at": "A1"}))]
    {
        let mut s = workbook();
        insert(&mut s, "A1:C1", "D1");
        insert(&mut s, "A2:C2", "D2");
        run(&mut s, "home.lockCell", json!({"range": "A1:C4", "on": false}));
        run(&mut s, "edit.copy", json!({"range": "A1:D1"}));
        run(&mut s, "review.protectSheet", json!({}));
        run(&mut s, command, params);
        assert_eq!(sparklines(&s, "Sheet1"), "D1=A1:C1 D2=A2:C2");
    }
}

#[test]
fn a_locked_cell_may_be_given_its_own_sparkline_spelled_differently() {
    let mut s = workbook();
    insert(&mut s, "a1:c1", "D1");
    run(&mut s, "edit.copy", json!({"range": "D1"}));
    run(&mut s, "home.lockCell", json!({"range": "A1:C4", "on": false}));
    run(&mut s, "review.protectSheet", json!({}));
    run(&mut s, "edit.fillDown", json!({"range": "A1:D1"}));
    run(&mut s, "edit.paste", json!({"at": "D1"}));
}

#[test]
fn a_locked_cell_keeps_the_settings_of_its_sparklines_group() {
    let mut s = workbook();
    insert(&mut s, "$A$1:$C$1", "D1");
    insert(&mut s, "$A$1:$C$1", "D2");
    let scaled_to =
        |id, max| SparklineGroup { id, minimum: None, maximum: Some(SparklineAxis::Custom(Some(max))), empty: None, display_hidden: None };
    let set_groups = |s: &mut Session, groups: [SparklineGroup; 2]| {
        let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        for (sp, group) in wb.sheet_mut(0).unwrap().sparklines.iter_mut().zip(groups) {
            sp.group = Some(group);
        }
    };
    run(&mut s, "home.lockCell", json!({"range": "A1:C4", "on": false}));
    run(&mut s, "review.protectSheet", json!({}));
    set_groups(&mut s, [scaled_to(1, 10.0), scaled_to(2, 20.0)]);
    assert!(s.execute("edit.fillDown", json!({"range": "A1:D2"})).is_err(), "another maximum");
    set_groups(&mut s, [scaled_to(1, 10.0), scaled_to(2, 10.0)]);
    run(&mut s, "edit.fillDown", json!({"range": "A1:D2"}));
}

#[test]
fn a_copy_of_too_many_sparklines_is_refused() {
    let mut s = workbook();
    insert(&mut s, "A1:C1", "D1");
    run(&mut s, "edit.copy", json!({"range": "D1"}));
    run(&mut s, "selection.set", json!({"range": "D2:D200000"}));
    assert!(s.execute("edit.paste", json!({})).unwrap_err().to_string().contains("Too many sparklines"));
    assert!(s.execute("edit.fillDown", json!({"range": "D1:D200000"})).unwrap_err().to_string().contains("Too many sparklines"));
    assert_eq!(sparklines(&s, "Sheet1"), "D1=A1:C1");
}
