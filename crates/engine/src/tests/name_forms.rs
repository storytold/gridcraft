//! The search for a hidden name's readers (`for_each_mention` in `cmd/name_readers.rs`) crossed with
//! every form of a reference to the name and every binding around it: a formula whose value a
//! rewrite of the name changes must be among the readers found. The search may find more, never
//! fewer. Each formula sits alone in its session, so a reader the search misses is calculated by
//! nothing else and shows a value a full recalculation gives otherwise.
//!
//! The hidden names are workbook-wide and a sheet can't define its own (`formulas.defineName`
//! refuses their spelling), so the sheet-qualified forms reach the workbook's name; and they hold
//! text, so they are read, not called.

use super::name_recalc::check_step;
use super::*;

/// The spellings of a reference to the Watch Window list's name, and of a binding around it.
const FORMS: [&str; 4] = ["_sc_watch", "Sheet1!_sc_watch", "Sheet2!_sc_watch", "[0]!_sc_watch"];

/// What surrounds the use.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Binding {
    Unbound,
    Let,
    Lambda,
    /// An inner LET of the same spelling shadows the outer one.
    Shadowed,
    /// The use comes after the inner binding's scope.
    ScopeEnded,
}

/// The watch list's changes: three that lengthen its text by different amounts, then one that
/// shortens it.
const CHANGES: [(&str, &str); 4] = [("add", "Sheet1!B1"), ("add", "Sheet2!C4"), ("add", "Sheet1!D19"), ("remove", "Sheet2!C4")];

fn formula(binding: Binding, bind: &str, used: &str) -> String {
    let value = |length: u32| format!("REPT(\"w\",{length})");
    match binding {
        Binding::Unbound => format!("=LEN({used})"),
        Binding::Let => format!("=LET({bind},{},LEN({used}))", value(7)),
        Binding::Lambda => format!("=LAMBDA({bind},LEN({used}))({})", value(9)),
        Binding::Shadowed => format!("=LET({bind},{},LET({bind},{},LEN({used}))+LEN({used}))", value(50), value(4)),
        Binding::ScopeEnded => format!("=LET(Spare,1,LET({bind},{},Spare)+LEN({used}))", value(4)),
    }
}

/// The value the formula should show with the list's text `length` long, or with no list.
fn expected(binding: Binding, bound: bool, length: Option<usize>) -> Value {
    let reads = !bound || matches!(binding, Binding::Unbound | Binding::ScopeEnded);
    let named = match length {
        Some(length) => length as f64,
        None if reads => return Value::Error(gridcraft_core::CellError::Name),
        None => f64::NAN,
    };
    let read = |given: f64| if bound { given } else { named };
    Value::Number(match binding {
        Binding::Unbound => named,
        Binding::Let => read(7.0),
        Binding::Lambda => read(9.0),
        Binding::Shadowed => read(4.0) + read(50.0),
        Binding::ScopeEnded => 1.0 + named,
    })
}

/// [`check_step`] on `s` after `step`, its failure caught and returned, so one run lists every
/// formula that fails.
fn caught(s: &Session, step: &str, watched: &[(&str, Value)]) -> Option<String> {
    let checked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check_step(s, step, watched)));
    checked.err().map(|cause| cause.downcast_ref::<String>().cloned().unwrap_or_else(|| format!("after {step}: failed")))
}

#[test]
fn the_readers_of_a_hidden_name_are_found_in_every_form_and_binding() {
    // The cross product of FORMS (the use, and the binding's spelling), the bindings and the case
    // of the spellings. Each formula is entered before the list exists (#NAME? where the name is
    // read), then the list goes through CHANGES, each step checked. A formula stops at its first
    // failing step.
    let mut count = 0;
    let mut wrong = Vec::new();
    for binding in [Binding::Unbound, Binding::Let, Binding::Lambda, Binding::Shadowed, Binding::ScopeEnded] {
        let binds: &[&str] = if binding == Binding::Unbound { &[""] } else { &FORMS };
        for mixed in [false, true] {
            for form in FORMS {
                for bind in binds {
                    // A use spelled `_Sc_WaTch`, a binding `_SC_WATCH`, in the mixed case.
                    let (used, bind) = if mixed {
                        (form.replace("_sc_watch", "_Sc_WaTch"), bind.replace("_sc_watch", "_SC_WATCH"))
                    } else {
                        (form.to_string(), bind.to_string())
                    };
                    let text = formula(binding, &bind, &used);
                    assert!(gridcraft_formula::parse(&text[1..]).is_ok(), "{text} parses");
                    let bound = binding != Binding::Unbound && !used.starts_with("[0]!") && bind.eq_ignore_ascii_case(&used);
                    let mut s = s();
                    s.execute("home.insertSheet", json!({"name": "Sheet2"})).unwrap();
                    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
                    s.execute("cell.set", json!({"cell": "A1", "input": text})).unwrap();
                    count += 1;
                    let mut failed = caught(&s, &format!("{text} entered"), &[("A1", expected(binding, bound, None))]);
                    let mut list: Vec<&str> = Vec::new();
                    for (change, cell) in CHANGES {
                        if failed.is_some() {
                            break;
                        }
                        s.execute("formulas.watchWindow", json!({change: cell})).unwrap();
                        if change == "add" {
                            list.push(cell);
                        } else {
                            list.retain(|watched| *watched != cell);
                        }
                        let length = serde_json::to_string(&list).unwrap().chars().count();
                        failed = caught(&s, &format!("{text}, {change} {cell}"), &[("A1", expected(binding, bound, Some(length)))]);
                    }
                    wrong.extend(failed);
                }
            }
        }
    }
    assert!(count >= 130, "the cross product generated {count} formulas");
    assert!(wrong.is_empty(), "{} failures over {count} formulas:\n{}", wrong.len(), wrong.join("\n"));
}

// End of File //
