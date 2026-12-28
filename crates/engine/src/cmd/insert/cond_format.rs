use super::{
    Anchor, BorderLine, BorderStyle, Borders, CfOperator, CfRule, CfValueKind, Color, CondFormat, EngineError, Fill, Json, Result, Session, Shape,
    ShapeKind, Style, anchor_mode_param, bad, bool_param, cell_param, edit, f64_param, json, ok, str_param, target_ranges, target_sheet, u32_param,
};

#[cfg(test)]
pub(super) fn compiled() -> bool {
    true
}

// ---------------------------------------------------------------- conditional formatting

fn preset_style(name: &str) -> Style {
    let mut s = Style::default();
    match name {
        "redText" => s.font.color = Color::rgb(0x9C, 0x00, 0x06),
        "yellowFill" | "yellowFillDarkYellowText" => {
            s.fill = Fill::solid(Color::rgb(0xFF, 0xEB, 0x9C));
            s.font.color = Color::rgb(0x9C, 0x57, 0x00);
        }
        "greenFill" | "greenFillDarkGreenText" => {
            s.fill = Fill::solid(Color::rgb(0xC6, 0xEF, 0xCE));
            s.font.color = Color::rgb(0x00, 0x61, 0x00);
        }
        "lightRedFill" => s.fill = Fill::solid(Color::rgb(0xFF, 0xC7, 0xCE)),
        "redBorder" => {
            let l = BorderLine { style: BorderStyle::Thin, color: Color::rgb(0xC0, 0x00, 0x00) };
            s.borders = Borders { left: l, right: l, top: l, bottom: l, ..Default::default() };
        }
        _ => {
            s.fill = Fill::solid(Color::rgb(0xFF, 0xC7, 0xCE));
            s.font.color = Color::rgb(0x9C, 0x00, 0x06);
        }
    }
    s
}

/// Whether `v` is one formula string literal: `"…"` with every inner quote doubled.
fn is_string_literal(v: &str) -> bool {
    v.len() >= 2 && v.starts_with('"') && v.ends_with('"') && v.get(1..v.len() - 1).is_some_and(|inner| !inner.replace("\"\"", "").contains('"'))
}

/// A conditional format's `style` as the model's `Style` JSON (`font`, `fill`, `borders`, `align`,
/// `num_fmt`, `protection`, `dxf_stated`, merged over the default by the caller), where a colour
/// may also be written as `format_range` takes it (`"#RRGGBB"`, `{theme, tint}`, `"auto"`) and
/// `fill` may be a colour alone (a solid fill) or `"none"` (no fill). An unknown key is an error
/// rather than dropped: dropped, it left a rule with an empty format that matches and shows nothing.
fn cf_style_json(st: &Json, cmd: &str) -> Result<Json> {
    // `dxf_stated` is part of the model's `Style` JSON: a rule's style read back from
    // `home.manageRules` carries it, and an unchanged round trip submits it as it was.
    const KEYS: [&str; 7] = ["font", "fill", "borders", "align", "num_fmt", "protection", "dxf_stated"];
    let err = |m: String| bad(cmd, m);
    let Some(obj) = st.as_object() else { return Err(err("`style` must be an object, e.g. {\"fill\": \"#FFC7CE\"}".into())) };
    let mut st = obj.clone();
    if let Some(k) = st.keys().find(|k| !KEYS.contains(&k.as_str())) {
        let hint = if k == "preset" { "; a preset goes in `rule.preset`" } else { "" };
        return Err(err(format!("unknown key `{k}` in `style` (known: {}){hint}", KEYS.join(", "))));
    }
    // A colour written the way the other formatting commands take it, as the model stores it.
    let color = |v: &mut Json, what: &str| -> Result<()> {
        if v.is_string() || v.get("theme").is_some() {
            let c = crate::cmd::format::color_param(Some(v)).ok_or_else(|| err(format!("invalid colour {v} for `{what}`")))?;
            *v = serde_json::to_value(c).map_err(|e| EngineError::Other(e.to_string()))?;
        }
        Ok(())
    };
    if let Some(f) = st.get_mut("font").and_then(Json::as_object_mut)
        && let Some(c) = f.get_mut("color")
    {
        color(c, "font.color")?;
    }
    if let Some(fill) = st.get_mut("fill") {
        // `"none"` (or `"auto"`) is no fill, as `home.fillColor` reads it, not a solid automatic one.
        if fill.is_string() && crate::cmd::format::color_param(Some(fill)) == Some(Color::Auto) {
            *fill = serde_json::to_value(Fill::default()).map_err(|e| EngineError::Other(e.to_string()))?;
        } else if fill.is_string() || fill.get("theme").is_some() {
            *fill = json!({"pattern": "Solid", "fg": fill.clone()});
        }
        if let Some(f) = fill.as_object_mut() {
            for k in ["fg", "bg"] {
                if let Some(c) = f.get_mut(k) {
                    color(c, &format!("fill.{k}"))?;
                }
            }
            // A colour with no pattern is a solid fill, not an invisible one.
            if f.contains_key("fg") && !f.contains_key("pattern") {
                f.insert("pattern".into(), json!("Solid"));
            }
        }
    }
    if let Some(b) = st.get_mut("borders").and_then(Json::as_object_mut) {
        for (side, line) in b.iter_mut() {
            if let Some(c) = line.get_mut("color") {
                color(c, &format!("borders.{side}.color"))?;
            }
        }
    }
    Ok(Json::Object(st))
}

/// #1999: a formula that doesn't parse must never reach the workbook — Excel refuses to open
/// files carrying it, even in repair mode. Validated here so the API and the New Rule dialog
/// (which dispatches this command) share one gate, the way Excel's object model refuses.
fn check_cf_formula(cmd: &str, what: &str, formula: &str) -> Result<()> {
    // Strip exactly one leading '=', the way the XLSX writer does: a value like '===A1'
    // only parses after several strips and would still be saved unparseable. (#1999 review)
    let parsed = formula.strip_prefix('=').unwrap_or(formula);
    // A rule with no formula never applies; the dialog also keeps OK disabled for it.
    if parsed.trim().is_empty() {
        return Err(bad(cmd, format!("the {what} formula is empty")));
    }
    if gridcraft_formula::parse(parsed).is_err() {
        return Err(bad(cmd, format!("invalid {what} formula `{formula}` — it does not parse; Excel would reject the saved file")));
    }
    Ok(())
}

fn check_cf_value(cmd: &str, what: &str, v: &gridcraft_model::features::CfValueKind) -> Result<()> {
    if let gridcraft_model::features::CfValueKind::Formula(f) = v {
        check_cf_formula(cmd, what, f)?;
    }
    Ok(())
}

fn check_cf_rule(cmd: &str, rule: &CfRule) -> Result<()> {
    match rule {
        CfRule::CellIs { a, b, .. } => {
            check_cf_formula(cmd, "comparison value", a)?;
            if let Some(b) = b {
                check_cf_formula(cmd, "second comparison value", b)?;
            }
        }
        CfRule::Expression { formula, .. } => check_cf_formula(cmd, "rule", formula)?,
        CfRule::DataBar { min, max, .. } => {
            check_cf_value(cmd, "data bar minimum", min)?;
            check_cf_value(cmd, "data bar maximum", max)?;
        }
        CfRule::ColorScale { stops } => {
            for (kind, _) in stops {
                check_cf_value(cmd, "color scale threshold", kind)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Most gradient stops a conditional-format rule may carry when submitted as JSON. Imported
/// files keep every stop (the model has no cap), but a rule's differential style is written
/// with two XML elements per stop into the styles or worksheet part; refusing an oversized
/// submitted list here gives a clear error instead of a workbook that cannot be saved.
const MAX_CF_GRADIENT_STOPS: usize = 1024;

fn cf_style(rule: &Json, cmd: &str, inherited: Option<&Style>) -> Result<Style> {
    let g = |k: &str| rule.get(k).and_then(Json::as_str).map(str::to_string);
    // An edit that neither names a style nor a preset keeps the rule's existing style: an
    // imported rule can carry more gradient stops than the submission bound below allows, and
    // changing its formula need not resubmit them.
    if inherited.is_some() && rule.get("style").is_none_or(Json::is_null) && rule.get("preset").is_none() {
        return Ok(inherited.cloned().unwrap_or_default());
    }
    match rule.get("style") {
        Some(st) if !st.is_null() => {
            let st = cf_style_json(st, cmd)?;
            let base = serde_json::to_value(Style::default()).map_err(|e| EngineError::Other(e.to_string()))?;
            let mut style: Style = serde_json::from_value(crate::cmd::format::merge_json(base, &st)).map_err(|e| bad(cmd, e.to_string()))?;
            // A gradient's stops may be submitted in any order; rendering samples them in
            // position order, so normalise the differential style when the rule is parsed.
            style.fill.normalize();
            if let Some(gradient) = style.fill.gradient.as_ref()
                && gradient.stops.len() > MAX_CF_GRADIENT_STOPS
            {
                // An imported rule keeps every stop, and an automation round trip that submits
                // that rule's style unchanged is not a new stop list. Only a style that differs
                // from the rule being edited (or a new rule) is held to the cap. The inherited
                // style is returned (normalized only in the comparison clone) so it keeps its
                // shared gradient handle instead of storing the freshly parsed copy.
                if let Some(old) = inherited {
                    let mut compared = old.clone();
                    compared.fill.normalize();
                    if compared == style {
                        return Ok(compared);
                    }
                }
                return Err(bad(
                    cmd,
                    format!("a conditional-format gradient may have at most {MAX_CF_GRADIENT_STOPS} stops (got {})", gradient.stops.len()),
                ));
            }
            Ok(style)
        }
        _ => Ok(preset_style(g("preset").as_deref().unwrap_or("lightRedFillDarkRedText"))),
    }
}

fn cf_value_kind(v: Option<&Json>, default: CfValueKind, cmd: &str) -> Result<CfValueKind> {
    let Some(Json::Object(o)) = v else { return Ok(default) };
    let t = o.get("type").and_then(Json::as_str).unwrap_or("num");
    // A value that is given must be a number: a string used to be read as 0 without a word.
    // Only an omitted `value` defaults to zero.
    let number = || -> Result<f64> {
        match o.get("value") {
            None => Ok(0.0),
            Some(v) => v.as_f64().ok_or_else(|| bad(cmd, format!("the `{t}` stop's `value` must be a number, not {v}"))),
        }
    };
    Ok(match t {
        "min" => CfValueKind::Min,
        "max" => CfValueKind::Max,
        // The dialog clamps these to 0-100; engine callers get the same range.
        "percent" => CfValueKind::Percent(number()?.clamp(0.0, 100.0)),
        "percentile" => CfValueKind::Percentile(number()?.clamp(0.0, 100.0)),
        "formula" => {
            let f = o.get("value").and_then(Json::as_str).unwrap_or("");
            if f.trim().is_empty() {
                return Err(bad(cmd, "a formula stop needs a formula"));
            }
            // Stored exactly: the evaluator takes the formula as written.
            CfValueKind::Formula(f.into())
        }
        "num" => CfValueKind::Number(number()?),
        other => return Err(bad(cmd, format!("unknown stop type `{other}`"))),
    })
}

fn cf_rule(rule: &Json, cmd: &str, inherited: Option<&Style>) -> Result<CfRule> {
    let g = |k: &str| rule.get(k).and_then(Json::as_str).map(str::to_string);
    let style = Box::new(cf_style(rule, cmd, inherited)?);
    let kind = g("type").unwrap_or_else(|| "cellIs".into());
    match kind.as_str() {
        "cellIs" => {
            // Excel's file and VBA names (`lessThan`, …) are accepted too.
            let op = match g("operator").as_deref().unwrap_or("greater") {
                "between" => CfOperator::Between,
                "notBetween" => CfOperator::NotBetween,
                "equal" => CfOperator::Equal,
                "notEqual" => CfOperator::NotEqual,
                "less" | "lessThan" => CfOperator::Less,
                "greaterOrEqual" | "greaterThanOrEqual" => CfOperator::GreaterOrEqual,
                "lessOrEqual" | "lessThanOrEqual" => CfOperator::LessOrEqual,
                "greater" | "greaterThan" => CfOperator::Greater,
                other => return Err(bad(cmd, format!("unknown operator `{other}`"))),
            };
            let a = rule.get("value").map(crate::cmd::edit::json_to_input).unwrap_or_default();
            let b = rule.get("value2").map(crate::cmd::edit::json_to_input);
            let quote = |v: String| {
                // A number, a formula, or text already written as a string literal (`"Closed"`, as
                // in the file and in openpyxl's `CellIsRule`) is kept; other text is quoted.
                if gridcraft_core::parse::parse_number_text(&v).is_some() || v.starts_with('=') {
                    v.trim_start_matches('=').to_string()
                } else if is_string_literal(&v) {
                    v
                } else {
                    format!("\"{}\"", v.replace('"', "\"\""))
                }
            };
            Ok(CfRule::CellIs { op, a: quote(a), b: b.map(quote), style })
        }
        "expression" => Ok(CfRule::Expression { formula: g("formula").unwrap_or_default().trim_start_matches('=').to_string(), style }),
        "containsText" => Ok(CfRule::ContainsText { text: g("text").unwrap_or_default(), style }),
        "notContainsText" => Ok(CfRule::NotContainsText { text: g("text").unwrap_or_default(), style }),
        "beginsWith" => Ok(CfRule::BeginsWith { text: g("text").unwrap_or_default(), style }),
        "endsWith" => Ok(CfRule::EndsWith { text: g("text").unwrap_or_default(), style }),
        "blanks" => Ok(CfRule::Blanks { style }),
        "noBlanks" => Ok(CfRule::NoBlanks { style }),
        "errors" => Ok(CfRule::Errors { style }),
        "noErrors" => Ok(CfRule::NoErrors { style }),
        "duplicate" => Ok(CfRule::Duplicate { style }),
        "unique" => Ok(CfRule::Unique { style }),
        "top10" => Ok(CfRule::Top10 {
            bottom: rule.get("bottom").and_then(Json::as_bool).unwrap_or(false),
            percent: rule.get("percent").and_then(Json::as_bool).unwrap_or(false),
            rank: rule.get("rank").and_then(Json::as_u64).unwrap_or(10) as u32,
            style,
        }),
        "aboveAverage" => {
            Ok(CfRule::AboveAverage { below: rule.get("below").and_then(Json::as_bool).unwrap_or(false), equal: false, std_dev: 0, style })
        }
        "timePeriod" => Ok(CfRule::TimePeriod { period: g("period").unwrap_or_else(|| "today".into()), style }),
        "colorScale" => {
            let stops = if let Some(stops) = rule.get("stops") {
                // A present but misshapen `stops` is a mistake, not a request for `colors`.
                let list = stops.as_array().ok_or_else(|| bad(cmd, "`stops` must be an array"))?;
                let mut out = Vec::with_capacity(list.len().min(3));
                for stop in list {
                    let color = crate::cmd::format::color_param(stop.get("color")).ok_or_else(|| bad(cmd, "a colour-scale stop needs a colour"))?;
                    out.push((cf_value_kind(Some(stop), CfValueKind::Min, cmd)?, color));
                }
                if !(2..=3).contains(&out.len()) {
                    return Err(bad(cmd, "a colour scale needs two or three stops"));
                }
                out
            } else {
                let cols: Vec<Color> = rule
                    .get("colors")
                    .and_then(Json::as_array)
                    .map(|a| a.iter().filter_map(|c| crate::cmd::format::color_param(Some(c))).collect())
                    .unwrap_or_else(|| vec![Color::rgb(0xF8, 0x69, 0x6B), Color::rgb(0xFF, 0xEB, 0x84), Color::rgb(0x63, 0xBE, 0x7B)]);
                match cols.len() {
                    2 => vec![(CfValueKind::Min, cols[0]), (CfValueKind::Max, cols[1])],
                    _ => vec![
                        (CfValueKind::Min, cols.first().copied().unwrap_or_default()),
                        (CfValueKind::Percentile(50.0), cols.get(1).copied().unwrap_or_default()),
                        (CfValueKind::Max, cols.get(2).copied().unwrap_or_default()),
                    ],
                }
            };
            Ok(CfRule::ColorScale { stops })
        }
        "dataBar" => Ok(CfRule::DataBar {
            min: cf_value_kind(rule.get("min"), CfValueKind::Min, cmd)?,
            max: cf_value_kind(rule.get("max"), CfValueKind::Max, cmd)?,
            color: crate::cmd::format::color_param(rule.get("color")).unwrap_or(Color::rgb(0x63, 0x8E, 0xC6)),
            gradient: rule.get("gradient").and_then(Json::as_bool).unwrap_or(true),
            show_value: true,
        }),
        "iconSet" => Ok(CfRule::IconSet {
            set: g("set").unwrap_or_else(|| "3TrafficLights1".into()),
            thresholds: vec![],
            reverse: rule.get("reverse").and_then(Json::as_bool).unwrap_or(false),
            show_value: true,
        }),
        other => Err(bad(cmd, format!("unknown rule type `{other}`"))),
    }
}

pub(super) fn add_cf(s: &mut Session, p: &Json) -> Result<Json> {
    let ranges = target_ranges(s, p)?;
    let sheet = target_sheet(s, p)?;
    let Some(rule) = p.get("rule") else {
        s.ui_requests.push(crate::UiRequest::Dialog("newFormattingRule".into(), json!({})));
        return ok();
    };
    let rule = cf_rule(rule, "home.conditionalFormat", None)?;
    check_cf_rule("home.conditionalFormat", &rule)?;
    crate::cmd::refuse_unless_allowed(s, sheet, "Changing conditional formatting", |p| p.format_cells)?;
    edit(s, |cx| {
        let sh = cx.sheet_mut(sheet)?;
        let priority = sh.cond_formats.iter().map(|c| c.priority).max().unwrap_or(0) + 1;
        // New rules take precedence over older ones.
        for cf in sh.cond_formats.iter_mut() {
            cf.priority += 1;
        }
        sh.cond_formats.insert(0, CondFormat { ranges: ranges.clone(), rule, priority: 1, stop_if_true: false });
        let _ = priority;
        Ok(json!({"rules": sh.cond_formats.len()}))
    })
}

pub(super) fn clear_cf(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    let whole = bool_param(p, "sheet").unwrap_or(false);
    let ranges = target_ranges(s, p)?;
    crate::cmd::refuse_unless_allowed(s, sheet, "Changing conditional formatting", |p| p.format_cells)?;
    edit(s, |cx| {
        let sh = cx.sheet_mut(sheet)?;
        if whole {
            sh.cond_formats.clear();
        } else {
            crate::cmd::data::remove_rule_cells(&mut sh.cond_formats, &ranges);
        }
        Ok(Json::Null)
    })
}

pub(super) fn manage_cf(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    if p.get("delete").is_none() && p.get("moveUp").is_none() && p.get("moveDown").is_none() && p.get("edit").is_none() {
        let list: Vec<Json> = s
            .doc()?
            .wb
            .sheet(sheet)
            .map(|sh| {
                sh.cond_formats
                    .iter()
                    .map(|c| json!({"ranges": c.ranges.iter().map(|r| r.a1()).collect::<Vec<_>>(), "rule": c.rule, "priority": c.priority}))
                    .collect()
            })
            .unwrap_or_default();
        return Ok(json!({"rules": list}));
    }
    let delete_index = u32_param(p, "delete").map(|v| v as usize);
    let edited = match (p.get("edit"), p.get("rule")) {
        (None, _) => None,
        (Some(_), None) => return Err(bad("home.manageRules", "missing `rule` for an edit")),
        (Some(e), Some(rule)) => {
            let i = e.as_u64().ok_or_else(|| bad("home.manageRules", "`edit` must be a rule index"))?;
            // A number too large for `usize` on this target names no rule: casting it would
            // wrap to a real index and replace that rule instead of reporting out of range.
            let i = usize::try_from(i).map_err(|_| bad("home.manageRules", format!("no conditional format at index {i}")))?;
            // A combined delete-and-edit removes first, so inherit from the rule that the edit
            // index names in that post-delete list, not the one it names before the shift.
            let inherited = s.doc()?.wb.sheet(sheet).and_then(|sh| {
                let target = match delete_index {
                    Some(d) if d < sh.cond_formats.len() && d <= i => i.checked_add(1)?,
                    _ => i,
                };
                sh.cond_formats.get(target).and_then(|cf| cf.rule.style()).cloned()
            });
            let rule = cf_rule(rule, "home.manageRules", inherited.as_ref())?;
            check_cf_rule("home.manageRules", &rule)?;
            Some((i, rule))
        }
    };
    crate::cmd::refuse_unless_allowed(s, sheet, "Changing conditional formatting", |p| p.format_cells)?;
    edit(s, |cx| {
        let sh = cx.sheet_mut(sheet)?;
        // The count is taken again after each step: a delete shortens the list.
        if let Some(i) = delete_index
            && i < sh.cond_formats.len()
        {
            sh.cond_formats.remove(i);
        }
        if let Some((i, rule)) = edited {
            let cf = sh.cond_formats.get_mut(i).ok_or_else(|| bad("home.manageRules", format!("no conditional format at index {i}")))?;
            cf.rule = rule;
        }
        if let Some(i) = u32_param(p, "moveUp").map(|v| v as usize)
            && i > 0
            && i < sh.cond_formats.len()
        {
            sh.cond_formats.swap(i, i - 1);
        }
        if let Some(i) = u32_param(p, "moveDown").map(|v| v as usize)
            && i + 1 < sh.cond_formats.len()
        {
            sh.cond_formats.swap(i, i + 1);
        }
        for (k, cf) in sh.cond_formats.iter_mut().enumerate() {
            cf.priority = k as u32 + 1;
        }
        Ok(Json::Null)
    })
}

pub(super) fn insert_icon(s: &mut Session, p: &Json) -> Result<Json> {
    let name = str_param(p, "name").unwrap_or("check").to_string();
    let size = f64_param(p, "size").unwrap_or(48.0).clamp(8.0, 1000.0) as f32;
    let d = s.doc()?;
    let id = d.wb.next_object_id();
    let at = cell_param(s, p, "at")?.unwrap_or(d.selection.active);
    let color = crate::cmd::format::color_param(p.get("color")).unwrap_or(Color::Theme(1, 0));
    let shape = Shape {
        id,
        kind: ShapeKind::Icon,
        anchor: Anchor { cell: at, dx: 4.0, dy: 4.0, width: size, height: size, mode: anchor_mode_param(p).unwrap_or_default() },
        fill: color,
        line: Color::Auto,
        text: name,
        format: Default::default(),
        rotation: 0.0,
        math: Default::default(),
    };
    let sheet = d.wb.active_sheet();
    edit(s, |cx| {
        cx.sheet_mut(sheet)?.shapes.push(shape);
        Ok(json!({"shape": id}))
    })
}
