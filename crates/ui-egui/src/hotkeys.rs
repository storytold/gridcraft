//! Custom shortcuts for application commands.
//!
//! A binding is an application preference ([`crate::UiState::command_hotkeys`]), not part of the
//! workbook. It is stored in the same portable notation as the engine (`Cmd` is Ctrl on Windows
//! and Linux, and Command on macOS). Dispatch tries these bindings before the hardcoded keymap
//! and the ribbon shortcuts. Clearing a binding removes only the override, so the built-in
//! shortcut comes back when the command has one.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use craft_keymap::{Chord as Binding, Key as BindingKey, Mods, Platform};
use egui::{Key, Modifiers};
use serde::Deserialize;
use serde_json::Value as Json;

use crate::SheetApp;

/// Ribbon tips whose English name is not the command's label.
const TIP_ALIASES: &[(&str, &str)] = &[("insert.link", "Insert Link")];

/// Dialog commands need a menu-style invocation. Sending an empty data payload to
/// the engine can overwrite existing values (notably the text of a note).
const DIALOG_COMMANDS: &[(&str, &str)] = &[
    ("pasteSpecial", "edit.pasteSpecial"),
    ("formatCells", "home.formatCells"),
    ("defineName", "formulas.defineName"),
    ("insertLink", "insert.link"),
    ("find", "edit.find"),
    ("goTo", "edit.goTo"),
    ("rowHeight", "home.rowHeight"),
    ("columnWidth", "home.columnWidth"),
    ("nameManager", "formulas.nameManager"),
    ("insertFunction", "formulas.insertFunction"),
    ("createFromSelection", "formulas.createFromSelection"),
    ("pasteName", "formulas.pasteName"),
    ("spelling", "review.spelling"),
    ("statistics", "review.workbookStatistics"),
    ("errorChecking", "formulas.errorChecking"),
    ("sort", "data.sort"),
    ("insertCells", "home.insertCells"),
    ("deleteCells", "home.deleteCells"),
    ("removeDuplicates", "data.removeDuplicates"),
    ("subtotal", "data.subtotal"),
    ("textToColumns", "data.textToColumns"),
    ("protectSheet", "review.protectSheet"),
    ("unprotectSheet", "review.unprotectSheet"),
    ("allowEditRanges", "review.allowEditRanges"),
    ("accessibility", "review.checkAccessibility"),
    ("advancedFilter", "data.advancedFilter"),
    ("dataValidation", "data.validation"),
    ("outlineSettings", "data.outlineSettings"),
    ("goalSeek", "data.goalSeek"),
    ("forecastSheet", "data.forecastSheet"),
    ("analysisToolPak", "data.analysisToolPak"),
    ("solver", "data.solver"),
    ("goToSpecial", "edit.goToSpecial"),
    ("series", "edit.fillSeries"),
    ("defaultWidth", "home.defaultWidth"),
    ("insertPaste", "home.insertCopiedCells"),
    ("manageRules", "home.manageRules"),
    ("newFormattingRule", "home.conditionalFormat"),
    ("evaluateFormula", "formulas.evaluateFormula"),
    ("pageSetup", "pageLayout.pageSetup"),
    ("headerFooter", "pageLayout.headerFooter"),
    ("renameSheet", "sheet.rename"),
    ("moveSheet", "sheet.move"),
    ("tableResize", "table.resize"),
    ("zoom", "view.zoom"),
    ("arrangeAll", "view.arrangeAll"),
    ("macros", "view.macros"),
    ("equation", "insert.equation"),
    ("insertPicture", "insert.picture"),
    ("sparkline", "insert.sparkline"),
];

/// A dialog's arguments distinguish Find from Replace and notes from comments.
pub(crate) fn dialog_command(name: &str, params: &Json) -> Option<&'static str> {
    match name {
        // Keep this mapping one-way. The engine opens the form with the selected pivot and defaults.
        "pivotCalculatedField" => Some("pivot.calculatedField"),
        "find" if params.get("replace").and_then(Json::as_bool) == Some(true) => Some("edit.replace"),
        "comment" if params.get("threaded").and_then(Json::as_bool) == Some(false) => Some("review.newNote"),
        "comment" => Some("review.newComment"),
        _ => DIALOG_COMMANDS.iter().find(|(dialog, _)| *dialog == name).map(|(_, id)| *id),
    }
}

/// Open the same form as the menu without committing any edits.
pub(crate) fn open_command_dialog(app: &mut SheetApp, id: &str) -> bool {
    match id {
        "review.newNote" | "review.newComment" => app.open_dialog("comment", serde_json::json!({"threaded":id == "review.newComment"})),
        "review.protectWorkbook" => crate::backstage::protect_workbook(app),
        "insert.sparkline" => app.open_dialog("sparkline", serde_json::json!({"type":"line"})),
        "edit.replace" => app.open_dialog("find", serde_json::json!({"replace":true})),
        "formulas.pasteName" => app.open_dialog("pasteName", serde_json::json!({"shortcut":true})),
        _ => {
            let Some((name, _)) = DIALOG_COMMANDS.iter().find(|(_, command)| *command == id) else { return false };
            app.open_dialog(name, serde_json::json!({}));
        }
    }
    true
}

/// Menu and dialog actions that run a catalog command, so a binding can show on that item.
const ACTION_COMMANDS: &[(&str, &str)] = &[
    ("ui:pasteSpecial", "edit.pasteSpecial"),
    ("ui:insertCells", "home.insertCells"),
    ("ui:deleteCells", "home.deleteCells"),
    ("ui:formatCells", "home.formatCells"),
    ("ui:defineName", "formulas.defineName"),
    ("ui:insertLink", "insert.link"),
    ("ui:newComment", "review.newComment"),
    ("ui:newNote", "review.newNote"),
    ("ui:rowHeight", "home.rowHeight"),
    ("ui:columnWidth", "home.columnWidth"),
];

/// GridCraft associates shifted symbols in engine metadata with their physical keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Chord(Binding);

/// The shared library folds Ctrl and Cmd identically on Linux and Windows.
fn platform(mac: bool) -> Platform {
    if mac { Platform::Mac } else { Platform::Windows }
}

impl Chord {
    /// Match the same physical key that the recorder saved.
    fn from_press(key: Key, physical: Option<Key>, modifiers: Modifiers, mac: bool) -> Option<Self> {
        // Num Lock off reports a digit as the physical key of an arrow.
        let key = if crate::keymap::is_navigation(key) { key } else { physical.unwrap_or(key) };
        Some(Self(Binding::new(Mods::from_egui(&modifiers, platform(mac)), BindingKey::from_egui(key)?)))
    }

    /// Translate the engine's shifted symbols before reading portable settings.
    fn parse(text: &str) -> Option<Self> {
        if let Some((prefix, token)) = text.rsplit_once('+') {
            let key = match token {
                "!" => "1",
                "@" => "2",
                "#" => "3",
                "$" => "4",
                "%" => "5",
                "^" => "6",
                "&" => "7",
                "*" => "8",
                "(" => "9",
                ")" => "0",
                ">" => ".",
                "<" => ",",
                "_" => "-",
                "~" => "`",
                _ => return Binding::parse(text).ok().map(Self),
            };
            return Binding::parse(&format!("{prefix}+{key}")).ok().map(Self);
        }
        Binding::parse(text).ok().map(Self)
    }

    /// Control and Command are distinct only on macOS.
    fn matches(self, event: Self, mac: bool) -> bool {
        self.0.effective(platform(mac)) == event.0.effective(platform(mac))
    }

    /// Keep Plus distinct from the delimiter in preferences.
    fn canonical(self) -> String {
        let mut text = self.0.portable();
        if self.0.key == BindingKey::Plus {
            text.pop();
            text.push_str("Plus");
        }
        text
    }

    /// Command search uses written modifier names on every platform.
    fn palette(self, mac: bool) -> String {
        if mac { self.0.portable() } else { self.0.display(Platform::Windows) }
    }

    /// Ribbon hints use native modifier symbols on macOS.
    fn ribbon(self, mac: bool) -> String {
        self.0.display(platform(mac))
    }
}

/// Keep grid actions without a movable command, typing, macros and ribbon key tips available.
fn refusal(Chord(chord): Chord, mac: bool) -> Option<&'static str> {
    let (input, modifiers) = chord.to_egui_input(platform(mac));
    if let Some(shortcut) = crate::keymap::lookup(input, Some(input), modifiers, mac)
        && let Err(reason) = crate::keymap::shortcut_command(&shortcut)
    {
        return Some(reason);
    }
    let key = chord.key;
    let mods = chord.mods;
    if chord.is_plain() && (key.is_letter() || key.is_digit() || key.is_symbol() || (key == BindingKey::Space && !mods.shift)) {
        return Some("That key types into a cell. Use Ctrl, Alt, or a function key.");
    }
    if chord.has_command() && mods.shift && !mods.alt && key.is_letter() {
        return Some("Ctrl+Shift+letter and Cmd+Shift+letter shortcuts are reserved for macros.");
    }
    if mods.alt && !chord.has_command() && !mods.shift && key.is_letter() {
        return Some("Alt+letter shortcuts are reserved for key tips.");
    }
    if !mods.alt {
        use BindingKey::*;
        let reserved = match key {
            Backspace | Up | Down | Left | Right | Home | End => true,
            Enter | Tab | Escape | PageUp | PageDown => chord.is_plain(),
            _ => false,
        };
        if reserved {
            return Some("That key is reserved for grid navigation or editing.");
        }
        if key == F8 && chord.is_plain() {
            return Some("F8 and Shift+F8 are reserved for selection modes.");
        }
        if key == Semicolon && chord.has_command() {
            return Some("That shortcut is reserved for date or time entry.");
        }
    }
    if key == BindingKey::F10 && mods.is_none() {
        return Some("F10 is reserved for key tips.");
    }
    None
}

/// Name a shortcut's owner in conflict messages, including UI-only commands.
fn command_label(id: &str) -> String {
    gridcraft_engine::find_command(id).map(|spec| spec.label.to_string()).unwrap_or_else(|| id.to_string())
}

/// The shortcut the engine shows for this platform, before any user binding.
fn builtin_text(id: &str, mac: bool) -> Option<String> {
    let spec = gridcraft_engine::find_command(id)?;
    let keys = builtin_for(spec, mac)?;
    Some(if mac { keys.to_string() } else { keys.replace("Cmd+", "Ctrl+") })
}

/// A matching Mac-only chord is not available on Windows or Linux.
fn builtin_for(spec: &gridcraft_engine::CommandSpec, mac: bool) -> Option<&'static str> {
    if mac {
        spec.shortcut_mac.or(spec.shortcut)
    } else if spec.shortcut_mac.is_some() && spec.shortcut_mac == spec.shortcut {
        // An identical Mac override marks a Mac-only shortcut.
        None
    } else {
        spec.shortcut
    }
}

/// Enumerate all commands a chord can invoke, including selection-dependent
/// ribbon actions. Assignment, restore and preference loading share this check.
fn builtin_owners(chord: Chord, mac: bool) -> impl Iterator<Item = &'static str> {
    let (key, modifiers) = chord.0.to_egui_input(platform(mac));
    let catalog = gridcraft_engine::command_specs().iter().filter_map(move |spec| {
        let stored = Chord::parse(builtin_for(spec, mac)?)?;
        stored.matches(chord, mac).then_some(spec.id)
    });
    let shortcut = crate::keymap::lookup(key, Some(key), modifiers, mac);
    let direct = match shortcut.as_ref() {
        Some(binding) => crate::keymap::shortcut_command(binding).ok(),
        None if key == Key::Delete && modifiers == Modifiers::NONE => Some("edit.clearContents"),
        None if modifiers.command => crate::ribbon::bound_command(key, modifiers),
        _ => None,
    };
    let selection: &[&'static str] = if modifiers.command && shortcut.is_none() {
        match key {
            Key::Minus => &["home.deleteRows", "home.deleteColumns", "home.deleteCells"],
            Key::Plus | Key::Equals if key == Key::Plus || modifiers.shift => &["home.insertRows", "home.insertColumns", "home.insertCells"],
            _ => &[],
        }
    } else {
        &[]
    };
    direct.into_iter().chain(selection.iter().copied()).chain(catalog)
}

/// Another command that currently owns `chord`, ignoring `except` (the command being changed).
fn holder(map: &BTreeMap<String, String>, chord: Chord, mac: bool, except: &str) -> Option<String> {
    for (id, stored) in map {
        if id == except {
            continue;
        }
        if Chord::parse(stored).is_some_and(|bound| bound.matches(chord, mac)) {
            return Some(id.clone());
        }
    }
    for id in builtin_owners(chord, mac) {
        if id != except && !map.contains_key(id) {
            return Some(id.to_string());
        }
    }
    None
}

/// On native hosts these events replace the corresponding key press. A backend
/// may also send both, in which case the clipboard event owns that press.
pub(crate) fn clipboard_chord(event: &egui::Event) -> Option<(egui::Key, &'static str)> {
    match event {
        egui::Event::Copy => Some((egui::Key::C, "edit.copy")),
        egui::Event::Cut => Some((egui::Key::X, "edit.cut")),
        egui::Event::Paste(_) | egui::Event::PasteImage(_) => Some((egui::Key::V, "edit.paste")),
        _ => None,
    }
}

/// The command a user binding gives this key, if one does.
pub(crate) fn matched(ctx: &egui::Context, key: Key, physical: Option<Key>, modifiers: Modifiers) -> Option<&'static str> {
    let shortcuts = ctx.data(|data| data.get_temp::<Arc<Shortcuts>>(shortcut_id()))?;
    let event = Chord::from_press(key, physical, modifiers, shortcuts.mac)?;
    shortcuts.commands.get(&event.0).copied()
}

/// Runs a command from its user shortcut. Copy, cut and paste go through the system clipboard,
/// as the built-in chords do.
pub fn run(app: &mut SheetApp, ctx: &egui::Context, id: &str) {
    match id {
        "edit.copy" | "edit.cut" | "edit.copyMarkdown" => app.copy_to_clipboard(ctx, id),
        "edit.paste" => app.paste_from_clipboard(),
        _ if open_command_dialog(app, id) => {}
        _ => app.run_or_alert(id, serde_json::json!({})),
    }
    app.grid.ensure_visible = true;
}

/// Assign `recorded` to `id`. A reserved chord, or one another command still owns, is refused.
pub fn assign(map: &mut BTreeMap<String, String>, id: &str, recorded: &str, mac: bool) -> Result<(), String> {
    let Some(chord) = Chord::parse(recorded) else { return Err("That shortcut was not recognized.".into()) };
    if let Some(message) = refusal(chord, mac) {
        return Err(message.into());
    }
    if gridcraft_engine::find_command(id).is_none() {
        return Err("That command does not exist.".into());
    }
    if let Some(other) = holder(map, chord, mac, id) {
        return Err(format!("{} is already used by {}. Move that command first.", chord.palette(mac), command_label(&other)));
    }
    map.insert(id.to_string(), chord.canonical());
    Ok(())
}

/// Removes the override. The built-in shortcut returns. Refused when another user binding still
/// holds that built-in chord, because restoring it would steal the chord back.
pub fn clear(map: &mut BTreeMap<String, String>, id: &str, mac: bool) -> Result<(), String> {
    if !map.contains_key(id) {
        return Ok(());
    }
    for (other, stored) in map.iter() {
        if other == id {
            continue;
        }
        let Some(chord) = Chord::parse(stored) else { continue };
        if builtin_owners(chord, mac).any(|owner| owner == id) {
            return Err(format!(
                "{} is still assigned to {}. Move that command before restoring the built-in shortcut.",
                chord.palette(mac),
                command_label(other)
            ));
        }
    }
    map.remove(id);
    Ok(())
}

/// Command-search spelling of a stored chord (`Ctrl+Q` on Windows, `Cmd+Q` on macOS).
pub fn display_chord(text: &str, mac: bool) -> Option<String> {
    Chord::parse(text).map(|chord| chord.palette(mac))
}

/// The shortcut command search shows: the user binding, otherwise the engine's.
pub fn search_shortcut(map: &BTreeMap<String, String>, id: &str, builtin: Option<String>, mac: bool) -> Option<String> {
    if let Some(stored) = map.get(id) {
        return Chord::parse(stored).map(|chord| chord.palette(mac));
    }
    builtin
}

/// The current shortcut of the command `action` runs, in command-search spelling.
pub fn current_shortcut(map: &BTreeMap<String, String>, action: &str, mac: bool) -> Option<String> {
    let id = resolve_action(action)?;
    search_shortcut(map, id, builtin_text(id, mac), mac)
}

/// Resolve dialog and UI aliases before looking up the engine metadata.
fn resolve_action(action: &str) -> Option<&str> {
    if let Some(name) = action.strip_prefix("dialog:") {
        return dialog_command(name, &Json::Null);
    }
    if let Some((_, id)) = ACTION_COMMANDS.iter().find(|(name, _)| *name == action) {
        return Some(*id);
    }
    gridcraft_engine::find_command(action).map(|spec| spec.id)
}

/// A shortcut invokes the default command. Only show it for a parameterized
/// row when the catalog has a command for exactly that operation.
pub(crate) fn menu_action<'a>(action: &'a str, params: &Json) -> Option<&'a str> {
    if params.is_null() || params.as_object().is_some_and(|args| args.is_empty()) {
        return Some(action);
    }
    if params.as_object()?.len() != 1 {
        return None;
    }
    match action {
        "dialog:find" if params["replace"].is_boolean() => dialog_command("find", params),
        "dialog:comment" if params["threaded"].is_boolean() => dialog_command("comment", params),
        "home.underline" => match params["style"].as_str()? {
            "single" => Some("home.underline"),
            "double" => Some("home.doubleUnderline"),
            _ => None,
        },
        _ => None,
    }
}

/// Grid menus use Craft actions. Keep the shortcut visible but separate from the accessible label.
pub(crate) fn context_action(app: &SheetApp, ui: &mut egui::Ui, label: &str, action: &str, width: f32) -> egui::Response {
    let mac = ui.ctx().os() == egui::os::OperatingSystem::Mac;
    let keys = current_shortcut(&app.ui.command_hotkeys, action, mac);
    let text = keys.as_ref().map(|keys| format!("{label}    {keys}"));
    let response = ui.add(crate::controls::Action::new(text.as_deref().unwrap_or(label)).frame(false).min_size(egui::vec2(width, 20.0)));
    menu_response(ui, response, label, keys)
}

/// Ribbon menus use egui buttons so key tips can move host focus between rows.
pub(crate) fn menu_button(app: &SheetApp, ui: &mut egui::Ui, label: &str, action: Option<&str>, button: egui::Button<'_>) -> egui::Response {
    let mac = ui.ctx().os() == egui::os::OperatingSystem::Mac;
    let keys = action.and_then(|id| current_shortcut(&app.ui.command_hotkeys, id, mac));
    let button = if let Some(keys) = &keys { button.shortcut_text(keys.as_str()) } else { button };
    let response = ui.add(button);
    menu_response(ui, response, label, keys)
}

fn menu_response(ui: &egui::Ui, response: egui::Response, label: &str, keys: Option<String>) -> egui::Response {
    let Some(keys) = keys else { return response };
    let hover = format!("{label} ({keys})");
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_label(label);
        node.set_keyboard_shortcut(keys);
    });
    response.on_hover_text(hover)
}

fn shortcut_id() -> egui::Id {
    egui::Id::unique("gridcraft.command_hotkey_tips")
}

/// A cheap shared snapshot: reading a tooltip should not clone the whole table.
struct Shortcuts {
    mac: bool,
    bindings: BTreeMap<String, String>,
    labels: HashMap<String, String>,
    commands: HashMap<Binding, &'static str>,
}

/// The override a ribbon tooltip should show for `tip`, when the user has set one.
pub fn published_tip(ui: &egui::Ui, tip: &str) -> Option<String> {
    ui.data(|data| data.get_temp::<Arc<Shortcuts>>(shortcut_id()).and_then(|tips| tips.labels.get(tip).cloned()))
}

/// The browser platform is known only at runtime. Validate the whole map before
/// labels, dispatch or suppression see it. Swaps are valid, ambiguous chords are
/// discarded, and each discarded override can restore another built-in conflict.
fn validate_saved(map: &mut BTreeMap<String, String>, mac: bool) {
    let mut counts = HashMap::new();
    for chord in map.values().filter_map(|s| Chord::parse(s)).filter(|c| refusal(*c, mac).is_none()) {
        *counts.entry(chord.0.effective(platform(mac))).or_insert(0) += 1;
    }
    map.retain(|_, stored| Chord::parse(stored).is_some_and(|c| counts.get(&c.0.effective(platform(mac))) == Some(&1)));
    let mut dependents: HashMap<&str, Vec<String>> = HashMap::new();
    let mut invalid = Vec::new();
    for (id, stored) in map.iter() {
        let Some(chord) = Chord::parse(stored) else { continue };
        for owner in builtin_owners(chord, mac).filter(|owner| *owner != id) {
            if !map.contains_key(owner) {
                invalid.push(id.clone());
                break;
            }
            dependents.entry(owner).or_default().push(id.clone());
        }
    }
    while let Some(id) = invalid.pop() {
        map.remove(&id);
        if let Some(others) = dependents.remove(id.as_str()) {
            invalid.extend(others);
        }
    }
}

/// The preferences panel and the control channel use the same conflict checks.
pub(crate) fn update_binding(app: &mut SheetApp, action: &str, params: &Json) -> Result<Json, String> {
    let id = params.get("command").and_then(Json::as_str).ok_or("Missing command")?;
    let map = &mut app.ui.command_hotkeys;
    // Control requests can arrive before the first frame publishes saved shortcuts.
    validate_saved(map, app.mac_shortcuts);
    match action {
        "ui.assignHotkey" => {
            let chord = params.get("chord").and_then(Json::as_str).ok_or("Missing chord")?;
            assign(map, id, chord, app.mac_shortcuts)?;
        }
        "ui.clearHotkey" => clear(map, id, app.mac_shortcuts)?,
        _ => return Err("Unknown shortcut action".into()),
    }
    Ok(Json::Null)
}

/// Build dispatch and tooltip tables together, only when bindings or platform change.
pub fn publish(ctx: &egui::Context, app: &mut SheetApp) {
    let mac = ctx.os() == egui::os::OperatingSystem::Mac;
    let previous = ctx.data(|data| data.get_temp::<Arc<Shortcuts>>(shortcut_id()));
    if app.ui.command_hotkeys.is_empty() {
        if previous.is_some() {
            ctx.data_mut(|data| data.remove::<Arc<Shortcuts>>(shortcut_id()));
        }
        return;
    }
    if previous.is_some_and(|tips| tips.mac == mac && tips.bindings == app.ui.command_hotkeys) {
        return;
    }
    validate_saved(&mut app.ui.command_hotkeys, mac);
    let mut map = HashMap::new();
    let mut commands = HashMap::new();
    for (id, stored) in &app.ui.command_hotkeys {
        let Some(chord) = Chord::parse(stored) else { continue };
        let shown = chord.ribbon(mac);
        if let Some(spec) = gridcraft_engine::find_command(id) {
            commands.entry(chord.0.effective(platform(mac))).or_insert(spec.id);
            map.insert(spec.label.to_string(), shown.clone());
        }
        if let Some((_, alias)) = TIP_ALIASES.iter().find(|(command, _)| *command == id) {
            map.insert((*alias).to_string(), shown);
        }
    }
    let tips = Shortcuts { mac, bindings: app.ui.command_hotkeys.clone(), labels: map, commands };
    ctx.data_mut(|data| data.insert_temp(shortcut_id(), Arc::new(tips)));
}

/// A saved `commandHotkeys` value. Anything that is not a map of command ids to chords is dropped
/// so a hand-edited mistake cannot reject the rest of `ui.json`.
pub fn lenient<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<BTreeMap<String, String>, D::Error> {
    let value = Json::deserialize(deserializer)?;
    Ok(sanitize(&value))
}

/// Retain valid bindings even if another entry is malformed or its command disappeared.
fn sanitize(value: &Json) -> BTreeMap<String, String> {
    let Some(object) = value.as_object() else { return BTreeMap::new() };
    let mut map = BTreeMap::new();
    for (id, stored) in object {
        if gridcraft_engine::find_command(id).is_none() {
            continue;
        }
        let Some(text) = stored.as_str() else { continue };
        let Some(chord) = Chord::parse(text) else { continue };
        // Defer platform-specific conflicts to validate_saved once the host is known.
        if refusal(chord, false).is_some() && refusal(chord, true).is_some() {
            continue;
        }
        map.insert(id.clone(), chord.canonical());
    }
    map
}

/// Records one key press as a portable chord, or the reason it was refused.
pub fn record(key: Key, physical: Option<Key>, modifiers: Modifiers, mac: bool) -> Result<String, &'static str> {
    let Some(chord) = Chord::from_press(key, physical, modifiers, mac) else { return Err("") };
    if let Some(message) = refusal(chord, mac) {
        return Err(message);
    }
    Ok(chord.canonical())
}

/// A key that is held now and was not held when recording started.
///
/// A frame that never sees the key event (a discarded pass, the font gate) still leaves the key
/// down. Recording reads that, once, instead of losing the chord.
pub fn record_held<'a>(down: impl IntoIterator<Item = &'a Key>, ignore: &[Key], modifiers: Modifiers, mac: bool) -> Result<String, &'static str> {
    let Some(key) = down.into_iter().copied().find(|key| BindingKey::from_egui(*key).is_some() && !ignore.contains(key)) else {
        return Err("");
    };
    record(key, Some(key), modifiers, mac)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: Modifiers = Modifiers { alt: false, ctrl: true, shift: false, mac_cmd: false, command: true };
    const CTRL_SHIFT: Modifiers = Modifiers { shift: true, ..CTRL };
    const ALT: Modifiers = Modifiers { alt: true, ctrl: false, shift: false, mac_cmd: false, command: false };
    const MAC_CMD: Modifiers = Modifiers { alt: false, ctrl: false, shift: false, mac_cmd: true, command: true };

    fn press(key: Key, modifiers: Modifiers, mac: bool) -> Chord {
        Chord::from_press(key, Some(key), modifiers, mac).unwrap()
    }

    #[test]
    fn recorded_punctuation_round_trips_without_changing_its_display() {
        for key in [Key::Plus, Key::Equals, Key::Minus, Key::Period, Key::Slash, Key::Num5] {
            let stored = record(key, None, CTRL, false).unwrap();
            assert_eq!(Chord::parse(&stored), Some(press(key, CTRL, false)), "{stored}");
        }
        let plus = record(Key::Plus, None, CTRL, false).unwrap();
        assert_eq!(plus, "Cmd+Plus");
        assert_eq!(display_chord(&plus, false).as_deref(), Some("Ctrl++"));
        assert_eq!(Chord::parse(&plus).unwrap().ribbon(true), "⌘+");
        for bad in ["Ctrl", "ShiftLeft", "Alt+", "Ctrl++A", "Cmd+Ctrl+Shift", "Ctrl+Ctrl+A"] {
            assert!(Chord::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn holding_a_key_before_record_does_not_bind_it() {
        assert_eq!(record_held(&[Key::B], &[Key::B], CTRL, false), Err(""));
        assert_eq!(record_held(&[Key::B, Key::F6], &[Key::B], CTRL, false).unwrap(), "Cmd+F6");
    }

    #[test]
    fn windows_ctrl_matches_both_ctrl_and_cmd_tokens() {
        let event = press(Key::B, CTRL, false);
        assert!(Chord::parse("Cmd+B").unwrap().matches(event, false));
        assert!(Chord::parse("Ctrl+B").unwrap().matches(event, false));
        assert_eq!(press(Key::B, CTRL, false).canonical(), "Cmd+B");
        assert_eq!(Chord::parse("Cmd+B").unwrap().palette(false), "Ctrl+B");
        assert_eq!(Chord::parse("Cmd+B").unwrap().palette(true), "Cmd+B");
    }

    #[test]
    fn mac_command_and_control_stay_distinct() {
        let command = press(Key::E, MAC_CMD, true);
        let control = press(Key::E, Modifiers { ctrl: true, command: false, mac_cmd: false, ..MAC_CMD }, true);
        assert!(Chord::parse("Cmd+E").unwrap().matches(command, true));
        assert!(!Chord::parse("Ctrl+E").unwrap().matches(command, true));
        assert!(Chord::parse("Ctrl+E").unwrap().matches(control, true));
        assert!(!Chord::parse("Cmd+E").unwrap().matches(control, true));
    }

    #[test]
    fn shifted_symbols_use_the_physical_key() {
        let event = press(Key::Num5, CTRL_SHIFT, false);
        assert!(Chord::parse("Ctrl+Shift+%").unwrap().matches(event, false));
        assert!(Chord::parse("Cmd+Shift+>").unwrap().matches(press(Key::Period, CTRL_SHIFT, false), false));
    }

    #[test]
    fn grid_actions_without_commands_keep_their_shortcuts() {
        for (text, action) in [
            ("Alt+Down", "drop-down list"),
            ("Shift+F10", "context menu"),
            ("Alt+PageDown", "screen right"),
            ("Alt+PageUp", "screen left"),
            ("Ctrl+Alt+=", "zooms in"),
            ("Ctrl+Alt+-", "zooms out"),
            ("Ctrl+'", "formula"),
            ("Ctrl+Shift+'", "value"),
            ("Ctrl+Alt+Shift+P", "Python"),
        ] {
            let (key, mods) = Chord::parse(text).unwrap().0.to_egui_input(Platform::Windows);
            let error = record(key, Some(key), mods, false).unwrap_err();
            assert!(error.contains(action), "{text}: {error}");
            let mut map = BTreeMap::new();
            assert_eq!(assign(&mut map, "home.bold", text, false).unwrap_err(), error, "{text}");
            let mut saved = sanitize(&serde_json::json!({"home.bold": text, "home.italic": "F13"}));
            validate_saved(&mut saved, false);
            assert!(!saved.contains_key("home.bold"), "{text}");
            assert_eq!(saved["home.italic"], "F13");
        }
    }

    #[test]
    fn command_quote_is_distinct_from_control_quote_on_mac() {
        let mut saved = sanitize(&serde_json::json!({"home.bold": "Cmd+'", "home.italic": "Ctrl+'"}));
        let mut windows = saved.clone();
        validate_saved(&mut saved, true);
        assert!(!saved.contains_key("home.italic"));
        assert_eq!(saved["home.bold"], "Cmd+'");
        windows.remove("home.italic");
        validate_saved(&mut windows, false);
        assert!(windows.is_empty());
        let text = record(Key::Quote, None, MAC_CMD, true).unwrap();
        assign(&mut BTreeMap::new(), "home.bold", &text, true).unwrap();
    }

    #[test]
    fn grid_keys_are_reserved_when_recording_assigning_and_loading() {
        let mut map = BTreeMap::new();
        for key in [Key::Enter, Key::Tab, Key::Escape, Key::Backspace, Key::ArrowLeft, Key::ArrowRight, Key::ArrowUp, Key::ArrowDown, Key::F8] {
            assert!(record(key, None, Modifiers::NONE, false).is_err(), "{key:?}");
        }
        for key in [Key::ArrowLeft, Key::ArrowRight, Key::ArrowUp, Key::ArrowDown, Key::Home, Key::End, Key::Backspace, Key::Semicolon] {
            for (mac, mods) in [(false, CTRL), (true, MAC_CMD)] {
                for shift in [false, true] {
                    let modifiers = Modifiers { shift, ..mods };
                    let text = press(key, modifiers, mac).canonical();
                    assert!(record(key, None, modifiers, mac).is_err(), "{text}");
                    assert!(assign(&mut map, "home.bold", &text, mac).is_err(), "{text}");
                    let saved = sanitize(&serde_json::json!({"home.bold": text}));
                    assert!(saved.is_empty(), "{text}");
                }
            }
        }
        for text in [
            "Enter",
            "Tab",
            "Escape",
            "Backspace",
            "Left",
            "Right",
            "Up",
            "Down",
            "F8",
            "Shift+F8",
            "Ctrl+;",
            "Cmd+;",
            "Ctrl+Shift+;",
            "Ctrl+Shift+Down",
            "Ctrl+Home",
            "Ctrl+End",
            "Ctrl+Backspace",
        ] {
            assert!(Chord::parse(text).is_some(), "{text}");
            assert!(assign(&mut map, "home.bold", text, false).is_err(), "{text}");
            let saved = sanitize(&serde_json::json!({"home.bold": text, "home.italic": "F13"}));
            assert!(!saved.contains_key("home.bold"), "{text}");
            assert_eq!(saved["home.italic"], "F13");
        }
    }

    #[test]
    fn reserved_chords_are_refused_and_conflicts_name_the_owner() {
        let mut map = BTreeMap::new();
        assert!(record(Key::M, Some(Key::M), CTRL_SHIFT, false).unwrap_err().contains("reserved for macros"));
        assert!(record(Key::H, Some(Key::H), ALT, false).unwrap_err().contains("reserved for key tips"));
        assert!(record(Key::F10, Some(Key::F10), Modifiers::NONE, false).unwrap_err().contains("F10 is reserved"));
        assert!(record(Key::B, Some(Key::B), Modifiers::NONE, false).unwrap_err().contains("types into a cell"));

        assert!(assign(&mut map, "home.alignRight", "Cmd+Q", false).is_err());
        assert!(assign(&mut map, "home.alignRight", "Ctrl+Q", true).is_err());
        let recorded = record(Key::F13, Some(Key::F13), CTRL, false).unwrap();
        assign(&mut map, "home.alignRight", &recorded, false).unwrap();
        let err = assign(&mut map, "home.alignLeft", &recorded, false).unwrap_err();
        assert!(err.contains("Align Right") && err.contains("Move that command"), "{err}");
        let bold = assign(&mut map, "home.alignRight", "Cmd+B", false).unwrap_err();
        assert!(bold.contains("Bold") && bold.contains("already used"), "{bold}");
    }

    #[test]
    fn clearing_restores_the_builtin_unless_another_binding_holds_it() {
        let mut map = BTreeMap::new();
        assign(&mut map, "home.bold", "F6", false).unwrap();
        assign(&mut map, "home.alignRight", "Cmd+B", false).unwrap();
        let refused = clear(&mut map, "home.bold", false).unwrap_err();
        assert!(refused.contains("Align Right") && refused.contains("built-in"), "{refused}");
        assert!(map.contains_key("home.bold"), "a refused clear leaves the override");
        clear(&mut map, "home.alignRight", false).unwrap();
        clear(&mut map, "home.bold", false).unwrap();
        assert!(map.is_empty());
        clear(&mut map, "home.bold", false).unwrap();
    }

    #[test]
    fn a_bad_command_hotkeys_value_is_ignored() {
        let ui: crate::UiState = serde_json::from_str(r#"{"dark":true,"commandHotkeys":"nope"}"#).unwrap();
        assert!(ui.dark && ui.command_hotkeys.is_empty());
        let ui: crate::UiState =
            serde_json::from_str(r#"{"dark":true,"commandHotkeys":{"home.bold":"Cmd+Q","edit.copy":7,"nope":"not a chord","unknown.id":"F6","home.italic":"Ctrl+Shift+M"}}"#).unwrap();
        assert_eq!(ui.command_hotkeys.get("home.bold").map(String::as_str), Some("Cmd+Q"));
        assert_eq!(ui.command_hotkeys.len(), 1);
        assert!(ui.dark);
        let saved = serde_json::to_value(&ui).unwrap();
        assert_eq!(saved["commandHotkeys"]["home.bold"], "Cmd+Q");
        assert!(serde_json::to_value(crate::UiState::default()).unwrap().get("commandHotkeys").is_none());
    }

    #[test]
    fn shared_selection_chords_require_moving_every_owner() {
        for (chord, owners) in [
            ("Cmd+-", ["home.deleteRows", "home.deleteColumns", "home.deleteCells"]),
            ("Ctrl+Shift+=", ["home.insertRows", "home.insertColumns", "home.insertCells"]),
            ("Cmd+Plus", ["home.insertRows", "home.insertColumns", "home.insertCells"]),
        ] {
            let mut map = BTreeMap::new();
            for (owner, key) in owners.into_iter().zip(["F13", "F14", "F15"]) {
                assert!(assign(&mut map, "home.bold", chord, false).is_err(), "{chord} owned by {owner}");
                assign(&mut map, owner, key, false).unwrap();
            }
            assign(&mut map, "home.bold", chord, false).unwrap();
            for owner in owners {
                assert!(clear(&mut map, owner, false).is_err(), "{chord} stops restoring {owner}");
            }
        }
    }

    #[test]
    fn saved_conflicts_are_removed_together_but_swaps_survive() {
        let mut map = sanitize(&serde_json::json!({
            "home.bold":"Ctrl+F13","home.italic":"Cmd+F13","home.underline":"Cmd+B",
            "home.alignRight":"Cmd+U","edit.copy":"Cmd+X","edit.cut":"Cmd+C","home.alignLeft":"F14"
        }));
        let mut mac = map.clone();
        validate_saved(&mut map, false);
        assert_eq!(map.keys().map(String::as_str).collect::<Vec<_>>(), ["edit.copy", "edit.cut", "home.alignLeft"]);
        validate_saved(&mut mac, true);
        assert_eq!(mac.len(), 7);
    }

    #[test]
    fn parameterized_shortcuts_and_dialogs_identify_their_catalog_commands() {
        for (text, mac, id) in [
            ("Ctrl+Shift+5", false, "home.percent"),
            ("Ctrl+Shift+F3", false, "formulas.createFromSelection"),
            ("F3", false, "formulas.pasteName"),
            ("Cmd+Shift+R", true, "data.sort"),
            ("Ctrl+Shift+G", false, "review.workbookStatistics"),
            ("Alt+Shift+F10", false, "formulas.errorChecking"),
        ] {
            let (key, mods) = Chord::parse(text).unwrap().0.to_egui_input(platform(mac));
            let shortcut = crate::keymap::lookup(key, Some(key), mods, mac).unwrap();
            assert_eq!(crate::keymap::shortcut_command(&shortcut), Ok(id), "{text}");
            assert!(gridcraft_engine::find_command(id).is_some(), "{id}");
        }
    }

    #[test]
    fn commands_before_first_publish_use_validated_bindings() {
        let mut app = SheetApp::new(gridcraft_engine::Session::new(), crate::Services::default());
        let ctx = egui::Context::default();
        for id in ["home.bold", "home.underline"] {
            app.ui.command_hotkeys.insert(id.to_string(), "F13".to_string());
        }

        // Dropping the duplicate F13 bindings gives Bold its default shortcut back.
        let conflict = app.run("ui.assignHotkey", serde_json::json!({"command": "home.italic", "chord": "Cmd+B"})).unwrap_err();
        assert!(conflict.contains("Bold"), "{conflict}");
        app.run("ui.assignHotkey", serde_json::json!({"command": "home.italic", "chord": "F13"})).unwrap();
        publish(&ctx, &mut app);
        assert_eq!(matched(&ctx, Key::F13, None, Modifiers::NONE), Some("home.italic"));
    }

    #[test]
    fn dispatch_and_tips_follow_changes_and_clear_together() {
        let mut app = SheetApp::new(gridcraft_engine::Session::new(), crate::Services::default());
        let ctx = egui::Context::default();
        for key in [Key::F13, Key::F14] {
            assign(&mut app.ui.command_hotkeys, "home.bold", key.name(), false).unwrap();
            publish(&ctx, &mut app);
            assert_eq!(matched(&ctx, key, None, Modifiers::NONE), Some("home.bold"));
            let tips = ctx.data(|data| data.get_temp::<Arc<Shortcuts>>(shortcut_id())).unwrap();
            assert_eq!(tips.labels["Bold"], key.name());
        }
        assert_eq!(matched(&ctx, Key::F13, None, Modifiers::NONE), None);
        clear(&mut app.ui.command_hotkeys, "home.bold", false).unwrap();
        publish(&ctx, &mut app);
        assert_eq!(matched(&ctx, Key::F14, None, Modifiers::NONE), None);
        assert!(ctx.data(|data| data.get_temp::<Arc<Shortcuts>>(shortcut_id())).is_none());
    }

    #[test]
    fn only_equivalent_menu_variants_show_an_assigned_shortcut() {
        let mut map = BTreeMap::new();
        assign(&mut map, "home.underline", "F13", false).unwrap();
        let shortcut = |action, args| menu_action(action, &args).and_then(|id| current_shortcut(&map, id, false));
        assert_eq!(shortcut("home.underline", serde_json::json!({"style":"single"})).as_deref(), Some("F13"));
        assert_eq!(shortcut("home.underline", serde_json::json!({"style":"double"})), None);
        assert_eq!(shortcut("home.underline", serde_json::json!({"style":"single","on":false})), None);
        assert_eq!(shortcut("dialog:formatCells", serde_json::json!({"tab":"Alignment"})), None);
    }

    #[test]
    fn replace_and_find_menu_items_resolve_independently() {
        let mut map = BTreeMap::new();
        let replace = menu_action("dialog:find", &serde_json::json!({"replace": true})).unwrap();
        let find = menu_action("dialog:find", &serde_json::json!({})).unwrap();
        assert_eq!(current_shortcut(&map, replace, false).as_deref(), Some("Ctrl+H"));
        assign(&mut map, "edit.replace", "F13", false).unwrap();
        assert_eq!(current_shortcut(&map, replace, false).as_deref(), Some("F13"));
        assert_eq!(current_shortcut(&map, find, false).as_deref(), Some("Ctrl+F"));
        clear(&mut map, "edit.replace", false).unwrap();
        assert_eq!(current_shortcut(&map, replace, false).as_deref(), Some("Ctrl+H"));
    }

    #[test]
    fn clearing_also_checks_alternate_keymap_shortcuts() {
        let mut map = BTreeMap::new();
        assign(&mut map, "edit.find", "F13", false).unwrap();
        assign(&mut map, "home.bold", "Shift+F5", false).unwrap();
        assert!(clear(&mut map, "edit.find", false).is_err());
        assert!(map.contains_key("edit.find"));
    }

    #[test]
    fn search_shows_the_override_and_otherwise_the_builtin() {
        let mut map = BTreeMap::new();
        assert_eq!(search_shortcut(&map, "home.bold", builtin_text("home.bold", false), false).as_deref(), Some("Ctrl+B"));
        assign(&mut map, "home.bold", "F6", false).unwrap();
        assert_eq!(search_shortcut(&map, "home.bold", builtin_text("home.bold", false), false).as_deref(), Some("F6"));
        assert_eq!(current_shortcut(&map, "ui:formatCells", false).as_deref(), Some("Ctrl+1"));
    }
}
