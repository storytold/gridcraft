//! Excel formatting translates into the same commands used by the ribbon.
use super::{Target, bad};
use crate::{Result, Session};
use gridcraft_core::RangeRef;
use gridcraft_model::{HAlign, PatternType, Underline, VAlign};
use serde_json::{Value as Json, json};
#[derive(Clone, Copy)]
pub enum Part {
    Format,
    Font,
    Fill,
    Border(Option<u8>),
}

pub fn set(s: &mut Session, t: Target, prop: &str, value: &Json) -> Result<Json> {
    if let Target::Range(si, r) | Target::Format(si, r, Part::Format) = t
        && matches!(prop, "locked" | "formulaHidden")
    {
        if r.count() > 1_000_000 {
            return Err(bad("host/sync", "formatting range exceeds one million cells"));
        }
        let flag = value.as_bool().ok_or_else(|| bad("host/sync", "expected boolean"))?;
        let key = if prop == "locked" { "locked" } else { "hidden" };
        return s.execute("home.formatCells", json!({"sheet":si,"range":r.a1(),"style":{"protection":{key:flag}}}));
    }
    if let Target::Format(si, r, Part::Border(index)) = t {
        return super::borders::set(s, si, r, index, prop, value);
    }
    if let Target::Range(si, r) | Target::Format(si, r, Part::Format) = t
        && matches!(prop, "wrapText" | "horizontalAlignment" | "verticalAlignment")
    {
        if r.count() > 1_000_000 {
            return Err(bad("host/sync", "formatting range exceeds one million cells"));
        }
        if prop == "wrapText" {
            let on = value.as_bool().ok_or_else(|| bad("host/sync", "expected boolean"))?;
            return s.execute("home.wrapText", json!({"sheet":si,"range":r.a1(),"on":on}));
        }
        let n = value.as_i64().ok_or_else(|| bad("host/sync", "expected alignment constant"))?;
        let (key, alignment) = match (prop, n) {
            ("horizontalAlignment", 1) => ("h", json!(HAlign::General)),
            ("horizontalAlignment", -4131) => ("h", json!(HAlign::Left)),
            ("horizontalAlignment", -4108) => ("h", json!(HAlign::Center)),
            ("horizontalAlignment", -4152) => ("h", json!(HAlign::Right)),
            ("horizontalAlignment", 5) => ("h", json!(HAlign::Fill)),
            ("horizontalAlignment", -4130) => ("h", json!(HAlign::Justify)),
            ("horizontalAlignment", 7) => ("h", json!(HAlign::CenterAcross)),
            ("horizontalAlignment", -4117) => ("h", json!(HAlign::Distributed)),
            ("verticalAlignment", -4160) => ("v", json!(VAlign::Top)),
            ("verticalAlignment", -4108) => ("v", json!(VAlign::Center)),
            ("verticalAlignment", -4107) => ("v", json!(VAlign::Bottom)),
            ("verticalAlignment", -4130) => ("v", json!(VAlign::Justify)),
            ("verticalAlignment", -4117) => ("v", json!(VAlign::Distributed)),
            _ => return Err(bad("host/sync", "invalid alignment constant")),
        };
        // A property assignment is idempotent; ribbon alignment buttons toggle.
        return s.execute("home.formatCells", json!({"sheet":si,"range":r.a1(),"style":{"align":{key:alignment}}}));
    }
    if let Target::Format(si, r, part @ (Part::Font | Part::Fill)) = t
        && prop == "colorIndex"
    {
        let n = value.as_i64().ok_or_else(|| bad("host/sync", "expected palette index"))?;
        let color = match n {
            -4105 => gridcraft_model::Color::Auto,
            -4142 if matches!(part, Part::Fill) => gridcraft_model::Color::Auto,
            1..=56 => gridcraft_model::Color::Indexed((n + 7) as u8),
            _ => return Err(bad("host/sync", "invalid palette index")),
        };
        let style = if matches!(part, Part::Font) {
            json!({"font":{"color":color}})
        } else {
            json!({"fill":{"pattern":if n == -4142 {PatternType::None} else {PatternType::Solid},"fg":color}})
        };
        return s.execute("home.formatCells", json!({"sheet":si,"range":r.a1(),"style":style}));
    }

    let (si, r, command, key, v) = match (t, prop) {
        (Target::Range(si, r), "numberFormat") => (
            si,
            r,
            "home.numberFormat",
            "code",
            json!(value.as_str().filter(|s| s.len() <= 4096).ok_or_else(|| bad("host/sync", "invalid number format"))?),
        ),
        (Target::Format(si, r, Part::Font), "bold" | "italic" | "strikethrough") => {
            let command = match prop {
                "bold" => "home.bold",
                "italic" => "home.italic",
                _ => "home.strikethrough",
            };
            (si, r, command, "on", json!(value.as_bool().ok_or_else(|| bad("host/sync", "expected boolean"))?))
        }
        (Target::Format(si, r, Part::Font), "name") => {
            (si, r, "home.fontName", "name", json!(value.as_str().filter(|s| s.len() <= 1024).ok_or_else(|| bad("host/sync", "invalid font name"))?))
        }
        (Target::Format(si, r, Part::Font), "size") => {
            (si, r, "home.fontSize", "size", json!(value.as_f64().filter(|n| n.is_finite()).ok_or_else(|| bad("host/sync", "invalid font size"))?))
        }
        (Target::Format(si, r, Part::Font), "color") => (si, r, "home.fontColor", "color", value.clone()),
        (Target::Format(si, r, Part::Fill), "color") => (si, r, "home.fillColor", "color", value.clone()),
        (Target::Format(si, r, Part::Font), "underline") => {
            let style =
                value.as_str().filter(|s| matches!(*s, "None" | "Single" | "Double")).ok_or_else(|| bad("host/sync", "invalid underline style"))?;
            return s
                .execute("home.underline", json!({"sheet":si,"range":r.a1(),"on":style!="None","style":if style=="Double"{"double"}else{"single"}}));
        }
        _ => return Err(bad("host/sync", "unsupported formatting property")),
    };
    let mut p = json!({"sheet":si,"range":r.a1()});
    p[key] = v;
    s.execute(command, p)
}

pub fn load(s: &Session, si: usize, r: RangeRef, part: Part, prop: &str) -> Result<Json> {
    if let Part::Border(index) = part {
        return super::borders::load(s, si, r, index, prop);
    }
    if r.count() > 1_000_000 {
        return Err(bad("host/sync", "formatting range exceeds one million cells"));
    }
    let wb = &s.doc()?.wb;
    let sheet = wb.sheet(si).ok_or_else(|| bad("host/sync", "unknown sheet"))?;
    let mut first = None;
    for at in r.iter() {
        let st = wb.styles.get(sheet.style_id(at));
        let v = match (part, prop) {
            (Part::Format, "locked") => json!(st.protection.locked),
            (Part::Format, "formulaHidden") => json!(st.protection.hidden),
            (Part::Format, "wrapText") => json!(st.align.wrap),
            (Part::Format, "horizontalAlignment") => json!(match st.align.h {
                HAlign::General => 1,
                HAlign::Left => -4131,
                HAlign::Center => -4108,
                HAlign::Right => -4152,
                HAlign::Fill => 5,
                HAlign::Justify => -4130,
                HAlign::CenterAcross => 7,
                HAlign::Distributed => -4117,
            }),
            (Part::Format, "verticalAlignment") => json!(match st.align.v {
                VAlign::Top => -4160,
                VAlign::Center => -4108,
                VAlign::Bottom => -4107,
                VAlign::Justify => -4130,
                VAlign::Distributed => -4117,
            }),
            (Part::Font | Part::Fill, "colorIndex") => {
                if matches!(part, Part::Fill) && st.fill.pattern == PatternType::None {
                    json!(-4142)
                } else {
                    let color = if matches!(part, Part::Font) { st.font.color } else { st.fill.fg };
                    match color.resolve(&wb.theme) {
                        None => json!(-4105),
                        Some(rgb) => {
                            let index = if let gridcraft_model::Color::Indexed(i @ 8..=63) = color {
                                Some(i - 7)
                            } else {
                                (1..=56).find(|n| gridcraft_model::Color::Indexed(*n + 7).resolve(&wb.theme) == Some(rgb))
                            };
                            match index {
                                Some(n) => json!(n),
                                None => return Err(bad("host/sync", "color is outside the default indexed palette")),
                            }
                        }
                    }
                }
            }
            (Part::Font, "bold") => json!(st.font.bold),
            (Part::Font, "italic") => json!(st.font.italic),
            (Part::Font, "strikethrough") => json!(st.font.strike),
            (Part::Font, "size") => json!(st.font.size),
            (Part::Font, "name") => json!(st.font.name),
            (Part::Font, "color") => json!(st.font.color.hex(&wb.theme).unwrap_or_else(|| "#000000".into())),
            (Part::Font, "underline") => json!(match st.font.underline {
                Underline::None => "None",
                Underline::Double | Underline::DoubleAccounting => "Double",
                _ => "Single",
            }),
            (Part::Fill, "color") => json!(if st.fill.pattern == PatternType::None {
                "#FFFFFF".into()
            } else {
                st.fill.fg.hex(&wb.theme).unwrap_or_else(|| "#FFFFFF".into())
            }),
            _ => return Err(bad("host/sync", "unsupported formatting property")),
        };
        if serde_json::to_vec(&v).map_err(|e| bad("host/sync", e.to_string()))?.len() > 65536 {
            return Err(bad("host/sync", "formatting text exceeds 64 KiB"));
        }
        match &first {
            Some(old) if old != &v => return Ok(Json::Null),
            None => first = Some(v),
            _ => {}
        }
    }
    Ok(first.unwrap_or(Json::Null))
}
