//! Semantic audit regressions.
//!
//! Each test pins a documented DAX result that the evaluator used to get wrong. The expected
//! values come from the function contracts in `crates/dax/src/functions/` and from Microsoft's
//! DAX reference; the regression names say which rule is being held.
//!
//! Covered: BLANK's empty-string comparison, `CALCULATE` filters written with `IN` and its
//! removal modifiers, `IF`'s Boolean condition, and the BLANK/Boolean/error propagation rules the
//! audit depends on. The per-function cases (`TRIM`, `MOD`, `ROUNDUP`/`ROUNDDOWN`, `DATEDIFF`,
//! `TIME`, `WEEKDAY`) live with the evaluator families that implement them, under
//! `tests/eval_*.rs`.

use gridcraft_dax::model::{DataModel, ModelColumn, ModelTable};
use gridcraft_dax::value::Scalar;
use gridcraft_dax::{Binder, Evaluator, parse_expression};

fn model() -> DataModel {
    let mut model = DataModel { tables: Vec::new(), relationships: Vec::new(), measures: Vec::new() };
    model.parse_formulas().expect("model parses");
    model
}

/// One table with a text column and a numeric column, enough for CALCULATE filter tests.
fn sales_model() -> DataModel {
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Sales".into(),
            columns: vec![
                ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
            ],
            rows: vec![
                vec![Scalar::String("East".into()), Scalar::Decimal(10.0)],
                vec![Scalar::String("West".into()), Scalar::Decimal(20.0)],
                vec![Scalar::String("East".into()), Scalar::Decimal(30.0)],
                vec![Scalar::String("North".into()), Scalar::Decimal(40.0)],
                vec![Scalar::String("South".into()), Scalar::Decimal(50.0)],
            ],
        }],
        relationships: Vec::new(),
        measures: Vec::new(),
    };
    model.parse_formulas().expect("model parses");
    model
}

fn eval_in_sales(source: &str) -> Scalar {
    let model = sales_model();
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression(source).expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    evaluator.evaluate(&bound).expect("evaluate")
}

fn eval(source: &str) -> Scalar {
    let model = model();
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression(source).expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    evaluator.evaluate(&bound).expect("evaluate")
}

fn error(source: &str) -> String {
    let model = model();
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression(source).expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    evaluator.evaluate(&bound).expect_err("evaluate must fail").message
}

fn number(source: &str) -> f64 {
    eval(source).to_number().unwrap_or_else(|| panic!("{source} is not numeric: {:?}", eval(source)))
}

#[test]
fn blank_boolean_and_error_propagation() {
    // BLANK coerces to 0 in arithmetic and comparisons, but multiplying by BLANK stays BLANK.
    assert_eq!(number("BLANK() + 1"), 1.0);
    assert_eq!(eval("BLANK() * 5"), Scalar::Blank);
    assert_eq!(eval("BLANK() = 0"), Scalar::Boolean(true));
    assert_eq!(eval("BLANK() == 0"), Scalar::Boolean(false));
    assert_eq!(eval("BLANK() & \"x\""), Scalar::String("x".into()));
    assert_eq!(eval("ISBLANK(BLANK())"), Scalar::Boolean(true));
    // Booleans are 1/0 in arithmetic.
    assert_eq!(number("TRUE() + 1"), 2.0);
    // The model engine divides by zero without an error: BLANK for 0/0 and the numerator's sign
    // of infinity otherwise (Excel's worksheet gives #DIV/0!, DAX does not).
    assert_eq!(eval("ISERROR(1/0)"), Scalar::Boolean(false));
    assert_eq!(eval("5 / 0"), Scalar::Decimal(f64::INFINITY));
    assert_eq!(eval("-5 / 0"), Scalar::Decimal(f64::NEG_INFINITY));
    assert_eq!(eval("0 / 0"), Scalar::Blank);
    assert_eq!(eval("BLANK() / BLANK()"), Scalar::Blank);
    assert_eq!(eval("5 / BLANK()"), Scalar::Decimal(f64::INFINITY));
    assert_eq!(eval("BLANK() + BLANK()"), Scalar::Blank);
    assert_eq!(eval("BLANK() - BLANK()"), Scalar::Blank);
    // Errors still stay errors unless a handler catches them.
    assert_eq!(eval("ISERROR(1)"), Scalar::Boolean(false));
    assert!(error("ERROR(\"boom\")").contains("boom"));
    assert_eq!(number("IFERROR(1/0, 42)"), f64::INFINITY);
    assert_eq!(eval("IFERROR(ERROR(\"boom\"), 42)"), Scalar::Integer(42));
    assert_eq!(eval("DIVIDE(1, 0)"), Scalar::Blank);
    assert_eq!(eval("DIVIDE(1, 0, 99)"), Scalar::Integer(99));
    assert_eq!(number("DIVIDE(1, 2)"), 0.5);
}

#[test]
fn blank_compares_as_empty_text_and_as_zero() {
    // Excel's DAX: BLANK converts to an empty string against text and to 0 against a number.
    // `BLANK () = ""` is TRUE in Excel (observed through the Power Pivot model connection).
    assert_eq!(eval("BLANK() = \"\""), Scalar::Boolean(true));
    assert_eq!(eval("\"\" = BLANK()"), Scalar::Boolean(true));
    assert_eq!(eval("BLANK() <> \"\""), Scalar::Boolean(false));
    assert_eq!(eval("BLANK() = \"x\""), Scalar::Boolean(false));
    assert_eq!(eval("\"x\" = BLANK()"), Scalar::Boolean(false));
    assert_eq!(eval("BLANK() = 0"), Scalar::Boolean(true));
    assert_eq!(eval("BLANK() = BLANK()"), Scalar::Boolean(true));
    // BLANK converts to FALSE against a logical value, so the comparison is TRUE. This case was
    // not covered by the Excel sample (BLANK has no worksheet equivalent); it follows the same
    // convert-to-the-other-operand rule as the two above.
    assert_eq!(eval("BLANK() = FALSE()"), Scalar::Boolean(true));
}

#[test]
fn calculate_filter_accepts_an_in_list() {
    // East (10 + 30) plus West (20).
    assert_eq!(eval_in_sales(r#"CALCULATE(SUM(Sales[Amount]), Sales[Region] IN { "East", "West" })"#), Scalar::Decimal(60.0));
    // A list of one.
    assert_eq!(eval_in_sales(r#"CALCULATE(SUM(Sales[Amount]), Sales[Region] IN { "North" })"#), Scalar::Decimal(40.0));
    // Duplicates in the list do not double-count rows.
    assert_eq!(eval_in_sales(r#"CALCULATE(SUM(Sales[Amount]), Sales[Region] IN { "East", "East", "East" })"#), Scalar::Decimal(40.0));
    // A value that is not in the column filters everything out.
    assert_eq!(eval_in_sales(r#"CALCULATE(SUM(Sales[Amount]), Sales[Region] IN { "Nowhere" })"#), Scalar::Blank);
    // IN over a single-column table expression.
    assert_eq!(
        eval_in_sales(r#"CALCULATE(SUM(Sales[Amount]), Sales[Region] IN FILTER(VALUES(Sales[Region]), Sales[Region] <> "East"))"#),
        Scalar::Decimal(110.0)
    );
    // The filter form follows DAX equality too: the Decimal column matches an Integer literal.
    assert_eq!(eval_in_sales(r#"CALCULATE(SUM(Sales[Amount]), Sales[Amount] IN { 10 })"#), Scalar::Decimal(10.0));
    // The scalar IN operator keeps working.
    assert_eq!(eval("1 IN { 1, 2 }"), Scalar::Boolean(true));
    assert_eq!(eval("3 IN { 1, 2 }"), Scalar::Boolean(false));
}

#[test]
fn if_requires_a_boolean_condition() {
    // Excel rejects a condition it cannot read as logical; it does not take the false branch.
    assert!(error(r#"IF("x", 1, 2)"#).contains("IF argument 1 must be Boolean"));
    assert!(error(r#"IF("x", 1, 2)"#).contains("String"));
    // The documented conditions still work: TRUE, FALSE and BLANK (which converts to FALSE).
    assert_eq!(eval("IF(TRUE(), 1, 2)"), Scalar::Integer(1));
    assert_eq!(eval("IF(FALSE(), 1, 2)"), Scalar::Integer(2));
    assert_eq!(eval("IF(BLANK(), 1, 2)"), Scalar::Integer(2));
    assert_eq!(eval("IF(1 > 0, 1, 2)"), Scalar::Integer(1));
}

#[test]
fn strict_equality_compares_values_and_keeps_blank_strict() {
    // `==` is strict only about BLANK; every other pair follows DAX comparison, so a number
    // compares by value and text ignores case.
    assert_eq!(eval("2 == 2.0"), Scalar::Boolean(true));
    assert_eq!(eval("1 == 2"), Scalar::Boolean(false));
    assert_eq!(eval("\"a\" == \"A\""), Scalar::Boolean(true));
    assert_eq!(eval("BLANK() == BLANK()"), Scalar::Boolean(true));
    assert_eq!(eval("BLANK() == 0"), Scalar::Boolean(false));
    assert_eq!(eval("BLANK() == \"\""), Scalar::Boolean(false));
    // `=` keeps coercing BLANK, as before.
    assert_eq!(eval("BLANK() = 0"), Scalar::Boolean(true));
}

#[test]
fn strict_equality_matches_a_decimal_column_against_an_integer_literal() {
    // A Decimal column compared with an integer literal compares numerically: `Sales[Amount]` is
    // `Scalar::Decimal`, the literal `Scalar::Integer`.
    assert_eq!(eval_in_sales("COUNTROWS(FILTER(Sales, Sales[Amount] == 10))"), Scalar::Integer(1));
    assert_eq!(eval_in_sales("COUNTROWS(FILTER(Sales, Sales[Region] == \"east\"))"), Scalar::Integer(2));
    // `strict_eq` keeps text case-sensitive but joins numeric keys across variants, so a
    // relationship whose keys are Integer on one side and Decimal on the other still matches.
    assert!(gridcraft_dax::Scalar::Integer(2).strict_eq(&Scalar::Decimal(2.0)));
    assert!(!gridcraft_dax::Scalar::Integer(2).strict_eq(&Scalar::Decimal(2.5)));
    assert!(!Scalar::String("a".into()).strict_eq(&Scalar::String("A".into())));
    // Beyond 2^53 two integers share an `f64`, and they must stay distinct keys.
    assert!(!Scalar::Integer(9_007_199_254_740_992).strict_eq(&Scalar::Integer(9_007_199_254_740_993)));
    // A large key still matches itself, in the same variant and through currency.
    assert!(Scalar::Integer(9_007_199_254_740_993).strict_eq(&Scalar::Integer(9_007_199_254_740_993)));
    assert!(Scalar::Currency(9_007_199_254_740_993).strict_eq(&Scalar::Currency(9_007_199_254_740_993)));
}

#[test]
fn calculate_applies_removal_modifiers_before_its_filters() {
    // `ALL(Sales)` clears the outer context first, whatever its position, and the explicit filters
    // then apply: both argument orders leave the Region filter in force.
    assert_eq!(eval_in_sales("CALCULATE(COUNTROWS(Sales), Sales[Region] = \"East\", ALL(Sales))"), Scalar::Integer(2));
    assert_eq!(eval_in_sales("CALCULATE(COUNTROWS(Sales), ALL(Sales), Sales[Region] = \"East\")"), Scalar::Integer(2));
    // ALL on a column clears only that column, so the Amount filter survives.
    assert_eq!(eval_in_sales("CALCULATE(COUNTROWS(Sales), Sales[Amount] = 10, ALL(Sales[Region]))"), Scalar::Integer(1));
}

#[test]
fn large_integers_stay_exact_in_comparison_and_joins() {
    // 2^53 and 2^53 + 1 are distinct integers even though one `f64` represents both.
    assert_eq!(Scalar::Integer(9_007_199_254_740_992).compare(&Scalar::Integer(9_007_199_254_740_993)), Some(std::cmp::Ordering::Less));
    assert_eq!(Scalar::Integer(9_007_199_254_740_993).compare(&Scalar::Integer(9_007_199_254_740_992)), Some(std::cmp::Ordering::Greater));
    assert_eq!(Scalar::Currency(9_007_199_254_740_993).compare(&Scalar::Currency(9_007_199_254_740_992)), Some(std::cmp::Ordering::Greater));
    // A decimal key that is exactly a whole number still joins that integer key above 2^53.
    assert!(Scalar::Integer(18_014_398_509_481_984).strict_eq(&Scalar::Decimal(18_014_398_509_481_984.0)));
    // The next integer up cannot be represented by that decimal, so it must not join.
    assert!(!Scalar::Integer(18_014_398_509_481_985).strict_eq(&Scalar::Decimal(18_014_398_509_481_984.0)));
}

#[test]
fn calculate_intersects_sibling_predicates_on_one_column() {
    // Both predicates apply: the second narrows the first instead of replacing it. Amounts are
    // 10, 20, 30, 40 and 50, so only 30 and 40 satisfy both.
    assert_eq!(eval_in_sales("COUNTROWS(CALCULATETABLE(Sales, Sales[Amount] > 20, Sales[Amount] < 45))"), Scalar::Integer(2));
    // The predicates are independent, so an empty intersection filters everything out; COUNTROWS
    // reports BLANK for an empty table in this engine.
    assert_eq!(eval_in_sales("CALCULATE(COUNTROWS(Sales), Sales[Amount] = 10, Sales[Amount] > 20)"), Scalar::Blank);
    // One predicate still overrides the filter the call inherited from an enclosing CALCULATE.
    assert_eq!(eval_in_sales("CALCULATE(CALCULATE(COUNTROWS(Sales), Sales[Amount] = 10), Sales[Amount] > 20)"), Scalar::Integer(1));
}

#[test]
fn removefilters_without_an_argument_clears_every_filter() {
    // `REMOVEFILTERS ()` removes the outer `Amount = 10`; without the zero-argument branch the
    // modifier did nothing and the concatenation still saw one row.
    assert_eq!(
        eval_in_sales("CALCULATE(CALCULATE(CONCATENATEX(Sales, Sales[Region], \",\"), REMOVEFILTERS()), Sales[Amount] = 10)"),
        Scalar::String("East,West,East,North,South".into())
    );
}

#[test]
fn keepfilters_composes_with_a_sibling_predicate() {
    // Amounts are 10, 20, 30, 40 and 50. Both restrictions apply in either argument order:
    // KEEPFILTERS does not let the later predicate replace the column.
    assert_eq!(eval_in_sales("CALCULATE(COUNTROWS(Sales), KEEPFILTERS(Sales[Amount] > 20), Sales[Amount] < 45)"), Scalar::Integer(2));
    assert_eq!(eval_in_sales("CALCULATE(COUNTROWS(Sales), Sales[Amount] < 45, KEEPFILTERS(Sales[Amount] > 20))"), Scalar::Integer(2));
}

#[test]
fn table_filters_compose_with_a_sibling_predicate() {
    // A table filter and a column predicate are both CALCULATE filters, so they intersect.
    assert_eq!(eval_in_sales("CALCULATE(COUNTROWS(Sales), Sales[Amount] > 20, FILTER(Sales, Sales[Amount] < 45))"), Scalar::Integer(2));
    assert_eq!(
        eval_in_sales("CALCULATE(COUNTROWS(Sales), Sales[Amount] > 20, TREATAS({10.0, 20.0, 30.0, 40.0}, Sales[Amount]))"),
        Scalar::Integer(2)
    );
}

#[test]
fn the_integer_float_bound_is_exclusive_at_two_to_the_63() {
    // `i64::MAX as f64` rounds up to 2^63; the decimal at 2^63 is not an integer key.
    assert!(!Scalar::Integer(i64::MAX).strict_eq(&Scalar::Decimal(9_223_372_036_854_775_808.0)));
    // `-2^63` is representable and must stay matchable.
    assert!(Scalar::Integer(i64::MIN).strict_eq(&Scalar::Decimal(-9_223_372_036_854_775_808.0)));
}

#[test]
fn a_table_expression_keeps_siblings_on_the_columns_it_does_not_emit() {
    // `VALUES(Sales[Amount])` replaces only Amount; the Region predicate is still an AND term.
    assert_eq!(eval_in_sales("CALCULATE(COUNTROWS(Sales), Sales[Region] = \"East\", VALUES(Sales[Amount]))"), Scalar::Integer(2));
}

#[test]
fn all_without_arguments_clears_the_whole_filter_context() {
    // The bare `ALL()` is the documented way to clear every filter, like `REMOVEFILTERS()`.
    assert_eq!(eval_in_sales("CALCULATE(CALCULATE(COUNTROWS(Sales), ALL()), Sales[Amount] = 10)"), Scalar::Integer(5));
}

#[test]
fn keepfilters_intersects_with_the_inherited_filter_in_either_order() {
    let inherited_then_predicate = "CALCULATE(CALCULATE(COUNTROWS(Sales), Sales[Region] = \"West\", KEEPFILTERS(Sales[Region] IN {\"East\", \"West\"})), Sales[Region] = \"East\")";
    let predicate_then_inherited = "CALCULATE(CALCULATE(COUNTROWS(Sales), KEEPFILTERS(Sales[Region] IN {\"East\", \"West\"}), Sales[Region] = \"West\"), Sales[Region] = \"East\")";
    // The inherited East filter, the West predicate and the KEEPFILTERS set cannot all hold.
    assert_eq!(eval_in_sales(inherited_then_predicate), Scalar::Blank);
    assert_eq!(eval_in_sales(predicate_then_inherited), Scalar::Blank);
    // Without an inherited filter both orders select West.
    assert_eq!(
        eval_in_sales("CALCULATE(COUNTROWS(Sales), Sales[Region] = \"West\", KEEPFILTERS(Sales[Region] IN {\"East\", \"West\"}))"),
        Scalar::Integer(1)
    );
    assert_eq!(
        eval_in_sales("CALCULATE(COUNTROWS(Sales), KEEPFILTERS(Sales[Region] IN {\"East\", \"West\"}), Sales[Region] = \"West\")"),
        Scalar::Integer(1)
    );
}

/// Three rows where a two-column filter's projections admit a row the filter did not select:
/// `(East, 1)`, `(West, 2)` and `(East, 2)`.
fn paired_sales_model() -> DataModel {
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Sales".into(),
            columns: vec![
                ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
            ],
            rows: vec![
                vec![Scalar::String("East".into()), Scalar::Decimal(1.0)],
                vec![Scalar::String("West".into()), Scalar::Decimal(2.0)],
                vec![Scalar::String("East".into()), Scalar::Decimal(2.0)],
            ],
        }],
        relationships: Vec::new(),
        measures: Vec::new(),
    };
    model.parse_formulas().expect("model parses");
    model
}

fn eval_in_paired_sales(source: &str) -> Scalar {
    let model = paired_sales_model();
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression(source).expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    evaluator.evaluate(&bound).expect("evaluate")
}

#[test]
fn a_table_filter_keeps_its_row_combinations() {
    // The filter selects (East, 1) and (West, 2); the projections Region {East, West} and
    // Amount {1, 2} would also admit (East, 2).
    assert_eq!(
        eval_in_paired_sales(
            "CALCULATE(COUNTROWS(Sales), FILTER(Sales, (Sales[Region] = \"East\" && Sales[Amount] = 1) || (Sales[Region] = \"West\" && Sales[Amount] = 2)))"
        ),
        Scalar::Integer(2)
    );
}

#[test]
fn treatas_keeps_multi_column_pairs_together() {
    assert_eq!(
        eval_in_paired_sales(
            "COUNTROWS(CALCULATETABLE(Sales, TREATAS(DATATABLE(\"Region\", STRING, \"Amount\", DOUBLE, { { \"East\", 1.0 }, { \"West\", 2.0 } }), Sales[Region], Sales[Amount])))"
        ),
        Scalar::Integer(2)
    );
}

#[test]
fn keepfilters_leaves_sibling_columns_alone() {
    // KEEPFILTERS constrains Amount; the sibling Region = "West" predicate must survive the
    // inherited Region = "East" filter, in either inner order.
    assert_eq!(
        eval_in_sales("CALCULATE(CALCULATE(COUNTROWS(Sales), Sales[Region] = \"West\", KEEPFILTERS(Sales[Amount] > 0)), Sales[Region] = \"East\")"),
        Scalar::Integer(1)
    );
    assert_eq!(
        eval_in_sales("CALCULATE(CALCULATE(COUNTROWS(Sales), KEEPFILTERS(Sales[Amount] > 0), Sales[Region] = \"West\"), Sales[Region] = \"East\")"),
        Scalar::Integer(1)
    );
}

#[test]
fn keepfilters_carries_a_wrapped_table_filter_row_constraint() {
    assert_eq!(
        eval_in_paired_sales(
            "CALCULATE(COUNTROWS(Sales), KEEPFILTERS(FILTER(Sales, (Sales[Region] = \"East\" && Sales[Amount] = 1) || (Sales[Region] = \"West\" && Sales[Amount] = 2))))"
        ),
        Scalar::Integer(2)
    );
}

#[test]
fn an_ordinary_predicate_drops_the_inherited_row_constraint_on_its_column() {
    // The outer TREATAS leaves a Region = East row constraint; the inner predicate replaces the
    // Region filter with West, so the constraint must not keep the East restriction alive.
    assert_eq!(
        eval_in_sales("CALCULATE(CALCULATE(COUNTROWS(Sales), Sales[Region] = \"West\"), TREATAS({\"East\"}, Sales[Region]))"),
        Scalar::Integer(1)
    );
}

#[test]
fn keepfilters_keeps_the_inherited_pair_whatever_the_argument_order() {
    // The outer TREATAS pairs (East, 1) and (West, 2); the inner Amount = 2 predicate replaces the
    // Amount filter, but KEEPFILTERS(Amount > 0) must keep the inherited pairing in force. Both
    // argument orders therefore select only (West, 2).
    let first = "CALCULATE(CALCULATE(COUNTROWS(Sales), Sales[Amount] = 2, KEEPFILTERS(Sales[Amount] > 0)), TREATAS({ (\"East\", 1.0), (\"West\", 2.0) }, Sales[Region], Sales[Amount]))";
    let reversed = "CALCULATE(CALCULATE(COUNTROWS(Sales), KEEPFILTERS(Sales[Amount] > 0), Sales[Amount] = 2), TREATAS({ (\"East\", 1.0), (\"West\", 2.0) }, Sales[Region], Sales[Amount]))";
    assert_eq!(eval_in_paired_sales(first), Scalar::Integer(1));
    assert_eq!(eval_in_paired_sales(reversed), Scalar::Integer(1));
}

#[test]
fn keepfilters_restoration_does_not_revive_a_sibling_replacement() {
    // The outer TREATAS pairs (East, 1) and (West, 2). The inner Region = East predicate replaces
    // the Region coordinate, so only the Amount part of the pairing remains and both East rows
    // count; KEEPFILTERS(Amount > 0) must not push the full pair back in either order.
    let region_first = "CALCULATE(CALCULATE(COUNTROWS(Sales), Sales[Region] = \"East\", KEEPFILTERS(Sales[Amount] > 0)), TREATAS({ (\"East\", 1.0), (\"West\", 2.0) }, Sales[Region], Sales[Amount]))";
    let keepfilters_first = "CALCULATE(CALCULATE(COUNTROWS(Sales), KEEPFILTERS(Sales[Amount] > 0), Sales[Region] = \"East\"), TREATAS({ (\"East\", 1.0), (\"West\", 2.0) }, Sales[Region], Sales[Amount]))";
    assert_eq!(eval_in_paired_sales(region_first), Scalar::Integer(2));
    assert_eq!(eval_in_paired_sales(keepfilters_first), Scalar::Integer(2));
}

#[test]
fn filter_removal_clears_row_constraints_too() {
    let outer = |inner: &str| format!("CALCULATE({inner}, TREATAS({{ (\"East\", 1.0) }}, Sales[Region], Sales[Amount]))");
    // The argument-free removal clears the inherited pair entirely.
    assert_eq!(eval_in_paired_sales(&outer("CALCULATE(COUNTROWS(Sales), REMOVEFILTERS())")), Scalar::Integer(3));
    // A column removal projects that coordinate out and keeps the other one.
    assert_eq!(eval_in_paired_sales(&outer("CALCULATE(COUNTROWS(Sales), REMOVEFILTERS(Sales[Amount]))")), Scalar::Integer(2));
    // ALLEXCEPT keeps Region and drops Amount from the constraint.
    assert_eq!(eval_in_paired_sales(&outer("CALCULATE(COUNTROWS(Sales), ALLEXCEPT(Sales, Sales[Region]))")), Scalar::Integer(2));
}

#[test]
fn a_table_filter_keeps_a_sibling_tuple_restriction() {
    // TREATAS pairs (East, 1) and (West, 2); the later table filter replaces the inherited state
    // but not the sibling tuple, so (East, 2) stays out in either order.
    let treatas = "TREATAS({ (\"East\", 1.0), (\"West\", 2.0) }, Sales[Region], Sales[Amount])";
    let values = "VALUES(Sales[Region])";
    assert_eq!(eval_in_paired_sales(&format!("CALCULATE(COUNTROWS(Sales), {treatas}, {values})")), Scalar::Integer(2));
    assert_eq!(eval_in_paired_sales(&format!("CALCULATE(COUNTROWS(Sales), {values}, {treatas})")), Scalar::Integer(2));
}

#[test]
fn keepfilters_keeps_the_pair_when_only_some_columns_are_replaced() {
    // Two KEEPFILTERS arguments mark both columns as intersecting, so the ordinary predicates do
    // not replace the inherited pair in either order.
    let inner = |order: &str| {
        format!("CALCULATE(CALCULATE(COUNTROWS(Sales), {order}), TREATAS({{ (\"East\", 1.0), (\"West\", 2.0) }}, Sales[Region], Sales[Amount]))")
    };
    let ordinary_first = "Sales[Region] <> \"\", Sales[Amount] > 0, KEEPFILTERS(Sales[Region] <> \"\"), KEEPFILTERS(Sales[Amount] > 0)";
    let keepfilters_first = "KEEPFILTERS(Sales[Region] <> \"\"), KEEPFILTERS(Sales[Amount] > 0), Sales[Region] <> \"\", Sales[Amount] > 0";
    assert_eq!(eval_in_paired_sales(&inner(ordinary_first)), Scalar::Integer(2));
    assert_eq!(eval_in_paired_sales(&inner(keepfilters_first)), Scalar::Integer(2));
}

#[test]
fn keepfilters_discovers_the_columns_a_wrapped_table_filter_emits() {
    // KEEPFILTERS(VALUES(Amount)) protects Amount even before the table is evaluated: the ordinary
    // Amount = 2 predicate then intersects with the inherited pair instead of replacing it.
    let outer = |inner: &str| {
        format!("CALCULATE(CALCULATE(COUNTROWS(Sales), {inner}), TREATAS({{ (\"East\", 1.0), (\"West\", 2.0) }}, Sales[Region], Sales[Amount]))")
    };
    assert_eq!(eval_in_paired_sales(&outer("Sales[Amount] = 2, KEEPFILTERS(VALUES(Sales[Amount]))")), Scalar::Integer(1));
    assert_eq!(eval_in_paired_sales(&outer("KEEPFILTERS(VALUES(Sales[Amount])), Sales[Amount] = 2")), Scalar::Integer(1));
}

#[test]
fn a_table_filter_keeps_the_filters_keepfilters_protects() {
    // The inherited Amount = 1 survives the table replacement because KEEPFILTERS names Amount.
    let outer = |inner: &str| format!("CALCULATE(CALCULATE(COUNTROWS(Sales), {inner}), TREATAS({{ 1.0 }}, Sales[Amount]))");
    assert_eq!(eval_in_paired_sales(&outer("FILTER(ALL(Sales), TRUE()), KEEPFILTERS(Sales[Amount] > 0)")), Scalar::Integer(1));
    assert_eq!(eval_in_paired_sales(&outer("KEEPFILTERS(Sales[Amount] > 0), FILTER(ALL(Sales), TRUE())")), Scalar::Integer(1));
}

#[test]
fn calculate_accepts_compound_boolean_filters() {
    // AND keeps one row; OR keeps all three.
    assert_eq!(eval_in_paired_sales("CALCULATE(COUNTROWS(Sales), Sales[Region] = \"East\" && Sales[Amount] = 1)"), Scalar::Integer(1));
    assert_eq!(eval_in_paired_sales("CALCULATE(COUNTROWS(Sales), Sales[Amount] = 1 || Sales[Amount] = 2)"), Scalar::Integer(3));
}

#[test]
fn a_protected_table_filter_does_not_revive_a_replaced_sibling_coordinate() {
    // Region is replaced by its own predicate; Amount is protected by KEEPFILTERS. The table
    // filter must not restore the inherited Region coordinate, in either order.
    let outer = |inner: &str| {
        format!("CALCULATE(CALCULATE(COUNTROWS(Sales), {inner}), TREATAS({{ (\"East\", 1.0), (\"West\", 2.0) }}, Sales[Region], Sales[Amount]))")
    };
    let region_first = "Sales[Region] = \"East\", VALUES(Sales[Amount]), KEEPFILTERS(Sales[Amount] > 0)";
    let values_first = "VALUES(Sales[Amount]), Sales[Region] = \"East\", KEEPFILTERS(Sales[Amount] > 0)";
    assert_eq!(eval_in_paired_sales(&outer(region_first)), Scalar::Integer(2));
    assert_eq!(eval_in_paired_sales(&outer(values_first)), Scalar::Integer(2));
}

#[test]
fn a_currency_at_the_positive_bound_does_not_join_a_higher_decimal() {
    assert!(!Scalar::Currency(i64::MAX).strict_eq(&Scalar::Decimal(i64::MAX as f64 / 10_000.0)));
    assert!(Scalar::Currency(10_000).strict_eq(&Scalar::Decimal(1.0)));
}

#[test]
fn a_table_filter_projects_inherited_pairs_in_either_order() {
    // The table filter replaces Region, so projecting the inherited pair must drop Region before
    // the sibling predicate runs, in either argument order.
    let outer = |inner: &str| {
        format!("CALCULATE(CALCULATE(COUNTROWS(Sales), {inner}), TREATAS({{ (\"East\", 1.0), (\"West\", 2.0) }}, Sales[Region], Sales[Amount]))")
    };
    let predicate_first = "Sales[Region] = \"East\", FILTER(ALL(Sales), TRUE()), KEEPFILTERS(Sales[Amount] > 0)";
    let table_first = "FILTER(ALL(Sales), TRUE()), Sales[Region] = \"East\", KEEPFILTERS(Sales[Amount] > 0)";
    assert_eq!(eval_in_paired_sales(&outer(predicate_first)), Scalar::Integer(2));
    assert_eq!(eval_in_paired_sales(&outer(table_first)), Scalar::Integer(2));
}

#[test]
fn a_projection_frame_falls_back_to_the_outer_row_for_omitted_columns() {
    // The inner VALUES frame carries Sales lineage but only Region; Amount must come from the
    // outer Sales row of the same iterator, not fail as out of range.
    // Four distinct regions x the outer row's Amount for each of five rows.
    assert_eq!(eval_in_sales("SUMX(Sales, SUMX(VALUES(Sales[Region]), Sales[Amount]))"), Scalar::Decimal(600.0));
}

#[test]
fn keepfilters_discovers_the_columns_intersect_emits() {
    let outer = |inner: &str| {
        format!("CALCULATE(CALCULATE(COUNTROWS(Sales), {inner}), TREATAS({{ (\"East\", 1.0), (\"West\", 2.0) }}, Sales[Region], Sales[Amount]))")
    };
    assert_eq!(eval_in_paired_sales(&outer("Sales[Amount] = 2, KEEPFILTERS(INTERSECT(VALUES(Sales[Amount]), {2.0}))")), Scalar::Integer(1));
    assert_eq!(eval_in_paired_sales(&outer("KEEPFILTERS(INTERSECT(VALUES(Sales[Amount]), {2.0})), Sales[Amount] = 2")), Scalar::Integer(1));
}

#[test]
fn unqualified_columns_fall_back_to_outer_frames_too() {
    assert_eq!(eval_in_sales("SUMX(Sales, SUMX(VALUES(Sales[Region]), [Amount]))"), Scalar::Decimal(600.0));
}

#[test]
fn calculate_compares_two_columns_per_row() {
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Sales".into(),
            columns: vec![
                ModelColumn { name: "A".into(), data_type: Some("Int64".into()) },
                ModelColumn { name: "B".into(), data_type: Some("Int64".into()) },
            ],
            rows: vec![vec![Scalar::Integer(2), Scalar::Integer(1)], vec![Scalar::Integer(1), Scalar::Integer(2)]],
        }],
        relationships: Vec::new(),
        measures: Vec::new(),
    };
    model.parse_formulas().expect("model parses");
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression("CALCULATE(COUNTROWS(Sales), Sales[A] > Sales[B])").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    assert_eq!(evaluator.evaluate(&bound).expect("evaluate"), Scalar::Integer(1));
}

#[test]
fn keepfilters_resolves_a_table_variable_in_either_argument_order() {
    let outer = |inner: &str| {
        format!(
            "CALCULATE(VAR T = VALUES(Sales[Amount]) RETURN CALCULATE(COUNTROWS(Sales), {inner}), TREATAS({{ (\"East\", 1.0), (\"West\", 2.0) }}, Sales[Region], Sales[Amount]))"
        )
    };
    assert_eq!(eval_in_paired_sales(&outer("Sales[Amount] = 2, KEEPFILTERS(T)")), Scalar::Integer(1));
    assert_eq!(eval_in_paired_sales(&outer("KEEPFILTERS(T), Sales[Amount] = 2")), Scalar::Integer(1));
}

#[test]
fn addcolumns_does_not_turn_a_computed_name_into_model_lineage() {
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Sales".into(),
            columns: vec![
                ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
            ],
            rows: vec![vec![Scalar::String("East".into()), Scalar::Decimal(10.0)], vec![Scalar::String("East".into()), Scalar::Decimal(20.0)]],
        }],
        relationships: Vec::new(),
        measures: vec![gridcraft_dax::model::Measure {
            name: "Count Sales".into(),
            formula: "COUNTROWS(Sales)".into(),
            table: Some("Sales".into()),
            format: None,
            expr: None,
        }],
    };
    model.parse_formulas().expect("model parses");
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression("SUMX(ADDCOLUMNS(VALUES(Sales[Region]), \"Amount\", 99), [Count Sales])").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    assert_eq!(evaluator.evaluate(&bound).expect("evaluate"), Scalar::Decimal(2.0));
}

#[test]
fn mixed_all_table_and_columns_is_rejected_in_both_uses() {
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Sales".into(),
            columns: vec![
                ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                ModelColumn { name: "Country".into(), data_type: Some("String".into()) },
                ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
            ],
            rows: vec![
                vec![Scalar::String("East".into()), Scalar::String("US".into()), Scalar::Decimal(10.0)],
                vec![Scalar::String("East".into()), Scalar::String("US".into()), Scalar::Decimal(20.0)],
            ],
        }],
        relationships: Vec::new(),
        measures: Vec::new(),
    };
    model.parse_formulas().expect("model parses");
    for source in ["COUNTROWS(ALL(Sales, Sales[Region]))", "CALCULATE(COUNTROWS(Sales), ALL(Sales, Sales[Region]))"] {
        let expr = parse_expression(source).expect("parse");
        let error = Binder::new(&model).bind_expression(&expr).expect_err("mixed ALL must be rejected");
        assert!(error.message.contains("ALL") && error.message.contains("argument"), "{source}: {}", error.message);
    }
}

#[test]
fn keepfilters_uses_a_table_variables_explicit_column_mapping() {
    let outer = "CALCULATE(VAR T = ADDCOLUMNS(VALUES(Sales[Region]), \"Amount\", 99) RETURN CALCULATE(COUNTROWS(Sales), Sales[Amount] = 2, KEEPFILTERS(T)), Sales[Amount] = 1)";
    assert_eq!(eval_in_paired_sales(outer), Scalar::Integer(1));
}
