//! Pure host-mode rules, shared by the bridge ([`crate::host`]) and testable without a browser
//! (like [`crate::prefs`]): the name the bridge fills in when a host's open request has none, and
//! how a host's URL flags read.
//! Which pages host the app is `craft-web-host`'s.

/// The file name used when an open request carries no usable one.
pub const DEFAULT_OPEN_NAME: &str = "Book.xlsx";

/// The name `craft-web-host` gives an open request that carries no usable one (it cleans a host's
/// name and falls back to this).
const NAMELESS: &str = "document";

/// A usable file name for an open request: the cleaned name the crate hands over, or
/// [`DEFAULT_OPEN_NAME`] when the host sent none.
pub fn open_name(name: &str) -> String {
    if name == NAMELESS { DEFAULT_OPEN_NAME.to_string() } else { name.to_string() }
}

/// Whether a URL flag such as `?embedded` is on, given its first value (`None` when the key is
/// absent). As in PdfCraft and DeckCraft, any present value turns it on except exactly `0` or
/// `false`, so a host can pass the same flag to each editor.
pub fn flag_on(first_value: Option<&str>) -> bool {
    first_value.is_some_and(|value| value != "0" && value != "false")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_present_flag_is_on_unless_it_reads_0_or_false() {
        for (value, on) in [(None, false), (Some(""), true), (Some("1"), true), (Some("0"), false), (Some("false"), false), (Some("FALSE"), true)] {
            assert_eq!(flag_on(value), on, "{value:?}");
        }
    }

    #[test]
    fn open_names_fall_back_to_the_default_when_the_host_sent_none() {
        assert_eq!(open_name("Budget.xlsx"), "Budget.xlsx");
        assert_eq!(open_name("Sheet2!Book.xlsx"), "Sheet2!Book.xlsx");
        assert_eq!(open_name("document"), DEFAULT_OPEN_NAME, "what the crate says for a missing or blank name");
    }
}
