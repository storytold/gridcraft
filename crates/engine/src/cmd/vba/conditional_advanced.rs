//! VBA rule parameters. API contracts: learn.microsoft.com/office/vba/api/excel.formatconditions.
use super::{EngineError, Json, Result, Session, bad, json};
use gridcraft_model::{CfRule, CfValueKind as V, Color, Style};
fn fail(s: &str) -> EngineError {
    bad("host/sync", s)
}
fn integer(p: &Json, k: &str) -> Result<i64> {
    p.get(k).and_then(Json::as_i64).ok_or_else(|| fail("expected integer"))
}
fn color(n: i64) -> Result<Color> {
    if !(0..=0xffffff).contains(&n) {
        return Err(fail("invalid RGB color"));
    }
    Ok(Color::rgb(n as u8, (n >> 8) as u8, (n >> 16) as u8))
}
pub(super) fn definition(p: &Json) -> Result<CfRule> {
    let style = Box::<Style>::default();
    Ok(match p.get("advanced").and_then(Json::as_str).unwrap_or("") {
        "addtop10" => CfRule::Top10 { bottom: false, percent: false, rank: 10, style },
        "addaboveaverage" => CfRule::AboveAverage { below: false, equal: false, std_dev: 0, style },
        "adduniquevalues" => CfRule::Duplicate { style },
        "addcolorscale" => {
            let red = Color::rgb(220, 90, 90);
            let green = Color::rgb(70, 170, 110);
            let stops = match integer(p, "colors")? {
                2 => vec![(V::Min, red), (V::Max, green)],
                3 => vec![(V::Min, red), (V::Percentile(50.0), Color::rgb(245, 205, 90)), (V::Max, green)],
                _ => return Err(fail("ColorScaleType must be 2 or 3")),
            };
            CfRule::ColorScale { stops }
        }
        "adddatabar" => CfRule::DataBar { min: V::Min, max: V::Max, color: Color::rgb(65, 135, 200), gradient: true, show_value: true },
        "addiconsetcondition" => CfRule::IconSet {
            set: "3TrafficLights1".into(),
            thresholds: gridcraft_model::default_icon_thresholds("3TrafficLights1"),
            reverse: false,
            show_value: true,
        },
        _ => return Err(fail("unsupported advanced condition")),
    })
}
fn threshold(t: &V) -> Json {
    match t {
        V::Min => json!({"type":1,"value":null}),
        V::Max => json!({"type":2,"value":null}),
        V::Number(v) => json!({"type":0,"value":v}),
        V::Percent(v) => json!({"type":3,"value":v}),
        V::Percentile(v) => json!({"type":5,"value":v}),
        V::Formula(v) => json!({"type":4,"value":format!("={v}")}),
    }
}
fn read_color(s: &Session, c: Color) -> Result<Json> {
    let [r, g, b] = c.resolve(&s.doc()?.wb.theme).unwrap_or([0, 0, 0]);
    Ok(json!({"color":i32::from(r)|(i32::from(g)<<8)|(i32::from(b)<<16),"colorindex":super::conditional_formats::color_index(c,s,false,false)?}))
}
pub(super) fn metadata(s: &Session, rule: &CfRule, out: &mut Json) -> Result<()> {
    match rule {
        CfRule::Top10 { bottom, percent, rank, .. } => {
            out["topbottom"] = json!(i32::from(*bottom));
            out["percent"] = json!(percent);
            out["rank"] = json!(rank);
        }
        CfRule::AboveAverage { below, equal, std_dev, .. } => {
            out["abovebelow"] = json!(if *std_dev > 0 { 4 + i32::from(*below) } else { i32::from(*below) + 2 * i32::from(*equal) });
            out["numstddev"] = json!(std_dev);
        }
        CfRule::Duplicate { .. } | CfRule::Unique { .. } => out["dupeunique"] = json!(i32::from(matches!(rule, CfRule::Duplicate { .. }))),
        CfRule::ColorScale { stops } => {
            out["criteria"] = json!(vec![0; stops.len()]);
            for (i, (t, c)) in stops.iter().enumerate() {
                let n = i + 1;
                out[format!("criterion:{n}")] = threshold(t);
                out[format!("scaleColor:{n}")] = read_color(s, *c)?;
            }
        }
        CfRule::DataBar { min, max, color, gradient, show_value } => {
            out["minPoint"] = threshold(min);
            out["maxPoint"] = threshold(max);
            out["barColor"] = read_color(s, *color)?;
            out["showvalue"] = json!(show_value);
            out["barfilltype"] = json!(i32::from(*gradient));
        }
        CfRule::IconSet { thresholds, reverse, show_value, .. } => {
            out["iconCriteria"] = json!(vec![0; thresholds.len()]);
            out["reverseorder"] = json!(reverse);
            out["showicononly"] = json!(!show_value);
            for (i, t) in thresholds.iter().enumerate() {
                let mut data = threshold(t);
                data["operator"] = json!(7);
                out[format!("icon:{}", i + 1)] = data;
            }
        }
        _ => {}
    }
    if let Some(st) = rule.style() {
        out["borders"] = json!({});
        let mut borders = st.borders;
        for i in 7..=10 {
            let line = *super::borders::line(&mut borders, i);
            let mut v = read_color(s, line.color)?;
            v["linestyle"] = json!(super::borders::kind(line.style));
            v["weight"] = json!(super::borders::weight(line.style));
            out[format!("border:{i}")] = v;
        }
    }
    Ok(())
}
fn make_threshold(kind: i64, value: Option<&Json>) -> Result<V> {
    if matches!(kind, 1 | 2) {
        return Ok(if kind == 1 { V::Min } else { V::Max });
    }
    let v = value.ok_or_else(|| fail("threshold value is required"))?;
    if kind == 4 {
        let text = v.as_str().ok_or_else(|| fail("expected threshold formula"))?;
        if text.len() > 8192 || text.contains('\0') {
            return Err(fail("invalid threshold formula"));
        }
        let text = text.strip_prefix('=').unwrap_or(text);
        if text.trim().is_empty() || gridcraft_formula::parse(text).is_err() {
            return Err(fail("invalid threshold formula"));
        }
        return Ok(V::Formula(text.into()));
    }
    let n = v
        .as_f64()
        .or_else(|| v.as_str().and_then(gridcraft_core::parse::parse_number_text))
        .filter(|n| n.is_finite())
        .ok_or_else(|| fail("expected numeric threshold"))?;
    Ok(match kind {
        0 => V::Number(n),
        3 | 5 if (0.0..=100.0).contains(&n) => {
            if kind == 3 {
                V::Percent(n)
            } else {
                V::Percentile(n)
            }
        }
        _ => return Err(fail("unsupported threshold type or value")),
    })
}
fn slot<'a>(rule: &'a mut CfRule, part: &str) -> Result<&'a mut V> {
    match rule {
        CfRule::ColorScale { stops } => {
            let i = part
                .strip_prefix("criterion:")
                .and_then(|i| i.parse::<usize>().ok())
                .and_then(|i| i.checked_sub(1))
                .ok_or_else(|| fail("invalid criterion"))?;
            stops.get_mut(i).map(|(t, _)| t).ok_or_else(|| fail("invalid criterion"))
        }
        CfRule::DataBar { min, max, .. } => match part {
            "minPoint" => Ok(min),
            "maxPoint" => Ok(max),
            _ => Err(fail("invalid endpoint")),
        },
        CfRule::IconSet { thresholds, .. } => {
            let i = part
                .strip_prefix("icon:")
                .and_then(|i| i.parse::<usize>().ok())
                .and_then(|i| i.checked_sub(1))
                .ok_or_else(|| fail("invalid icon criterion"))?;
            thresholds.get_mut(i).ok_or_else(|| fail("invalid icon criterion"))
        }
        _ => Err(fail("rule has no thresholds")),
    }
}
pub(super) fn set_threshold(rule: &mut CfRule, p: &Json) -> Result<()> {
    let part = p.get("part").and_then(Json::as_str).ok_or_else(|| fail("missing threshold"))?;
    *slot(rule, part)? = make_threshold(integer(p, "type")?, p.get("value"))?;
    Ok(())
}
fn edit_criterion(rule: &mut CfRule, part: &str, prop: &str, v: &Json) -> Result<()> {
    let n = || v.as_i64().ok_or_else(|| fail("expected integer"));

    if part == "icon:1" {
        return Err(fail("the first icon criterion is read-only"));
    }
    if prop == "operator" {
        if !part.starts_with("icon:") || n()? != 7 {
            return Err(fail("only greater-or-equal icon thresholds are supported"));
        }
        slot(rule, part)?;
        return Ok(());
    }
    let old = slot(rule, part)?.clone();
    let old_meta = threshold(&old);
    let new = match prop {
        "type" => {
            let k = n()?;
            let value = if k == 4 { json!("=0") } else { old_meta.get("value").filter(|v| v.is_number()).cloned().unwrap_or(json!(0)) };
            make_threshold(k, Some(&value))?
        }
        "value" => {
            if matches!(old, V::Min | V::Max) {
                return Err(fail("minimum and maximum thresholds have no editable value"));
            }
            make_threshold(old_meta["type"].as_i64().ok_or_else(|| fail("invalid threshold"))?, Some(v))?
        }
        _ => return Err(fail("unsupported threshold property")),
    };
    *slot(rule, part)? = new;
    Ok(())
}
fn edit_color(rule: &mut CfRule, part: &str, prop: &str, v: &Json) -> Result<()> {
    let n = || v.as_i64().ok_or_else(|| fail("expected integer"));

    let c = match prop {
        "color" => color(n()?)?,
        "colorindex" => match n()? {
            1..=56 => Color::Indexed((n()? + 7) as u8),
            -4105 => Color::Auto,
            _ => return Err(fail("invalid palette index")),
        },
        _ => return Err(fail("unsupported format color")),
    };
    match rule {
        CfRule::DataBar { color, .. } if part == "barColor" => *color = c,
        CfRule::ColorScale { stops } => {
            let i = part
                .strip_prefix("scaleColor:")
                .and_then(|i| i.parse::<usize>().ok())
                .and_then(|i| i.checked_sub(1))
                .ok_or_else(|| fail("invalid color index"))?;
            stops.get_mut(i).ok_or_else(|| fail("invalid color index"))?.1 = c;
        }
        _ => return Err(fail("unsupported color object")),
    }
    Ok(())
}
fn edit_borders(rule: &mut CfRule, part: &str, prop: &str, v: &Json) -> Result<()> {
    let n = || v.as_i64().ok_or_else(|| fail("expected integer"));

    let st = super::conditional_formats::style_mut(rule)?;
    let sides: Vec<u8> = if part == "borders" {
        (7..=10).collect()
    } else {
        vec![
            part.strip_prefix("border:")
                .and_then(|i| i.parse().ok())
                .filter(|i| (7..=10).contains(i))
                .ok_or_else(|| fail("unsupported conditional border"))?,
        ]
    };
    let key = match prop {
        "linestyle" => "lineStyle",
        "colorindex" => "colorIndex",
        _ => prop,
    };
    for side in sides {
        super::borders::apply(super::borders::line(&mut st.borders, side), key, n()?)?;
    }
    Ok(())
}
pub(super) fn set(rule: &mut CfRule, p: &Json) -> Result<bool> {
    let part = p.get("part").and_then(Json::as_str).unwrap_or("");
    let prop = p.get("property").and_then(Json::as_str).unwrap_or("");
    let v = p.get("value").ok_or_else(|| fail("missing value"))?;
    if part.starts_with("criterion:") || part.starts_with("icon:") {
        edit_criterion(rule, part, prop, v)?;
        return Ok(true);
    }
    if part == "barColor" || part.starts_with("scaleColor:") {
        edit_color(rule, part, prop, v)?;
        return Ok(true);
    }
    if part == "borders" || part.starts_with("border:") {
        edit_borders(rule, part, prop, v)?;
        return Ok(true);
    }
    let n = || v.as_i64().ok_or_else(|| fail("expected integer"));
    let b = || v.as_bool().ok_or_else(|| fail("expected boolean"));
    match (rule, prop) {
        (CfRule::Top10 { bottom, .. }, "topbottom") => {
            *bottom = match n()? {
                0 => false,
                1 => true,
                _ => return Err(fail("invalid TopBottom")),
            }
        }
        (CfRule::Top10 { percent, rank, .. }, "percent") => {
            let yes = b()?;
            if yes && *rank > 100 {
                return Err(fail("percent rank exceeds 100"));
            }
            *percent = yes;
        }
        (CfRule::Top10 { rank, percent, .. }, "rank") => {
            let k = n()?;
            if !(1..=if *percent { 100 } else { 1000 }).contains(&k) {
                return Err(fail("invalid rank"));
            }
            *rank = k as u32;
        }
        (CfRule::AboveAverage { below, equal, std_dev, .. }, "abovebelow") => match n()? {
            k @ 0..=3 => {
                *below = k % 2 == 1;
                *equal = k >= 2;
                *std_dev = 0;
            }
            k @ 4..=5 => {
                *below = k == 5;
                *equal = false;
                *std_dev = (*std_dev).max(1);
            }
            _ => return Err(fail("invalid AboveBelow")),
        },
        (CfRule::AboveAverage { std_dev, .. }, "numstddev") => {
            let k = n()?;
            if !(1..=3).contains(&k) {
                return Err(fail("invalid standard deviations"));
            }
            *std_dev = k as u8;
        }
        (r @ (CfRule::Duplicate { .. } | CfRule::Unique { .. }), "dupeunique") => {
            let style = Box::new(r.style().ok_or_else(|| fail("missing style"))?.clone());
            *r = match n()? {
                0 => CfRule::Unique { style },
                1 => CfRule::Duplicate { style },
                _ => return Err(fail("invalid DupeUnique")),
            };
        }
        (CfRule::DataBar { show_value, .. }, "showvalue") => *show_value = b()?,
        (CfRule::DataBar { gradient, .. }, "barfilltype") => {
            *gradient = match n()? {
                0 => false,
                1 => true,
                _ => return Err(fail("invalid bar fill type")),
            }
        }
        (CfRule::IconSet { reverse, .. }, "reverseorder") => *reverse = b()?,
        (CfRule::IconSet { show_value, .. }, "showicononly") => *show_value = !b()?,
        _ => return Ok(false),
    }
    Ok(true)
}
