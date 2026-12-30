//! Share GridCraft’s active colour tokens with the Craft widgets.
use crate::theme::Tokens;
use craft_theme::{ColorToken as C, Pins, Rgba, ThemeId};
use craft_ui::runtime::env::RootEnv;
use std::sync::{Arc, OnceLock};

fn theme_def(dark: bool) -> Option<craft_theme::ThemeDef> {
    let t = if dark { Tokens::dark() } else { Tokens::light() };
    let mut theme = craft_theme::builtins().iter().find(|theme| theme.id == ThemeId::suite_default()).cloned()?;
    let id = ThemeId::parse("gridcraft.interface").ok()?;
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
    Some(theme)
}

pub(crate) fn environment(dark: bool) -> RootEnv {
    static DARK: OnceLock<RootEnv> = OnceLock::new();
    static LIGHT: OnceLock<RootEnv> = OnceLock::new();
    let (env, mode) = if dark { (&DARK, craft_theme::Mode::Dark) } else { (&LIGHT, craft_theme::Mode::Light) };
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
        if let Some(theme) = theme_def(dark) {
            root = root.library_theme(Arc::new(theme));
        }
        root
    })
    .clone()
}

#[cfg(test)]
mod tests {
    use craft_theme::{
        Appearance, Contrast, Mode, Size, TextSize, contrast_ratio,
        variant::{Emphasis, Tone, VariantLook},
    };

    #[test]
    fn the_sheet_control_sizes_load() {
        assert!(!super::environment(false).sizes.is_empty());
    }

    #[test]
    fn primary_button_keeps_readable_contrast_in_every_state_and_theme() {
        for (dark, mode) in [(false, Mode::Light), (true, Mode::Dark)] {
            let theme = super::theme_def(dark).expect("GridCraft library theme");
            let appearance =
                Appearance { mode, contrast: Contrast::Standard, size: Size::Compact, text_size: TextSize::default(), reduced_motion: false };
            let resolved = craft_theme::resolve(&theme, appearance, None);
            let look = VariantLook::of(Emphasis::Solid, Tone::Accent, &resolved.tokens);
            for (state, fg, bg) in [
                ("rest", look.text.rest, look.fill.rest),
                ("hover", look.text.hover, look.fill.hover),
                ("pressed", look.text.pressed, look.fill.pressed),
                ("disabled", look.text.disabled, look.fill.disabled),
            ] {
                let ratio = contrast_ratio(fg, bg);
                assert!(ratio >= 4.5, "dark={dark} {state}: contrast {ratio:.2} < 4.5 (fg={fg:?}, bg={bg:?})");
            }
            assert_ne!(look.fill.hover, look.fill.rest, "dark={dark}: hover fill differs from rest");
            assert_ne!(look.fill.pressed, look.fill.rest, "dark={dark}: pressed fill differs from rest");
        }
    }
}
