//! Right-hand task panes: Comments, Watch Window, Selection Pane, Format Chart.

use egui::{Color32, Ui, vec2};
use serde_json::{Value as Json, json};

use gridcraft_engine::model::{
    Bevel3d, CAMERA_PRESETS_3D, LIGHT_DIRECTIONS_3D, LIGHT_RIGS_3D, MATERIALS_3D, ObjKind, ObjRef, Rotation3d, Shape3d, ShapeKind,
};

use crate::SheetApp;
use crate::theme::{self, Tokens};

/// The workbook, sheet, shape and UI window a 3-D draft belongs to.
type DraftTarget = (u64, u64, u64, u32);

/// The 3-D draft key for one field of one shape, scoped so a same-id shape in another workbook or
/// sheet, or a closed-and-reopened pane, can never restore another object's uncommitted value.
fn wordart_draft(tag: &str, target: DraftTarget, side: Option<&str>) -> egui::Id {
    match side {
        Some(side) => egui::Id::unique((tag, target, side)),
        None => egui::Id::unique((tag, target)),
    }
}

/// The id holding the value the draft was based on, so an external update invalidates stale drafts.
fn draft_base(id: egui::Id) -> egui::Id {
    id.with("stored_base")
}

/// The id holding a drag's Escape cancellation until the interaction ends.
fn draft_cancel(id: egui::Id) -> egui::Id {
    id.with("drag_cancelled")
}

/// Whether the interaction end was cancelled: Escape on the release frame, or recorded during an
/// earlier frame of the same drag. Clears the recorded flag for the next edit.
fn take_drag_cancel(ui: &mut Ui, draft: egui::Id, escape: bool) -> bool {
    ui.data_mut(|d| d.remove_temp::<bool>(draft_cancel(draft))).unwrap_or(false) || escape
}

/// Drops a bevel side's width and height drafts without touching the other side.
fn clear_bevel_drafts(ui: &mut Ui, target: DraftTarget, side: &'static str) {
    ui.data_mut(|d| {
        for tag in ["wordart_3d_bevel_w", "wordart_3d_bevel_h"] {
            let id = wordart_draft(tag, target, Some(side));
            d.remove::<f32>(id);
            d.remove::<f32>(draft_base(id));
            d.remove_temp::<bool>(draft_cancel(id));
        }
    });
}

/// Drops every 3-D draft field for `target`.
fn clear_wordart_drafts(ui: &mut Ui, target: DraftTarget) {
    for side in ["top", "bottom"] {
        clear_bevel_drafts(ui, target, side);
    }
    ui.data_mut(|d| {
        let depth = wordart_draft("wordart_3d_depth", target, None);
        d.remove::<f32>(depth);
        d.remove::<f32>(draft_base(depth));
        d.remove_temp::<bool>(draft_cancel(depth));
        for key in ["wordart_3d_rx", "wordart_3d_ry", "wordart_3d_rz"] {
            let id = wordart_draft(key, target, None);
            d.remove::<i32>(id);
            d.remove::<f32>(draft_base(id));
            d.remove_temp::<bool>(draft_cancel(id));
        }
    });
}

/// The selected shape's draft target while the Format Shape pane shows 3-D controls for it.
fn selected_wordart_target(app: &SheetApp, pane: Option<&str>) -> Option<DraftTarget> {
    if pane != Some("formatChart") {
        return None;
    }
    let object = app.selected_object.filter(|o| o.kind == ObjKind::Shape)?;
    let doc = app.session.active()?;
    let sheet = doc.wb.active()?;
    let shape = sheet.shapes.iter().find(|s| s.id == object.id)?;
    matches!(shape.kind, ShapeKind::WordArt | ShapeKind::TextBox).then_some((app.ui_window().unwrap_or(0), doc.uid, sheet.uid.get(), object.id))
}

/// Clears in-progress 3-D drafts whenever the pane, workbook, sheet or selected shape changes, so
/// an uncommitted value only survives while its own field stays on screen.
fn sync_wordart_drafts(app: &SheetApp, ui: &mut Ui, pane: Option<&str>) {
    let current = selected_wordart_target(app, pane);
    let slot = egui::Id::unique(("wordart_3d_target", app.ui_window().unwrap_or(0)));
    let previous = ui.data_mut(|d| d.get_temp::<DraftTarget>(slot));
    if previous == current {
        return;
    }
    if let Some(previous) = previous {
        clear_wordart_drafts(ui, previous);
    }
    if let Some(current) = current {
        clear_wordart_drafts(ui, current);
    }
    ui.data_mut(|d| match current {
        Some(target) => {
            d.insert_temp(slot, target);
        }
        None => {
            d.remove::<DraftTarget>(slot);
        }
    });
}

pub fn show(app: &mut SheetApp, ui: &mut Ui) {
    // The Comments pane is engine state (`review.showComments`, so agents can drive it); the other
    // panes are UI state. One pane shows at a time: opening another one closes Comments.
    if app.grid.pane.as_deref() == Some("comments") {
        app.grid.pane = None;
        app.run_or_alert("review.showComments", json!({"on": true}));
    } else if app.grid.pane.is_some() && app.session.comments_pane {
        app.run_or_alert("review.showComments", json!({"on": false}));
    }
    let pane = app.grid.pane.clone().or_else(|| app.session.comments_pane.then(|| "comments".to_string()));
    sync_wordart_drafts(app, ui, pane.as_deref());
    let Some(pane) = pane else { return };
    let t = Tokens::get(ui.ctx());
    let lang = crate::i18n::current(ui.ctx());
    // Capped at half the window so a pane can never cover the sheet, whatever its content asks for.
    let max = (ui.available_width() / 2.0).max(300.0);
    let panel = egui::Panel::right("task_pane").default_size(300.0).max_size(max).resizable(true);
    panel.frame(egui::Frame::NONE.fill(t.ribbon).inner_margin(10)).show(ui, |ui| {
        ui.horizontal(|ui| {
            let title = match pane.as_str() {
                "comments" => lang.tr("Comments"),
                "watch" => lang.tr("Watch Window"),
                "selection" => lang.tr("Selection"),
                "formatChart" if app.selected_object.is_some_and(|o| o.kind == ObjKind::Shape) => lang.tr("Format Shape"),
                "formatChart" => lang.tr("Format Chart Area"),
                _ => "",
            };
            ui.label(egui::RichText::new(title).font(theme::ui_bold(15.0)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::widgets::icon_button(ui, crate::icons::Icon::Close, t.text_dim, "Close", vec2(22.0, 22.0)).clicked() {
                    if pane == "comments" {
                        app.run_or_alert("review.showComments", json!({"on": false}));
                    }
                    app.grid.pane = None;
                }
            });
        });
        ui.separator();
        let take_focus = ui.data_mut(|d| d.remove_temp::<bool>(egui::Id::unique(("pane_focus", app.ui_window().unwrap_or(0))))).unwrap_or(false);
        egui::ScrollArea::vertical().show(ui, |ui| {
            if take_focus {
                let focus = ui.allocate_response(egui::Vec2::ZERO, egui::Sense::focusable_noninteractive());
                focus.request_focus();
            }
            match pane.as_str() {
                "comments" => comments(app, ui),
                "watch" => watch(app, ui),
                "selection" => selection(app, ui),
                "formatChart" => format_chart(app, ui),
                _ => {}
            }
        });
    });
}

/// Lists comments and replies, links each to its cell, and runs delete/resolve/reopen/reply commands.
fn comments(app: &mut SheetApp, ui: &mut Ui) {
    let Some(d) = app.session.active() else { return };
    let Some(sh) = d.wb.active() else { return };
    let sheet_key = (d.uid, sh.uid.get());
    let list: Vec<(String, gridcraft_engine::model::Comment)> = sh.comments.iter().map(|(c, m)| (c.a1(), m.clone())).collect();
    if list.is_empty() {
        ui.label(egui::RichText::new("No comments on this sheet yet. Select a cell and choose New Comment.").italics());
    }
    let t = crate::theme::Tokens::get(ui.ctx());
    for (cell, c) in list {
        egui::Frame::NONE
            .fill(if c.resolved { t.window } else { t.menu_bg })
            .corner_radius(6.0)
            .inner_margin(8.0)
            .stroke(egui::Stroke::new(1.0, t.separator))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let mut show_thread = |ui: &mut Ui, author: &str, text: &str, replies: &[(String, String)], resolved: bool| {
                    ui.horizontal_wrapped(|ui| {
                        if ui.link(egui::RichText::new(&cell).strong()).clicked() {
                            let _ = app.run("selection.set", json!({"cell": cell}));
                            app.grid.ensure_visible = true;
                        }
                        ui.label(egui::RichText::new(author).color(t.text_dim));
                        if resolved {
                            ui.label(egui::RichText::new("Resolved").small().color(t.accent));
                        }
                    });
                    ui.label(text);
                    for (a, txt) in replies {
                        ui.label(egui::RichText::new(format!("↳ {a}: {txt}")).color(t.text));
                    }
                };
                for thread in &c.other_threads {
                    show_thread(ui, &thread.author, &thread.text, &thread.replies, thread.resolved);
                    ui.separator();
                }
                show_thread(ui, &c.author, &c.text, &c.replies, c.resolved);
                let key = egui::Id::unique(("comment_reply", sheet_key, &cell));
                let uid = c.uid.get();
                let mut draft = ui
                    .ctx()
                    .data(|m| m.get_temp::<(u64, String)>(key))
                    .filter(|(thread, _)| *thread == uid)
                    .map(|(_, text)| text)
                    .unwrap_or_default();
                // Buttons first, right to left, so the reply field gets exactly the width they leave:
                // a field sized by a guess wider than the row pushes the resizable pane wider every frame.
                ui.horizontal(|ui| {
                    // Promoting a thread changes the number of widgets above this row. Keep
                    // focus on the same controls when the card stays at the same cell.
                    let id = ui.make_persistent_id(("thread-controls", sheet_key, &cell));
                    let row = egui::UiBuilder::new().scope_id(id).layout(egui::Layout::right_to_left(egui::Align::Center));
                    ui.scope_builder(row, |ui| {
                        let delete = ui.small_button("Delete").clicked();
                        if ui.small_button(if c.resolved { "Reopen" } else { "Resolve" }).clicked() {
                            app.run_or_alert("review.resolveComment", json!({"cell": cell, "resolved": !c.resolved}));
                        }
                        let send = ui.small_button("Send").clicked();
                        let r = ui.add(egui::TextEdit::singleline(&mut draft).hint_text("Reply…").desired_width(ui.available_width()));
                        if delete {
                            match app.run("review.deleteComment", json!({"cell": cell, "primaryOnly": true})) {
                                // An earlier thread may now be primary at the same cell.
                                Ok(_) => draft.clear(),
                                Err(error) => app.alert(error),
                            }
                        } else if (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) || send) && !draft.is_empty() {
                            app.run_or_alert("review.replyComment", json!({"cell": cell, "text": draft}));
                            draft.clear();
                        }
                    });
                });
                ui.ctx().data_mut(|m| {
                    if draft.is_empty() {
                        m.remove::<(u64, String)>(key);
                    } else {
                        m.insert_temp(key, (uid, draft));
                    }
                });
            });
        ui.add_space(6.0);
    }
}

/// Adds the active cell, lists watch values and formulas, and removes watched entries.
fn watch(app: &mut SheetApp, ui: &mut Ui) {
    if ui.button("Add Watch (active cell)").clicked()
        && let Some(d) = app.session.active()
        && let Some(sh) = d.wb.active()
    {
        let r = format!("{}!{}", gridcraft_engine::formula::quote_sheet(&sh.name), d.selection.active.a1());
        let _ = app.session.run("formulas.watchWindow", json!({"add": r}));
    }
    let list = app.session.run("formulas.watchWindow", json!({})).unwrap_or(Json::Null);
    egui::Grid::new("watch_grid").striped(true).num_columns(4).show(ui, |ui| {
        ui.strong("Cell");
        ui.strong("Value");
        ui.strong("Formula");
        ui.label("");
        ui.end_row();
        for w in list.as_array().cloned().unwrap_or_default() {
            let cell = w["cell"].as_str().unwrap_or("").to_string();
            ui.label(&cell);
            ui.label(w["value"].as_str().unwrap_or(""));
            ui.label(w["formula"].as_str().unwrap_or(""));
            if crate::widgets::icon_button(ui, crate::icons::Icon::Close, Tokens::get(ui.ctx()).text_dim, "Delete", vec2(18.0, 18.0)).clicked() {
                let _ = app.session.run("formulas.watchWindow", json!({"remove": cell}));
            }
            ui.end_row();
        }
    });
}

/// Lists the sheet's objects and dispatches select, bring-forward, send-backward and delete.
fn selection(app: &mut SheetApp, ui: &mut Ui) {
    let list = app.session.run("arrange.selectionPane", json!({})).unwrap_or(Json::Null);
    let items = list.as_array().cloned().unwrap_or_default();
    if items.is_empty() {
        ui.label(egui::RichText::new("There are no shapes, pictures or charts on this sheet.").italics());
    }
    for it in items.iter().rev() {
        let kind = it["kind"].as_str().unwrap_or("").to_string();
        let id = it["id"].as_u64().unwrap_or(0) as u32;
        let obj = ObjKind::parse(&kind).map(|k| ObjRef::new(k, id));
        ui.horizontal(|ui| {
            let sel = obj.is_some() && app.selected_object == obj;
            if ui.selectable_label(sel, it["name"].as_str().unwrap_or("")).clicked() {
                app.selected_object = obj;
            }
            if ui.small_button("▲").on_hover_text("Bring Forward").clicked() {
                app.run_or_alert("arrange.bringForward", json!({"kind": kind, "id": id}));
            }
            if ui.small_button("▼").on_hover_text("Send Backward").clicked() {
                app.run_or_alert("arrange.sendBackward", json!({"kind": kind, "id": id}));
            }
            if crate::widgets::icon_button(ui, crate::icons::Icon::Close, Tokens::get(ui.ctx()).text_dim, "Delete", vec2(18.0, 18.0)).clicked() {
                app.run_or_alert("object.delete", json!({"kind": kind, "id": id}));
            }
        });
    }
}

/// Draws the chart format pane: a selected WordArt/text shape's 3-D format, else title, type,
/// legend, elements/axis titles, series colors, palettes/layouts and size.
fn format_chart(app: &mut SheetApp, ui: &mut Ui) {
    let lang = crate::i18n::current(ui.ctx());
    let selected = app.selected_object.filter(|o| o.kind == ObjKind::Shape).and_then(|o| {
        let doc = app.session.active()?;
        let sheet = doc.wb.active()?;
        let shape = sheet.shapes.iter().find(|s| s.id == o.id)?.clone();
        Some((doc.uid, sheet.uid.get(), shape))
    });
    if let Some((doc_uid, sheet_uid, shape)) = selected {
        if matches!(shape.kind, ShapeKind::WordArt | ShapeKind::TextBox) {
            let target = (app.ui_window().unwrap_or(0), doc_uid, sheet_uid, shape.id);
            wordart_format_controls(app, ui, &shape, target);
            return;
        }
        // Another shape kind: say so instead of falling through to the chart's prompt.
        ui.label(egui::RichText::new(lang.tr("3-D and text formatting isn't available for this shape type.")).italics());
        return;
    }
    let Some(id) = app.selected_chart() else {
        ui.label(egui::RichText::new("Select a chart to format it.").italics());
        return;
    };
    let Some(chart) = app.session.active().and_then(|d| d.wb.active().and_then(|s| s.charts.iter().find(|c| c.id == id).cloned())) else {
        ui.label("The chart no longer exists.");
        return;
    };
    let theme = app.session.active().map(|d| d.wb.theme.clone()).unwrap_or_default();
    let lang = crate::i18n::current(ui.ctx());
    ui.collapsing("Chart Title", |ui| {
        let field = egui::Id::unique(("gridcraft.chart_title", id));
        if let Some(title) = crate::widgets::committed_text(ui, field, chart.title.as_deref().unwrap_or(""), None) {
            app.run_or_alert("chart.set", json!({"chart": id, "title": title}));
        }
    });
    ui.collapsing("Chart Type", |ui| {
        ui.horizontal_wrapped(|ui| {
            for (l, k, s) in [
                ("Column", "column", ""),
                ("Stacked Column", "column", "stacked"),
                ("100% Stacked Column", "column", "stacked100"),
                ("Bar", "bar", ""),
                ("Stacked Bar", "bar", "stacked"),
                ("100% Stacked Bar", "bar", "stacked100"),
                ("Line", "line", "markers"),
                ("Stacked Line", "line", "stacked"),
                ("100% Stacked Line", "line", "stacked100"),
                ("100% Stacked Line with Markers", "line", "stacked100Markers"),
                ("Area", "area", ""),
                ("Stacked Area", "area", "stacked"),
                ("100% Stacked Area", "area", "stacked100"),
                ("Pie", "pie", ""),
                ("Doughnut", "doughnut", ""),
                ("Scatter", "scatter", ""),
                ("Radar", "radar", ""),
                ("Pareto", "pareto", ""),
            ] {
                let cur = chart.kind == gridcraft_engine::cmd::insert::chart_kind(k, s);
                if ui.selectable_label(cur, l).clicked() {
                    app.run_or_alert("chart.set", json!({"chart": id, "type": k, "subtype": s}));
                }
            }
        });
        if matches!(chart.kind, gridcraft_chart::ChartKind::Pie | gridcraft_chart::ChartKind::Doughnut) {
            let draft = egui::Id::unique(("gridcraft.chart_first_slice_draft", id));
            let current = u32::from(chart.first_slice_angle);
            if let Some(angle) = chart_slider(ui, draft, current, 0..=359, lang.tr("First slice angle")) {
                app.run_or_alert("chart.set", json!({"chart": id, "firstSliceAngle": angle}));
            }
        }
        if chart.kind == gridcraft_chart::ChartKind::Doughnut {
            let draft = egui::Id::unique(("gridcraft.chart_hole_size_draft", id));
            let current = u32::from(chart.hole_size);
            if let Some(hole) = chart_slider(ui, draft, current, 10..=90, lang.tr("Doughnut hole size")) {
                app.run_or_alert("chart.set", json!({"chart": id, "holeSize": hole}));
            }
        }
    });
    ui.collapsing("Legend", |ui| {
        ui.horizontal(|ui| {
            for (l, v) in [("None", "none"), ("Bottom", "bottom"), ("Top", "top"), ("Left", "left"), ("Right", "right")] {
                let cur = format!("{:?}", chart.legend).eq_ignore_ascii_case(v);
                if ui.selectable_label(cur, l).clicked() {
                    app.run_or_alert("chart.set", json!({"chart": id, "legend": v}));
                }
            }
        });
    });
    ui.collapsing("Elements", |ui| {
        let mut dl = chart.data_labels;
        if ui.checkbox(&mut dl, "Data Labels").changed() {
            app.run_or_alert("chart.set", json!({"chart": id, "dataLabels": dl}));
        }
        let mut gl = chart.gridlines;
        if ui.checkbox(&mut gl, "Gridlines").changed() {
            app.run_or_alert("chart.set", json!({"chart": id, "gridlines": gl}));
        }
        ui.horizontal(|ui| {
            ui.label("Horizontal axis title:");
            let field = egui::Id::unique(("gridcraft.chart_x_title", id));
            if let Some(xt) = crate::widgets::committed_text(ui, field, chart.x_title.as_deref().unwrap_or(""), None) {
                app.run_or_alert("chart.set", json!({"chart": id, "xTitle": if xt.is_empty() { Json::Null } else { json!(xt) }}));
            }
        });
        ui.horizontal(|ui| {
            ui.label("Vertical axis title:");
            let field = egui::Id::unique(("gridcraft.chart_y_title", id));
            if let Some(yt) = crate::widgets::committed_text(ui, field, chart.y_title.as_deref().unwrap_or(""), None) {
                app.run_or_alert("chart.set", json!({"chart": id, "yTitle": if yt.is_empty() { Json::Null } else { json!(yt) }}));
            }
        });
    });
    ui.collapsing("Data Table", |ui| {
        let supported = chart.supports_data_table();
        let mut on = chart.data_table.is_some();
        if ui.add_enabled(supported, egui::Checkbox::new(&mut on, "Show Data Table")).changed() {
            app.run_or_alert("chart.set", json!({"chart": id, "dataTable": on}));
        }
        if !supported {
            ui.label("Available for column, bar, line, area and compatible combo charts.");
        }
        if let Some(table) = &chart.data_table {
            for (label, key, mut value) in [
                ("Show Legend Keys", "dataTableKeys", table.show_keys),
                ("Horizontal Borders", "dataTableHorizontalBorder", table.horizontal_border),
                ("Vertical Borders", "dataTableVerticalBorder", table.vertical_border),
                ("Outline", "dataTableOutline", table.outline),
            ] {
                if ui.checkbox(&mut value, label).changed() {
                    app.run_or_alert("chart.set", json!({"chart": id, key: value}));
                }
            }
        }
    });
    ui.collapsing("Series", |ui| {
        let data = app.session.active().map(|d| gridcraft_chart::resolve(&d.wb, d.wb.active_sheet(), &chart));
        for (i, s) in chart.series.iter().enumerate() {
            let name = data.as_ref().and_then(|d| d.series.get(i)).map(|x| x.name.clone()).unwrap_or_else(|| format!("Series {}", i + 1));
            let col =
                data.as_ref().and_then(|d| d.series.get(i)).map(|x| Color32::from_rgb(x.color[0], x.color[1], x.color[2])).unwrap_or(Color32::GRAY);
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
                ui.painter().rect_filled(r, 2.0, col);
                ui.label(&name);
                ui.label(egui::RichText::new(&s.values).small().color(crate::theme::Tokens::get(ui.ctx()).text_dim));
                ui.menu_button("Fill…", |ui| {
                    if let Some(c) = crate::widgets::color_palette_fixed(ui, &theme.colors, "Automatic") {
                        app.run_or_alert(
                            "chart.formatSelection",
                            json!({"chart": id, "series": i, "color": if c == "none" { Json::Null } else { json!(c) }}),
                        );
                        ui.close();
                    }
                });
            });
        }
    });
    ui.collapsing("Colors & Layout", |ui| {
        ui.horizontal_wrapped(|ui| {
            for p in ["colorful", "monochrome", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6"] {
                if ui.button(p).clicked() {
                    app.run_or_alert("chart.changeColors", json!({"chart": id, "palette": p}));
                }
            }
        });
        ui.horizontal(|ui| {
            for n in 1..=6 {
                if ui.button(format!("Layout {n}")).clicked() {
                    app.run_or_alert("chart.quickLayout", json!({"chart": id, "layout": n}));
                }
            }
        });
    });
    ui.collapsing("Size", |ui| {
        // Keep the value being typed or dragged between frames; reloading it from the chart every frame threw the edit away.
        let draft = egui::Id::unique(("gridcraft.chart_size_draft", id));
        let current = (chart.anchor.width, chart.anchor.height);
        let (mut w, mut h) = ui.data_mut(|d| d.get_temp::<(f32, f32)>(draft)).unwrap_or(current);
        // A file can make a chart larger than the 4,000 points a field otherwise reaches. The
        // range keeps such a size, so the field shows it instead of clamping it to 4,000.
        let range = |v: f32| 40.0..=v.max(4000.0);
        let a = ui.add(egui::DragValue::new(&mut w).prefix("Width ").range(range(current.0)));
        let b = ui.add(egui::DragValue::new(&mut h).prefix("Height ").range(range(current.1)));
        if a.drag_stopped() || a.lost_focus() || b.drag_stopped() || b.lost_focus() {
            ui.data_mut(|d| d.remove::<(f32, f32)>(draft));
            if !crate::framework::escape_pressed(ui.ctx()) {
                // Only an edited dimension is sent: the other keeps what the chart has, however
                // large a file made it.
                let mut params = serde_json::Map::new();
                params.insert("chart".into(), json!(id));
                if w != current.0 {
                    params.insert("width".into(), json!(w));
                }
                if h != current.1 {
                    params.insert("height".into(), json!(h));
                }
                if params.len() > 1 {
                    app.run_or_alert("chart.set", Json::Object(params));
                }
            }
        } else if a.dragged() || a.has_focus() || b.dragged() || b.has_focus() {
            ui.data_mut(|d| d.insert_temp(draft, (w, h)));
        } else {
            ui.data_mut(|d| d.remove::<(f32, f32)>(draft));
        }
    });
}

/// A chart slider that keeps the value being dragged in a per-chart draft and submits it once
/// through `chart.set` when the interaction ends, like the Size controls. Escape cancels, and a
/// value the chart already has is not sent again.
fn chart_slider(ui: &mut Ui, draft: egui::Id, value: u32, range: std::ops::RangeInclusive<u32>, label: &str) -> Option<u32> {
    let mut current = ui.data_mut(|d| d.get_temp::<u32>(draft)).unwrap_or(value);
    let r = ui.add(egui::Slider::new(&mut current, range).text(label));
    if r.drag_stopped() || r.clicked() || r.lost_focus() {
        ui.data_mut(|d| d.remove::<u32>(draft));
        if crate::framework::escape_pressed(ui.ctx()) || current == value { None } else { Some(current) }
    } else if r.dragged() || r.has_focus() {
        ui.data_mut(|d| d.insert_temp(draft, current));
        None
    } else {
        ui.data_mut(|d| d.remove::<u32>(draft));
        None
    }
}

/// Format Shape ▸ 3-D Format for a selected WordArt/text shape. One edit is one `shape.set3D`.
fn wordart_format_controls(app: &mut SheetApp, ui: &mut Ui, shape: &gridcraft_engine::model::Shape, target: DraftTarget) {
    let lang = crate::i18n::current(ui.ctx());
    let id = shape.id;
    let mut state = shape.format.three_d.clone();
    let mut enabled = state.is_some();
    let mut changed = false;
    egui::CollapsingHeader::new(lang.tr("3-D Format")).id_salt("shape_3d_format").default_open(true).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        if ui.checkbox(&mut enabled, lang.tr("Enable 3-D")).changed() {
            state = enabled.then(Shape3d::default);
            changed = true;
        }
        let Some(td) = state.as_mut() else {
            // Drop abandoned drag drafts whenever the stored formatting is absent — cleared here or
            // removed by an external command — so re-enabling starts from the stored values.
            clear_wordart_drafts(ui, target);
            ui.label(egui::RichText::new(lang.tr("Extrudes the text with the shape's bevel, material and lighting.")).italics());
            return;
        };
        // The renderers draw 6 pt when no depth is stored, so the pane shows 6 pt — and an
        // existing value outside the slider's range (an imported 600 pt) is shown as it is, not
        // clamped back and sent as a change the moment the pane opens.
        let extrusion = td.format.extrusion_height.unwrap_or(6.0);
        if let Some(v) =
            drag_commit_f32(ui, wordart_draft("wordart_3d_depth", target, None), extrusion, 0.0..=400.0, format!("{} ", lang.tr("Depth")), " pt")
        {
            td.format.extrusion_height = Some(v);
            changed = true;
        }
        let mut format = td.format.clone();
        let mut f_changed = bevel_controls(ui, lang, "top", lang.tr("Top"), target, &mut format.bevel_top);
        f_changed |= bevel_controls(ui, lang, "bottom", lang.tr("Bottom"), target, &mut format.bevel_bottom);
        ui.horizontal(|ui| {
            let material_label = ui.label(lang.tr("Material"));
            egui::ComboBox::from_id_salt(("wordart_3d_material", id))
                .selected_text(format.material.as_deref().unwrap_or(lang.tr("Automatic")))
                .show_ui(ui, |ui| {
                    if ui.selectable_label(format.material.is_none(), lang.tr("Automatic")).clicked() {
                        format.material = None;
                        f_changed = true;
                    }
                    for material in MATERIALS_3D {
                        if ui.selectable_label(format.material.as_deref() == Some(material), *material).clicked() {
                            format.material = Some((*material).to_string());
                            f_changed = true;
                        }
                    }
                })
                .response
                .labelled_by(material_label.id);
        });
        if f_changed {
            td.format = format;
            changed = true;
        }
        let mut scene = td.scene.clone().unwrap_or_default();
        let mut s_changed = false;
        ui.horizontal_wrapped(|ui| {
            let lighting_label = ui.label(lang.tr("Lighting"));
            egui::ComboBox::from_id_salt(("wordart_3d_rig", id))
                .selected_text(scene.light.rig.clone())
                .show_ui(ui, |ui| {
                    for rig in LIGHT_RIGS_3D {
                        if ui.selectable_label(scene.light.rig == *rig, *rig).clicked() {
                            scene.light.rig = (*rig).to_string();
                            s_changed = true;
                        }
                    }
                })
                .response
                .labelled_by(lighting_label.id);
            let direction_label = ui.label(lang.tr("Lighting direction"));
            egui::ComboBox::from_id_salt(("wordart_3d_direction", id))
                .selected_text(scene.light.direction.clone())
                .show_ui(ui, |ui| {
                    for direction in LIGHT_DIRECTIONS_3D {
                        if ui.selectable_label(scene.light.direction == *direction, *direction).clicked() {
                            scene.light.direction = (*direction).to_string();
                            s_changed = true;
                        }
                    }
                })
                .response
                .labelled_by(direction_label.id);
        });
        ui.horizontal_wrapped(|ui| {
            let camera_label = ui.label(lang.tr("Camera"));
            let preset = egui::ComboBox::from_id_salt(("wordart_3d_camera", id)).selected_text(scene.camera.preset.clone()).show_ui(ui, |ui| {
                for preset in CAMERA_PRESETS_3D {
                    if ui.selectable_label(scene.camera.preset == *preset, *preset).clicked() {
                        scene.camera.preset = (*preset).to_string();
                        s_changed = true;
                    }
                }
            });
            // The extruder previews the camera's rotation only; the preset itself is saved for
            // Excel, which applies it when the file opens there.
            let preset_response =
                preset.response.on_hover_text(lang.tr("Saved for Excel. GridCraft previews the camera's rotation, not the preset."));
            preset_response.labelled_by(camera_label.id);
            let mut rotation = scene.camera.rotation.unwrap_or_default();
            let mut r_changed = false;
            // A stored rotation outside ±90° (an import) shows as it is instead of being clamped
            // back; each drag commits one `shape.set3D` when it stops.
            let rotation_name = lang.tr("Rotation");
            if let Some(x) =
                drag_commit_i32(ui, wordart_draft("wordart_3d_rx", target, None), rotation.x, -90..=90, format!("{rotation_name} X "), "°")
            {
                rotation.x = x;
                r_changed = true;
            }
            if let Some(y) =
                drag_commit_i32(ui, wordart_draft("wordart_3d_ry", target, None), rotation.y, -90..=90, format!("{rotation_name} Y "), "°")
            {
                rotation.y = y;
                r_changed = true;
            }
            if let Some(z) =
                drag_commit_i32(ui, wordart_draft("wordart_3d_rz", target, None), rotation.z, -90..=90, format!("{rotation_name} Z "), "°")
            {
                rotation.z = z;
                r_changed = true;
            }
            if r_changed {
                scene.camera.rotation = Some(rotation);
                s_changed = true;
            }
        });
        if s_changed {
            td.scene = Some(scene);
            changed = true;
        }
    });
    if changed {
        let three_d = state.as_ref().map(|td| {
            let mut params = json!({});
            let mut format = json!({});
            if let Some(b) = &td.format.bevel_top {
                format["bevelTop"] = bevel_json(b);
            }
            if let Some(b) = &td.format.bevel_bottom {
                format["bevelBottom"] = bevel_json(b);
            }
            if let Some(m) = &td.format.material {
                format["material"] = json!(m);
            }
            if let Some(v) = td.format.extrusion_height {
                format["extrusionHeight"] = json!(v);
            }
            if let Some(v) = td.format.contour_width {
                format["contourWidth"] = json!(v);
            }
            if let Some(v) = td.format.z {
                format["z"] = json!(v);
            }
            params["format"] = format;
            if let Some(scene) = &td.scene {
                let mut camera = json!({"preset": scene.camera.preset});
                // fov, zoom and the backdrop travel with every edit, so a depth change never
                // rewrites the scene without the values it does not touch.
                if let Some(v) = scene.camera.fov {
                    camera["fov"] = json!(v);
                }
                if let Some(v) = scene.camera.zoom {
                    camera["zoom"] = json!(v);
                }
                if let Some(r) = &scene.camera.rotation {
                    camera["rotation"] = rotation_json(r);
                }
                let mut light = json!({"rig": scene.light.rig, "direction": scene.light.direction});
                if let Some(r) = &scene.light.rotation {
                    light["rotation"] = rotation_json(r);
                }
                params["scene"] = json!({"camera": camera, "light": light, "backdrop": scene.backdrop});
            }
            params
        });
        app.run_or_alert("shape.set3D", json!({"id": id, "threeD": three_d.unwrap_or(Json::Null)}));
    }
}

/// A float DragValue whose edit lives in temp data while the interaction runs, returning the
/// committed value once the drag stops or focus leaves so one drag is one command and one undo.
fn fresh_draft_f32(ui: &mut Ui, draft: egui::Id, stored: f32) -> Option<f32> {
    let (v, base) = ui.data_mut(|d| (d.get_temp::<f32>(draft), d.get_temp::<f32>(draft_base(draft))));
    match (v, base) {
        (Some(v), Some(base)) if base == stored => Some(v),
        (Some(_), Some(_)) => {
            // Keep any Escape cancellation: an external update during the drag must not let the
            // release commit a newly created draft.
            ui.data_mut(|d| {
                d.remove::<f32>(draft);
                d.remove::<f32>(draft_base(draft));
            });
            None
        }
        _ => None,
    }
}

fn drag_commit_f32(ui: &mut Ui, draft: egui::Id, stored: f32, range: std::ops::RangeInclusive<f32>, prefix: String, suffix: &str) -> Option<f32> {
    let mut v = fresh_draft_f32(ui, draft, stored).unwrap_or(stored);
    let (lo, hi) = drag_range_f32(stored, &range);
    let resp = ui
        .push_id(("drag_value", draft), |ui| {
            ui.add(egui::DragValue::new(&mut v).range(lo..=hi).clamp_existing_to_range(false).prefix(prefix).suffix(suffix))
        })
        .inner;
    let escape = crate::framework::escape_pressed(ui.ctx());
    if resp.lost_focus() || resp.drag_stopped() {
        ui.data_mut(|d| {
            d.remove::<f32>(draft);
            d.remove::<f32>(draft_base(draft));
        });
        if take_drag_cancel(ui, draft, escape) { None } else { commit_f32(v, stored, &range) }
    } else if resp.changed() && !resp.has_focus() && !resp.dragged() {
        // An accessibility value change arrives without focus; commit it immediately.
        ui.data_mut(|d| {
            d.remove::<f32>(draft);
            d.remove::<f32>(draft_base(draft));
        });
        if take_drag_cancel(ui, draft, escape) { None } else { commit_f32(v, stored, &range) }
    } else {
        if resp.has_focus() || resp.dragged() {
            // Escape during a drag cancels it: remember it until the button is released, when
            // escape_pressed is no longer true.
            ui.data_mut(|d| {
                if escape {
                    d.insert_temp(draft_cancel(draft), true);
                }
                d.insert_temp(draft, v);
                d.insert_temp(draft_base(draft), stored);
            });
        } else {
            ui.data_mut(|d| {
                d.remove_temp::<bool>(draft_cancel(draft));
            });
        }
        None
    }
}

/// The integer twin of [`drag_commit_f32`] for the camera rotation fields.
/// The widget range: an imported out-of-range stored value is representable so focus/blur never
/// clamps it without a user edit, while `commit_*` still clamps actual edits to the command range.
fn drag_range_f32(stored: f32, range: &std::ops::RangeInclusive<f32>) -> (f32, f32) {
    if stored.is_finite() { ((*range.start()).min(stored), (*range.end()).max(stored)) } else { (*range.start(), *range.end()) }
}

fn drag_range_i32(stored: i32, range: &std::ops::RangeInclusive<i32>) -> (i32, i32) {
    ((*range.start()).min(stored), (*range.end()).max(stored))
}

fn commit_f32(v: f32, stored: f32, range: &std::ops::RangeInclusive<f32>) -> Option<f32> {
    if v == stored {
        return None;
    }
    let commit = v.clamp(*range.start(), *range.end());
    (commit != stored).then_some(commit)
}

fn commit_i32(v: i32, stored: i32, range: &std::ops::RangeInclusive<i32>) -> Option<i32> {
    if v == stored {
        return None;
    }
    let commit = v.clamp(*range.start(), *range.end());
    (commit != stored).then_some(commit)
}

/// The integer draft for a rounded camera-angle field, keyed on the unrounded stored angle so an
/// external change of e.g. 0.1° invalidates a pending edit instead of surviving the rounding.
fn fresh_angle_draft_i32(ui: &mut Ui, draft: egui::Id, stored: f32) -> Option<i32> {
    let (v, base) = ui.data_mut(|d| (d.get_temp::<i32>(draft), d.get_temp::<f32>(draft_base(draft))));
    match (v, base) {
        (Some(v), Some(base)) if base == stored => Some(v),
        (Some(_), Some(_)) => {
            // Keep any Escape cancellation: an external update during the drag must not let the
            // release commit a newly created draft.
            ui.data_mut(|d| {
                d.remove::<i32>(draft);
                d.remove::<f32>(draft_base(draft));
            });
            None
        }
        _ => None,
    }
}

/// The integer twin of [`drag_commit_f32`] for the camera rotation fields. The displayed value is
/// the rounded stored angle, but the draft base is the stored angle itself, so any external
/// fractional change drops the pending edit.
fn drag_commit_i32(ui: &mut Ui, draft: egui::Id, stored: f32, range: std::ops::RangeInclusive<i32>, prefix: String, suffix: &str) -> Option<f32> {
    let shown = stored.round() as i32;
    let mut v = fresh_angle_draft_i32(ui, draft, stored).unwrap_or(shown);
    let (lo, hi) = drag_range_i32(shown, &range);
    let resp = ui
        .push_id(("drag_value", draft), |ui| {
            ui.add(egui::DragValue::new(&mut v).range(lo..=hi).clamp_existing_to_range(false).prefix(prefix).suffix(suffix))
        })
        .inner;
    let escape = crate::framework::escape_pressed(ui.ctx());
    if resp.lost_focus() || resp.drag_stopped() {
        ui.data_mut(|d| {
            d.remove::<i32>(draft);
            d.remove::<f32>(draft_base(draft));
        });
        if take_drag_cancel(ui, draft, escape) { None } else { commit_i32(v, shown, &range).map(|v| v as f32) }
    } else if resp.changed() && !resp.has_focus() && !resp.dragged() {
        // An accessibility value change arrives without focus; commit it immediately.
        ui.data_mut(|d| {
            d.remove::<i32>(draft);
            d.remove::<f32>(draft_base(draft));
        });
        if take_drag_cancel(ui, draft, escape) { None } else { commit_i32(v, shown, &range).map(|v| v as f32) }
    } else {
        if resp.has_focus() || resp.dragged() {
            // Escape during a drag cancels it: remember it until the button is released, when
            // escape_pressed is no longer true.
            ui.data_mut(|d| {
                if escape {
                    d.insert_temp(draft_cancel(draft), true);
                }
                d.insert_temp(draft, v);
                d.insert_temp(draft_base(draft), stored);
            });
        } else {
            ui.data_mut(|d| {
                d.remove_temp::<bool>(draft_cancel(draft));
            });
        }
        None
    }
}

/// A bevel's on/off checkbox and width/height fields; returns whether anything changed.
fn bevel_controls(
    ui: &mut Ui,
    lang: crate::i18n::Language,
    side: &'static str,
    label: &str,
    target: DraftTarget,
    slot: &mut Option<Bevel3d>,
) -> bool {
    use gridcraft_engine::model::BevelPreset;
    let mut changed = false;
    let mut on = slot.is_some();
    // The shared extruder renders a top bevel's size only; the bevel preset and the bottom bevel
    // are saved for Excel.
    let save_only = side == "bottom";
    let row = ui.horizontal(|ui| {
        let label = if save_only {
            format!("{} {label} ({})", lang.tr("Bevel"), lang.tr("saved for Excel"))
        } else {
            format!("{} {label}", lang.tr("Bevel"))
        };
        let checkbox = ui.checkbox(&mut on, label.as_str());
        let toggled = checkbox.changed();
        if save_only {
            checkbox.on_hover_text(lang.tr("Saved for Excel. GridCraft does not preview the bottom bevel."));
        }
        if toggled {
            *slot = on.then(Bevel3d::default);
            changed = true;
        }
        if let Some(b) = slot {
            let w_draft = wordart_draft("wordart_3d_bevel_w", target, Some(side));
            if let Some(w) = drag_commit_f32(ui, w_draft, b.width, 0.0..=1584.0, format!("{} ", lang.tr("W")), "") {
                b.width = w;
                changed = true;
            }
            let h_draft = wordart_draft("wordart_3d_bevel_h", target, Some(side));
            if let Some(h) = drag_commit_f32(ui, h_draft, b.height, 0.0..=1584.0, format!("{} ", lang.tr("H")), "") {
                b.height = h;
                changed = true;
            }
            let preset_label = ui.label(format!("{} {}", lang.tr("Bevel preset"), label));
            egui::ComboBox::from_id_salt(("bevel_preset", label))
                .selected_text(b.preset.xml())
                .show_ui(ui, |ui| {
                    for preset in [
                        BevelPreset::Circle,
                        BevelPreset::RelaxedInset,
                        BevelPreset::Cross,
                        BevelPreset::CoolSlant,
                        BevelPreset::Angle,
                        BevelPreset::SoftRound,
                        BevelPreset::Convex,
                        BevelPreset::Slope,
                        BevelPreset::Divot,
                        BevelPreset::Riblet,
                        BevelPreset::HardEdge,
                        BevelPreset::ArtDeco,
                    ] {
                        if ui.selectable_label(b.preset == preset, preset.xml()).clicked() {
                            b.preset = preset;
                            changed = true;
                        }
                    }
                })
                .response
                .on_hover_text(lang.tr("Saved for Excel. GridCraft previews the bevel size, not its preset."))
                .labelled_by(preset_label.id);
        } else {
            // An absent side (cleared here or by an external command) drops its drafts so
            // re-enabling starts from the stored values.
            clear_bevel_drafts(ui, target, side);
        }
    });
    if save_only {
        row.response.on_hover_text(lang.tr("Saved for Excel. GridCraft does not preview the bottom bevel."));
    }
    changed
}

fn bevel_json(b: &Bevel3d) -> Json {
    json!({"width": b.width, "height": b.height, "preset": b.preset.xml()})
}

fn rotation_json(r: &Rotation3d) -> Json {
    json!({"x": r.x, "y": r.y, "z": r.z})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_out_of_range_stored_drag_value_survives_a_render_and_focus_cycle() {
        let ctx = egui::Context::default();
        let mut value = 600.0f32;
        let mut id = None;
        let (lo, hi) = drag_range_f32(value, &(0.0..=400.0));
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let r = ui.add(egui::DragValue::new(&mut value).range(lo..=hi).clamp_existing_to_range(false));
            id = Some(r.id);
            r.request_focus();
        });
        out.textures_delta.clear();
        let id = id.expect("the drag value has an id");
        let (lo, hi) = drag_range_f32(value, &(0.0..=400.0));
        let mut out = ctx.run_ui(Default::default(), |ui| {
            ui.add(egui::DragValue::new(&mut value).range(lo..=hi).clamp_existing_to_range(false));
        });
        out.textures_delta.clear();
        assert!(ctx.memory(|m| m.has_focus(id)), "the field takes focus");
        ctx.memory_mut(|m| m.request_focus(egui::Id::unique("another_widget")));
        let (lo, hi) = drag_range_f32(value, &(0.0..=400.0));
        let mut out = ctx.run_ui(Default::default(), |ui| {
            ui.add(egui::DragValue::new(&mut value).range(lo..=hi).clamp_existing_to_range(false));
        });
        out.textures_delta.clear();
        assert!(!ctx.memory(|m| m.has_focus(id)), "focus moved away");
        assert_eq!(value, 600.0, "the imported stored value is not clamped by focus or blur");
        assert_eq!(commit_f32(599.0, 600.0, &(0.0..=400.0)), Some(400.0), "an edit is clamped to the command limit");
        assert_eq!(commit_f32(600.0, 600.0, &(0.0..=400.0)), None, "an untouched imported value is preserved");
    }

    #[test]
    fn a_stale_draft_is_invalidated_when_the_stored_value_changes() {
        let ctx = egui::Context::default();
        let draft = egui::Id::unique(("stale_draft_test", 1));
        let mut out = ctx.run_ui(Default::default(), |ui| {
            ui.data_mut(|d| {
                d.insert_temp(draft, 6.0f32);
                d.insert_temp(draft_base(draft), 6.0f32);
            });
            assert_eq!(fresh_draft_f32(ui, draft, 6.0), Some(6.0), "a matching base keeps the draft");
            assert_eq!(fresh_draft_f32(ui, draft, 10.0), None, "an external update discards the stale draft");
            assert!(ui.data_mut(|d| d.get_temp::<f32>(draft)).is_none());
            assert!(ui.data_mut(|d| d.get_temp::<f32>(draft_base(draft))).is_none());
        });
        out.textures_delta.clear();
    }

    #[test]
    fn turning_off_one_bevel_clears_only_that_sides_drafts() {
        let target = (0, 10, 20, 1);
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            ui.data_mut(|d| {
                d.insert_temp(wordart_draft("wordart_3d_bevel_w", target, Some("top")), 12.0f32);
                d.insert_temp(wordart_draft("wordart_3d_bevel_h", target, Some("top")), 8.0f32);
                d.insert_temp(wordart_draft("wordart_3d_bevel_w", target, Some("bottom")), 5.0f32);
            });
            clear_bevel_drafts(ui, target, "top");
            assert!(ui.data_mut(|d| d.get_temp::<f32>(wordart_draft("wordart_3d_bevel_w", target, Some("top")))).is_none());
            assert!(ui.data_mut(|d| d.get_temp::<f32>(wordart_draft("wordart_3d_bevel_h", target, Some("top")))).is_none());
            assert_eq!(ui.data_mut(|d| d.get_temp::<f32>(wordart_draft("wordart_3d_bevel_w", target, Some("bottom")))), Some(5.0));
        });
        out.textures_delta.clear();
    }

    #[test]
    fn wordart_drafts_are_scoped_to_their_workbook_sheet_and_shape() {
        let (here, other_shape, other_sheet, other_doc) = ((0, 10, 20, 1), (0, 10, 20, 2), (0, 10, 21, 1), (0, 11, 20, 1));
        let keys: Vec<_> =
            [here, other_shape, other_sheet, other_doc].into_iter().map(|target| wordart_draft("wordart_3d_depth", target, None)).collect();
        for (i, a) in keys.iter().enumerate() {
            for b in &keys[i + 1..] {
                assert_ne!(a, b, "a draft never collides across workbooks, sheets or shapes");
            }
        }
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            ui.data_mut(|d| {
                d.insert_temp(wordart_draft("wordart_3d_depth", here, None), 12.0f32);
                d.insert_temp(wordart_draft("wordart_3d_bevel_w", here, Some("top")), 4.0f32);
                d.insert_temp(wordart_draft("wordart_3d_depth", other_shape, None), 34.0f32);
            });
            clear_wordart_drafts(ui, here);
            assert!(ui.data_mut(|d| d.get_temp::<f32>(wordart_draft("wordart_3d_depth", here, None))).is_none());
            assert!(ui.data_mut(|d| d.get_temp::<f32>(wordart_draft("wordart_3d_bevel_w", here, Some("top")))).is_none());
            assert_eq!(ui.data_mut(|d| d.get_temp::<f32>(wordart_draft("wordart_3d_depth", other_shape, None))), Some(34.0));
        });
        out.textures_delta.clear();
    }

    #[test]
    fn a_fractional_rotation_change_discards_the_integer_draft() {
        let ctx = egui::Context::default();
        let draft = egui::Id::unique(("rotation_draft_test", 1));
        let mut out = ctx.run_ui(Default::default(), |ui| {
            ui.data_mut(|d| {
                d.insert_temp(draft, 20i32);
                d.insert_temp(draft_base(draft), 10.1f32);
            });
            assert_eq!(fresh_angle_draft_i32(ui, draft, 10.1), Some(20), "the same stored angle keeps the draft");
            assert_eq!(fresh_angle_draft_i32(ui, draft, 10.2), None, "an external fractional change discards it");
            assert!(ui.data_mut(|d| d.get_temp::<i32>(draft)).is_none());
            assert!(ui.data_mut(|d| d.get_temp::<f32>(draft_base(draft))).is_none());
        });
        out.textures_delta.clear();
    }

    #[test]
    fn rotation_fields_name_their_quantity_and_axis_in_the_value_text() {
        let ctx = egui::Context::default();
        let draft = egui::Id::unique(("rotation_label_test", 1));
        let mut out = ctx.run_ui(Default::default(), |ui| {
            ui.horizontal(|ui| {
                assert_eq!(drag_commit_i32(ui, draft, 0.0f32, -90..=90, "Rotation X ".into(), "°"), None);
            });
        });
        let text: String = out
            .shapes
            .iter()
            .filter_map(|cs| match &cs.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("");
        assert!(text.contains("Rotation X") && text.contains('°'), "the value text names the quantity and axis: {text:?}");
        out.textures_delta.clear();
    }

    #[test]
    fn stored_3d_removal_clears_its_drafts() {
        use gridcraft_engine::model::Shape;
        let target = (0, 10, 20, 1);
        let shape = Shape {
            id: 1,
            kind: ShapeKind::WordArt,
            anchor: Default::default(),
            fill: gridcraft_engine::model::Color::Auto,
            line: gridcraft_engine::model::Color::Auto,
            text: "A".into(),
            format: Default::default(),
            rotation: 0.0,
            math: Default::default(),
        };
        let ctx = egui::Context::default();
        let mut app = crate::SheetApp::new(gridcraft_engine::Session::new(), crate::Services::default());
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let depth = wordart_draft("wordart_3d_depth", target, None);
            ui.data_mut(|d| {
                d.insert_temp(depth, 12.0f32);
                d.insert_temp(draft_base(depth), 6.0f32);
                d.insert_temp(wordart_draft("wordart_3d_bevel_w", target, Some("top")), 4.0f32);
            });
            wordart_format_controls(&mut app, ui, &shape, target);
            assert!(ui.data_mut(|d| d.get_temp::<f32>(depth)).is_none(), "a stored 3-D removal drops the depth draft");
            assert!(
                ui.data_mut(|d| d.get_temp::<f32>(wordart_draft("wordart_3d_bevel_w", target, Some("top")))).is_none(),
                "and the bevel drafts with it"
            );
        });
        out.textures_delta.clear();
    }

    #[test]
    fn an_absent_bevel_side_clears_only_its_drafts() {
        let target = (0, 10, 20, 1);
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            ui.data_mut(|d| {
                d.insert_temp(wordart_draft("wordart_3d_bevel_w", target, Some("top")), 12.0f32);
                d.insert_temp(wordart_draft("wordart_3d_bevel_h", target, Some("bottom")), 4.0f32);
            });
            let mut slot: Option<Bevel3d> = None;
            bevel_controls(ui, crate::i18n::Language::En, "top", "Top", target, &mut slot);
            assert!(ui.data_mut(|d| d.get_temp::<f32>(wordart_draft("wordart_3d_bevel_w", target, Some("top")))).is_none());
            assert_eq!(ui.data_mut(|d| d.get_temp::<f32>(wordart_draft("wordart_3d_bevel_h", target, Some("bottom")))), Some(4.0));
        });
        out.textures_delta.clear();
    }

    #[test]
    fn escape_during_a_drag_suppresses_the_release_commit() {
        use egui::{Event, Key, Modifiers, PointerButton, pos2, vec2};
        let drag = |angle: bool, escape: bool| -> (Option<f32>, Option<f32>) {
            let ctx = egui::Context::default();
            let draft = egui::Id::unique(("escape_drag_test", angle));
            let frame = |events: Vec<Event>, stored: f32| -> Option<f32> {
                let raw =
                    egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 200.0))), events, ..Default::default() };
                let mut out = None;
                let mut pass = ctx.run_ui(raw, |ui| {
                    let rect = egui::Rect::from_min_size(pos2(20.0, 20.0), vec2(140.0, 24.0));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
                        out = if angle {
                            drag_commit_i32(ui, draft, stored, -90..=90, "Rotation X ".into(), "°")
                        } else {
                            drag_commit_f32(ui, draft, stored, 0.0..=400.0, "Depth ".into(), " pt")
                        };
                    });
                });
                pass.textures_delta.clear();
                out
            };
            let start = pos2(30.0, 32.0);
            let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            frame(vec![], 6.0);
            frame(vec![Event::PointerMoved(start)], 6.0);
            frame(vec![button(start, true)], 6.0);
            frame(vec![Event::PointerMoved(start + vec2(60.0, 0.0))], 6.0);
            if escape {
                frame(vec![Event::Key { key: Key::Escape, pressed: true, physical_key: None, repeat: false, modifiers: Modifiers::NONE }], 6.0);
                // An external update changes the stored value while the button is still held: the
                // pending draft is invalidated, but the Escape cancellation must survive it.
                frame(vec![Event::PointerMoved(start + vec2(65.0, 0.0))], 7.0);
                frame(vec![Event::PointerMoved(start + vec2(70.0, 0.0))], 7.0);
            }
            let stored = if escape { 7.0 } else { 6.0 };
            let released = frame(vec![button(start + vec2(70.0, 0.0), false)], stored);
            frame(vec![], stored);
            // A later, unescaped drag commits normally.
            frame(vec![Event::PointerMoved(start)], stored);
            frame(vec![button(start, true)], stored);
            frame(vec![Event::PointerMoved(start + vec2(60.0, 0.0))], stored);
            let next = frame(vec![button(start + vec2(60.0, 0.0), false)], stored);
            (released, next)
        };
        for angle in [false, true] {
            let (escaped, next) = drag(angle, true);
            assert_eq!(escaped, None, "Escape while the button is held cancels the release commit (angle={angle})");
            assert!(next.is_some_and(|v| v != 7.0), "the next drag commits normally (angle={angle}): {next:?}");
        }
        let (normal, _) = drag(false, false);
        assert!(normal.is_some(), "a drag without Escape commits on release");
    }

    #[test]
    fn the_bottom_bevel_and_preset_are_marked_saved_for_excel() {
        let text = |side: &'static str| {
            let ctx = egui::Context::default();
            let raw =
                egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 200.0))), ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| {
                let mut slot = Some(Bevel3d::default());
                bevel_controls(ui, crate::i18n::Language::En, side, "Bottom", (0, 10, 20, 1), &mut slot);
            });
            let text: String = out
                .shapes
                .iter()
                .filter_map(|cs| match &cs.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" ");
            out.textures_delta.clear();
            text
        };
        assert!(text("bottom").contains("saved for Excel"), "the bottom bevel says it is saved for Excel");
        assert!(!text("top").contains("saved for Excel"), "the top bevel size previews, so it is not labeled save-only");
    }
}
