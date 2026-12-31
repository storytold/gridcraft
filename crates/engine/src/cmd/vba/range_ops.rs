//! VBA range metadata and mutations, using the existing merge commands.
use super::{EngineError, Json, RangeRef, Result, Session, bad, json, quote_sheet};

pub fn merge(s: &mut Session, si: usize, r: RangeRef, method: &str, args: &Json) -> Result<Json> {
    let args = args.as_array().ok_or_else(|| bad("host/sync", "invalid merge arguments"))?;
    let across = match (method, args.as_slice()) {
        ("merge", []) | ("unmerge", []) => false,
        ("merge", [Json::Bool(across)]) => *across,
        _ => return Err(bad("host/sync", "invalid merge arguments")),
    };
    if r.count() > 1_000_000 {
        // The underlying merge command skips content clearing beyond this size.
        // Refuse before mutation so a VBA merge cannot leave hidden stale values.
        return Err(bad("host/sync", "merge range exceeds one million cells"));
    }
    let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
    if sh.is_protected() {
        // Empty locked cells do not produce a content diff; the generic edit guard
        // alone would let metadata-only merges through on a protected sheet.
        return Err(bad("host/sync", "cannot merge or unmerge cells on a protected sheet"));
    }
    let command = match (method, across) {
        ("unmerge", _) => "home.unmergeCells",
        (_, true) => "home.mergeAcross",
        _ => "home.mergeCells",
    };
    s.execute(command, json!({"sheet":si,"range":r.a1()}))
}

pub fn load(s: &Session, si: usize, r: RangeRef, prop: &str) -> Result<Json> {
    let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
    if prop == "mergeArea" {
        if !r.is_single() {
            return Err(bad("host/sync", "MergeArea requires a single cell"));
        }
        let area = sh.merges.iter().find(|m| m.contains(r.start)).copied().unwrap_or(r);
        return Ok(json!(format!("{}!{}", quote_sheet(&sh.name), area.a1())));
    }
    let mut intersects = false;
    for m in &sh.merges {
        if m.contains(r.start) && m.contains(r.end) {
            return Ok(json!(true));
        }
        intersects |= m.intersects(&r);
    }
    // A range spanning different merge areas has no single MergeCells state.
    Ok(if intersects { Json::Null } else { json!(false) })
}
