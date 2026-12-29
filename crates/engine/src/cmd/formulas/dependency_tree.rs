//! Bounded, read-only traversal of the calculation graph for automation.

use std::collections::HashSet;

use gridcraft_calc::{Area, Key};
use gridcraft_model::Workbook;
use serde_json::{Value as Json, json};

use super::super::{Result, Session, bad, cell_param_on, str_param, target_sheet};

#[derive(Clone, Copy)]
enum Direction {
    Precedents,
    Dependents,
}

struct Walk<'a> {
    wb: &'a Workbook,
    graph: &'a gridcraft_calc::recalc::Graph,
    direction: Direction,
    max_depth: u32,
    remaining: u32,
    seen: HashSet<Key>,
    truncated: bool,
}

fn limit(p: &Json, name: &str, default: u32, low: u32, high: u32) -> Result<u32> {
    match p.get(name) {
        None => Ok(default),
        Some(v) => v
            .as_u64()
            .filter(|n| (u64::from(low)..=u64::from(high)).contains(n))
            .map(|n| n as u32)
            .ok_or_else(|| bad("formulas.dependencyTree", format!("{name} must be an integer from {low} to {high}"))),
    }
}

pub(super) fn query(s: &mut Session, p: &Json) -> Result<Json> {
    let direction = match p.get("direction") {
        None => Direction::Precedents,
        Some(_) => match str_param(p, "direction") {
            Some("precedents") => Direction::Precedents,
            Some("dependents") => Direction::Dependents,
            _ => return Err(bad("formulas.dependencyTree", "direction must be precedents or dependents")),
        },
    };
    let max_depth = limit(p, "maxDepth", 3, 0, 8)?;
    let max_nodes = limit(p, "maxNodes", 50, 1, 200)?;
    if p.get("sheet").is_some_and(|v| !v.is_string() && !v.is_u64()) {
        return Err(bad("sheet", "expected a sheet name or index"));
    }
    let sheet = target_sheet(s, p)?;
    let d = s.doc()?;
    let at = cell_param_on(s, p, "cell", sheet)?.unwrap_or(d.selection.active);
    let mut walk = Walk { wb: &d.wb, graph: &d.calc.graph, direction, max_depth, remaining: max_nodes - 1, seen: HashSet::new(), truncated: false };
    let root = walk.cell((sheet, at), 0);
    Ok(json!({"root": root, "truncated": walk.truncated}))
}

impl Walk<'_> {
    fn hidden(&self, (sheet, at): Key) -> bool {
        self.wb.sheet(sheet).is_none_or(|sh| crate::display::formula_hidden(self.wb, sh, at))
    }

    fn take(&mut self) -> bool {
        if self.remaining == 0 {
            self.truncated = true;
            false
        } else {
            self.remaining -= 1;
            true
        }
    }

    fn cell(&mut self, key: Key, depth: u32) -> Json {
        let (sheet, at) = key;
        let Some(sh) = self.wb.sheet(sheet) else { return Json::Null };
        let hidden = self.hidden(key);
        let formula = if hidden { None } else { sh.cell(at).and_then(|c| c.formula.as_ref()).map(|f| format!("={}", f.text)) };
        let repeated = !self.seen.insert(key);
        let mut node = json!({
            "sheet": sh.name, "cell": at.a1(), "formula": formula,
            "value": super::super::inspect::value_json(&sh.value(at)),
            "hidden": hidden, "repeated": repeated, "children": []
        });
        if hidden || repeated {
            return node;
        }
        let mut children = Vec::new();
        match self.direction {
            Direction::Precedents => {
                let mut areas = self.graph.precedents_of(key);
                areas.sort_by_key(|a| (a.sheet, a.range.start, a.range.end));
                areas.dedup();
                if depth >= self.max_depth {
                    self.truncated |= !areas.is_empty();
                } else {
                    for area in areas {
                        if !self.take() {
                            break;
                        }
                        if area.range.is_single() {
                            children.push(self.cell((area.sheet, area.range.start), depth + 1));
                        } else {
                            children.push(self.range(area, depth + 1));
                        }
                    }
                }
            }
            Direction::Dependents => {
                let mut deps = Vec::new();
                self.graph.dependents(sheet, at, &mut deps);
                deps.sort();
                deps.dedup();
                // A hidden formula must not reveal its dependency edges.
                deps.retain(|k| !self.hidden(*k));
                if depth >= self.max_depth {
                    self.truncated |= !deps.is_empty();
                } else {
                    for dep in deps {
                        if !self.take() {
                            break;
                        }
                        children.push(self.cell(dep, depth + 1));
                    }
                }
            }
        }
        node["children"] = Json::Array(children);
        node
    }

    fn range(&mut self, area: Area, depth: u32) -> Json {
        let Some(sh) = self.wb.sheet(area.sheet) else { return Json::Null };
        let mut children = Vec::new();
        // Sparse iteration preserves range identity without visiting empty grid coordinates.
        for (at, cell) in sh.cells.iter_range(area.range) {
            if cell.formula.is_none() || self.hidden((area.sheet, at)) {
                continue;
            }
            if !self.take() {
                break;
            }
            children.push(self.cell((area.sheet, at), depth));
        }
        json!({"sheet": sh.name, "range": area.range.a1(), "children": children})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workbook() -> Session {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("cell.set", json!({"cell": "B1", "input": "3"})).unwrap();
        s.execute("cell.set", json!({"cell": "A1", "input": "=B1+1"})).unwrap();
        s.execute("cell.set", json!({"cell": "A3", "input": "=B1*2"})).unwrap();
        s.execute("cell.set", json!({"cell": "A2", "input": "5"})).unwrap();
        s.execute("home.insertSheet", json!({"name": "Summary"})).unwrap();
        s.execute("cell.set", json!({"cell": "A1", "input": "=SUM(Sheet1!A1:A3)"})).unwrap();
        s.execute("selection.set", json!({"range": "D4"})).unwrap();
        s
    }

    #[test]
    fn dependency_tree_preserves_ranges_and_selection_in_both_directions() {
        let mut s = workbook();
        let before = s.execute("document.inspect", json!({})).unwrap();
        let tree = s.execute("formulas.dependencyTree", json!({"sheet": "Summary", "cell": "A1"})).unwrap();
        assert_eq!(tree["root"]["value"], json!(15.0));
        let range = &tree["root"]["children"][0];
        assert_eq!(range["sheet"], "Sheet1");
        assert_eq!(range["range"], "A1:A3");
        assert_eq!(range["children"].as_array().unwrap().len(), 2, "constants are not expanded");
        assert_eq!(range["children"][0]["cell"], "A1");
        assert_eq!(range["children"][1]["cell"], "A3");
        assert_eq!(range["children"][1]["children"][0]["repeated"], true, "B1 was already visited");
        let forward = s.execute("formulas.dependencyTree", json!({"sheet": "Sheet1", "cell": "B1", "direction": "dependents"})).unwrap();
        assert_eq!(forward["root"]["children"][0]["cell"], "A1");
        assert_eq!(forward["root"]["children"][0]["children"][0]["sheet"], "Summary");
        let after = s.execute("document.inspect", json!({})).unwrap();
        assert_eq!(before["activeSheet"], after["activeSheet"]);
        assert_eq!(before["selection"], after["selection"]);
        assert_eq!(before["dirty"], after["dirty"]);
    }

    #[test]
    fn dependency_tree_bounds_and_hidden_formulas() {
        let mut s = workbook();
        let limited = s.execute("formulas.dependencyTree", json!({"cell": "A1", "maxNodes": 1})).unwrap();
        assert_eq!(limited["truncated"], true);
        assert_eq!(limited["root"]["children"], json!([]));
        let shallow = s.execute("formulas.dependencyTree", json!({"cell": "A1", "maxDepth": 0})).unwrap();
        assert_eq!(shallow["truncated"], true);
        for params in [json!({"maxDepth": 9}), json!({"maxNodes": 0}), json!({"direction": "both"}), json!({"sheet": "Missing"})] {
            assert!(s.execute("formulas.dependencyTree", params).is_err());
        }
        s.execute("home.formatCells", json!({"sheet": "Sheet1", "range": "A3", "style": {"protection": {"hidden": true}}})).unwrap();
        s.execute("review.protectSheet", json!({"sheet": "Sheet1"})).unwrap();
        let hidden = s.execute("formulas.dependencyTree", json!({"sheet": "Sheet1", "cell": "A3"})).unwrap();
        assert_eq!(hidden["root"]["hidden"], true);
        assert_eq!(hidden["root"]["formula"], Json::Null);
        assert_eq!(hidden["root"]["children"], json!([]));
        let dependents = s.execute("formulas.dependencyTree", json!({"sheet": "Sheet1", "cell": "B1", "direction": "dependents"})).unwrap();
        assert!(dependents["root"]["children"].as_array().unwrap().iter().all(|c| c["cell"] != "A3"));
    }

    #[test]
    fn sheet_indices_are_checked_before_conversion() {
        let mut s = workbook();
        for (params, expected) in [
            (json!({}), 1),
            (json!({"sheet": 0}), 0),
            (json!({"sheet": 1}), 1),
            (json!({"sheet": "Sheet1"}), 0),
            (json!({"cell": "Sheet1!A1"}), 0),
            (json!({"range": "Sheet1!A1:A3"}), 0),
            (json!({"sheet": null}), 1),
        ] {
            assert_eq!(target_sheet(&s, &params).unwrap(), expected);
        }
        // On 32-bit targets, max32 + 1 and max32 + 2 would truncate to valid sheets 0 and 1.
        let max32 = u64::from(u32::MAX);
        for index in [2, max32, max32 + 1, max32 + 2, u64::MAX] {
            let params = json!({"sheet": index, "cell": "A1"});
            for result in [
                target_sheet(&s, &params).map(|_| ()),
                s.execute("formulas.dependencyTree", params.clone()).map(|_| ()),
                s.execute("cell.get", params).map(|_| ()),
            ] {
                assert!(matches!(result, Err(crate::EngineError::BadParams { cmd, msg }) if cmd == "sheet" && msg == "no such sheet"));
            }
        }
        let before = s.execute("document.inspect", json!({})).unwrap();
        let by_index = s.execute("formulas.dependencyTree", json!({"sheet": 0, "cell": "A1"})).unwrap();
        let by_name = s.execute("formulas.dependencyTree", json!({"sheet": "Sheet1", "cell": "A1"})).unwrap();
        assert_eq!(by_index, by_name);
        let after = s.execute("document.inspect", json!({})).unwrap();
        for key in ["activeSheet", "selection", "dirty"] {
            assert_eq!(before[key], after[key]);
        }
    }
}
