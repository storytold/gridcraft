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
    use craft_theme::{Rgba, contrast_ratio};
    use egui_kittest::kittest::Queryable as _;

    fn collect_painted(shape: &egui::Shape, btn_rect: egui::Rect, fills: &mut Vec<egui::Color32>, text_colors: &mut Vec<egui::Color32>) {
        match shape {
            egui::Shape::Rect(rect) => {
                if rect.fill != egui::Color32::TRANSPARENT
                    && rect.rect.contains(btn_rect.center())
                    && rect.rect.width() >= btn_rect.width() - 4.0
                    && rect.rect.height() >= btn_rect.height() - 4.0
                {
                    fills.push(rect.fill);
                }
            }
            egui::Shape::Text(text) => {
                if btn_rect.contains(text.galley.rect.translate(text.pos.to_vec2()).center()) {
                    let color = text
                        .override_text_color
                        .or_else(|| text.galley.job.sections.first().map(|s| s.format.color))
                        .map(|c| if c == egui::Color32::PLACEHOLDER { text.fallback_color } else { c });
                    if let Some(c) = color {
                        text_colors.push(c);
                    }
                }
            }
            egui::Shape::Vec(shapes) => {
                for child in shapes {
                    collect_painted(child, btn_rect, fills, text_colors);
                }
            }
            _ => {}
        }
    }

    fn blend_over(fg: egui::Color32, bg: egui::Color32) -> egui::Color32 {
        let a = fg.a() as f32 / 255.0;
        let inv = 1.0 - a;
        egui::Color32::from_rgb(
            (fg.r() as f32 * a + bg.r() as f32 * inv).round() as u8,
            (fg.g() as f32 * a + bg.g() as f32 * inv).round() as u8,
            (fg.b() as f32 * a + bg.b() as f32 * inv).round() as u8,
        )
    }

    fn render_primary_ok(dark: bool, hovered: bool, pressed: bool) -> (egui::Color32, egui::Color32) {
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let mut app = crate::SheetApp::new(session, Default::default());
        app.use_prepared_fonts();
        app.open_dialog("zoom", serde_json::json!({}));
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx);
        craft_ui::fonts::load(&ctx, crate::theme::pinned_font_definitions());
        crate::theme::apply(&ctx, dark);
        craft_ui::runtime::frame::set_input(&ctx, craft_ui::runtime::frame::FrameInput::new(super::environment(dark)));
        let mut h = egui_kittest::Harness::builder()
            .with_context(ctx)
            .with_size(egui::vec2(800.0, 600.0))
            .build_ui_state(|ui, app: &mut crate::SheetApp| crate::dialogs::show(app, ui.ctx()), app);
        h.run_steps(6);
        let button = egui::accesskit::Role::Button;
        let pos = h.get_by_role_and_label(button, "   OK   ").rect().center();
        if hovered || pressed {
            h.input_mut().events.push(egui::Event::PointerMoved(pos));
            h.run_steps(2);
        }
        if pressed {
            h.input_mut().events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            });
            h.run_steps(2);
        }
        let colors = |label: &str| {
            let rect = h.get_by_role_and_label(button, label).rect();
            let mut fills = Vec::new();
            let mut text_colors = Vec::new();
            for clipped in &h.output().shapes {
                collect_painted(&clipped.shape, rect, &mut fills, &mut text_colors);
            }
            let base = if dark { crate::theme::Tokens::dark().window } else { crate::theme::Tokens::light().window };
            let bg = fills.into_iter().fold(base, |acc, layer| blend_over(layer, acc));
            let fg = text_colors.into_iter().last().expect("dialog button text");
            (blend_over(fg, bg), bg)
        };
        let ok = colors("   OK   ");
        if !hovered && !pressed {
            assert_ne!(ok.1, colors(" Cancel ").1, "OK and Cancel must have different fills at rest");
        }
        ok
    }

    #[test]
    fn the_sheet_control_sizes_load() {
        assert!(!super::environment(false).sizes.is_empty());
    }

    #[test]
    fn primary_button_keeps_readable_contrast_in_every_state_and_theme() {
        for dark in [false, true] {
            let (rest_fg, rest_bg) = render_primary_ok(dark, false, false);
            let (hover_fg, hover_bg) = render_primary_ok(dark, true, false);
            let (pressed_fg, pressed_bg) = render_primary_ok(dark, true, true);
            for (state, fg, bg) in [("rest", rest_fg, rest_bg), ("hover", hover_fg, hover_bg), ("pressed", pressed_fg, pressed_bg)] {
                let ratio = contrast_ratio(Rgba(fg.to_srgba_unmultiplied()), Rgba(bg.to_srgba_unmultiplied()));
                assert!(ratio >= 4.5, "dark={dark} {state}: painted OK button contrast {ratio:.2} < 4.5 (fg={fg:?}, bg={bg:?})");
            }
            assert_ne!(hover_bg, rest_bg, "dark={dark}: painted OK hover fill differs from rest ({hover_bg:?} vs {rest_bg:?})");
            assert_ne!(pressed_bg, rest_bg, "dark={dark}: painted OK pressed fill differs from rest ({pressed_bg:?} vs {rest_bg:?})");
        }
    }
}
