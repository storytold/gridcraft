use gridcraft_formula::{BinOp, Expr, RefKind, Reference, UnOp};

use super::{
    Cell, CellRef, CfOperator, EngineError, ErrorStyle, Json, RangeRef, Result, Session, Validation, ValidationKind, Value, Workbook, bad,
    bool_param, cell_param, edit, json, ok, str_param, target_ranges, target_sheet,
};

// ---------------------------------------------------------------- validation

fn op_param(s: Option<&str>) -> CfOperator {
    match s.unwrap_or("between") {
        "notBetween" => CfOperator::NotBetween,
        "equal" => CfOperator::Equal,
        "notEqual" => CfOperator::NotEqual,
        "greater" | "greaterThan" => CfOperator::Greater,
        "less" | "lessThan" => CfOperator::Less,
        "greaterOrEqual" | "greaterThanOrEqual" => CfOperator::GreaterOrEqual,
        "lessOrEqual" | "lessThanOrEqual" => CfOperator::LessOrEqual,
        _ => CfOperator::Between,
    }
}

/// Removes a set of cuts from one validation range in a row sweep, updating the result once
/// instead of fragmenting it again for every cut.
fn subtract_ranges(r: RangeRef, cuts: &[RangeRef]) -> Vec<RangeRef> {
    let mut events = std::collections::BTreeMap::<u64, Vec<((u32, u32), bool)>>::new();
    for cut in cuts {
        let Some(i) = r.intersection(cut) else { continue };
        let columns = (i.start.col, i.end.col);
        events.entry(u64::from(i.start.row)).or_default().push((columns, true));
        events.entry(u64::from(i.end.row) + 1).or_default().push((columns, false));
    }
    if events.is_empty() {
        return vec![r];
    }
    events.entry(u64::from(r.end.row) + 1).or_default();

    let mut active = std::collections::BTreeMap::<(u32, u32), usize>::new();
    let mut out: Vec<RangeRef> = Vec::new();
    let mut last_by_columns = std::collections::BTreeMap::<(u32, u32), usize>::new();
    let mut previous_row = u64::from(r.start.row);
    for (row, changes) in events {
        if previous_row < row {
            let start_row = previous_row as u32;
            let end_row = (row - 1).min(u64::from(r.end.row)) as u32;
            let mut covered = Vec::<(u32, u32)>::new();
            for &(start, end) in active.keys() {
                match covered.last_mut() {
                    Some(last) if start <= last.1.saturating_add(1) => last.1 = last.1.max(end),
                    _ => covered.push((start, end)),
                }
            }
            let mut next_col = u64::from(r.start.col);
            let mut remaining = Vec::new();
            for (start, end) in covered {
                if next_col < u64::from(start) {
                    remaining.push((next_col as u32, start - 1));
                }
                next_col = u64::from(end) + 1;
            }
            if next_col <= u64::from(r.end.col) {
                remaining.push((next_col as u32, r.end.col));
            }
            for (start_col, end_col) in remaining {
                let columns = (start_col, end_col);
                if let Some(&index) = last_by_columns.get(&columns)
                    && out[index].end.row.saturating_add(1) == start_row
                {
                    out[index].end.row = end_row;
                } else {
                    let index = out.len();
                    out.push(RangeRef::new(CellRef::new(start_row, start_col), CellRef::new(end_row, end_col)));
                    last_by_columns.insert(columns, index);
                }
            }
        }
        for (columns, add) in changes {
            if add {
                *active.entry(columns).or_default() += 1;
            } else if let Some(count) = active.get_mut(&columns) {
                *count -= 1;
                if *count == 0 {
                    active.remove(&columns);
                }
            }
        }
        previous_row = row;
    }
    out
}

/// A conditional format or validation: ranges, and formulas written for their top-left cell.
pub(in super::super) trait Rule: Clone {
    fn parts(&mut self) -> (&mut Vec<RangeRef>, Vec<&mut String>);
}

impl Rule for Validation {
    fn parts(&mut self) -> (&mut Vec<RangeRef>, Vec<&mut String>) {
        let Validation { ranges, f1, f2, .. } = self;
        (ranges, std::iter::once(f1).chain(f2.as_mut()).collect())
    }
}

impl Rule for gridcraft_model::CondFormat {
    fn parts(&mut self) -> (&mut Vec<RangeRef>, Vec<&mut String>) {
        (&mut self.ranges, self.rule.relative_formulas_mut())
    }
}

/// Removes the cells of `cuts` from every validation, keeping the rest of each rule's ranges.
/// When the rule's top-left cell goes, its relative formulas are rewritten for the new top-left
/// cell, so the cells left keep checking the same cells.
pub(in super::super) fn remove_validation_cells(validations: &mut Vec<Validation>, cuts: &[RangeRef]) {
    remove_rule_cells(validations, cuts);
}

/// [`remove_validation_cells`] for any kind of rule.
pub(in super::super) fn remove_rule_cells<T: Rule>(rules: &mut Vec<T>, cuts: &[RangeRef]) {
    for rule in rules.iter_mut() {
        let (ranges, formulas) = rule.parts();
        let before = RangeRef::top_left(ranges);
        *ranges = ranges.iter().flat_map(|r| subtract_ranges(*r, cuts)).collect();
        if let (Some(from), Some(to)) = (before, RangeRef::top_left(ranges)) {
            for f in formulas {
                *f = move_rule_formula(f, from, to);
            }
        }
    }
    rules.retain_mut(|r| !r.parts().0.is_empty());
}

/// The parts of `rules` inside `block`, moved to the block at `to`, as a cut takes them with
/// its cells. Each part's formulas stay written for where its top-left cell was, as a cut
/// cell's formula is copied: the reference rewrite for the move then shifts them.
pub(in super::super) fn moved_rule_parts<T: Rule>(rules: &[T], block: RangeRef, to: CellRef) -> Vec<T> {
    let dr = i64::from(to.row) - i64::from(block.start.row);
    let dc = i64::from(to.col) - i64::from(block.start.col);
    let mut out = Vec::new();
    for rule in rules {
        let mut part = rule.clone();
        let (ranges, formulas) = part.parts();
        let Some(first) = RangeRef::top_left(ranges) else { continue };
        let inside: Vec<RangeRef> = ranges.iter().filter_map(|r| r.intersection(&block)).collect();
        let Some(from) = RangeRef::top_left(&inside) else { continue };
        let moved: Vec<RangeRef> = inside.iter().filter_map(|r| Some(RangeRef::new(r.start.offset(dr, dc)?, r.end.offset(dr, dc)?))).collect();
        for f in formulas {
            *f = move_rule_formula(f, first, from);
        }
        *ranges = moved;
        out.push(part);
    }
    out
}

pub(super) fn validation(s: &mut Session, p: &Json) -> Result<Json> {
    let ranges = target_ranges(s, p)?;
    let sheet = target_sheet(s, p)?;
    if bool_param(p, "clear").unwrap_or(false) {
        return edit(s, |cx| {
            let sh = cx.sheet_mut(sheet)?;
            remove_validation_cells(&mut sh.validations, &ranges);
            Ok(Json::Null)
        });
    }
    let Some(kind) = str_param(p, "type") else {
        s.ui_requests.push(crate::UiRequest::Dialog("dataValidation".into(), json!({})));
        return ok();
    };
    let kind = match kind {
        "whole" => ValidationKind::Whole,
        "decimal" => ValidationKind::Decimal,
        "list" => ValidationKind::List,
        "date" => ValidationKind::Date,
        "time" => ValidationKind::Time,
        "textLength" => ValidationKind::TextLength,
        "custom" => ValidationKind::Custom,
        "any" => ValidationKind::Any,
        // An unknown type used to give an "any value" rule, saved as `type="none"`: no validation.
        other => return Err(bad("data.validation", format!("unknown type `{other}` (any, whole, decimal, list, date, time, textLength, custom)"))),
    };
    if kind == ValidationKind::List {
        let source = str_param(p, "formula1").unwrap_or("").trim();
        if source.trim_start_matches('=').is_empty() {
            return Err(bad("data.validation", "a list validation needs `formula1`"));
        }
        if has_incomplete_list_range(source) {
            return Err(bad("data.validation", "the list source range needs a complete cell reference at both ends"));
        }
    }
    const OPERATORS: [&str; 12] = [
        "between",
        "notBetween",
        "equal",
        "notEqual",
        "greater",
        "greaterThan",
        "less",
        "lessThan",
        "greaterOrEqual",
        "greaterThanOrEqual",
        "lessOrEqual",
        "lessThanOrEqual",
    ];
    if let Some(op) = str_param(p, "operator").filter(|op| !OPERATORS.contains(op)) {
        return Err(bad("data.validation", format!("unknown operator `{op}` ({})", OPERATORS.join(", "))));
    }
    let error_style = match str_param(p, "errorStyle") {
        None | Some("stop") => ErrorStyle::Stop,
        Some("warning") => ErrorStyle::Warning,
        Some("information") => ErrorStyle::Information,
        Some(other) => return Err(bad("data.validation", format!("unknown errorStyle `{other}` (stop, warning, information)"))),
    };
    let f1 = str_param(p, "formula1").unwrap_or("");
    let f1 = if kind == ValidationKind::List { list_source(f1) } else { f1.trim_start_matches('=').to_string() };
    let dv = Validation {
        ranges: ranges.clone(),
        kind,
        op: op_param(str_param(p, "operator")),
        f1,
        f2: str_param(p, "formula2").map(|f| f.trim_start_matches('=').to_string()),
        allow_blank: bool_param(p, "ignoreBlank").unwrap_or(true),
        in_cell_dropdown: bool_param(p, "dropdown").unwrap_or(true),
        input_title: str_param(p, "inputTitle").unwrap_or("").into(),
        input_message: str_param(p, "inputMessage").unwrap_or("").into(),
        show_input: true,
        error_title: str_param(p, "errorTitle").unwrap_or("").into(),
        error_message: str_param(p, "errorMessage").unwrap_or("").into(),
        error_style,
        show_error: true,
    };
    edit(s, |cx| {
        let sh = cx.sheet_mut(sheet)?;
        remove_validation_cells(&mut sh.validations, &ranges);
        sh.validations.push(dv.clone());
        Ok(Json::Null)
    })
}

/// A single cell paired with an absolute row or column alone (such as `$A$2:$A`) isn't a range.
/// The parser can represent that endpoint as a name, but `$` cannot start a defined name.
fn has_incomplete_list_range(source: &str) -> bool {
    if !source.contains(':') || !source.contains('$') {
        return false;
    }
    let Ok(Expr::Binary(BinOp::Range, left, right)) = gridcraft_formula::parse(source) else { return false };
    let cell = |expr: &Expr| matches!(expr, Expr::Ref(Reference { kind: RefKind::Cell(_), .. }));
    let incomplete = |expr: &Expr| {
        let Expr::Name(name) = expr else { return false };
        let (_, endpoint) = name.rsplit_once('!').unwrap_or(("", name));
        let Some(endpoint) = endpoint.strip_prefix('$') else { return false };
        let column = endpoint.strip_suffix('$').unwrap_or(endpoint);
        gridcraft_core::letters_to_col(column).is_some() || endpoint.parse::<u32>().is_ok_and(|row| (1..=gridcraft_core::MAX_ROWS).contains(&row))
    };
    (cell(&left) && incomplete(&right)) || (incomplete(&left) && cell(&right))
}

/// Whether a list rule's source is a literal list (`"a,b"`, or `a,b` typed without quotes) rather
/// than a reference or a name to evaluate.
fn is_literal_list(f: &str) -> bool {
    f.starts_with('"')
        || (!f.contains('!')
            && gridcraft_formula::parse(f).map(|e| !matches!(e, Expr::Ref(_) | Expr::Name(_) | Expr::Unary(UnOp::Spill, _))).unwrap_or(true))
}

fn spill_list_source(f: &str) -> Option<String> {
    let t = f.trim();
    let reference = t.strip_prefix('=').unwrap_or(t).trim_start();
    matches!(gridcraft_formula::parse(reference), Ok(Expr::Unary(UnOp::Spill, _))).then(|| format!("={reference}"))
}

/// The Source text for a spill list, including when a workbook stored it without the leading '='.
/// A literal list is shown as its items joined with commas, the form Excel's Source box shows: a
/// stored quoted list (`"a,b"`) displays as `a,b`, and an item containing a comma (which is stored
/// in the list with that comma inside quotes, see [`literal_items`]) displays with quotes around
/// it, so the Source box it is saved from again gives the same items.
pub fn display_validation_list_source(f: &str) -> String {
    if let Some(source) = spill_list_source(f) {
        return source;
    }
    let t = f.trim();
    if !is_literal_list(t) {
        return f.to_owned();
    }
    display_items_join(&literal_items(t))
}

fn encode(item: &str) -> String {
    if item.contains(',') { format!("\"{}\"", item.replace('"', "\"\"")) } else { item.to_owned() }
}

fn display_items_join(items: &[String]) -> String {
    items.iter().map(|x| encode(x)).collect::<Vec<_>>().join(",")
}

/// The workbook model's source for a list rule. A literal list typed without quotes, as in Excel's
/// Source box (`Open,In progress,Closed`), becomes the quoted string Excel saves
/// (`"Open,In progress,Closed"`, inner quotes doubled); unquoted, the file would read it as a
/// formula. A formula (`=…`), a reference or a name is kept as before, and an already quoted list
/// is parsed for its items first (see [`literal_items`]) and kept as typed when no item contains
/// a comma. An item containing a comma is written as a quoted field (`""Hello,world""` for the
/// single item `Hello,world`), so the comma inside it does not split it on reopen and saving the
/// encoded form again gives the same source; a comma in a plain item is a separator, as typed.
fn list_source(f: &str) -> String {
    let t = f.trim();
    if let Some(source) = spill_list_source(t) {
        return source;
    }
    if t.is_empty() || t.starts_with('=') || !is_literal_list(t) {
        return f.trim_start_matches('=').to_string();
    }
    if t.starts_with('"') {
        return quoted_list_source(t);
    }
    let items = source_box_items(t).unwrap_or_else(|| literal_items(t));
    if items.iter().any(|x| x.contains(',')) {
        return encode_list_items(&items);
    }
    format!("\"{}\"", t.replace('"', "\"\""))
}

/// The quoted source for a literal list that already starts with a quote (`"a,b"`). A displayed
/// form is parsed first (see [`source_box_items`]) and re-encoded; otherwise items are parsed as
/// in [`literal_items`] (quoted fields first, so an encoded list parses back to the items it was
/// encoded from); with no comma in an item the source is kept as typed, and an item containing a
/// comma is written as a quoted field (see [`encode_list_items`]).
fn quoted_list_source(t: &str) -> String {
    if let Some(items) = source_box_items(t) {
        return encode_list_items(&items);
    }
    let items = literal_items(t);
    if !items.iter().any(|x| x.contains(',')) {
        return t.to_string();
    }
    let encoded = encode_list_items(&items);
    // An already encoded list (inside its outer quotes) stays as typed; a list whose comma
    // item is still plain, or one shown without the outer quotes, is first written in encoded
    // form, so saving it gives the same source from then on.
    let body = t.strip_prefix('"').and_then(|x| x.strip_suffix('"'));
    if body.is_some_and(|body| quoted_fields(body).is_some_and(|fields| fields == items)) {
        return t.to_string();
    }
    encoded
}

/// The quoted source encoding `items`: an item containing a comma is written as a quoted field
/// (`"a,b"`), other items plain, inner quotes doubled, all inside the list's outer quotes.
fn encode_list_items(items: &[String]) -> String {
    let quoted: Vec<String> =
        items.iter().map(|x| if x.contains(',') { format!("\"{}\"", x.replace('"', "\"\"")) } else { x.replace('"', "\"\"") }).collect();
    format!("\"{}\"", quoted.join(","))
}

/// Items joined by a comma followed by a space, for a plain list whose separators are mixed
/// (`Hello, world,Hello,world`): a comma-space inside an item keeps a single-word piece with
/// that item, while a comma without a following space separates items, so the pieces after it
/// are `Hello` and `world`, not `Hello,world` (a comma-containing item like that is preserved
/// only as a quoted field, see [`quoted_fields`]). A list whose separators are all comma-space
/// (`Yes, No, Maybe`) splits on every comma as before, with no joining. `None` in that case,
/// and when there is no comma-space at all or the joining produces no comma-containing item.
fn comma_space_items(f: &str) -> Option<Vec<String>> {
    let body = f.strip_prefix('"').and_then(|x| x.strip_suffix('"')).unwrap_or(f);
    let pieces: Vec<&str> = body.split(',').collect();
    if pieces.len() < 2 {
        return None;
    }
    let comma_space = pieces[1..].iter().any(|p| p.starts_with(' '));
    let comma_without_space = pieces[1..].iter().any(|p| !p.is_empty() && !p.starts_with(' ') && !p.starts_with('"'));
    if !comma_space || !comma_without_space {
        return None;
    }
    if body.contains('"') {
        return None;
    }
    let mut items: Vec<String> = Vec::new();
    let mut i = 0;
    while i < pieces.len() {
        let mut cur = pieces[i].trim().to_string().replace("\"\"", "\"");
        if i + 1 < pieces.len()
            && !cur.contains(' ')
            && !pieces[i + 1].trim().is_empty()
            && !pieces[i + 1].trim().contains(' ')
            && pieces[i + 1].starts_with(' ')
        {
            i += 1;
            cur = format!("{cur}, {}", pieces[i].trim());
        }
        items.push(cur);
        i += 1;
    }
    let items: Vec<String> = items.into_iter().filter(|x| !x.is_empty()).collect();
    items.iter().any(|x| x.contains(',')).then_some(items)
}

/// Whether `body` holds a quote that is not part of a doubled (escaped) quote. A stored list
/// escapes its quotes by doubling them, so an unpaired quote in the body stripped from a fully
/// quoted source means that source was a displayed list of quoted fields, not a stored list.
fn has_stray_quote(body: &str) -> bool {
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        if c == '"' && chars.next() != Some('"') {
            return true;
        }
    }
    false
}

/// The items of a displayed list that a stored list could be mistaken for: a displayed comma
/// item is written as a quoted field, so a list whose first and last items hold commas displays
/// as `"a,b","c,d"`, which also reads as one fully quoted string. Stripping its outer quotes
/// would split the comma items on every comma, so the whole-input quoted-field parse is used
/// when it yields a comma item and the stripped body still holds a stray quote (the
/// quote-comma-quote between the fields). A plain quoted list (`"Yes, No, Maybe"`) has no quote
/// in its body, so it still splits on its commas in [`literal_items`]; and a single quoted field
/// holding one comma (`"a,b"`) is such a plain list split into `a` and `b` there, never a
/// single item.
fn quoted_display_items(f: &str, body: &str) -> Option<Vec<String>> {
    let items = quoted_fields(f)?;
    if !items.iter().any(|x| x.contains(',')) {
        return None;
    }
    if items.len() == 1 || !has_stray_quote(body) {
        return None;
    }
    let items: Vec<String> = items.into_iter().filter(|x| !x.is_empty()).collect();
    (!items.is_empty()).then_some(items)
}

/// The items of a literal list source. A fully quoted list (`"a,b"`) splits on its commas, except
/// a comma inside a quoted field: `"Say ""hi"",Bye"` is `Say "hi"` and `Bye`, and an item written
/// quoted (`""Hello,world"",Bye`) keeps its comma. Without quoted fields a comma is a separator,
/// so `"Yes, No, Maybe"` is three items; only a list mixing comma-space and comma separators
/// (`"Hello, world,Hello,world"`) keeps its comma-space piece with the preceding item, as
/// `Hello, world`, `Hello` and `world` (a comma item without a space is a separator here too,
/// and is preserved only written as a quoted field). Commas in a plain stored list always
/// separate, so `"a,b"` is `a` and `b`; a displayed list's quoted fields are parsed only from
/// Source-box input (see [`source_box_items`]).
fn literal_items(f: &str) -> Vec<String> {
    let body = match f.strip_prefix('"').and_then(|x| x.strip_suffix('"')) {
        Some(body) => body,
        None => return quoted_fields(f).map_or_else(|| fallback_items(f), |items| items.into_iter().filter(|x| !x.is_empty()).collect()),
    };
    if let Some(items) = quoted_fields(body) {
        return items.into_iter().filter(|x| !x.is_empty()).collect();
    }
    if let Some(items) = comma_space_items(body) {
        return items;
    }
    let pieces: Vec<&str> = body.split(',').collect();
    let mut items: Vec<String> = Vec::new();
    let mut i = 0;
    while i < pieces.len() {
        let cur = pieces[i].trim().to_string().replace("\"\"", "\"");
        items.push(cur);
        i += 1;
    }
    items.into_iter().filter(|x| !x.is_empty()).collect()
}

fn fallback_items(f: &str) -> Vec<String> {
    comma_space_items(f).unwrap_or_else(|| f.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect())
}

/// The items of Source-box input (the text a user typed or pasted into the dialog). Unlike a
/// stored `formula1` (see [`literal_items`]), this input may carry a displayer's quoted fields:
/// its items keep commas only where the display form wrote them as quoted fields, so a fully
/// quoted display (`"a,b","c,d"` and a lone `"Hello,world"`) parses as the displayed items.
/// `None` when the display parse fails or holds no comma item, so callers fall back to the
/// stored parse.
fn source_box_items(f: &str) -> Option<Vec<String>> {
    let display_items = match f.strip_prefix('"').and_then(|x| x.strip_suffix('"')) {
        Some(body) => quoted_display_items(f, body),
        None => quoted_fields(f).filter(|items| items.iter().any(|x| x.contains(','))),
    }?;
    Some(display_items.into_iter().filter(|x| !x.is_empty()).collect())
}

/// Items written as quoted fields (`"a,b",c` becomes `a,b` and `c`), or `None` when no quoted
/// field was parsed, or the fields do not cover the whole body. A quoted field may appear at
/// any position, so an encoded list (`a,"b,c"`) parses back to the items it was encoded from;
/// an unquoted item is trimmed of the spaces around its separators. A doubled quote inside a
/// field stands for one quote.
fn quoted_fields(body: &str) -> Option<Vec<String>> {
    if body.is_empty() {
        return None;
    }
    let mut items = Vec::new();
    let mut chars = body.chars().peekable();
    let mut quoted_any = false;
    loop {
        if chars.peek() == Some(&'"') {
            quoted_any = true;
            chars.next();
            let mut cur = String::new();
            loop {
                match chars.next() {
                    // A doubled quote is a literal quote, not the end of the item.
                    Some('"') if chars.peek() == Some(&'"') => {
                        cur.push('"');
                        chars.next();
                    }
                    Some('"') => break,
                    Some(c) => cur.push(c),
                    None => return None,
                }
            }
            items.push(cur);
        } else {
            let mut cur = String::new();
            while let Some(&c) = chars.peek() {
                if c == ',' {
                    break;
                }
                cur.push(c);
                chars.next();
            }
            items.push(cur.trim().replace("\"\"", "\""));
        }
        match chars.next() {
            None => return quoted_any.then_some(items),
            Some(',') => {}
            Some(_) => return None,
        }
    }
}

/// List entries of a list validation (literal or from a range) for the cell `at`. A relative
/// source is written for the rule's top-left cell and read from `at`, as in Excel (`=$B1:$B3` on
/// A1:A9 lists B5:B7 at A5).
pub fn list_items(wb: &Workbook, sheet: usize, at: CellRef, dv: &Validation) -> Vec<String> {
    let f = dv.f1.trim();
    if is_literal_list(f) {
        return literal_items(f);
    }
    let first = RangeRef::top_left(&dv.ranges).unwrap_or(at);
    match gridcraft_calc::evaluate(wb, sheet, at, &formula_at(f, first, at)) {
        Value::Array(a) => a.data.iter().filter(|v| !v.is_empty()).map(Value::display).collect(),
        v if !v.is_empty() && !v.is_error() => vec![v.display()],
        _ => vec![],
    }
}

/// Most entries a searched validation list returns (lists can come from huge ranges).
pub const LIST_MATCH_CAP: usize = 10_000;

/// Source work a searched validation list may do: cells of its range read (or entries of a literal
/// list, or units of formula work for a computed source). A list from a huge range (`$B:$B` on a
/// sheet used to row 1,048,576) stops here instead of reading every cell, whatever is typed.
pub const LIST_SOURCE_BUDGET: usize = 200_000;

/// The entries of a list validation read for search, within a source-work budget.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListSource {
    /// Nonempty entries in list order, up to where the budget ran out.
    pub items: Vec<String>,
    /// The budget ran out before the whole source was read: `items` is only its beginning.
    pub truncated: bool,
}

/// The entries of a list validation for the cell `at`, as [`list_items`] gives them, but reading at
/// most `budget` units of the source (see [`LIST_SOURCE_BUDGET`]). A range source is walked cell by
/// cell, within the sheet's used range, rather than evaluated into an array first.
pub fn list_search_source(wb: &Workbook, sheet: usize, at: CellRef, dv: &Validation, budget: usize) -> ListSource {
    let f = dv.f1.trim();
    if is_literal_list(f) {
        // A literal list is bounded by the rule's text; the budget still caps the entries kept.
        let mut items = list_items(wb, sheet, at, dv);
        let truncated = items.len() > budget;
        items.truncate(budget);
        return ListSource { items, truncated };
    }
    let first = RangeRef::top_left(&dv.ranges).unwrap_or(at);
    let work = u64::try_from(budget).unwrap_or(u64::MAX);
    match gridcraft_calc::evaluate_bounded(wb, sheet, at, &formula_at(f, first, at), work) {
        // One area is read as the evaluator would (several areas or sheets are `#VALUE!`: no list).
        gridcraft_calc::Bounded::Areas(areas) => match areas.as_slice() {
            [a] => walk_area(wb, a.sheet, a.range, budget),
            _ => ListSource::default(),
        },
        gridcraft_calc::Bounded::Value(Value::Array(a)) => {
            let mut out = ListSource::default();
            for (n, v) in a.data.iter().enumerate() {
                if n >= budget {
                    out.truncated = true;
                    break;
                }
                if !v.is_empty() {
                    out.items.push(v.display());
                }
            }
            out
        }
        gridcraft_calc::Bounded::Value(v) if !v.is_empty() && !v.is_error() => ListSource { items: vec![v.display()], truncated: false },
        gridcraft_calc::Bounded::Value(_) => ListSource::default(),
        gridcraft_calc::Bounded::Exhausted => ListSource { items: vec![], truncated: true },
    }
}

/// The nonempty values of `range` on `sheet`, row-major, reading at most `budget` cells. Without
/// spilled values in the range only stored cells are visited; with them, every cell inside the
/// sheet's used range (and the spills) is. Each visited cell counts against the budget.
fn walk_area(wb: &Workbook, sheet: usize, range: RangeRef, budget: usize) -> ListSource {
    let mut out = ListSource::default();
    let Some(sh) = wb.sheet(sheet) else { return out };
    let spilled = sh.spill_ranges.values().filter_map(|r| r.intersection(&range)).collect::<Vec<_>>();
    let mut seen = 0usize;
    let mut take = |v: &Value, out: &mut ListSource| {
        if seen >= budget {
            out.truncated = true;
            return false;
        }
        seen += 1;
        if !v.is_empty() {
            out.items.push(v.display());
        }
        true
    };
    if spilled.is_empty() {
        for (_, cell) in sh.cells.iter_range(range) {
            if !take(&cell.value, &mut out) {
                break;
            }
        }
    } else {
        let extent = spilled.iter().fold(sh.used_range(), |u, r| Some(u.map_or(*r, |u| u.union(r))));
        let Some(range) = extent.and_then(|u| u.intersection(&range)) else { return out };
        for c in range.iter() {
            if !take(&sh.value(c), &mut out) {
                break;
            }
        }
    }
    out
}

/// Text folded for list search: lower case, with the accents of Latin letters removed
/// (`É` → `e`, `ß` → `ss`, `Œ` → `oe`, `Ộ` → `o`) and combining marks dropped. Covers Latin-1,
/// Latin Extended-A and -B and Latin Extended Additional; other scripts keep their marks.
pub fn search_fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars().flat_map(char::to_lowercase) {
        match fold_latin(ch) {
            Some(f) => out.push_str(f),
            None => out.push(ch),
        }
    }
    out
}

/// The unaccented spelling of a lower-case Latin letter (`é` → `e`, `ß` → `ss`, `ộ` → `o`);
/// combining marks fold to nothing. `None` leaves the character as it is.
fn fold_latin(c: char) -> Option<&'static str> {
    Some(match c {
        '\u{300}'..='\u{36f}' => "",
        'à'..='å' | 'ā' | 'ă' | 'ą' => "a",
        'æ' => "ae",
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
        'ð' | 'ď' | 'đ' => "d",
        'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
        'ĥ' | 'ħ' => "h",
        'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
        'ĵ' => "j",
        'ķ' => "k",
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => "l",
        'ñ' | 'ń' | 'ņ' | 'ň' => "n",
        'ò'..='ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => "o",
        'œ' => "oe",
        'ŕ' | 'ŗ' | 'ř' => "r",
        'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => "s",
        'ß' => "ss",
        'ţ' | 'ť' | 'ŧ' | 'ț' => "t",
        'þ' => "th",
        'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
        'ŵ' => "w",
        'ý' | 'ÿ' | 'ŷ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        // Latin Extended-B and Latin Extended Additional (Vietnamese, pinyin tones, …): the base
        // letter of each canonical decomposition (Unicode 15).
        'ǎ' | 'ǟ' | 'ǡ' | 'ǻ' | 'ȁ' | 'ȃ' | 'ȧ' | 'ḁ' | 'ạ' | 'ả' | 'ấ' | 'ầ' | 'ẩ' | 'ẫ' | 'ậ' | 'ắ' | 'ằ' | 'ẳ' | 'ẵ' | 'ặ' => {
            "a"
        }
        'ḃ' | 'ḅ' | 'ḇ' => "b",
        'ḉ' => "c",
        'ḋ' | 'ḍ' | 'ḏ' | 'ḑ' | 'ḓ' => "d",
        'ȅ' | 'ȇ' | 'ȩ' | 'ḕ' | 'ḗ' | 'ḙ' | 'ḛ' | 'ḝ' | 'ẹ' | 'ẻ' | 'ẽ' | 'ế' | 'ề' | 'ể' | 'ễ' | 'ệ' => "e",
        'ḟ' => "f",
        'ǧ' | 'ǵ' | 'ḡ' => "g",
        'ȟ' | 'ḣ' | 'ḥ' | 'ḧ' | 'ḩ' | 'ḫ' | 'ẖ' => "h",
        'ǐ' | 'ȉ' | 'ȋ' | 'ḭ' | 'ḯ' | 'ỉ' | 'ị' => "i",
        'ǰ' => "j",
        'ǩ' | 'ḱ' | 'ḳ' | 'ḵ' => "k",
        'ḷ' | 'ḹ' | 'ḻ' | 'ḽ' => "l",
        'ḿ' | 'ṁ' | 'ṃ' => "m",
        'ǹ' | 'ṅ' | 'ṇ' | 'ṉ' | 'ṋ' => "n",
        'ơ' | 'ǒ' | 'ǫ' | 'ǭ' | 'ȍ' | 'ȏ' | 'ȫ' | 'ȭ' | 'ȯ' | 'ȱ' | 'ṍ' | 'ṏ' | 'ṑ' | 'ṓ' | 'ọ' | 'ỏ' | 'ố' | 'ồ' | 'ổ' | 'ỗ' | 'ộ' | 'ớ' | 'ờ'
        | 'ở' | 'ỡ' | 'ợ' => "o",
        'ṕ' | 'ṗ' => "p",
        'ȑ' | 'ȓ' | 'ṙ' | 'ṛ' | 'ṝ' | 'ṟ' => "r",
        'ṡ' | 'ṣ' | 'ṥ' | 'ṧ' | 'ṩ' => "s",
        'ṫ' | 'ṭ' | 'ṯ' | 'ṱ' | 'ẗ' => "t",
        'ư' | 'ǔ' | 'ǖ' | 'ǘ' | 'ǚ' | 'ǜ' | 'ȕ' | 'ȗ' | 'ṳ' | 'ṵ' | 'ṷ' | 'ṹ' | 'ṻ' | 'ụ' | 'ủ' | 'ứ' | 'ừ' | 'ử' | 'ữ' | 'ự' => {
            "u"
        }
        'ṽ' | 'ṿ' => "v",
        'ẁ' | 'ẃ' | 'ẅ' | 'ẇ' | 'ẉ' | 'ẘ' => "w",
        'ẋ' | 'ẍ' => "x",
        'ȳ' | 'ẏ' | 'ẙ' | 'ỳ' | 'ỵ' | 'ỷ' | 'ỹ' => "y",
        'ẑ' | 'ẓ' | 'ẕ' => "z",
        _ => return None,
    })
}

/// The search term as typed, folded for [`search_matches`]. Leading spaces are ignored.
pub fn search_term(typed: &str) -> String {
    search_fold(typed.trim_start())
}

/// Whether a folded list entry matches a folded search term, as Excel's in-cell list search:
/// the term appears as one piece that starts at the beginning of a word ("United St" finds
/// "Los Angeles - United States", "geles" and "United Amer" don't).
pub fn search_matches(folded_item: &str, folded_term: &str) -> bool {
    if folded_term.is_empty() {
        return true;
    }
    let mut prev: Option<char> = None;
    for (i, ch) in folded_item.char_indices() {
        if prev.is_none_or(|p| !p.is_alphanumeric()) && folded_item.get(i..).is_some_and(|rest| rest.starts_with(folded_term)) {
            return true;
        }
        prev = Some(ch);
    }
    false
}

/// Indices of the list entries matching `typed`, in list order, at most `cap` of them.
pub fn filter_list_items(items: &[String], typed: &str, cap: usize) -> Vec<usize> {
    let term = search_term(typed);
    items.iter().enumerate().filter(|(_, it)| search_matches(&search_fold(it), &term)).map(|(i, _)| i).take(cap).collect()
}

/// `data.validationList`: a cell's list validation entries, searched like the in-cell dropdown,
/// at most [`LIST_MATCH_CAP`] of them, from at most [`LIST_SOURCE_BUDGET`] of source work.
/// `truncated` says that more entries may exist (past the match cap, or past the source budget).
pub(super) fn validation_list_cmd(s: &mut Session, p: &Json) -> Result<Json> {
    let d = s.doc()?;
    let at = cell_param(s, p, "cell")?.unwrap_or(d.selection.active);
    let sheet = d.wb.active_sheet();
    let dv =
        d.wb.sheet(sheet)
            .and_then(|sh| sh.validations.iter().find(|v| v.kind == ValidationKind::List && v.ranges.iter().any(|r| r.contains(at))))
            .ok_or_else(|| EngineError::Other(format!("{} has no list validation", at.a1())))?;
    let ListSource { items, truncated: source_truncated } = list_search_source(&d.wb, sheet, at, dv, LIST_SOURCE_BUDGET);
    let picked: Vec<usize> = match str_param(p, "search") {
        Some(term) => filter_list_items(&items, term, LIST_MATCH_CAP.saturating_add(1)),
        None => (0..items.len().min(LIST_MATCH_CAP.saturating_add(1))).collect(),
    };
    let truncated = source_truncated || picked.len() > LIST_MATCH_CAP;
    let out: Vec<&String> = picked.iter().take(LIST_MATCH_CAP).filter_map(|&i| items.get(i)).collect();
    Ok(json!({"items": out, "truncated": truncated}))
}

/// Checks typed input against the validation of a cell. `Ok(None)` = valid.
pub fn check_validation(wb: &Workbook, sheet: usize, at: CellRef, input: &str) -> Option<(Validation, String)> {
    let sh = wb.sheet(sheet)?;
    let dv = sh.validations.iter().find(|d| d.ranges.iter().any(|r| r.contains(at)))?;
    if dv.kind == ValidationKind::Any || !dv.show_error {
        return None;
    }
    if input.is_empty() && dv.allow_blank {
        return None;
    }
    let v = gridcraft_core::parse::parse_input(input, wb.date_system).value;
    // The formulas are written for the top-left cell of all the areas and see the value being entered,
    // as in Excel (a custom `=A1>10` on A1:A9 checks A5's new value at A5).
    let first = RangeRef::top_left(&dv.ranges).unwrap_or(at);
    let original = wb;
    let entered;
    let wb = if sh.value(at) == v {
        wb
    } else {
        let mut w = wb.clone();
        if let Some(sh) = w.sheet_mut(sheet) {
            let style = sh.style_id(at);
            sh.cells.set(at, Cell { value: v.clone(), style, ..Default::default() });
        }
        entered = w;
        &entered
    };
    let eval = |f: &str| gridcraft_calc::evaluate(wb, sheet, at, &formula_at(f, first, at));
    let num = |f: &str| eval(f).to_number().ok();
    let ok = match dv.kind {
        // The list is the one the dropdown showed before the entry, as in Excel: a source that takes
        // in the cell itself (`=$A1:$A2` on A2:A3 is A2:A3 at A3) doesn't list the value being typed.
        ValidationKind::List => list_items(original, sheet, at, dv).iter().any(|x| x.eq_ignore_ascii_case(input)),
        ValidationKind::Custom => eval(&dv.f1).to_bool().unwrap_or(false),
        ValidationKind::TextLength => {
            let n = input.chars().count() as f64;
            compare_op(dv.op, n, num(&dv.f1), dv.f2.as_deref().and_then(num))
        }
        _ => match v.as_f64() {
            Some(n) => {
                if dv.kind == ValidationKind::Whole && n.fract() != 0.0 {
                    false
                } else {
                    compare_op(dv.op, n, num(&dv.f1), dv.f2.as_deref().and_then(num))
                }
            }
            None => false,
        },
    };
    if ok {
        return None;
    }
    let msg = if dv.error_message.is_empty() {
        "This value doesn't match the data validation restrictions defined for this cell.".to_string()
    } else {
        dv.error_message.clone()
    };
    Some((dv.clone(), msg))
}

/// A formula written for `first`, as seen from `at` (relative references shifted).
fn formula_at(f: &str, first: CellRef, at: CellRef) -> String {
    if first == at {
        return f.to_string();
    }
    match gridcraft_formula::parse(f.trim_start_matches('=')) {
        Ok(e) => gridcraft_formula::print(&gridcraft_formula::adjust::shift_relative(
            e,
            at.row as i64 - first.row as i64,
            at.col as i64 - first.col as i64,
        )),
        Err(_) => f.to_string(),
    }
}

/// Moves the relative references of a rule formula written for `first` so it reads the same cells from `to`
/// (pasting a rule); text without relative references (constants, literal lists) stays as typed.
pub(in super::super) fn move_rule_formula(f: &str, first: CellRef, to: CellRef) -> String {
    if first == to {
        return f.to_string();
    }
    let moved = formula_at(f, first, to);
    let has_relative = gridcraft_formula::parse(f.trim_start_matches('=')).is_ok_and(|e| gridcraft_formula::print(&e) != moved);
    let eq = if f.starts_with('=') { "=" } else { "" };
    if has_relative { format!("{eq}{moved}") } else { f.to_string() }
}

fn compare_op(op: CfOperator, n: f64, a: Option<f64>, b: Option<f64>) -> bool {
    let Some(a) = a else { return false };
    match op {
        CfOperator::Between => b.is_some_and(|b| n >= a.min(b) && n <= a.max(b)),
        CfOperator::NotBetween => b.is_some_and(|b| n < a.min(b) || n > a.max(b)),
        CfOperator::Equal => n == a,
        CfOperator::NotEqual => n != a,
        CfOperator::Greater => n > a,
        CfOperator::Less => n < a,
        CfOperator::GreaterOrEqual => n >= a,
        CfOperator::LessOrEqual => n <= a,
    }
}

pub(super) fn validate_cmd(s: &mut Session, p: &Json) -> Result<Json> {
    let d = s.doc()?;
    let at = cell_param(s, p, "cell")?.unwrap_or(d.selection.active);
    let input = str_param(p, "input").unwrap_or("");
    match check_validation(&d.wb, d.wb.active_sheet(), at, input) {
        None => Ok(json!({"ok": true})),
        Some((dv, msg)) => Ok(json!({"ok": false, "message": msg, "title": dv.error_title, "style": format!("{:?}", dv.error_style)})),
    }
}

pub(super) fn circle_invalid(s: &mut Session, _: &Json) -> Result<Json> {
    let d = s.doc()?;
    let sheet = d.wb.active_sheet();
    let Some(sh) = d.wb.sheet(sheet) else { return Err(EngineError::NoDocument) };
    let mut bad_cells = Vec::new();
    // One scan allowance for the whole command: duplicate or overlapping ranges don't multiply it.
    let mut budget = 100_000usize;
    // Cells were left unchecked because the allowance ran out: said in the result.
    let mut truncated = false;
    for dv in &sh.validations {
        for r in &dv.ranges {
            let r = sh.used_range().and_then(|u| r.intersection(&u));
            let Some(r) = r else { continue };
            truncated |= r.count() > budget as u64;
            for c in r.iter().take(budget) {
                budget -= 1;
                let text = sh.input_text(c);
                if !text.is_empty() && check_validation(&d.wb, sheet, c, &text).is_some() {
                    bad_cells.push(c.a1());
                }
            }
        }
    }
    Ok(json!({"invalid": bad_cells, "truncated": truncated}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_source_reencodes_an_encoded_comma_item_identically() {
        // `Hello, world` keeps its comma-space only in a mixed list; the encoded form writes
        // that item as a quoted field, and saving it again gives the same source and items.
        let encoded = list_source("\"Hello, world,Hello,world\"");
        assert_eq!(encoded, "\"\"Hello, world\",Hello,world\"");
        assert_eq!(list_source(&encoded), encoded);
        assert_eq!(literal_items(&encoded), ["Hello, world", "Hello", "world"]);
        // The displayed source saves back to the same items, so a comma item survives
        // editing the rule in the dialog and saving it again.
        let shown = display_validation_list_source(&encoded);
        assert_eq!(shown, "\"Hello, world\",Hello,world");
        assert_eq!(literal_items(&shown), ["Hello, world", "Hello", "world"]);
        assert_eq!(list_source(&shown), encoded);
        // The same holds when the comma-containing item is not the first item.
        let later = "\"a,\"b,c\"\"";
        assert_eq!(list_source(later), later);
        assert_eq!(literal_items(later), ["a", "b,c"]);
        // A plain comma-space list keeps every comma a separator.
        assert_eq!(literal_items("\"Yes, No, Maybe\""), ["Yes", "No", "Maybe"]);
        assert_eq!(list_source("Yes, No, Maybe"), "\"Yes, No, Maybe\"");
        assert_eq!(list_source(&list_source("Yes, No, Maybe")), "\"Yes, No, Maybe\"");
    }
}
