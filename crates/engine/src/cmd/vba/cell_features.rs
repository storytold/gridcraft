//! Cell metadata shared with the workbook, native commands and XLSM writer.
use super::{EngineError, Json, RangeRef, Result, Session, bad, json};
use gridcraft_model::{CfOperator as Op, ErrorStyle, Validation, ValidationKind as K};

fn invalid() -> EngineError {
    bad("host/sync", "invalid cell feature or argument")
}
fn validation(v: &Validation) -> Json {
    let kind = match v.kind {
        K::Any => 0,
        K::Whole => 1,
        K::Decimal => 2,
        K::List => 3,
        K::Date => 4,
        K::Time => 5,
        K::TextLength => 6,
        K::Custom => 7,
    };
    let op = match v.op {
        Op::Between => 1,
        Op::NotBetween => 2,
        Op::Equal => 3,
        Op::NotEqual => 4,
        Op::Greater => 5,
        Op::Less => 6,
        Op::GreaterOrEqual => 7,
        Op::LessOrEqual => 8,
    };
    let alert = match v.error_style {
        ErrorStyle::Stop => 1,
        ErrorStyle::Warning => 2,
        ErrorStyle::Information => 3,
    };
    let f1 = if v.kind == K::List {
        if let Some(literal) = v.f1.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
            literal.replace("\"\"", "\"")
        } else {
            format!("={}", v.f1)
        }
    } else if v.kind == K::Custom {
        format!("={}", v.f1)
    } else {
        v.f1.clone()
    };
    json!({"type":kind,"operator":op,"alertstyle":alert,"formula1":f1,"formula2":v.f2.as_deref().unwrap_or(""),
 "ignoreblank":v.allow_blank,"incelldropdown":v.in_cell_dropdown,"showinput":v.show_input,"showerror":v.show_error,
 "inputtitle":v.input_title,"inputmessage":v.input_message,"errortitle":v.error_title,"errormessage":v.error_message})
}

fn set_rule(s: &mut Session, si: usize, r: RangeRef, v: &Json) -> Result<Json> {
    let code = |key: &str| v.get(key).and_then(Json::as_i64).ok_or_else(invalid);
    let kind = match code("type")? {
        0 => "any",
        1 => "whole",
        2 => "decimal",
        3 => "list",
        4 => "date",
        5 => "time",
        6 => "textLength",
        7 => "custom",
        _ => return Err(invalid()),
    };
    let op = match code("operator")? {
        1 => "between",
        2 => "notBetween",
        3 => "equal",
        4 => "notEqual",
        5 => "greater",
        6 => "less",
        7 => "greaterOrEqual",
        8 => "lessOrEqual",
        _ => return Err(invalid()),
    };
    let style = match code("alertstyle")? {
        1 => "stop",
        2 => "warning",
        3 => "information",
        _ => return Err(invalid()),
    };
    let mut cmd = json!({"sheet":si,"range":r.a1(),"type":kind,"operator":op,"errorStyle":style});
    for (src, dest) in [("ignoreblank", "ignoreBlank"), ("incelldropdown", "dropdown"), ("showinput", "showInput"), ("showerror", "showError")] {
        if let Some(val) = v.get(src) {
            cmd[dest] = json!(val.as_bool().ok_or_else(invalid)?);
        }
    }
    for key in ["inputTitle", "inputMessage", "errorTitle", "errorMessage", "formula1", "formula2"] {
        if let Some(val) = v.get(key.to_ascii_lowercase()) {
            let text = val.as_str().filter(|x| x.chars().count() <= 255).ok_or_else(invalid)?;
            if !text.is_empty() {
                cmd[key] = json!(text);
            }
        }
    }
    if kind != "any" && cmd.get("formula1").is_none() {
        return Err(invalid());
    }
    if !matches!(kind, "any" | "list" | "custom") && matches!(op, "between" | "notBetween") && cmd.get("formula2").is_none() {
        return Err(invalid());
    }
    s.execute("data.validation", cmd)
}

pub(super) fn call(s: &mut Session, si: usize, args: &Json) -> Result<Json> {
    let p = args.as_array().filter(|a| a.len() == 1).and_then(|a| a.first()).ok_or_else(invalid)?;
    let op = p.get("op").and_then(Json::as_str).ok_or_else(invalid)?;
    let r = p.get("range").and_then(Json::as_str).and_then(RangeRef::parse).ok_or_else(invalid)?;
    let at = r.start;
    let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
    let comment = sh.comments.get(&at);
    let note = comment.filter(|c| !c.threaded);
    let rule = sh.validations.iter().find(|v| v.ranges.iter().any(|area| area.contains(at)));
    let link = sh.hyperlinks.get(&at);
    let text = |k: &str| p.get(k).and_then(Json::as_str).filter(|t| t.len() <= 65536 && !t.contains('\0')).ok_or_else(invalid);
    match op{
 "comments"|"hyperlinks"=>{
 let cells:Vec<_>=if op=="comments"{
 sh.comments.iter().filter(|(a,c)|!c.threaded&&r.contains(**a)).map(|(a,_)|a.a1()).take(100001).collect()
 }else{sh.hyperlinks.keys().filter(|a|r.contains(**a)).map(|a|a.a1()).take(100001).collect()};
 if cells.len()>100000{return Err(invalid());}
 return Ok(json!(cells));
 }
 "comment"=>return Ok(note.map_or(Json::Null,|c|json!({"author":c.author,"text":c.text,"visible":c.visible}))),
 "hyperlink"=>return Ok(link.map_or(Json::Null,|h|json!({"address":if h.external{h.target.as_str()}else{""},"subaddress":if h.external{""}else{h.target.as_str()},"screentip":h.tooltip.as_deref().unwrap_or(""),"texttodisplay":sh.value(at).display()}))),
 "validation"=>return Ok(rule.map_or(Json::Null,validation)),
 _=>{}
 }
    if sh.is_protected() {
        return Err(bad("host/sync", "sheet is protected"));
    }
    match op {
        "addNote" | "editNote" => {
            if (op == "addNote" && comment.is_some()) || (op == "editNote" && note.is_none()) {
                return Err(invalid());
            }
            s.execute("review.newNote", json!({"sheet":si,"cell":at.a1(),"text":text("text")?}))
        }
        "visible" => {
            let visible = p.get("visible").and_then(Json::as_bool).ok_or_else(invalid)?;
            if note.ok_or_else(invalid)?.visible == visible {
                return Ok(Json::Null);
            }
            s.execute("review.showNote", json!({"cell":at.a1(),"sheet":si}))
        }
        "clearNotes" | "clearLinks" => super::super::edit(s, |cx| {
            let sheet = cx.sheet_mut(si)?;
            if op == "clearNotes" {
                sheet.comments.retain(|a, c| c.threaded || !r.contains(*a));
            } else {
                sheet.hyperlinks.retain(|a, _| !r.contains(*a));
            }
            Ok(Json::Null)
        }),
        "putLink" => {
            let address = text("address")?;
            let sub = text("subaddress")?;
            if address.is_empty() == sub.is_empty() {
                return Err(invalid());
            }
            let target = if address.is_empty() { sub } else { address };
            let display = p.get("texttodisplay").map(|_| text("texttodisplay")).transpose()?;
            let tooltip = text("screentip")?;
            s.execute(
                "insert.link",
                json!({"sheet":si,"cell":at.a1(),"target":target,"tooltip":if tooltip.is_empty(){None}else{Some(tooltip)},"text":display}),
            )?;
            // Keep explicit SubAddress targets internal, including named ranges.
            if s.doc()?.wb.sheet(si).and_then(|w| w.hyperlinks.get(&at)).is_some_and(|h| h.external == address.is_empty()) {
                super::super::edit(s, |cx| {
                    cx.sheet_mut(si)?.hyperlinks.get_mut(&at).ok_or_else(invalid)?.external = !address.is_empty();
                    Ok(Json::Null)
                })?;
            }
            Ok(Json::Null)
        }
        "deleteRule" => s.execute("data.validation", json!({"sheet":si,"range":r.a1(),"clear":true})),
        "addRule" | "modifyRule" => {
            if op == "addRule" && sh.validations.iter().any(|v| v.ranges.iter().any(|a| a.intersection(&r).is_some())) {
                return Err(invalid());
            }
            if op == "modifyRule" && !rule.is_some_and(|v| v.ranges.iter().any(|a| a.contains_range(&r))) {
                return Err(invalid());
            }
            set_rule(s, si, r, p)
        }
        _ => Err(invalid()),
    }
}
