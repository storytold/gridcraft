//! Number-format spelling at the UI boundary. Stored styles and API/XLSX codes stay canonical.

use std::collections::HashMap;

/// Locale data for date/time tokens and bracketed colours in the format editor.
pub(crate) struct FormatLocale {
    pub tokens: &'static [(char, char)],
    pub colors: &'static [(&'static str, &'static str)],
    pub general: &'static str,
}

pub(crate) const EN: FormatLocale = FormatLocale { tokens: &[], colors: &[], general: "General" };

impl FormatLocale {
    /// Spells a stored format for the editor without changing literals, currency tags or conditions.
    pub fn display(&self, code: &str) -> String {
        self.translate(code, true, &mut Vec::new())
    }

    /// Converts user-facing tokens back to the engine spelling; English tokens remain accepted.
    #[cfg(test)]
    pub fn canonical(&self, code: &str) -> String {
        self.translate(code, false, &mut Vec::new())
    }

    /// Canonicalizes an edited code while retaining unrecognized bracket text already stored in it.
    #[cfg(test)]
    pub fn canonical_edit(&self, edited: &str, original: &str, cursor: Option<usize>) -> String {
        let original_display = self.display(original);
        let original_brackets = bracket_spans(original);
        let original_display_brackets = bracket_spans(&original_display);
        let edited_brackets = bracket_spans(edited);
        let mut positions = HashMap::<&str, Vec<usize>>::new();
        for (index, bracket) in edited_brackets.iter().enumerate() {
            positions.entry(bracket.content).or_default().push(index);
        }
        let mut preserve = vec![None; edited_brackets.len()];
        let mut edited_start = 0;
        for (source_index, (original, displayed)) in original_brackets.iter().zip(&original_display_brackets).enumerate() {
            if self.bracket(original.content, true) != original.content || self.bracket(original.content, false) == original.content {
                continue;
            }
            if let Some(indices) = positions.get(displayed.content) {
                let original_count = original_display_brackets.iter().filter(|bracket| bracket.content == displayed.content).count();
                let start = indices.partition_point(|index| *index < edited_start);
                let mut selected = None;
                let mut best = (0, f64::INFINITY);
                for &index in &indices[start..] {
                    let candidate = &edited_brackets[index];
                    if cursor == Some(candidate.end_char)
                        && (indices.len() > original_count || (indices.len() < original_count && index < source_index))
                    {
                        continue;
                    }
                    let score = context_score(displayed, candidate);
                    let distance =
                        ((source_index as f64 / original_brackets.len().max(1) as f64) - (index as f64 / edited_brackets.len().max(1) as f64)).abs();
                    if selected.is_none() || score > best.0 || (score == best.0 && distance < best.1) {
                        selected = Some(index);
                        best = (score, distance);
                    }
                }
                if let Some(index) = selected {
                    preserve[index] = Some(original.content.to_owned());
                    edited_start = index + 1;
                }
            }
        }
        self.translate(edited, false, &mut preserve)
    }

    /// Keeps opaque brackets only when their displayed character spans survived the last edit.
    pub fn canonical_edit_from(&self, edited: &str, original: &str, previous_display: &str, previous_cursor: Option<(usize, usize)>) -> String {
        let original_display = self.display(original);
        let original_brackets = bracket_spans(original);
        let original_display_brackets = bracket_spans(&original_display);
        let previous_brackets = bracket_spans(previous_display);
        let edited_brackets = bracket_spans(edited);
        let mut preserve = vec![None; edited_brackets.len()];
        let (prefix, suffix) = unchanged_spans(previous_display, edited, previous_cursor);
        let old_len = previous_display.chars().count();
        let new_len = edited.chars().count();
        let alignment = align_brackets(&original_brackets, &original_display_brackets, &previous_brackets, self)
            .unwrap_or_else(|| align_brackets_greedy(&original_brackets, &original_display_brackets, &previous_brackets, self));
        for ((original, displayed), previous_index) in original_brackets.iter().zip(&original_display_brackets).zip(alignment) {
            if self.bracket(original.content, true) != original.content || self.bracket(original.content, false) == original.content {
                continue;
            }
            let previous = previous_index.and_then(|index| previous_brackets.get(index));
            let mapped_start = previous.and_then(|previous| {
                if previous.end_char <= prefix {
                    Some(previous.start_char)
                } else if previous.start_char >= old_len.saturating_sub(suffix) {
                    Some(new_len.saturating_sub(suffix) + previous.start_char - old_len.saturating_sub(suffix))
                } else {
                    None
                }
            });
            if let Some(index) = mapped_start.and_then(|start| {
                edited_brackets.iter().position(|candidate| candidate.start_char == start && candidate.content == displayed.content)
            }) {
                preserve[index] = Some(original.content.to_owned());
            }
        }
        self.translate(edited, false, &mut preserve)
    }

    /// Maps only grammar tokens. Quoted/escaped/padded text and non-time brackets are opaque.
    fn translate(&self, code: &str, to_local: bool, preserve: &mut [Option<String>]) -> String {
        let source = if to_local { "General" } else { self.general };
        let target = if to_local { self.general } else { "General" };
        if code.to_lowercase() == source.to_lowercase() {
            return if to_local { self.general } else { "General" }.to_owned();
        }
        let mut out = String::with_capacity(code.len());
        let mut pos = 0;
        let mut quoted = false;
        let mut bracket_index = 0;
        while let Some(rest) = code.get(pos..).filter(|rest| !rest.is_empty()) {
            let Some(ch) = rest.chars().next() else { break };
            pos += ch.len_utf8();
            if !quoted && matches!(ch, '\\' | '_' | '*') {
                out.push(ch);
                if let Some(next) = code.get(pos..).and_then(|tail| tail.chars().next()) {
                    out.push(next);
                    pos += next.len_utf8();
                }
            } else if ch == '"' {
                quoted = !quoted;
                out.push(ch);
            } else if quoted {
                out.push(ch);
            } else if rest.get(..source.len()).is_some_and(|text| text.to_lowercase() == source.to_lowercase()) {
                out.push_str(target);
                pos += source.len() - ch.len_utf8();
            } else if to_local && rest.get(..self.general.len()).is_some_and(|text| text.to_lowercase() == self.general.to_lowercase()) {
                // A legacy localized literal must stay literal when the user edits its format.
                out.push('\\');
                out.push(ch);
            } else if ch == '[' {
                let Some(end) = code.get(pos..).and_then(|tail| tail.find(']')) else {
                    out.push_str(rest);
                    break;
                };
                let content = &code[pos..pos + end];
                let keep_original = preserve.get(bracket_index).and_then(Option::as_deref);
                if !to_local && keep_original.is_some_and(|original| self.bracket(original, true) == content) {
                    out.push('[');
                    out.push_str(keep_original.unwrap_or(content));
                    out.push(']');
                } else {
                    out.push('[');
                    out.push_str(&self.bracket(content, to_local));
                    out.push(']');
                }
                bracket_index += 1;
                pos += end + 1;
            } else if let Some(marker) =
                ["AM/PM", "A/P"].iter().find(|marker| rest.get(..marker.len()).is_some_and(|s| s.eq_ignore_ascii_case(marker)))
            {
                out.push_str(&rest[..marker.len()]);
                pos += marker.len() - ch.len_utf8();
            } else if to_local
                && self
                    .tokens
                    .iter()
                    .any(|(canonical, local)| ch.to_lowercase().eq(local.to_lowercase()) && !ch.to_lowercase().eq(canonical.to_lowercase()))
            {
                out.push('\\');
                out.push(ch);
            } else {
                out.push(self.token(ch, to_local));
            }
        }
        out
    }

    /// Translates one date/time letter; case is insignificant for format tokens.
    fn token(&self, ch: char, to_local: bool) -> char {
        self.tokens
            .iter()
            .find_map(|(canonical, local)| {
                let (source, target) = if to_local { (*canonical, *local) } else { (*local, *canonical) };
                ch.to_lowercase().eq(source.to_lowercase()).then_some(target)
            })
            .unwrap_or(ch)
    }

    /// Handles elapsed-time tokens and colour names without touching locale tags or comparisons.
    fn bracket(&self, content: &str, to_local: bool) -> String {
        for (canonical, local) in self.colors {
            let (source, target) = if to_local { (*canonical, *local) } else { (*local, *canonical) };
            if content.to_lowercase() == source.to_lowercase() {
                return target.to_owned();
            }
        }
        let trimmed = content.trim();
        let normalized: String = trimmed.chars().map(|ch| if to_local { ch.to_ascii_lowercase() } else { self.token(ch, false) }).collect();
        if let Some(first) = normalized.chars().next()
            && matches!(first, 'h' | 'm' | 's')
            && normalized.chars().all(|ch| ch == first)
        {
            let leading = content.len() - content.trim_start().len();
            let trailing = content.len() - content.trim_end().len();
            return format!(
                "{}{}{}",
                &content[..leading],
                trimmed.chars().map(|ch| self.token(ch, to_local)).collect::<String>(),
                &content[content.len() - trailing..]
            );
        }
        content.to_owned()
    }
}

struct BracketSpan<'a> {
    content: &'a str,
    #[cfg(test)]
    before: &'a str,
    #[cfg(test)]
    after: &'a str,
    #[cfg(test)]
    previous: Option<&'a str>,
    #[cfg(test)]
    next: Option<&'a str>,
    start_char: usize,
    end_char: usize,
    #[cfg(test)]
    at_start: bool,
    #[cfg(test)]
    at_end: bool,
}

fn bracket_spans(code: &str) -> Vec<BracketSpan<'_>> {
    let mut ranges = Vec::new();
    let mut pos = 0;
    let mut quoted = false;
    while let Some(rest) = code.get(pos..).filter(|rest| !rest.is_empty()) {
        let Some(ch) = rest.chars().next() else { break };
        let start = pos;
        pos += ch.len_utf8();
        if !quoted && matches!(ch, '\\' | '_' | '*') {
            if let Some(next) = code.get(pos..).and_then(|tail| tail.chars().next()) {
                pos += next.len_utf8();
            }
        } else if ch == '"' {
            quoted = !quoted;
        } else if !quoted
            && ch == '['
            && let Some(end) = code.get(pos..).and_then(|tail| tail.find(']'))
        {
            let content_start = pos;
            let content_end = pos + end;
            pos += end + 1;
            ranges.push((start, content_start, content_end, pos));
        }
    }
    (0..ranges.len())
        .map(|index| {
            let (start, content_start, content_end, end) = ranges[index];
            #[cfg(test)]
            let before_start = if index == 0 { 0 } else { ranges[index - 1].3 };
            #[cfg(test)]
            let after_end = ranges.get(index + 1).map_or(code.len(), |next| next.0);
            BracketSpan {
                content: &code[content_start..content_end],
                #[cfg(test)]
                before: &code[before_start..start],
                #[cfg(test)]
                after: &code[end..after_end],
                #[cfg(test)]
                previous: index.checked_sub(1).map(|previous| &code[ranges[previous].1..ranges[previous].2]),
                #[cfg(test)]
                next: ranges.get(index + 1).map(|next| &code[next.1..next.2]),
                start_char: code[..start].chars().count(),
                end_char: code[..end].chars().count(),
                #[cfg(test)]
                at_start: start == 0,
                #[cfg(test)]
                at_end: end == code.len(),
            }
        })
        .collect()
}

fn unchanged_spans(before: &str, after: &str, cursor: Option<(usize, usize)>) -> (usize, usize) {
    let before: Vec<_> = before.chars().collect();
    let after: Vec<_> = after.chars().collect();
    let mut prefix = before.iter().zip(&after).take_while(|(a, b)| a == b).count();
    if let Some((anchor, primary)) = cursor {
        prefix = prefix.min(anchor.min(primary));
    }
    let suffix = before[prefix..].iter().rev().zip(after[prefix..].iter().rev()).take_while(|(a, b)| a == b).count();
    let suffix = if let Some((anchor, primary)) = cursor { suffix.min(before.len().saturating_sub(anchor.max(primary))) } else { suffix };
    (prefix, suffix)
}

fn align_brackets(
    original: &[BracketSpan<'_>],
    displayed: &[BracketSpan<'_>],
    previous: &[BracketSpan<'_>],
    locale: &FormatLocale,
) -> Option<Vec<Option<usize>>> {
    let rows = original.len() + 1;
    let columns = previous.len() + 1;
    if rows.saturating_mul(columns) > 1_000_000 {
        return None;
    }
    let mut scores = vec![0usize; rows * columns];
    let at = |row: usize, column: usize| row * columns + column;
    for row in (0..original.len()).rev() {
        for column in (0..previous.len()).rev() {
            let opaque = locale.bracket(original[row].content, true) == original[row].content
                && locale.bracket(original[row].content, false) != original[row].content;
            let match_score = if previous[column].content == original[row].content {
                Some(if opaque { 8 } else { 6 })
            } else if !opaque && previous[column].content == displayed[row].content {
                Some(4)
            } else {
                None
            };
            scores[at(row, column)] = scores[at(row + 1, column)].max(scores[at(row, column + 1)]);
            if let Some(match_score) = match_score {
                scores[at(row, column)] = scores[at(row, column)].max(match_score + scores[at(row + 1, column + 1)]);
            }
        }
    }

    let mut alignment = vec![None; original.len()];
    let mut row = 0;
    let mut column = 0;
    while row < original.len() && column < previous.len() {
        let opaque = locale.bracket(original[row].content, true) == original[row].content
            && locale.bracket(original[row].content, false) != original[row].content;
        let match_score = if previous[column].content == original[row].content {
            Some(if opaque { 8 } else { 6 })
        } else if !opaque && previous[column].content == displayed[row].content {
            Some(4)
        } else {
            None
        };
        if match_score.is_some_and(|score| score + scores[at(row + 1, column + 1)] == scores[at(row, column)]) {
            alignment[row] = Some(column);
            row += 1;
            column += 1;
        } else if scores[at(row + 1, column)] >= scores[at(row, column + 1)] {
            row += 1;
        } else {
            column += 1;
        }
    }
    Some(alignment)
}

fn align_brackets_greedy(
    original: &[BracketSpan<'_>],
    displayed: &[BracketSpan<'_>],
    previous: &[BracketSpan<'_>],
    locale: &FormatLocale,
) -> Vec<Option<usize>> {
    // shortcut: above one million alignment cells, prefer canonical spellings and match in order; increase the DP limit if large edits expose ambiguity.
    let mut positions = HashMap::<&str, Vec<usize>>::new();
    for (index, bracket) in previous.iter().enumerate() {
        positions.entry(bracket.content).or_default().push(index);
    }
    let mut next = 0;
    original
        .iter()
        .zip(displayed)
        .map(|(original, displayed)| {
            let opaque = locale.bracket(original.content, true) == original.content && locale.bracket(original.content, false) != original.content;
            let source = original.content;
            let find =
                |content: &str| positions.get(content).and_then(|indices| indices.get(indices.partition_point(|index| *index < next)).copied());
            let matched = find(source).into_iter().chain((!opaque).then(|| find(displayed.content)).flatten()).min();
            if let Some(index) = matched {
                next = index + 1;
            }
            matched
        })
        .collect()
}

#[cfg(test)]
fn context_score(source: &BracketSpan<'_>, edited: &BracketSpan<'_>) -> usize {
    let previous = usize::from(source.previous == edited.previous && source.previous.is_some()) * 64;
    let next = usize::from(source.next == edited.next && source.next.is_some()) * 64;
    let before = if !source.before.is_empty() && source.before == edited.before {
        32
    } else {
        source.before.chars().rev().zip(edited.before.chars().rev()).take_while(|(a, b)| a == b).count().min(16)
    };
    let after = if !source.after.is_empty() && source.after == edited.after {
        32
    } else {
        source.after.chars().zip(edited.after.chars()).take_while(|(a, b)| a == b).count().min(16)
    };
    previous + next + before + after + usize::from(source.at_start && edited.at_start) * 2 + usize::from(source.at_end && edited.at_end) * 2
}

#[cfg(test)]
mod tests {
    use crate::i18n::Language;

    #[test]
    fn unquoted_local_token_letters_remain_literals_after_editing() {
        let locale = Language::Ru.format_locale();
        let shown = locale.display("0 г");
        assert_eq!(shown, "0 \\г");
        assert_eq!(locale.canonical(&shown), "0 \\г");
    }

    /// Date/time input and display agree, including elapsed hours and uppercase Russian input.
    #[test]
    fn russian_format_tokens_round_trip() {
        let locale = Language::Ru.format_locale();
        assert_eq!(locale.canonical("ОБЩИЙ;[Красный]-Общий"), "General;[Red]-General");
        assert_eq!(locale.display("[ h ]:mm"), "[ ч ]:мм");
        assert_eq!(locale.canonical("[ ч ]:мм"), "[ h ]:mm");
        assert_eq!(locale.display("0 Общий."), "0 \\Общий.");
        for (canonical, local) in [
            ("dd.mm.yyyy", "дд.мм.гггг"),
            ("hh:mm:ss", "чч:мм:сс"),
            ("[h]:mm:ss", "[ч]:мм:сс"),
            ("h:mm AM/PM", "ч:мм AM/PM"),
            ("[Red]dd-mm-yy", "[Красный]дд-мм-гг"),
        ] {
            assert_eq!(locale.display(canonical), local);
            assert_eq!(locale.canonical(local), canonical);
        }
        assert_eq!(locale.canonical("ДД.ММ.ГГГГ ЧЧ:ММ:СС"), "dd.mm.yyyy hh:mm:ss");
        assert_eq!(locale.canonical("dd.mm.yyyy"), "dd.mm.yyyy");
        assert_eq!(locale.display("General"), "Общий");
        assert_eq!(locale.display("General;[Red]-General"), "Общий;[Красный]-Общий");
        assert_eq!(locale.canonical("Общий;[Красный]-Общий"), "General;[Red]-General");
        assert_eq!(locale.display("0 Общий."), r#"0 \Общий."#);
        assert_eq!(locale.canonical_edit_from(r#"0 \Общий."#, "0 Общий", r#"0 \Общий"#, None), r#"0 \Общий."#);
        assert_eq!(locale.display(r#"[Blue]General;"General";\General"#), r#"[Синий]Общий;"General";\General"#);
        for code in ["Общий", "общий", "ОБЩИЙ", "оБщИй"] {
            assert_eq!(locale.canonical(code), "General");
        }
        assert_eq!(locale.display("gEnErAl"), "Общий");
        assert_eq!(locale.canonical(r#""общий""#), r#""общий""#);
    }

    /// Format literals, escaped padding, currency tags and conditions must survive verbatim.
    #[test]
    fn number_format_literals_are_not_translated() {
        let locale = Language::Ru.format_locale();
        for code in [r#"dd "yyyy г. {sheet}" \\m"#, r#"[$USD-409][>=100]0.00;[Red]-0.00;_m*d@"#, "[unknown]dd.mm.yyyy", "[unterminated yyyy"] {
            assert_eq!(locale.canonical(&locale.display(code)), code);
        }
        assert_eq!(locale.canonical(r#"дд "дд yyyy" \м"#), r#"dd "дд yyyy" \м"#);
        assert_eq!(Language::En.format_locale().display("m/d/yyyy h:mm AM/PM"), "m/d/yyyy h:mm AM/PM");
    }

    #[test]
    fn backslashes_inside_quoted_literals_do_not_escape_the_closing_quote() {
        let locale = Language::Ru.format_locale();
        let code = "0 \"path\\\" yyyy";
        assert_eq!(locale.display(code), "0 \"path\\\" гггг");
        assert_eq!(locale.canonical(&locale.display(code)), code);
    }

    #[test]
    fn editing_preserves_stored_unknown_brackets_but_converts_new_elapsed_tokens() {
        let locale = Language::Ru.format_locale();
        assert_eq!(locale.canonical_edit("0[ч].00", "0[ч]", None), "0[ч].00");
        assert_eq!(locale.canonical_edit("[ч]:мм", "0", None), "[h]:mm");
        assert_eq!(locale.canonical_edit("[ч]:мм", r#"0 "[ч]""#, None), "[h]:mm");
    }

    #[test]
    fn opaque_brackets_follow_only_text_that_survived_the_edit() {
        let locale = Language::Ru.format_locale();
        let original = "[ч][h]:mm";
        let displayed = locale.display(original);
        assert_eq!(displayed, "[ч][ч]:мм");
        assert_eq!(locale.canonical_edit_from("[ч]:мм", original, &displayed, Some((0, 0))), "[h]:mm");

        let original = "0[ч]";
        let displayed = locale.display(original);
        assert_eq!(locale.canonical_edit_from("[ч]:мм", original, &displayed, Some((0, 4))), "[h]:mm");
        assert_eq!(locale.canonical_edit_from("0[ч].00", original, &displayed, Some((4, 4))), "0[ч].00");
    }

    #[test]
    fn opaque_bracket_offsets_use_the_actual_editor_draft() {
        let locale = Language::Ru.format_locale();
        let original = "[Red][ч]";
        let previous_display = "[Red][ч]";
        assert_eq!(locale.display(original), "[Красный][ч]");
        assert_eq!(locale.canonical_edit_from("[Red][ч].00", original, previous_display, Some((8, 8))), "[Red][ч].00");

        let original = "[h][ч]";
        let previous_display = "[h][ч]";
        assert_eq!(locale.canonical_edit_from("[h][ч].00", original, previous_display, Some((6, 6))), "[h][ч].00");

        let original = "[h][ч][h]";
        let previous_display = "[h][ч][ч]";
        assert_eq!(locale.canonical_edit_from("[h][ч][ч].00", original, previous_display, Some((9, 9))), "[h][ч][h].00");
    }

    #[test]
    fn editor_path_preserves_opaque_brackets_across_neighbor_edits() {
        let locale = Language::Ru.format_locale();
        let original = "[h]:mm;0[ч]";
        let previous_display = locale.display(original);
        assert_eq!(locale.canonical_edit_from("[>=100][ч]:мм;0[ч]", original, &previous_display, Some((0, 0))), "[>=100][h]:mm;0[ч]");
        assert_eq!(locale.canonical_edit_from("[ч]:мм;0[ч][ч]", original, &previous_display, None), "[h]:mm;0[ч][h]");
        assert_eq!(locale.canonical_edit_from(":мм;0[ч]", original, &previous_display, None), ":mm;0[ч]");
        assert_eq!(locale.canonical_edit_from("[ч][ч]:мм;0[ч]", original, &previous_display, None), "[h][h]:mm;0[ч]");
        assert_eq!(locale.canonical_edit_from("[ч]:мм;1[ч]", original, &previous_display, None), "[h]:mm;1[ч]");

        let duplicate_tokens = "[h][ч]";
        let displayed = locale.display(duplicate_tokens);
        assert_eq!(displayed, "[ч][ч]");
        assert_eq!(locale.canonical_edit_from("[ч]", duplicate_tokens, &displayed, Some((0, 3))), "[ч]");
        assert_eq!(locale.canonical_edit_from("[ч]", duplicate_tokens, &displayed, Some((3, 6))), "[h]");
        assert_eq!(locale.canonical_edit_from("[ч][ч][ч]", duplicate_tokens, &displayed, Some((6, 6))), "[h][ч][h]");
    }

    #[test]
    fn oversized_bracket_alignment_keeps_opaque_text_without_quadratic_allocation() {
        let locale = Language::Ru.format_locale();
        let original = "[ч]".repeat(1_100);
        let edited = format!("{original}.00");
        assert_eq!(locale.canonical_edit_from(&edited, &original, &original, Some((3_300, 3_300))), edited);
        assert_eq!(locale.canonical_edit_from("[ч]:мм", &original, &original, Some((0, 3_300))), "[h]:mm");
    }

    #[test]
    fn oversized_alignment_keeps_opaque_brackets_before_a_canonicalized_suffix() {
        let locale = Language::Ru.format_locale();
        let suffix = "[h]".repeat(1_000);
        let original = format!("[h][ч][h]{suffix}");
        let previous_display = format!("[ч][ч][h]{}", "[ч]".repeat(1_000));
        let edited = format!("{previous_display}.00");
        let caret = previous_display.chars().count();
        let expected = format!("[h][ч][h]{suffix}.00");
        assert_eq!(locale.canonical_edit_from(&edited, &original, &previous_display, Some((caret, caret))), expected);
    }

    #[test]
    fn editing_preserves_unknown_bracket_by_occurrence_when_names_collide() {
        let locale = Language::Ru.format_locale();
        assert_eq!(locale.display("[h]:mm;0[ч]"), "[ч]:мм;0[ч]");
        assert_eq!(locale.canonical_edit("[ч]:мм;0[ч].00", "[h]:mm;0[ч]", None), "[h]:mm;0[ч].00");
    }

    #[test]
    fn editing_preserves_unknown_brackets_when_a_condition_is_inserted_before_them() {
        let locale = Language::Ru.format_locale();
        assert_eq!(locale.canonical_edit("[>=100][ч]:мм;0[ч].00", "[h]:mm;0[ч]", None), "[>=100][h]:mm;0[ч].00");
    }

    #[test]
    fn editing_preserves_unknown_brackets_when_an_elapsed_token_is_appended() {
        let locale = Language::Ru.format_locale();
        assert_eq!(locale.canonical_edit("[ч]:мм;0[ч][ч]", "[h]:mm;0[ч]", None), "[h]:mm;0[ч][h]");
    }

    #[test]
    fn editing_preserves_unknown_brackets_when_the_elapsed_token_is_deleted() {
        let locale = Language::Ru.format_locale();
        assert_eq!(locale.canonical_edit(":мм;0[ч]", "[h]:mm;0[ч]", None), ":mm;0[ч]");
    }

    #[test]
    fn editing_preserves_unknown_brackets_when_a_duplicate_is_inserted_before_it() {
        let locale = Language::Ru.format_locale();
        assert_eq!(locale.canonical_edit("[ч][ч]:мм;0[ч]", "[h]:mm;0[ч]", None), "[h][h]:mm;0[ч]");
    }

    #[test]
    fn editing_preserves_unknown_brackets_when_the_neighboring_literal_changes() {
        let locale = Language::Ru.format_locale();
        assert_eq!(locale.canonical_edit("[ч]:мм;1[ч]", "[h]:mm;0[ч]", None), "[h]:mm;1[ч]");
    }

    #[test]
    fn editing_preserves_unknown_bracket_after_adjacent_elapsed_token_insertion() {
        let locale = Language::Ru.format_locale();
        assert_eq!(locale.canonical_edit("[ч][ч][ч][Красный]", "[h][ч][Red]", Some("[ч][ч]".chars().count())), "[h][h][ч][Red]");
        assert_eq!(locale.canonical_edit("[ч][ч][ч][Красный]", "[h][ч][Red]", Some("[ч][ч][ч]".chars().count())), "[h][ч][h][Red]");
    }

    #[test]
    fn editing_keeps_the_surviving_duplicate_after_either_neighbor_is_deleted() {
        let locale = Language::Ru.format_locale();
        assert_eq!(locale.canonical_edit("[ч][Красный]", "[h][ч][Red]", Some("[ч]".chars().count())), "[h][Red]");
        assert_eq!(locale.canonical_edit("[ч][Красный]", "[ч][h][Red]", Some("[ч]".chars().count())), "[ч][Red]");
    }
}
