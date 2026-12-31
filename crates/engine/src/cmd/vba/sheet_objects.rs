use super::{EngineError, Json, Result, Session, Target, bad, json, target};
use gridcraft_model::Visibility;
pub(super) fn load(s: &Session, si: usize, p: &str) -> Result<Json> {
    let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
    Ok(match p {
        "visible" => json!(match sh.visibility {
            Visibility::Visible => -1,
            Visibility::Hidden => 0,
            Visibility::VeryHidden => 2,
        }),
        "protectcontents" => json!(sh.is_protected()),
        "autofiltermode" => json!(sh.autofilter.is_some()),
        "filtermode" => json!(sh.autofilter.as_ref().is_some_and(|a| !a.criteria.is_empty())),
        _ => return Err(bad("host/sync", "unknown worksheet property")),
    })
}
pub(super) fn visible(s: &mut Session, si: usize, v: &Json) -> Result<Json> {
    s.execute("sheet.visibility", json!({"sheet":si,"state":v}))
}
pub(super) fn call(s: &mut Session, si: usize, method: &str, args: &Json) -> Result<Json> {
    let p = args
        .as_array()
        .and_then(|a| if a.len() == 1 { a.first() } else { None })
        .filter(|p| p.is_object())
        .ok_or_else(|| bad("host/sync", "invalid worksheet arguments"))?;
    if matches!(method, "protect" | "unprotect") {
        let mut p = p.clone();
        p["sheet"] = json!(si);
        return s.execute(if method == "protect" { "review.protectSheet" } else { "review.unprotectSheet" }, p);
    }
    let to = match target(s, p.get("target").unwrap_or(&Json::Null))? {
        Target::Sheet(i) => i,
        _ => return Err(bad("host/sync", "Before/After must be a Worksheet")),
    };
    if to == si && method == "move" {
        return Ok(json!({}));
    }
    let mut to = to + usize::from(p.get("after") == Some(&json!(true)));
    if method == "move" && si < to {
        to -= 1;
    }
    s.execute("sheet.move", json!({"sheet":si,"to":to,"copy":method=="copy"}))
}
