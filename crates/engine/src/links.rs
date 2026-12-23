//! Which hyperlink targets may be opened. A cell's link comes from the document (often a file
//! somebody sent), so it is hostile input: only `http`, `https` and `mailto` ever leave the
//! workbook for the system; `file:`, `smb:`, UNC paths, custom URL handlers, `javascript:` and
//! the like are refused. Everything without a scheme stays an in-workbook reference.
//!
//! Opening an allowed address also needs the user's say-so (#2181): `link.open` is reachable by
//! the control channel, the CLI, MCP and workbook scripts, so a prompt-injected agent could open
//! `https://attacker/?d=<cell data>`. Under the default [`LinkPolicy::Confirm`] the command refuses
//! external addresses; only the host, after showing the address and getting OK from the user,
//! opens one through [`crate::Session::open_confirmed_link`], which no command reaches.

use gridcraft_core::{CellRef, RangeRef};
use gridcraft_formula::Expr;
use gridcraft_model::{Color, Hyperlink, Sheet, StyleId, Underline, Workbook};
use serde_json::{Value as Json, json};

use crate::{EngineError, Result, Session, UiRequest};

/// Whether `link.open` may hand an external (`http`/`https`/`mailto`) address to the host without
/// asking. Set by the host in code, never by a command, so a programmatic caller can't widen it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LinkPolicy {
    /// `link.open` refuses external addresses; the user opens them by clicking the link, which
    /// asks first ([`Session::open_confirmed_link`]). References still navigate.
    #[default]
    Confirm,
    /// The host trusts every caller of this session (an embedding that vets requests itself):
    /// `link.open` opens allowed addresses directly. Disallowed schemes stay refused.
    Allow,
}

/// The error a programmatic `link.open` of a web or e-mail address returns.
pub const NEEDS_CONFIRMATION: &str = "Web and e-mail links open only when the user clicks them and confirms; a command can't open them.";

impl Session {
    /// Opens a link the user has just confirmed in the host's "Open Hyperlink" prompt: an allowed
    /// address goes to the host (`UiRequest::OpenUrl`), a reference selects, anything else is
    /// refused ([`classify`]). Not a command: only host code that showed the user this exact
    /// address may call it.
    pub fn open_confirmed_link(&mut self, target: &str) -> Result<Json> {
        match classify(target) {
            LinkKind::Internal(r) => self.execute("edit.goTo", json!({"reference": r.trim_start_matches('#')})),
            LinkKind::External(u) => {
                self.ui_requests.push(UiRequest::OpenUrl(u.clone()));
                Ok(json!({"opened": u}))
            }
            LinkKind::Refused(why) => Err(EngineError::Other(why)),
        }
    }
}

/// What a link target is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkKind {
    /// A cell, range, name or table of the workbook (`Sheet2!A1`, `Total`).
    Internal(String),
    /// An address to hand to the system, trimmed: `http`, `https` or `mailto` only.
    External(String),
    /// Refused, with the reason to show.
    Refused(String),
}

const ALLOWED: [&str; 3] = ["http", "https", "mailto"];

/// Classifies a link target. Never panics; the single place that decides what may be opened.
pub fn classify(target: &str) -> LinkKind {
    let t = target.trim();
    if t.chars().any(char::is_control) {
        return LinkKind::Refused("The link contains control characters.".into());
    }
    if t.starts_with("\\\\") || t.starts_with("//") {
        return LinkKind::Refused("Links to network locations aren't opened.".into());
    }
    if RangeRef::parse(t).is_some() {
        return LinkKind::Internal(t.to_string());
    }
    let Some((scheme, rest)) = t.split_once(':') else { return LinkKind::Internal(t.to_string()) };
    let scheme_like = scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    if !scheme_like {
        return LinkKind::Internal(t.to_string());
    }
    let lower = scheme.to_ascii_lowercase();
    if ALLOWED.contains(&lower.as_str()) && !rest.trim().is_empty() {
        LinkKind::External(t.to_string())
    } else {
        LinkKind::Refused(format!("Links of type \"{lower}:\" aren't opened. Only http, https and mailto links are allowed."))
    }
}

/// The longest link target the XLSX reader keeps; a longer pasted address would lose its link on reopening.
const MAX_PASTED_LINK_TARGET: usize = 8_192;

/// Detect a whole, explicitly qualified web address in pasted text.
pub(crate) fn is_pasted_web_address(text: &str) -> bool {
    let Some((scheme, address)) = text.split_once("://") else { return false };
    text.len() <= MAX_PASTED_LINK_TARGET
        && (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        && !address.starts_with('/')
        && !text.contains('\\')
        && !text.chars().any(|c| c.is_whitespace() || c.is_control())
        && url::Url::parse(text).is_ok_and(|address| address.has_host())
}

const HYPERLINK_COLOR: Color = Color::Theme(10, 0);
const HYPERLINK_UNDERLINE: Underline = Underline::Single;

pub(crate) fn hyperlink_style(wb: &mut Workbook, base: StyleId) -> StyleId {
    wb.styles.derive(base, |style| {
        style.font.color = HYPERLINK_COLOR;
        style.font.underline = HYPERLINK_UNDERLINE;
    })
}

pub(crate) fn remove_hyperlink_style(wb: &mut Workbook, base: StyleId, inherited: StyleId) -> StyleId {
    let (color, underline) = {
        let font = &wb.styles.get(inherited).font;
        (font.color, font.underline)
    };
    wb.styles.derive(base, |style| {
        if style.font.color == HYPERLINK_COLOR {
            style.font.color = color;
        }
        if style.font.underline == HYPERLINK_UNDERLINE {
            style.font.underline = underline;
        }
    })
}

/// The style of a cell whose contents are replaced by the formula `typed`, or by anything else
/// (`None`): a formula that makes the cell a link ([`cell_link`]) gives it a link's look, and the look
/// goes with the formula, unless the cell has a link of its own. A colour or an underline that the cell
/// has already stays (#4484).
pub(crate) fn typed_style(wb: &mut Workbook, sheet: usize, at: CellRef, typed: Option<&Expr>) -> StyleId {
    let Some((style, inherited, was_link, own_link)) = wb.sheet(sheet).map(|sh| typed_over(sh, at)) else { return StyleId::DEFAULT };
    let is_link = typed.is_some_and(|e| link_target(e).is_some());
    let look = |id| (wb.styles.get(id).font.color, wb.styles.get(id).font.underline);
    match (was_link, is_link) {
        (false, true) if look(style) == look(StyleId::DEFAULT) => hyperlink_style(wb, style),
        (true, false) if !own_link && look(style) == (HYPERLINK_COLOR, HYPERLINK_UNDERLINE) => remove_hyperlink_style(wb, style, inherited),
        _ => style,
    }
}

/// What the format of a cell's next contents depends on besides them (see [`typed_style`]): its
/// style, that of its line, whether its formula makes it a link, and whether it has one of its own.
pub(crate) fn typed_over(sh: &Sheet, at: CellRef) -> (StyleId, StyleId, bool, bool) {
    let was_link = sh.cell(at).and_then(|c| c.formula.as_ref()?.with_expr(|e| link_target(e).is_some())).unwrap_or(false);
    (sh.style_id(at), sh.inherited_style_id(at), was_link, sh.hyperlinks.contains_key(&at))
}

/// The target of a formula that makes its cell a link: `HYPERLINK(target, …)` and nothing around it.
fn link_target(formula: &Expr) -> Option<&Expr> {
    match formula {
        Expr::Call(name, args) if name == "HYPERLINK" => args.first(),
        _ => None,
    }
}

/// The link of a cell: the one stored with it, or, for a cell whose formula is `HYPERLINK(target, …)`,
/// the target that formula currently evaluates to. A scheme-less web address (`google.com`) is
/// opened over `https`, as Excel does.
pub fn cell_link(wb: &Workbook, sheet: usize, at: CellRef) -> Option<Hyperlink> {
    let sh = wb.sheet(sheet)?;
    if let Some(h) = sh.hyperlinks.get(&at) {
        return Some(h.clone());
    }
    let expr = sh.cell(at)?.formula.as_ref()?.expr()?;
    let value = gridcraft_calc::evaluate_expr(wb, sheet, at, link_target(&expr)?);
    let target = value.display().trim().to_string();
    if target.is_empty() || matches!(value, gridcraft_core::Value::Error(_)) {
        return None;
    }
    // a defined name or a table of that spelling (`sales.data`) stays an internal target
    let internal_name = wb.name(&target, sheet).is_some() || wb.table(&target).is_some();
    let target = if looks_like_web_address(&target) && !internal_name { format!("https://{target}") } else { target };
    let external = !matches!(classify(&target), LinkKind::Internal(_));
    Some(Hyperlink { target, tooltip: None, external, auto_pasted: false })
}

fn looks_like_web_address(t: &str) -> bool {
    if t.contains(|c: char| c.is_whitespace() || matches!(c, '\\' | '!')) {
        return false;
    }
    // the host ends at the path, query or fragment (`google.com/x`, `google.com?q=1`, `google.com#top`)
    let host = t.split(['/', '?', '#']).next().unwrap_or(t);
    // with an optional port (`example.com:8443`); any other colon is a scheme or a sheet reference
    let host = match host.split_once(':') {
        Some((h, port)) if !port.is_empty() && port.len() <= 5 && port.bytes().all(|b| b.is_ascii_digit()) => h,
        Some(_) => return false,
        None => host,
    };
    let Some((_, tld)) = host.rsplit_once('.') else { return false };
    tld.len() >= 2
        && tld.chars().all(|c| c.is_ascii_alphabetic())
        && !["xlsx", "xlsm", "xlsb", "xls", "csv", "txt", "pdf", "doc", "docx"].contains(&tld.to_ascii_lowercase().as_str())
        && RangeRef::parse(t).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_http_https_and_mailto_leave_the_workbook() {
        for ok in ["http://a.example/x", "HTTPS://A.example", "  https://a.example  ", "MailTo:a@b.example"] {
            assert!(matches!(classify(ok), LinkKind::External(_)), "{ok}");
        }
        assert_eq!(classify(" https://a.example "), LinkKind::External("https://a.example".into()));
        for bad in [
            "javascript:alert(1)",
            "JaVaScRiPt:alert(1)",
            "file:///etc/passwd",
            "smb://host/share",
            "ms-excel:ofe|u|http://x",
            "\\\\host\\share\\x.exe",
            "//host/share",
            "C:\\Windows\\calc.exe",
            "\tjavascript:1",
            "java\nscript:1",
            "\u{1}http://a.example",
            "http:",
            "mailto:",
            "x-custom://a",
        ] {
            assert!(matches!(classify(bad), LinkKind::Refused(_)), "{bad:?} -> {:?}", classify(bad));
        }
    }

    #[test]
    fn references_stay_internal() {
        for r in ["Sheet2!A1", "'My Sheet'!B2:C3", "A1:B2", "#Sheet1!A1", "Total", "", "   "] {
            assert!(matches!(classify(r), LinkKind::Internal(_)), "{r:?} -> {:?}", classify(r));
        }
    }
}
