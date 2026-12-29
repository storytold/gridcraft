//! Integration tests for the model-backed `PivotTable` object.

use gridcraft_dax::model::{DataModel, Measure, ModelColumn, ModelTable, Relationship};
use gridcraft_dax::pivot::{PivotError, pivot_cross, pivot_fields};
use gridcraft_dax::pivot_table::{DEFAULT_MAX_CELLS, PivotFilter, PivotLayout, PivotTable, PivotTableError};
use gridcraft_dax::value::{Scalar, TableValue};

// Region   | Category | Amount | Quantity
// East     | Widget   |     10 |        2
// West     | Widget   |     20 |        3
// East     | Gadget   |     30 |        4
// East     | Widget   |      5 |        1
// (Blank)  | Gadget   |      7 |        1
fn model() -> DataModel {
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Sales".into(),
            columns: vec![
                ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                ModelColumn { name: "Category".into(), data_type: Some("String".into()) },
                ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                ModelColumn { name: "Quantity".into(), data_type: Some("Int64".into()) },
            ],
            rows: vec![
                vec![Scalar::String("East".into()), Scalar::String("Widget".into()), Scalar::Integer(10), Scalar::Integer(2)],
                vec![Scalar::String("West".into()), Scalar::String("Widget".into()), Scalar::Integer(20), Scalar::Integer(3)],
                vec![Scalar::String("East".into()), Scalar::String("Gadget".into()), Scalar::Integer(30), Scalar::Integer(4)],
                vec![Scalar::String("East".into()), Scalar::String("Widget".into()), Scalar::Integer(5), Scalar::Integer(1)],
                vec![Scalar::Blank, Scalar::String("Gadget".into()), Scalar::Integer(7), Scalar::Integer(1)],
            ],
        }],
        relationships: Vec::new(),
        measures: vec![
            Measure { name: "Total Sales".into(), formula: "SUM(Sales[Amount])".into(), table: Some("Sales".into()), format: None, expr: None },
            Measure { name: "Total Quantity".into(), formula: "SUM(Sales[Quantity])".into(), table: Some("Sales".into()), format: None, expr: None },
            Measure { name: "Homeless".into(), formula: "1".into(), table: None, format: None, expr: None },
        ],
    };
    model.parse_formulas().expect("model parses");
    model
}

fn header(table: &TableValue) -> Vec<String> {
    table.columns.iter().map(|column| column.name.clone()).collect()
}

fn row(table: &TableValue, index: usize) -> Vec<Scalar> {
    table.rows.get(index).cloned().unwrap_or_default()
}

fn text(value: &str) -> Scalar {
    Scalar::String(value.into())
}

fn sales_pivot() -> PivotTable {
    PivotTable::new("Sales by region", "Total Sales")
}

#[test]
fn simple_rows_render_one_row_per_distinct_value() {
    let table = sales_pivot().with_row_fields(vec!["Sales[Region]".into()]).with_layout(PivotLayout::Tabular).render(&model()).expect("render");

    assert_eq!(header(&table), vec!["Region".to_string(), "Total Sales".to_string()]);
    assert_eq!(table.rows.len(), 3);
    // BLANK sorts first, then East (10 + 30 + 5), then West.
    assert_eq!(row(&table, 0), vec![Scalar::Blank, Scalar::Decimal(7.0)]);
    assert_eq!(row(&table, 1), vec![text("East"), Scalar::Decimal(45.0)]);
    assert_eq!(row(&table, 2), vec![text("West"), Scalar::Decimal(20.0)]);
    assert_eq!(table.lineage, Some(0));
}

#[test]
fn compact_layout_collapses_row_fields_and_labels_blanks() {
    let table = sales_pivot().with_row_fields(vec!["Sales[Region]".into()]).render(&model()).expect("render");

    assert_eq!(header(&table), vec!["Row Labels".to_string(), "Total Sales".to_string()]);
    assert_eq!(row(&table, 0), vec![text("(Blank)"), Scalar::Decimal(7.0)]);
    assert_eq!(row(&table, 1), vec![text("East"), Scalar::Decimal(45.0)]);
}

#[test]
fn row_and_column_cross_tab_puts_column_groups_in_columns() {
    let table = sales_pivot()
        .with_row_fields(vec!["Sales[Region]".into()])
        .with_column_fields(vec!["Sales[Category]".into()])
        .with_layout(PivotLayout::Tabular)
        .render(&model())
        .expect("render");

    assert_eq!(header(&table), vec!["Region".to_string(), "Gadget".to_string(), "Widget".to_string()]);
    assert_eq!(table.rows.len(), 3);
    // BLANK has no Widget rows, so that cell stays blank rather than zero.
    assert_eq!(row(&table, 0), vec![Scalar::Blank, Scalar::Decimal(7.0), Scalar::Blank]);
    assert_eq!(row(&table, 1), vec![text("East"), Scalar::Decimal(30.0), Scalar::Decimal(15.0)]);
    assert_eq!(row(&table, 2), vec![text("West"), Scalar::Blank, Scalar::Decimal(20.0)]);
}

#[test]
fn same_field_in_rows_and_columns_blanks_off_diagonal_cells() {
    let table = sales_pivot()
        .with_row_fields(vec!["Sales[Region]".into()])
        .with_column_fields(vec!["Sales[Region]".into()])
        .with_layout(PivotLayout::Tabular)
        .render(&model())
        .expect("render");

    assert_eq!(header(&table), vec!["Region".to_string(), "(Blank)".to_string(), "East".to_string(), "West".to_string()]);
    assert_eq!(table.rows.len(), 3);
    // The row and column filter on Region intersect: only diagonal cells have rows at all.
    assert_eq!(row(&table, 0), vec![Scalar::Blank, Scalar::Decimal(7.0), Scalar::Blank, Scalar::Blank]);
    assert_eq!(row(&table, 1), vec![text("East"), Scalar::Blank, Scalar::Decimal(45.0), Scalar::Blank]);
    assert_eq!(row(&table, 2), vec![text("West"), Scalar::Blank, Scalar::Blank, Scalar::Decimal(20.0)]);
}

#[test]
fn several_values_produce_one_column_per_measure() {
    let table = sales_pivot()
        .with_row_fields(vec!["Sales[Region]".into()])
        .with_values(vec!["Total Sales".into(), "Total Quantity".into()])
        .with_layout(PivotLayout::Tabular)
        .render(&model())
        .expect("render");

    assert_eq!(header(&table), vec!["Region".to_string(), "Total Sales".to_string(), "Total Quantity".to_string()]);
    assert_eq!(row(&table, 1), vec![text("East"), Scalar::Decimal(45.0), Scalar::Decimal(7.0)]);
}

#[test]
fn filters_keep_only_allowed_values() {
    let filtered = sales_pivot()
        .with_row_fields(vec!["Sales[Region]".into()])
        .with_filter(PivotFilter::new("Sales[Region]", [text("East")]))
        .with_layout(PivotLayout::Tabular)
        .render(&model())
        .expect("render");

    assert_eq!(filtered.rows.len(), 1);
    assert_eq!(row(&filtered, 0), vec![text("East"), Scalar::Decimal(45.0)]);

    // Two allowed values, and BLANK can be allowed explicitly.
    let both = sales_pivot()
        .with_row_fields(vec!["Sales[Region]".into()])
        .with_filter(PivotFilter::new("Sales[Region]", [text("East"), Scalar::Blank]))
        .with_layout(PivotLayout::Tabular)
        .render(&model())
        .expect("render");
    assert_eq!(both.rows.len(), 2);
    assert_eq!(row(&both, 1), vec![text("East"), Scalar::Decimal(45.0)]);

    // Filters also apply to column groups and to the totals.
    let cross = sales_pivot()
        .with_row_fields(vec!["Sales[Region]".into()])
        .with_column_fields(vec!["Sales[Category]".into()])
        .with_filter(PivotFilter::new("Sales[Category]", [text("Widget")]))
        .with_grand_totals(true)
        .with_layout(PivotLayout::Tabular)
        .render(&model())
        .expect("render");
    assert_eq!(header(&cross), vec!["Region".to_string(), "Widget".to_string(), "Grand Total".to_string()]);
    assert_eq!(cross.rows.len(), 3);
    assert_eq!(row(&cross, 0), vec![text("East"), Scalar::Decimal(15.0), Scalar::Decimal(15.0)]);
    assert_eq!(row(&cross, 1), vec![text("West"), Scalar::Decimal(20.0), Scalar::Decimal(20.0)]);
    assert_eq!(row(&cross, 2), vec![text("Grand Total"), Scalar::Decimal(35.0), Scalar::Decimal(35.0)]);

    // A filter that allows nothing yields no rows but keeps the header.
    let empty = sales_pivot()
        .with_row_fields(vec!["Sales[Region]".into()])
        .with_filter(PivotFilter::new("Sales[Region]", []))
        .render(&model())
        .expect("render");
    assert!(empty.rows.is_empty());
    assert_eq!(header(&empty), vec!["Row Labels".to_string(), "Total Sales".to_string()]);
}

#[test]
fn blank_column_groups_are_labeled() {
    let table = sales_pivot().with_column_fields(vec!["Sales[Region]".into()]).with_layout(PivotLayout::Tabular).render(&model()).expect("render");

    assert_eq!(header(&table), vec!["(Blank)".to_string(), "East".to_string(), "West".to_string()]);
    assert_eq!(table.rows.len(), 1);
    assert_eq!(row(&table, 0), vec![Scalar::Decimal(7.0), Scalar::Decimal(45.0), Scalar::Decimal(20.0)]);
}

#[test]
fn blank_groups_are_their_own_group() {
    let table = sales_pivot()
        .with_row_fields(vec!["Sales[Region]".into(), "Sales[Category]".into()])
        .with_layout(PivotLayout::Tabular)
        .render(&model())
        .expect("render");

    assert_eq!(row(&table, 0), vec![Scalar::Blank, text("Gadget"), Scalar::Decimal(7.0)]);
}

#[test]
fn row_subtotals_and_grand_total() {
    let table = sales_pivot()
        .with_row_fields(vec!["Sales[Region]".into(), "Sales[Category]".into()])
        .with_row_subtotals(true)
        .with_grand_totals(true)
        .with_layout(PivotLayout::Tabular)
        .render(&model())
        .expect("render");

    assert_eq!(header(&table), vec!["Region".to_string(), "Category".to_string(), "Total Sales".to_string()]);
    let rows = table.rows.clone();
    assert_eq!(rows.len(), 8);
    assert_eq!(rows[0], vec![Scalar::Blank, text("Gadget"), Scalar::Decimal(7.0)]);
    // Subtotal for the single BLANK region.
    assert_eq!(rows[1], vec![Scalar::Blank, Scalar::Blank, Scalar::Decimal(7.0)]);
    assert_eq!(rows[2], vec![text("East"), text("Gadget"), Scalar::Decimal(30.0)]);
    assert_eq!(rows[3], vec![text("East"), text("Widget"), Scalar::Decimal(15.0)]);
    // Subtotal for East (30 + 15).
    assert_eq!(rows[4], vec![text("East"), Scalar::Blank, Scalar::Decimal(45.0)]);
    assert_eq!(rows[5], vec![text("West"), text("Widget"), Scalar::Decimal(20.0)]);
    assert_eq!(rows[6], vec![text("West"), Scalar::Blank, Scalar::Decimal(20.0)]);
    // Grand total row: 7 + 30 + 15 + 20.
    assert_eq!(rows[7], vec![text("Grand Total"), Scalar::Blank, Scalar::Decimal(72.0)]);
}

#[test]
fn column_subtotals_and_grand_total_columns() {
    let table = sales_pivot()
        .with_column_fields(vec!["Sales[Category]".into(), "Sales[Region]".into()])
        .with_column_subtotals(true)
        .with_grand_totals(true)
        .with_layout(PivotLayout::Tabular)
        .render(&model())
        .expect("render");

    assert_eq!(
        header(&table),
        vec![
            "Gadget | (Blank)".to_string(),
            "Gadget | East".to_string(),
            "Gadget Total".to_string(),
            "Widget | East".to_string(),
            "Widget | West".to_string(),
            "Widget Total".to_string(),
            "Grand Total".to_string(),
        ]
    );
    assert_eq!(table.rows.len(), 1);
    let row = row(&table, 0);
    assert_eq!(row[0], Scalar::Decimal(7.0));
    assert_eq!(row[1], Scalar::Decimal(30.0));
    assert_eq!(row[2], Scalar::Decimal(37.0));
    assert_eq!(row[3], Scalar::Decimal(15.0));
    assert_eq!(row[4], Scalar::Decimal(20.0));
    assert_eq!(row[5], Scalar::Decimal(35.0));
    assert_eq!(row[6], Scalar::Decimal(72.0));
}

#[test]
fn outline_layout_blanks_repeated_ancestors_and_names_subtotals() {
    let table = sales_pivot()
        .with_row_fields(vec!["Sales[Region]".into(), "Sales[Category]".into()])
        .with_row_subtotals(true)
        .with_layout(PivotLayout::Outline)
        .render(&model())
        .expect("render");

    let rows = table.rows.clone();
    assert_eq!(rows[0], vec![Scalar::Blank, text("Gadget"), Scalar::Decimal(7.0)]);
    // The subtotal of the BLANK region is named in its own column.
    assert_eq!(rows[1], vec![text("(Blank) Total"), Scalar::Blank, Scalar::Decimal(7.0)]);
    assert_eq!(rows[2], vec![text("East"), text("Gadget"), Scalar::Decimal(30.0)]);
    // "East" does not repeat on the second East leaf row.
    assert_eq!(rows[3], vec![Scalar::Blank, text("Widget"), Scalar::Decimal(15.0)]);
    assert_eq!(rows[4], vec![text("East Total"), Scalar::Blank, Scalar::Decimal(45.0)]);
}

#[test]
fn compact_layout_indents_nested_rows() {
    let table = sales_pivot()
        .with_row_fields(vec!["Sales[Region]".into(), "Sales[Category]".into()])
        .with_row_subtotals(true)
        .render(&model())
        .expect("render");

    assert_eq!(header(&table), vec!["Row Labels".to_string(), "Total Sales".to_string()]);
    assert_eq!(row(&table, 0), vec![text("  Gadget"), Scalar::Decimal(7.0)]);
    assert_eq!(row(&table, 1), vec![text("Region (Blank) Total"), Scalar::Decimal(7.0)]);
    assert_eq!(row(&table, 2), vec![text("  Gadget"), Scalar::Decimal(30.0)]);
    assert_eq!(row(&table, 3), vec![text("  Widget"), Scalar::Decimal(15.0)]);
    assert_eq!(row(&table, 4), vec![text("Region East Total"), Scalar::Decimal(45.0)]);
}

#[test]
fn grand_total_row_is_skipped_without_row_fields() {
    let table = sales_pivot().with_grand_totals(true).render(&model()).expect("render");
    assert_eq!(header(&table), vec!["Row Labels".to_string(), "Total Sales".to_string()]);
    assert_eq!(table.rows.len(), 1);
    assert_eq!(row(&table, 0), vec![text("Grand Total"), Scalar::Decimal(72.0)]);
}

#[test]
fn empty_model_reports_unknown_measure() {
    let error = sales_pivot().render(&DataModel::default()).expect_err("empty model");
    assert!(matches!(&error, PivotTableError::UnknownMeasure { measure, .. } if measure == "Total Sales"), "{error:?}");

    let no_source = PivotTable::default().render(&model()).expect_err("no source");
    assert!(matches!(no_source, PivotTableError::MissingSource { .. }), "{no_source:?}");

    let homeless = PivotTable::new("homeless", "Homeless").render(&model()).expect_err("no home table");
    assert!(matches!(homeless, PivotTableError::NoSourceTable { .. }), "{homeless:?}");
}

#[test]
fn pivot_filter_selecting_a_blank_key_member_keeps_the_orphan_leaf_cell() {
    let column = |name: &str, data_type: &str| ModelColumn { name: name.into(), data_type: Some(data_type.into()) };
    let base = || DataModel {
        tables: vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![column("ProductKey", "Int64"), column("Amount", "Double")],
                rows: vec![
                    vec![Scalar::Blank, Scalar::Integer(20)],
                    vec![Scalar::Integer(99), Scalar::Integer(40)],
                    vec![Scalar::Integer(1), Scalar::Integer(10)],
                ],
            },
            ModelTable {
                name: "Product".into(),
                columns: vec![column("ProductKey", "Int64"), column("Name", "String")],
                rows: vec![vec![Scalar::Blank, Scalar::String("Unknown".into())], vec![Scalar::Integer(1), Scalar::String("Widget".into())]],
            },
        ],
        relationships: vec![Relationship {
            from_table: "Sales".into(),
            from_column: "ProductKey".into(),
            to_table: "Product".into(),
            to_column: "ProductKey".into(),
            bidirectional: false,
            inactive: false,
        }],
        measures: vec![Measure {
            name: "Total Sales".into(),
            formula: "SUM(Sales[Amount])".into(),
            table: Some("Sales".into()),
            format: None,
            expr: None,
        }],
    };
    // The faithful model uses the columnar grouping path; the ragged extra table keeps the whole
    // storage unfaithful so the second render walks the model rows instead.
    for row_scan in [false, true] {
        let build = |extra: Option<ModelTable>| {
            let mut model = base();
            if let Some(extra) = extra {
                model.tables.push(extra);
            }
            model.parse_formulas().expect("model parses");
            model
        };
        let ragged =
            || ModelTable { name: "Ragged".into(), columns: vec![column("A", "Int64"), column("B", "Int64")], rows: vec![vec![Scalar::Integer(1)]] };
        let model = build(row_scan.then(ragged));
        let table = PivotTable::new("orphan", "Total Sales")
            .with_row_fields(vec!["Product[Name]".into()])
            .with_filter(PivotFilter::new("Product[Name]", [Scalar::String("Unknown".into())]))
            .with_grand_totals(true)
            .with_layout(PivotLayout::Tabular)
            .render(&model)
            .unwrap_or_else(|error| panic!("render (row_scan={row_scan}): {error}"));
        // The slicer selects the physical BLANK-key Product row; relationship propagation admits
        // the orphan amounts (20 + 40), and the displayed BLANK leaf keeps them.
        assert_eq!(
            table.rows,
            vec![vec![Scalar::Blank, Scalar::Decimal(60.0)], vec![Scalar::String("Grand Total".into()), Scalar::Decimal(60.0)]],
            "row_scan={row_scan}"
        );

        // Selecting the BLANK-key member together with Widget keeps each leaf to its own rows:
        // the BLANK leaf is narrowed to the blank-key member, so Widget's 10 does not leak in.
        let model = build(row_scan.then(ragged));
        let table = PivotTable::new("orphan", "Total Sales")
            .with_row_fields(vec!["Product[Name]".into()])
            .with_filter(PivotFilter::new("Product[Name]", [Scalar::String("Unknown".into()), Scalar::String("Widget".into())]))
            .with_grand_totals(true)
            .with_layout(PivotLayout::Tabular)
            .render(&model)
            .unwrap_or_else(|error| panic!("render multi (row_scan={row_scan}): {error}"));
        assert_eq!(
            table.rows,
            vec![
                vec![Scalar::Blank, Scalar::Decimal(60.0)],
                vec![Scalar::String("Widget".into()), Scalar::Decimal(10.0)],
                vec![Scalar::String("Grand Total".into()), Scalar::Decimal(70.0)],
            ],
            "row_scan={row_scan}"
        );

        // The same related field on both axes intersects its two group filters: only the diagonal
        // cells have rows, so the off-diagonal cells stay empty.
        let model = build(row_scan.then(ragged));
        let table = PivotTable::new("orphan", "Total Sales")
            .with_row_fields(vec!["Product[Name]".into()])
            .with_column_fields(vec!["Product[Name]".into()])
            .with_layout(PivotLayout::Tabular)
            .render(&model)
            .unwrap_or_else(|error| panic!("render axes (row_scan={row_scan}): {error}"));
        assert_eq!(header(&table), vec!["Product[Name]".to_string(), "(Blank)".to_string(), "Widget".to_string()], "row_scan={row_scan}");
        assert_eq!(
            table.rows,
            vec![
                vec![Scalar::Blank, Scalar::Decimal(60.0), Scalar::Blank],
                vec![Scalar::String("Widget".into()), Scalar::Blank, Scalar::Decimal(10.0)],
            ],
            "row_scan={row_scan}"
        );

        // With a multi-value slicer the BLANK group of both axes is the same restricted group, so
        // the BLANK x BLANK cell keeps the orphans and the off-diagonal cells stay empty.
        let model = build(row_scan.then(ragged));
        let table = PivotTable::new("orphan", "Total Sales")
            .with_row_fields(vec!["Product[Name]".into()])
            .with_column_fields(vec!["Product[Name]".into()])
            .with_filter(PivotFilter::new("Product[Name]", [Scalar::String("Unknown".into()), Scalar::String("Widget".into())]))
            .with_layout(PivotLayout::Tabular)
            .render(&model)
            .unwrap_or_else(|error| panic!("render axes with slicer (row_scan={row_scan}): {error}"));
        assert_eq!(
            table.rows,
            vec![
                vec![Scalar::Blank, Scalar::Decimal(60.0), Scalar::Blank],
                vec![Scalar::String("Widget".into()), Scalar::Blank, Scalar::Decimal(10.0)],
            ],
            "row_scan={row_scan}"
        );
    }
}

#[test]
fn blank_leaf_and_axes_use_dimension_row_identity_when_a_label_is_duplicated() {
    // "Widget" names both the physical BLANK-key row and the keyed row 1: the BLANK leaf must
    // keep only the orphans admitted through the BLANK-key row (20 + 40), never the 10 joined
    // to the keyed row that shares the label.
    let column = |name: &str, data_type: &str| ModelColumn { name: name.into(), data_type: Some(data_type.into()) };
    let build = |ragged: bool| {
        let mut tables = vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![column("ItemKey", "Int64"), column("Amount", "Double")],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(10)],
                    vec![Scalar::Integer(99), Scalar::Integer(40)],
                    vec![Scalar::Blank, Scalar::Integer(20)],
                ],
            },
            ModelTable {
                name: "Item".into(),
                columns: vec![column("ItemKey", "Int64"), column("Name", "String")],
                rows: vec![vec![Scalar::Blank, Scalar::String("Widget".into())], vec![Scalar::Integer(1), Scalar::String("Widget".into())]],
            },
        ];
        if ragged {
            tables.push(ModelTable {
                name: "Ragged".into(),
                columns: vec![column("A", "Int64"), column("B", "Int64")],
                rows: vec![vec![Scalar::Integer(1)]],
            });
        }
        let mut model = DataModel {
            tables,
            relationships: vec![Relationship {
                from_table: "Sales".into(),
                from_column: "ItemKey".into(),
                to_table: "Item".into(),
                to_column: "ItemKey".into(),
                bidirectional: false,
                inactive: false,
            }],
            measures: vec![Measure {
                name: "Total Sales".into(),
                formula: "SUM(Sales[Amount])".into(),
                table: Some("Sales".into()),
                format: None,
                expr: None,
            }],
        };
        model.parse_formulas().expect("model parses");
        model
    };
    for row_scan in [false, true] {
        let model = build(row_scan);
        let table = PivotTable::new("dup", "Total Sales")
            .with_row_fields(vec!["Item[Name]".into()])
            .with_filter(PivotFilter::new("Item[Name]", [Scalar::String("Widget".into())]))
            .with_grand_totals(true)
            .with_layout(PivotLayout::Tabular)
            .render(&model)
            .unwrap_or_else(|error| panic!("render (row_scan={row_scan}): {error}"));
        assert_eq!(
            table.rows,
            vec![
                vec![Scalar::Blank, Scalar::Decimal(60.0)],
                vec![Scalar::String("Widget".into()), Scalar::Decimal(10.0)],
                vec![Scalar::String("Grand Total".into()), Scalar::Decimal(70.0)],
            ],
            "row_scan={row_scan}"
        );
        let table = PivotTable::new("dup", "Total Sales")
            .with_row_fields(vec!["Item[Name]".into()])
            .with_column_fields(vec!["Item[Name]".into()])
            .with_filter(PivotFilter::new("Item[Name]", [Scalar::String("Widget".into())]))
            .with_layout(PivotLayout::Tabular)
            .render(&model)
            .unwrap_or_else(|error| panic!("render axes (row_scan={row_scan}): {error}"));
        assert_eq!(
            table.rows,
            vec![
                vec![Scalar::Blank, Scalar::Decimal(60.0), Scalar::Blank],
                vec![Scalar::String("Widget".into()), Scalar::Blank, Scalar::Decimal(10.0)],
            ],
            "row_scan={row_scan}"
        );
    }
}

#[test]
fn pivot_filter_on_a_two_hop_field_keeps_the_orphans_admitted_by_a_blank_key_in_the_middle() {
    let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
    let text_column = |name: &str| ModelColumn { name: name.into(), data_type: Some("String".into()) };
    let relationship = |from: &str, from_column: &str, to: &str, to_column: &str| Relationship {
        from_table: from.into(),
        from_column: from_column.into(),
        to_table: to.into(),
        to_column: to_column.into(),
        bidirectional: false,
        inactive: false,
    };
    for row_scan in [false, true] {
        // Sales -> Product -> Category. Product has a physical BLANK-key row that points to the
        // category key 0 ("Unassigned"); two Sales rows are orphans (a BLANK and an unmatched key).
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "Sales".into(),
                    columns: vec![column("ProductKey"), column("Amount")],
                    rows: vec![
                        vec![Scalar::Blank, Scalar::Integer(20)],
                        vec![Scalar::Integer(99), Scalar::Integer(40)],
                        vec![Scalar::Integer(1), Scalar::Integer(10)],
                    ],
                },
                ModelTable {
                    name: "Product".into(),
                    columns: vec![column("ProductKey"), column("CategoryKey")],
                    rows: vec![vec![Scalar::Blank, Scalar::Integer(0)], vec![Scalar::Integer(1), Scalar::Integer(1)]],
                },
                ModelTable {
                    name: "Category".into(),
                    columns: vec![column("CategoryKey"), text_column("Name")],
                    rows: vec![
                        vec![Scalar::Integer(0), Scalar::String("Unassigned".into())],
                        vec![Scalar::Integer(1), Scalar::String("Gadgets".into())],
                    ],
                },
            ],
            relationships: vec![
                relationship("Sales", "ProductKey", "Product", "ProductKey"),
                relationship("Product", "CategoryKey", "Category", "CategoryKey"),
            ],
            measures: vec![Measure {
                name: "Total Sales".into(),
                formula: "SUM(Sales[Amount])".into(),
                table: Some("Sales".into()),
                format: None,
                expr: None,
            }],
        };
        if row_scan {
            model.tables.push(ModelTable { name: "Ragged".into(), columns: vec![column("A"), column("B")], rows: vec![vec![Scalar::Integer(1)]] });
        }
        model.parse_formulas().expect("model parses");
        let render = |members: &[&str]| {
            PivotTable::new("orphan", "Total Sales")
                .with_row_fields(vec!["Category[Name]".into()])
                .with_filter(PivotFilter::new("Category[Name]", members.iter().map(|member| Scalar::String((*member).into()))))
                .with_grand_totals(true)
                .with_layout(PivotLayout::Tabular)
                .render(&model)
                .unwrap_or_else(|error| panic!("render (row_scan={row_scan}): {error}"))
        };
        // The slicer keeps the BLANK-key Product row, which admits the orphans; they group under
        // BLANK and the leaf must keep them even though "Unassigned" has the non-blank key 0.
        assert_eq!(
            render(&["Unassigned"]).rows,
            vec![vec![Scalar::Blank, Scalar::Decimal(60.0)], vec![Scalar::String("Grand Total".into()), Scalar::Decimal(60.0)]],
            "row_scan={row_scan}"
        );
        // Another selected member does not leak into the BLANK leaf.
        assert_eq!(
            render(&["Unassigned", "Gadgets"]).rows,
            vec![
                vec![Scalar::Blank, Scalar::Decimal(60.0)],
                vec![Scalar::String("Gadgets".into()), Scalar::Decimal(10.0)],
                vec![Scalar::String("Grand Total".into()), Scalar::Decimal(70.0)],
            ],
            "row_scan={row_scan}"
        );
    }
}

#[test]
fn removing_the_label_filter_in_a_measure_reaches_the_total_for_a_related_label() {
    let column = |name: &str, data_type: &str| ModelColumn { name: name.into(), data_type: Some(data_type.into()) };
    for row_scan in [false, true] {
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "Sales".into(),
                    columns: vec![column("ProductKey", "Int64"), column("Amount", "Double")],
                    rows: vec![vec![Scalar::Integer(1), Scalar::Integer(10)], vec![Scalar::Integer(2), Scalar::Integer(30)]],
                },
                ModelTable {
                    name: "Product".into(),
                    columns: vec![column("ProductKey", "Int64"), column("Name", "String")],
                    rows: vec![vec![Scalar::Integer(1), Scalar::String("Widget".into())], vec![Scalar::Integer(2), Scalar::String("Gadget".into())]],
                },
            ],
            relationships: vec![Relationship {
                from_table: "Sales".into(),
                from_column: "ProductKey".into(),
                to_table: "Product".into(),
                to_column: "ProductKey".into(),
                bidirectional: false,
                inactive: false,
            }],
            measures: vec![Measure {
                name: "Share".into(),
                formula: "DIVIDE(SUM(Sales[Amount]), CALCULATE(SUM(Sales[Amount]), ALL(Product[Name])))".into(),
                table: Some("Sales".into()),
                format: None,
                expr: None,
            }],
        };
        if row_scan {
            model.tables.push(ModelTable {
                name: "Ragged".into(),
                columns: vec![column("A", "Int64"), column("B", "Int64")],
                rows: vec![vec![Scalar::Integer(1)]],
            });
        }
        model.parse_formulas().expect("model parses");
        let table = PivotTable::new("share", "Share")
            .with_row_fields(vec!["Product[Name]".into()])
            .with_layout(PivotLayout::Tabular)
            .render(&model)
            .unwrap_or_else(|error| panic!("render (row_scan={row_scan}): {error}"));
        // Each label keeps only its own filter, so ALL(Product[Name]) leaves the whole total as
        // the denominator: 10/40 and 30/40, not 100% each.
        let shares: Vec<(Scalar, Option<f64>)> = table.rows.iter().map(|row| (row[0].clone(), row[1].to_number())).collect();
        assert_eq!(shares, vec![(text("Gadget"), Some(0.75)), (text("Widget"), Some(0.25))], "row_scan={row_scan}");
    }
}

#[test]
fn calculated_measures_clear_the_label_filter_and_membership_stays_hidden() {
    // "Widget" is carried by both the BLANK-key row and the keyed row 1, so the Widget leaf also
    // narrows ItemKey to {1}. Clearing Item[Name] in a measure must drop that derived key filter
    // (restoring only an explicit key slicer), and the derived key filter must never show up as a
    // direct filter to ISFILTERED / HASONEFILTER / FILTERS.
    //
    // `ALL(Item[Name])` clears the label filter, so the derived key restriction goes with it and
    // the measure evaluates the whole label domain (90) in every leaf, the Widget leaf included.
    // `VALUES(Item[Name])` keeps the current selection instead, so the Widget leaf stays on its own
    // key (10) and the BLANK leaf keeps its source-key membership (60).
    let column = |name: &str, data_type: &str| ModelColumn { name: name.into(), data_type: Some(data_type.into()) };
    let build = |ragged: bool| {
        let mut tables = vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![column("ItemKey", "Int64"), column("Amount", "Double")],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(10)],
                    vec![Scalar::Integer(2), Scalar::Integer(20)],
                    vec![Scalar::Integer(99), Scalar::Integer(40)],
                    vec![Scalar::Blank, Scalar::Integer(20)],
                ],
            },
            ModelTable {
                name: "Item".into(),
                columns: vec![column("ItemKey", "Int64"), column("Name", "String")],
                rows: vec![
                    vec![Scalar::Blank, Scalar::String("Widget".into())],
                    vec![Scalar::Integer(1), Scalar::String("Widget".into())],
                    vec![Scalar::Integer(2), Scalar::String("Gadget".into())],
                ],
            },
        ];
        if ragged {
            tables.push(ModelTable {
                name: "Ragged".into(),
                columns: vec![column("A", "Int64"), column("B", "Int64")],
                rows: vec![vec![Scalar::Integer(1)]],
            });
        }
        let measure =
            |name: &str, formula: &str| Measure { name: name.into(), formula: formula.into(), table: Some("Sales".into()), format: None, expr: None };
        let mut model = DataModel {
            tables,
            relationships: vec![Relationship {
                from_table: "Sales".into(),
                from_column: "ItemKey".into(),
                to_table: "Item".into(),
                to_column: "ItemKey".into(),
                bidirectional: false,
                inactive: false,
            }],
            measures: vec![
                measure("Total Sales", "SUM(Sales[Amount])"),
                measure("Cleared", "CALCULATE(SUM(Sales[Amount]), REMOVEFILTERS(Item[Name]))"),
                measure("AllCleared", "CALCULATE(SUM(Sales[Amount]), ALL(Item[Name]))"),
                measure("KeyFiltered", "IF(ISFILTERED(Item[ItemKey]), 1, 0)"),
                measure("KeyOne", "IF(HASONEFILTER(Item[ItemKey]), 1, 0)"),
                measure("KeyValues", "COUNTROWS(FILTERS(Item[ItemKey]))"),
                measure("KeepClear", "CALCULATE(SUM(Sales[Amount]), KEEPFILTERS(Item[ItemKey] = 1), REMOVEFILTERS(Item[Name]))"),
                measure("KeepTwoClear", "CALCULATE(SUM(Sales[Amount]), KEEPFILTERS(Item[ItemKey] = 2), REMOVEFILTERS(Item[Name]))"),
                measure("Iterated", "SUMX(VALUES(Item[Name]), CALCULATE(SUM(Sales[Amount])))"),
                measure("AllLabels", "SUMX(ALL(Item[Name]), CALCULATE(SUM(Sales[Amount])))"),
                measure("AllLabelsWindow", "SUMX(WINDOW(-10, ABS, 10, ABS, ALL(Item[Name]), ORDERBY(Item[Name])), CALCULATE(SUM(Sales[Amount])))"),
                measure("AllLabelsTopnSkip", "SUMX(TOPNSKIP(100, 0, ALL(Item[Name]), Item[Name], 1), CALCULATE(SUM(Sales[Amount])))"),
                measure("KeepOther", "CALCULATE(CALCULATE(SUM(Sales[Amount]), REMOVEFILTERS(Item[Name])), KEEPFILTERS(Sales[Amount] > 0))"),
                measure("AllItem", "SUMX(ALL(Item), CALCULATE(SUM(Sales[Amount])))"),
                measure("AllKeys", "SUMX(ALL(Item[ItemKey]), CALCULATE(SUM(Sales[Amount])))"),
            ],
        };
        model.parse_formulas().expect("model parses");
        model
    };
    let values = vec![
        "Total Sales".to_string(),
        "Cleared".to_string(),
        "AllCleared".to_string(),
        "KeyFiltered".to_string(),
        "KeyOne".to_string(),
        "KeyValues".to_string(),
        "KeepClear".to_string(),
        "KeepTwoClear".to_string(),
        "Iterated".to_string(),
        "AllLabels".to_string(),
        "KeepOther".to_string(),
    ];
    for row_scan in [false, true] {
        let model = build(row_scan);
        let table = PivotTable::new("membership", "Total Sales")
            .with_row_fields(vec!["Item[Name]".into()])
            .with_values(values.clone())
            .with_layout(PivotLayout::Tabular)
            .render(&model)
            .unwrap_or_else(|error| panic!("render (row_scan={row_scan}): {error}"));
        assert_eq!(
            table.rows,
            vec![
                vec![
                    Scalar::Blank,
                    Scalar::Decimal(60.0),
                    Scalar::Decimal(90.0),
                    Scalar::Decimal(90.0),
                    Scalar::Integer(0),
                    Scalar::Integer(0),
                    Scalar::Integer(3),
                    Scalar::Decimal(10.0),
                    Scalar::Decimal(20.0),
                    Scalar::Decimal(60.0),
                    Scalar::Decimal(90.0),
                    Scalar::Decimal(90.0),
                ],
                vec![
                    Scalar::String("Gadget".into()),
                    Scalar::Decimal(20.0),
                    Scalar::Decimal(90.0),
                    Scalar::Decimal(90.0),
                    Scalar::Integer(0),
                    Scalar::Integer(0),
                    Scalar::Integer(3),
                    Scalar::Decimal(10.0),
                    Scalar::Decimal(20.0),
                    Scalar::Decimal(20.0),
                    Scalar::Decimal(90.0),
                    Scalar::Decimal(90.0),
                ],
                vec![
                    Scalar::String("Widget".into()),
                    Scalar::Decimal(10.0),
                    Scalar::Decimal(90.0),
                    Scalar::Decimal(90.0),
                    Scalar::Integer(0),
                    Scalar::Integer(0),
                    Scalar::Integer(3),
                    Scalar::Decimal(10.0),
                    Scalar::Decimal(20.0),
                    Scalar::Decimal(10.0),
                    Scalar::Decimal(90.0),
                    Scalar::Decimal(90.0),
                ],
            ],
            "row_scan={row_scan}"
        );

        // Iterating whole dimension rows moves to every row's own key and label: the Widget leaf's
        // hidden key filter gives way to each row's key, so every leaf totals all rows (60 + 10 +
        // 20), and the BLANK leaf of a Widget slicer (whose label members and hidden source key
        // restriction belong to the BLANK label) evaluates Widget and Gadget unrestricted too.
        let model = build(row_scan);
        let table = PivotTable::new("membership", "Total Sales")
            .with_row_fields(vec!["Item[Name]".into()])
            .with_values(vec!["AllItem".to_string(), "AllLabels".to_string()])
            .with_layout(PivotLayout::Tabular)
            .render(&model)
            .unwrap_or_else(|error| panic!("render all items (row_scan={row_scan}): {error}"));
        for row in &table.rows {
            assert_eq!(row[1], Scalar::Decimal(90.0), "SUMX(ALL(Item)) evaluates every dimension row: {row:?} (row_scan={row_scan})");
        }
        // Iterating only the key column keeps the label filter and the hidden key restriction, so
        // the BLANK-key row cannot pull the orphans into the Widget cell.
        let model = build(row_scan);
        let table = PivotTable::new("membership", "Total Sales")
            .with_row_fields(vec!["Item[Name]".into()])
            .with_values(vec!["AllKeys".to_string()])
            .with_layout(PivotLayout::Tabular)
            .render(&model)
            .unwrap_or_else(|error| panic!("render all keys (row_scan={row_scan}): {error}"));
        let widget = table.rows.iter().find(|row| row[0] == Scalar::String("Widget".into())).expect("Widget leaf");
        assert_eq!(widget[1], Scalar::Decimal(10.0), "SUMX(ALL(Item[ItemKey])) in the Widget cell: {widget:?} (row_scan={row_scan})");
        let model = build(row_scan);
        let table = PivotTable::new("membership", "Total Sales")
            .with_row_fields(vec!["Item[Name]".into()])
            .with_values(vec!["AllItem".to_string(), "AllLabels".to_string(), "Iterated".to_string()])
            .with_filter(PivotFilter::new("Item[Name]", [Scalar::String("Widget".into())]))
            .with_layout(PivotLayout::Tabular)
            .render(&model)
            .unwrap_or_else(|error| panic!("render slicer all labels (row_scan={row_scan}): {error}"));
        let blank_leaf = table.rows.iter().find(|row| row[0].is_blank()).expect("BLANK leaf");
        assert_eq!(blank_leaf[1], Scalar::Decimal(90.0), "ALL(Item) in the BLANK leaf: {blank_leaf:?} (row_scan={row_scan})");
        assert_eq!(blank_leaf[2], Scalar::Decimal(90.0), "ALL(label) in the BLANK leaf: {blank_leaf:?} (row_scan={row_scan})");
        assert_eq!(
            blank_leaf[3],
            Scalar::Decimal(60.0),
            "VALUES(label) keeps the BLANK leaf's source-key membership: {blank_leaf:?} (row_scan={row_scan})"
        );
        let widget_leaf = table.rows.iter().find(|row| row[0] == Scalar::String("Widget".into())).expect("Widget leaf");
        assert_eq!(widget_leaf[1], Scalar::Decimal(90.0), "ALL(Item) in the Widget leaf: {widget_leaf:?} (row_scan={row_scan})");
        assert_eq!(widget_leaf[2], Scalar::Decimal(90.0), "ALL(label) in the Widget leaf: {widget_leaf:?} (row_scan={row_scan})");
        assert_eq!(widget_leaf[3], Scalar::Decimal(10.0), "VALUES(label) in the Widget leaf: {widget_leaf:?} (row_scan={row_scan})");

        // Row-selecting table functions (WINDOW, TOPNSKIP) keep the `ALL(label)` cleared-filter
        // provenance, so iterating their output still transitions the whole label domain instead
        // of the leaf's derived key membership.
        let model = build(row_scan);
        let table = PivotTable::new("membership", "Total Sales")
            .with_row_fields(vec!["Item[Name]".into()])
            .with_values(vec!["AllLabelsWindow".to_string(), "AllLabelsTopnSkip".to_string()])
            .with_filter(PivotFilter::new("Item[Name]", [Scalar::String("Widget".into())]))
            .with_layout(PivotLayout::Tabular)
            .render(&model)
            .unwrap_or_else(|error| panic!("render row-selected labels (row_scan={row_scan}): {error}"));
        let widget_leaf = table.rows.iter().find(|row| row[0] == Scalar::String("Widget".into())).expect("Widget leaf");
        assert_eq!(widget_leaf[1], Scalar::Decimal(90.0), "WINDOW preserves ALL(label): {widget_leaf:?} (row_scan={row_scan})");
        assert_eq!(widget_leaf[2], Scalar::Decimal(90.0), "TOPNSKIP preserves ALL(label): {widget_leaf:?} (row_scan={row_scan})");
        let blank_leaf = table.rows.iter().find(|row| row[0].is_blank()).expect("BLANK leaf");
        assert_eq!(blank_leaf[1], Scalar::Decimal(90.0), "WINDOW preserves ALL(label): {blank_leaf:?} (row_scan={row_scan})");
        assert_eq!(blank_leaf[2], Scalar::Decimal(90.0), "TOPNSKIP preserves ALL(label): {blank_leaf:?} (row_scan={row_scan})");

        // An explicit key slicer is not derived: clearing the label keeps it.
        let model = build(row_scan);
        let table = PivotTable::new("membership", "Total Sales")
            .with_row_fields(vec!["Item[Name]".into()])
            .with_values(values.clone())
            .with_filter(PivotFilter::new("Item[ItemKey]", [Scalar::Integer(1)]))
            .with_layout(PivotLayout::Tabular)
            .render(&model)
            .unwrap_or_else(|error| panic!("render slicer (row_scan={row_scan}): {error}"));
        assert_eq!(
            table.rows,
            vec![vec![
                Scalar::String("Widget".into()),
                Scalar::Decimal(10.0),
                Scalar::Decimal(10.0),
                Scalar::Decimal(10.0),
                Scalar::Integer(1),
                Scalar::Integer(1),
                Scalar::Integer(1),
                Scalar::Decimal(10.0),
                Scalar::Blank,
                Scalar::Decimal(10.0),
                Scalar::Decimal(10.0),
                Scalar::Decimal(10.0),
            ]],
            "row_scan={row_scan}"
        );
    }
}

#[test]
fn blank_leaf_keeps_orphan_only_membership_when_members_admit_at_different_hops() {
    // "X" admits orphans through Category's BLANK key and "Y" through Product's BLANK key; the
    // BLANK leaf must keep only the orphan amount (60), not the fact joined to the keyed X row.
    let column = |name: &str, data_type: &str| ModelColumn { name: name.into(), data_type: Some(data_type.into()) };
    let build = |ragged: bool| {
        let mut tables = vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![column("ProductKey", "Int64"), column("Amount", "Double")],
                rows: vec![vec![Scalar::Integer(99), Scalar::Integer(60)], vec![Scalar::Integer(1), Scalar::Integer(10)]],
            },
            ModelTable {
                name: "Product".into(),
                columns: vec![column("ProductKey", "Int64"), column("CategoryKey", "Int64")],
                rows: vec![vec![Scalar::Blank, Scalar::Integer(2)], vec![Scalar::Integer(1), Scalar::Integer(1)]],
            },
            ModelTable {
                name: "Category".into(),
                columns: vec![column("CategoryKey", "Int64"), column("Name", "String")],
                rows: vec![
                    vec![Scalar::Blank, Scalar::String("X".into())],
                    vec![Scalar::Integer(1), Scalar::String("X".into())],
                    vec![Scalar::Integer(2), Scalar::String("Y".into())],
                ],
            },
        ];
        if ragged {
            tables.push(ModelTable {
                name: "Ragged".into(),
                columns: vec![column("A", "Int64"), column("B", "Int64")],
                rows: vec![vec![Scalar::Integer(1)]],
            });
        }
        let mut model = DataModel {
            tables,
            relationships: vec![
                Relationship {
                    from_table: "Sales".into(),
                    from_column: "ProductKey".into(),
                    to_table: "Product".into(),
                    to_column: "ProductKey".into(),
                    bidirectional: false,
                    inactive: false,
                },
                Relationship {
                    from_table: "Product".into(),
                    from_column: "CategoryKey".into(),
                    to_table: "Category".into(),
                    to_column: "CategoryKey".into(),
                    bidirectional: false,
                    inactive: false,
                },
            ],
            measures: vec![Measure {
                name: "Total Sales".into(),
                formula: "SUM(Sales[Amount])".into(),
                table: Some("Sales".into()),
                format: None,
                expr: None,
            }],
        };
        model.parse_formulas().expect("model parses");
        model
    };
    for row_scan in [false, true] {
        let model = build(row_scan);
        let table = PivotTable::new("hops", "Total Sales")
            .with_row_fields(vec!["Category[Name]".into()])
            .with_filter(PivotFilter::new("Category[Name]", [Scalar::String("X".into()), Scalar::String("Y".into())]))
            .with_grand_totals(true)
            .with_layout(PivotLayout::Tabular)
            .render(&model)
            .unwrap_or_else(|error| panic!("render (row_scan={row_scan}): {error}"));
        assert_eq!(
            table.rows,
            vec![
                vec![Scalar::Blank, Scalar::Decimal(60.0)],
                vec![Scalar::String("X".into()), Scalar::Decimal(10.0)],
                vec![Scalar::String("Grand Total".into()), Scalar::Decimal(70.0)],
            ],
            "row_scan={row_scan}"
        );
    }
}

#[test]
fn pivot_axes_keep_the_explicit_key_choice_when_a_related_label_has_membership() {
    // Widget row installs a derived ItemKey={1} membership. The column axis on Item[ItemKey]
    // chooses its own key independently: Total is empty when the two disagree, while Cleared
    // (label removed) restores the column axis's explicit key ({Blank} -> 60, {2} -> 20).
    let column = |name: &str, data_type: &str| ModelColumn { name: name.into(), data_type: Some(data_type.into()) };
    let measure =
        |name: &str, formula: &str| Measure { name: name.into(), formula: formula.into(), table: Some("Sales".into()), format: None, expr: None };
    let build = |ragged: bool| {
        let mut tables = vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![column("ItemKey", "Int64"), column("Amount", "Double")],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(10)],
                    vec![Scalar::Integer(2), Scalar::Integer(20)],
                    vec![Scalar::Integer(99), Scalar::Integer(40)],
                    vec![Scalar::Blank, Scalar::Integer(20)],
                ],
            },
            ModelTable {
                name: "Item".into(),
                columns: vec![column("ItemKey", "Int64"), column("Name", "String")],
                rows: vec![
                    vec![Scalar::Blank, Scalar::String("Widget".into())],
                    vec![Scalar::Integer(1), Scalar::String("Widget".into())],
                    vec![Scalar::Integer(2), Scalar::String("Gadget".into())],
                ],
            },
        ];
        if ragged {
            tables.push(ModelTable {
                name: "Ragged".into(),
                columns: vec![column("A", "Int64"), column("B", "Int64")],
                rows: vec![vec![Scalar::Integer(1)]],
            });
        }
        let mut model = DataModel {
            tables,
            relationships: vec![Relationship {
                from_table: "Sales".into(),
                from_column: "ItemKey".into(),
                to_table: "Item".into(),
                to_column: "ItemKey".into(),
                bidirectional: false,
                inactive: false,
            }],
            measures: vec![
                measure("Total Sales", "SUM(Sales[Amount])"),
                measure("Cleared", "CALCULATE(SUM(Sales[Amount]), REMOVEFILTERS(Item[Name]))"),
            ],
        };
        model.parse_formulas().expect("model parses");
        model
    };
    for row_scan in [false, true] {
        let model = build(row_scan);
        let table = PivotTable::new("axes", "Total Sales")
            .with_row_fields(vec!["Item[Name]".into()])
            .with_column_fields(vec!["Item[ItemKey]".into()])
            .with_values(vec!["Total Sales".into(), "Cleared".into()])
            .with_layout(PivotLayout::Tabular)
            .render(&model)
            .unwrap_or_else(|error| panic!("render (row_scan={row_scan}): {error}"));
        assert_eq!(
            table.rows.last().cloned().unwrap_or_default(),
            vec![
                Scalar::String("Widget".into()),
                Scalar::Blank,
                Scalar::Decimal(60.0),
                Scalar::Decimal(10.0),
                Scalar::Decimal(10.0),
                Scalar::Blank,
                Scalar::Decimal(20.0),
            ],
            "row_scan={row_scan}"
        );

        // A multi-value key slicer must be narrowed to the selected column key: Widget x 2 is
        // empty (key 1 vs key 2), and clearing the label restores only the column key {2} (20).
        let model = build(row_scan);
        let table = PivotTable::new("axes", "Total Sales")
            .with_row_fields(vec!["Item[Name]".into()])
            .with_column_fields(vec!["Item[ItemKey]".into()])
            .with_values(vec!["Total Sales".into(), "Cleared".into()])
            .with_filter(PivotFilter::new("Item[ItemKey]", [Scalar::Integer(1), Scalar::Integer(2)]))
            .with_layout(PivotLayout::Tabular)
            .render(&model)
            .unwrap_or_else(|error| panic!("render slicer (row_scan={row_scan}): {error}"));
        assert_eq!(
            table.rows.last().cloned().unwrap_or_default(),
            vec![Scalar::String("Widget".into()), Scalar::Decimal(10.0), Scalar::Decimal(10.0), Scalar::Blank, Scalar::Decimal(20.0),],
            "row_scan={row_scan}"
        );
    }
}

#[test]
fn invalid_fields_are_reported_not_panicked() {
    let unknown_table = PivotTable::new("p", "Total Sales").with_source_table("Missing").render(&model()).expect_err("unknown table");
    assert!(matches!(unknown_table, PivotTableError::UnknownTable(_)), "{unknown_table:?}");

    let unknown_column = sales_pivot().with_row_fields(vec!["Sales[Nope]".into()]).render(&model()).expect_err("unknown column");
    assert!(matches!(unknown_column, PivotTableError::Pivot(_)), "{unknown_column:?}");

    let foreign = sales_pivot().with_row_fields(vec!["Sales[Region]".into(), "Other[Region]".into()]).render(&model()).expect_err("foreign");
    // `Other[Region]` does not bind at all without that table.
    assert!(matches!(foreign, PivotTableError::Pivot(_)), "{foreign:?}");

    let two_tables = DataModel {
        tables: vec![
            model().tables[0].clone(),
            ModelTable { name: "Other".into(), columns: vec![ModelColumn { name: "Region".into(), data_type: None }], rows: Vec::new() },
        ],
        ..model()
    };
    let foreign = sales_pivot().with_row_fields(vec!["Sales[Region]".into(), "Other[Region]".into()]).render(&two_tables).expect_err("foreign");
    assert!(matches!(foreign, PivotTableError::ForeignField { .. }), "{foreign:?}");

    let bad_filter = sales_pivot().with_filter(PivotFilter::new("Sales[Nope]", [text("East")])).render(&model()).expect_err("bad filter");
    assert!(matches!(bad_filter, PivotTableError::Pivot(_)), "{bad_filter:?}");
}

#[test]
fn rendering_is_bounded_by_max_cells() {
    let pivot = sales_pivot().with_row_fields(vec!["Sales[Region]".into()]).with_max_cells(2);
    let error = pivot.render(&model()).expect_err("over budget");
    assert!(matches!(&error, PivotTableError::TooManyCells { limit: 2, .. }), "{error:?}");

    let default_pivot = sales_pivot().with_row_fields(vec!["Sales[Region]".into()]);
    assert_eq!(default_pivot.max_cells, DEFAULT_MAX_CELLS);
    assert!(default_pivot.render(&model()).is_ok());
}

#[test]
fn pivot_cross_is_bounded_by_max_cells() {
    // 1025 distinct values on each axis ask for 1,050,625 cells, over the default budget.
    let rows = (0..1025).map(|index| vec![Scalar::Integer(index), Scalar::Integer(index), Scalar::Integer(1)]).collect::<Vec<_>>();
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Sales".into(),
            columns: vec![
                ModelColumn { name: "RowKey".into(), data_type: Some("Int64".into()) },
                ModelColumn { name: "ColumnKey".into(), data_type: Some("Int64".into()) },
                ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
            ],
            rows,
        }],
        relationships: Vec::new(),
        measures: vec![Measure {
            name: "Total Sales".into(),
            formula: "SUM(Sales[Amount])".into(),
            table: Some("Sales".into()),
            format: None,
            expr: None,
        }],
    };
    model.parse_formulas().expect("model parses");

    let row_fields = pivot_fields(&model, &["Sales[RowKey]".to_string()]).expect("row fields");
    let column_fields = pivot_fields(&model, &["Sales[ColumnKey]".to_string()]).expect("column fields");
    let error = pivot_cross(&model, "Total Sales", &row_fields, &column_fields).expect_err("over the limit");
    let PivotError::Eval(error) = &error else {
        panic!("expected an evaluation error, got {error:?}");
    };
    assert!(error.message.contains("1025 rows x 1025 columns"), "{error}");
    assert!(error.message.contains(&DEFAULT_MAX_CELLS.to_string()), "{error}");

    // Under the budget, the same axes evaluate normally.
    let row_fields = pivot_fields(&model, &["Sales[RowKey]".to_string()]).expect("row fields");
    let narrow = pivot_cross(&model, "Total Sales", &row_fields, &[]).expect("single-axis pivot stays within budget");
    assert_eq!(narrow.rows.len(), 1025);
}

#[test]
fn a_dense_relationship_graph_reports_ambiguity_instead_of_searching_forever() {
    // Fourteen tables with a forward lookup relationship between every pair, plus a table no
    // relationship reaches. Enumerating every simple path to `Nowhere` would take hundreds of
    // thousands of steps, so the path search spends its budget and the field is rejected as
    // ambiguous instead of being bound to a partial (or empty) chain.
    const TABLES: usize = 14;
    let mut tables = (0..TABLES)
        .map(|index| ModelTable {
            name: format!("T{index}"),
            columns: vec![ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) }],
            rows: Vec::new(),
        })
        .collect::<Vec<_>>();
    tables.push(ModelTable {
        name: "Nowhere".into(),
        columns: vec![ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) }],
        rows: Vec::new(),
    });
    let relationships = (0..TABLES)
        .flat_map(|from| {
            ((from + 1)..TABLES).map(move |to| Relationship {
                from_table: format!("T{from}"),
                from_column: "Key".into(),
                to_table: format!("T{to}"),
                to_column: "Key".into(),
                bidirectional: false,
                inactive: false,
            })
        })
        .collect::<Vec<_>>();
    let mut model = DataModel {
        tables,
        relationships,
        measures: vec![Measure { name: "Rows".into(), formula: "COUNTROWS(T0)".into(), table: Some("T0".into()), format: None, expr: None }],
    };
    model.parse_formulas().expect("model parses");

    let error = PivotTable::new("p", "Rows").with_row_fields(vec!["Nowhere[Key]".into()]).render(&model).expect_err("exhausted path search");
    assert!(
        matches!(&error, PivotTableError::AmbiguousFieldPath { field, table, source_table, .. } if field == "Key" && table == "Nowhere" && source_table == "T0"),
        "{error:?}"
    );
}

#[test]
fn pivot_cross_passes_the_leaf_grouping_scope_to_isinscope() {
    let mut model = model();
    model.measures.push(Measure {
        name: "Region In Scope".into(),
        formula: "IF(ISINSCOPE(Sales[Region]), 1, 0)".into(),
        table: Some("Sales".into()),
        format: None,
        expr: None,
    });
    model.measures.push(Measure {
        name: "Category In Scope".into(),
        formula: "IF(ISINSCOPE(Sales[Category]), 1, 0)".into(),
        table: Some("Sales".into()),
        format: None,
        expr: None,
    });
    model.parse_formulas().expect("model parses");
    let rows = pivot_fields(&model, &["Sales[Region]".into()]).expect("row fields");
    let columns = pivot_fields(&model, &["Sales[Category]".into()]).expect("column fields");
    let expected = vec![
        vec![Scalar::Blank, Scalar::Integer(1), Scalar::Blank],
        vec![text("East"), Scalar::Integer(1), Scalar::Integer(1)],
        vec![text("West"), Scalar::Blank, Scalar::Integer(1)],
    ];
    let table = pivot_cross(&model, "Region In Scope", &rows, &columns).expect("pivot");
    assert_eq!(table.rows, expected);
    let categories = pivot_cross(&model, "Category In Scope", &rows, &columns).expect("pivot");
    assert_eq!(categories.rows, expected);

    // With no row fields, the column field is the entire grouping scope; Region is out of scope.
    let no_rows = pivot_cross(&model, "Region In Scope", &[], &columns).expect("pivot");
    assert_eq!(no_rows.rows, vec![vec![Scalar::Integer(0), Scalar::Integer(0)]], "{:?}", no_rows.rows);
}

#[test]
fn pivot_cross_preserves_error_text_that_mentions_the_memory_budget() {
    let mut model = model();
    model.measures.push(Measure {
        name: "Budget Error".into(),
        formula: "ERROR(\"my own memory budget message\")".into(),
        table: Some("Sales".into()),
        format: None,
        expr: None,
    });
    model.parse_formulas().expect("model parses");
    let rows = pivot_fields(&model, &["Sales[Region]".into()]).expect("row fields");
    let error = pivot_cross(&model, "Budget Error", &rows, &[]).expect_err("ERROR propagates");
    let PivotError::Eval(error) = error else { panic!("expected an evaluation error, got {error:?}") };
    assert_eq!(error.message, "my own memory budget message");
}

#[test]
fn pivot_cross_preserves_a_handled_intrinsic_path_budget_failure() {
    // Two 1,000,001-ID hierarchies cannot fit together in the 2,000,000-ID scratch budget even on
    // a fresh evaluation; the formula handles that intrinsic refusal with IFERROR.
    let rows: Vec<Vec<Scalar>> = (0..=1_000_000)
        .map(|id| vec![Scalar::Integer(id), Scalar::Blank, Scalar::Blank, Scalar::Blank, Scalar::Blank, Scalar::Blank, Scalar::Blank])
        .collect();
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Node".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "P1".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "P2".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "P3".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "P4".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "P5".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "P6".into(), data_type: Some("Int64".into()) },
                ],
                rows,
            },
            ModelTable {
                name: "S".into(),
                columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                rows: (1..=6).map(|key| vec![Scalar::Integer(key)]).collect(),
            },
        ],
        relationships: Vec::new(),
        measures: vec![
            Measure {
                name: "Handled Path".into(),
                formula: "IFERROR(SUMX(CALCULATETABLE(Node, Node[Id] = 0), LEN(PATH(Node[Id], Node[P1])) + LEN(PATH(Node[Id], Node[P2]))), 0)".into(),
                table: Some("Node".into()),
                format: None,
                expr: None,
            },
            Measure {
                name: "Lazy Path".into(),
                formula: "IFERROR(SUMX(CALCULATETABLE(Node, Node[Id] = 0), IF(SELECTEDVALUE(S[K]) = 1, LEN(PATH(Node[Id], Node[P1])), 0) + LEN(PATH(Node[Id], Node[P2]))), -1)".into(),
                table: Some("S".into()),
                format: None,
                expr: None,
            },
            Measure {
                name: "P2 Only".into(),
                formula: "SUMX(CALCULATETABLE(Node, Node[Id] = 0), 0 + LEN(PATH(Node[Id], Node[P2])))".into(),
                table: Some("Node".into()),
                format: None,
                expr: None,
            },
            Measure {
                name: "Order Path".into(),
                formula: "SUMX(CALCULATETABLE(Node, Node[Id] = 0), IF(SELECTEDVALUE(S[K]) = 1, IFERROR(IFERROR(LEN(PATH(Node[Id], Node[P1])), 11) + LEN(PATH(Node[Id], Node[P2])), 111), IFERROR(IFERROR(LEN(PATH(Node[Id], Node[P2])), 22) + LEN(PATH(Node[Id], Node[P1])), 222)))".into(),
                table: Some("S".into()),
                format: None,
                expr: None,
            },
            Measure {
                name: "Handled P3P4".into(),
                formula: "IFERROR(SUMX(CALCULATETABLE(Node, Node[Id] = 0), LEN(PATH(Node[Id], Node[P3])) + LEN(PATH(Node[Id], Node[P4]))), 0)".into(),
                table: Some("S".into()),
                format: None,
                expr: None,
            },
            Measure {
                name: "Handled P5P6".into(),
                formula: "IFERROR(SUMX(CALCULATETABLE(Node, Node[Id] = 0), LEN(PATH(Node[Id], Node[P5])) + LEN(PATH(Node[Id], Node[P6]))), 0)".into(),
                table: Some("S".into()),
                format: None,
                expr: None,
            },
        ],
    };
    model.parse_formulas().expect("model parses");
    let table = pivot_cross(&model, "Handled Path", &[], &[]).expect("the handled fallback is preserved");
    assert_eq!(table.rows, vec![vec![Scalar::Integer(0)]]);

    let expected = pivot_cross(&model, "P2 Only", &[], &[]).expect("fresh P2-only sum");
    let expected_value = expected.rows[0][0].clone();
    // K=1 uses P1 then refuses P2 and returns -1; K=2..6 request only P2, which must be retried
    // on fresh scratch once and then reused without spending another retry per group.
    let rows = pivot_fields(&model, &["S[K]".into()]).expect("row fields");
    let lazy = pivot_cross(&model, "Lazy Path", &rows, &[]).expect("lazy branch retries");
    assert_eq!(lazy.rows.len(), 6);
    assert_eq!(lazy.rows[0], vec![Scalar::Integer(1), Scalar::Integer(-1)]);
    for (index, row) in lazy.rows.iter().enumerate().skip(1) {
        assert_eq!(row[0], Scalar::Integer(index as i64 + 1));
        assert_eq!(row[1], expected_value, "group K={} recovers the P2-only sum", index + 1);
    }

    // The first group admits P1 then refuses P2; the second requests P2 first and P1 second with
    // distinct fallbacks, so the saved refusal must not be reused for the reversed order.
    let ordered = pivot_cross(&model, "Order Path", &rows, &[]).expect("evaluation order is validated");
    assert_eq!(ordered.rows[0], vec![Scalar::Integer(1), Scalar::Decimal(111.0)]);
    for (index, row) in ordered.rows.iter().enumerate().skip(1) {
        assert_eq!(row[0], Scalar::Integer(index as i64 + 1));
        assert_eq!(row[1], Scalar::Decimal(222.0), "group K={} retries in its own evaluation order", index + 1);
    }

    // Two measures with distinct large handled refusals keep competing for parked scratch; once
    // the reconstruction budget is spent, PATH refuses before construction and IFERROR returns
    // the completed fallback for every later cell instead of aborting the render.
    let two_measures = PivotTable::new("two measures", "Handled P3P4")
        .with_row_fields(vec!["S[K]".into()])
        .with_values(vec!["Handled P3P4".into(), "Handled P5P6".into()])
        .with_layout(PivotLayout::Tabular)
        .render(&model)
        .expect("both handled measures render through the reconstruction bound");
    assert_eq!(two_measures.rows.len(), 6);
    for (index, row) in two_measures.rows.iter().enumerate() {
        assert_eq!(row, &[Scalar::Integer(index as i64 + 1), Scalar::Integer(0), Scalar::Integer(0)]);
    }
}

#[test]
fn pivot_cross_keeps_serving_one_oversized_acyclic_hierarchy_next_to_a_handled_refusal() {
    // P1 is the one oversized (documented first-map exception) acyclic hierarchy; P2 is refused by
    // the scratch budget and handled by IFERROR, whose fallback reads the real P1 path. Rebuilding
    // P1's empty cycle set on later cells must not spend the render's retry budget.
    let rows: Vec<Vec<Scalar>> = (0..=2_000_000).map(|id| vec![Scalar::Integer(id), Scalar::Blank, Scalar::Blank]).collect();
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Node".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "P1".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "P2".into(), data_type: Some("Int64".into()) },
                ],
                rows,
            },
            ModelTable {
                name: "S".into(),
                columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                rows: (1..=8).map(|key| vec![Scalar::Integer(key)]).collect(),
            },
        ],
        relationships: Vec::new(),
        measures: vec![Measure {
            name: "Oversized Handled".into(),
            formula: "IFERROR(SUMX(CALCULATETABLE(Node, Node[Id] = 0), LEN(PATH(Node[Id], Node[P1])) + LEN(PATH(Node[Id], Node[P2]))), SUMX(CALCULATETABLE(Node, Node[Id] = 0), LEN(PATH(Node[Id], Node[P1]))))".into(),
            table: Some("S".into()),
            format: None,
            expr: None,
        }],
    };
    model.parse_formulas().expect("model parses");
    let rows = pivot_fields(&model, &["S[K]".into()]).expect("row fields");
    let table = pivot_cross(&model, "Oversized Handled", &rows, &[]).expect("every cell returns the real path");
    assert_eq!(table.rows.len(), 8);
    for (index, row) in table.rows.iter().enumerate() {
        assert_eq!(row, &[Scalar::Integer(index as i64 + 1), Scalar::Decimal(1.0)], "cell K={}", index + 1);
    }
}

#[test]
fn pivot_cross_returns_blank_for_absent_combinations() {
    // Source tuples (East, A) and (West, B): the crossed (East, B) and (West, A) cells do not exist.
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Sales".into(),
            columns: vec![
                ModelColumn { name: "RowKey".into(), data_type: Some("String".into()) },
                ModelColumn { name: "ColumnKey".into(), data_type: Some("String".into()) },
            ],
            rows: vec![vec![text("East"), text("A")], vec![text("West"), text("B")]],
        }],
        relationships: Vec::new(),
        measures: vec![Measure { name: "One".into(), formula: "1".into(), table: Some("Sales".into()), format: None, expr: None }],
    };
    model.parse_formulas().expect("model parses");
    let rows = pivot_fields(&model, &["Sales[RowKey]".into()]).expect("row fields");
    let columns = pivot_fields(&model, &["Sales[ColumnKey]".into()]).expect("column fields");
    let table = pivot_cross(&model, "One", &rows, &columns).expect("pivot");
    assert_eq!(
        table.rows,
        vec![vec![text("East"), Scalar::Integer(1), Scalar::Blank], vec![text("West"), Scalar::Blank, Scalar::Integer(1)]],
        "a crossed cell the source never held stays BLANK"
    );
}

#[test]
fn firstnonblank_keeps_the_cell_membership_filter_after_its_candidate_loop() {
    let column = |name: &str, data_type: &str| ModelColumn { name: name.into(), data_type: Some(data_type.into()) };
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![column("ItemKey", "Int64"), column("Amount", "Double")],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(10)],
                    vec![Scalar::Integer(99), Scalar::Integer(40)],
                    vec![Scalar::Blank, Scalar::Integer(20)],
                ],
            },
            ModelTable {
                name: "Item".into(),
                columns: vec![column("ItemKey", "Int64"), column("Name", "String")],
                rows: vec![vec![Scalar::Blank, Scalar::String("Widget".into())], vec![Scalar::Integer(1), Scalar::String("Widget".into())]],
            },
        ],
        relationships: vec![Relationship {
            from_table: "Sales".into(),
            from_column: "ItemKey".into(),
            to_table: "Item".into(),
            to_column: "ItemKey".into(),
            bidirectional: false,
            inactive: false,
        }],
        measures: vec![Measure {
            name: "Nonblank".into(),
            formula: "0 * LEN(FIRSTNONBLANK(Item[Name], 1)) + SUM(Sales[Amount])".into(),
            table: Some("Sales".into()),
            format: None,
            expr: None,
        }],
    };
    model.parse_formulas().expect("model parses");
    let table = PivotTable::new("nonblank", "Nonblank")
        .with_row_fields(vec!["Item[Name]".into()])
        .with_filter(PivotFilter::new("Item[Name]", [Scalar::String("Widget".into())]))
        .with_grand_totals(true)
        .with_layout(PivotLayout::Tabular)
        .render(&model)
        .expect("render");
    assert_eq!(
        table.rows,
        vec![
            vec![Scalar::Blank, Scalar::Decimal(60.0)],
            vec![Scalar::String("Widget".into()), Scalar::Decimal(10.0)],
            vec![Scalar::String("Grand Total".into()), Scalar::Decimal(70.0)],
        ]
    );
}

#[test]
fn intermediate_blank_key_does_not_leak_orphans_into_a_nonblank_hop_label() {
    let column = |name: &str, data_type: &str| ModelColumn { name: name.into(), data_type: Some(data_type.into()) };
    let relationship = |from: &str, from_column: &str, to: &str, to_column: &str| Relationship {
        from_table: from.into(),
        from_column: from_column.into(),
        to_table: to.into(),
        to_column: to_column.into(),
        bidirectional: false,
        inactive: false,
    };
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![column("ProductKey", "Int64"), column("Amount", "Double")],
                rows: vec![vec![Scalar::Integer(99), Scalar::Integer(60)], vec![Scalar::Integer(1), Scalar::Integer(10)]],
            },
            ModelTable {
                name: "Product".into(),
                columns: vec![column("ProductKey", "Int64"), column("CategoryKey", "Int64")],
                rows: vec![vec![Scalar::Blank, Scalar::Integer(2)], vec![Scalar::Integer(1), Scalar::Integer(1)]],
            },
            ModelTable {
                name: "Category".into(),
                columns: vec![column("CategoryKey", "Int64"), column("Name", "String")],
                rows: vec![vec![Scalar::Integer(1), Scalar::String("X".into())], vec![Scalar::Integer(2), Scalar::String("X".into())]],
            },
        ],
        relationships: vec![
            relationship("Sales", "ProductKey", "Product", "ProductKey"),
            relationship("Product", "CategoryKey", "Category", "CategoryKey"),
        ],
        measures: vec![Measure {
            name: "Total Sales".into(),
            formula: "SUM(Sales[Amount])".into(),
            table: Some("Sales".into()),
            format: None,
            expr: None,
        }],
    };
    model.parse_formulas().expect("model parses");
    let table = PivotTable::new("hop", "Total Sales")
        .with_row_fields(vec!["Category[Name]".into()])
        .with_grand_totals(true)
        .with_layout(PivotLayout::Tabular)
        .render(&model)
        .expect("render");
    assert_eq!(
        table.rows,
        vec![
            vec![Scalar::Blank, Scalar::Decimal(60.0)],
            vec![Scalar::String("X".into()), Scalar::Decimal(10.0)],
            vec![Scalar::String("Grand Total".into()), Scalar::Decimal(70.0)],
        ]
    );
}

#[test]
fn multi_hop_label_keeps_the_last_hop_dimension_membership() {
    let column = |name: &str, data_type: &str| ModelColumn { name: name.into(), data_type: Some(data_type.into()) };
    let relationship = |from: &str, from_column: &str, to: &str, to_column: &str| Relationship {
        from_table: from.into(),
        from_column: from_column.into(),
        to_table: to.into(),
        to_column: to_column.into(),
        bidirectional: false,
        inactive: false,
    };
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![column("ProductKey", "Int64"), column("Amount", "Double")],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(10)]],
            },
            ModelTable {
                name: "Product".into(),
                columns: vec![column("ProductKey", "Int64"), column("CategoryKey", "Int64")],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(1)]],
            },
            ModelTable {
                name: "Category".into(),
                columns: vec![column("CategoryKey", "Int64"), column("Name", "String")],
                rows: vec![vec![Scalar::Blank, Scalar::String("X".into())], vec![Scalar::Integer(1), Scalar::String("X".into())]],
            },
        ],
        relationships: vec![
            relationship("Sales", "ProductKey", "Product", "ProductKey"),
            relationship("Product", "CategoryKey", "Category", "CategoryKey"),
        ],
        measures: vec![
            Measure { name: "Total Sales".into(), formula: "SUM(Sales[Amount])".into(), table: Some("Sales".into()), format: None, expr: None },
            Measure { name: "Categories".into(), formula: "COUNTROWS(Category)".into(), table: Some("Sales".into()), format: None, expr: None },
        ],
    };
    model.parse_formulas().expect("model parses");
    let table = PivotTable::new("hop", "Total Sales")
        .with_row_fields(vec!["Category[Name]".into()])
        .with_values(vec!["Total Sales".into(), "Categories".into()])
        .with_layout(PivotLayout::Tabular)
        .render(&model)
        .expect("render");
    assert_eq!(
        table.rows,
        vec![vec![Scalar::String("X".into()), Scalar::Decimal(10.0), Scalar::Integer(1)]],
        "the multi-hop X cell keeps the last-hop CategoryKey={{1}} membership: {:?}",
        table.rows
    );
}

#[test]
fn crossfilter_disables_the_derived_source_membership() {
    // "X" is reached through Category key 2 (the intermediate BLANK-key Product row) and key 1:
    // the source-side membership Sales[ProductKey]={1} keeps the orphan 60 out of the X cell.
    // `CROSSFILTER(Sales[ProductKey], Product[ProductKey], NONE)` turns that path off, so the
    // derived restriction must give way to the unrestricted total (70) instead of answering 10.
    let column = |name: &str, data_type: &str| ModelColumn { name: name.into(), data_type: Some(data_type.into()) };
    let relationship = |from: &str, from_column: &str, to: &str, to_column: &str| Relationship {
        from_table: from.into(),
        from_column: from_column.into(),
        to_table: to.into(),
        to_column: to_column.into(),
        bidirectional: false,
        inactive: false,
    };
    let build = |ragged: bool| {
        let mut tables = vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![column("ProductKey", "Int64"), column("Amount", "Double")],
                rows: vec![vec![Scalar::Integer(99), Scalar::Integer(60)], vec![Scalar::Integer(1), Scalar::Integer(10)]],
            },
            ModelTable {
                name: "Product".into(),
                columns: vec![column("ProductKey", "Int64"), column("CategoryKey", "Int64")],
                rows: vec![vec![Scalar::Blank, Scalar::Integer(2)], vec![Scalar::Integer(1), Scalar::Integer(1)]],
            },
            ModelTable {
                name: "Category".into(),
                columns: vec![column("CategoryKey", "Int64"), column("Name", "String")],
                rows: vec![vec![Scalar::Integer(1), Scalar::String("X".into())], vec![Scalar::Integer(2), Scalar::String("X".into())]],
            },
        ];
        if ragged {
            tables.push(ModelTable {
                name: "Ragged".into(),
                columns: vec![column("A", "Int64"), column("B", "Int64")],
                rows: vec![vec![Scalar::Integer(1)]],
            });
        }
        let measure =
            |name: &str, formula: &str| Measure { name: name.into(), formula: formula.into(), table: Some("Sales".into()), format: None, expr: None };
        let mut model = DataModel {
            tables,
            relationships: vec![
                relationship("Sales", "ProductKey", "Product", "ProductKey"),
                relationship("Product", "CategoryKey", "Category", "CategoryKey"),
            ],
            measures: vec![
                measure("Total Sales", "SUM(Sales[Amount])"),
                measure("NoFlow", "CALCULATE(SUM(Sales[Amount]), CROSSFILTER(Sales[ProductKey], Product[ProductKey], NONE))"),
                // The inner `ONE` turns the path on again, so the derived membership the outer
                // `NONE` suspended is restored and the cell keeps its own rows.
                measure(
                    "Restored",
                    "CALCULATE(CALCULATE(SUM(Sales[Amount]), CROSSFILTER(Sales[ProductKey], Product[ProductKey], ONE)), CROSSFILTER(Sales[ProductKey], Product[ProductKey], NONE))",
                ),
            ],
        };
        model.parse_formulas().expect("model parses");
        model
    };
    for row_scan in [false, true] {
        let model = build(row_scan);
        let table = PivotTable::new("hop", "Total Sales")
            .with_row_fields(vec!["Category[Name]".into()])
            .with_values(vec!["Total Sales".to_string(), "NoFlow".to_string(), "Restored".to_string()])
            .with_grand_totals(true)
            .with_layout(PivotLayout::Tabular)
            .render(&model)
            .unwrap_or_else(|error| panic!("render (row_scan={row_scan}): {error}"));
        assert_eq!(
            table.rows,
            vec![
                vec![Scalar::Blank, Scalar::Decimal(60.0), Scalar::Decimal(70.0), Scalar::Decimal(60.0)],
                vec![Scalar::String("X".into()), Scalar::Decimal(10.0), Scalar::Decimal(70.0), Scalar::Decimal(10.0)],
                vec![Scalar::String("Grand Total".into()), Scalar::Decimal(70.0), Scalar::Decimal(70.0), Scalar::Decimal(70.0)],
            ],
            "row_scan={row_scan}"
        );
    }
}

#[test]
fn another_columns_slicer_preserves_the_orphan_blank_leaf_membership() {
    // The slicer is on Item[Color], not on the grouped Item[Name]. Color="Red" selects the
    // physical BLANK-key row ("Unknown", "Red"), which admits the orphan fact 60, yet the cell's
    // own Name=BLANK filter excluded that row and returned an empty BLANK leaf. The leaf is now
    // narrowed to the orphan-admitting member ("Unknown") so the BLANK cell keeps 60 and the
    // grand total stays 70.
    let column = |name: &str, data_type: &str| ModelColumn { name: name.into(), data_type: Some(data_type.into()) };
    let build = |ragged: bool| {
        let mut tables = vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![column("Key", "Int64"), column("Amount", "Double")],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(10)], vec![Scalar::Integer(99), Scalar::Integer(60)]],
            },
            ModelTable {
                name: "Item".into(),
                columns: vec![column("Key", "Int64"), column("Name", "String"), column("Color", "String")],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::String("Widget".into()), Scalar::String("Red".into())],
                    vec![Scalar::Blank, Scalar::String("Unknown".into()), Scalar::String("Red".into())],
                ],
            },
        ];
        if ragged {
            tables.push(ModelTable {
                name: "Ragged".into(),
                columns: vec![column("A", "Int64"), column("B", "Int64")],
                rows: vec![vec![Scalar::Integer(1)]],
            });
        }
        let mut model = DataModel {
            tables,
            relationships: vec![Relationship {
                from_table: "Sales".into(),
                from_column: "Key".into(),
                to_table: "Item".into(),
                to_column: "Key".into(),
                bidirectional: false,
                inactive: false,
            }],
            measures: vec![Measure {
                name: "Total Sales".into(),
                formula: "SUM(Sales[Amount])".into(),
                table: Some("Sales".into()),
                format: None,
                expr: None,
            }],
        };
        model.parse_formulas().expect("model parses");
        model
    };
    for row_scan in [false, true] {
        let model = build(row_scan);
        let table = PivotTable::new("orphan", "Total Sales")
            .with_row_fields(vec!["Item[Name]".into()])
            .with_filter(PivotFilter::new("Item[Color]", [Scalar::String("Red".into())]))
            .with_grand_totals(true)
            .with_layout(PivotLayout::Tabular)
            .render(&model)
            .unwrap_or_else(|error| panic!("render (row_scan={row_scan}): {error}"));
        assert_eq!(
            table.rows,
            vec![
                vec![Scalar::Blank, Scalar::Decimal(60.0)],
                vec![Scalar::String("Widget".into()), Scalar::Decimal(10.0)],
                vec![Scalar::String("Grand Total".into()), Scalar::Decimal(70.0)],
            ],
            "row_scan={row_scan}"
        );
    }
}

#[test]
fn another_columns_slicer_keeps_a_blank_label_row_in_the_blank_leaf() {
    // The keyed row (2, BLANK, "Red") carries a blank label: the Color=Red slicer leaves it
    // visible, so the BLANK leaf keeps it and the fact that joins it (20).
    let column = |name: &str, data_type: &str| ModelColumn { name: name.into(), data_type: Some(data_type.into()) };
    let build = |ragged: bool| {
        let mut tables = vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![column("Key", "Int64"), column("Amount", "Double")],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(10)], vec![Scalar::Integer(2), Scalar::Integer(20)]],
            },
            ModelTable {
                name: "Item".into(),
                columns: vec![column("Key", "Int64"), column("Name", "String"), column("Color", "String")],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::String("Widget".into()), Scalar::String("Red".into())],
                    vec![Scalar::Integer(2), Scalar::Blank, Scalar::String("Red".into())],
                ],
            },
        ];
        if ragged {
            tables.push(ModelTable {
                name: "Ragged".into(),
                columns: vec![column("A", "Int64"), column("B", "Int64")],
                rows: vec![vec![Scalar::Integer(1)]],
            });
        }
        let mut model = DataModel {
            tables,
            relationships: vec![Relationship {
                from_table: "Sales".into(),
                from_column: "Key".into(),
                to_table: "Item".into(),
                to_column: "Key".into(),
                bidirectional: false,
                inactive: false,
            }],
            measures: vec![Measure {
                name: "Total Sales".into(),
                formula: "SUM(Sales[Amount])".into(),
                table: Some("Sales".into()),
                format: None,
                expr: None,
            }],
        };
        model.parse_formulas().expect("model parses");
        model
    };
    for row_scan in [false, true] {
        let model = build(row_scan);
        let table = PivotTable::new("blank-label", "Total Sales")
            .with_row_fields(vec!["Item[Name]".into()])
            .with_filter(PivotFilter::new("Item[Color]", [Scalar::String("Red".into())]))
            .with_grand_totals(true)
            .with_layout(PivotLayout::Tabular)
            .render(&model)
            .unwrap_or_else(|error| panic!("render (row_scan={row_scan}): {error}"));
        assert_eq!(
            table.rows,
            vec![
                vec![Scalar::Blank, Scalar::Decimal(20.0)],
                vec![Scalar::String("Widget".into()), Scalar::Decimal(10.0)],
                vec![Scalar::String("Grand Total".into()), Scalar::Decimal(30.0)],
            ],
            "row_scan={row_scan}"
        );
    }
}

#[test]
fn pivot_measures_do_not_inherit_another_measures_active_path_scratch() {
    let rows: Vec<Vec<Scalar>> = (0..=1_000_000).map(|id| vec![Scalar::Integer(id), Scalar::Blank, Scalar::Blank]).collect();
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Node".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "P1".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "P2".into(), data_type: Some("Int64".into()) },
                ],
                rows,
            },
            ModelTable {
                name: "S".into(),
                columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
            },
        ],
        relationships: Vec::new(),
        measures: vec![
            Measure {
                name: "P2 First".into(),
                formula: "SUMX(CALCULATETABLE(Node, Node[Id] = 0), 0 + LEN(PATH(Node[Id], Node[P2])))".into(),
                table: Some("Node".into()),
                format: None,
                expr: None,
            },
            Measure {
                name: "P1 First".into(),
                formula: "SUMX(CALCULATETABLE(Node, Node[Id] = 0), 0 + LEN(PATH(Node[Id], Node[P1])))".into(),
                table: Some("Node".into()),
                format: None,
                expr: None,
            },
        ],
    };
    model.parse_formulas().expect("model parses");
    let expected_p2 = pivot_cross(&model, "P2 First", &[], &[]).expect("P2 alone").rows[0][0].clone();
    let expected_p1 = pivot_cross(&model, "P1 First", &[], &[]).expect("P1 alone").rows[0][0].clone();
    let rendered = PivotTable::new("two paths", "P2 First")
        .with_source_table("S")
        .with_row_fields(vec!["S[K]".into()])
        .with_values(vec!["P2 First".into(), "P1 First".into()])
        .with_layout(PivotLayout::Tabular)
        .render(&model)
        .expect("each measure starts from clean scratch");
    assert_eq!(
        rendered.rows,
        vec![vec![Scalar::Integer(1), expected_p2.clone(), expected_p1.clone()], vec![Scalar::Integer(2), expected_p2, expected_p1],]
    );
}

#[test]
fn blank_leaf_preparation_checks_the_whole_context() {
    // The Name slicer selects the BLANK member, so the virtual BLANK group would normally answer
    // directly. The Color slicer rejects the virtual all-BLANK row, so the BLANK leaf has to be
    // prepared from the physical BLANK-key Item row the Color slicer admits.
    let column = |name: &str, data_type: &str| ModelColumn { name: name.into(), data_type: Some(data_type.into()) };
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![column("Key", "Int64"), column("Amount", "Double")],
                rows: vec![vec![Scalar::Integer(99), Scalar::Integer(60)], vec![Scalar::Integer(1), Scalar::Integer(10)]],
            },
            ModelTable {
                name: "Item".into(),
                columns: vec![column("Key", "Int64"), column("Name", "String"), column("Color", "String")],
                rows: vec![
                    vec![Scalar::Blank, Scalar::String("Widget".into()), Scalar::String("Red".into())],
                    vec![Scalar::Integer(1), Scalar::String("Widget".into()), Scalar::String("Red".into())],
                ],
            },
        ],
        relationships: vec![Relationship {
            from_table: "Sales".into(),
            from_column: "Key".into(),
            to_table: "Item".into(),
            to_column: "Key".into(),
            bidirectional: false,
            inactive: false,
        }],
        measures: vec![Measure {
            name: "Total Sales".into(),
            formula: "SUM(Sales[Amount])".into(),
            table: Some("Sales".into()),
            format: None,
            expr: None,
        }],
    };
    model.parse_formulas().expect("model parses");
    let table = PivotTable::new("blank leaf", "Total Sales")
        .with_row_fields(vec!["Item[Name]".into()])
        .with_filter(PivotFilter::new("Item[Name]", [Scalar::String("Widget".into()), Scalar::Blank]))
        .with_filter(PivotFilter::new("Item[Color]", [Scalar::String("Red".into())]))
        .with_grand_totals(true)
        .with_layout(PivotLayout::Tabular)
        .render(&model)
        .expect("render");
    assert_eq!(
        table.rows,
        vec![
            vec![Scalar::Blank, Scalar::Decimal(60.0)],
            vec![Scalar::String("Widget".into()), Scalar::Decimal(10.0)],
            vec![Scalar::String("Grand Total".into()), Scalar::Decimal(70.0)],
        ]
    );
}

#[test]
fn an_intermediate_table_slicer_keeps_orphans_in_the_blank_row() {
    // Row field Category[Name] (Sales -> Product -> Category) with a Product[Color] slicer. A Red
    // product's CategoryKey matches no Category row, and no table has a BLANK key. The field's own
    // table has no slicer, so its virtual all-BLANK row admits the orphan into the BLANK row even
    // though the intermediate Product slicer lacks BLANK.
    let column = |name: &str, data_type: &str| ModelColumn { name: name.into(), data_type: Some(data_type.into()) };
    let relationship = |from: &str, from_column: &str, to: &str, to_column: &str| Relationship {
        from_table: from.into(),
        from_column: from_column.into(),
        to_table: to.into(),
        to_column: to_column.into(),
        bidirectional: false,
        inactive: false,
    };
    let build = |ragged: bool| {
        let mut tables = vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![column("ProductKey", "Int64"), column("Amount", "Double")],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(60)], vec![Scalar::Integer(2), Scalar::Integer(10)]],
            },
            ModelTable {
                name: "Product".into(),
                columns: vec![column("Key", "Int64"), column("CategoryKey", "Int64"), column("Color", "String")],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(99), Scalar::String("Red".into())],
                    vec![Scalar::Integer(2), Scalar::Integer(1), Scalar::String("Red".into())],
                ],
            },
            ModelTable {
                name: "Category".into(),
                columns: vec![column("Key", "Int64"), column("Name", "String")],
                rows: vec![vec![Scalar::Integer(1), Scalar::String("X".into())], vec![Scalar::Integer(2), Scalar::String("Y".into())]],
            },
        ];
        if ragged {
            tables.push(ModelTable {
                name: "Ragged".into(),
                columns: vec![column("A", "Int64"), column("B", "Int64")],
                rows: vec![vec![Scalar::Integer(1)]],
            });
        }
        let mut model = DataModel {
            tables,
            relationships: vec![relationship("Sales", "ProductKey", "Product", "Key"), relationship("Product", "CategoryKey", "Category", "Key")],
            measures: vec![Measure {
                name: "Total Sales".into(),
                formula: "SUM(Sales[Amount])".into(),
                table: Some("Sales".into()),
                format: None,
                expr: None,
            }],
        };
        model.parse_formulas().expect("model parses");
        model
    };
    for row_scan in [false, true] {
        let model = build(row_scan);
        let table = PivotTable::new("blank leaf", "Total Sales")
            .with_row_fields(vec!["Category[Name]".into()])
            .with_filter(PivotFilter::new("Product[Color]", [Scalar::String("Red".into())]))
            .with_grand_totals(true)
            .with_layout(PivotLayout::Tabular)
            .render(&model)
            .unwrap_or_else(|error| panic!("render (row_scan={row_scan}): {error}"));
        assert_eq!(
            table.rows,
            vec![
                vec![Scalar::Blank, Scalar::Decimal(60.0)],
                vec![Scalar::String("X".into()), Scalar::Decimal(10.0)],
                vec![Scalar::String("Grand Total".into()), Scalar::Decimal(70.0)],
            ],
            "row_scan={row_scan}"
        );
    }
}

#[test]
fn blank_leaf_preparation_considers_intermediate_table_slicers() {
    // The grouped field lies on Category; the Product slicer admits orphan Sales key 99 through the
    // physical BLANK-key Product row, so the BLANK leaf must be prepared from the hop path too.
    let column = |name: &str, data_type: &str| ModelColumn { name: name.into(), data_type: Some(data_type.into()) };
    let relationship = |from: &str, from_column: &str, to: &str, to_column: &str| Relationship {
        from_table: from.into(),
        from_column: from_column.into(),
        to_table: to.into(),
        to_column: to_column.into(),
        bidirectional: false,
        inactive: false,
    };
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![column("ProductKey", "Int64"), column("Amount", "Double")],
                rows: vec![vec![Scalar::Integer(99), Scalar::Integer(60)], vec![Scalar::Integer(1), Scalar::Integer(10)]],
            },
            ModelTable {
                name: "Product".into(),
                columns: vec![column("Key", "Int64"), column("CategoryKey", "Int64"), column("Color", "String")],
                rows: vec![
                    vec![Scalar::Blank, Scalar::Integer(2), Scalar::String("Red".into())],
                    vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::String("Red".into())],
                ],
            },
            ModelTable {
                name: "Category".into(),
                columns: vec![column("Key", "Int64"), column("Name", "String")],
                rows: vec![vec![Scalar::Integer(1), Scalar::String("X".into())], vec![Scalar::Integer(2), Scalar::String("Y".into())]],
            },
        ],
        relationships: vec![relationship("Sales", "ProductKey", "Product", "Key"), relationship("Product", "CategoryKey", "Category", "Key")],
        measures: vec![Measure {
            name: "Total Sales".into(),
            formula: "SUM(Sales[Amount])".into(),
            table: Some("Sales".into()),
            format: None,
            expr: None,
        }],
    };
    model.parse_formulas().expect("model parses");
    let table = PivotTable::new("blank leaf", "Total Sales")
        .with_row_fields(vec!["Category[Name]".into()])
        .with_filter(PivotFilter::new("Product[Color]", [Scalar::String("Red".into())]))
        .with_grand_totals(true)
        .with_layout(PivotLayout::Tabular)
        .render(&model)
        .expect("render");
    assert_eq!(
        table.rows,
        vec![
            vec![Scalar::Blank, Scalar::Decimal(60.0)],
            vec![Scalar::String("X".into()), Scalar::Decimal(10.0)],
            vec![Scalar::String("Grand Total".into()), Scalar::Decimal(70.0)],
        ]
    );
}

#[test]
fn blank_leaf_excludes_keyed_dimension_rows_from_dimension_measures() {
    // "Widget" names both the physical BLANK-key row and the keyed row 1: the BLANK leaf must
    // keep only the BLANK-key Item row, so a dimension measure does not count the keyed row the
    // Widget leaf owns.
    let column = |name: &str, data_type: &str| ModelColumn { name: name.into(), data_type: Some(data_type.into()) };
    let measure = |name: &str, formula: &str, table: &str| Measure {
        name: name.into(),
        formula: formula.into(),
        table: Some(table.into()),
        format: None,
        expr: None,
    };
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![column("ItemKey", "Int64"), column("Amount", "Double")],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(10)],
                    vec![Scalar::Integer(2), Scalar::Integer(20)],
                    vec![Scalar::Integer(99), Scalar::Integer(40)],
                    vec![Scalar::Blank, Scalar::Integer(20)],
                ],
            },
            ModelTable {
                name: "Item".into(),
                columns: vec![column("ItemKey", "Int64"), column("Name", "String")],
                rows: vec![
                    vec![Scalar::Blank, Scalar::String("Widget".into())],
                    vec![Scalar::Integer(1), Scalar::String("Widget".into())],
                    vec![Scalar::Integer(2), Scalar::String("Gadget".into())],
                ],
            },
        ],
        relationships: vec![Relationship {
            from_table: "Sales".into(),
            from_column: "ItemKey".into(),
            to_table: "Item".into(),
            to_column: "ItemKey".into(),
            bidirectional: false,
            inactive: false,
        }],
        measures: vec![
            measure("Total Sales", "SUM(Sales[Amount])", "Sales"),
            measure("Items", "COUNTROWS(Item)", "Item"),
            measure("AllLabels", "SUMX(ALL(Item[Name]), CALCULATE(SUM(Sales[Amount])))", "Sales"),
            measure("Crossjoined", "SUMX(CROSSJOIN(ALL(Item[Name]), ROW(\"X\", 1)), CALCULATE(SUM(Sales[Amount])))", "Sales"),
            measure("Generated", "SUMX(GENERATE(ROW(\"X\", 1), ALL(Item[Name])), CALCULATE(SUM(Sales[Amount])))", "Sales"),
        ],
    };
    model.parse_formulas().expect("model parses");
    let table = PivotTable::new("blank leaf items", "Total Sales")
        .with_row_fields(vec!["Item[Name]".into()])
        .with_values(vec!["Total Sales".to_string(), "Items".to_string()])
        .with_filter(PivotFilter::new("Item[Name]", [Scalar::String("Widget".into())]))
        .with_layout(PivotLayout::Tabular)
        .render(&model)
        .expect("render");
    let blank_leaf = table.rows.iter().find(|row| row[0].is_blank()).expect("BLANK leaf");
    assert_eq!(blank_leaf[1], Scalar::Decimal(60.0), "BLANK leaf total: {blank_leaf:?}");
    assert_eq!(blank_leaf[2], Scalar::Integer(1), "COUNTROWS(Item) counts only the BLANK-key row: {blank_leaf:?}");
    let widget_leaf = table.rows.iter().find(|row| row[0] == Scalar::String("Widget".into())).expect("Widget leaf");
    assert_eq!(widget_leaf[1], Scalar::Decimal(10.0), "Widget leaf total: {widget_leaf:?}");
    assert_eq!(widget_leaf[2], Scalar::Integer(1), "COUNTROWS(Item) counts the keyed row: {widget_leaf:?}");

    // A table transformation must keep the ALL(label) filter-removal provenance: iterating the
    // CROSSJOIN answers the same whole-label total as iterating ALL(label) directly.
    let table = PivotTable::new("blank leaf crossjoin", "Total Sales")
        .with_row_fields(vec!["Item[Name]".into()])
        .with_values(vec!["AllLabels".to_string(), "Crossjoined".to_string(), "Generated".to_string()])
        .with_filter(PivotFilter::new("Item[Name]", [Scalar::String("Widget".into())]))
        .with_layout(PivotLayout::Tabular)
        .render(&model)
        .expect("render");
    for row in &table.rows {
        assert_eq!(row[1], Scalar::Decimal(90.0), "ALL(label) control: {row:?}");
        assert_eq!(row[2], Scalar::Decimal(90.0), "CROSSJOIN keeps the removal provenance: {row:?}");
        assert_eq!(row[3], Scalar::Decimal(90.0), "GENERATE keeps the right operand's removal provenance: {row:?}");
    }
}

#[test]
fn a_multi_hop_blank_leaf_excludes_keyed_dimension_rows_from_dimension_measures() {
    // The physical BLANK-key Product row carries CategoryKey=1, so the BLANK leaf admits the
    // category label "X" while the keyed Category row itself belongs to its own leaf. A dimension
    // measure must not count that keyed row in the BLANK leaf, while the source fact the leaf
    // holds stays.
    let column = |name: &str, data_type: &str| ModelColumn { name: name.into(), data_type: Some(data_type.into()) };
    let measure = |name: &str, formula: &str, table: &str| Measure {
        name: name.into(),
        formula: formula.into(),
        table: Some(table.into()),
        format: None,
        expr: None,
    };
    let relationship = |from: &str, from_column: &str, to: &str, to_column: &str| Relationship {
        from_table: from.into(),
        from_column: from_column.into(),
        to_table: to.into(),
        to_column: to_column.into(),
        bidirectional: false,
        inactive: false,
    };
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![column("ProductKey", "Int64"), column("Amount", "Double")],
                rows: vec![vec![Scalar::Integer(99), Scalar::Integer(60)], vec![Scalar::Integer(1), Scalar::Integer(10)]],
            },
            ModelTable {
                name: "Product".into(),
                columns: vec![column("Key", "Int64"), column("CategoryKey", "Int64"), column("Color", "String")],
                rows: vec![
                    vec![Scalar::Blank, Scalar::Integer(1), Scalar::String("Red".into())],
                    vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::String("Red".into())],
                ],
            },
            ModelTable {
                name: "Category".into(),
                columns: vec![column("Key", "Int64"), column("Name", "String")],
                rows: vec![vec![Scalar::Integer(1), Scalar::String("X".into())], vec![Scalar::Integer(2), Scalar::String("Y".into())]],
            },
        ],
        relationships: vec![relationship("Sales", "ProductKey", "Product", "Key"), relationship("Product", "CategoryKey", "Category", "Key")],
        measures: vec![
            measure("Total Sales", "SUM(Sales[Amount])", "Sales"),
            measure("Categories", "COUNTROWS(Category)", "Category"),
            measure("Category Sales", "SUM(Sales[Amount])", "Category"),
            measure("Cleared Categories", "CALCULATE(COUNTROWS(Category), REMOVEFILTERS(Category[Name]))", "Category"),
            measure("Sales-homed Categories", "COUNTROWS(Category)", "Sales"),
        ],
    };
    model.parse_formulas().expect("model parses");
    let table = PivotTable::new("blank leaf categories", "Total Sales")
        .with_row_fields(vec!["Category[Name]".into()])
        .with_values(vec![
            "Total Sales".to_string(),
            "Categories".to_string(),
            "Category Sales".to_string(),
            "Cleared Categories".to_string(),
            "Sales-homed Categories".to_string(),
        ])
        .with_filter(PivotFilter::new("Product[Color]", [Scalar::String("Red".into())]))
        .with_layout(PivotLayout::Tabular)
        .render(&model)
        .expect("render");
    let blank_leaf = table.rows.iter().find(|row| row[0].is_blank()).expect("BLANK leaf");
    assert_eq!(blank_leaf[1], Scalar::Decimal(60.0), "BLANK leaf total: {blank_leaf:?}");
    // The keyed category row stays in its own leaf, so the BLANK leaf counts no category row.
    assert_eq!(blank_leaf[2], Scalar::Blank, "the BLANK leaf counts no category row: {blank_leaf:?}");
    // The dimension-only leaf visibility must not hide the fact rows from a measure homed in the
    // dimension, and removing the grouped label must release the leaf restriction.
    assert_eq!(blank_leaf[3], Scalar::Decimal(60.0), "dimension-homed fact measure keeps the orphan: {blank_leaf:?}");
    assert_eq!(blank_leaf[4], Scalar::Integer(2), "REMOVEFILTERS(label) restores the category rows: {blank_leaf:?}");
    // The leaf restriction is local to the dimension table, not keyed to the measure's home table.
    assert_eq!(blank_leaf[5], Scalar::Blank, "a Sales-homed dimension measure sees the same empty leaf: {blank_leaf:?}");
    let keyed_leaf = table.rows.iter().find(|row| row[0] == Scalar::String("Y".into())).expect("Y leaf");
    assert_eq!(keyed_leaf[1], Scalar::Decimal(10.0), "Y leaf total: {keyed_leaf:?}");
    assert_eq!(keyed_leaf[2], Scalar::Integer(1), "the Y leaf counts its own category row: {keyed_leaf:?}");
    assert_eq!(keyed_leaf[3], Scalar::Decimal(10.0), "dimension-homed fact measure keeps the Y fact: {keyed_leaf:?}");
    assert_eq!(keyed_leaf[4], Scalar::Integer(2), "REMOVEFILTERS(label) restores the category rows in the Y leaf: {keyed_leaf:?}");
    assert_eq!(keyed_leaf[5], Scalar::Integer(1), "a Sales-homed dimension measure counts the Y row: {keyed_leaf:?}");
}

#[test]
fn blank_leaf_keeps_both_a_blank_key_row_and_a_keyed_blank_label_row() {
    // The BLANK leaf covers the BLANK-key Item row ("Unknown") and the keyed row 2 whose display
    // label is BLANK. Fact 99 is an orphan admitted by the BLANK member, and fact 2 joins key 2:
    // both belong to the BLANK leaf, so it holds 60 + 20 = 80.
    let column = |name: &str, data_type: &str| ModelColumn { name: name.into(), data_type: Some(data_type.into()) };
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![column("Key", "Int64"), column("Amount", "Double")],
                rows: vec![vec![Scalar::Integer(99), Scalar::Decimal(60.0)], vec![Scalar::Integer(2), Scalar::Decimal(20.0)]],
            },
            ModelTable {
                name: "Item".into(),
                columns: vec![column("Key", "Int64"), column("Name", "String"), column("Color", "String")],
                rows: vec![
                    vec![Scalar::Blank, Scalar::String("Unknown".into()), Scalar::String("Red".into())],
                    vec![Scalar::Integer(2), Scalar::Blank, Scalar::String("Red".into())],
                ],
            },
        ],
        relationships: vec![Relationship {
            from_table: "Sales".into(),
            from_column: "Key".into(),
            to_table: "Item".into(),
            to_column: "Key".into(),
            bidirectional: false,
            inactive: false,
        }],
        measures: vec![Measure {
            name: "Total Sales".into(),
            formula: "SUM(Sales[Amount])".into(),
            table: Some("Sales".into()),
            format: None,
            expr: None,
        }],
    };
    model.parse_formulas().expect("model parses");
    let table = PivotTable::new("blank-key blank-label", "Total Sales")
        .with_row_fields(vec!["Item[Name]".into()])
        .with_filter(PivotFilter::new("Item[Color]", [Scalar::String("Red".into())]))
        .with_grand_totals(true)
        .with_layout(PivotLayout::Tabular)
        .render(&model)
        .expect("render");
    assert_eq!(table.rows, vec![vec![Scalar::Blank, Scalar::Decimal(80.0)], vec![Scalar::String("Grand Total".into()), Scalar::Decimal(80.0)]]);
}
