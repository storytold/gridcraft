//! VBA borders share the cell styles, edit transaction and protection rules.
use super::{Json, Result, Session, bad};
use gridcraft_core::{CellRef, RangeRef};
use gridcraft_model::{BorderLine, BorderStyle as B, Borders, Color};
use serde_json::json;
pub(super) fn line(b: &mut Borders, side: u8) -> &mut BorderLine {
    match side {
        5 => &mut b.diag_down,
        6 => &mut b.diag_up,
        7 => &mut b.left,
        8 => &mut b.top,
        9 => &mut b.bottom,
        _ => &mut b.right,
    }
}
fn sides(r: RangeRef, c: CellRef, index: Option<u8>) -> Vec<u8> {
    match index {
        Some(5 | 6) => index.into_iter().collect(),
        Some(7) if c.col == r.start.col => vec![7],
        Some(8) if c.row == r.start.row => vec![8],
        Some(9) if c.row == r.end.row => vec![9],
        Some(10) if c.col == r.end.col => vec![10],
        Some(11) => [(c.col > r.start.col, 7), (c.col < r.end.col, 10)].into_iter().filter_map(|(on, s)| on.then_some(s)).collect(),
        Some(12) => [(c.row > r.start.row, 8), (c.row < r.end.row, 9)].into_iter().filter_map(|(on, s)| on.then_some(s)).collect(),
        None => vec![7, 8, 9, 10],
        _ => Vec::new(),
    }
}
pub(super) fn weight(style: B) -> i64 {
    match style {
        B::Hair => 1,
        B::Medium | B::MediumDashed | B::MediumDashDot | B::MediumDashDotDot => -4138,
        B::Thick => 4,
        _ => 2,
    }
}
pub(super) fn kind(style: B) -> i64 {
    match style {
        B::None => -4142,
        B::Dashed | B::MediumDashed => -4115,
        B::Dotted => -4118,
        B::Double => -4119,
        B::DashDot | B::MediumDashDot => 4,
        B::DashDotDot | B::MediumDashDotDot => 5,
        B::SlantDashDot => 13,
        _ => 1,
    }
}
fn style(kind: i64, weight: i64) -> Result<B> {
    Ok(match (kind, weight) {
        (-4142, _) => B::None,
        (-4119, _) => B::Double,
        (13, _) => B::SlantDashDot,
        (1, 1) => B::Hair,
        (1, -4138) => B::Medium,
        (1, 4) => B::Thick,
        (1, _) => B::Thin,
        (-4115, -4138) => B::MediumDashed,
        (-4115, _) => B::Dashed,
        (-4118, _) => B::Dotted,
        (4, -4138) => B::MediumDashDot,
        (4, _) => B::DashDot,
        (5, -4138) => B::MediumDashDotDot,
        (5, _) => B::DashDotDot,
        _ => return Err(bad("host/sync", "invalid border line style")),
    })
}
pub(super) fn apply(line: &mut BorderLine, prop: &str, n: i64) -> Result<()> {
    match prop {
        "lineStyle" => line.style = style(n, weight(line.style))?,
        "weight" => {
            if !matches!(n, 1 | 2 | -4138 | 4) {
                return Err(bad("host/sync", "invalid border weight"));
            }
            line.style = style(if line.style == B::None { 1 } else { kind(line.style) }, n)?;
        }
        "color" => {
            let n = u32::try_from(n).ok().filter(|n| *n <= 0xffffff).ok_or_else(|| bad("host/sync", "invalid border color"))?;
            line.color = Color::rgb(n as u8, (n >> 8) as u8, (n >> 16) as u8);
            if line.style == B::None {
                line.style = B::Thin;
            }
        }
        "colorIndex" => {
            line.color = match n {
                -4105 => Color::Auto,
                -4142 => {
                    line.style = B::None;
                    return Ok(());
                }
                1..=56 => Color::Indexed((n + 7) as u8),
                _ => return Err(bad("host/sync", "invalid palette index")),
            };
            if line.style == B::None {
                line.style = B::Thin;
            }
        }
        _ => return Err(bad("host/sync", "unsupported border property")),
    }
    Ok(())
}
fn limit(r: RangeRef, index: Option<u8>) -> Result<()> {
    if r.count() > 100_000 || index.is_some_and(|n| !(5..=12).contains(&n)) {
        return Err(bad("host/sync", "invalid or excessive border range"));
    }
    Ok(())
}
pub(super) fn set(s: &mut Session, si: usize, r: RangeRef, index: Option<u8>, prop: &str, value: &Json) -> Result<Json> {
    limit(r, index)?;
    let n = value.as_i64().ok_or_else(|| bad("host/sync", "expected numeric border property"))?;
    apply(&mut BorderLine::default(), prop, n)?;
    let sh = s.doc()?.wb.sheet(si).ok_or_else(|| bad("host/sync", "unknown sheet"))?;
    if sh.protection.as_ref().is_some_and(|p| !p.format_cells) {
        return Err(bad("host/sync", "sheet is protected"));
    }
    super::super::edit(s, |cx| {
        for at in r.iter() {
            let sides = sides(r, at, index);
            if sides.is_empty() {
                continue;
            }
            let old = cx.wb.sheet(si).ok_or_else(|| bad("host/sync", "unknown sheet"))?.style_id(at);
            let mut borders = cx.wb.styles.get(old).borders;
            for side in sides {
                apply(line(&mut borders, side), prop, n)?;
            }
            let id = cx.wb.styles.derive(old, |s| s.borders = borders);
            cx.sheet_mut(si)?.set_style(at, id);
        }
        Ok(Json::Null)
    })
}
pub(super) fn load(s: &Session, si: usize, r: RangeRef, index: Option<u8>, prop: &str) -> Result<Json> {
    limit(r, index)?;
    let wb = &s.doc()?.wb;
    let sh = wb.sheet(si).ok_or_else(|| bad("host/sync", "unknown sheet"))?;
    let mut first = None;
    for at in r.iter() {
        let mut borders = wb.styles.get(sh.style_id(at)).borders;
        for side in sides(r, at, index) {
            let l = *line(&mut borders, side);
            let v = match prop {
                "lineStyle" => kind(l.style),
                "weight" => weight(l.style),
                "color" => l.color.resolve(&wb.theme).map(|[r, g, b]| i64::from(r) | (i64::from(g) << 8) | (i64::from(b) << 16)).unwrap_or(0),
                "colorIndex" if l.style == B::None => -4142,
                "colorIndex" if matches!(l.color, Color::Indexed(8..=63)) => {
                    if let Color::Indexed(i) = l.color {
                        i64::from(i) - 7
                    } else {
                        -4105
                    }
                }
                "colorIndex" => match l.color.resolve(&wb.theme) {
                    None => -4105,
                    Some(rgb) => i64::from(
                        (1..=56)
                            .find(|n| Color::Indexed(*n + 7).resolve(&wb.theme) == Some(rgb))
                            .ok_or_else(|| bad("host/sync", "color outside indexed palette"))?,
                    ),
                },
                _ => return Err(bad("host/sync", "unsupported border property")),
            };
            if first.is_some_and(|old| old != v) {
                return Ok(Json::Null);
            }
            first = Some(v);
        }
    }
    Ok(first.map(|v| json!(v)).unwrap_or(Json::Null))
}
