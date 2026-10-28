//! Counts written as text, by a file's attribute or an environment variable, and the cut a
//! warning shows of a value that is not one: one rule for every reader, so the same text reads
//! the same wherever it comes from.

use std::borrow::Cow;

/// What a written count is (see [`read_count`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WrittenCount<'a> {
    /// A count that fits in a `u64`.
    Within(u64),
    /// Digits too many for a `u64`: a count above any limit, which the caller treats as above
    /// its own. Holds the digits without the sign or leading zeros, for a warning to show.
    Overflowing(&'a str),
    /// Not a count.
    NotACount,
}

/// Reads `text`, spaces around it allowed, as a count: digits after an optional `+`, with any
/// number of leading zeros. The whole text is classified before it is parsed, so junk after a
/// long run of digits is not a count, though a parser would stop at the overflow before it
/// reached the junk.
pub fn read_count(text: &str) -> WrittenCount<'_> {
    let text = text.trim();
    let digits = text.strip_prefix('+').unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return WrittenCount::NotACount;
    }
    match digits.parse::<u64>() {
        Ok(n) => WrittenCount::Within(n),
        // All digits, so too many of them is the only error left.
        Err(_) => WrittenCount::Overflowing(digits.trim_start_matches('0')),
    }
}

/// Characters of a value a warning shows before it cuts the rest (see [`cut_for_warning`]).
pub const WARNING_VALUE_CHARS: usize = 40;

/// `v` as a warning shows it: whole when short, otherwise its first [`WARNING_VALUE_CHARS`]
/// characters and an ellipsis, so a value of any length gives a short warning. A cut never
/// splits a character.
pub fn cut_for_warning(v: &str) -> Cow<'_, str> {
    match v.char_indices().nth(WARNING_VALUE_CHARS) {
        Some((end, _)) => format!("{}…", &v[..end]).into(),
        None => v.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_count_is_digits_after_an_optional_plus() {
        let overlong = "98765432109876543210987654321";
        for (text, read) in [
            ("0", WrittenCount::Within(0)),
            ("+5", WrittenCount::Within(5)),
            (" 007 ", WrittenCount::Within(7)),
            ("18446744073709551615", WrittenCount::Within(u64::MAX)),
            ("18446744073709551616", WrittenCount::Overflowing("18446744073709551616")),
            (&format!("+000{overlong}"), WrittenCount::Overflowing(overlong)),
            (&format!("{overlong}x"), WrittenCount::NotACount),
            ("-1", WrittenCount::NotACount),
            ("", WrittenCount::NotACount),
            ("+", WrittenCount::NotACount),
            ("1e3", WrittenCount::NotACount),
            ("٣", WrittenCount::NotACount),
        ] {
            assert_eq!(read_count(text), read, "{text:?}");
        }
    }

    #[test]
    fn a_value_is_cut_after_its_fortieth_character() {
        // Forty characters, one of them two bytes long, are shown whole; one more is cut to forty.
        let forty: String = "abcé7".chars().cycle().take(WARNING_VALUE_CHARS).collect();
        assert_eq!(cut_for_warning(&forty), forty.as_str());
        let forty_one = format!("{forty}z");
        assert_eq!(cut_for_warning(&forty_one), format!("{forty}…"));
    }
}
