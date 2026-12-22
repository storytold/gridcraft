use gridcraft_formula::{Expr, parse, print};

#[test]
fn number_literals_at_the_limits_round_trip() {
    for src in ["=9.999999999999999E+307", "=-9.999999999999999E+307", "=2.2250738585072014E-308"] {
        let e = parse(src).unwrap();
        let printed = print(&e);
        let back = parse(&printed).unwrap_or_else(|err| panic!("{printed}: {err:?}"));
        assert_eq!(print(&back), printed);
        match (&e, &back) {
            (Expr::Number(a), Expr::Number(b)) => assert_eq!(a, b),
            _ => assert_eq!(e, back),
        }
    }
}
