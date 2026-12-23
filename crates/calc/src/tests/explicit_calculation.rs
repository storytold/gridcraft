//! Original selective-calculation regressions, MIT OR Apache-2.0.
use super::*;
use gridcraft_core::RangeRef;
use gridcraft_model::CalcMode;

#[test]
fn explicit_range_uses_cached_external_precedents_and_orders_selected_formulas() {
    let mut t = T::new();
    t.set("A1", "2");
    t.set("B1", "=C1*2");
    t.set("C1", "=A1*3");
    t.set("D1", "=A1+1");
    let before = (t.get("B1"), t.get("C1"), t.get("D1"));
    t.wb.calc.mode = CalcMode::Manual;
    t.set("A1", "10");
    t.calc.calculate_range(&mut t.wb, 0, RangeRef::parse("B1").unwrap());
    assert_eq!(t.get("B1"), before.0, "C1 outside the selection stays cached");
    t.calc.calculate_range(&mut t.wb, 0, RangeRef::parse("B1:C1").unwrap());
    assert_eq!(t.num("B1"), t.num("A1") * 6.0);
    assert_eq!(t.num("C1"), t.num("A1") * 3.0);
    assert_eq!(t.get("D1"), before.2, "outside dependents are not recalculated");
    assert_eq!(t.wb.calc.mode, CalcMode::Manual);
}

#[test]
fn explicit_range_rebuilds_spills_without_recalculating_outside_readers() {
    let mut t = T::new();
    t.set("A1", "2");
    t.set("B1", "=SEQUENCE(A1)");
    t.set("E1", "=SUM(B1#)");
    t.wb.calc.mode = CalcMode::Manual;
    let before = t.get("E1");
    t.set("A1", "4");
    t.calc.calculate_range(&mut t.wb, 0, RangeRef::parse("B1").unwrap());
    assert_eq!(t.num("B4"), 4.0);
    assert_eq!(t.get("E1"), before);
    t.calc.calculate_range(&mut t.wb, 0, RangeRef::parse("E1").unwrap());
    assert_eq!(t.num("E1"), 10.0);
    t.set("A1", "1");
    t.calc.calculate_range(&mut t.wb, 0, RangeRef::parse("B1").unwrap());
    assert_eq!(t.get("B2"), Value::Empty);
    assert_eq!(t.get("B4"), Value::Empty);
    assert_eq!(t.num("E1"), 10.0);
}
