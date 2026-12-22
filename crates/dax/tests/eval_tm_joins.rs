//! Evaluator tests for the table-manipulation join/generation family.

use gridcraft_dax::model::{DataModel, Measure, ModelColumn, ModelTable};
use gridcraft_dax::value::{Scalar, TableValue};
use gridcraft_dax::{Binder, Evaluator, parse_expression};

fn model() -> DataModel {
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                    ModelColumn { name: "ProductKey".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::String("East".into()), Scalar::Integer(10), Scalar::Integer(1)],
                    vec![Scalar::String("West".into()), Scalar::Integer(20), Scalar::Integer(2)],
                    vec![Scalar::String("East".into()), Scalar::Integer(30), Scalar::Integer(1)],
                    vec![Scalar::String("North".into()), Scalar::Integer(40), Scalar::Integer(3)],
                ],
            },
            ModelTable {
                name: "Product".into(),
                columns: vec![
                    ModelColumn { name: "ProductKey".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Category".into(), data_type: Some("String".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::String("Audio".into())],
                    vec![Scalar::Integer(2), Scalar::String("Video".into())],
                    vec![Scalar::Integer(3), Scalar::String("Audio".into())],
                ],
            },
        ],
        relationships: Vec::new(),
        measures: vec![Measure {
            name: "Sales Amount".into(),
            formula: "SUM(Sales[Amount])".into(),
            table: Some("Sales".into()),
            format: None,
            expr: None,
        }],
    };
    model.parse_formulas().expect("model parses");
    model
}

fn eval(src: &str) -> Result<Scalar, String> {
    let model = model();
    let evaluator = Evaluator::new(&model).map_err(|error| error.to_string())?;
    let expr = parse_expression(src).map_err(|error| error.to_string())?;
    let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string())?;
    evaluator.evaluate(&bound).map_err(|error| error.message)
}

fn eval_table(src: &str) -> Result<TableValue, String> {
    let model = model();
    let evaluator = Evaluator::new(&model).map_err(|error| error.to_string())?;
    let expr = parse_expression(src).map_err(|error| error.to_string())?;
    let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string())?;
    evaluator.evaluate_table(&bound).map_err(|error| error.message)
}

fn table(src: &str) -> TableValue {
    eval_table(src).expect("table evaluates")
}

fn names(value: &TableValue) -> Vec<String> {
    value.columns.iter().map(|column| column.name.clone()).collect()
}

fn error(src: &str) -> String {
    eval_table(src).expect_err("expression should fail")
}

const LEFT: &str = "UNION ( ROW ( \"K\", 1, \"A\", \"a\" ), ROW ( \"K\", 2, \"A\", \"b\" ), ROW ( \"K\", 3, \"A\", \"c\" ) )";
const RIGHT: &str = "UNION ( ROW ( \"K\", 2, \"B\", \"B\" ), ROW ( \"K\", 3, \"B\", \"C\" ), ROW ( \"K\", 4, \"B\", \"D\" ) )";

#[test]
fn generate_evaluates_the_second_table_per_row() {
    let result = table("GENERATE ( Sales, ROW ( \"Tag\", Sales[Region] ) )");
    assert_eq!(names(&result), vec!["Region", "Amount", "ProductKey", "Tag"]);
    assert_eq!(result.rows.len(), 4);
    assert_eq!(result.rows[0], vec![Scalar::String("East".into()), Scalar::Integer(10), Scalar::Integer(1), Scalar::String("East".into())]);
    assert_eq!(result.rows[3], vec![Scalar::String("North".into()), Scalar::Integer(40), Scalar::Integer(3), Scalar::String("North".into())]);
}

#[test]
fn generate_drops_rows_with_an_empty_second_table() {
    let result = table("GENERATE ( Sales, FILTER ( ROW ( \"X\", 1 ), Sales[Amount] > 100 ) )");
    assert_eq!(names(&result), vec!["Region", "Amount", "ProductKey", "X"]);
    assert!(result.rows.is_empty());
}

#[test]
fn generate_with_an_empty_first_table_keeps_the_second_tables_columns() {
    // No first-table row means the second expression is never evaluated in a row context. Its
    // columns are still part of the empty result's schema instead of disappearing.
    let result = table("GENERATE ( FILTER ( Sales, FALSE () ), VALUES ( Product[Category] ) )");
    assert!(result.rows.is_empty());
    assert_eq!(names(&result), vec!["Region", "Amount", "ProductKey", "Category"]);
    // A ROW expression that reads the left table's row context still names its column: the schema
    // is resolved without evaluating the row expression.
    let result = table("GENERATE ( FILTER ( Sales, FALSE () ), ROW ( \"Tag\", Sales[Region] ) )");
    assert!(result.rows.is_empty());
    assert_eq!(names(&result), vec!["Region", "Amount", "ProductKey", "Tag"]);
    // A duplicate name is still rejected even though no row evaluated the second table.
    let message = error("GENERATE ( FILTER ( Sales, FALSE () ), Product )");
    assert!(message.contains("both tables"), "{message}");
}

#[test]
fn generateall_keeps_rows_with_blanks() {
    let result = table("GENERATEALL ( Sales, FILTER ( ROW ( \"X\", 1 ), Sales[Amount] > 100 ) )");
    assert_eq!(names(&result), vec!["Region", "Amount", "ProductKey", "X"]);
    assert_eq!(result.rows.len(), 4);
    assert_eq!(result.rows[0].len(), 4);
    assert_eq!(result.rows[0][3], Scalar::Blank);
}

#[test]
fn generate_rejects_duplicate_column_names() {
    let message = error("GENERATE ( Sales, ROW ( \"Region\", \"x\" ) )");
    assert!(message.contains("both tables"), "{message}");
}

#[test]
fn generate_fails_while_accumulating_past_the_row_limit() {
    // Two left rows evaluated against a 600,000-row second table exceed the 1,000,000-row cap,
    // so the second table's rows are never materialised into a result.
    let message = error("GENERATE ( UNION ( ROW ( \"K\", 1 ), ROW ( \"K\", 2 ) ), GENERATESERIES ( 1, 600000 ) )");
    assert!(message.contains("too large"), "{message}");
}

#[test]
fn natural_inner_join_matches_common_columns() {
    let result = table(&format!("NATURALINNERJOIN ( {LEFT}, {RIGHT} )"));
    assert_eq!(names(&result), vec!["K", "A", "B"]);
    assert_eq!(result.rows.len(), 2);
    assert_eq!(result.rows[0], vec![Scalar::Integer(2), Scalar::String("b".into()), Scalar::String("B".into())]);
    assert_eq!(result.rows[1], vec![Scalar::Integer(3), Scalar::String("c".into()), Scalar::String("C".into())]);
}

#[test]
fn natural_left_outer_join_keeps_left_rows() {
    let result = table(&format!("NATURALLEFTOUTERJOIN ( {LEFT}, {RIGHT} )"));
    assert_eq!(names(&result), vec!["K", "A", "B"]);
    assert_eq!(result.rows.len(), 3);
    assert_eq!(result.rows[0], vec![Scalar::Integer(1), Scalar::String("a".into()), Scalar::Blank]);
    assert_eq!(result.rows[1], vec![Scalar::Integer(2), Scalar::String("b".into()), Scalar::String("B".into())]);
}

#[test]
fn natural_join_requires_a_common_column() {
    let message = error("NATURALINNERJOIN ( ROW ( \"A\", 1 ), ROW ( \"B\", 2 ) )");
    assert!(message.contains("matching name"), "{message}");
}

#[test]
fn natural_join_uses_strict_comparison() {
    // Integer 2 and Decimal 2.0 are different types in DAX, so they do not match.
    let result = table("NATURALINNERJOIN ( ROW ( \"K\", 2 ), ROW ( \"K\", 2.0 ) )");
    assert!(result.rows.is_empty());
}

#[test]
fn natural_join_pads_ragged_left_rows_before_appending_right_cells() {
    let left = "UNION ( ROW ( \"K\", 1, \"A\", 10, \"B\", 20 ), ROW ( \"K\", 2, \"A\", 30 ) )";
    let right = "ROW ( \"K\", 2, \"C\", 99 )";
    let inner = table(&format!("NATURALINNERJOIN ( {left}, {right} )"));
    assert_eq!(names(&inner), vec!["K", "A", "B", "C"]);
    assert_eq!(inner.rows, vec![vec![Scalar::Integer(2), Scalar::Integer(30), Scalar::Blank, Scalar::Integer(99)]]);
    let outer = table(&format!("NATURALLEFTOUTERJOIN ( {left}, {right} )"));
    assert_eq!(
        outer.rows,
        vec![
            vec![Scalar::Integer(1), Scalar::Integer(10), Scalar::Integer(20), Scalar::Blank],
            vec![Scalar::Integer(2), Scalar::Integer(30), Scalar::Blank, Scalar::Integer(99)],
        ]
    );
}

#[test]
fn natural_join_usage_returns_its_table() {
    assert_eq!(eval("COUNTROWS ( NATURALJOINUSAGE ( Product ) )"), Ok(Scalar::Integer(3)));
    let result = table("NATURALJOINUSAGE ( Product )");
    assert_eq!(names(&result), vec!["ProductKey", "Category"]);
    assert_eq!(result.rows.len(), 3);
}

#[test]
fn generate_series_integer_and_boundaries() {
    let result = table("GENERATESERIES ( 1, 10, 2 )");
    assert_eq!(names(&result), vec!["Value"]);
    let values: Vec<Scalar> = result.rows.iter().map(|row| row[0].clone()).collect();
    assert_eq!(values, vec![Scalar::Integer(1), Scalar::Integer(3), Scalar::Integer(5), Scalar::Integer(7), Scalar::Integer(9)]);

    // Both endpoints fit in i64 but not exactly in f64; integer arithmetic keeps the second one.
    let result = table("GENERATESERIES ( 9007199254740992, 9007199254740993 )");
    let values: Vec<Scalar> = result.rows.iter().map(|row| row[0].clone()).collect();
    assert_eq!(values, vec![Scalar::Integer(9007199254740992), Scalar::Integer(9007199254740993)]);

    let large = table("GENERATESERIES ( 9007199254740993, 9007199255740992, 1 )");
    assert_eq!(large.rows.len(), 1_000_000);
    assert_eq!(large.rows[0][0], Scalar::Integer(9007199254740993));
    assert_eq!(large.rows[999_999][0], Scalar::Integer(9007199255740992));

    let single = table("GENERATESERIES ( 5, 5 )");
    assert_eq!(single.rows, vec![vec![Scalar::Integer(5)]]);

    let reversed = table("GENERATESERIES ( 10, 1 )");
    assert!(reversed.rows.is_empty());
    assert_eq!(names(&reversed), vec!["Value"]);
}

#[test]
fn generate_series_decimal_and_date_results() {
    let decimal = table("GENERATESERIES ( 0, 1, 0.1 )");
    assert_eq!(decimal.rows.len(), 11);
    assert!(matches!(decimal.rows[0][0], Scalar::Decimal(_)));
    let last = decimal.rows[10][0].to_number().unwrap_or(f64::NAN);
    assert!((last - 1.0).abs() < 1e-9, "{last}");

    let dates = table("GENERATESERIES ( DATE ( 2024, 1, 1 ), DATE ( 2024, 1, 3 ) )");
    assert_eq!(dates.rows, vec![vec![Scalar::DateTime(45292.0)], vec![Scalar::DateTime(45293.0)], vec![Scalar::DateTime(45294.0)]]);
}

#[test]
fn generate_series_rejects_invalid_increments_and_huge_ranges() {
    assert!(error("GENERATESERIES ( 1, 5, 0 )").contains("positive"));
    assert!(error("GENERATESERIES ( 1, 5, -1 )").contains("positive"));
    assert!(error("GENERATESERIES ( 0, 100000000, 1 )").contains("too large"));
}

#[test]
fn filters_returns_direct_filter_values() {
    assert_eq!(eval("COUNTROWS ( FILTERS ( Sales[Region] ) )"), Ok(Scalar::Integer(3)));
    let direct = table("FILTERS ( Sales[Region] )");
    assert_eq!(names(&direct), vec!["Region"]);
    assert_eq!(direct.lineage, Some(0));
    assert_eq!(direct.rows[0], vec![Scalar::String("East".into())]);

    assert_eq!(eval("CALCULATE ( COUNTROWS ( FILTERS ( Sales[Region] ) ), Sales[Region] = \"East\" )"), Ok(Scalar::Integer(1)));
    // The direct-key comparison uses the filter collation: "east" keeps the stored "East".
    assert_eq!(eval("CALCULATE ( COUNTROWS ( FILTERS ( Sales[Region] ) ), Sales[Region] = \"east\" )"), Ok(Scalar::Integer(1)));
    // A value that does not exist in the model is not a filter.
    assert_eq!(eval("CALCULATE ( COUNTROWS ( FILTERS ( Sales[Region] ) ), Sales[Region] = \"South\" )"), Ok(Scalar::Blank));
}

#[test]
fn filters_deduplicates_values_with_model_string_equality() {
    let mut model = model();
    model.tables[0].rows.push(vec![Scalar::String("east".into()), Scalar::Integer(0), Scalar::Integer(0)]);
    let evaluator = Evaluator::new(&model).expect("model");
    let expr = parse_expression("COUNTROWS ( FILTERS ( Sales[Region] ) )").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    assert_eq!(evaluator.evaluate(&bound).expect("evaluate"), Scalar::Integer(3), "East and east count once");
}

#[test]
fn filters_ignores_cross_filters() {
    // Filtering Amount does not directly filter Region, so FILTERS still sees every region.
    assert_eq!(eval("CALCULATE ( COUNTROWS ( FILTERS ( Sales[Region] ) ), Sales[Amount] <> 15 )"), Ok(Scalar::Integer(3)));
}

#[test]
fn detail_rows_returns_the_measure_home_table() {
    assert_eq!(eval("COUNTROWS ( DETAILROWS ( [Sales Amount] ) )"), Ok(Scalar::Integer(4)));
    let result = table("DETAILROWS ( [Sales Amount] )");
    assert_eq!(names(&result), vec!["Region", "Amount", "ProductKey"]);
    assert_eq!(result.lineage, Some(0));
    assert_eq!(eval("CALCULATE ( COUNTROWS ( DETAILROWS ( [Sales Amount] ) ), Sales[Region] = \"East\" )"), Ok(Scalar::Integer(2)));
}

const POINTS: &str = "UNION ( \
    ROW ( \"X\", 1, \"Y\", 5 ), ROW ( \"X\", 2, \"Y\", 9 ), ROW ( \"X\", 3, \"Y\", 1 ), ROW ( \"X\", 4, \"Y\", 9 ), \
    ROW ( \"X\", 5, \"Y\", 2 ), ROW ( \"X\", 6, \"Y\", 8 ), ROW ( \"X\", 7, \"Y\", 9 ), ROW ( \"X\", 8, \"Y\", 0 ) )";

#[test]
fn sample_axis_preserves_local_min_max_per_bin() {
    let result = table(&format!("SAMPLEAXISWITHLOCALMINMAX ( 2, {POINTS}, [X], [Y], 1 )"));
    assert_eq!(names(&result), vec!["X", "Y"]);
    let axis: Vec<i64> = result
        .rows
        .iter()
        .filter_map(|row| match row[0] {
            Scalar::Integer(value) => Some(value),
            _ => None,
        })
        .collect();
    assert_eq!(axis, vec![2, 3, 7, 8]);
    // The selected rows keep the local minima and maxima: 9/1 in the first half, 9/0 in the second.
    let measures: Vec<i64> = result
        .rows
        .iter()
        .filter_map(|row| match row[1] {
            Scalar::Integer(value) => Some(value),
            _ => None,
        })
        .collect();
    assert_eq!(measures, vec![9, 1, 9, 0]);
}

#[test]
fn sample_axis_with_a_large_size_keeps_every_row() {
    let result = table(&format!("SAMPLEAXISWITHLOCALMINMAX ( 100, {POINTS}, [X], [Y], 1 )"));
    assert_eq!(result.rows.len(), 8);
}

#[test]
fn sample_axis_rejects_a_series_shorter_than_min_resolution() {
    // Two series of one point each with MinResolution 3: no bin count can put three points in
    // every series, and the impossible minimum is rejected before sampling.
    let points = "UNION ( ROW ( \"X\", 1, \"Y\", 5, \"S\", \"A\" ), ROW ( \"X\", 2, \"Y\", 9, \"S\", \"B\" ) )";
    let message = error(&format!("SAMPLEAXISWITHLOCALMINMAX ( 2, {points}, [X], [Y], 3, [S] )"));
    assert!(message.contains("MinResolution 3") && message.contains("only 1"), "{message}");
}

#[test]
fn sample_axis_validates_arguments() {
    assert!(error(&format!("SAMPLEAXISWITHLOCALMINMAX ( 0, {POINTS}, [X], [Y], 1 )")).contains("positive"));
    assert!(error(&format!("SAMPLEAXISWITHLOCALMINMAX ( 2, {POINTS}, [X], [Y], 0 )")).contains("MinResolution"));
    assert!(error(&format!("SAMPLEAXISWITHLOCALMINMAX ( 2, {POINTS}, [X], [Y], 5, [Y], \"ALPHABETICAL\", 1, 1 )")).contains("MaxResolution"));
}

#[test]
fn sample_axis_finds_an_intermediate_bin_count() {
    // Two bins select three points and four bins select five; the valid three-bin sample (four
    // points) lies between them. The old halving loop alternated and returned the three-point
    // sample as if it met MinResolution 4.
    let points = "UNION ( \
        ROW ( \"X\", 0, \"Y\", 0 ), ROW ( \"X\", 1, \"Y\", 1 ), ROW ( \"X\", 2, \"Y\", 2 ), \
        ROW ( \"X\", 3, \"Y\", 3 ), ROW ( \"X\", 7, \"Y\", 4 ) )";
    let result = table(&format!("SAMPLEAXISWITHLOCALMINMAX ( 2, {points}, [X], [Y], 4, BLANK(), BLANK(), 4 )"));
    assert_eq!(result.rows.len(), 4, "{:?}", result.rows);
}

#[test]
fn sample_axis_drops_points_with_a_blank_measure() {
    let points = "UNION ( \
        ROW ( \"X\", 1, \"Y\", 5 ), ROW ( \"X\", 2, \"Y\", BLANK() ), \
        ROW ( \"X\", 3, \"Y\", 1 ), ROW ( \"X\", 4, \"Y\", 9 ) )";
    let result = table(&format!("SAMPLEAXISWITHLOCALMINMAX ( 100, {points}, [X], [Y], 1 )"));
    let axis: Vec<i64> = result
        .rows
        .iter()
        .filter_map(|row| match row[0] {
            Scalar::Integer(value) => Some(value),
            _ => None,
        })
        .collect();
    assert_eq!(axis, vec![1, 3, 4], "a blank measure cannot be a local min or max");
}

#[test]
fn generated_rows_keep_model_column_identity_while_computed_columns_stay_separate() {
    let total = eval("SUMX ( GENERATE ( Sales, ROW ( \"Extra\", 1 ) ), Sales[Amount] )").expect("generated rows resolve Sales[Amount]");
    assert_eq!(total, Scalar::Decimal(100.0));
    let extra = eval("SUMX ( GENERATE ( Sales, ROW ( \"Extra\", 1 ) ), [Extra] )").expect("computed column resolves unqualified");
    assert_eq!(extra, Scalar::Decimal(4.0));
    let wrong =
        eval("SUMX ( GENERATE ( Sales, ROW ( \"Category\", \"x\" ) ), Product[Category] )").expect_err("a computed column is not Product[Category]");
    assert!(wrong.contains("Product[Category]"), "column-resolution failure names the column: {wrong}");
    let added = eval("SUMX ( ADDCOLUMNS ( GENERATE ( VALUES ( Sales[Amount] ), VALUES ( Product[Category] ) ), \"Extra\", 1 ), Sales[Amount] )")
        .expect("ADDCOLUMNS preserves source identities");
    assert_eq!(added, Scalar::Decimal(200.0));
    let filtered = eval("CALCULATE ( COUNTROWS ( Sales ), GENERATE ( VALUES ( Sales[Amount] ), ROW ( \"ProductKey\", 0 ) ) )")
        .expect("computed ProductKey must not restrict the model column");
    assert_eq!(filtered, Scalar::Integer(4));
    let joined =
        eval("SUMX ( NATURALINNERJOIN ( GENERATE ( VALUES ( Sales[Amount] ), ROW ( \"Extra\", 1 ) ), ROW ( \"Extra\", 1 ) ), Sales[Amount] )")
            .expect("natural join matches computed Extra columns by identity");
    assert_eq!(joined, Scalar::Decimal(100.0));
}

#[test]
fn natural_join_rows_keep_model_column_identity() {
    let total = eval("SUMX ( NATURALINNERJOIN ( FILTER ( Sales, Sales[Amount] > 10 ), Sales ), Sales[Amount] )").expect("left model column resolves");
    assert_eq!(total, Scalar::Decimal(90.0));
    let rows = eval_table("NATURALINNERJOIN ( FILTER ( Sales, Sales[Amount] > 10 ), Sales )").expect("joined rows");
    assert_eq!(rows.rows.len(), 3);
}

#[test]
fn substitute_with_index_keeps_remaining_model_column_identity() {
    let total = eval("SUMX ( SUBSTITUTEWITHINDEX ( Sales, \"Idx\", VALUES ( Sales[ProductKey] ), Sales[ProductKey], 1 ), Sales[Amount] )")
        .expect("retained Sales columns resolve");
    assert_eq!(total, Scalar::Decimal(100.0));
}

#[test]
fn substitute_with_index_replaces_common_columns() {
    let right = "UNION ( ROW ( \"K\", 1 ), ROW ( \"K\", 2 ), ROW ( \"K\", 3 ) )";
    // The left rows are deliberately out of key order: the result keeps that order while the
    // index follows the sorted second table.
    let shuffled = "UNION ( ROW ( \"K\", 3, \"A\", \"c\" ), ROW ( \"K\", 1, \"A\", \"a\" ), ROW ( \"K\", 2, \"A\", \"b\" ) )";
    let result = table(&format!("SUBSTITUTEWITHINDEX ( {shuffled}, \"Idx\", {right}, [K], 1 )"));
    assert_eq!(names(&result), vec!["A", "Idx"]);
    assert_eq!(
        result.rows,
        vec![
            vec![Scalar::String("c".into()), Scalar::Integer(2)],
            vec![Scalar::String("a".into()), Scalar::Integer(0)],
            vec![Scalar::String("b".into()), Scalar::Integer(1)],
        ]
    );

    let descending = table(&format!("SUBSTITUTEWITHINDEX ( {shuffled}, \"Idx\", {right}, [K], 0 )"));
    assert_eq!(
        descending.rows,
        vec![
            vec![Scalar::String("c".into()), Scalar::Integer(0)],
            vec![Scalar::String("a".into()), Scalar::Integer(2)],
            vec![Scalar::String("b".into()), Scalar::Integer(1)],
        ]
    );
}

#[test]
fn substitute_with_index_requires_common_columns() {
    let message = error("SUBSTITUTEWITHINDEX ( ROW ( \"K\", 1 ), \"Idx\", ROW ( \"J\", 2 ), [K], 1 )");
    assert!(message.contains("matching name"), "{message}");
}

#[test]
fn substitute_with_index_keeps_ragged_rows_aligned() {
    // UNION keeps the first row's columns but does not pad later rows: the second row ends after
    // the `A` position, so `B` is missing and its blank must not shift the appended index.
    let left = "UNION ( ROW ( \"K\", 1, \"A\", \"a\", \"B\", 10 ), ROW ( \"K\", 2, \"A\", 20 ) )";
    let right = "UNION ( ROW ( \"K\", 1 ), ROW ( \"K\", 2 ) )";
    let result = table(&format!("SUBSTITUTEWITHINDEX ( {left}, \"Idx\", {right}, [K], 1 )"));
    assert_eq!(names(&result), vec!["A", "B", "Idx"]);
    assert_eq!(
        result.rows[1],
        vec![Scalar::Integer(20), Scalar::Blank, Scalar::Integer(1)],
        "a missing trailing cell must not shift the index column"
    );
}

#[test]
fn generate_pads_a_ragged_left_row_before_appending() {
    // A `UNION` keeps the first `ROW`'s width, so its short later row must be padded: appending the
    // right table's cell to it put `X`'s value under `A`.
    let result = table("GENERATE ( UNION ( ROW ( \"K\", 1, \"A\", 10 ), ROW ( \"K\", 2 ) ), ROW ( \"X\", 99 ) )");
    assert_eq!(names(&result), vec!["K", "A", "X"]);
    assert_eq!(
        result.rows,
        vec![vec![Scalar::Integer(1), Scalar::Integer(10), Scalar::Integer(99)], vec![Scalar::Integer(2), Scalar::Blank, Scalar::Integer(99)],]
    );
}

#[test]
fn sample_axis_finds_a_bin_count_whose_counts_are_not_monotone() {
    // One through five bins select 2, 3, 5, 4 and 5 points: increasing the bin count moves every
    // boundary, so the counts are not monotone and the only sample inside MinResolution =
    // MaxResolution = 4 uses four bins. A bisection that prunes the larger counts never tries it.
    let points = "UNION ( ROW ( \"X\", 0, \"Y\", 1 ), ROW ( \"X\", 4, \"Y\", 2 ), ROW ( \"X\", 6, \"Y\", 3 ), \
                  ROW ( \"X\", 7, \"Y\", 4 ), ROW ( \"X\", 16, \"Y\", 5 ) )";
    let result = table(&format!("SAMPLEAXISWITHLOCALMINMAX ( 1, {points}, [X], [Y], 4, BLANK(), BLANK(), 4 )"));
    assert_eq!(result.rows.len(), 4, "{:?}", result.rows);
}
