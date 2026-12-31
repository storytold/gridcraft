//! The colour menus' More Colors… and Recent Colors, through the real egui input path.

use egui::{Event, Key, Modifiers, os::OperatingSystem};
use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::Session;
use gridcraft_ui_egui::SheetApp;

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn harness() -> Harness {
    let mut s = Session::new();
    s.new_workbook();
    let mut h = crate::common::builder().with_os(OperatingSystem::Nix).with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(s),
    );
    h.run_steps(4);
    h
}

fn press(h: &mut Harness, key: Key, modifiers: Modifiers) {
    let ev = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
    h.input_mut().events.extend([ev(true), ev(false)]);
    h.run_steps(2);
}

/// H, H opens the Fill Color palette.
fn open_fill_palette(h: &mut Harness) {
    for k in [Key::F10, Key::H, Key::H] {
        press(h, k, Modifiers::NONE);
    }
    h.run_steps(3);
}

fn type_hex(h: &mut Harness, hex: &str) {
    h.get_by_label("Hex").click();
    h.run_steps(2);
    press(h, Key::A, Modifiers::COMMAND);
    h.input_mut().events.push(Event::Text(hex.to_string()));
    h.run_steps(3);
}

#[test]
fn more_colors_applies_the_typed_colour_and_remembers_it() {
    let mut h = harness();
    open_fill_palette(&mut h);
    assert!(h.query_by_label("Recent Colors").is_none(), "nothing is recent before a custom colour is used");
    h.get_by_label("More Colors…").click();
    h.run_steps(3);
    type_hex(&mut h, "#12AB34");
    h.get_by_label("  OK  ").click();
    h.run_steps(4);
    assert_eq!(h.state().grid.last_fill, "#12AB34");
    assert_eq!(h.state().session.journal.iter().filter(|(id, _)| id == "home.fillColor").count(), 1);
    assert!(h.query_by_label("Theme Colors").is_none(), "the palette closes after OK");
    // The next time any colour menu opens, the colour is the first Recent Color.
    open_fill_palette(&mut h);
    h.get_by_label("Recent Colors");
    assert!(h.query_by_label("Hex").is_none(), "More Colors… starts closed");
}

#[test]
/// A short hex value applies no fill, and Cancel applies nothing and remembers no color.
fn a_colour_that_is_not_hex_does_not_apply_and_cancel_applies_nothing() {
    let mut h = harness();
    open_fill_palette(&mut h);
    h.get_by_label("More Colors…").click();
    h.run_steps(3);
    // Enter in the Hex box does not apply the palette's highlighted swatch or close the menu.
    type_hex(&mut h, "#12AB");
    press(&mut h, Key::Enter, Modifiers::NONE);
    assert!(h.state().session.journal.iter().all(|(id, _)| id != "home.fillColor"));
    h.get_by_label("Hex");
    // The formula bar's icon-only Cancel also carries that tooltip name (role Unknown); the
    // palette's own Cancel is the button here.
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel").click();
    h.run_steps(3);
    assert!(h.state().session.journal.iter().all(|(id, _)| id != "home.fillColor"));
    assert!(h.query_by_label("Hex").is_none());
    assert!(h.query_by_label("Recent Colors").is_none(), "Cancel remembers nothing");
}

#[test]
fn the_font_colour_menu_has_them_too_and_shares_the_recent_colours() {
    let mut h = harness();
    open_fill_palette(&mut h);
    h.get_by_label("More Colors…").click();
    h.run_steps(3);
    type_hex(&mut h, "#00FF7F");
    h.get_by_label("  OK  ").click();
    h.run_steps(4);
    for k in [Key::F10, Key::H, Key::F, Key::C] {
        press(&mut h, k, Modifiers::NONE);
    }
    h.run_steps(3);
    h.get_by_label("Automatic");
    h.get_by_label("Recent Colors");
    h.get_by_label("More Colors…");
}

#[test]
fn more_colors_tabs_from_hex_to_ok_and_applies_on_enter() {
    use egui::accesskit::Role;
    let mut h = harness();
    open_fill_palette(&mut h);
    h.get_by_label("More Colors…").click();
    h.run_steps(3);
    type_hex(&mut h, "#336699");

    // Tab moves focus out of the Hex field to OK inside the popup without getting trapped.
    let mut reached_ok = false;
    for _ in 0..8 {
        press(&mut h, Key::Tab, Modifiers::NONE);
        if h.query_by_role_and_label(Role::Button, "  OK  ").is_some_and(|n| n.is_focused()) {
            reached_ok = true;
            break;
        }
    }
    assert!(reached_ok, "Tab moves from the Hex input to OK inside More Colors");

    press(&mut h, Key::Enter, Modifiers::NONE);
    h.run_steps(3);
    assert_eq!(h.state().grid.last_fill, "#336699", "Enter on focused OK applies the typed hex colour");
    assert!(h.query_by_label("Hex").is_none(), "applying the colour closes the popup");
}

#[test]
fn themes_menu_moves_with_arrows_and_applies_on_enter() {
    let mut h = harness();
    h.state_mut().ui.ribbon_tab = "Page Layout".into();
    h.run_steps(3);
    h.get_by_label("Themes").click();
    h.run_steps(3);
    let themes: Vec<&str> = gridcraft_engine::cmd::view::themes().iter().map(|(name, _)| *name).collect();
    assert!(themes.len() >= 3);

    // Move through the Themes popup with ArrowDown until the second theme has keyboard focus.
    let mut focused_second = false;
    for _ in 0..4 {
        press(&mut h, Key::ArrowDown, Modifiers::NONE);
        if h.query_by_label(themes[1]).is_some_and(|n| n.is_focused()) {
            focused_second = true;
            break;
        }
    }
    assert!(focused_second, "ArrowDown moves keyboard focus to {:?} in the Themes menu", themes[1]);

    press(&mut h, Key::Enter, Modifiers::NONE);
    h.run_steps(3);
    assert!(h.query_by_label(themes[2]).is_none(), "Enter closes the Themes popup");
    let applied = h.state().session.journal.iter().any(|(id, p)| id == "pageLayout.theme" && p["name"] == themes[1]);
    assert!(applied, "Enter applied theme {:?}, journal: {:?}", themes[1], h.state().session.journal);
}

#[test]
fn fill_color_tabs_through_swatches_to_more_colors_and_enter_opens_more_colors_rgb_tab() {
    use egui::accesskit::Role;
    let mut h = harness();
    open_fill_palette(&mut h);

    // First Tab enters No Fill; subsequent Tabs advance through all 70 swatches to More Colors…
    // instead of bouncing back to No Fill after the first swatch.
    press(&mut h, Key::Tab, Modifiers::NONE);
    assert!(h.get_by_role_and_label(Role::Button, "No Fill").is_focused(), "Tab enters Fill Color on No Fill");

    let mut reached_more = false;
    let mut distinct_focused = std::collections::HashSet::new();
    for _ in 0..80 {
        press(&mut h, Key::Tab, Modifiers::NONE);
        if let Some(id) = h.ctx.memory(|m| m.focused()) {
            distinct_focused.insert(id);
        }
        if h.query_by_role_and_label(Role::Button, "More Colors…").is_some_and(|n| n.is_focused()) {
            reached_more = true;
            break;
        }
    }
    assert!(reached_more, "Tab advances from No Fill through swatches to More Colors… (visited {} controls)", distinct_focused.len());
    assert!(distinct_focused.len() >= 70, "Tab visited all palette swatches before More Colors…, got {}", distinct_focused.len());

    // Enter on the focused More Colors… button opens More Colors instead of being swallowed.
    press(&mut h, Key::Enter, Modifiers::NONE);
    assert!(h.query_by_label("Hex").is_some(), "Enter on focused More Colors… opens the More Colors picker");

    // Inside More Colors, Tab moves from the R box to the G box rather than jumping back to No Fill.
    use egui_kittest::kittest::NodeT as _;
    let no_fill_id = h.get_by_role_and_label(Role::Button, "No Fill").accesskit_node().id();
    let r_box = h.query_all_by(|n| n.value().as_deref().is_some_and(|v| v.starts_with("R "))).next().expect("More Colors R box");
    let r_id = r_box.accesskit_node().id();
    r_box.focus();
    h.run_steps(2);
    press(&mut h, Key::Tab, Modifiers::NONE);
    let after_tab = h.query_all_by(|n| n.is_focused()).next().expect("focus after Tab from R");
    assert_ne!(after_tab.accesskit_node().id(), no_fill_id, "Tab from R must not bounce back to No Fill");
    assert_ne!(after_tab.accesskit_node().id(), r_id, "Tab moves focus off R");
    assert!(
        after_tab.accesskit_node().label().as_deref() == Some("G") || after_tab.value().as_deref().is_some_and(|v| v.starts_with("G ")),
        "Tab from R lands on G, got value={:?} label={:?}",
        after_tab.value(),
        after_tab.accesskit_node().label()
    );
}

#[test]
fn a_swatch_arrow_continues_from_tab_focus() {
    let mut h = harness();
    open_fill_palette(&mut h);
    press(&mut h, Key::Tab, Modifiers::NONE);
    assert!(h.get_by_label("No Fill").is_focused());
    for _ in 0..14 {
        press(&mut h, Key::Tab, Modifiers::NONE);
    }
    let focused = |h: &Harness| h.ctx.memory(|m| m.focused()).expect("focused swatch");
    let start = focused(&h);
    press(&mut h, Key::Tab, Modifiers::NONE);
    let right = focused(&h);
    press(&mut h, Key::Tab, Modifiers::NONE);
    let after = focused(&h);
    assert_ne!(start, right);
    assert_ne!(right, after);
    for _ in 0..2 {
        press(&mut h, Key::Tab, Modifiers::SHIFT);
    }
    assert_eq!(focused(&h), start);
    press(&mut h, Key::ArrowRight, Modifiers::NONE);
    assert_eq!(focused(&h), right);
    press(&mut h, Key::Tab, Modifiers::NONE);
    assert_eq!(focused(&h), after);
}

#[test]
fn conditional_formatting_arrows_walk_submenus_and_stay_inside_open_submenu() {
    use egui::accesskit::Role;
    let mut h = harness();
    h.get_by_role_and_label(Role::Button, "Conditional Formatting").click();
    h.run_steps(3);

    // ArrowDown enters on Highlight Cells Rules, then visits Top/Bottom Rules and Data Bars in order
    // (never skipping straight to New Rule…).
    press(&mut h, Key::ArrowDown, Modifiers::NONE);
    assert!(h.get_by_role_and_label(Role::Button, "Highlight Cells Rules").is_focused(), "first ArrowDown focuses Highlight Cells Rules");
    press(&mut h, Key::ArrowDown, Modifiers::NONE);
    assert!(h.get_by_role_and_label(Role::Button, "Top/Bottom Rules").is_focused(), "second ArrowDown focuses Top/Bottom Rules (not New Rule…)");
    press(&mut h, Key::ArrowDown, Modifiers::NONE);
    assert!(h.get_by_role_and_label(Role::Button, "Data Bars").is_focused(), "third ArrowDown focuses Data Bars");

    // Return to Top/Bottom Rules and open its submenu with ArrowRight; ArrowDown inside the submenu
    // moves from Top 10 Items to Top 10% instead of jumping back out to the parent menu.
    press(&mut h, Key::ArrowUp, Modifiers::NONE);
    assert!(h.get_by_role_and_label(Role::Button, "Top/Bottom Rules").is_focused());
    press(&mut h, Key::ArrowRight, Modifiers::NONE);
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::Button, "Top 10 Items").is_focused(), "ArrowRight enters Top/Bottom Rules submenu on Top 10 Items");
    press(&mut h, Key::ArrowDown, Modifiers::NONE);
    assert!(h.get_by_role_and_label(Role::Button, "Top 10%").is_focused(), "ArrowDown moves inside Top/Bottom Rules submenu to Top 10%");
}
