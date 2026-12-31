//! VBA conditional formats over native rules, with command transactions and stable references.
use super::{EngineError, Json, RangeRef, Result, Session, bad, json};
use gridcraft_model::{CfOperator as Op, CfRule, Color, CondFormat, Fill, NumFmt, PatternType, Style, Underline};
const MAX_RULES: usize = 4096;
fn fail(message: &str) -> EngineError {
    bad("host/sync", message)
}
fn id(p: &Json) -> Result<u64> {
    p.get("uid").and_then(Json::as_str).and_then(|s| s.parse().ok()).filter(|n| *n > 0).ok_or_else(|| fail("invalid conditional format identity"))
}
fn int(p: &Json, key: &str) -> Result<i64> {
    p.get(key).and_then(Json::as_i64).ok_or_else(|| fail("expected conditional format integer"))
}
fn text(v: &Json) -> Result<String> {
    let s = if let Some(n) = v.as_f64() {
        if !n.is_finite() {
            return Err(fail("non-finite conditional value"));
        }
        n.to_string()
    } else {
        v.as_str().ok_or_else(|| fail("expected conditional formula"))?.to_string()
    };
    if s.len() > 8192 || s.contains('\0') {
        return Err(fail("conditional formula exceeds limits"));
    }
    Ok(s)
}
fn operator(n: i64) -> Result<Op> {
    Ok(match n {
        1 => Op::Between,
        2 => Op::NotBetween,
        3 => Op::Equal,
        4 => Op::NotEqual,
        5 => Op::Greater,
        6 => Op::Less,
        7 => Op::GreaterOrEqual,
        8 => Op::LessOrEqual,
        _ => return Err(fail("invalid conditional operator")),
    })
}
fn operator_number(op: Op) -> i32 {
    match op {
        Op::Between => 1,
        Op::NotBetween => 2,
        Op::Equal => 3,
        Op::NotEqual => 4,
        Op::Greater => 5,
        Op::Less => 6,
        Op::GreaterOrEqual => 7,
        Op::LessOrEqual => 8,
    }
}
fn definition(p: &Json, old: Option<&CfRule>) -> Result<CfRule> {
    let kind = int(p, "type")?;
    let (old_a, old_b, old_op) = match old {
        Some(CfRule::CellIs { a, b, op, .. }) => (Some(a.as_str()), b.as_deref(), *op),
        Some(CfRule::Expression { formula, .. }) => (Some(formula.as_str()), None, Op::Between),
        Some(_) => return Err(fail("Modify supports cell-value and expression conditions only")),
        None => (None, None, Op::Between),
    };
    let a = p.get("formula1").map(text).transpose()?.or_else(|| old_a.map(str::to_string)).ok_or_else(|| fail("Formula1 is required"))?;
    let style = Box::new(old.and_then(CfRule::style).cloned().unwrap_or_default());
    let rule = match kind {
        1 => {
            let op = p.get("operator").map(|_| int(p, "operator").and_then(operator)).transpose()?.unwrap_or(old_op);
            let b = if matches!(op, Op::Between | Op::NotBetween) {
                Some(
                    p.get("formula2")
                        .map(text)
                        .transpose()?
                        .or_else(|| old_b.map(str::to_string))
                        .ok_or_else(|| fail("Formula2 is required for Between/NotBetween"))?,
                )
            } else {
                None
            };
            CfRule::CellIs {
                op,
                a: a.strip_prefix('=').unwrap_or(&a).to_string(),
                b: b.map(|s| s.strip_prefix('=').unwrap_or(&s).to_string()),
                style,
            }
        }
        2 => CfRule::Expression { formula: a.strip_prefix('=').unwrap_or(&a).to_string(), style },
        _ => return Err(fail("Add supports xlCellValue and xlExpression only")),
    };
    super::super::insert::cond_format::check_cf_rule("host/sync", &rule)?;
    Ok(rule)
}
fn kind(rule: &CfRule) -> i32 {
    match rule {
        CfRule::CellIs { .. } => 1,
        CfRule::Expression { .. } => 2,
        CfRule::ColorScale { .. } => 3,
        CfRule::DataBar { .. } => 4,
        CfRule::Top10 { .. } => 5,
        CfRule::IconSet { .. } => 6,
        CfRule::Duplicate { .. } | CfRule::Unique { .. } => 8,
        CfRule::ContainsText { .. } | CfRule::NotContainsText { .. } | CfRule::BeginsWith { .. } | CfRule::EndsWith { .. } => 9,
        CfRule::Blanks { .. } => 10,
        CfRule::TimePeriod { .. } => 11,
        CfRule::AboveAverage { .. } => 12,
        CfRule::NoBlanks { .. } => 13,
        CfRule::Errors { .. } => 16,
        CfRule::NoErrors { .. } => 17,
    }
}
fn rgb(c: Color, s: &Session, fill: bool) -> Result<i32> {
    let [r, g, b] = c.resolve(&s.doc()?.wb.theme).unwrap_or(if fill { [255, 255, 255] } else { [0, 0, 0] });
    Ok(i32::from(r) | (i32::from(g) << 8) | (i32::from(b) << 16))
}
pub(super) fn color_index(c: Color, s: &Session, fill: bool, none: bool) -> Result<Json> {
    if fill && none {
        return Ok(json!(-4142));
    }
    if c == Color::Auto {
        return Ok(json!(-4105));
    }
    if let Color::Indexed(n @ 8..=63) = c {
        return Ok(json!(n - 7));
    }
    let theme = &s.doc()?.wb.theme;
    let rgb = c.resolve(theme);
    Ok((1..=56).find(|n| Color::Indexed(*n + 7).resolve(theme) == rgb).map_or(Json::Null, |n| json!(n)))
}
fn comparison_formula(f: &str) -> String {
    if gridcraft_core::parse::parse_number_text(f).is_some() { f.to_string() } else { format!("={f}") }
}
fn metadata(s: &Session, cf: &CondFormat) -> Result<Json> {
    let (a, b, op) = match &cf.rule {
        CfRule::CellIs { a, b, op, .. } => {
            (Some(comparison_formula(a)), Some(b.as_deref().map(comparison_formula).unwrap_or_default()), Some(operator_number(*op)))
        }
        CfRule::Expression { formula, .. } => (Some(format!("={formula}")), None, None),
        _ => (None, None, None),
    };
    let mut out = json!({"type":kind(&cf.rule),"formula1":a,"formula2":b,"operator":op,"priority":cf.priority,"stopiftrue":cf.stop_if_true,"ranges":cf.ranges.iter().map(RangeRef::a1).collect::<Vec<_>>()});
    if let Some(st) = cf.rule.style() {
        out["font"] = json!({"bold":st.font.bold,"italic":st.font.italic,"strikethrough":st.font.strike,"color":rgb(st.font.color,s,false)?,"colorindex":color_index(st.font.color,s,false,false)?,"underline":match st.font.underline {Underline::None=>-4142,Underline::Double=>-4119,Underline::Single=>2,Underline::SingleAccounting=>4,Underline::DoubleAccounting=>5}});
        out["interior"] = json!({"color":rgb(st.fill.fg,s,true)?,"colorindex":color_index(st.fill.fg,s,true,st.fill.pattern==PatternType::None)?,"pattern":if st.fill.pattern==PatternType::Solid {Some(1)} else if st.fill.pattern==PatternType::None {Some(-4142)} else {None}});
        out["numberformat"] = json!(st.num_fmt.as_str());
    }
    super::conditional_advanced::metadata(s, &cf.rule, &mut out)?;
    Ok(out)
}
pub(super) fn style_mut(rule: &mut CfRule) -> Result<&mut Style> {
    match rule {
        CfRule::CellIs { style, .. }
        | CfRule::Expression { style, .. }
        | CfRule::Top10 { style, .. }
        | CfRule::AboveAverage { style, .. }
        | CfRule::Unique { style }
        | CfRule::Duplicate { style } => Ok(style),
        _ => Err(fail("this conditional rule has no editable differential style")),
    }
}
fn set_style(rule: &mut CfRule, p: &Json) -> Result<()> {
    let part = p.get("part").and_then(Json::as_str).unwrap_or("");
    let prop = p.get("property").and_then(Json::as_str).unwrap_or("");
    let v = p.get("value").ok_or_else(|| fail("missing conditional format value"))?;
    if super::conditional_advanced::set(rule, p)? {
        return Ok(());
    }
    let st = style_mut(rule)?;
    let number = || v.as_i64().ok_or_else(|| fail("expected conditional format integer"));
    let boolean = || v.as_bool().ok_or_else(|| fail("expected conditional format boolean"));
    match (part, prop) {
        ("condition", "numberformat") => {
            st.num_fmt = NumFmt::new(v.as_str().filter(|s| s.len() <= 4096 && !s.contains('\0')).ok_or_else(|| fail("invalid number format"))?);
        }
        ("font", "bold") => {
            st.font.bold = boolean()?;
            st.dxf_stated.bold = !st.font.bold;
        }
        ("font", "italic") => {
            st.font.italic = boolean()?;
            st.dxf_stated.italic = !st.font.italic;
        }
        ("font", "strikethrough") => {
            st.font.strike = boolean()?;
            st.dxf_stated.strike = !st.font.strike;
        }
        ("font", "underline") => {
            st.font.underline = match number()? {
                -4142 => Underline::None,
                2 => Underline::Single,
                -4119 => Underline::Double,
                4 => Underline::SingleAccounting,
                5 => Underline::DoubleAccounting,
                _ => return Err(fail("unsupported conditional underline")),
            };
            st.dxf_stated.underline = st.font.underline == Underline::None;
        }
        ("interior", "pattern") => {
            st.fill.pattern = match number()? {
                -4142 => PatternType::None,
                1 => PatternType::Solid,
                _ => return Err(fail("unsupported conditional fill pattern")),
            }
        }
        ("font" | "interior", "color" | "colorindex") => {
            let n = number()?;
            let c = if prop == "color" {
                if !(0..=0xffffff).contains(&n) {
                    return Err(fail("invalid RGB color"));
                }
                Color::rgb((n & 255) as u8, ((n >> 8) & 255) as u8, ((n >> 16) & 255) as u8)
            } else {
                match n {
                    -4105 => Color::Auto,
                    -4142 if part == "interior" => Color::Auto,
                    1..=56 => Color::Indexed((n + 7) as u8),
                    _ => return Err(fail("invalid conditional palette index")),
                }
            };
            if part == "font" {
                st.font.color = c;
            } else {
                st.fill = if prop == "colorindex" && n == -4142 { Fill::default() } else { Fill::solid(c) };
            }
        }
        _ => return Err(fail("unsupported conditional formatting property")),
    }
    Ok(())
}
fn normalize(rules: &mut [CondFormat]) {
    rules.sort_by_key(|c| c.priority);
    for (i, c) in rules.iter_mut().enumerate() {
        c.priority = i as u32 + 1;
    }
}
pub(super) fn call(s: &mut Session, si: usize, args: &Json) -> Result<Json> {
    let p = args.as_array().filter(|a| a.len() == 1).and_then(|a| a.first()).ok_or_else(|| fail("expected one conditional format packet"))?;
    let op = p.get("op").and_then(Json::as_str).ok_or_else(|| fail("missing conditional format operation"))?;
    let r = p.get("range").and_then(Json::as_str).and_then(RangeRef::parse).ok_or_else(|| fail("invalid conditional format range"))?;
    let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
    if sh.cond_formats.len() > MAX_RULES || sh.cond_formats.iter().any(|c| c.ranges.len() > 1024) {
        return Err(fail("conditional format budget exceeded"));
    }
    if op == "list" {
        let mut list: Vec<_> = sh.cond_formats.iter().filter(|c| c.ranges.iter().any(|a| a.intersects(&r))).collect();
        list.sort_by_key(|c| c.priority);
        return Ok(json!(list.iter().map(|c| json!({"uid":c.uid.get().to_string(),"type":kind(&c.rule)})).collect::<Vec<_>>()));
    }
    let existing = if matches!(op, "add" | "deleteAll") {
        None
    } else {
        let uid = id(p)?;
        let mut found = sh.cond_formats.iter().filter(|c| c.uid.get() == uid);
        let cf = found.next().ok_or_else(|| fail("conditional format reference has expired"))?;
        if found.next().is_some() {
            return Err(fail("conditional format reference is ambiguous after a copy"));
        }
        Some(cf.clone())
    };
    if op == "get" {
        let out = metadata(s, existing.as_ref().ok_or_else(|| fail("missing conditional format"))?)?;
        let part = p.get("part").and_then(Json::as_str).unwrap_or("condition");
        if !matches!(part, "condition" | "top10" | "aboveAverage" | "uniqueValues" | "colorScale" | "dataBar" | "iconSet") && out.get(part).is_none()
        {
            return Err(fail("conditional object unavailable"));
        }
        return Ok(out);
    }
    if sh.is_protected() {
        return Err(fail("sheet is protected"));
    }
    if op == "add" {
        if sh.cond_formats.len() >= MAX_RULES {
            return Err(fail("too many conditional formats"));
        }
        let advanced = p.get("advanced").is_some();
        let rule = if advanced { super::conditional_advanced::definition(p)? } else { definition(p, None)? };
        return super::super::edit(s, |cx| {
            let rules = &mut cx.sheet_mut(si)?.cond_formats;
            normalize(rules);
            for c in rules.iter_mut() {
                c.priority += 1;
            }
            let cf = CondFormat { uid: Default::default(), ranges: vec![r], rule, priority: 1, stop_if_true: !advanced };
            let uid = cf.uid.get();
            rules.insert(0, cf);
            Ok(json!({"uid":uid.to_string(),"type":kind(&rules[0].rule)}))
        });
    }
    if op == "deleteAll" {
        return super::super::edit(s, |cx| {
            let rules = &mut cx.sheet_mut(si)?.cond_formats;
            super::super::data::remove_rule_cells(rules, &[r]);
            if rules.iter().any(|c| c.ranges.len() > 1024) {
                return Err(fail("conditional format area budget exceeded"));
            }
            normalize(rules);
            Ok(Json::Null)
        });
    }
    let mut cf = existing.ok_or_else(|| fail("missing conditional format"))?;
    let uid = cf.uid.get();
    let mut position = None;
    match op {
        "modify" => cf.rule = definition(p, Some(&cf.rule))?,
        "threshold" => super::conditional_advanced::set_threshold(&mut cf.rule, p)?,
        "appliesTo" => {
            let range = p.get("appliesTo").and_then(Json::as_str).and_then(RangeRef::parse).ok_or_else(|| fail("invalid AppliesTo range"))?;
            cf.ranges = vec![range];
        }
        "first" => position = Some(1),
        "last" => position = Some(sh.cond_formats.len()),
        "delete" => {}
        "set" => {
            let prop = p.get("property").and_then(Json::as_str).unwrap_or("");
            if p.get("part").and_then(Json::as_str) == Some("condition") && prop == "priority" {
                let n = int(p, "value")?;
                if n < 1 || n > sh.cond_formats.len() as i64 {
                    return Err(fail("conditional priority is out of range"));
                }
                position = Some(n as usize);
            } else if p.get("part").and_then(Json::as_str) == Some("condition") && prop == "stopiftrue" {
                if matches!(cf.rule, CfRule::ColorScale { .. } | CfRule::DataBar { .. } | CfRule::IconSet { .. }) {
                    return Err(fail("this condition does not support StopIfTrue"));
                }
                cf.stop_if_true = p.get("value").and_then(Json::as_bool).ok_or_else(|| fail("expected boolean"))?;
            } else {
                set_style(&mut cf.rule, p)?;
            }
        }
        _ => return Err(fail("unsupported conditional format operation")),
    }
    super::super::insert::cond_format::check_cf_rule("host/sync", &cf.rule)?;
    super::super::edit(s, |cx| {
        let rules = &mut cx.sheet_mut(si)?.cond_formats;
        normalize(rules);
        let i = rules.iter().position(|c| c.uid.get() == uid).ok_or_else(|| fail("conditional format reference has expired"))?;
        if op == "delete" {
            rules.remove(i);
        } else if let Some(n) = position {
            rules.remove(i);
            rules.insert(n - 1, cf);
        } else {
            cf.priority = rules[i].priority;
            rules[i] = cf;
        }
        for (i, c) in rules.iter_mut().enumerate() {
            c.priority = i as u32 + 1;
        }
        Ok(Json::Null)
    })
}
