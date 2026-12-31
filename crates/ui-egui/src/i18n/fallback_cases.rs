//! Synthetic producer-shaped examples and an explicit, independently specified overlap table.

pub const CASES: &[(&str, &str, &str)] = &[
    (
        "{function} has too few arguments. Use {signature}",
        "SUM has too few arguments. Use SUM(number1, [number2], ...)",
        "HI {function} has too few arguments. Use {signature}",
    ),
    (
        "{function} has too many arguments. Use {signature}",
        "SUM has too many arguments. Use SUM(number1, [number2], ...)",
        "HI {function} has too many arguments. Use {signature}",
    ),
    ("no sheet named `{sheet}`", "no sheet named `Ghost`", "HI no sheet named `{sheet}`"),
    ("not a range: `{range}`", "not a range: `GHOST`", "HI not a range: `{range}`"),
    ("missing `{parameter}`", "missing `parameter`", "HI missing `{parameter}`"),
    (
        "`{cell}` for `{key}` names a sheet other than the one this command works on",
        "`A1` for `destination` names a sheet other than the one this command works on",
        "HI `{cell}` for `{key}` names a sheet other than the one this command works on",
    ),
    ("unknown command `{command}`", "unknown command `ghost.run`", "HI unknown command `{command}`"),
    ("formula is longer than {limit} characters", "formula is longer than 8192 characters", "HI formula is longer than {limit} characters"),
    ("bad number `{number}`", "bad number `x`", "HI bad number `{number}`"),
    ("number too large `{number}`", "number too large `1e999`", "HI number too large `{number}`"),
    ("unexpected character `{character}`", "unexpected character `x`", "HI unexpected character `{character}`"),
    ("invalid cell reference `{cell}` for `{key}`", "invalid cell reference `x` for `destination`", "HI invalid cell reference `{cell}` for `{key}`"),
    ("expected `,` or `)`, found {token}", "expected `,` or `)`, found end of formula", "HI expected `,` or `)`, found {token}"),
    (
        "expected a reference after the sheet name, found {token}",
        "expected a reference after the sheet name, found end of formula",
        "HI expected a reference after the sheet name, found {token}",
    ),
    ("expected a number in array, found {token}", "expected a number in array, found end of formula", "HI expected a number in array, found {token}"),
    (
        "array constants may only contain constants, found {token}",
        "array constants may only contain constants, found end of formula",
        "HI array constants may only contain constants, found {token}",
    ),
    ("expected {expected}, found {actual}", "expected number, found end of formula", "HI expected {expected}, found {actual}"),
    ("unexpected {token}", "unexpected end of formula", "HI unexpected {token}"),
];

pub fn covers(candidate: &str, diagnostic: &str) -> bool {
    candidate == diagnostic
        || (candidate == "unexpected {token}" && matches!(diagnostic, "unexpected character `{character}`" | "unexpected end of formula"))
        || (candidate == "expected {expected}, found {actual}"
            && matches!(
                diagnostic,
                "expected `,` or `)`, found {token}"
                    | "expected a reference after the sheet name, found {token}"
                    | "expected a number in array, found {token}"
            ))
}
