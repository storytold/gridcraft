//! Optional LAMBDA parameters, `[y]`.
use super::*;

fn define(t: &mut T, name: &str, formula: &str) {
    t.wb.names_mut().push(gridcraft_model::DefinedName {
        name: name.into(),
        scope: None,
        formula: formula.into(),
        comment: String::new(),
        hidden: false,
    });
}

fn sheet_with_names() -> T {
    let mut t = T::new();
    define(&mut t, "Pick", "LAMBDA(x,[y],IF(ISOMITTED(y),x,y))");
    define(&mut t, "SumDown", "LAMBDA(n,[acc],IF(n<=0,acc+0,SumDown(n-1,acc+n)))");
    define(&mut t, "Reads", "LAMBDA([y],IF(ISOMITTED(y),Sheet1!$H$1,y))");
    // A defined name spelled like a parameter is not what the parameter reads.
    define(&mut t, "taken", "99");
    t.calc.rebuild(&t.wb);
    t
}

#[test]
fn optional_parameters_may_be_left_out() {
    let mut t = sheet_with_names();
    let pick = "LAMBDA(x,[y],IF(ISOMITTED(y),x,y))";
    let count = "LAMBDA([a],[b],[c],ISOMITTED(a)+ISOMITTED(b)*10+ISOMITTED(c)*100)";
    for (formula, want) in [
        (format!("={pick}(2)"), 2.0),
        (format!("={pick}(2,5)"), 5.0),
        (format!("={pick}(2,)"), 2.0),
        ("=LAMBDA(x,[y],x)(2)".into(), 2.0),
        ("=lambda(X,[Y],if(isomitted(y),x,Y))(2,7)".into(), 7.0),
        // Several, left out from the end or by an empty argument.
        (format!("={count}()"), 111.0),
        (format!("={count}(1)"), 110.0),
        (format!("={count}(1,,3)"), 10.0),
        (format!("={count}(1,2,3)"), 0.0),
        // One before a required parameter is left out by an empty argument.
        ("=LAMBDA([x],y,IF(ISOMITTED(x),y,x))(,4)".into(), 4.0),
        ("=LAMBDA([x],y,IF(ISOMITTED(x),y,x))(3,4)".into(), 3.0),
        ("=LET(f,LAMBDA(x,[y],x),f(2))".into(), 2.0),
        ("=LET(y,8,LAMBDA(x,[y],IF(ISOMITTED(y),x,y))(2)+y)".into(), 10.0),
        ("=LAMBDA(x,[y],LAMBDA(x,[y],IF(ISOMITTED(y),x,y))(x+1))(2,50)".into(), 3.0),
        ("=LAMBDA(x,[y],LAMBDA([z],IF(ISOMITTED(z),x,z))(y))(2)".into(), 2.0),
        ("=LAMBDA(x,[taken],IF(ISOMITTED(taken),x,taken))(2)".into(), 2.0),
        ("=LAMBDA(x,[y],IF(ISOMITTED(x),1,0))(2)".into(), 0.0),
        ("=Pick(2)+Pick(2,5)".into(), 7.0),
        ("=SumDown(4)".into(), 10.0),
        ("=SumDown(4,100)".into(), 110.0),
    ] {
        t.set("A1", &formula);
        assert_eq!(t.get("A1"), Value::Number(want), "{formula}");
    }
}

#[test]
fn argument_counts_outside_the_parameters_stay_errors() {
    let mut t = sheet_with_names();
    for formula in [
        "=LAMBDA(x,z,[y],x+z)(2)",
        "=LAMBDA(x,z,[y],x+z)()",
        "=LAMBDA(x,[y],x)(2,3,4)",
        "=LAMBDA([x],y,y)(3)",
        "=Pick(1,2,3)",
        "=LAMBDA([a b],1)(1)",
        "=LAMBDA([@y],1)(1)",
        "=MAP({1,2},LAMBDA(a,b,[c],a))",
        "=BYROW({1;2},LAMBDA(a,b,[c],1))",
        "=REDUCE(0,{1,2},LAMBDA(a,[b],[c],d,1))",
        "=MAKEARRAY(1,2,LAMBDA([a],1))",
    ] {
        t.set("A1", formula);
        assert_eq!(t.get("A1"), Value::Error(CellError::Value), "{formula}");
    }
}

#[test]
fn helper_functions_leave_extra_optional_parameters_out() {
    let mut t = sheet_with_names();
    for (formula, want) in [
        ("=SUM(MAP({1,2,3},LAMBDA(v,[w],IF(ISOMITTED(w),v,100))))", 6.0),
        ("=SUM(MAP({1,2,3},{10,20,30},LAMBDA(v,[w],IF(ISOMITTED(w),v,w))))", 60.0),
        ("=SUM(MAP({1,2,3},Pick))", 6.0),
        ("=REDUCE(0,{1,2,3},LAMBDA(a,v,[w],IF(ISOMITTED(w),a+v,-1)))", 6.0),
        ("=SUM(SCAN(0,{1,2,3},LAMBDA(a,[v],[w],a+v)))", 10.0),
        ("=SUM(BYROW({1,2;3,4},LAMBDA(r,[w],IF(ISOMITTED(w),SUM(r),-1))))", 10.0),
        ("=SUM(BYCOL({1,2;3,4},LAMBDA([c],SUM(c))))", 10.0),
        ("=SUM(MAKEARRAY(2,2,LAMBDA(r,[c],[w],IF(ISOMITTED(w),r*c,-1))))", 9.0),
        ("=SUM(DROP(GROUPBY({\"a\";\"b\"},{1;2},LAMBDA(v,[w],IF(ISOMITTED(w),SUM(v),-1)),,0),,1))", 3.0),
    ] {
        t.set("A1", formula);
        assert_eq!(t.get("A1"), Value::Number(want), "{formula}");
    }
}

/// `[y]` is not a table column: the formula depends on what its body and arguments read, no more.
#[test]
fn optional_parameters_are_static_dependencies() {
    let mut t = sheet_with_names();
    t.set("H1", "3");
    t.set("B1", "=LAMBDA(x,[y],x+y)(H1,H2)");
    t.set("B2", "=Reads()");
    t.set("B3", "=Pick(H1)");
    for at in ["B1", "B2", "B3"] {
        assert_eq!(t.num(at), 3.0, "{at}");
        assert!(!t.calc.graph.is_dynamic((0, c(at))), "{at} should be static");
    }
    t.set("H1", "4");
    t.set("H2", "10");
    assert_eq!([t.num("B1"), t.num("B2"), t.num("B3")], [14.0, 4.0, 4.0]);
}
