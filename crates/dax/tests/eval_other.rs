//! Integration tests for the "Other" DAX functions implemented in `eval/other.rs`.

use gridcraft_dax::model::{DataModel, ModelColumn, ModelTable};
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
                    ModelColumn { name: "Quantity".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                    ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                    ModelColumn { name: "Radius".into(), data_type: Some("Double".into()) },
                ],
                rows: vec![
                    vec![
                        Scalar::String("East".into()),
                        Scalar::Integer(10),
                        Scalar::Integer(5),
                        Scalar::Integer(0),
                        Scalar::Integer(0),
                        Scalar::Integer(1),
                    ],
                    vec![
                        Scalar::String("West".into()),
                        Scalar::Integer(30),
                        Scalar::Integer(2),
                        Scalar::Integer(0),
                        Scalar::Integer(0),
                        Scalar::Integer(2),
                    ],
                    vec![
                        Scalar::String("East".into()),
                        Scalar::Integer(20),
                        Scalar::Integer(8),
                        Scalar::Integer(1),
                        Scalar::Integer(1),
                        Scalar::Integer(3),
                    ],
                    vec![
                        Scalar::String("North".into()),
                        Scalar::Integer(40),
                        Scalar::Integer(1),
                        Scalar::Integer(2),
                        Scalar::Integer(2),
                        Scalar::Integer(4),
                    ],
                    vec![
                        Scalar::String("South".into()),
                        Scalar::Integer(20),
                        Scalar::Integer(4),
                        Scalar::Decimal(0.5),
                        Scalar::Decimal(0.5),
                        Scalar::Integer(5),
                    ],
                ],
            },
            ModelTable {
                name: "Points".into(),
                columns: vec![ModelColumn { name: "Value".into(), data_type: Some("Double".into()) }],
                rows: vec![vec![Scalar::Integer(-5)], vec![Scalar::Blank], vec![Scalar::Integer(1)]],
            },
        ],
        relationships: Vec::new(),
        measures: Vec::new(),
    };
    model.parse_formulas().expect("model parses");
    model
}

fn eval(src: &str) -> Result<Scalar, String> {
    let model = model();
    let evaluator = Evaluator::new(&model).map_err(|error| error.to_string())?;
    let expr = parse_expression(src).map_err(|error| error.to_string())?;
    let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string())?;
    evaluator.evaluate(&bound).map_err(|error| error.to_string())
}

fn scalar(src: &str) -> Scalar {
    match eval(src) {
        Ok(value) => value,
        Err(error) => panic!("{src} failed: {error}"),
    }
}

fn eval_table(src: &str) -> Result<TableValue, String> {
    let model = model();
    let evaluator = Evaluator::new(&model).map_err(|error| error.to_string())?;
    let expr = parse_expression(src).map_err(|error| error.to_string())?;
    let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string())?;
    evaluator.evaluate_table(&bound).map_err(|error| error.to_string())
}

fn eval_on(model: &DataModel, src: &str) -> Result<Scalar, String> {
    let evaluator = Evaluator::new(model).map_err(|error| error.to_string())?;
    let expr = parse_expression(src).map_err(|error| error.to_string())?;
    let bound = Binder::new(model).bind_expression(&expr).map_err(|error| error.to_string())?;
    evaluator.evaluate(&bound).map_err(|error| error.to_string())
}

fn eval_table_on(model: &DataModel, src: &str) -> Result<TableValue, String> {
    let evaluator = Evaluator::new(model).map_err(|error| error.to_string())?;
    let expr = parse_expression(src).map_err(|error| error.to_string())?;
    let bound = Binder::new(model).bind_expression(&expr).map_err(|error| error.to_string())?;
    evaluator.evaluate_table(&bound).map_err(|error| error.to_string())
}

#[test]
fn bit_shifts_follow_two_complement_semantics() {
    assert_eq!(scalar("BITLSHIFT(4, 2)"), Scalar::Integer(16));
    assert_eq!(scalar("BITLSHIFT(128, -1)"), Scalar::Integer(64));
    assert_eq!(scalar("BITLSHIFT(1, 63)"), Scalar::Integer(i64::MIN));
    assert_eq!(scalar("BITLSHIFT(1, 64)"), Scalar::Integer(0));
    // Shift amounts are truncated to integers, like the engine's integer expressions.
    assert_eq!(scalar("BITLSHIFT(1.9, 2.9)"), Scalar::Integer(4));

    assert_eq!(scalar("BITRSHIFT(8, 2)"), Scalar::Integer(2));
    assert_eq!(scalar("BITRSHIFT(4, -2)"), Scalar::Integer(16));
    // Right shift is arithmetic: the sign bit is replicated.
    assert_eq!(scalar("BITRSHIFT(-8, 1)"), Scalar::Integer(-4));
    assert_eq!(scalar("BITRSHIFT(-1, 64)"), Scalar::Integer(-1));

    assert!(eval("BITLSHIFT(\"many\", 1)").is_err());
    assert!(eval("BITRSHIFT(1e300, 1)").is_err());
    // Exact integer inputs are not rounded through f64.
    assert_eq!(scalar("BITLSHIFT(9007199254740993, 0)"), Scalar::Integer(9007199254740993));
    assert_eq!(scalar("BITRSHIFT(9223372036854775807, 1)"), Scalar::Integer(4611686018427387903));
}

#[test]
fn earlier_reads_the_outer_row_context() {
    // Amounts [10, 30, 20, 40, 20], quantities [5, 2, 8, 1, 4]. For every outer row the inner
    // iterator sums the quantities of rows with an amount greater than or equal to the outer one:
    // 20 + 3 + 15 + 1 + 15 = 54.
    assert_eq!(scalar("SUMX(Sales, SUMX(FILTER(Sales, Sales[Amount] >= EARLIER(Sales[Amount])), Sales[Quantity]))"), Scalar::Decimal(54.0));
    // The explicit level 1 matches the default.
    assert_eq!(scalar("SUMX(Sales, SUMX(FILTER(Sales, Sales[Amount] >= EARLIER(Sales[Amount], 1)), Sales[Quantity]))"), Scalar::Decimal(54.0));
    // Every outer row repeats its amount for each of the 5 inner rows: 5 * (10+30+20+40+20).
    assert_eq!(scalar("SUMX(Sales, SUMX(Sales, EARLIEST(Sales[Amount])))"), Scalar::Decimal(600.0));
    // One Sales scan inside an iterator over another table: that scan is the earliest frame.
    assert_eq!(scalar("SUMX(Sales, SUMX(Points, EARLIEST(Sales[Amount])))"), Scalar::Decimal(360.0));
}

#[test]
fn earlier_levels_count_table_scans() {
    // Three nested scans of Sales. Level 2 returns the outermost quantity, so each of the 5 outer
    // rows contributes the sums for every quantity greater than its own:
    // 5 * (8 + 17 + 0 + 19 + 13) = 285.
    assert_eq!(
        scalar("SUMX(Sales, SUMX(Sales, SUMX(FILTER(Sales, Sales[Quantity] > EARLIER(Sales[Quantity], 2)), Sales[Quantity])))"),
        Scalar::Decimal(285.0)
    );
    // Level 1 reads the middle scan instead; with the same values the total is identical.
    assert_eq!(
        scalar("SUMX(Sales, SUMX(Sales, SUMX(FILTER(Sales, Sales[Quantity] > EARLIER(Sales[Quantity], 1)), Sales[Quantity])))"),
        Scalar::Decimal(285.0)
    );
}

#[test]
fn earlier_requires_an_outer_row_context() {
    assert!(eval("SUMX(Points, EARLIEST(Sales[Amount]))").is_err());
    assert!(eval("SUMX(Sales, EARLIEST(Sales[Amount], 0))").is_err());
    assert!(eval("SUMX(Sales, EARLIEST(Sales[Amount], 2))").is_err());
    // Outside any row context there is no frame at all.
    assert!(eval("EARLIEST(Sales[Amount])").is_err());
}

#[test]
fn external_measure_and_is_at_level_are_inert() {
    assert_eq!(scalar("EXTERNALMEASURE(\"Remote Sales\", \"DOUBLE\", \"RemoteModel\")"), Scalar::Blank);
    assert_eq!(scalar("EXTERNALMEASURE(\"Remote Sales\")"), Scalar::Blank);
    // No hierarchy/visual-level model exists, so a column is never at the current level.
    assert_eq!(scalar("ISATLEVEL(Sales[Amount])"), Scalar::Boolean(false));
    assert_eq!(scalar("ISATLEVEL([Region])"), Scalar::Boolean(false));
}

fn fnv(seed: &mut u64, bytes: &[u8]) {
    for byte in bytes {
        *seed ^= u64::from(*byte);
        *seed = seed.wrapping_mul(0x0000_0100_0000_01b3);
    }
}

/// Independent FNV-1a computation of the documented `HASH` encoding for one string argument.
fn expected_hash(text: &str) -> i64 {
    let mut state = 0xcbf2_9ce4_8422_2325u64;
    fnv(&mut state, &[6]);
    fnv(&mut state, &(text.len() as u64).to_le_bytes());
    fnv(&mut state, text.as_bytes());
    fnv(&mut state, &[0xff]);
    state as i64
}

#[test]
fn hash_is_stable_and_type_aware() {
    assert_eq!(scalar("HASH(\"abc\")"), Scalar::Integer(expected_hash("abc")));
    assert_eq!(scalar("HASH(\"abc\")"), scalar("HASH(\"abc\")"));
    assert_ne!(scalar("HASH(\"abc\")"), scalar("HASH(\"abd\")"));
    // Argument boundaries matter.
    assert_ne!(scalar("HASH(\"ab\", \"c\")"), scalar("HASH(\"a\", \"bc\")"));
    // A blank and an empty string are different values in the DAX type system.
    assert_ne!(scalar("HASH(BLANK())"), scalar("HASH(\"\")"));
    assert!(scalar("HASH(1)").to_number().is_some());
}

#[test]
fn keyword_match_is_case_insensitive_and_wildcard_aware() {
    assert_eq!(scalar("KEYWORDMATCH(\"bike\", \"Mountain Bike\")"), Scalar::Boolean(true));
    assert_eq!(scalar("KEYWORDMATCH(\"BIKE\", \"mountain BIKE\")"), Scalar::Boolean(true));
    assert_eq!(scalar("KEYWORDMATCH(\"mountain*\", \"Mountain Bike\")"), Scalar::Boolean(true));
    assert_eq!(scalar("KEYWORDMATCH(\"bike\", \"**bike\")"), Scalar::Boolean(true));
    assert_eq!(scalar("KEYWORDMATCH(\"b?ke\", \"Mountain Bike\")"), Scalar::Boolean(true));
    assert_eq!(scalar("KEYWORDMATCH(\"car\", \"Mountain Bike\")"), Scalar::Boolean(false));
    assert_eq!(scalar("KEYWORDMATCH(\"\", \"Mountain Bike\")"), Scalar::Boolean(false));
    assert_eq!(scalar("KEYWORDMATCH(\"bike\", \"\")"), Scalar::Boolean(false));
}

#[test]
fn rownumber_numbers_rows_in_order() {
    // Amount order: 10, 20, 20, 30, 40. Row numbers preserve the relation's row order for ties:
    // [1, 4, 2, 5, 3] sums to 15.
    assert_eq!(scalar("SUMX(Sales, ROWNUMBER(Sales, ORDERBY(Sales[Amount])))"), Scalar::Decimal(15.0));
    assert_eq!(scalar("MAXX(Sales, ROWNUMBER(Sales, ORDERBY(Sales[Amount])))"), Scalar::Integer(5));
    assert_eq!(scalar("MINX(Sales, ROWNUMBER(Sales, ORDERBY(Sales[Amount])))"), Scalar::Integer(1));
    // Descending order reverses the numbering: [5, 2, 3, 1, 4], so the weighted sum is
    // 10*5 + 30*2 + 20*3 + 40*1 + 20*4 = 290.
    assert_eq!(scalar("SUMX(Sales, ROWNUMBER(Sales, ORDERBY(Sales[Amount], DESC)) * Sales[Amount])"), Scalar::Decimal(290.0));
}

#[test]
fn rank_default_blanks_form_their_own_group_between_negatives_and_zero() {
    let mut model = model();
    model.tables.push(ModelTable {
        name: "U".into(),
        columns: vec![
            ModelColumn { name: "Value".into(), data_type: Some("Int64".into()) },
            ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) },
        ],
        rows: vec![
            vec![Scalar::Integer(-1), Scalar::Integer(0)],
            vec![Scalar::Integer(0), Scalar::Integer(1)],
            vec![Scalar::Blank, Scalar::Integer(2)],
            vec![Scalar::Integer(0), Scalar::Integer(3)],
        ],
    });
    model.parse_formulas().expect("model parses");
    assert_eq!(eval_on(&model, "SUMX(U, RANK(DENSE, U, ORDERBY(U[Value])))"), Ok(Scalar::Decimal(9.0)));
    assert_eq!(eval_on(&model, "SUMX(U, RANK(DENSE, U, ORDERBY(U[Value], DESC)))"), Ok(Scalar::Decimal(7.0)));
    assert_eq!(eval_on(&model, "SUMX(U, RANK(DENSE, U, ORDERBY(U[Value]), LAST))"), Ok(Scalar::Decimal(8.0)));
}

#[test]
fn rank_handles_ties_and_dense_mode() {
    // Amounts [10, 30, 20, 40, 20]: SKIP ranks are [1, 4, 2, 5, 2] = 14.
    assert_eq!(scalar("SUMX(Sales, RANK(SKIP, Sales, ORDERBY(Sales[Amount])))"), Scalar::Decimal(14.0));
    // DENSE ranks are [1, 3, 2, 4, 2] = 12.
    assert_eq!(scalar("SUMX(Sales, RANK(DENSE, Sales, ORDERBY(Sales[Amount])))"), Scalar::Decimal(12.0));
    // The default is SKIP.
    assert_eq!(scalar("SUMX(Sales, RANK(Sales, ORDERBY(Sales[Amount])))"), Scalar::Decimal(14.0));
}

#[test]
fn window_default_relation_and_row_identity_use_collation_and_origins() {
    let mut model = model();
    model.tables.push(ModelTable {
        name: "T".into(),
        columns: vec![
            ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
            ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) },
            ModelColumn { name: "Name".into(), data_type: Some("String".into()) },
            ModelColumn { name: "Value".into(), data_type: Some("Double".into()) },
        ],
        rows: vec![
            vec![Scalar::Integer(10), Scalar::Integer(1), Scalar::String("East".into()), Scalar::Blank],
            vec![Scalar::Integer(10), Scalar::Integer(2), Scalar::String("east".into()), Scalar::Integer(0)],
            vec![Scalar::Integer(20), Scalar::Integer(3), Scalar::String("North".into()), Scalar::Integer(1)],
        ],
    });
    model.parse_formulas().expect("model parses");

    assert_eq!(
        eval_on(&model, "SUMX(VALUES(T[Amount]), RANK(SKIP, ORDERBY(T[Amount])))"),
        Ok(Scalar::Decimal(3.0)),
        "the default relation is the distinct projected relation, so 10/20 rank 1/2"
    );
    let rows = eval_table_on(&model, "ADDCOLUMNS(T, \"N\", ROWNUMBER(T, ORDERBY(T[Amount])))").expect("rownumber table");
    let number_column = rows.column_index("N").expect("N column");
    let numbers: Vec<&Scalar> = rows.rows.iter().filter_map(|row| row.get(number_column)).collect();
    assert_eq!(numbers, vec![&Scalar::Integer(1), &Scalar::Integer(2), &Scalar::Integer(3)], "duplicate source rows keep distinct origins");
    assert_eq!(eval_on(&model, "SUMX(T, RANK(DENSE, T, ORDERBY(T[Name])))"), Ok(Scalar::Decimal(4.0)), "East and east tie under DAX collation");
    assert_eq!(
        eval_on(&model, "SUMX(T, ROWNUMBER(T, ORDERBY(T[Key]), PARTITIONBY(T[Name])))"),
        Ok(Scalar::Decimal(4.0)),
        "East and east share one partition under DAX collation"
    );
    assert_eq!(
        eval_on(&model, "SUMX(VALUES(T[Value]), ROWNUMBER(T, ORDERBY(T[Value]), FIRST))"),
        Ok(Scalar::Decimal(6.0)),
        "BLANK and zero remain distinct rows when matching the current row"
    );
    assert_eq!(
        eval_on(&model, "SUMX(VALUES(T[Amount]), RANK(DENSE, T, ORDERBY(T[Amount])))"),
        Ok(Scalar::Decimal(3.0)),
        "RANK shares the rank of every relation row matching an origin-free frame"
    );

    let mut duplicate = model.clone();
    duplicate.tables.push(ModelTable {
        name: "Dup".into(),
        columns: vec![
            ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
            ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) },
        ],
        rows: vec![vec![Scalar::Integer(10), Scalar::Integer(1)], vec![Scalar::Integer(10), Scalar::Integer(1)]],
    });
    duplicate.parse_formulas().expect("duplicate model parses");
    let duplicate_rows = eval_table_on(&duplicate, "ADDCOLUMNS(Dup, \"N\", ROWNUMBER(Dup, ORDERBY(Dup[Amount])))").expect("duplicate rownumber");
    let n = duplicate_rows.column_index("N").expect("N column");
    let values: Vec<&Scalar> = duplicate_rows.rows.iter().filter_map(|row| row.get(n)).collect();
    assert_eq!(values, vec![&Scalar::Integer(1), &Scalar::Integer(2)], "identical source rows still have distinct occurrences");
}

#[test]
fn window_sort_uses_collation_and_collects_nested_expression_columns() {
    let mut model = model();
    model.tables.push(ModelTable {
        name: "Pair".into(),
        columns: vec![
            ModelColumn { name: "Name".into(), data_type: Some("String".into()) },
            ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
        ],
        rows: vec![vec![Scalar::String("East".into()), Scalar::Integer(20)], vec![Scalar::String("east".into()), Scalar::Integer(10)]],
    });
    model.tables.push(ModelTable {
        name: "Nested".into(),
        columns: vec![
            ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
            ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) },
        ],
        rows: vec![
            vec![Scalar::Integer(10), Scalar::Integer(1)],
            vec![Scalar::Integer(10), Scalar::Integer(2)],
            vec![Scalar::Integer(20), Scalar::Integer(3)],
        ],
    });
    model.parse_formulas().expect("model parses");

    let partitioned = eval_table_on(&model, "ADDCOLUMNS(Pair, \"N\", ROWNUMBER(Pair, ORDERBY(Pair[Amount]), PARTITIONBY(Pair[Name])))")
        .expect("collated partition sort");
    let n = partitioned.column_index("N").expect("N column");
    let numbers: Vec<&Scalar> = partitioned.rows.iter().filter_map(|row| row.get(n)).collect();
    assert_eq!(numbers, vec![&Scalar::Integer(2), &Scalar::Integer(1)], "case-insensitive partition ties sort by the ordering key");

    assert_eq!(
        eval_on(&model, "SUMX(Nested, RANK(SKIP, ORDERBY(Nested[Amount], ASC, Nested[Key] + 0)))"),
        Ok(Scalar::Decimal(6.0)),
        "the default relation retains columns referenced inside nested ordering expressions"
    );
    assert_eq!(
        eval_on(&model, "SUMX(Nested, ROWNUMBER(Nested, ORDERBY(Nested[Amount]), PARTITIONBY(Nested[Key])))"),
        Ok(Scalar::Decimal(3.0)),
        "partitioning by a column keeps one row per partition"
    );
}

#[test]
fn window_nested_relation_exact_numeric_order_and_blank_partitions() {
    let mut model = model();
    model.tables.push(ModelTable {
        name: "Nested".into(),
        columns: vec![
            ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
            ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) },
        ],
        rows: vec![
            vec![Scalar::Integer(10), Scalar::Integer(1)],
            vec![Scalar::Integer(10), Scalar::Integer(2)],
            vec![Scalar::Integer(20), Scalar::Integer(3)],
        ],
    });
    model.tables.push(ModelTable {
        name: "BigInt".into(),
        columns: vec![ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) }],
        rows: vec![vec![Scalar::Integer(9_007_199_254_740_993)], vec![Scalar::Integer(9_007_199_254_740_992)]],
    });
    model.tables.push(ModelTable {
        name: "BigCurrency".into(),
        columns: vec![ModelColumn { name: "Amount".into(), data_type: Some("Currency".into()) }],
        rows: vec![vec![Scalar::Currency(9_007_199_254_740_993)], vec![Scalar::Currency(9_007_199_254_740_992)]],
    });
    model.tables.push(ModelTable {
        name: "BlankPart".into(),
        columns: vec![
            ModelColumn { name: "P".into(), data_type: Some("Int64".into()) },
            ModelColumn { name: "K".into(), data_type: Some("Int64".into()) },
        ],
        rows: vec![vec![Scalar::Blank, Scalar::Integer(1)], vec![Scalar::Integer(0), Scalar::Integer(2)], vec![Scalar::Blank, Scalar::Integer(3)]],
    });
    model.parse_formulas().expect("model parses");

    assert_eq!(
        eval_on(&model, "SUMX(Nested, RANK(SKIP, ORDERBY(Nested[Amount] + 0)))"),
        Ok(Scalar::Decimal(4.0)),
        "nested ordering expressions still infer the relation table"
    );
    for (table, expression) in [
        ("BigInt", "ADDCOLUMNS(BigInt, \"N\", ROWNUMBER(BigInt, ORDERBY(BigInt[Amount])))"),
        ("BigCurrency", "ADDCOLUMNS(BigCurrency, \"N\", ROWNUMBER(BigCurrency, ORDERBY(BigCurrency[Amount])))"),
    ] {
        let rows = eval_table_on(&model, expression).expect(table);
        let n = rows.column_index("N").expect("N column");
        let numbers: Vec<&Scalar> = rows.rows.iter().filter_map(|row| row.get(n)).collect();
        assert_eq!(numbers, vec![&Scalar::Integer(2), &Scalar::Integer(1)], "{table} orders large numeric values exactly");
    }
    let partitioned =
        eval_table_on(&model, "ADDCOLUMNS(BlankPart, \"N\", ROWNUMBER(BlankPart, ORDERBY(BlankPart[K]), DEFAULT, PARTITIONBY(BlankPart[P])))")
            .expect("blank partition");
    let n = partitioned.column_index("N").expect("N column");
    let numbers: Vec<&Scalar> = partitioned.rows.iter().filter_map(|row| row.get(n)).collect();
    assert_eq!(numbers, vec![&Scalar::Integer(1), &Scalar::Integer(1), &Scalar::Integer(2)], "BLANK partitions sort contiguously");
}

#[test]
fn rank_and_rownumber_partition_and_order_blanks() {
    // Partitions by region: East [10 -> 1, 20 -> 2], West [30 -> 1], North [40 -> 1],
    // South [20 -> 1]; sum = 6.
    assert_eq!(scalar("SUMX(Sales, ROWNUMBER(Sales, ORDERBY(Sales[Amount]), DEFAULT, PARTITIONBY(Sales[Region])))"), Scalar::Decimal(6.0));
    // Point values are [-5, blank, 1]. DEFAULT orders the blank between -5 and 1 (position 2).
    assert_eq!(scalar("SUMX(Points, IF(Points[Value] = BLANK(), ROWNUMBER(Points, ORDERBY(Points[Value])), 0))"), Scalar::Decimal(2.0));
    // LAST puts the blank at the end, FIRST at the beginning.
    assert_eq!(scalar("SUMX(Points, IF(Points[Value] = BLANK(), ROWNUMBER(Points, ORDERBY(Points[Value]), LAST), 0))"), Scalar::Decimal(3.0));
    assert_eq!(scalar("SUMX(Points, IF(Points[Value] = BLANK(), ROWNUMBER(Points, ORDERBY(Points[Value]), FIRST), 0))"), Scalar::Decimal(1.0));
}

#[test]
fn rank_requires_a_current_row() {
    assert!(eval("RANK(SKIP, Sales, ORDERBY(Sales[Amount]))").is_err());
    assert!(eval("RANK(\"SKIP\", Sales, ORDERBY(Sales[Amount]))").is_err());
    assert!(eval("ROWNUMBER(Sales, ORDERBY(Sales[Amount]))").is_err());
}

#[test]
fn info_storage_tables_has_the_documented_schema() {
    let table = match eval_table("INFO.STORAGETABLES()") {
        Ok(table) => table,
        Err(error) => panic!("INFO.STORAGETABLES failed: {error}"),
    };
    let names: Vec<&str> = table.columns.iter().map(|column| column.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Database_Name",
            "Cube_Name",
            "Measure_Group_Name",
            "Dimension_Name",
            "Table_ID",
            "Table_Partitions_Count",
            "Hint_Table_Type",
            "Rows_Count",
            "RIViolation_Count",
        ]
    );
    assert!(table.rows.is_empty());

    let restricted = eval_table("INFO.STORAGETABLES(\"DATABASE_NAME\", \"Sales\")").expect("restricted storage tables");
    assert_eq!(restricted.columns, table.columns);
    assert!(restricted.rows.is_empty());

    assert!(eval_table("INFO.STORAGETABLES(\"DATABASE_NAME\")").is_err());
}

#[test]
fn sample_cartesian_points_by_cover_drops_overlapping_points() {
    // 3x3 cell grid (Size 9) over x/y in [0, 2]: the two (0,0) points share a cell, and the
    // remaining points fall on distinct cells.
    let table = match eval_table("SAMPLECARTESIANPOINTSBYCOVER(9, Sales, Sales[X], Sales[Y])") {
        Ok(table) => table,
        Err(error) => panic!("sampling failed: {error}"),
    };
    assert_eq!(table.rows.len(), 3);
    assert_eq!(table.columns.len(), 6);
    let answers: Vec<Scalar> = table.rows.iter().filter_map(|row| row.get(3).cloned()).collect();
    assert_eq!(answers, vec![Scalar::Integer(0), Scalar::Integer(1), Scalar::Integer(2)]);

    // A 10x10 grid keeps one point per distinct coordinate, so only the exact duplicate is gone.
    let fine = eval_table("SAMPLECARTESIANPOINTSBYCOVER(100, Sales, Sales[X], Sales[Y])").expect("fine sample");
    assert_eq!(fine.rows.len(), 4);

    // Large radii cover neighbouring cells, so a single point covers the whole sample space.
    let covered = eval_table("SAMPLECARTESIANPOINTSBYCOVER(9, Sales, Sales[X], Sales[Y], Sales[Radius])").expect("radius sample");
    assert_eq!(covered.rows.len(), 1);

    // MaxMinRatio clamps the smallest drawn radius to 5/2, which still covers the grid.
    let ratio = eval_table("SAMPLECARTESIANPOINTSBYCOVER(9, Sales, Sales[X], Sales[Y], Sales[Radius], 2)").expect("ratio sample");
    assert_eq!(ratio.rows.len(), 1);

    assert!(eval_table("SAMPLECARTESIANPOINTSBYCOVER(0, Sales, Sales[X], Sales[Y])").is_err());
}

#[test]
fn orderby_rank_accepts_numeric_and_boolean_directions() {
    for descending in ["0", "FALSE"] {
        let source = format!("SUMX(Sales, ROWNUMBER(Sales, ORDERBY(Sales[Amount], {descending})) * Sales[Amount])");
        assert_eq!(scalar(&source), Scalar::Decimal(290.0), "{source}");
    }
    for ascending in ["1", "TRUE"] {
        let source = format!("SUMX(Sales, ROWNUMBER(Sales, ORDERBY(Sales[Amount], {ascending})) * Sales[Amount])");
        assert_eq!(scalar(&source), Scalar::Decimal(430.0), "{source}");
    }
    // A constant in the expression position remains a sort key rather than becoming a direction.
    assert_eq!(scalar("SUMX(Sales, ROWNUMBER(Sales, ORDERBY(1, Sales[Amount])) * Sales[Amount])"), Scalar::Decimal(430.0));
}
