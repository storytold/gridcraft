//! Resolves representable shape outlines while the workbook's original line styles are available.

use craft_drawingml::color::ColorScheme;
use craft_drawingml::part::NoSource;
use craft_drawingml::read as dml;
use craft_drawingml::style::{Compound, Dash, Fill, Line};
use gridcraft_model::Color;

use super::dml_color;
use crate::chart::to_craft_el;
use crate::xml::El;

pub(crate) struct OutlineTheme {
    pub(crate) colors: ColorScheme,
    pub(crate) lines: Vec<Line>,
}

pub(super) struct Outline {
    pub(super) color: Color,
    pub(super) no_line: bool,
    pub(super) width_pt: Option<f64>,
}

fn valid_width(width: Option<f64>) -> Option<f64> {
    width.filter(|w| (0.0..=1584.0).contains(w))
}

fn stored_width(width: Option<f64>) -> Option<f64> {
    // The authored width is kept, including 0.75 pt, so it paints as authored.
    valid_width(width)
}

pub(super) fn read(line: Option<&El>, reference: Option<&El>, theme: Option<&OutlineTheme>) -> Outline {
    let has_fill = line.is_some_and(|l| l.children.iter().any(|c| matches!(c.name.as_str(), "noFill" | "solidFill" | "gradFill" | "pattFill")));
    // Zero selects no themed outline. A direct line declaration that declares no paint inherits that.
    if !has_fill && reference.is_some_and(|r| r.attr_u32("idx") == Some(0)) {
        return Outline { color: Color::Auto, no_line: true, width_pt: None };
    }
    let color = line.and_then(|l| l.child("solidFill")).and_then(dml_color);
    let no_line = line.is_some_and(|l| l.child("noFill").is_some());
    let width = line.and_then(|l| l.attr_i64("w")).map(craft_drawingml::emu_to_pt);
    let width_pt = if !has_fill {
        // Even the default width declares an outline when its color is implicit.
        valid_width(width)
    } else if color.is_some() || no_line {
        stored_width(width)
    } else {
        // Unsupported explicit paint keeps no width, so the saved file does not get a solid outline.
        None
    };
    let explicit = Outline { color: color.unwrap_or_default(), no_line, width_pt };
    if explicit.no_line {
        return explicit;
    }
    match (reference, theme) {
        (Some(reference), Some(theme)) => theme.resolve(line, reference).unwrap_or(explicit),
        _ => explicit,
    }
}

impl OutlineTheme {
    fn resolve(&self, line: Option<&El>, reference: &El) -> Option<Outline> {
        // The theme style matrix uses one-based line indices.
        let index = reference.attr_u32("idx")?.checked_sub(1)? as usize;
        let inherited = self.lines.get(index)?;
        let mut line = line.map(|line| dml::line(&mut NoSource, &to_craft_el(line))).unwrap_or_default();
        line.inherit(inherited);
        let width_pt = stored_width(line.width);
        match line.fill? {
            Fill::None => Some(Outline { color: Color::Auto, no_line: true, width_pt: None }),
            Fill::Solid { color }
                if line.compound.is_none_or(|compound| compound == Compound::Single)
                    && line.dash.as_ref().is_none_or(|dash| matches!(dash, Dash::Preset { name } if name == "solid")) =>
            {
                let placeholder = dml::color(&to_craft_el(reference)).map(|color| color.resolve(&self.colors, None));
                let rgba = color.resolve(&self.colors, placeholder);
                match rgba.a {
                    0 => Some(Outline { color: Color::Auto, no_line: true, width_pt: None }),
                    255 => {
                        let rgb = u32::from_be_bytes([0, rgba.r, rgba.g, rgba.b]);
                        Some(Outline { color: Color::Rgb(rgb), no_line: false, width_pt })
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }
}
