//! Bounded MSForms list data, independent of the engine and renderer.
//! Indexes follow the public Microsoft Forms reference: List(row, column),
//! Column(column, row), and Selected(row) are zero based; BoundColumn is one based.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub const MAX_ROWS: usize = 10_000;
pub const MAX_COLUMNS: usize = 10;
pub const MAX_BYTES: usize = 4 << 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct List {
    pub rows: Vec<Vec<Value>>,
    pub index: i32,
    pub selected: BTreeSet<usize>,
    pub column_count: i32,
    pub bound_column: usize,
    pub text_column: i32,
    pub multi_select: u8,
    pub column_widths: String,
    /// Editable ComboBox text that is not in the list.
    pub edit: Value,
    #[serde(default)]
    pub column_heads: bool,
    #[serde(default)]
    pub headers: Vec<Value>,
    #[serde(default)]
    pub style: u8,
}
impl Default for List {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            index: -1,
            selected: BTreeSet::new(),
            column_count: 1,
            bound_column: 1,
            text_column: -1,
            multi_select: 0,
            column_widths: String::new(),
            edit: Value::Null,
            column_heads: false,
            headers: Vec::new(),
            style: 0,
        }
    }
}
fn integer(v: &Value) -> Result<i32, String> {
    v.as_i64()
        .and_then(|v| i32::try_from(v).ok())
        .or_else(|| v.as_f64().filter(|n| n.is_finite() && n.fract() == 0.0 && *n >= i32::MIN as f64 && *n <= i32::MAX as f64).map(|n| n as i32))
        .ok_or_else(|| "expected a bounded integer".into())
}
fn scalar(v: &Value) -> Result<Value, String> {
    if v.is_array() || v.is_object() || v.as_str().is_some_and(|s| s.len() > 65536) {
        return Err("list cells must be scalar values of at most 64 KiB".into());
    }
    Ok(v.clone())
}
pub fn display(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Number(n) if n.is_f64() => n.as_f64().map(|n| n.to_string()).unwrap_or_else(|| n.to_string()),
        _ => v.to_string(),
    }
}
impl List {
    pub fn bytes(&self) -> usize {
        self.rows.iter().map(|r| 32 + r.iter().map(|v| v.as_str().map(str::len).unwrap_or(0) + 32).sum::<usize>()).sum::<usize>()
            + self.selected.len() * 32
            + self.column_widths.len()
            + self.edit.as_str().map(str::len).unwrap_or(0)
            + self.headers.iter().map(|v| v.as_str().map(str::len).unwrap_or(0) + 32).sum::<usize>()
    }
    pub fn columns(&self) -> usize {
        self.rows.iter().map(Vec::len).max().unwrap_or(1).max(self.column_count.max(1) as usize)
    }
    pub fn visible_columns(&self) -> usize {
        if self.column_count == -1 { self.columns() } else { self.column_count as usize }
    }
    pub fn widths(&self) -> Vec<Option<f32>> {
        self.column_widths
            .split(';')
            .take(MAX_COLUMNS)
            .map(|s| if s.trim().is_empty() { None } else { s.trim().strip_suffix(" pt").unwrap_or(s.trim()).trim().parse::<f32>().ok() })
            .collect()
    }
    fn text_col(&self) -> Option<usize> {
        match self.text_column {
            0 => None,
            -1 => {
                let widths = self.widths();
                (0..self.visible_columns()).find(|i| widths.get(*i).copied().flatten() != Some(0.0))
            }
            n => Some(n as usize - 1),
        }
    }
    pub fn text(&self) -> String {
        if self.index < 0 {
            return display(&self.edit);
        }
        self.text_col().map(|col| display(&self.cell(self.index as usize, col))).unwrap_or_else(|| self.index.to_string())
    }
    fn cell(&self, row: usize, col: usize) -> Value {
        self.rows.get(row).and_then(|r| r.get(col)).cloned().unwrap_or(Value::Null)
    }
    pub fn value(&self) -> Value {
        if self.multi_select != 0 {
            Value::Null
        } else if self.index < 0 {
            self.edit.clone()
        } else if self.bound_column == 0 {
            json!(self.index)
        } else {
            self.cell(self.index as usize, self.bound_column - 1)
        }
    }
    /// UI selection is row based, so duplicate labels retain distinct identities.
    pub fn pick(&mut self, row: usize, ctrl: bool, shift: bool) -> Result<(), String> {
        if row >= self.rows.len() {
            return Err("list row out of bounds".into());
        }
        if self.multi_select == 2 && shift && self.index >= 0 {
            if !ctrl {
                self.selected.clear();
            }
            self.selected.extend((self.index as usize).min(row)..=(self.index as usize).max(row));
        } else if self.multi_select == 1 || (self.multi_select == 2 && ctrl) {
            if !self.selected.remove(&row) {
                self.selected.insert(row);
            }
        } else {
            self.selected.clear();
            self.selected.insert(row);
        }
        self.index = row as i32;
        self.edit = Value::Null;
        Ok(())
    }
    fn row(&self, v: &Value) -> Result<usize, String> {
        let n = integer(v)?;
        if n < 0 || n as usize >= self.rows.len() {
            return Err("list row out of bounds".into());
        }
        Ok(n as usize)
    }
    fn col(&self, v: &Value) -> Result<usize, String> {
        let n = integer(v)?;
        if n < 0 || n as usize >= self.columns() {
            return Err("list column out of bounds".into());
        }
        Ok(n as usize)
    }
    /// Mutations are validated on a candidate; a rejected operation cannot partly change a list.
    pub fn access(&mut self, combo: bool, op: &str, member: &str, args: &[Value], value: &Value, budget: usize) -> Result<Value, String> {
        if !combo && matches!(member, "style" | "matchfound") {
            return Err("property requires a ComboBox".into());
        }
        if op == "get" {
            return self.get(member, args);
        }
        let mut next = self.clone();
        next.mutate(combo, op, member, args, value)?;
        if next.bytes() > budget.min(MAX_BYTES) {
            return Err("UserForm control state exceeds 4 MiB".into());
        }
        *self = next;
        Ok(Value::Null)
    }
    fn get(&self, member: &str, args: &[Value]) -> Result<Value, String> {
        match (member, args) {
            ("listcount", []) => Ok(json!(self.rows.len())),
            ("listindex", []) => Ok(json!(self.index)),
            ("columncount", []) => Ok(json!(self.column_count)),
            ("boundcolumn", []) => Ok(json!(self.bound_column)),
            ("textcolumn", []) => Ok(json!(self.text_column)),
            ("columnwidths", []) => Ok(json!(self.column_widths)),
            ("multiselect", []) => Ok(json!(self.multi_select)),
            ("columnheads", []) => Ok(json!(self.column_heads)),
            ("style", []) => Ok(json!(self.style)),
            ("matchfound", []) => Ok(json!(self.index >= 0)),
            ("value", []) => Ok(self.value()),
            ("text", []) => Ok(json!(self.text())),
            ("selected", [row]) => Ok(json!(self.selected.contains(&self.row(row)?))),
            ("list", []) => {
                let columns = self.columns();
                Ok(json!(self.rows.iter().enumerate().map(|(r, _)| (0..columns).map(|c| self.cell(r, c)).collect::<Vec<_>>()).collect::<Vec<_>>()))
            }
            ("column", []) => {
                Ok(json!((0..self.columns()).map(|c| (0..self.rows.len()).map(|r| self.cell(r, c)).collect::<Vec<_>>()).collect::<Vec<_>>()))
            }
            ("list", [r]) => Ok(self.cell(self.row(r)?, 0)),
            ("list", [r, c]) => Ok(self.cell(self.row(r)?, self.col(c)?)),
            ("column", [c, r]) => Ok(self.cell(self.row(r)?, self.col(c)?)),
            ("column", [c]) => {
                let col = self.col(c)?;
                Ok(if self.index < 0 { Value::Null } else { self.cell(self.index as usize, col) })
            }
            _ => Err(format!("unsupported list property or arguments: {member}")),
        }
    }
    fn mutate(&mut self, combo: bool, op: &str, member: &str, args: &[Value], value: &Value) -> Result<(), String> {
        match (op, member, args) {
            ("set", "columnheads", []) => self.column_heads = value.as_bool().ok_or("ColumnHeads requires a boolean")?,
            ("set", "style", []) if combo => {
                let style = integer(value)?;
                if !matches!(style, 0 | 2) {
                    return Err("invalid ComboBox Style".into());
                }
                self.style = style as u8;
                if style == 2 && self.index < 0 {
                    self.edit = Value::Null;
                }
            }
            ("set", "listindex", []) => {
                let n = integer(value)?;
                if n < -1 || n >= self.rows.len() as i32 {
                    return Err("ListIndex out of bounds".into());
                }
                self.index = n;
                self.edit = Value::Null;
                if self.multi_select == 0 || n == -1 {
                    self.selected.clear();
                }
                if n >= 0 && self.multi_select == 0 {
                    self.selected.insert(n as usize);
                }
            }
            ("set", "selected", [r]) if !combo => {
                let row = self.row(r)?;
                let on = value.as_bool().ok_or("Selected requires a boolean")?;
                if on {
                    if self.multi_select == 0 {
                        self.selected.clear();
                    }
                    self.selected.insert(row);
                    self.index = row as i32;
                    self.edit = Value::Null;
                } else {
                    self.selected.remove(&row);
                    if self.multi_select == 0 && self.index == row as i32 {
                        self.index = -1;
                    }
                }
            }
            ("set", "columncount", []) => {
                let n = integer(value)?;
                if !(-1..=MAX_COLUMNS as i32).contains(&n) {
                    return Err("unbound lists support at most 10 columns".into());
                }
                self.column_count = n;
            }
            ("set", "boundcolumn", []) => {
                let n = integer(value)?;
                if !(0..=MAX_COLUMNS as i32).contains(&n) {
                    return Err("BoundColumn out of bounds".into());
                }
                self.bound_column = n as usize;
            }
            ("set", "textcolumn", []) => {
                let n = integer(value)?;
                if !(-1..=MAX_COLUMNS as i32).contains(&n) {
                    return Err("TextColumn out of bounds".into());
                }
                self.text_column = n;
            }
            ("set", "columnwidths", []) => {
                let text = value.as_str().filter(|s| s.len() <= 1024).ok_or("invalid ColumnWidths")?;
                if text.split(';').count() > MAX_COLUMNS {
                    return Err("too many column widths".into());
                }
                for width in text.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                    let n: f32 =
                        width.strip_suffix(" pt").unwrap_or(width).trim().parse().map_err(|_| "ColumnWidths currently accepts points only")?;
                    if !n.is_finite() || !(0.0..=1500.0).contains(&n) {
                        return Err("column width out of bounds".into());
                    }
                }
                self.column_widths = text.into();
            }
            ("set", "multiselect", []) if !combo => {
                let n = integer(value)?;
                if !(0..=2).contains(&n) {
                    return Err("invalid MultiSelect mode".into());
                }
                self.multi_select = n as u8;
                self.selected.clear();
                self.index = -1;
                self.edit = Value::Null;
            }
            ("set", "value" | "text", []) => {
                if self.multi_select != 0 {
                    return Err("use Selected(row) in a multiple selection ListBox".into());
                }
                let val = scalar(value)?;
                let found = if val.is_null() {
                    None
                } else if member == "text" {
                    self.rows
                        .iter()
                        .enumerate()
                        .position(|(i, _)| self.text_col().map(|c| display(&self.cell(i, c))).unwrap_or_else(|| i.to_string()) == display(&val))
                } else if self.bound_column == 0 {
                    integer(&val).ok().filter(|n| *n >= 0 && (*n as usize) < self.rows.len()).map(|n| n as usize)
                } else {
                    self.rows.iter().position(|r| r.get(self.bound_column - 1).is_some_and(|v| v == &val || display(v) == display(&val)))
                };
                if found.is_none() && !val.is_null() && (!combo || self.style == 2) {
                    return Err("value is not in the ListBox".into());
                }
                self.index = found.map(|i| i as i32).unwrap_or(-1);
                self.selected.clear();
                if let Some(i) = found {
                    self.selected.insert(i);
                }
                self.edit = if found.is_none() && combo { val } else { Value::Null };
            }
            ("set", "list" | "column", []) => {
                let input = value.as_array().ok_or("List/Column requires a two-dimensional array")?;
                let width = input.first().and_then(Value::as_array).map(Vec::len).unwrap_or(0);
                let (rows, cols) = if member == "column" { (width, input.len()) } else { (input.len(), width) };
                if rows > MAX_ROWS || cols > MAX_COLUMNS || (!input.is_empty() && width == 0) {
                    return Err("list dimensions exceed 10000 rows or 10 columns".into());
                }
                let mut data = Vec::with_capacity(input.len());
                for row in input {
                    let row = row.as_array().filter(|r| r.len() == width).ok_or("List/Column requires a rectangular array")?;
                    data.push(row.iter().map(scalar).collect::<Result<Vec<_>, _>>()?);
                }
                self.rows = if member == "column" {
                    (0..rows).map(|r| (0..cols).map(|c| data.get(c).and_then(|col| col.get(r)).cloned().unwrap_or(Value::Null)).collect()).collect()
                } else {
                    data
                };
                self.index = -1;
                self.selected.clear();
                self.edit = Value::Null;
            }
            ("set", "list" | "column", [a]) => {
                let (r, c) = if member == "list" { (self.row(a)?, 0) } else { (self.row(&json!(self.index))?, self.col(a)?) };
                self.put(r, c, value)?;
            }
            ("set", "list" | "column", [a, b]) => {
                let (r, c) = if member == "list" { (self.row(a)?, self.col(b)?) } else { (self.row(b)?, self.col(a)?) };
                self.put(r, c, value)?;
            }
            ("call", "additem", [] | [_] | [_, _]) => {
                if self.rows.len() >= MAX_ROWS {
                    return Err("ListBox row limit reached".into());
                }
                let item = args.first().cloned().unwrap_or(json!(""));
                let item = scalar(&item)?;
                let pos = args.get(1).map(integer).transpose()?.unwrap_or(self.rows.len() as i32);
                if pos < 0 || pos as usize > self.rows.len() {
                    return Err("AddItem index out of bounds".into());
                }
                let mut row = vec![Value::Null; self.columns()];
                if let Some(first) = row.first_mut() {
                    *first = json!(display(&item));
                }
                self.rows.insert(pos as usize, row);
                if self.index >= pos {
                    self.index += 1;
                }
                self.selected = self.selected.iter().map(|i| if *i >= pos as usize { i + 1 } else { *i }).collect();
            }
            ("call", "removeitem", [r]) => {
                let row = self.row(r)?;
                self.rows.remove(row);
                self.selected = self.selected.iter().filter(|i| **i != row).map(|i| if *i > row { i - 1 } else { *i }).collect();
                if self.index == row as i32 {
                    self.index = -1;
                    self.edit = Value::Null;
                } else if self.index > row as i32 {
                    self.index -= 1;
                }
            }
            ("call", "clear", []) => {
                self.rows.clear();
                self.selected.clear();
                self.index = -1;
                self.edit = Value::Null;
            }
            // Host-only, atomic selection from the UI; never exposed as a VBA member.
            ("select", "rows", [index]) => {
                let n = integer(index)?;
                if n < -1 || n >= self.rows.len() as i32 {
                    return Err("ListIndex out of bounds".into());
                }
                let selected = value.as_array().ok_or("expected selected row indexes")?;
                if selected.len() > self.rows.len() {
                    return Err("too many selected rows".into());
                }
                let mut rows = BTreeSet::new();
                for row in selected {
                    rows.insert(self.row(row)?);
                }
                if self.multi_select == 0 && (rows.len() > 1 || rows.iter().next().is_some_and(|r| *r as i32 != n)) {
                    return Err("invalid single selection".into());
                }
                self.index = n;
                self.selected = rows;
                self.edit = Value::Null;
            }
            _ => return Err(format!("unsupported list member or arguments: {member}")),
        }
        Ok(())
    }
    fn put(&mut self, row: usize, col: usize, value: &Value) -> Result<(), String> {
        let value = scalar(value)?;
        for row in &mut self.rows {
            if col >= row.len() {
                row.resize(col + 1, Value::Null);
            }
        }
        *self.rows.get_mut(row).ok_or("list row out of bounds")?.get_mut(col).ok_or("list column out of bounds")? = value;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editable_text_and_list_only_style_keep_bound_values_distinct() {
        let mut list = List::default();
        list.access(true, "set", "list", &[], &json!([[10, "Tea"], [20, "Coffee"]]), MAX_BYTES).unwrap();
        list.access(true, "set", "textcolumn", &[], &json!(2), MAX_BYTES).unwrap();
        list.access(true, "set", "text", &[], &json!("Tea"), MAX_BYTES).unwrap();
        assert_eq!(list.value(), json!(10));
        assert_eq!(list.text(), "Tea");
        assert_eq!(list.access(true, "get", "matchfound", &[], &Value::Null, MAX_BYTES).unwrap(), json!(true));
        list.access(true, "set", "text", &[], &json!("Custom"), MAX_BYTES).unwrap();
        assert_eq!(list.value(), json!("Custom"));
        list.access(true, "set", "style", &[], &json!(2), MAX_BYTES).unwrap();
        assert!(list.value().is_null());
        let before = list.clone();
        assert!(list.access(true, "set", "text", &[], &json!("Unknown"), MAX_BYTES).is_err());
        assert_eq!(list, before);
        list.access(true, "set", "list", &[], &json!([[null, "Blank"]]), MAX_BYTES).unwrap();
        list.access(true, "set", "value", &[], &Value::Null, MAX_BYTES).unwrap();
        assert_eq!(list.index, -1, "a blank ControlSource clears selection even when the list contains blanks");
        assert!(list.access(true, "set", "style", &[], &json!(1), MAX_BYTES).is_err());
        list.access(true, "set", "columnheads", &[], &json!(true), MAX_BYTES).unwrap();
        assert_eq!(list.access(true, "get", "columnheads", &[], &Value::Null, MAX_BYTES).unwrap(), json!(true));
    }
    fn set(l: &mut List, member: &str, args: &[Value], value: Value) {
        l.access(false, "set", member, args, &value, MAX_BYTES).unwrap();
    }
    fn call(l: &mut List, member: &str, args: &[Value]) {
        l.access(false, "call", member, args, &Value::Null, MAX_BYTES).unwrap();
    }
    #[test]
    fn multicolumn_bound_values_and_zero_based_indexed_properties() {
        let mut l = List::default();
        set(&mut l, "columncount", &[], json!(3));
        set(&mut l, "list", &[], json!([[101, "Coffee", 7.5], [102, "Tea", 4.0]]));
        set(&mut l, "boundcolumn", &[], json!(1));
        set(&mut l, "textcolumn", &[], json!(2));
        set(&mut l, "listindex", &[], json!(1));
        assert_eq!(l.value(), 102);
        assert_eq!(l.text(), "Tea");
        assert_eq!(l.get("column", &[json!(1)]).unwrap(), "Tea");
        set(&mut l, "list", &[json!(1), json!(2)], json!(6.0));
        assert_eq!(l.get("column", &[json!(2), json!(1)]).unwrap(), 6.0);
        set(&mut l, "boundcolumn", &[], json!(0));
        assert_eq!(l.value(), 1);
        set(&mut l, "listindex", &[], json!(-1));
        assert_eq!(l.get("column", &[json!(1)]).unwrap(), Value::Null);
    }
    #[test]
    fn worksheet_float_ids_match_integer_vba_values_without_decimal_suffixes() {
        let mut l = List::default();
        set(&mut l, "list", &[], json!([[101.0], [102.0]]));
        set(&mut l, "value", &[], json!(101));
        assert_eq!(l.index, 0);
        assert_eq!(l.text(), "101");
        set(&mut l, "value", &[], json!("102"));
        assert_eq!(l.index, 1);
        assert_eq!(l.text(), "102");
    }
    #[test]
    fn transpose_and_readback_preserve_typed_cells() {
        let mut l = List::default();
        set(&mut l, "column", &[], json!([[1, 2, 3], ["A", "B", "C"]]));
        assert_eq!(l.get("list", &[]).unwrap(), json!([[1, "A"], [2, "B"], [3, "C"]]));
        assert_eq!(l.get("column", &[]).unwrap(), json!([[1, 2, 3], ["A", "B", "C"]]));
    }
    #[test]
    fn duplicate_rows_keep_identity_across_insert_and_remove() {
        let mut l = List::default();
        call(&mut l, "additem", &[json!("same")]);
        call(&mut l, "additem", &[json!("same")]);
        l.pick(1, false, false).unwrap();
        assert_eq!(l.index, 1);
        call(&mut l, "additem", &[json!("first"), json!(0)]);
        assert_eq!(l.index, 2);
        assert!(l.selected.contains(&2));
        call(&mut l, "removeitem", &[json!(0)]);
        assert_eq!(l.index, 1);
        call(&mut l, "removeitem", &[json!(1)]);
        assert_eq!(l.index, -1);
        assert!(l.selected.is_empty());
        call(&mut l, "clear", &[]);
        assert!(l.value().is_null());
        assert_eq!(l.get("listcount", &[]).unwrap(), 0);
    }
    #[test]
    fn multi_selection_null_value_and_extended_pointer_gestures() {
        let mut l = List::default();
        set(&mut l, "list", &[], json!([["A"], ["B"], ["C"], ["D"]]));
        set(&mut l, "multiselect", &[], json!(2));
        l.pick(0, false, false).unwrap();
        l.pick(2, false, true).unwrap();
        assert_eq!(l.selected, BTreeSet::from([0, 1, 2]));
        l.pick(1, true, false).unwrap();
        assert_eq!(l.selected, BTreeSet::from([0, 2]));
        assert!(l.value().is_null());
        assert_eq!(l.get("selected", &[json!(1)]).unwrap(), false);
        assert_eq!(l.get("listindex", &[]).unwrap(), 1);
        set(&mut l, "selected", &[json!(3)], json!(true));
        assert_eq!(l.selected, BTreeSet::from([0, 2, 3]));
    }
    #[test]
    fn invalid_indexes_shapes_and_budgets_leave_list_unchanged() {
        let mut l = List::default();
        set(&mut l, "list", &[], json!([["A", 1], ["B", 2]]));
        let old = l.clone();
        for (member, args, value) in [
            ("listindex", vec![], json!(-2)),
            ("listindex", vec![], json!(2)),
            ("list", vec![json!(-1)], json!("bad")),
            ("list", vec![json!(0), json!(1000000000000u64)], json!("bad")),
            ("list", vec![], json!([[1], [2, 3]])),
            ("list", vec![], json!([[{}]])),
            ("columnwidths", vec![], json!("NaN")),
            ("columncount", vec![], json!(11)),
        ] {
            assert!(l.access(false, "set", member, &args, &value, MAX_BYTES).is_err(), "{member}");
            assert_eq!(l, old);
        }
        assert!(l.access(false, "call", "additem", &[json!("C")], &Value::Null, 1).is_err());
        assert_eq!(l, old);
        assert!(l.access(false, "set", "list", &[], &json!(vec![vec![0]; MAX_ROWS + 1]), MAX_BYTES).is_err());
        assert_eq!(l, old);
    }
    #[test]
    fn combo_edit_text_and_hidden_columns_are_separate_from_bound_value() {
        let mut l = List::default();
        set(&mut l, "columncount", &[], json!(2));
        set(&mut l, "list", &[], json!([[101, "Same"], [102, "Same"]]));
        set(&mut l, "columnwidths", &[], json!("0;120 pt"));
        l.pick(1, false, false).unwrap();
        assert_eq!(l.text(), "Same");
        assert_eq!(l.value(), 102);
        l.access(true, "set", "text", &[], &json!("custom"), MAX_BYTES).unwrap();
        assert_eq!(l.index, -1);
        assert_eq!(l.value(), "custom");
    }
}
