//! Every form of a defined-name reference crossed with every binding around it and every scope of
//! the name: the evaluator, the precedent walk and a full recalculation must agree on which uses
//! read a defined name and which read a LET variable or LAMBDA parameter
//! (`gridcraft_formula::may_be_bound`, the split at the last `!`, a sheet's own name before the
//! workbook's). A use the walk takes for a binding while the evaluator reads the name gets no
//! precedent and goes stale.
//!
//! Each formula is generated from one table and checked against what the rules say it reads, so a
//! disagreement shows as a wrong value, a missing precedent, a formula dynamic or static against
//! the rules, or a value a full recalculation gives otherwise.
//!
//! Every generated formula is static except those that read a name scoped to a sheet other than
//! their own (`Sheet2!Edge` written on Sheet1, `Sheet1!Edge` on Sheet2, when the sheets have their
//! own `Edge`): a LAMBDA such a name yields runs against the calling cell's sheet, not the scope
//! sheet its references are resolved against, so `Walk::name` leaves the formula dynamic. A use
//! that is a binding reads no name and stays static. The test asserts both: the cases that read
//! another sheet's own name are dynamic, and every other case is static, so a change that made
//! name readers dynamic shows here.

use super::names::{check_step, define, set_on};
use super::*;

/// The spellings of a reference to `Edge`, and of a binding around it; `Edge` stands for the
/// name of a [`Spelling`].
const FORMS: [&str; 4] = ["Edge", "Sheet1!Edge", "Sheet2!Edge", "[0]!Edge"];

/// A defined name's spelling, and the spellings of a use and of a binding in another case.
struct Spelling {
    defined: &'static str,
    /// A use in another case: the letters ASCII case folding changes only, as defined names are
    /// looked up ignoring ASCII case.
    used: &'static str,
    /// A binding in another case, read as the same name as `used` by `same_name`.
    bound: &'static str,
}

/// An ASCII name, and one whose binding differs from its use only by Unicode case folding
/// (`Ö`/`ö`, and `ẞ`/`ß`, which upper-cases to `SS`).
const SPELLINGS: [Spelling; 2] =
    [Spelling { defined: "Edge", used: "eDgE", bound: "EDGE" }, Spelling { defined: "Größe", used: "gRößE", bound: "GRÖẞE" }];

/// The cells the names read: the workbook's `Edge`, then `Sheet1`'s own and `Sheet2`'s own, by
/// sheet, with their first values.
const SOURCES: [(usize, &str, f64); 3] = [(0, "A1", 100.0), (0, "A2", 20.0), (1, "A3", 3.0)];

/// The edits after the first calculation: each source through three ordinary values and one
/// irregular one (a fraction, a large value), interleaved without a fixed order.
const EDITS: [(usize, f64); 12] =
    [(0, 11.0), (2, 5.0), (1, 23.0), (0, 23.0), (1, 5.0), (2, 17.0), (0, 5.0), (2, 23.0), (1, 11.0), (0, -0.25), (1, 1_000_000.0), (2, -7.5)];

/// How a formula uses the name: its value, or a call of the LAMBDA it holds with 3.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Usage {
    Read,
    Call,
}

/// What surrounds the use.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Binding {
    /// Nothing: the use reads the name.
    Unbound,
    /// `LET(bound,700,use)`.
    Let,
    /// `LAMBDA(bound,use)(90)`.
    Lambda,
    /// `LET(bound,5000,LET(bound,40,use)+use)`: the inner binding shadows the outer one.
    Shadowed,
    /// `LET(Spare,1,LET(bound,40,Spare)+use)`: the use comes after the inner binding's scope.
    ScopeEnded,
}

const BINDINGS: [Binding; 5] = [Binding::Unbound, Binding::Let, Binding::Lambda, Binding::Shadowed, Binding::ScopeEnded];

/// One generated formula, with what it should read.
struct Case {
    /// Where it sits, `D7` or `Sheet2!D7`.
    at: String,
    sheet: usize,
    text: String,
    label: String,
    binding: Binding,
    usage: Usage,
    /// The use is a LET variable or LAMBDA parameter, by the rules the evaluator documents.
    bound: bool,
    /// The source the name read resolves to (an index into [`SOURCES`]).
    source: usize,
    /// The name read is a name scoped to a sheet other than the formula's, which leaves a formula
    /// reading it dynamic.
    foreign: bool,
}

/// `form` with its name spelled as `spelling` defines it, or with `mixed` in another case: the
/// use's as `spelling.used`, a binding's as `spelling.bound`.
fn respell(form: &str, spelling: &Spelling, mixed: bool, binding: bool) -> String {
    let name = match (mixed, binding) {
        (false, _) => spelling.defined,
        (true, false) => spelling.used,
        (true, true) => spelling.bound,
    };
    form.replace("Edge", name)
}

/// The use of `form` as the formula writes it.
fn use_text(usage: Usage, form: &str) -> String {
    match usage {
        Usage::Read => form.to_string(),
        Usage::Call => format!("{form}(3)"),
    }
}

/// A value bound to a variable: the number `value`, or a LAMBDA multiplying its argument by it.
fn bound_text(usage: Usage, value: u32) -> String {
    match usage {
        Usage::Read => value.to_string(),
        Usage::Call => format!("LAMBDA(extra,extra*{value})"),
    }
}

fn formula(binding: Binding, usage: Usage, bind: &str, form: &str) -> String {
    let used = use_text(usage, form);
    let value = |v| bound_text(usage, v);
    match binding {
        Binding::Unbound => format!("={used}"),
        Binding::Let => format!("=LET({bind},{},{used})", value(700)),
        Binding::Lambda => format!("=LAMBDA({bind},{used})({})", value(90)),
        Binding::Shadowed => format!("=LET({bind},{},LET({bind},{},{used})+{used})", value(5000), value(40)),
        Binding::ScopeEnded => format!("=LET(Spare,1,LET({bind},{},Spare)+{used})", value(40)),
    }
}

/// The source a name read of `form` from `sheet` resolves to: `[0]!` the workbook's name; a
/// sheet's own name (of the prefix's sheet, or else the formula's) when `scoped`, else the
/// workbook's.
fn source_of(form: &str, sheet: usize, scoped: bool) -> usize {
    let target = match form.split_once('!') {
        Some(("[0]", _)) => None,
        Some((prefix, _)) if prefix.eq_ignore_ascii_case("Sheet1") => Some(0),
        Some(_) => Some(1),
        None => Some(sheet),
    };
    match target {
        Some(on) if scoped => on + 1,
        _ => 0,
    }
}

/// The value `case` should show with the sources at `values`.
fn expected(case: &Case, values: &[f64; 3]) -> f64 {
    let named = match case.usage {
        Usage::Read => values[case.source],
        Usage::Call => values[case.source] + 3.0,
    };
    let given = |v: f64| match case.usage {
        Usage::Read => v,
        Usage::Call => v * 3.0,
    };
    let read = |v: f64| if case.bound { given(v) } else { named };
    match case.binding {
        Binding::Unbound => named,
        Binding::Let => read(700.0),
        Binding::Lambda => read(90.0),
        Binding::Shadowed => read(40.0) + read(5000.0),
        Binding::ScopeEnded => 1.0 + named,
    }
}

/// Whether `case` reads the name at all (some use of it isn't bound).
fn reads_name(case: &Case) -> bool {
    !case.bound || matches!(case.binding, Binding::Unbound | Binding::ScopeEnded)
}

/// The generated formulas the parser rejects, left out of the cross product. Each is checked to be
/// rejected, so the rule can't hide a form that parses:
/// - a call through a sheet-qualified name, `Sheet1!Edge(3)` and `Sheet2!Edge(3)`, whatever binds
///   around it (the workbook-qualified `[0]!Edge(3)` parses, as an invoked name).
fn rejected(usage: Usage, form: &str) -> bool {
    usage == Usage::Call && form.contains('!') && !form.starts_with("[0]!")
}

/// The workbook of one scope and usage: `Edge` workbook-wide, and with `scoped` each sheet's own
/// `Edge` as well, each reading its source (a LAMBDA adding its argument when called).
fn world(spelling: &Spelling, scoped: bool, usage: Usage) -> T {
    let mut book = T::new();
    book.wb.sheets.push(std::sync::Arc::new(gridcraft_model::Sheet::new("Sheet2")));
    for (sheet, at, value) in SOURCES {
        book.wb.sheet_mut(sheet).unwrap().cells.set(c(at), Cell::value(Value::number(value)));
    }
    let body = |cell: &str| match usage {
        Usage::Read => cell.to_string(),
        Usage::Call => format!("LAMBDA(extra,{cell}+extra)"),
    };
    define(&mut book, spelling.defined, None, &body("Sheet1!$A$1"));
    if scoped {
        define(&mut book, spelling.defined, Some(0), &body("Sheet1!$A$2"));
        define(&mut book, spelling.defined, Some(1), &body("Sheet2!$A$3"));
    }
    book
}

/// The cases of one world, placed in column D of each sheet, and the count of formulas left out
/// because the parser rejects them.
fn cases(spelling: &Spelling, scoped: bool, usage: Usage) -> (Vec<Case>, usize) {
    let mut out = Vec::new();
    let mut skipped = 0;
    let mut rows = [0u32; 2];
    for sheet in [0, 1] {
        for binding in BINDINGS {
            let binds: &[&str] = if binding == Binding::Unbound { &[""] } else { &FORMS };
            for mixed in [false, true] {
                for form in FORMS {
                    for bind in binds {
                        let (used, bound_as) = (respell(form, spelling, mixed, false), respell(bind, spelling, mixed, true));
                        let text = formula(binding, usage, &bound_as, &used);
                        let parses = gridcraft_formula::parse(&text[1..]).is_ok();
                        assert_eq!(!parses, rejected(usage, form), "{text}: the parser's answer and the skip rule differ");
                        if !parses {
                            skipped += 1;
                            continue;
                        }
                        rows[sheet] += 1;
                        let cell = format!("D{}", rows[sheet]);
                        let at = if sheet == 0 { cell } else { format!("Sheet2!{cell}") };
                        // Bound when written as the same form, whatever the case: the spellings
                        // are built to be one name.
                        let bound = binding != Binding::Unbound && !form.starts_with("[0]!") && *bind == form;
                        let label = format!("{} names, {usage:?}, on Sheet{}: {text}", if scoped { "sheet" } else { "workbook" }, sheet + 1);
                        let source = source_of(&used, sheet, scoped);
                        let foreign = scoped && source != 0 && source - 1 != sheet;
                        out.push(Case { at, sheet, text, label, binding, usage, bound, source, foreign });
                    }
                }
            }
        }
    }
    (out, skipped)
}

/// The cell `case` sits in, on its sheet.
fn cell_of(case: &Case) -> CellRef {
    c(case.at.rsplit('!').next().unwrap_or(&case.at))
}

/// The failures of `book`, by case: a value other than the rules give, a value a full
/// recalculation gives otherwise, a formula dynamic where the rules make it static or static where
/// they make it dynamic (see the module's header), and a name read whose cell isn't a precedent of
/// a static formula.
fn failures(book: &T, all: &[Case], values: &[f64; 3]) -> Vec<String> {
    let mut wrong = Vec::new();
    let full = full_recalc_differences(book);
    for case in all {
        let shown = book.wb.sheet(case.sheet).unwrap().value(cell_of(case));
        let want = Value::number(expected(case, values));
        if shown != want {
            wrong.push(format!("{}: {shown:?}, the rules give {want:?}", case.label));
        }
        let address = format!("Sheet{}!{}: ", case.sheet + 1, cell_of(case).a1());
        if let Some(stale) = full.iter().find(|d| d.starts_with(&address)) {
            wrong.push(format!("{}: {stale}", case.label));
        }
        let key = (case.sheet, cell_of(case));
        let dynamic = book.calc.graph.is_dynamic(key);
        let want_dynamic = reads_name(case) && case.foreign;
        if dynamic != want_dynamic {
            wrong.push(format!("{}: dynamic is {dynamic}, the rules give {want_dynamic}", case.label));
        }
        if reads_name(case) && !dynamic {
            let (sheet, at, _) = SOURCES[case.source];
            let found = book.calc.graph.precedents_of(key).iter().any(|area| area.sheet == sheet && area.range.contains(c(at)));
            if !found {
                wrong.push(format!("{}: static, and its precedents lack {at} on sheet {sheet}", case.label));
            }
        }
    }
    wrong
}

/// Checks `book` after `step` with the sources at `values`: the labelled failures of [`failures`]
/// first, so a failure names the generated case, then the shared step oracle. Returns the failures.
fn check(book: &T, all: &[Case], step: &str, values: &[f64; 3]) -> Vec<String> {
    let found = failures(book, all, values);
    if found.is_empty() {
        let watched: Vec<(&str, Value)> = all.iter().map(|case| (case.at.as_str(), Value::number(expected(case, values)))).collect();
        check_step(book, step, &watched);
    }
    found.into_iter().map(|f| format!("after {step}: {f}")).collect()
}

#[test]
fn every_form_of_a_name_reference_resolves_alike_in_the_evaluator_and_the_walk() {
    // The cross product of SPELLINGS, FORMS (the use, and the binding's spelling), BINDINGS, the
    // case of the spellings, the names' scope, the usage (read or called), and the formula's sheet. Each world
    // (scope and usage) is one workbook; after its first calculation each source is edited
    // through EDITS, each step checked. A world stops at its first failing step.
    let mut total = 0;
    let mut skipped = 0;
    let mut wrong = Vec::new();
    let mut foreign = 0;
    for spelling in &SPELLINGS {
        for scoped in [false, true] {
            for usage in [Usage::Read, Usage::Call] {
                let mut book = world(spelling, scoped, usage);
                let (all, left_out) = cases(spelling, scoped, usage);
                foreign += all.iter().filter(|case| reads_name(case) && case.foreign).count();
                total += all.len();
                skipped += left_out;
                for case in &all {
                    book.wb.sheet_mut(case.sheet).unwrap().cells.set(cell_of(case), Cell::formula(Formula::new(&case.text)));
                }
                book.calc.recalc_all(&mut book.wb);
                let mut values = SOURCES.map(|(_, _, value)| value);
                let mut found = check(&book, &all, "the first calculation", &values);
                for (source, value) in EDITS {
                    if !found.is_empty() {
                        break;
                    }
                    let (sheet, at, _) = SOURCES[source];
                    set_on(&mut book, sheet, at, &value.to_string());
                    values[source] = value;
                    found = check(&book, &all, &format!("Sheet{}!{at} set to {value}", sheet + 1), &values);
                }
                let world = format!("{} {} names, {usage:?}", spelling.defined, if scoped { "sheet" } else { "workbook" });
                wrong.extend(found.into_iter().map(|f| format!("[{world}] {f}")));
            }
        }
    }
    assert!(
        total >= 800 && skipped > 0 && foreign > 0,
        "the cross product generated {total} formulas, {foreign} of them dynamic, and left out {skipped}"
    );
    assert!(wrong.is_empty(), "{} failures over {total} formulas:\n{}", wrong.len(), wrong.join("\n"));
}

// End of File //
