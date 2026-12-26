//! Text that typing would turn into something else (`00123`, `TRUE`, `=A1`) is text because of the
//! apostrophe typed before it. A file keeps that in the cell's format (`quotePrefix`); without it,
//! Excel reads the text again as soon as the cell is edited, and `00123` becomes 123.

use std::collections::HashMap;

use gridcraft_core::Value;
use gridcraft_core::parse::{canonical_typed_input, parse_input, starts_formula};
use gridcraft_model::{StyleId, Workbook};

/// The cell formats written a second time, with the prefix, after the workbook's own.
#[derive(Default)]
pub struct QuotePrefixes {
    /// Whether each shared string needs the prefix, by its index.
    texts: Vec<Option<bool>>,
    formats: HashMap<u32, u32>,
    /// The formats written again, in order.
    pub styles: Vec<u32>,
}

impl QuotePrefixes {
    /// The format id for a cell of format `style` holding shared string `index`.
    pub fn format(&mut self, wb: &Workbook, style: u32, index: u32, text: &str) -> u32 {
        // A cell formatted as Text keeps what is typed as it is.
        if wb.styles.get(StyleId(style)).num_fmt.as_str() == "@" {
            return style;
        }
        let i = index as usize;
        if self.texts.len() <= i {
            self.texts.resize(i + 1, None);
        }
        let known = self.texts.get(i).copied().flatten();
        let needed = known.unwrap_or_else(|| typed_as_something_else(wb, text));
        if let Some(slot) = self.texts.get_mut(i) {
            *slot = Some(needed);
        }
        if !needed {
            return style;
        }
        let next = (wb.styles.len() + self.styles.len()) as u32;
        *self.formats.entry(style).or_insert_with(|| {
            self.styles.push(style);
            next
        })
    }
}

fn typed_as_something_else(wb: &Workbook, text: &str) -> bool {
    !text.is_empty()
        && (text.starts_with('\'')
            || starts_formula(text)
            || !matches!(parse_input(text, wb.date_system).value, Value::Text(t) if t.as_ref() == text)
            // `1,5` is a number to the workbook's region. Text the region reads as text comes back quoted.
            || canonical_typed_input(text, wb.date_system, wb.region).is_some_and(|typed| !typed.starts_with('\'')))
}
