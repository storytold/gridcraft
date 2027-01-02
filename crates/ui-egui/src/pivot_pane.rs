//! The PivotTable Fields task pane: shown on the right when the active cell is in a pivot
//! report. Ticking a field adds it (text → Rows, numbers → Values); each area lists its fields
//! with drag/drop and move/remove menus. Everything runs `pivot.*` commands.

use crate::controls::EditorUi as _;
use egui::{Rect, Sense, Stroke, Ui, pos2, vec2};
use serde_json::{Value as Json, json};

use crate::SheetApp;
use crate::i18n;
use crate::theme::{self, Tokens};

const VALUES_FIELD: &str = "Σ Values";

struct AreaField {
    name: String,
    source: String,
    index: usize,
    virtual_values: bool,
}

/// Keep the engine index alongside each visible item. Report-filter selections can be
/// hidden, and Σ Values has a visible slot but no entry in either axis array.
fn area_fields(info: &Json, key: &str) -> Vec<AreaField> {
    let mut fields: Vec<_> = info["pivot"][key]
        .as_array()
        .or(info[key].as_array())
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(_, f)| key != "filters" || f["report"].as_bool().unwrap_or(true))
        .filter_map(|(index, f)| {
            let source = f["field"].as_str().or(f["sourceCol"].as_str()).or(f.as_str())?;
            Some(AreaField { name: f["name"].as_str().unwrap_or(source).to_string(), source: source.to_string(), index, virtual_values: false })
        })
        .collect();
    let values_key = if info["valuesOnRows"].as_bool().unwrap_or(false) { "rows" } else { "columns" };
    if key == values_key && info["values"].as_array().is_some_and(|values| values.len() > 1) {
        let at = info["valuesPosition"].as_u64().map_or(fields.len(), |p| p as usize).min(fields.len());
        fields.insert(at, AreaField { name: VALUES_FIELD.into(), source: VALUES_FIELD.into(), index: at, virtual_values: true });
    }
    fields
}

/// Convert a visual insertion slot into an engine position. The engine stores ordinary
/// axis fields separately from Σ Values, while report filters can have hidden entries.
fn area_drop_position(info: &Json, key: &str, drag: &FieldDrag, slot: usize) -> Option<usize> {
    let items = area_fields(info, key);
    let slot = slot.min(items.len());
    if drag.virtual_values {
        if !matches!(key, "rows" | "columns") {
            return None;
        }
        let position = items[..slot].iter().filter(|item| !item.virtual_values).count();
        let old = items.iter().position(|item| item.virtual_values);
        if key == "rows" && old.is_some_and(|old| old == slot || old + 1 == slot) {
            return None;
        }
        if key == "columns" && drag.from.as_ref().is_some_and(|(from, _)| from == key) {
            return None;
        }
        return Some(position);
    }
    let is_dragged = |item: &AreaField| {
        if key == "values" {
            drag.from.as_ref().is_some_and(|(from, index)| from == key && *index == item.index)
        } else {
            !item.virtual_values && item.source.eq_ignore_ascii_case(&drag.source)
        }
    };
    // Columns keeps Σ Values last, so only Rows counts it when comparing the visible order.
    let visible = |items: &[AreaField]| items.iter().filter(|item| key == "rows" || !item.virtual_values).count();
    let shown_at = items.iter().position(is_dragged);
    // A source-list drop onto the field's own categorical area is also a reorder. One that keeps
    // the visible order must not refresh the report or touch Undo and Redo.
    if drag.from.as_ref().is_none_or(|(from, _)| from == key)
        && let Some(at) = shown_at
    {
        let (old, target) = (visible(&items[..at]), visible(&items[..slot]));
        if target == old || target == old + 1 {
            return None;
        }
    }
    let stored = info[key].as_array().map_or(&[][..], Vec::as_slice);
    let (position, removed) = if key == "filters" {
        // The engine also takes out a hidden entry of the dragged field before it inserts.
        let removed = stored.iter().position(|f| f["field"].as_str().is_some_and(|name| name.eq_ignore_ascii_case(&drag.source)));
        (items.get(slot).map_or(stored.len(), |item| item.index), removed)
    } else {
        (items[..slot].iter().filter(|item| !item.virtual_values).count(), shown_at.map(|at| items[at].index))
    };
    // Slots count the dragged entry; the engine's position counts the list after its removal.
    Some(position - usize::from(removed.is_some_and(|old| old < position)))
}

/// Preserve the visible side of Σ Values in the same engine edit as the field drop.
fn drop_values_position(info: &Json, key: &str, drag: &FieldDrag, slot: usize) -> Option<usize> {
    if key != "rows" || drag.virtual_values {
        return None;
    }
    let items = area_fields(info, key);
    let virtual_slot = items.iter().position(|item| item.virtual_values)?;
    let existing = items.iter().position(|item| !item.virtual_values && item.source.eq_ignore_ascii_case(&drag.source));
    let before = items[..virtual_slot].iter().filter(|item| !item.virtual_values).count();
    Some(before.saturating_sub(usize::from(existing.is_some_and(|i| i < virtual_slot))) + usize::from(slot <= virtual_slot))
}

/// An assigned Values field is identified by its summary caption, not its source column:
/// the same source can have several summaries with different settings.
#[derive(Clone)]
struct FieldDrag {
    context: (u64, u64, usize, String),
    field: String,
    source: String,
    from: Option<(String, usize)>,
    calculated: bool,
    virtual_values: bool,
}

fn drag_context(app: &SheetApp, pivot: &str) -> Option<(u64, u64, usize, String)> {
    let d = app.session.active()?;
    Some((d.uid, d.revision, d.wb.active_sheet.get(), pivot.to_string()))
}

/// Losing the window ends the gesture, even if focus returned before the next UI pass.
fn drag_interrupted(ctx: &egui::Context) -> bool {
    ctx.input(|i| !i.focused || i.events.iter().any(|event| matches!(event, egui::Event::WindowFocused(false))))
}

fn field_source(
    response: &egui::Response,
    context: &(u64, u64, usize, String),
    field: &str,
    source: &str,
    from: Option<(&str, usize)>,
    calculated: bool,
    virtual_values: bool,
) {
    if drag_interrupted(&response.ctx) {
        return;
    }
    response.dnd_set_drag_payload(FieldDrag {
        context: context.clone(),
        field: field.to_string(),
        source: source.to_string(),
        from: from.map(|(a, i)| (a.to_string(), i)),
        calculated,
        virtual_values,
    });
}

fn scroll_drag_edge(ui: &Ui) {
    if egui::DragAndDrop::has_payload_of_type::<FieldDrag>(ui.ctx())
        && ui.input(|i| i.pointer.primary_down())
        && let Some(pointer) = ui.ctx().pointer_interact_pos()
        && ui.clip_rect().contains(pointer)
    {
        let rect = ui.clip_rect();
        let direction = if pointer.y < rect.top() + 16.0 {
            -1.0
        } else if pointer.y > rect.bottom() - 16.0 {
            1.0
        } else {
            0.0
        };
        let delta = ui.input(|i| i.stable_dt.min(0.1)) * 180.0 * direction;
        if delta != 0.0 {
            // Request the movement from inside the scroll area; egui now keeps
            // its scroll offset private and applies deltas at the end of show().
            ui.scroll_with_delta(vec2(0.0, -delta));
            ui.ctx().request_repaint();
        }
    }
}
/// Whether the active cell is inside a pivot report (so the pane should show).
pub fn active_pivot(app: &SheetApp) -> Option<String> {
    let d = app.session.active()?;
    let sh = d.wb.active()?;
    let a = d.selection.active;
    sh.pivots.iter().find(|p| p.last_range.is_some_and(|r| r.contains(a)) || p.anchor == a).map(|p| p.name.clone())
}

/// Draw the field list and its drag targets, menus and report controls through pivot commands.
pub fn show(app: &mut SheetApp, ui: &mut Ui) {
    if app.session.field_list_hidden {
        if egui::DragAndDrop::has_payload_of_type::<FieldDrag>(ui.ctx()) {
            egui::DragAndDrop::clear_payload(ui.ctx());
        }
        return;
    }
    let Some(name) = active_pivot(app) else {
        if egui::DragAndDrop::has_payload_of_type::<FieldDrag>(ui.ctx()) {
            egui::DragAndDrop::clear_payload(ui.ctx());
        }
        return;
    };
    let Some(context) = drag_context(app, &name) else { return };
    if let Some(drag) = egui::DragAndDrop::payload::<FieldDrag>(ui.ctx())
        && (drag.context != context || drag_interrupted(ui.ctx()))
    {
        egui::DragAndDrop::clear_payload(ui.ctx());
    }
    let t = Tokens::get(ui.ctx());
    let lang = i18n::current(ui.ctx());
    let Some(key) = app.session.active().map(|d| (d.uid, d.revision, name.clone())) else { return };
    if app.grid.pivot_fields.as_ref().is_none_or(|(cached, _)| *cached != key) {
        let info = match app.session.run("pivot.fields", json!({"pivot": name})) {
            Ok(v) => v,
            Err(_) => return,
        };
        app.grid.pivot_fields = Some((key, info));
    }
    let Some((_, info)) = app.grid.pivot_fields.clone() else { return };
    let mut drop = None;
    let pane = egui::Panel::right("pivot_pane").default_size(280.0).resizable(true).frame(egui::Frame::NONE.fill(t.ribbon).inner_margin(10)).show(
        ui,
        |ui| {
            ui.horizontal(|ui| {
                ui.caption(egui::RichText::new(lang.tr("PivotTable Fields")).font(theme::ui_bold(15.0)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // The pane closes from its corner; Field List (right-click, or PivotTable Analyze) shows it again.
                    let close = crate::widgets::icon_button(ui, crate::icons::Icon::Close, t.text_dim, "Close", vec2(22.0, 22.0));
                    close.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, lang.tr("Close")));
                    if close.clicked() {
                        app.run_or_alert("pivot.fieldList", json!({"on": false}));
                    }
                });
            });
            ui.caption(egui::RichText::new(lang.tr("Choose fields to add to report:")).small().color(t.text_dim));
            ui.add_space(4.0);
            let fields = info["fields"].as_array().cloned().unwrap_or_default();
            // Reserve the four area boxes and footer before allocating the source list.
            let source_height = (ui.available_height() - 280.0).clamp(32.0, 220.0);
            egui::ScrollArea::vertical().min_scrolled_height(0.0).max_height(source_height).auto_shrink([false, true]).id_salt("pv_fields").show(
                ui,
                |ui| {
                    for f in &fields {
                        let fname = f["name"].as_str().unwrap_or("").to_string();
                        let areas: Vec<String> =
                            f["areas"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
                        let mut on = !areas.is_empty();
                        let numeric = f["numeric"].as_bool().unwrap_or(false);
                        let r = ui.push_id(&fname, |ui| ui.check(&mut on, egui::RichText::new(&fname).font(theme::ui_font(13.0)))).inner;
                        // Keep the checkbox's changed flag; `interact` returns a new response.
                        field_source(
                            &r.interact(Sense::click_and_drag()),
                            &context,
                            &fname,
                            &fname,
                            None,
                            f["calculated"].as_bool().unwrap_or(false),
                            false,
                        );
                        if r.changed() {
                            let res = if on {
                                app.run("pivot.addField", json!({"pivot": name, "field": fname, "area": if numeric { "values" } else { "rows" }}))
                            } else {
                                app.run("pivot.removeField", json!({"pivot": name, "field": fname}))
                            };
                            if let Err(e) = res {
                                app.message = Some(("PivotTable".into(), crate::clean_error(&e)));
                            }
                        }
                        let samples: Vec<String> =
                            f["samples"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
                        r.on_hover_text(samples.join(", "));
                    }
                },
            );
            ui.rule();
            ui.caption(egui::RichText::new(lang.tr("Use a field's menu to move it between areas:")).small().color(t.text_dim));
            let area_height = ((ui.available_height() - 110.0) * 0.5).clamp(48.0, 140.0);
            ui.columns(2, |cols| {
                for (i, (key, label)) in [("filters", "Filters"), ("columns", "Columns"), ("rows", "Rows"), ("values", "Values")].iter().enumerate() {
                    let ui = &mut cols[i % 2];
                    ui.caption(egui::RichText::new(lang.tr(label)).strong());
                    let mut items = Vec::<Rect>::new();
                    let frame = egui::Frame::NONE.fill(t.window).corner_radius(4.0).inner_margin(4.0).show(ui, |ui| {
                        ui.set_min_size(vec2(ui.available_width(), area_height.min(60.0)));
                        egui::ScrollArea::vertical().id_salt(("pv_area", key)).min_scrolled_height(0.0).max_height(area_height).show(ui, |ui| {
                            for f in area_fields(&info, key) {
                                let b = ui.add(
                                    egui::Button::new(egui::RichText::new(format!("{} ▾", f.name)).font(theme::ui_font(12.0)))
                                        .fill(t.ribbon)
                                        .sense(Sense::click_and_drag())
                                        .min_size(vec2(ui.available_width(), 20.0)),
                                );
                                items.push(b.rect);
                                let calculated = fields.iter().any(|source| {
                                    source["name"].as_str() == Some(f.source.as_str()) && source["calculated"].as_bool().unwrap_or(false)
                                });
                                field_source(&b, &context, &f.name, &f.source, Some((key, f.index)), calculated, f.virtual_values);
                                egui::Popup::menu(&b).show(|ui| {
                                    for (to, l) in [
                                        ("rows", "Move to Row Labels"),
                                        ("columns", "Move to Column Labels"),
                                        ("filters", "Move to Report Filter"),
                                        ("values", "Move to Values"),
                                    ] {
                                        if to != *key && (!f.virtual_values || matches!(to, "rows" | "columns")) && ui.action(lang.tr(l)).clicked() {
                                            app.run_or_alert("pivot.moveField", json!({"pivot": name, "field": f.name, "from": key, "to": to}));
                                        }
                                    }
                                    if f.virtual_values {
                                        return;
                                    }
                                    if *key == "values" {
                                        ui.rule();
                                        for (func, l) in [
                                            ("sum", "Summarize by Sum"),
                                            ("count", "Summarize by Count"),
                                            ("distinctCount", "Summarize by Distinct Count"),
                                            ("average", "Summarize by Average"),
                                            ("max", "Summarize by Max"),
                                            ("min", "Summarize by Min"),
                                        ] {
                                            if calculated && func == "distinctCount" {
                                                continue;
                                            }
                                            if ui.action(lang.tr(l)).clicked() {
                                                app.run_or_alert("pivot.valueSettings", json!({"pivot": name, "field": f.name, "func": func}));
                                            }
                                        }
                                        for (sa, l) in [
                                            ("normal", "Show as No Calculation"),
                                            ("percentOfGrandTotal", "Show as % of Grand Total"),
                                            ("runningTotal", "Show as Running Total"),
                                            ("rank", "Show as Rank"),
                                        ] {
                                            if ui.action(lang.tr(l)).clicked() {
                                                app.run_or_alert("pivot.valueSettings", json!({"pivot": name, "field": f.name, "showAs": sa}));
                                            }
                                        }
                                    } else {
                                        ui.rule();
                                        for (o, l) in [("asc", "Sort A to Z"), ("desc", "Sort Z to A")] {
                                            if ui.action(lang.tr(l)).clicked() {
                                                app.run_or_alert("pivot.sort", json!({"pivot": name, "field": f.name, "order": o}));
                                            }
                                        }
                                        for (g, l) in [
                                            ("years", "Group by Years"),
                                            ("quarters", "Group by Quarters"),
                                            ("months", "Group by Months"),
                                            ("none", "Ungroup"),
                                        ] {
                                            if ui.action(lang.tr(l)).clicked() {
                                                app.run_or_alert("pivot.group", json!({"pivot": name, "field": f.name, "by": g}));
                                            }
                                        }
                                    }
                                    ui.rule();
                                    if ui.action(lang.tr("Remove Field")).clicked() {
                                        app.run_or_alert("pivot.removeField", json!({"pivot": name, "field": f.name, "area": key}));
                                    }
                                });
                            }
                            scroll_drag_edge(ui);
                        });
                    });
                    if let Some(drag) = egui::DragAndDrop::payload::<FieldDrag>(ui.ctx())
                        && drag.context == context
                        && (!drag.calculated || *key == "values")
                        && (!drag.virtual_values || matches!(*key, "rows" | "columns"))
                        && let Some(pointer) = ui.ctx().pointer_interact_pos()
                        && frame.response.rect.intersect(ui.clip_rect()).contains(pointer)
                    {
                        let slot = items.iter().take_while(|r| pointer.y > r.center().y).count();
                        let marker_y = items
                            .get(slot)
                            .map(|r| r.top() - 2.0)
                            .or_else(|| items.last().map(|r| r.bottom() + 2.0))
                            .unwrap_or(frame.response.rect.top() + 5.0);
                        let rect = frame.response.rect.shrink(4.0);
                        let y = marker_y.clamp(rect.top(), rect.bottom());
                        ui.painter().line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], Stroke::new(2.0, t.accent));
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                        if ui.input(|i| i.pointer.primary_released()) {
                            let position = area_drop_position(&info, key, &drag, slot);
                            let values_position = drop_values_position(&info, key, &drag, slot);
                            drop = Some((drag, *key, position, values_position));
                        }
                    }
                }
            });
            ui.rule();
            ui.horizontal(|ui| {
                if ui.action(lang.tr("Refresh")).clicked() {
                    app.run_or_alert("pivot.refresh", json!({"pivot": name}));
                }
                if ui.action(lang.tr("Calculated Field…")).clicked() {
                    app.run_or_alert("pivot.calculatedField", json!({"pivot": name}));
                }
                crate::controls::Picker::new("pv_layout")
                    .selected_text(lang.tr("Report Layout"))
                    .show_ui(ui, |ui| {
                        for (l, v) in [("Compact", "compact"), ("Outline", "outline"), ("Tabular", "tabular")] {
                            if ui.action(lang.tr(l)).clicked() {
                                app.run_or_alert("pivot.layout", json!({"pivot": name, "layout": v}));
                            }
                        }
                    })
                    .response
                    .accessible_name(lang.tr("Report Layout"));
            });
            let _: Option<Json> = None;
        },
    );
    if let Some(drag) = egui::DragAndDrop::payload::<FieldDrag>(ui.ctx()) {
        if drag.context != context || drag_context(app, &name).as_ref() != Some(&context) {
            egui::DragAndDrop::clear_payload(ui.ctx());
            return;
        }
        if ui.input(|i| i.pointer.primary_released()) {
            if let Some((drag, to, position, values_position)) = drop {
                if let Some(position) = position {
                    let (command, mut params) = if let Some((from, _)) = &drag.from {
                        ("pivot.moveField", json!({"pivot":name,"field":drag.field,"from":from,"to":to,"position":position}))
                    } else {
                        ("pivot.addField", json!({"pivot":name,"field":drag.field,"area":to,"position":position}))
                    };
                    if let Some(values_position) = values_position {
                        params["valuesPosition"] = json!(values_position);
                    }
                    app.run_or_alert(command, params);
                }
            } else if let Some(pointer) = ui.ctx().pointer_interact_pos()
                && !pane.response.rect.contains(pointer)
                && let Some((from, _)) = &drag.from
                && !drag.virtual_values
            {
                app.run_or_alert("pivot.removeField", json!({"pivot":name,"field":drag.field,"area":from}));
            }
            egui::DragAndDrop::clear_payload(ui.ctx());
        } else if let Some(pointer) = ui.ctx().pointer_interact_pos() {
            egui::Area::new(egui::Id::unique("pivot_drag_label"))
                .order(egui::Order::Tooltip)
                .fixed_pos(pointer + vec2(12.0, 12.0))
                .interactable(false)
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_min_width(140.0);
                        ui.caption(&drag.field);
                    });
                });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drag(field: &str, source: &str, from: Option<(&str, usize)>, virtual_values: bool) -> FieldDrag {
        FieldDrag {
            context: (0, 0, 0, String::new()),
            field: field.into(),
            source: source.into(),
            from: from.map(|(area, index)| (area.into(), index)),
            calculated: false,
            virtual_values,
        }
    }

    #[test]
    fn virtual_field_and_duplicate_summaries_keep_their_positions() {
        let info = json!({
            "rows": [{"field":"Region"}, {"field":"Product"}],
            "columns": [],
            "values": [
                {"field":"Sales","name":"Sum of Sales"},
                {"field":"Sales","name":"Average of Sales"}
            ],
            "filters": [],
            "valuesOnRows": true,
            "valuesPosition": 1
        });
        let rows = area_fields(&info, "rows");
        assert_eq!(rows.iter().map(|field| field.name.as_str()).collect::<Vec<_>>(), ["Region", VALUES_FIELD, "Product"]);
        assert_eq!(rows.iter().map(|field| field.index).collect::<Vec<_>>(), [0, 1, 1]);
        let values = area_fields(&info, "values");
        assert_eq!(values.iter().map(|field| field.index).collect::<Vec<_>>(), [0, 1]);
        assert_eq!(area_drop_position(&info, "rows", &drag(VALUES_FIELD, VALUES_FIELD, Some(("rows", 1)), true), 0), Some(0));
        assert_eq!(area_drop_position(&info, "values", &drag(VALUES_FIELD, VALUES_FIELD, Some(("rows", 1)), true), 0), None);
        assert_eq!(area_drop_position(&info, "values", &drag("Average of Sales", "Sales", Some(("values", 1)), false), 0), Some(0));
    }

    #[test]
    fn hidden_report_filter_does_not_change_the_underlying_index() {
        let info = json!({
            "filters": [
                {"field":"Region","report":false},
                {"field":"Product","report":true},
                {"field":"Units","report":true}
            ],
            "values": [],
            "rows": [],
            "columns": []
        });
        let filters = area_fields(&info, "filters");
        assert_eq!(filters.iter().map(|field| field.index).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(area_drop_position(&info, "filters", &drag("Units", "Units", Some(("filters", 2)), false), 0), Some(1));
    }
}
