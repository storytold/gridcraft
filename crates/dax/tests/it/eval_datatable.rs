//! Evaluator tests for `DATATABLE`'s data cells.
//!
//! DAX documents the data values as constants: they "cannot refer to columns, tables,
//! relationships, or anything else". A cell that names model data would read the active row,
//! so the table would depend on where it is evaluated.

use gridcraft_dax::model::{DataModel, ModelColumn, ModelTable};
use gridcraft_dax::value::{Scalar, TableValue};
use gridcraft_dax::{Binder, Evaluator, parse_expression};

fn model() -> DataModel {
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Sales".into(),
            columns: vec![
                ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
            ],
            rows: vec![vec![Scalar::String("East".into()), Scalar::Decimal(10.0)], vec![Scalar::String("West".into()), Scalar::Decimal(20.0)]],
        }],
        relationships: Vec::new(),
        measures: Vec::new(),
    };
    model.parse_formulas().expect("model parses");
    model
}

fn eval_table(src: &str) -> Result<TableValue, String> {
    let model = model();
    let evaluator = Evaluator::new(&model).map_err(|error| error.to_string())?;
    let expr = parse_expression(src).map_err(|error| error.to_string())?;
    let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string())?;
    evaluator.evaluate_table(&bound).map_err(|error| error.to_string())
}

#[test]
fn a_cell_that_names_model_data_is_rejected() {
    // A column reference in a cell would read the active row, so the result would depend on
    // the row context.
    let error = eval_table(r#"DATATABLE("Q", INTEGER, {{Sales[Amount]}})"#).expect_err("a column cell is rejected");
    assert!(error.contains("constant"), "{error}");
    // The same holds for a table, an unqualified column and a measure.
    for source in [r#"DATATABLE("Q", INTEGER, {{Sales}})"#, r#"DATATABLE("Q", INTEGER, {{[Amount]}})"#] {
        let error = eval_table(source).expect_err("a model reference is rejected");
        assert!(error.contains("constant"), "{source}: {error}");
    }
}

#[test]
fn a_cell_that_computes_a_value_is_rejected() {
    // A model-free computed expression is not a data value: the cell must name a constant, so
    // a table expression evaluated inside a cell is rejected as well.
    for source in [
        r#"DATATABLE("Q", INTEGER, {{COUNTROWS(ROW("X", 1))}})"#,
        r#"DATATABLE("Q", INTEGER, {{1 + 1}})"#,
        r#"DATATABLE("Q", BOOLEAN, {{NOT TRUE}})"#,
    ] {
        let error = eval_table(source).expect_err("a computed cell is rejected");
        assert!(error.contains("constant"), "{source}: {error}");
    }
}

#[test]
fn out_of_range_numeric_integer_cells_are_rejected() {
    // A finite number outside the i64 range must be rejected, not saturated to i64::MAX/MIN.
    for source in [r#"DATATABLE("A", INTEGER, {{100000000000000000000.0}})"#, r#"DATATABLE("A", INTEGER, {{-100000000000000000000.0}})"#] {
        let error = eval_table(source).expect_err("outside the INTEGER range");
        assert!(error.contains("INTEGER"), "{source}: {error}");
    }
    let table = eval_table(r#"DATATABLE("A", INTEGER, {{-9223372036854775808.0}})"#).expect("i64::MIN is inclusive");
    assert_eq!(table.rows[0][0], Scalar::Integer(i64::MIN));
}

#[test]
fn datatable_applies_declared_column_types() {
    // Declared types are enforced instead of keeping whatever scalar the cell evaluated to.
    for source in [r#"DATATABLE("A", INTEGER, {{"not a number"}})"#, r#"DATATABLE("A", "INTEGER", {{"not a number"}})"#] {
        let error = eval_table(source).expect_err("a string is not an INTEGER");
        assert!(error.contains("INTEGER"), "{source}: {error}");
    }
    // A numeric literal declared INTEGER is converted to an integer cell.
    let table = eval_table(r#"DATATABLE("A", INTEGER, {{2.0}})"#).expect("converted integer");
    assert_eq!(table.rows[0][0], Scalar::Integer(2));
    // BLANK stays valid for every column type.
    let table = eval_table(r#"DATATABLE("A", INTEGER, {{BLANK()}})"#).expect("a blank stays blank");
    assert_eq!(table.rows[0][0], Scalar::Blank);
    // An exact integer cell is not converted through f64, in either type spelling.
    for source in [r#"DATATABLE("A", INTEGER, {{9007199254740993}})"#, r#"DATATABLE("A", "INTEGER", {{9007199254740993}})"#] {
        let table = eval_table(source).expect("exact integer cell");
        assert_eq!(table.rows[0][0], Scalar::Integer(9007199254740993), "{source}");
    }
    // Integer-form text parses directly as i64; beyond 2^53 it stays exact and out-of-range text
    // is rejected rather than falling back to a float.
    let table = eval_table(r#"DATATABLE("A", INTEGER, {{"9007199254740993"}})"#).expect("exact integer text");
    assert_eq!(table.rows[0][0], Scalar::Integer(9007199254740993));
    for source in [r#"DATATABLE("A", INTEGER, {{"99999999999999999999"}})"#, r#"DATATABLE("A", INTEGER, {{"2.5"}})"#] {
        let error = eval_table(source).expect_err("invalid integer text is rejected");
        assert!(error.contains("INTEGER"), "{source}: {error}");
    }
}

#[test]
fn datatable_rejects_rows_that_do_not_match_the_schema() {
    // A row must be a tuple/brace row of the declared width; skipped entries or extra cells
    // must not silently drop data.
    for source in [r#"DATATABLE("A", INTEGER, {1, {2}})"#, r#"DATATABLE("A", INTEGER, {{1, 2}})"#] {
        let error = eval_table(source).expect_err("malformed row is rejected");
        assert!(error.contains("DATATABLE"), "{source}: {error}");
    }
}

#[test]
fn constant_cells_are_accepted() {
    // Literals and constant expressions are the documented data values.
    let table = eval_table(r#"DATATABLE("Name", STRING, "Ordinal", INTEGER, {{"Small", 1}, {"Medium", 2}})"#).expect("literal cells");
    assert_eq!(table.rows.len(), 2);
    assert_eq!(table.rows[0][0], Scalar::String("Small".into()));
    assert_eq!(table.rows[0][1], Scalar::Integer(1));
    // A sign on a numeric literal is still a literal.
    let table = eval_table(r#"DATATABLE("N", INTEGER, {{-1}, {+2}})"#).expect("signed literal cells");
    assert_eq!(table.rows, vec![vec![Scalar::Integer(-1)], vec![Scalar::Integer(2)]]);
    // A constant expression such as DATE(...) is a constant too.
    let table = eval_table(r#"DATATABLE("Day", DATETIME, {{DATE(2024, 1, 2)}}) "#).expect("a DATE cell");
    assert_eq!(table.rows.len(), 1);
    assert_eq!(table.rows[0][0], Scalar::DateTime(45293.0));
    // A blank is a constant as well.
    let table = eval_table(r#"DATATABLE("Name", STRING, "Ordinal", INTEGER, {{BLANK(), 1}})"#).expect("a blank cell");
    assert_eq!(table.rows.len(), 1);
    assert_eq!(table.rows[0][0], Scalar::Blank);
}

#[test]
fn a_datetime_cell_can_add_constant_date_and_time() {
    // Microsoft documents `DATE(...) + TIME(...)` as a DATATABLE data value: both operands are
    // constants, so the cell still names a value rather than computing over model data.
    let table = eval_table(r#"DATATABLE("When", DATETIME, {{DATE(2024, 1, 2) + TIME(14, 30, 0)}})"#).expect("a DATE + TIME cell");
    let serial = match table.rows[0][0] {
        Scalar::DateTime(serial) | Scalar::Decimal(serial) => serial,
        ref other => panic!("expected a DateTime cell, got {other:?}"),
    };
    assert!((serial - 45293.6041666667).abs() < 1e-6, "unexpected serial {serial}");
    // The exception is specifically a date call plus a time call; two calendar dates or two
    // times are computed expressions, not the documented constant form.
    for source in [
        r#"DATATABLE("When", DATETIME, {{DATE(2024, 1, 1) + DATE(2024, 1, 2)}})"#,
        r#"DATATABLE("When", DATETIME, {{TIME(1, 0, 0) + TIME(2, 0, 0)}})"#,
    ] {
        let error = eval_table(source).expect_err("only DATE + TIME is accepted");
        assert!(error.contains("constant"), "{source}: {error}");
    }
    // Ordinary arithmetic over literals is still a computed cell, not a constant.
    let error = eval_table(r#"DATATABLE("Q", INTEGER, {{1 + 1}})"#).expect_err("arithmetic is rejected");
    assert!(error.contains("constant"), "{error}");
}

#[test]
fn datatable_validates_the_schema_and_normalizes_aliases() {
    // Unknown types are rejected even when every cell is BLANK.
    for source in [r#"DATATABLE("A", BOGUS, {{BLANK()}})"#, r#"DATATABLE("A", DATE, {{DATE(2024, 1, 1)}})"#] {
        let error = eval_table(source).expect_err("unknown type is rejected");
        assert!(error.contains("DATATABLE"), "{source}: {error}");
    }
    // A bare identifier in the name position is rejected rather than skipped.
    let error = eval_table(r#"DATATABLE(Name, INTEGER, {{1}})"#).expect_err("bare column name is rejected");
    assert!(error.contains("DATATABLE"), "{error}");
    // Every documented alias has a conversion arm: INT64 is an integer and LOGICAL is boolean.
    let table = eval_table(r#"DATATABLE("A", INT64, "B", LOGICAL, {{2.0, 1}})"#).expect("alias conversion");
    assert_eq!(table.columns[0].name, "A");
    assert_eq!(table.columns[1].name, "B");
    assert_eq!(table.rows[0][0], Scalar::Integer(2));
    assert_eq!(table.rows[0][1], Scalar::Boolean(true));
    // CURRENCY, DECIMAL and its FIXEDDECIMAL alias return the fixed-point currency value rounded
    // to four decimals.
    let table =
        eval_table(r#"DATATABLE("A", CURRENCY, "B", DECIMAL, "C", FIXEDDECIMAL, {{1.23456, 1.23456, 1.23456}})"#).expect("currency conversion");
    assert_eq!(table.rows[0][0], Scalar::Currency(12_346));
    assert_eq!(table.rows[0][1], Scalar::Currency(12_346));
    assert_eq!(table.rows[0][2], Scalar::Currency(12_346));
    // DOUBLE stays on the floating-point path.
    let table = eval_table(r#"DATATABLE("A", DOUBLE, {{1.23456}})"#).expect("double conversion");
    assert_eq!(table.rows[0][0], Scalar::Decimal(1.23456));
    // Integer inputs keep their exact value when converted to currency.
    let table = eval_table(r#"DATATABLE("A", CURRENCY, {{900719925474099}})"#).expect("exact integer currency");
    assert_eq!(table.rows[0][0], Scalar::Currency(9_007_199_254_740_990_000));
}

#[test]
fn datatable_currency_text_keeps_full_precision() {
    // A text cell converts directly to the four-decimal scaled integer: through f64 the value
    // 900719925474099.0001 would round to 900719925474099.0 and store 9007199254740990000
    // (9007199254740989952 before the range check).
    let table = eval_table(r#"DATATABLE("A", CURRENCY, "B", DECIMAL, {{"900719925474099.0001", "900719925474099.0001"}})"#)
        .expect("currency text conversion");
    assert_eq!(table.rows[0][0], Scalar::Currency(9_007_199_254_740_990_001));
    assert_eq!(table.rows[0][1], Scalar::Currency(9_007_199_254_740_990_001));
    // The four-decimal rounding rule still applies to text, in both signs.
    let table = eval_table(r#"DATATABLE("A", CURRENCY, {{"1.23456"}})"#).expect("text rounds to four decimals");
    assert_eq!(table.rows[0][0], Scalar::Currency(12_346));
    let table = eval_table(r#"DATATABLE("A", CURRENCY, {{"-1.23456"}})"#).expect("negative text rounds to four decimals");
    assert_eq!(table.rows[0][0], Scalar::Currency(-12_346));
}

#[test]
fn datatable_currency_text_normalizes_redundant_digits_and_handles_extreme_exponents() {
    // Redundant zeros do not change the value: "1." followed by 40 zeros is still 1.
    let table =
        eval_table(r#"DATATABLE("A", CURRENCY, {{"1.0000000000000000000000000000000000000000"}})"#).expect("redundant fractional zeros are ignored");
    assert_eq!(table.rows[0][0], Scalar::Currency(10_000));
    // A large mantissa shifted down by the exponent still converts exactly.
    let table = eval_table(r#"DATATABLE("A", CURRENCY, {{"10000000000000000000000000000000e-35"}})"#).expect("mantissa and exponent combine exactly");
    assert_eq!(table.rows[0][0], Scalar::Currency(1));
    // An exponent beyond the scaled range is rejected instead of overflowing or wrapping.
    let error = eval_table(r#"DATATABLE("A", CURRENCY, {{"1e2147483647"}})"#).expect_err("out-of-range exponent is rejected");
    assert!(error.contains("CURRENCY"), "{error}");
    // Tiny text rounds to zero, and a half unit rounds away from zero.
    let table = eval_table(r#"DATATABLE("A", CURRENCY, {{"1e-100"}})"#).expect("tiny value rounds to zero");
    assert_eq!(table.rows[0][0], Scalar::Currency(0));
    let table = eval_table(r#"DATATABLE("A", CURRENCY, {{"0.00005"}})"#).expect("half rounds away from zero");
    assert_eq!(table.rows[0][0], Scalar::Currency(1));
}

#[test]
fn datatable_datetime_cells_accept_date_text() {
    // Microsoft's DATATABLE reference lists `"2009-04-15 02:45:21"` as a valid value.
    let table = eval_table(r#"DATATABLE("When", DATETIME, {{"2009-04-15 02:45:21"}})"#).expect("date text");
    let serial = match table.rows[0][0] {
        Scalar::DateTime(serial) | Scalar::Decimal(serial) => serial,
        ref other => panic!("expected a DateTime cell, got {other:?}"),
    };
    let expected = eval_table(r#"DATATABLE("When", DATETIME, {{DATE(2009, 4, 15) + TIME(2, 45, 21)}})"#).expect("date + time");
    let other = match expected.rows[0][0] {
        Scalar::DateTime(serial) | Scalar::Decimal(serial) => serial,
        ref other => panic!("expected a DateTime cell, got {other:?}"),
    };
    assert!((serial - other).abs() < 1e-9, "date text {serial} vs DATE + TIME {other}");
    // Numeric serials and DateTime values keep working.
    let table = eval_table(r#"DATATABLE("When", DATETIME, {{43835.5}})"#).expect("numeric serial");
    let serial = match table.rows[0][0] {
        Scalar::DateTime(serial) | Scalar::Decimal(serial) => serial,
        ref other => panic!("expected a DateTime cell, got {other:?}"),
    };
    assert_eq!(serial, 43835.5);
}
