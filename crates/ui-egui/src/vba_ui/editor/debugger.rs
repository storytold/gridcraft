//! Debugger view state stays local; execution is owned by engine commands.
use super::{Action, Draft, Json, Page, Snapshot, json};
use egui::Ui;

pub(super) fn paused(s: &Snapshot) -> bool {
    s.debug["paused"].as_bool() == Some(true)
}
pub(super) fn points(d: &Draft) -> Json {
    json!(d.breakpoints.iter().map(|(m,l)|{let o=d.breakpoint_options.get(&(m.clone(),*l));json!({"module":m,"line":l,"condition":o.map(|o|o.condition.as_str()).filter(|s|!s.trim().is_empty()),"hitCount":o.map(|o|o.hit_count).unwrap_or(1),"enabled":o.is_none_or(|o|o.enabled)})}).collect::<Vec<_>>())
}
pub(super) fn command(d: &Draft, s: &Snapshot, action: &'static str) -> Action {
    let mut p = json!({"action":action,"breakpoints":points(d),"watches":d.watches,"breakOnError":d.break_on_error});
    if action == "start" {
        p["name"] = json!(d.macro_name);
    }
    if matches!(action, "runTo" | "setNext")
        && let Some(b) = d.active()
    {
        p["module"] = json!(b.name);
        p["line"] = json!(b.position.0);
    }
    if action == "continue" && !paused(s) {
        p["action"] = json!("start");
        p["name"] = json!(d.macro_name);
        p["stopOnEntry"] = json!(false);
    }
    Action::Command("vba.debug", p)
}
fn frame<'a>(d: &Draft, s: &'a Snapshot) -> Option<&'a Json> {
    s.debug.pointer("/snapshot/frames")?.as_array()?.get(d.debug_frame)
}
pub(super) fn current(d: &Draft, s: &Snapshot, name: &str) -> Option<u32> {
    let f = frame(d, s)?;
    if !f["module"].as_str()?.eq_ignore_ascii_case(name) {
        return None;
    }
    f["line"].as_u64().and_then(|n| u32::try_from(n).ok())
}
fn navigate(d: &mut Draft, s: &Snapshot) {
    let Some(f) = frame(d, s) else {
        return;
    };
    let Some(name) = f["module"].as_str() else {
        return;
    };
    let Some(m) = d.modules.iter().find(|m| m.name.eq_ignore_ascii_case(name)) else {
        return;
    };
    let (name, kind) = (m.name.clone(), m.kind);
    let line = f["line"].as_u64().unwrap_or(1) as usize;
    let target = s.objects.iter().find(|o| o.name.eq_ignore_ascii_case(&name)).map(|o| o.target.clone());
    if let Err(error) = d.open(&name, kind, target) {
        d.record("Debug", &error);
        return;
    }
    if let Some(b) = d.active_mut() {
        b.caret = Some(line_start(&b.source, line));
    }
}
pub(super) fn line_start(source: &str, line: usize) -> usize {
    if line <= 1 {
        return 0;
    }
    source.chars().enumerate().filter(|(_, c)| *c == '\n').nth(line.saturating_sub(2)).map(|(i, _)| i + 1).unwrap_or_else(|| source.chars().count())
}
pub(super) fn sync(d: &mut Draft, s: &Snapshot) {
    d.breakpoint_options.retain(|p, _| d.breakpoints.contains(p));
    if !paused(s) {
        // Inspect/Immediate renew the RPC without advancing its sequence.
        // Keep caller selection until a different real pause arrives.
        if s.debug["debugging"] != true {
            d.last_pause = None;
        }
        return;
    }
    let sequence = s.debug.pointer("/snapshot/sequence").and_then(Json::as_u64);
    if d.last_pause != sequence {
        d.last_pause = sequence;
        d.debug_frame = 0;
        d.console = true;
        navigate(d, s);
    }
}
pub(super) fn inspector(ui: &mut Ui, d: &mut Draft, s: &Snapshot, action: &mut Option<Action>) {
    let l = s.language;
    ui.horizontal(|ui| {
        ui.strong(l.tr("Paused before statement"));
        if let Some(f) = frame(d, s) {
            ui.monospace(format!("{}.{} : {}", f["module"].as_str().unwrap_or_default(), f["procedure"].as_str().unwrap_or_default(), f["line"]));
        }
    });
    ui.columns(2, |cols| {
        cols[0].strong(l.tr("Call stack"));
        let mut selected = None;
        egui::ScrollArea::both().id_salt("vba_stack").show(&mut cols[0], |ui| {
            if let Some(frames) = s.debug.pointer("/snapshot/frames").and_then(Json::as_array) {
                for (i, f) in frames.iter().take(200).enumerate() {
                    let text =
                        format!("{}.{} : {}", f["module"].as_str().unwrap_or_default(), f["procedure"].as_str().unwrap_or_default(), f["line"]);
                    if ui.selectable_label(d.debug_frame == i, text).accessible_name(format!("Inspect VBA frame {i}")).clicked() {
                        selected = Some(i);
                    }
                }
            }
        });
        if let Some(index) = selected {
            d.debug_frame = index;
            navigate(d, s);
            *action = Some(inspect_action(d, s));
        }
        cols[1].strong(l.tr("Locals"));
        egui::ScrollArea::both().id_salt("vba_locals").show(&mut cols[1], |ui| {
            let rows = frame(d, s).and_then(|f| f["locals"].as_array());
            variables(ui, "vba_local_grid", rows.map(Vec::as_slice).unwrap_or_default(), s);
            if frame(d, s).is_some_and(|f| f["localsTruncated"] == true) {
                ui.weak(l.tr("Inspector limit reached"));
            }
            egui::CollapsingHeader::new(l.tr("Module variables")).show(ui, |ui| {
                let globals = s.debug.pointer("/snapshot/globals").and_then(Json::as_array);
                variables(ui, "vba_global_grid", globals.map(Vec::as_slice).unwrap_or_default(), s);
            });
        });
    });
}
fn variables(ui: &mut Ui, id: &str, rows: &[Json], s: &Snapshot) {
    ui.push_id(id, |ui| {
        for (i, r) in rows.iter().take(128).enumerate() {
            ui.push_id(i, |ui| value_node(ui, r, 0, s));
        }
    });
}
fn value_node(ui: &mut Ui, r: &Json, depth: usize, s: &Snapshot) {
    let name = r["name"].as_str().unwrap_or_default();
    let label = format!("{}  {} = {}", name, r["type"].as_str().unwrap_or_default(), r["value"].as_str().unwrap_or_default());
    if r["expandable"] == true && depth <= 4 {
        let header = egui::CollapsingHeader::new(egui::RichText::new(label).monospace())
            .id_salt((name, depth))
            .default_open(depth == 0 && r["children"].is_array())
            .show(ui, |ui| {
                if let Some(children) = r["children"].as_array() {
                    for (i, c) in children.iter().take(32).enumerate() {
                        ui.push_id(i, |ui| value_node(ui, c, depth + 1, s));
                    }
                }
                if r["cycle"] == true {
                    ui.weak(s.language.tr("Cyclic reference"));
                }
                if r["childrenTruncated"] == true {
                    ui.weak(s.language.tr("Inspection limit reached; watch an indexed element to inspect more."));
                }
                if let Some(error) = r["childrenError"].as_str() {
                    ui.weak(error);
                }
                if !r["children"].is_array() && r["cycle"] != true && r["childrenTruncated"] != true {
                    ui.weak(s.language.tr("Increase inspection depth to read stored children."));
                }
            });
        header.header_response.accessible_name(format!("Inspect stored {name}"));
    } else {
        ui.add(egui::Label::new(egui::RichText::new(label).monospace()).selectable(true));
    }
}

pub(super) fn shortcuts(ctx: &egui::Context, d: &mut Draft, s: &Snapshot, action: &mut Option<Action>) {
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F2)) {
        d.page = Page::Browser;
    }
    if d.page != Page::Code {
        return;
    }
    let key = ctx.input_mut(|i| {
        if i.consume_key(egui::Modifiers::NONE, egui::Key::F5) {
            Some("continue")
        } else if i.consume_key(egui::Modifiers::SHIFT, egui::Key::F8) {
            Some("next")
        } else if i.consume_key(egui::Modifiers::NONE, egui::Key::F8) {
            Some("step")
        } else if i.consume_key(egui::Modifiers::NONE, egui::Key::F9) {
            Some("breakpoint")
        } else {
            None
        }
    });
    if key == Some("breakpoint") {
        if let Some(b) = d.active()
            && (!s.busy || paused(s))
            && !b.dirty()
            && !b.conflict
            && d.modules
                .iter()
                .find(|m| m.name.eq_ignore_ascii_case(&b.name))
                .is_some_and(|m| m.executable.binary_search(&(b.position.0 as u32)).is_ok())
        {
            let point = (b.name.to_ascii_lowercase(), b.position.0 as u32);
            if !d.breakpoints.remove(&point) && d.breakpoints.len() < 256 {
                d.breakpoints.insert(point);
            }
        }
    } else if let Some(key) = key
        && (paused(s) || matches!(key, "step" | "continue") && !s.busy && s.enabled && d.saved_for_run())
    {
        *action = Some(command(d, s, if key == "step" && !s.busy { "start" } else { key }));
    }
}

fn inspect_action(d: &Draft, s: &Snapshot) -> Action {
    let frame = frame(d, s).and_then(|f| f.get("index")).cloned().unwrap_or(Json::Null);
    Action::Command("vba.debug", json!({"action":"inspect","frame":frame,"breakpoints":points(d),"watches":d.watches}))
}
pub(super) fn panel(ui: &mut Ui, d: &mut Draft, s: &Snapshot, action: &mut Option<Action>) -> bool {
    let l = s.language;
    ui.horizontal(|ui| {
        for (i, label) in [if paused(s) { "Locals" } else { "Output" }, "Watches", "Immediate", "Breakpoints"].iter().enumerate() {
            if ui.selectable_label(d.debug_panel == i, l.tr(label)).clicked() {
                d.debug_panel = i;
            }
        }
    });
    if paused(s) {
        ui.horizontal(|ui| {
            let label = ui.label(l.tr("Inspection depth"));
            let mut depth = s.debug.pointer("/snapshot/previewDepth").and_then(Json::as_u64).unwrap_or(0) as u8;
            if ui.add(egui::DragValue::new(&mut depth).range(0..=4)).labelled_by(label.id).changed() {
                let mut a = inspect_action(d, s);
                if let Action::Command(_, p) = &mut a {
                    p["previewDepth"] = json!(depth);
                }
                *action = Some(a);
            }
        });
    }
    if let Some(e) = s.debug.pointer("/snapshot/error").and_then(Json::as_str) {
        ui.weak(e);
    }
    if let Some(fault) = s.debug.pointer("/snapshot/fault").filter(|v| v.is_object()) {
        if s.debug.pointer("/snapshot/error").is_none_or(Json::is_null) {
            ui.weak(format!("{}: {}", fault["number"], fault["message"].as_str().unwrap_or_default()));
        }
        ui.horizontal(|ui| {
            if ui.button(l.tr("Retry failed statement")).clicked() {
                *action = Some(command(d, s, "retry"));
            }
            ui.weak(l.tr("Continue delivers the error to VBA; Retry executes the failed statement again."));
        });
    }
    ui.separator();
    match d.debug_panel {
        0 if paused(s) => {
            inspector(ui, d, s, action);
            true
        }
        1 => {
            watches(ui, d, s, action);
            true
        }
        2 => {
            immediate(ui, d, s, action);
            true
        }
        3 => {
            breakpoints(ui, d, s, action);
            true
        }
        _ => false,
    }
}
fn watches(ui: &mut Ui, d: &mut Draft, s: &Snapshot, action: &mut Option<Action>) {
    let l = s.language;
    let mut changed = false;
    ui.horizontal(|ui| {
        let label = ui.label(l.tr("Watch expression"));
        ui.add(egui::TextEdit::singleline(&mut d.watch_input).char_limit(1024).desired_width(280.0)).labelled_by(label.id);
        if ui
            .add_enabled((!s.busy || paused(s)) && d.watches.len() < 64 && !d.watch_input.trim().is_empty(), egui::Button::new(l.tr("Add watch")))
            .clicked()
        {
            let text = d.watch_input.trim().to_string();
            if !d.watches.contains(&text) {
                d.watches.push(text);
                changed = true;
            }
            d.watch_input.clear();
        }
    });
    ui.weak(l.tr("Watches read stored values without calling VBA properties or external objects."));
    let mut removed = None;
    egui::ScrollArea::both().id_salt("vba_watches").show(ui, |ui| {
        egui::Grid::new("vba_watch_grid").striped(true).show(ui, |ui| {
            for (i, text) in d.watches.iter().enumerate() {
                ui.monospace(text);
                let row = s
                    .debug
                    .pointer("/snapshot/watches")
                    .and_then(Json::as_array)
                    .and_then(|rows| rows.iter().find(|r| r.get("expression").and_then(Json::as_str) == Some(text)));
                if let Some(e) = row.and_then(|r| r.get("error")).and_then(Json::as_str) {
                    ui.weak(e);
                } else {
                    if let Some(result) = row.and_then(|r| r.get("result")) {
                        ui.push_id(text, |ui| value_node(ui, result, 0, s));
                    } else {
                        ui.monospace("—");
                    }
                }
                if ui.add_enabled(!s.busy || paused(s), egui::Button::new(l.tr("Remove"))).accessible_name(format!("Remove watch {i}")).clicked() {
                    removed = Some(i);
                }
                ui.end_row();
            }
        });
    });
    if let Some(i) = removed {
        d.watches.remove(i);
        changed = true;
    }
    if changed && paused(s) {
        *action = Some(inspect_action(d, s));
    }
}
fn immediate(ui: &mut Ui, d: &mut Draft, s: &Snapshot, action: &mut Option<Action>) {
    let l = s.language;
    ui.horizontal(|ui| {
        let label = ui.label(l.tr("Immediate command"));
        let input =
            ui.add_enabled(paused(s), egui::TextEdit::singleline(&mut d.immediate_input).char_limit(1024).desired_width(360.0)).labelled_by(label.id);
        let enter = input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if (ui.add_enabled(paused(s) && !d.immediate_input.trim().is_empty(), egui::Button::new(l.tr("Execute command"))).clicked() || enter)
            && !d.immediate_input.trim().is_empty()
        {
            let frame = frame(d, s).and_then(|f| f.get("index")).cloned().unwrap_or(Json::Null);
            *action = Some(Action::Command(
                "vba.debug",
                json!({"action":"immediate","source":d.immediate_input.trim(),"frame":frame,"breakpoints":points(d),"watches":d.watches}),
            ));
            d.immediate_input.clear();
        }
    });
    ui.weak(l.tr("Pause a macro to query (? expression), assign a value or call a procedure in the selected frame."));
    egui::ScrollArea::both().id_salt("vba_immediate").stick_to_bottom(true).show(ui, |ui| {
        if let Some(rows) = s.debug.get("immediate").and_then(Json::as_array) {
            for row in rows.iter().take(32) {
                ui.monospace(format!("> {}", row.get("source").and_then(Json::as_str).unwrap_or_default()));
                ui.monospace(row.pointer("/result/result/value").or_else(|| row.pointer("/result/error")).and_then(Json::as_str).unwrap_or_default());
            }
        }
        if let Some(rows) = s.debug.get("console").and_then(Json::as_array) {
            for row in rows.iter().take(32) {
                ui.monospace(row.as_str().unwrap_or_default());
            }
        }
    });
}
fn breakpoints(ui: &mut Ui, d: &mut Draft, s: &Snapshot, action: &mut Option<Action>) {
    let l = s.language;
    egui::ScrollArea::both().id_salt("vba_breakpoint_options").show(ui, |ui| {
        for point in &d.breakpoints {
            let options = d.breakpoint_options.entry(point.clone()).or_default();
            ui.push_id(point, |ui| {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut options.enabled, format!("{}:{}", point.0, point.1));
                    let label = ui.label(l.tr("Condition"));
                    ui.add(egui::TextEdit::singleline(&mut options.condition).char_limit(1024).desired_width(220.0)).labelled_by(label.id);
                    let label = ui.label(l.tr("Hit count"));
                    ui.add(egui::DragValue::new(&mut options.hit_count).range(1..=1_000_000)).labelled_by(label.id);
                });
            });
        }
        if d.breakpoints.is_empty() {
            ui.weak(l.tr("Use F9 or the source gutter to add a breakpoint."));
        }
    });
    if paused(s) && ui.button(l.tr("Apply debug settings")).clicked() {
        *action = Some(inspect_action(d, s));
    }
}

pub(super) fn can_set_next(d: &Draft, s: &Snapshot) -> bool {
    paused(s)
        && d.debug_frame == 0
        && d.active().is_some_and(|b| {
            s.debug.pointer("/snapshot/frames/0/module").and_then(Json::as_str).is_some_and(|m| m.eq_ignore_ascii_case(&b.name))
                && s.debug
                    .pointer("/snapshot/setNextLines")
                    .and_then(Json::as_array)
                    .is_some_and(|ls| ls.iter().any(|v| v.as_u64() == Some(b.position.0 as u64)))
        })
}
