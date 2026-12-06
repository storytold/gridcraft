use super::workbook::MENTIONS;
use crate::SheetApp;
use craft_wingman::Completion;
use gridcraft_engine::model::Visibility;
#[cfg(test)]
use {
    crate::i18n::Language,
    craft_wingman::Composer,
    egui::{
        Key,
        text::{CCursor, CCursorRange},
    },
};

mod references;
pub(super) use references::{mention_spans, mentions, read_target};

const COMMANDS: &[&str] = &["/help", "/new", "/clear", "/compact", "/mode", "/settings"];
const MODE_COMMANDS: &[&str] = &["/mode chat", "/mode read", "/mode write", "/mode mcp"];

pub(super) fn hint(name: &str) -> &'static str {
    match name {
        "@selection" => "Selected cells",
        "@read" => "Read a range: @B2:D8 or @'Q1 Sales'!B2:D8",
        "@cell" => "Active cell",
        "@editor" => "Active worksheet or open native macro draft",
        "@sheet" => "Current sheet",
        "@workbook" => "Workbook overview",
        "@charts" => "Charts on this sheet",
        "@comments" => "Cell comments",
        "@vba" => "VBA project information",
        "@macro" => "Current native macro editor draft",
        "/new" => "Start a new conversation",
        "/clear" => "Clear this conversation",
        "/compact" => "Summarize earlier exchanges without clearing the transcript",
        "/help" => "List commands and references",
        "/mode" => "Choose a permission mode",
        "/mode chat" => "Chat with no tools",
        "/mode read" => "Inspect the workbook",
        "/mode write" => "Propose workbook edits",
        "/mode mcp" => "Propose workbook edits and approved external tool calls",
        "/settings" => "Open the configuration file",
        _ => "",
    }
}

pub(super) fn at(text: &str, pos: usize, app: &SheetApp) -> Option<Completion> {
    let (before, after) = text.split_at(pos);
    let slash = before.trim_start();
    if let Some(mode) = slash.strip_prefix("/mode ")
        && mode.bytes().all(|b| b.is_ascii_alphabetic())
    {
        let end = text.len() - after.trim_start_matches(char::is_alphabetic).len();
        return Some(Completion { span: (pos - slash.len())..end, prefix: slash.to_ascii_lowercase(), context: None });
    }
    if let Some(query) = sheet_at(text, pos, app) {
        return Some(query);
    }
    let word_start = before.trim_end_matches(char::is_alphabetic).len();
    let sigil = before[..word_start].chars().next_back()?;
    if !matches!(sigil, '@' | '/') {
        return None;
    }
    let start = word_start.checked_sub(1)?;
    let heading = &text[..start];
    if (sigil == '/' && !heading.trim().is_empty()) || (sigil == '@' && !references::boundary(heading)) || references::in_code(heading) {
        return None;
    }
    // A caret inside an explicit range must not replace just the '@read' part.
    let suffix_end = after.trim_start_matches(char::is_alphabetic);
    if matches!(suffix_end.as_bytes().first(), Some(b':' | b'0'..=b'9' | b'_')) || (sigil == '@' && references::starts_qualified(&text[start + 1..]))
    {
        return None;
    }
    let end = pos + after.len() - suffix_end.len();
    Some(Completion { span: start..end, prefix: text[start..pos].to_ascii_lowercase(), context: None })
}

fn sheet_at(text: &str, pos: usize, app: &SheetApp) -> Option<Completion> {
    let before = &text[..pos];
    let start = before.rfind('@')?;
    let typed = &before[start + 1..];
    let target = typed.strip_prefix("read ").or_else(|| typed.strip_prefix("read:"))?;
    let quoted = target.starts_with('\'');
    if target.is_empty()
        || target.len() > 260
        || (!quoted && references::looks_like_a1(target))
        || !references::boundary(&text[..start])
        || references::in_code(&text[..start])
    {
        return None;
    }
    let tail = &text[pos..];
    // Only complete an unfinished sheet name, not a name already followed by !address.
    let word = |c: char| c.is_alphanumeric() || matches!(c, '.' | '-' | '_');
    let (prefix, rest) = if quoted {
        let raw = &target[1..];
        if raw.contains(['\r', '\n', '[', ']']) {
            return None;
        }
        // Locate the end of the *whole* quoted name, not the next word boundary
        // after the caret. Two consecutive quotes are a literal apostrophe in A1 syntax.
        let full = &text[pos - raw.len()..];
        let mut chars = full.char_indices().peekable();
        let mut rest = None;
        let mut prefix = raw;
        while let Some((at, ch)) = chars.next() {
            match ch {
                '\'' if chars.next_if(|(_, ch)| *ch == '\'').is_some() => {}
                '\'' => {
                    if at + 1 < raw.len() {
                        return None;
                    }
                    if at + 1 == raw.len() {
                        prefix = &raw[..at];
                    }
                    rest = Some(&full[at + 1..]);
                    break;
                }
                '\r' | '\n' => break,
                _ => {}
            }
        }
        // With no closing quote, text after the caret could be either a name or
        // ordinary prose. Only offer completion at the end of that line.
        (prefix.replace("''", "'"), rest.or_else(|| (tail.is_empty() || tail.starts_with(['\r', '\n'])).then_some(tail))?)
    } else {
        if !target.chars().all(word) {
            return None;
        }
        (target.to_owned(), tail.trim_start_matches(word))
    };
    if rest.starts_with('!') {
        return None;
    }
    let d = app.session.active()?;
    Some(Completion { span: start..text.len() - rest.len(), prefix: prefix.to_lowercase(), context: Some((d.uid, d.revision)) })
}

pub(super) fn options(q: &Completion, app: &SheetApp) -> Vec<String> {
    if q.context.is_some() {
        return app
            .session
            .active()
            .into_iter()
            .flat_map(|d| d.wb.sheets.iter())
            .filter(|s| s.visibility == Visibility::Visible && s.name.to_lowercase().starts_with(&q.prefix))
            .take(8)
            .map(|s| format!("@read {}!", references::quote_sheet(&s.name)))
            .collect();
    }
    let terms = if q.prefix.starts_with("/mode ") {
        MODE_COMMANDS
    } else if q.prefix.starts_with('/') {
        COMMANDS
    } else {
        MENTIONS
    };
    terms.iter().filter(|s| s.starts_with(&q.prefix)).map(|&s| s.to_owned()).collect()
}

#[cfg(test)]
mod reference_tests {
    use super::*;
    #[test]
    fn keyboard_moves_real_focus_to_a_suggestion_and_back_to_editor() {
        use egui_kittest::kittest::Queryable as _;
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let app = SheetApp::new(session, crate::Services::default());
        let mut composer = Composer::default();
        composer.request_focus();
        let mut harness = egui_kittest::Harness::builder().with_context_setup(crate::framework::install_headless).build_ui_state(
            move |ui, c: &mut Composer| {
                c.show(ui, true, Language::En, &app);
            },
            composer,
        );
        harness.event(egui::Event::Text("@".into()));
        harness.run_steps(2);
        harness.key_press(Key::ArrowDown);
        harness.run_steps(2);
        assert!(harness.get_by_label_contains("@read   Read a range").is_focused());
        harness.key_press(Key::Enter);
        harness.run_steps(2);
        assert_eq!(harness.state().text, "@read ");
        assert!(harness.ctx.memory(|m| m.has_focus(Composer::id())));
    }
    #[test]
    fn quoted_sheet_name_is_one_completion_token_even_with_the_caret_inside_it() {
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let app = SheetApp::new(session, crate::Services::default());
        let text = "@read 'Q1 Sales'' East'!B2";
        for direct in ["@cell!B2", "@cell.archive!B2:D9"] {
            let caret = CCursorRange::one(CCursor::new(3));
            assert!(at(direct, caret.primary.index.into(), &app).is_none());
        }
        for position in 7..=23 {
            assert!(sheet_at(text, position, &app).is_none(), "{position}");
        }
        let text = "@read 'Q1 Sales'' East'";
        let q = sheet_at(text, 9, &app).unwrap();
        assert_eq!(q.span, 0..text.len());
        assert_eq!(q.prefix, "q1");
        let unfinished = "@read 'Sales old\nnext line";
        assert!(sheet_at(unfinished, "@read 'Sales".len(), &app).is_none());
        let end = "@read 'Sales old".len();
        assert_eq!(sheet_at(unfinished, end, &app).unwrap().span, 0..end);
    }
    #[test]
    fn quoted_fences_never_attach_pasted_workbook_tokens() {
        assert_eq!(mentions("@A1\n> ~~~\n> @B2\n> ~~~\n@C3").unwrap(), ["@read:A1", "@read:C3"]);
        assert_eq!(mentions("> > ~~~\n> > @B2\n> @C3").unwrap(), ["@read:C3"]);
        assert_eq!(mentions("> > ~~~\r\n>\t> @B2\r\n>\t> ~~~\t\r\n@C3").unwrap(), ["@read:C3"]);
        assert_eq!(mentions("~~~\n~~~\x0c\n@B2\n~~~\n@C3").unwrap(), ["@read:C3"]);
    }
}
