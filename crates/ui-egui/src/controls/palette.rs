//! Share GridCraft’s active colour tokens with the Craft widgets.
use crate::theme::Tokens;
use craft_theme::{ColorToken as C, Pins, Rgba, ThemeId};
use craft_ui::runtime::env::RootEnv;
use std::sync::{Arc, OnceLock};

pub(crate) fn environment(dark: bool) -> RootEnv {
    static DARK: OnceLock<RootEnv> = OnceLock::new();
    static LIGHT: OnceLock<RootEnv> = OnceLock::new();
    let (env, t, mode) = if dark { (&DARK, Tokens::dark(), craft_theme::Mode::Dark) } else { (&LIGHT, Tokens::light(), craft_theme::Mode::Light) };
    env.get_or_init(|| {
        let mut root = RootEnv::new().density(craft_theme::Size::Compact).mode(mode);
        // GridCraft reserves 22 points for both dialog fields and ribbon rows.
        root.sizes = Arc::new(craft_theme::AppSizes::parse_or_default(
            br#"{
                    "compact": {
                        "size.control.md": 22,
                        "size.control.sm": 18,
                        "size.row.menu": 22,
                        "typography.label.size": 13,
                        "typography.body.size": 13,
                        "typography.caption.size": 11
                    }
                }"#,
        ));
        root.values.set(craft_ui::style::DisabledSolidLook::Neutral);
        root.values.set(craft_ui::controls::disclosure::DropdownArrow::Triangle);
        root.values.set(craft_ui::buttons::TextToggleLook::new(craft_ui::buttons::ActiveLook::Pressed).flat());
        root.values.set(craft_ui::choice::ChoiceLook::Well);
        root.values.set(craft_ui::text::NumberLook::Inline);
        root.values.set(craft_ui::text::NumberPrecision::Stepped);
        if let Some(mut theme) = craft_theme::builtins().iter().find(|theme| theme.id == ThemeId::suite_default()).cloned()
            && let Ok(id) = ThemeId::parse("gridcraft.interface")
        {
            let pins: Pins = [
                (C::SurfaceControl, t.input_bg),
                (C::SurfaceSunken, t.input_bg),
                (C::TextNormal, t.text),
                (C::TextMuted, t.text_dim),
                (C::TextFaint, t.text_dim),
                (C::TextOnSelected, t.text),
                (C::LineFocus, t.accent),
                (C::LineControlEdge, t.input_border),
                (C::LineOutline, t.input_border),
                (C::LineDivider, t.separator),
                (C::AccentSolid, t.accent),
                (C::AccentSoft, t.accent_soft),
                (C::AccentBorder, t.accent),
                (C::StateSelected, t.accent_soft),
                (C::StateHover, t.hover),
                (C::StatePressed, t.accent_soft),
            ]
            .into_iter()
            .map(|(key, color)| (key, Rgba(color.to_srgba_unmultiplied())))
            .collect();
            theme
                .shape
                .get_or_insert(craft_theme::ShapeSeed { radius: None, radius_offset: None, button_radius: None, edge: None, knob: None, wells: None })
                .button_radius = Some(2.0);
            theme.id = id;
            theme.name = "GridCraft".into();
            let mode = if !dark { &mut theme.pins.light } else { &mut theme.pins.dark };
            for (key, color) in pins.colors {
                mode.refs.remove(&key);
                mode.colors.insert(key, color);
            }
            root = root.library_theme(Arc::new(theme));
        }
        root
    })
    .clone()
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_sheet_control_sizes_load() {
        assert!(!super::environment(false).sizes.is_empty());
    }
}
