//! Floating objects on the sheet: charts (rendered by `gridcraft-chart` into primitives that
//! we paint with egui), pictures, shapes, equations, slicers and form controls (`form_controls.rs`).

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::io::Cursor;
use std::sync::{Arc, Mutex};

use egui::epaint::{PathShape, PathStroke, Vertex};
use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Stroke, StrokeKind, TextureHandle, pos2, vec2};
use gridcraft_chart::{Drawing, HAlign, Prim, VAlign};
use gridcraft_engine::model::{Anchor, ObjKind, ObjRef, Shape, ShapeKind, Sheet, Workbook};

use crate::SheetApp;
use crate::grid::Geo;
use crate::theme::{self, Tokens};

fn rgba(c: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])
}

fn text_font(format: &gridcraft_engine::model::ChartTextFormat, size: f32, bold: bool) -> FontId {
    if format.name.is_some() || format.italic.unwrap_or(false) {
        FontId::new(
            size,
            theme::cell_family(format.name.as_deref().unwrap_or(gridcraft_engine::model::DEFAULT_FONT), bold, format.italic.unwrap_or(false)),
        )
    } else if bold {
        theme::ui_bold(size)
    } else {
        theme::ui_font(size)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
/// Supported selection groups; a series remains one editable group even when its markers get individual handles.
pub(crate) enum ChartElement {
    #[default]
    ChartArea,
    PlotArea,
    Title,
    XAxis,
    YAxis,
    XAxisTitle,
    YAxisTitle,
    Gridlines,
    Legend,
    DataLabels,
    TrendlineText,
    Series(usize),
}

impl ChartElement {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::ChartArea => "Chart Area",
            Self::PlotArea => "Plot Area",
            Self::Title => "Chart Title",
            Self::XAxis => "Horizontal Axis",
            Self::YAxis => "Vertical Axis",
            Self::XAxisTitle => "Horizontal Axis Title",
            Self::YAxisTitle => "Vertical Axis Title",
            Self::Gridlines => "Gridlines",
            Self::Legend => "Legend",
            Self::DataLabels => "Data Labels",
            Self::TrendlineText => "Trendline Labels",
            Self::Series(_) => "Data Series",
        }
    }
}

/// The (workbook, window) pair the chart-element selection and its bounds are scoped to: two
/// windows on one sheet, or two workbooks that both contain chart `1`, keep their own choices.
/// Published by `SheetApp::follow_active_window`; `(0, 0)` outside the app (tests).
pub(crate) fn element_scope(ctx: &egui::Context) -> (u64, u64) {
    ctx.data_mut(|d| d.get_temp(egui::Id::unique("chart_element_scope"))).unwrap_or_default()
}

/// Publishes the workbook/window scope the element storage is keyed under this frame.
pub(crate) fn set_element_scope(ctx: &egui::Context, scope: (u64, u64)) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("chart_element_scope"), scope));
}

/// The lifetime generation of chart `id` in workbook `wb`. Replacing a chart bumps it, so every
/// window drops the element it had selected on the old chart without sharing selections between
/// windows that still show the same chart.
pub(crate) fn chart_generation(ctx: &egui::Context, wb: u64, id: u32) -> u64 {
    ctx.data_mut(|d| d.get_temp(egui::Id::unique(("chart_element_generation", wb, id)))).unwrap_or(0)
}

/// The lifetime generation of chart `id` in the current workbook scope.
fn element_generation(ctx: &egui::Context, id: u32) -> u64 {
    chart_generation(ctx, element_scope(ctx).0, id)
}

/// A series' identity across structural changes: removing or adding an earlier series shifts the
/// index, so a pending picture and a window selection check this snapshot instead of the index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChartSeriesIdentity {
    pub(crate) name: Option<String>,
    pub(crate) values: String,
    pub(crate) categories: Option<String>,
}

/// The identity of every series of `chart`, in order.
pub(crate) fn series_identity(chart: &gridcraft_engine::model::Chart) -> Vec<ChartSeriesIdentity> {
    chart
        .series
        .iter()
        .map(|series| ChartSeriesIdentity { name: series.name.clone(), values: series.values.clone(), categories: series.categories.clone() })
        .collect()
}

/// The cached-bounds key for one window's selection of `id` in a chart lifetime.
fn bounds_id_for(wb: u64, window: u64, id: u32, generation: u64) -> egui::Id {
    egui::Id::unique(("chart_element_bounds", wb, window, id, generation))
}

/// The cached-bounds key, scoped with the element selection it belongs to.
pub(crate) fn bounds_id(ctx: &egui::Context, id: u32) -> egui::Id {
    let (wb, window) = element_scope(ctx);
    let generation = element_generation(ctx, id);
    bounds_id_for(wb, window, id, generation)
}

/// Every window's selection of chart `id` in the current workbook and chart lifetime, keyed by
/// window id. Storing the whole map lets a series removal reach selections in other windows.
fn selections_key(wb: u64, id: u32, generation: u64) -> egui::Id {
    egui::Id::unique(("chart_element_selections", wb, id, generation))
}

/// Drops an element selection and its bounds: a chart inserted over a deleted one may reuse
/// the id, and must not inherit the previous chart's selection in any window.
pub(crate) fn clear_element(ctx: &egui::Context, id: u32) {
    let (wb, window) = element_scope(ctx);
    let generation = element_generation(ctx, id);
    let key = selections_key(wb, id, generation);
    let bounds = bounds_id_for(wb, window, id, generation);
    let generation_key = egui::Id::unique(("chart_element_generation", wb, id));
    ctx.data_mut(|d| {
        d.remove::<std::collections::BTreeMap<u64, ChartElement>>(key);
        d.remove::<(ChartElement, Rect)>(bounds);
        let generation: u64 = d.get_temp(generation_key).unwrap_or(0);
        d.insert_temp(generation_key, generation.wrapping_add(1));
    });
}

/// Reads transient chart-element selection without changing the worksheet's data selection.
pub(crate) fn selected_element(ctx: &egui::Context, id: u32) -> ChartElement {
    let (wb, window) = element_scope(ctx);
    let generation = element_generation(ctx, id);
    let key = selections_key(wb, id, generation);
    ctx.data_mut(|d| {
        d.get_temp::<std::collections::BTreeMap<u64, ChartElement>>(key).and_then(|selections| selections.get(&window).copied()).unwrap_or_default()
    })
}

/// Changes the selected group and invalidates geometry cached for the previous group.
pub(crate) fn select_element(ctx: &egui::Context, id: u32, element: ChartElement) {
    let (wb, window) = element_scope(ctx);
    let generation = element_generation(ctx, id);
    let key = selections_key(wb, id, generation);
    let bounds_key = bounds_id_for(wb, window, id, generation);
    if selected_element(ctx, id) != element {
        ctx.data_mut(|d| d.remove::<(ChartElement, Rect)>(bounds_key));
    }
    ctx.data_mut(|d| {
        let mut selections = d.get_temp::<std::collections::BTreeMap<u64, ChartElement>>(key).unwrap_or_default();
        selections.insert(window, element);
        d.insert_temp(key, selections);
    });
}

/// Maps every window's series selection on chart `id` through `map`; `None` parks the selection
/// on the non-destructive out-of-range sentinel and drops its cached bounds. Other elements,
/// windows and workbooks stay untouched.
fn remap_series_selections(ctx: &egui::Context, wb: u64, id: u32, generation: u64, map: impl Fn(usize) -> Option<usize>) {
    let key = selections_key(wb, id, generation);
    let Some(mut selections) = ctx.data_mut(|d| d.get_temp::<std::collections::BTreeMap<u64, ChartElement>>(key)) else { return };
    let mut changed_windows = Vec::new();
    for (window, element) in &mut selections {
        let ChartElement::Series(index) = *element else { continue };
        let next = if index == usize::MAX { ChartElement::Series(usize::MAX) } else { ChartElement::Series(map(index).unwrap_or(usize::MAX)) };
        if next != *element {
            *element = next;
            changed_windows.push(*window);
        }
    }
    if changed_windows.is_empty() {
        return;
    }
    ctx.data_mut(|d| {
        for window in changed_windows {
            d.remove::<(ChartElement, Rect)>(bounds_id_for(wb, window, id, generation));
        }
        d.insert_temp(key, selections);
    });
}

fn pending_series_removal_key(wb: u64, id: u32, generation: u64) -> egui::Id {
    egui::Id::unique(("chart_pending_series_removal", wb, id, generation))
}

/// Tells the next identity sync for chart `id` that series `removed` was deleted at this exact
/// index from a list of `before_len` series. The deletion path uses this because identity
/// snapshots may be missing or contain duplicate series.
pub(crate) fn plan_series_removal(ctx: &egui::Context, id: u32, removed: usize, before_len: usize) {
    let wb = element_scope(ctx).0;
    let generation = element_generation(ctx, id);
    ctx.data_mut(|d| d.insert_temp(pending_series_removal_key(wb, id, generation), (removed, before_len)));
}

/// Discards a planned removal when the command that was going to apply it failed.
pub(crate) fn cancel_series_removal(ctx: &egui::Context, id: u32) {
    let wb = element_scope(ctx).0;
    let generation = element_generation(ctx, id);
    ctx.data_mut(|d| {
        d.remove_temp::<(usize, usize)>(pending_series_removal_key(wb, id, generation));
    });
}

/// Remaps every window's selection on chart `id` after series `removed` was deleted: selections
/// above it shift down with their series, the removed series becomes the non-destructive
/// out-of-range sentinel, and other elements and workbooks stay untouched.
pub(crate) fn remap_removed_series(ctx: &egui::Context, id: u32, removed: usize) {
    if removed == usize::MAX {
        return;
    }
    let wb = element_scope(ctx).0;
    let generation = element_generation(ctx, id);
    remap_series_selections(ctx, wb, id, generation, |index| match index.cmp(&removed) {
        std::cmp::Ordering::Less => Some(index),
        std::cmp::Ordering::Equal => None,
        std::cmp::Ordering::Greater => Some(index - 1),
    });
}

/// Invalidates every window's series selection on chart `id` while keeping other elements.
fn invalidate_series_selections(ctx: &egui::Context, wb: u64, id: u32, generation: u64) {
    remap_series_selections(ctx, wb, id, generation, |_| None);
}

/// The current index of the series with the same identity as `previous[index]`. Duplicated
/// identities are matched by occurrence order, but only when their counts match; an added or
/// removed duplicate is ambiguous, so the selection is invalidated instead of retargeted.
pub(crate) fn map_series_identity(previous: &[ChartSeriesIdentity], current: &[ChartSeriesIdentity], index: usize) -> Option<usize> {
    let old = previous.get(index)?;
    let previous_count = previous.iter().filter(|p| *p == old).count();
    let matches: Vec<usize> = (0..current.len()).filter(|&i| current[i] == *old).collect();
    if matches.len() != previous_count {
        return None;
    }
    let occurrence = previous[..index].iter().filter(|p| *p == old).count();
    matches.get(occurrence).copied()
}

/// Reconciles every window's series selection on `id` after a structural change that was not an
/// Undo/Redo: a selection follows the same series identity to its new index, or becomes the
/// sentinel when that series no longer exists.
fn reconcile_series_selections(
    ctx: &egui::Context,
    wb: u64,
    id: u32,
    generation: u64,
    previous: &[ChartSeriesIdentity],
    current: &[ChartSeriesIdentity],
) {
    let removal_candidates: Vec<usize> = if previous.len() == current.len() + 1 {
        (0..previous.len()).filter(|&i| i <= current.len() && previous[..i] == current[..i] && previous[i + 1..] == current[i..]).collect()
    } else {
        Vec::new()
    };
    if let [removed] = removal_candidates.as_slice() {
        // The keyboard-delete path also uses this exact index remap.
        remap_removed_series(ctx, id, *removed);
        return;
    }
    if !removal_candidates.is_empty() {
        // Duplicate identities make the removed index ambiguous; invalidate the series
        // selections instead of guessing and letting a second Delete remove a survivor.
        remap_series_selections(ctx, wb, id, generation, |_| None);
        return;
    }
    remap_series_selections(ctx, wb, id, generation, |index| map_series_identity(previous, current, index));
}

/// Clears the element selection of every chart that began a new lifetime since the last sync:
/// a chart replaced by a command, a macro or Recommended Charts, or restored by undo/redo, may
/// reuse an id and must not inherit the old chart's selection in any window. `doc` is the active
/// workbook, whose uid is the element scope's workbook.
pub(crate) fn sync_chart_lifetimes(ctx: &egui::Context, doc: &mut gridcraft_engine::DocState) {
    let wb = doc.uid;
    let charts: Vec<(usize, u32)> =
        doc.wb.sheets.iter().enumerate().flat_map(|(sheet, sh)| sh.charts.iter().map(move |chart| (sheet, chart.id))).collect();
    for (sheet, id) in charts {
        let generation = doc.chart_lifetime(sheet, id).generation;
        let key = egui::Id::unique(("chart_seen_generation", wb, id));
        let seen: Option<u64> = ctx.data_mut(|d| d.get_temp(key));
        if seen == Some(generation) {
            continue;
        }
        ctx.data_mut(|d| d.insert_temp(key, generation));
        // A chart seen for the first time has no stale selection to drop.
        if seen.is_some() {
            clear_element(ctx, id);
        }
    }
}

/// Records every chart's series identity in `wb`. A structural change reconciles every window's
/// series selection before the new identities are recorded: Undo/Redo invalidate it (so a
/// following Delete cannot remove a different series), while other structural changes (Select
/// Data) remap it by series identity or invalidate it when that series is gone.
pub(crate) fn sync_series_identity(ctx: &egui::Context, wb: &Workbook, invalidate: bool) {
    let wb_id = element_scope(ctx).0;
    for sheet in &wb.sheets {
        for chart in &sheet.charts {
            let generation = chart_generation(ctx, wb_id, chart.id);
            let key = egui::Id::unique(("chart_series_identity", wb_id, chart.id, generation));
            let pending_key = pending_series_removal_key(wb_id, chart.id, generation);
            let planned = ctx.data_mut(|d| d.remove_temp::<(usize, usize)>(pending_key));
            let current = series_identity(chart);
            let previous = ctx.data_mut(|d| d.get_temp::<Vec<ChartSeriesIdentity>>(key));
            let mut reconciled = false;
            if let Some((removed, before_len)) = planned
                && current.len() + 1 == before_len
            {
                // The deletion path knows the exact removed index, even without an earlier
                // identity snapshot or with duplicate series identities.
                remap_removed_series(ctx, chart.id, removed);
                reconciled = true;
            }
            if !reconciled
                && let Some(previous) = previous.as_ref()
                && *previous != current
            {
                if invalidate {
                    invalidate_series_selections(ctx, wb_id, chart.id, generation);
                } else {
                    reconcile_series_selections(ctx, wb_id, chart.id, generation, previous, &current);
                }
            }
            ctx.data_mut(|d| d.insert_temp(key, current));
        }
    }
}

/// The selected chart's focusable accessibility surface, registered while it is painted.
fn surface_focus_key(wb: u64, window: u64, id: u32) -> egui::Id {
    egui::Id::unique(("chart_surface_focus_id", wb, window, id))
}

/// The focusable surface widget id for chart `id`, if it was drawn this frame.
pub(crate) fn surface_focus_target(ctx: &egui::Context, id: u32) -> Option<egui::Id> {
    let (wb, window) = element_scope(ctx);
    ctx.data_mut(|d| d.get_temp::<egui::Id>(surface_focus_key(wb, window, id)))
}

/// The visible screen rectangle of a chart's accessibility surface: both the chart rect and the
/// cell area are mirrored into screen coordinates on a right-to-left sheet.
fn accessible_surface_rect(geo: &Geo, rect: Rect) -> Rect {
    geo.mirror_rect(rect).intersect(geo.mirror_rect(geo.cells))
}

/// Gives the selected chart a focusable accessible surface whose name carries its selected
/// element, so arrow-key cycling reaches the accessibility tree even with the pane closed.
pub(crate) fn register_accessible_chart(app: &SheetApp, ui: &mut egui::Ui, geo: &Geo, sh: &Sheet) {
    let (wb, window) = element_scope(ui.ctx());
    let Some(id) = app.selected_chart() else { return };
    let key = surface_focus_key(wb, window, id);
    let visible = !app.session.active().is_some_and(|d| objects_hidden(&d.wb))
        && sh.charts.iter().any(|chart| chart.id == id)
        && object_rect(geo, sh, ObjRef::new(ObjKind::Chart, id)).is_some_and(|rect| {
            let visible = accessible_surface_rect(geo, rect);
            if visible.width() <= 0.0 || visible.height() <= 0.0 {
                false
            } else {
                let target = egui::Id::unique(("chart_surface", wb, window, id));
                let element = selected_element(ui.ctx(), id);
                let label = format!("{}: {}", crate::widgets::tr(ui, "Chart"), crate::widgets::tr(ui, element.label()));
                let response = ui.interact(visible, target, egui::Sense::focusable_noninteractive());
                response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Image, true, label.clone()));
                ui.ctx().accesskit_node_builder(target, |node| node.set_live(egui::accesskit::Live::Polite));
                ui.ctx().data_mut(|d| d.insert_temp(key, target));
                true
            }
        });
    if !visible {
        ui.ctx().data_mut(|d| d.remove::<egui::Id>(key));
    }
}

/// The colours series `i` is drawn with: its palette colour plus any explicit formatting overrides.
fn series_colors(chart: &gridcraft_engine::model::Chart, data: &gridcraft_chart::ChartData, i: usize) -> Vec<[u8; 4]> {
    let mut colors = data.series.get(i).map(|s| vec![s.color]).unwrap_or_default();
    if let Some(style) = chart.format.series.get(&i) {
        colors.extend([style.fill_color, style.line_color, style.marker_fill, style.marker_border_color].into_iter().flatten());
    }
    colors
}

/// The box a drawable primitive covers, or `None` for text and a primitive with no extent.
fn geometry_bounds(prim: &Prim) -> Option<Rect> {
    match prim {
        Prim::Rect { x, y, w, h, .. } => Some(Rect::from_min_size(pos2(*x, *y), vec2(*w, *h))),
        Prim::Circle { cx, cy, r, .. } => Some(Rect::from_center_size(pos2(*cx, *cy), vec2(r * 2.0, r * 2.0))),
        Prim::Wedge { cx, cy, r_outer, .. } => Some(Rect::from_center_size(pos2(*cx, *cy), vec2(r_outer * 2.0, r_outer * 2.0))),
        Prim::Line { pts, .. } | Prim::Polygon { pts, .. } => Some(points_bounds(pts)),
        Prim::Image { x, y, w, h, .. } => Some(Rect::from_min_size(pos2(*x, *y), vec2(*w, *h))),
        _ => None,
    }
}

/// Bounds from this frame's primitives, shared by hit testing and selection painting.
fn element_bounds(
    painter: &Painter,
    chart: &gridcraft_engine::model::Chart,
    data: &gridcraft_chart::ChartData,
    drawing: &Drawing,
    element: ChartElement,
    fallback: Rect,
) -> Rect {
    let prims = &drawing.prims;
    if let ChartElement::Series(i) = element {
        // The renderer says which series drew each primitive, so a series' bounds are its own
        // geometry even when a second series is drawn in the same colour.
        let owned = drawing.prims.iter().enumerate().fold(Rect::NOTHING, |all, (index, primitive)| {
            if drawing.owner(index) != Some(i) {
                return all;
            }
            geometry_bounds(primitive).map_or(all, |rect| all.union(rect))
        });
        if owned != Rect::NOTHING {
            return owned;
        }
        // Nothing recorded an owner (a chart the renderer draws without series geometry): match the
        // series' colours, which is what the pane did before primitives carried ownership.
        let colors = series_colors(chart, data, i);
        return drawing.prims.iter().fold(Rect::NOTHING, |all, primitive| {
            let (color, rect) = match primitive {
                Prim::Line { pts, color, .. } => (*color, points_bounds(pts)),
                Prim::Polygon { pts, fill, stroke } => (if fill[3] == 0 { stroke.map(|s| s.0).unwrap_or(*fill) } else { *fill }, points_bounds(pts)),
                Prim::Circle { cx, cy, r, fill, stroke } => {
                    (fill.or_else(|| stroke.map(|s| s.0)).unwrap_or_default(), Rect::from_center_size(pos2(*cx, *cy), vec2(r * 2.0, r * 2.0)))
                }
                Prim::Rect { x, y, w, h, fill: Some(fill), .. } => (*fill, Rect::from_min_size(pos2(*x, *y), vec2(*w, *h))),
                _ => return all,
            };
            if colors.iter().any(|c| c[..3] == color[..3]) { all.union(rect) } else { all }
        });
    }
    if element == ChartElement::Gridlines {
        let colors: Vec<[u8; 4]> = [Some([0xD9, 0xD9, 0xD9, 0xFF]), chart.format.horizontal_gridline.color, chart.format.vertical_gridline.color]
            .into_iter()
            .flatten()
            .collect();
        drawing.prims.iter().fold(Rect::NOTHING, |all, primitive| {
            let (color, rect) = match primitive {
                Prim::Line { pts, color, .. } => (*color, points_bounds(pts)),
                Prim::Polygon { pts, fill, stroke } => (if fill[3] == 0 { stroke.map(|s| s.0).unwrap_or(*fill) } else { *fill }, points_bounds(pts)),
                Prim::Circle { cx, cy, r, fill, stroke } => {
                    (fill.or_else(|| stroke.map(|s| s.0)).unwrap_or_default(), Rect::from_center_size(pos2(*cx, *cy), vec2(r * 2.0, r * 2.0)))
                }
                Prim::Rect { x, y, w, h, fill: Some(fill), .. } => (*fill, Rect::from_min_size(pos2(*x, *y), vec2(*w, *h))),
                _ => return all,
            };
            if colors.iter().any(|c| c[..3] == color[..3]) { all.union(rect) } else { all }
        })
    } else if matches!(
        element,
        ChartElement::Legend
            | ChartElement::TrendlineText
            | ChartElement::Title
            | ChartElement::XAxis
            | ChartElement::YAxis
            | ChartElement::XAxisTitle
            | ChartElement::YAxisTitle
            | ChartElement::DataLabels
    ) {
        let role = match element {
            ChartElement::Legend => "legend",
            ChartElement::TrendlineText => "trendline",
            ChartElement::Title => "title",
            ChartElement::XAxis => "x_axis",
            ChartElement::YAxis => "y_axis",
            ChartElement::XAxisTitle => "x_axis_title",
            ChartElement::YAxisTitle => "y_axis_title",
            _ => "data_labels",
        };
        let text_group = prims.iter().fold(Rect::NOTHING, |group, primitive| match primitive {
            Prim::Text { x, y, text, size, bold, format, align, valign, rotation, role: text_role, .. } if text_role == role => {
                let text_size = painter.layout_no_wrap(text.clone(), text_font(format, *size, *bold), Color32::BLACK).size();
                let ax = match align {
                    HAlign::Left => 0.0,
                    HAlign::Center => 0.5,
                    HAlign::Right => 1.0,
                };
                let ay = match valign {
                    VAlign::Top => 0.0,
                    VAlign::Middle => 0.5,
                    VAlign::Bottom => 1.0,
                };
                let local = Rect::from_min_size(pos2(-text_size.x * ax, -text_size.y * ay), text_size);
                let (sin, cos) = rotation.sin_cos();
                [local.left_top(), local.right_top(), local.right_bottom(), local.left_bottom()]
                    .into_iter()
                    .fold(Rect::NOTHING, |rect, point| {
                        let point = pos2(*x + point.x * cos - point.y * sin, *y + point.x * sin + point.y * cos);
                        rect.union(Rect::from_min_max(point, point))
                    })
                    .union(group)
            }
            _ => group,
        });
        if element == ChartElement::Legend && text_group != Rect::NOTHING {
            // The placed group includes its panel, which starts left of the first swatch; the
            // drag origin must use that same origin or a filled overlay legend jumps on drag.
            let panel =
                prims.iter().enumerate().filter(|(i, _)| drawing.is_legend(*i)).fold(Rect::NOTHING, |group, (_, primitive)| match primitive {
                    Prim::Rect { x, y, w, h, .. } | Prim::Image { x, y, w, h, .. } => group.union(Rect::from_min_size(pos2(*x, *y), vec2(*w, *h))),
                    _ => group,
                });
            let text_group = text_group.union(panel);
            prims.iter().enumerate().filter(|(i, _)| drawing.is_legend(*i)).map(|(_, primitive)| primitive).fold(text_group, |group, primitive| {
                let swatch = match primitive {
                    Prim::Rect { x, y, w, h, .. } if *w <= 24.0 && *h <= 24.0 => Some(Rect::from_min_size(pos2(*x, *y), vec2(*w, *h))),
                    Prim::Circle { cx, cy, r, .. } if *r <= 12.0 => Some(Rect::from_center_size(pos2(*cx, *cy), vec2(*r * 2.0, *r * 2.0))),
                    Prim::Line { pts, .. } | Prim::Polygon { pts, .. } => {
                        let rect = points_bounds(pts);
                        (rect.width() <= 24.0 && rect.height() <= 24.0).then_some(rect)
                    }
                    _ => None,
                };
                swatch.filter(|rect| text_group.expand(20.0).intersects(*rect)).map_or(group, |rect| group.union(rect))
            })
        } else if text_group == Rect::NOTHING {
            fallback
        } else {
            text_group
        }
    } else if element == ChartElement::PlotArea {
        prims
            .iter()
            .find_map(|primitive| match primitive {
                Prim::Rect { x, y, w, h, fill, .. }
                    if *fill == chart.format.plot_area.fill
                        && *w < chart.anchor.width
                        && *w > chart.anchor.width * 0.3
                        && *h > chart.anchor.height * 0.2 =>
                {
                    Some(Rect::from_min_size(pos2(*x, *y), vec2(*w, *h)))
                }
                _ => None,
            })
            .unwrap_or(fallback)
    } else {
        fallback
    }
}

fn refresh_element_bounds(
    painter: &Painter,
    chart: &gridcraft_engine::model::Chart,
    data: &gridcraft_chart::ChartData,
    drawing: &Drawing,
    element: ChartElement,
    previous: Rect,
) -> Rect {
    let bounds = element_bounds(painter, chart, data, drawing, element, previous);
    let key = bounds_id(painter.ctx(), chart.id);
    painter.ctx().data_mut(|d| d.insert_temp(key, (element, bounds)));
    bounds
}

/// Returns the selected element's current-frame bounds, populating the cache when selection came
/// from the keyboard or the format-pane combo rather than a pointer hit test.
fn selected_element_bounds(
    painter: &Painter,
    chart: &gridcraft_engine::model::Chart,
    data: &gridcraft_chart::ChartData,
    drawing: &Drawing,
) -> Option<(ChartElement, Rect)> {
    let element = selected_element(painter.ctx(), chart.id);
    let id = bounds_id(painter.ctx(), chart.id);
    let cached = painter
        .ctx()
        .data_mut(|d| d.get_temp::<(ChartElement, Rect)>(id))
        .filter(|(cached_element, rect)| *cached_element == element && rect.is_finite());
    if let Some(cached) = cached {
        return Some(cached);
    }
    let bounds = element_bounds(painter, chart, data, drawing, element, Rect::NOTHING);
    if !bounds.is_finite() {
        return None;
    }
    painter.ctx().data_mut(|d| d.insert_temp(id, (element, bounds)));
    Some((element, bounds))
}

/// Hit test the primitives actually painted, including point markers, bars, lines and labels.
pub(crate) fn element_at(ui: &egui::Ui, wb: &Workbook, si: usize, chart: &gridcraft_engine::model::Chart, rect: Rect, point: Pos2) -> ChartElement {
    let z = rect.width() / chart.anchor.width.max(1.0);
    let data = gridcraft_chart::resolve(wb, si, chart);
    let labels = gridcraft_chart::ChartLabels { cumulative: crate::i18n::current(ui.ctx()).tr("Cumulative %") };
    let drawing = gridcraft_chart::render_drawing_with_labels(
        chart,
        &data,
        chart.anchor.width,
        chart.anchor.height,
        &EguiMeasure { painter: ui.painter(), z },
        &labels,
    );
    let prims = &drawing.prims;
    let p = (point - rect.min) / z.max(0.01);
    let near = |pts: &[[f32; 2]]| {
        pts.windows(2).any(|w| {
            let a = egui::vec2(w[0][0], w[0][1]);
            let b = egui::vec2(w[1][0], w[1][1]);
            let ab = b - a;
            let t = ((p - a).dot(ab) / ab.length_sq().max(0.001)).clamp(0.0, 1.0);
            (p - a - ab * t).length() <= 5.0 / z.max(0.25)
        })
    };
    let polygon_contains = |pts: &[[f32; 2]]| {
        let mut inside = false;
        for (a, b) in pts.iter().zip(pts.iter().cycle().skip(1)).take(pts.len()) {
            if (a[1] > p.y) != (b[1] > p.y) && p.x < (b[0] - a[0]) * (p.y - a[1]) / (b[1] - a[1]) + a[0] {
                inside = !inside;
            }
        }
        inside
    };
    for (index, prim) in prims.iter().enumerate().rev() {
        let bounds = match prim {
            Prim::Rect { x, y, w, h, .. } => Rect::from_min_size(pos2(*x, *y), vec2(*w, *h)),
            Prim::Circle { cx, cy, r, .. } => Rect::from_center_size(pos2(*cx, *cy), vec2(*r * 2.0, *r * 2.0)),
            Prim::Wedge { cx, cy, r_outer, .. } => Rect::from_center_size(pos2(*cx, *cy), vec2(*r_outer * 2.0, *r_outer * 2.0)),
            Prim::Line { pts, .. } | Prim::Polygon { pts, .. } => {
                pts.iter().fold(Rect::NOTHING, |r, p| r.union(Rect::from_min_max(pos2(p[0], p[1]), pos2(p[0], p[1]))))
            }
            Prim::Image { x, y, w, h, .. } => Rect::from_min_size(pos2(*x, *y), vec2(*w, *h)),
            Prim::Text { x, y, text, size, bold, format, align, valign, rotation, .. } => {
                let sz = ui.painter().layout_no_wrap(text.clone(), text_font(format, *size, *bold), Color32::BLACK).size();
                let ax = match align {
                    HAlign::Left => 0.0,
                    HAlign::Center => 0.5,
                    HAlign::Right => 1.0,
                };
                let ay = match valign {
                    VAlign::Top => 0.0,
                    VAlign::Middle => 0.5,
                    VAlign::Bottom => 1.0,
                };
                let local = Rect::from_min_size(pos2(-sz.x * ax, -sz.y * ay), sz);
                let (s, c) = rotation.sin_cos();
                [local.left_top(), local.right_top(), local.right_bottom(), local.left_bottom()].into_iter().fold(Rect::NOTHING, |r, p| {
                    let p = pos2(*x + p.x * c - p.y * s, *y + p.x * s + p.y * c);
                    r.union(Rect::from_min_max(p, p))
                })
            }
        };
        let bounds_key = bounds_id(ui.ctx(), chart.id);
        let remember = |element| {
            let bounds = element_bounds(ui.painter(), chart, &data, &drawing, element, bounds);
            select_element(ui.ctx(), chart.id, element);
            ui.ctx().data_mut(|d| d.insert_temp(bounds_key, (element, bounds)));
            element
        };
        // Whether the point landed on this primitive: the arms below test that before yielding a
        // colour, and ownership must not claim a primitive the click missed.
        let mut hit = false;
        let color = match prim {
            Prim::Text { x, y, text, size, bold, format, align, valign, rotation, role, .. } => {
                let font = text_font(format, *size, *bold);
                let sz = ui.painter().layout_no_wrap(text.clone(), font, Color32::BLACK).size();
                let ax = match align {
                    HAlign::Left => 0.0,
                    HAlign::Center => 0.5,
                    HAlign::Right => 1.0,
                };
                let ay = match valign {
                    VAlign::Top => 0.0,
                    VAlign::Middle => 0.5,
                    VAlign::Bottom => 1.0,
                };
                let delta = p - vec2(*x, *y);
                let (s, c) = rotation.sin_cos();
                let local = pos2(delta.x * c + delta.y * s, -delta.x * s + delta.y * c);
                if !Rect::from_min_size(pos2(-sz.x * ax, -sz.y * ay), sz).expand(3.0).contains(local) {
                    continue;
                }
                let element = match role.as_str() {
                    "title" => ChartElement::Title,
                    "legend" => ChartElement::Legend,
                    "x_axis" => ChartElement::XAxis,
                    "y_axis" => ChartElement::YAxis,
                    "x_axis_title" => ChartElement::XAxisTitle,
                    "y_axis_title" => ChartElement::YAxisTitle,
                    "trendline" => ChartElement::TrendlineText,
                    "data_table" => continue,
                    _ => ChartElement::DataLabels,
                };
                return remember(element);
            }
            Prim::Circle { cx, cy, r, fill, stroke } if (p - vec2(*cx, *cy)).length() <= r + 4.0 => {
                hit = true;
                fill.or_else(|| stroke.map(|(c, _)| c))
            }
            Prim::Rect { x, y, w, h, .. } if drawing.is_legend(index) && Rect::from_min_size(pos2(*x, *y), vec2(*w, *h)).contains(p.to_pos2()) => {
                return remember(ChartElement::Legend);
            }
            Prim::Rect { x, y, w, h, fill, .. }
                if drawing.owner(index).is_none()
                    && *fill == chart.format.plot_area.fill
                    && *w < chart.anchor.width
                    && *w > chart.anchor.width * 0.3
                    && *h > chart.anchor.height * 0.2
                    && Rect::from_min_size(pos2(*x, *y), vec2(*w, *h)).contains(p.to_pos2()) =>
            {
                return remember(ChartElement::PlotArea);
            }
            Prim::Rect { x, y, w, h, fill, .. }
                if (drawing.owner(index).is_some() || *w < chart.anchor.width * 0.95)
                    && Rect::from_min_size(pos2(*x, *y), vec2(*w, *h)).contains(p.to_pos2()) =>
            {
                hit = true;
                *fill
            }
            Prim::Polygon { pts, fill, stroke } if near(pts) || polygon_contains(pts) => {
                hit = true;
                if fill[3] == 0 { stroke.map(|(c, _)| c) } else { Some(*fill) }
            }
            Prim::Wedge { cx, cy, r_outer, r_inner, a0, a1, fill, stroke } => {
                // Angles run clockwise from 12 o'clock, like the chart crate's wedges.
                let d = p - vec2(*cx, *cy);
                let radius = d.length();
                let inside_radii = radius <= *r_outer + 4.0 && (*r_inner <= 0.0 || radius + 4.0 >= *r_inner);
                let start = a0.rem_euclid(std::f32::consts::TAU);
                let sweep = (a1 - a0).clamp(-std::f32::consts::TAU, std::f32::consts::TAU);
                let angle = d.x.atan2(-d.y).rem_euclid(std::f32::consts::TAU);
                let delta =
                    if sweep >= 0.0 { (angle - start).rem_euclid(std::f32::consts::TAU) } else { (start - angle).rem_euclid(std::f32::consts::TAU) };
                if inside_radii && delta <= sweep.abs() + 0.05 {
                    hit = true;
                    if fill[3] == 0 { stroke.map(|(c, _)| c) } else { Some(*fill) }
                } else {
                    None
                }
            }
            // A picture-filled bar is an image rather than a coloured rect: it selects through the
            // series that drew it. A background picture has no owner, so it stays the chart area's.
            Prim::Image { clip, .. } if bounds.contains(p.to_pos2()) && clip.as_ref().is_none_or(|c| c.len() < 3 || polygon_contains(c)) => {
                hit = true;
                // A data label's picture fill inherits the owning series but selects the label
                // before ownership can claim the image.
                if drawing.is_data_label(index) {
                    return remember(ChartElement::DataLabels);
                }
                if let Some(i) = drawing.owner(index) {
                    return remember(ChartElement::Series(i));
                }
                // An overlaid legend's picture fill has no series owner: select the legend before
                // the plot-area picture branch can claim it.
                if drawing.is_legend(index) {
                    return remember(ChartElement::Legend);
                }
                if chart.format.plot_area.picture.is_some() && chart.format.chart_area.picture.is_none() {
                    return remember(ChartElement::PlotArea);
                }
                None
            }
            Prim::Line { pts, color, .. } if near(pts) => {
                hit = true;
                // A legend marker/swatch line is legend chrome even when it reuses an axis or
                // gridline colour; classify it before the colour fallback below.
                if drawing.is_legend(index) {
                    return remember(ChartElement::Legend);
                }
                // Ownership wins first: a series' own line selects the series even when it
                // shares a colour with the gridlines or an axis. The colour match below serves
                // only lines no series owns (gridlines, axes, unbracketed decorations).
                if drawing.owner(index).is_none() {
                    let axis_colors = [
                        chart.format.x_axis.line.color,
                        chart.format.y_axis.line.color,
                        chart.format.x_axis.tick_line.color,
                        chart.format.y_axis.tick_line.color,
                    ];
                    if !axis_colors.contains(&Some(*color))
                        && (*color == [0xD9, 0xD9, 0xD9, 0xFF]
                            || [chart.format.horizontal_gridline.color, chart.format.vertical_gridline.color].contains(&Some(*color)))
                    {
                        return remember(ChartElement::Gridlines);
                    }
                    let x_axis = [chart.format.x_axis.line.color, chart.format.x_axis.tick_line.color].contains(&Some(*color));
                    let y_axis = [chart.format.y_axis.line.color, chart.format.y_axis.tick_line.color].contains(&Some(*color));
                    if *color == [0xBF, 0xBF, 0xBF, 0xFF] || x_axis || y_axis {
                        return remember(if x_axis {
                            ChartElement::XAxis
                        } else if y_axis {
                            ChartElement::YAxis
                        } else if pts.first().zip(pts.last()).is_some_and(|(a, b)| (b[0] - a[0]).abs() > (b[1] - a[1]).abs()) {
                            ChartElement::XAxis
                        } else {
                            ChartElement::YAxis
                        });
                    }
                }
                Some(*color)
            }
            _ => None,
        };
        // A legend swatch carries a series' colour (or a variation of it), so its role wins over
        // ownership and the colour fallback: clicking it selects the legend.
        if hit && drawing.is_legend(index) {
            return remember(ChartElement::Legend);
        }
        // Ownership first: two series drawn in the same colour still select apart. The colour match
        // below only serves primitives the renderer left unbracketed (a trendline).
        // A primitive the click missed claims nothing: without the hit test, the first owned shape
        // in reverse draw order would win over the title text the pointer is actually on.
        if hit && drawing.is_data_label(index) {
            return remember(ChartElement::DataLabels);
        }
        if hit
            && matches!(prim, Prim::Rect { .. } | Prim::Circle { .. } | Prim::Polygon { .. } | Prim::Line { .. } | Prim::Wedge { .. })
            && let Some(i) = drawing.owner(index)
        {
            return remember(ChartElement::Series(i));
        }
        if let Some(color) = color
            && let Some(i) = data.series.iter().enumerate().rposition(|(i, s)| {
                s.color[..3] == color[..3]
                    || chart.format.series.get(&i).is_some_and(|s| {
                        [s.fill_color, s.line_color, s.marker_fill, s.marker_border_color].into_iter().flatten().any(|c| c[..3] == color[..3])
                    })
            })
        {
            return remember(ChartElement::Series(i));
        }
    }
    ChartElement::ChartArea
}

fn points_bounds(points: &[[f32; 2]]) -> Rect {
    points.iter().fold(Rect::NOTHING, |bounds, p| bounds.union(Rect::from_min_max(pos2(p[0], p[1]), pos2(p[0], p[1]))))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SeriesSelectionMark {
    Shape(Rect),
    Point(Pos2),
    Wedge { cx: f32, cy: f32, r_outer: f32, r_inner: f32, a0: f32, a1: f32 },
}

/// Returns per-datum geometry for the active series rather than one confusing frame around its
/// entire plot-area extent: the primitives the renderer attributed to that series, so two series
/// sharing a colour get different marks and a picture-filled bar gets its own. A series that owns
/// nothing (nothing in the drawing records an owner) falls back to matching the series' colours.
fn series_selection_marks(drawing: &Drawing, colors: &[[u8; 4]], series: usize) -> Vec<SeriesSelectionMark> {
    let owned = drawing.prims.iter().enumerate().any(|(i, _)| drawing.owner(i) == Some(series));
    let takes = |i: usize| !owned || drawing.owner(i) == Some(series);
    let matches = |color: [u8; 4]| colors.iter().any(|candidate| candidate[..3] == color[..3]);
    let mut marks = Vec::new();
    let mut tiles = Vec::new();
    // The renderer records one range per picture-filled datum: its tiles cover exactly that
    // datum's box, so the mark needs no comparisons against the chart's other bars or slices.
    let mut group = 0usize;
    let mut i = 0usize;
    while i < drawing.prims.len() {
        if let Some(&(from, to)) = drawing.tiles.get(group).filter(|&&(from, _)| from == i) {
            let to = to.min(drawing.prims.len());
            if takes(i) {
                let covered = drawing.prims[from..to].iter().fold(Rect::NOTHING, |all, prim| match prim {
                    Prim::Image { x, y, w, h, .. } => all.union(Rect::from_min_size(pos2(*x, *y), vec2(*w, *h))),
                    _ => all,
                });
                if covered != Rect::NOTHING {
                    marks.push(SeriesSelectionMark::Shape(covered));
                }
            }
            group += 1;
            i = to.max(i + 1);
            continue;
        }
        let prim = &drawing.prims[i];
        if takes(i) {
            match prim {
                // An image outside a tracked tile range (an effect layer, or a drawing built
                // without the renderer's ranges): keep merging them into the boxes they cover.
                Prim::Image { x, y, w, h, .. } => tiles.push(Rect::from_min_size(pos2(*x, *y), vec2(*w, *h))),
                Prim::Rect { x, y, w, h, fill: Some(fill), .. } if owned || matches(*fill) => {
                    marks.push(SeriesSelectionMark::Shape(Rect::from_min_size(pos2(*x, *y), vec2(*w, *h))));
                }
                Prim::Circle { cx, cy, fill, stroke, .. }
                    if owned || fill.is_some_and(matches) || stroke.is_some_and(|(color, _)| matches(color)) =>
                {
                    marks.push(SeriesSelectionMark::Point(pos2(*cx, *cy)));
                }
                Prim::Wedge { cx, cy, r_outer, r_inner, a0, a1, fill, .. } if owned || matches(*fill) => {
                    marks.push(SeriesSelectionMark::Wedge { cx: *cx, cy: *cy, r_outer: *r_outer, r_inner: *r_inner, a0: *a0, a1: *a1 });
                }
                Prim::Polygon { pts, fill, stroke } if owned || matches(*fill) || stroke.is_some_and(|(color, _)| matches(color)) => {
                    // Small polygons are marker glyphs (triangles/diamonds); large ones are filled
                    // series such as areas, whose smoothed paths can contain many interpolated points.
                    let bounds = points_bounds(pts);
                    if bounds.width() <= 24.0 && bounds.height() <= 24.0 {
                        marks.push(SeriesSelectionMark::Point(bounds.center()));
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    marks.extend(merge_tiles(tiles).into_iter().map(SeriesSelectionMark::Shape));
    marks
}

/// Merged boxes of one picture's tiles: tiles that touch become one box, so a tiled fill is marked
/// as the shape it covers rather than as a grid of frames.
fn merge_tiles(mut tiles: Vec<Rect>) -> Vec<Rect> {
    let mut changed = true;
    while changed {
        changed = false;
        for i in 0..tiles.len() {
            let Some(j) = (i + 1..tiles.len()).find(|&j| tiles[i].expand(0.01).intersects(tiles[j])) else { continue };
            tiles[i] = tiles[i].union(tiles[j]);
            tiles.remove(j);
            changed = true;
            break;
        }
    }
    tiles
}

/// The bounds highlight drawn for a selected series whose mark list is empty (a line series
/// without markers), in the painter's space.
fn series_bounds_highlight(marks: &[SeriesSelectionMark], bounds: Rect, origin: Pos2, z: f32) -> Option<Rect> {
    marks.is_empty().then(|| Rect::from_min_max(origin + bounds.min.to_vec2() * z, origin + bounds.max.to_vec2() * z).expand(3.0))
}

/// Paints a selected series' marks, falling back to its bounds when the series draws no shape or
/// point mark (a line-only series), so the selection stays visible.
fn paint_series_or_bounds(p: &Painter, marks: &[SeriesSelectionMark], bounds: Rect, origin: Pos2, z: f32) {
    if let Some(rect) = series_bounds_highlight(marks, bounds, origin, z) {
        p.rect_stroke(rect, 0.0, Stroke::new(1.5, Tokens::get(p.ctx()).accent), StrokeKind::Outside);
    } else {
        paint_series_selection(p, marks, origin, z);
    }
}

fn paint_series_selection(p: &Painter, marks: &[SeriesSelectionMark], origin: Pos2, z: f32) {
    let accent = Tokens::get(p.ctx()).accent;
    for mark in marks {
        match mark {
            SeriesSelectionMark::Shape(bounds) => {
                let bounds = Rect::from_min_max(origin + bounds.min.to_vec2() * z, origin + bounds.max.to_vec2() * z).expand(2.0);
                p.rect_stroke(bounds, 0.0, Stroke::new(1.5, accent), StrokeKind::Outside);
            }
            SeriesSelectionMark::Point(point) => {
                let center = origin + point.to_vec2() * z;
                let bounds = Rect::from_center_size(center, vec2(7.0, 7.0));
                p.rect_filled(bounds, 1.0, Color32::WHITE);
                p.rect_stroke(bounds, 1.0, Stroke::new(1.25, accent), StrokeKind::Outside);
            }
            SeriesSelectionMark::Wedge { cx, cy, r_outer, r_inner, a0, a1 } => {
                const SEGMENTS: usize = 32;
                let at = |angle: f32, radius: f32| origin + vec2(cx + radius * angle.sin(), cy - radius * angle.cos()) * z;
                let mut pts: Vec<Pos2> = (0..=SEGMENTS).map(|i| at(a0 + (a1 - a0) * i as f32 / SEGMENTS as f32, *r_outer)).collect();
                if *r_inner > 0.0 {
                    pts.extend((0..=SEGMENTS).rev().map(|i| at(a0 + (a1 - a0) * i as f32 / SEGMENTS as f32, *r_inner)));
                } else {
                    pts.push(origin + vec2(*cx, *cy) * z);
                }
                p.add(egui::Shape::closed_line(pts, Stroke::new(1.5, accent)));
            }
        }
    }
}

struct EguiMeasure<'a> {
    painter: &'a Painter,
    z: f32,
}

impl gridcraft_chart::Measure for EguiMeasure<'_> {
    fn text_width(&self, text: &str, size: f32, bold: bool) -> f32 {
        let font = if bold { theme::ui_bold(size * self.z) } else { theme::ui_font(size * self.z) };
        self.painter.layout_no_wrap(text.to_string(), font, Color32::BLACK).size().x / self.z.max(0.01)
    }

    fn text_width_font(&self, text: &str, size: f32, bold: bool, family: Option<&str>) -> f32 {
        let Some(family) = family else { return self.text_width(text, size, bold) };
        let id = egui::FontId::new(size * self.z, theme::cell_family(family, bold, false));
        self.painter.layout_no_wrap(text.to_string(), id, Color32::BLACK).size().x / self.z.max(0.01)
    }
}

/// Paints `chart` (not necessarily on the sheet: the Recommended Charts preview) scaled to fit
/// `rect`.
pub fn paint_chart(p: &Painter, rect: Rect, wb: &Workbook, sheet: usize, chart: &gridcraft_engine::model::Chart) {
    let (w, h) = (chart.anchor.width.max(1.0), chart.anchor.height.max(1.0));
    let z = (rect.width() / w).min(rect.height() / h);
    if !(z.is_finite() && z > 0.0) {
        return;
    }
    let origin = rect.center() - vec2(w * z, h * z) / 2.0;
    let data = gridcraft_chart::resolve(wb, sheet, chart);
    let m = EguiMeasure { painter: p, z };
    let labels = gridcraft_chart::ChartLabels { cumulative: crate::i18n::current(p.ctx()).tr("Cumulative %") };
    let prims = gridcraft_chart::render_drawing_with_labels(chart, &data, w, h, &m, &labels).prims;
    paint_prims(&p.with_clip_rect(rect.intersect(p.clip_rect())), origin, &prims, z);
}

// Picture fills are encoded bytes inside a prim, which the chart cache may keep for many frames.
// Decoding them per frame would cost more than the whole chart render, so textures live in a
// context-local cache keyed by payload content (hash + length) and bounded by bytes.

/// Larger images are not decoded: the header is read before anything is allocated for them.
const MAX_IMAGE_SIDE: u32 = gridcraft_chart::MAX_PICTURE_SIDE;
const MAX_IMAGE_PIXELS: u64 = gridcraft_chart::MAX_PICTURE_PIXELS;
const MAX_IMAGE_DECODE_BYTES: u64 = gridcraft_chart::MAX_PICTURE_DECODE_BYTES;
/// Textures kept across all chart images, dropping the least recently painted first.
const MAX_IMAGE_CACHE_BYTES: usize = 64 * 1024 * 1024;
const MAX_IMAGE_CACHE_ITEMS: usize = 2048;

/// Identifies an image by its encoded content, so equal bytes share one texture even when they
/// arrive from different prims (a tiled picture fill lays out many prims over one payload).
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
struct ImageKey {
    hash: u64,
    len: usize,
}

struct ImageEntry {
    /// `None` when the bytes can't be decoded: kept, so they aren't tried again every frame.
    texture: Option<TextureHandle>,
    bytes: usize,
    used: u64,
}

#[derive(Default)]
struct ImageCache {
    entries: HashMap<ImageKey, ImageEntry>,
    bytes: usize,
    /// Payloads hashed and looked up, and textures uploaded; tests watch the per-paint work.
    #[cfg(test)]
    resolves: usize,
    #[cfg(test)]
    uploads: usize,
}

impl ImageCache {
    fn texture(&mut self, ctx: &egui::Context, max_side: usize, data: &[u8]) -> Option<TextureHandle> {
        let frame = ctx.cumulative_frame_nr();
        #[cfg(test)]
        {
            self.resolves += 1;
        }
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        data.hash(&mut hasher);
        let key = ImageKey { hash: hasher.finish(), len: data.len() };
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.used = frame;
            return entry.texture.clone();
        }
        let decoded = decode_image(data).and_then(|image| fit_texture(image, max_side));
        let bytes = decoded.as_ref().map_or(0, |image| image.pixels.len().saturating_mul(4));
        // Evict entries not painted this frame, so everything on screen survives the budget.
        while self.entries.len() >= MAX_IMAGE_CACHE_ITEMS || self.bytes.saturating_add(bytes) > MAX_IMAGE_CACHE_BYTES {
            let oldest = self.entries.iter().filter(|(_, e)| e.used.saturating_add(1) < frame).min_by_key(|(_, e)| e.used).map(|(key, _)| *key);
            let Some(oldest) = oldest else { break };
            if let Some(entry) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(entry.bytes);
            }
        }
        let texture = decoded.map(|image| {
            #[cfg(test)]
            {
                self.uploads += 1;
            }
            ctx.load_texture(format!("chart image {:016x}", key.hash), image, egui::TextureOptions::LINEAR)
        });
        // A frame with more images than the budget allows still gets its textures, but they are
        // not retained over it.
        if self.entries.len() < MAX_IMAGE_CACHE_ITEMS && self.bytes.saturating_add(bytes) <= MAX_IMAGE_CACHE_BYTES {
            self.bytes = self.bytes.saturating_add(bytes);
            self.entries.insert(key, ImageEntry { texture: texture.clone(), bytes, used: frame });
        }
        texture
    }
}

/// Returns the context-local shared cache of chart-image textures.
fn image_cache(ctx: &egui::Context) -> Arc<Mutex<ImageCache>> {
    ctx.data_mut(|data| data.get_temp_mut_or_default::<Arc<Mutex<ImageCache>>>(egui::Id::unique("gridcraft.chart_images")).clone())
}

fn image_texture(ctx: &egui::Context, data: &[u8]) -> Option<TextureHandle> {
    // Read the backend's limit before taking the cache's lock, so no egui call runs under it.
    let max_side = ctx.input(|input| input.max_texture_side).max(1);
    image_cache(ctx).lock().unwrap_or_else(std::sync::PoisonError::into_inner).texture(ctx, max_side, data)
}

/// Textures resolved during one paint, keyed by the picture's allocation.
///
/// A tiled picture fill lays many prims over one shared `Arc`, so this keeps the payload hashed,
/// decoded and uploaded once for the whole paint instead of once per tile, and every tile reuses
/// that one texture even when the persistent cache declines to retain the picture (its byte budget
/// is full, or the image is bigger than the budget). The prims hold their payloads for the duration
/// of the paint, which is what makes an allocation address a safe key here.
#[derive(Default)]
struct PaintTextures {
    painted: HashMap<usize, Option<TextureHandle>>,
}

impl PaintTextures {
    fn texture(&mut self, ctx: &egui::Context, data: &std::sync::Arc<Vec<u8>>) -> Option<TextureHandle> {
        let at = std::sync::Arc::as_ptr(data) as usize;
        if let Some(found) = self.painted.get(&at) {
            return found.clone();
        }
        let found = image_texture(ctx, data);
        self.painted.insert(at, found.clone());
        found
    }
}

/// Shrinks a decoded picture to the largest size the active backend accepts as a texture.
///
/// `Context::load_texture` debug-asserts against this limit, and a backend with a smaller one than
/// the picture has cannot upload it at all, so an oversized picture is fitted to it here. A picture
/// already inside the limit is uploaded untouched.
fn fit_texture(image: egui::ColorImage, max_side: usize) -> Option<egui::ColorImage> {
    let (w, h) = (image.width(), image.height());
    if w <= max_side && h <= max_side {
        return Some(image);
    }
    let scale = (max_side as f32 / w as f32).min(max_side as f32 / h as f32);
    let (tw, th) = (((w as f32 * scale).floor() as usize).max(1).min(max_side), ((h as f32 * scale).floor() as usize).max(1).min(max_side));
    let rgba: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_srgba_unmultiplied()).collect();
    let source = image::RgbaImage::from_raw(w as u32, h as u32, rgba)?;
    let resized = image::imageops::resize(&source, tw as u32, th as u32, image::imageops::FilterType::Triangle);
    Some(egui::ColorImage::from_rgba_unmultiplied([tw, th], resized.as_raw()))
}

/// Decodes PNG or JPEG bytes into an egui image. Other formats (and images too large to hold)
/// are refused before they are decoded.
fn decode_image(data: &[u8]) -> Option<egui::ColorImage> {
    let format = image::guess_format(data).ok()?;
    // The same formats the chart rasteriser and the PDF export decode; anything else (EMF, WMF)
    // would upload nothing and silently show an unpainted shape.
    if !matches!(
        format,
        image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::Gif | image::ImageFormat::Bmp | image::ImageFormat::Tiff
    ) || !format.reading_enabled()
    {
        return None;
    }
    let (w, h) = image::ImageReader::with_format(Cursor::new(data), format).into_dimensions().ok()?;
    if w == 0 || h == 0 || w > MAX_IMAGE_SIDE || h > MAX_IMAGE_SIDE || u64::from(w) * u64::from(h) > MAX_IMAGE_PIXELS {
        return None;
    }
    let mut reader = image::ImageReader::with_format(Cursor::new(data), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_IMAGE_SIDE);
    limits.max_alloc = Some(MAX_IMAGE_DECODE_BYTES);
    reader.limits(limits);
    let rgba = reader.decode().ok()?.into_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()))
}

/// The texture rectangle (`uv`) for a picture fill's `source` crop, in fractions of the image.
fn image_uv(source: Option<[f32; 4]>) -> Rect {
    let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let Some([l, t, r, b]) = source else { return full };
    let clamp = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 1.0 };
    let (l, t, r, b) = (clamp(l), clamp(t), clamp(r), clamp(b));
    if r <= l || b <= t { full } else { Rect::from_min_max(pos2(l, t), pos2(r, b)) }
}

/// Paints chart primitives at `origin`, scaled by `z`.
pub fn paint_prims(p: &Painter, origin: Pos2, prims: &[Prim], z: f32) {
    let pt = |x: f32, y: f32| pos2(origin.x + x * z, origin.y + y * z);
    let mut textures = PaintTextures::default();
    for prim in prims {
        match prim {
            Prim::Rect { x, y, w, h, fill, stroke, radius } => {
                let r = Rect::from_min_size(pt(*x, *y), vec2(w * z, h * z));
                if let Some(f) = fill {
                    p.rect_filled(r, radius * z, rgba(*f));
                }
                if let Some((c, wd)) = stroke {
                    p.rect_stroke(r, radius * z, Stroke::new(wd * z.max(0.5), rgba(*c)), StrokeKind::Inside);
                }
            }
            Prim::Line { pts, color, width, dash } => {
                let v: Vec<Pos2> = pts.iter().map(|q| pt(q[0], q[1])).collect();
                if v.len() < 2 {
                    continue;
                }
                if *dash {
                    p.extend(egui::Shape::dashed_line(&v, Stroke::new(width * z.max(0.5), rgba(*color)), 4.0 * z, 3.0 * z));
                } else {
                    p.add(PathShape::line(v, PathStroke::new(width * z.max(0.5), rgba(*color))));
                }
            }
            Prim::Polygon { pts, fill, stroke } => {
                let v: Vec<Pos2> = pts.iter().map(|q| pt(q[0], q[1])).collect();
                if v.len() < 3 {
                    continue;
                }
                // Polygons may be concave (areas): triangulate as a fan from the first point
                // when convex, else draw through a mesh of the closed path.
                let shape = PathShape { points: v.clone(), closed: true, fill: rgba(*fill), stroke: PathStroke::NONE };
                if is_convex(&v) {
                    p.add(shape);
                } else {
                    p.add(egui::Shape::mesh(area_mesh(&v, rgba(*fill))));
                }
                if let Some((c, w)) = stroke {
                    p.add(PathShape::closed_line(v, PathStroke::new(w * z.max(0.5), rgba(*c))));
                }
            }
            Prim::Wedge { cx, cy, r_outer, r_inner, a0, a1, fill, stroke } => {
                let c = pt(*cx, *cy);
                let steps = (((a1 - a0).abs() / 0.05).ceil() as usize).clamp(2, 400);
                let at = |a: f32, r: f32| pos2(c.x + r * z * a.sin(), c.y - r * z * a.cos());
                let mut mesh = egui::Mesh::default();
                let col = rgba(*fill);
                for i in 0..=steps {
                    let a = a0 + (a1 - a0) * i as f32 / steps as f32;
                    mesh.colored_vertex(at(a, *r_outer), col);
                    mesh.colored_vertex(if *r_inner > 0.0 { at(a, *r_inner) } else { c }, col);
                }
                for i in 0..steps as u32 {
                    let b = i * 2;
                    mesh.add_triangle(b, b + 1, b + 2);
                    mesh.add_triangle(b + 1, b + 3, b + 2);
                }
                p.add(egui::Shape::mesh(mesh));
                if let Some((sc, w)) = stroke {
                    let mut outline: Vec<Pos2> = (0..=steps).map(|i| at(a0 + (a1 - a0) * i as f32 / steps as f32, *r_outer)).collect();
                    if *r_inner > 0.0 {
                        outline.extend((0..=steps).rev().map(|i| at(a0 + (a1 - a0) * i as f32 / steps as f32, *r_inner)));
                    } else {
                        outline.push(c);
                    }
                    p.add(PathShape::closed_line(outline, PathStroke::new(w * z.max(0.5), rgba(*sc))));
                }
            }
            Prim::Circle { cx, cy, r, fill, stroke } => {
                if let Some(f) = fill {
                    p.circle_filled(pt(*cx, *cy), r * z, rgba(*f));
                }
                if let Some((c, w)) = stroke {
                    p.circle_stroke(pt(*cx, *cy), r * z, Stroke::new(w * z.max(0.5), rgba(*c)));
                }
            }
            Prim::Image { x, y, w, h, data, alpha, source, clip, .. } => {
                if *alpha <= 0.0 || *w <= 0.0 || *h <= 0.0 {
                    continue;
                }
                if let Some(texture) = textures.texture(p.ctx(), data) {
                    // The tint is a colour multiplier: white at the fill's opacity fades it.
                    let tint = Color32::from_white_alpha((alpha.clamp(0.0, 1.0) * 255.0).round() as u8);
                    let uv = image_uv(*source);
                    let clip = clip.as_deref().filter(|pts| pts.len() >= 3 && pts.iter().all(|p| p[0].is_finite() && p[1].is_finite()));
                    // A clipped picture is the image's texture masked by the polygon: split it
                    // into triangles and map each vertex's position back into the texture.
                    if let Some(clip) = clip {
                        let indices = gridcraft_shapes::triangulate::triangle_indices(clip);
                        if !indices.is_empty() {
                            let mut mesh = egui::Mesh::with_texture(texture.id());
                            mesh.vertices.reserve(clip.len());
                            for &q in clip {
                                let fx = ((q[0] - x) / w).clamp(0.0, 1.0);
                                let fy = ((q[1] - y) / h).clamp(0.0, 1.0);
                                let uv = pos2(uv.min.x + fx * uv.width(), uv.min.y + fy * uv.height());
                                mesh.vertices.push(Vertex { pos: pt(q[0], q[1]), uv, color: tint });
                            }
                            for [a, b, c] in indices {
                                mesh.add_triangle(a, b, c);
                            }
                            p.add(egui::Shape::mesh(mesh));
                        }
                        continue;
                    }
                    p.image(texture.id(), Rect::from_min_size(pt(*x, *y), vec2(w * z, h * z)), uv, tint);
                }
            }
            Prim::Text { x, y, text, size, color, bold, align, valign, rotation, format, .. } => {
                let font = text_font(format, size * z, *bold);
                let galley = p.layout_no_wrap(text.clone(), font, rgba(*color));
                let sz = galley.size();
                let ax = match align {
                    HAlign::Left => 0.0,
                    HAlign::Center => 0.5,
                    HAlign::Right => 1.0,
                };
                let ay = match valign {
                    VAlign::Top => 0.0,
                    VAlign::Middle => 0.5,
                    VAlign::Bottom => 1.0,
                };
                let anchor = pt(*x, *y);
                // Rotate about the anchor: offset the galley origin by the rotated alignment.
                let top_left = if *rotation == 0.0 {
                    pos2(anchor.x - sz.x * ax, anchor.y - sz.y * ay)
                } else {
                    let (s, c) = rotation.sin_cos();
                    let off = vec2(-sz.x * ax, -sz.y * ay);
                    anchor + vec2(off.x * c - off.y * s, off.x * s + off.y * c)
                };
                // Inner shadow, soft edge, reflection and blur are painted from the glyph mask.
                // The module returns false (drawing nothing) when none of them apply.
                if !crate::chart_text_fx::paint(p, &galley, top_left, top_left, *rotation, rgba(*color), format, z) {
                    if *rotation == 0.0 {
                        p.galley(top_left, galley, rgba(*color));
                    } else {
                        let mut shape = egui::epaint::TextShape::new(top_left, galley, rgba(*color));
                        shape.angle = *rotation;
                        p.add(shape);
                    }
                }
            }
        }
    }
}

fn is_convex(v: &[Pos2]) -> bool {
    let n = v.len();
    let mut sign = 0.0f32;
    for i in 0..n {
        let a = v[i];
        let b = v[(i + 1) % n];
        let c = v[(i + 2) % n];
        let cross = (b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x);
        if cross.abs() > 1e-3 {
            if sign == 0.0 {
                sign = cross.signum();
            } else if cross.signum() != sign {
                return false;
            }
        }
    }
    true
}

/// Fills a closed area/shape polygon. An area strip (the outline `decimate_area` emits: a top
/// polyline followed by the reversed base at the same x positions) is filled column by column in
/// linear time, splitting a segment pair that crosses into its two lobes. Any other concave
/// outline (clipped pattern areas, preset shapes) is triangulated by ear-clipping its actual
/// outline, so a hole or notch is never bridged.
fn area_mesh(v: &[Pos2], col: Color32) -> egui::Mesh {
    let mut mesh = egui::Mesh::default();
    if v.len() < 3 {
        return mesh;
    }
    if let Some(n) = paired_strip_len(v) {
        fill_strip(&mut mesh, v, n, col);
    } else {
        // A clipped outline can cross itself (an area whose values exceed the axis range): each
        // simple part is triangulated on its own, so the fill covers the lobes and nothing else.
        for piece in split_self_intersections(v) {
            if piece.len() >= 3 {
                push_mesh(&mut mesh, &piece, col);
            }
        }
    }
    mesh
}

/// Splits a self-intersecting outline into simple loops, so each part can be triangulated on its
/// own. An outline that does not cross itself is returned unchanged.
fn split_self_intersections(poly: &[Pos2]) -> Vec<Vec<Pos2>> {
    let mut loops = vec![poly.to_vec()];
    for _ in 0..8 {
        let mut split = false;
        let mut next = Vec::new();
        for pts in loops {
            match find_crossing(&pts) {
                Some((a, b, x)) => {
                    let (first, second) = cut_at(&pts, a, b, x);
                    next.push(first);
                    next.push(second);
                    split = true;
                }
                None => next.push(pts),
            }
        }
        loops = next;
        if !split {
            break;
        }
    }
    loops
}

/// The first pair of non-adjacent edges that cross, with the crossing point.
fn find_crossing(pts: &[Pos2]) -> Option<(usize, usize, Pos2)> {
    let n = pts.len();
    if n < 4 {
        return None;
    }
    let orient = |a: Pos2, b: Pos2, c: Pos2| {
        let ab = (b.x as f64 - a.x as f64, b.y as f64 - a.y as f64);
        let ac = (c.x as f64 - a.x as f64, c.y as f64 - a.y as f64);
        ab.0 * ac.1 - ab.1 * ac.0
    };
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        for j in (i + 1)..n {
            // Adjacent edges share a vertex and never cross inside it.
            if j == i + 1 || (i == 0 && j == n - 1) {
                continue;
            }
            let c = pts[j];
            let d = pts[(j + 1) % n];
            let (d1, d2) = (orient(a, b, c), orient(a, b, d));
            let (d3, d4) = (orient(c, d, a), orient(c, d, b));
            if (d1 > 0.0) != (d2 > 0.0) && (d3 > 0.0) != (d4 > 0.0) && d1 != 0.0 && d2 != 0.0 && d3 != 0.0 && d4 != 0.0 {
                let (r, s) = (b.x as f64 - a.x as f64, b.y as f64 - a.y as f64);
                let (u, v) = (d.x as f64 - c.x as f64, d.y as f64 - c.y as f64);
                let den = r * v - s * u;
                let t = if den.abs() > f64::EPSILON { ((c.x as f64 - a.x as f64) * v - (c.y as f64 - a.y as f64) * u) / den } else { 0.0 };
                let t = t.clamp(0.0, 1.0);
                return Some((i, j, pos2(a.x as f64 as f32 + r as f32 * t as f32, a.y as f64 as f32 + s as f32 * t as f32)));
            }
        }
    }
    None
}

/// The two loops an outline splits into at the crossing of edges `i` and `j`.
fn cut_at(pts: &[Pos2], i: usize, j: usize, x: Pos2) -> (Vec<Pos2>, Vec<Pos2>) {
    let n = pts.len();
    let at = |k: usize| pts[k % n];
    let mut first = Vec::new();
    for k in (i + 1)..=j {
        first.push(at(k));
    }
    first.push(x);
    let mut second = Vec::new();
    for k in (j + 1)..=(i + n) {
        second.push(at(k));
    }
    second.push(x);
    (first, second)
}

/// The column count `n` when `v` has `decimate_area`'s paired vertical-strip topology: an even
/// outline of `2n` points whose first half runs monotonically in x and whose second half is the
/// reversed base at exactly the same x positions (`top[i]` pairs with `base[i]`).
fn paired_strip_len(v: &[Pos2]) -> Option<usize> {
    if v.len() < 4 || !v.len().is_multiple_of(2) {
        return None;
    }
    let n = v.len() / 2;
    let mut direction = 0i8;
    for i in 0..n {
        let top = v[i];
        if top.x.to_bits() != v[v.len() - 1 - i].x.to_bits() {
            return None;
        }
        if i > 0 {
            let step = if top.x > v[i - 1].x {
                1
            } else if top.x < v[i - 1].x {
                -1
            } else {
                0
            };
            if step != 0 {
                if direction != 0 && step != direction {
                    return None;
                }
                direction = step;
            }
        }
    }
    Some(n)
}

/// Fills a paired top/base strip column by column. Each column pair is a trapezoid between the
/// top and base segments; when the two segments cross inside the column, the area fills its two
/// lobes as triangles meeting at the crossing instead of a self-intersecting quad.
fn fill_strip(mesh: &mut egui::Mesh, v: &[Pos2], n: usize, col: Color32) {
    let base = |i: usize| v[v.len() - 1 - i];
    for i in 0..n.saturating_sub(1) {
        let (t0, t1, b0, b1) = (v[i], v[i + 1], base(i), base(i + 1));
        if (t1.x - t0.x).abs() <= 1e-6 {
            continue;
        }
        let cross = |a: Pos2, b: Pos2, c: Pos2| (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
        let (d0, d1) = (cross(t0, t1, b0), cross(t0, t1, b1));
        let (e0, e1) = (cross(b0, b1, t0), cross(b0, b1, t1));
        if d0 * d1 < 0.0 && e0 * e1 < 0.0 {
            let (rx, ry) = (t1.x - t0.x, t1.y - t0.y);
            let (sx, sy) = (b1.x - b0.x, b1.y - b0.y);
            let den = rx * sy - ry * sx;
            if den.abs() > f32::EPSILON {
                let t = ((b0.x - t0.x) * sy - (b0.y - t0.y) * sx) / den;
                let p = pos2(t0.x + rx * t, t0.y + ry * t);
                push_triangle(mesh, [t0, b0, p], col);
                push_triangle(mesh, [p, t1, b1], col);
                continue;
            }
        }
        let start = mesh.vertices.len() as u32;
        for point in [t0, t1, b1, b0] {
            mesh.vertices.push(egui::epaint::Vertex { pos: point, uv: egui::epaint::WHITE_UV, color: col });
        }
        mesh.add_triangle(start, start + 1, start + 2);
        mesh.add_triangle(start, start + 2, start + 3);
    }
}

fn push_triangle(mesh: &mut egui::Mesh, tri: [Pos2; 3], col: Color32) {
    let [a, b, c] = tri;
    if ((b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)).abs() <= 1e-9 {
        return;
    }
    let base = mesh.vertices.len() as u32;
    for p in tri {
        mesh.vertices.push(egui::epaint::Vertex { pos: p, uv: egui::epaint::WHITE_UV, color: col });
    }
    mesh.add_triangle(base, base + 1, base + 2);
}

fn push_mesh(mesh: &mut egui::Mesh, poly: &[Pos2], col: Color32) {
    let outline: Vec<[f32; 2]> = poly.iter().map(|p| [p.x, p.y]).collect();
    let indices = gridcraft_shapes::triangulate::region_indices(&outline, &[]);
    let base = mesh.vertices.len() as u32;
    mesh.vertices.extend(poly.iter().map(|p| egui::epaint::Vertex { pos: *p, uv: egui::epaint::WHITE_UV, color: col }));
    for [a, b, c] in indices {
        mesh.add_triangle(base + a, base + b, base + c);
    }
}

fn shaded(color: Color32, shade: f32) -> Color32 {
    let f = |c: u8| (f32::from(c) * shade).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgba_unmultiplied(f(color.r()), f(color.g()), f(color.b()), color.a())
}

/// Fills one preset's outline minus its holes, as a single mesh.
///
/// `contours` is the outline first and then the contours cut out of it — the order
/// [`gridcraft_shapes::triangulate::region_indices`] indexes — and `world` maps a preset point into
/// the painter's space. Closed presets can be concave, so the fill is ear-clipped triangles: one
/// mesh with shared vertices (not one AA polygon per triangle) keeps seams and feathering outside
/// the outline out of the picture. With no holes this is the plain polygon triangulation.
pub(crate) fn fill_preset(p: &Painter, contours: &[&[[f32; 2]]], world: impl Fn([f32; 2]) -> Pos2, fill: Color32) {
    let Some((outline, holes)) = contours.split_first() else { return };
    let indices = gridcraft_shapes::triangulate::region_indices(outline, holes);
    if indices.is_empty() {
        return;
    }
    let mut mesh = egui::Mesh::default();
    mesh.vertices.reserve(contours.iter().map(|contour| contour.len()).sum());
    for point in contours.iter().flat_map(|contour| contour.iter()) {
        mesh.colored_vertex(world(*point), fill);
    }
    for [a, b, c] in indices {
        mesh.add_triangle(a, b, c);
    }
    p.add(egui::Shape::mesh(mesh));
}

/// Paints `sp`'s outline inside `r` and returns whether its text label still has to be painted.
///
/// A preset draws the shared ECMA-376 geometry (also used by the gallery and PDF output);
/// `kind` stays the geometric fallback for shapes without a preset.
fn paint_shape_geometry(p: &Painter, r: Rect, sp: &Shape, wb: &Workbook, z: f32, fill: Color32, line: Color32) -> bool {
    if let Some(preset) = sp.preset {
        let paths = gridcraft_shapes::geometry(preset, r.width(), r.height());
        for (i, path) in paths.iter().enumerate() {
            let pts: Vec<Pos2> = path.points.iter().map(|q| pos2(r.left() + q[0], r.top() + q[1])).collect();
            if pts.len() < 2 {
                continue;
            }
            // Open preset paths use the same stroke width as the legacy Line/Arrow shapes.
            let stroke = PathStroke::new(if path.closed { 1.0 } else { 2.0 }, line);
            if path.closed {
                // The non-border callouts have a filled body with no outline; only their pointer
                // and accent strokes show. A hole contour takes no fill of its own.
                let body_unstroked = (i == 0 && gridcraft_shapes::borderless_callout(preset)) || !path.stroke;
                if fill != Color32::TRANSPARENT && !path.hole {
                    let mut contours: Vec<&[[f32; 2]]> = vec![path.points.as_slice()];
                    contours.extend(gridcraft_shapes::holes(&paths, i).into_iter().map(|j| paths[j].points.as_slice()));
                    let tint = if path.shade < 1.0 { shaded(fill, path.shade) } else { fill };
                    fill_preset(p, &contours, |q| pos2(r.left() + q[0], r.top() + q[1]), tint);
                }
                if !body_unstroked {
                    p.add(PathShape::closed_line(pts, stroke));
                }
            } else {
                p.add(PathShape::line(pts, stroke));
            }
        }
        // An open-path preset with `kind: Arrow` (an imported connector, or insert.shape's
        // arrow preset) draws the head on its final segment; closed block-arrow presets
        // already contain their own head.
        if sp.kind == ShapeKind::Arrow
            && let Some(path) = paths.iter().rev().find(|p| !p.closed)
            && path.points.len() >= 2
        {
            let origin = r.left_top();
            let to_screen = |q: [f32; 2]| pos2(origin.x + q[0], origin.y + q[1]);
            let from = to_screen(path.points[path.points.len() - 2]);
            let tip = to_screen(path.points[path.points.len() - 1]);
            let d = tip - from;
            if d.length() > f32::EPSILON {
                let d = d.normalized();
                let n = vec2(-d.y, d.x);
                p.add(PathShape::convex_polygon(vec![tip, tip - d * 10.0 + n * 5.0, tip - d * 10.0 - n * 5.0], line, Stroke::NONE));
            }
        }
        return true;
    }
    match sp.kind {
        // WordArt is only its text (no fill or outline of its own).
        ShapeKind::WordArt => {}
        ShapeKind::Rectangle | ShapeKind::TextBox => {
            p.rect_filled(r, 0.0, fill);
            p.rect_stroke(r, 0.0, Stroke::new(1.0, line), StrokeKind::Inside);
        }
        ShapeKind::RoundedRectangle => {
            p.rect_filled(r, 10.0 * z, fill);
            p.rect_stroke(r, 10.0 * z, Stroke::new(1.0, line), StrokeKind::Inside);
        }
        ShapeKind::Ellipse => {
            let pts: Vec<Pos2> = (0..64)
                .map(|i| {
                    let a = i as f32 / 64.0 * std::f32::consts::TAU;
                    pos2(r.center().x + r.width() / 2.0 * a.cos(), r.center().y + r.height() / 2.0 * a.sin())
                })
                .collect();
            p.add(PathShape::convex_polygon(pts, fill, Stroke::new(1.0, line)));
        }
        ShapeKind::Triangle => {
            p.add(PathShape::convex_polygon(vec![pos2(r.center().x, r.top()), r.right_bottom(), r.left_bottom()], fill, Stroke::new(1.0, line)));
        }
        ShapeKind::Ink => {
            let pt = gridcraft_engine::cmd::draw::ink_width(sp);
            let w = pt * z;
            let pts: Vec<Pos2> = gridcraft_engine::cmd::draw::ink_points(sp).iter().map(|q| pos2(r.left() + q[0] * z, r.top() + q[1] * z)).collect();
            if pts.len() >= 2 {
                let col = ink_color(line, pt);
                p.add(PathShape::line(pts, PathStroke::new(w, col)));
            }
            return false;
        }
        ShapeKind::Icon => {
            if let Some(icon) = crate::icons::from_name(&sp.text) {
                let t = Tokens::get(p.ctx());
                crate::icons::paint_on_sheet(p, r, icon, if fill == Color32::TRANSPARENT { t.cell_text } else { fill });
            }
            return false;
        }
        ShapeKind::Equation => {
            crate::equation::paint_shape(p, r, sp, wb, z);
            return false;
        }
        ShapeKind::Line | ShapeKind::Arrow => {
            p.line_segment([r.left_top(), r.right_bottom()], Stroke::new(2.0, line));
            if sp.kind == ShapeKind::Arrow {
                let d = (r.right_bottom() - r.left_top()).normalized();
                let n = vec2(-d.y, d.x);
                let tip = r.right_bottom();
                p.add(PathShape::convex_polygon(vec![tip, tip - d * 10.0 + n * 5.0, tip - d * 10.0 - n * 5.0], line, Stroke::NONE));
            }
        }
    }
    true
}

/// A shape's text with its formatting: size, bold/italic, typeface, colour, outline, horizontal
/// alignment and vertical anchor. Shapes other than text boxes default to white text centred in
/// the shape; text boxes to black text at the top left.
fn paint_shape_text(p: &Painter, wb: &Workbook, sp: &gridcraft_engine::model::Shape, r: Rect, z: f32) {
    use gridcraft_engine::model::{ShapeTextAlign, ShapeTextAnchor};
    let f = &sp.format;
    let word_art = sp.kind == ShapeKind::WordArt;
    let text_box = sp.kind == ShapeKind::TextBox;
    let align = f.align.unwrap_or(if text_box { ShapeTextAlign::Left } else { ShapeTextAlign::Center });
    let anchor = f.anchor.unwrap_or(if text_box { ShapeTextAnchor::Top } else { ShapeTextAnchor::Middle });
    let default_color = if text_box || word_art { Color32::BLACK } else { Color32::WHITE };
    let color = f.text_color.and_then(|c| c.resolve(&wb.theme)).map(theme::color32).unwrap_or(default_color);
    // Default 14 px (as before); a set size is in points.
    let size = f.font_size.map_or(14.0, |pt| pt * 96.0 / 72.0).clamp(1.0, 2000.0) * z;
    let family = theme::cell_family(f.font.as_deref().unwrap_or(""), f.bold, f.italic);
    let inset = 4.0;
    let width = (r.width() - 2.0 * inset).max(1.0);
    let mut job = egui::text::LayoutJob::simple(sp.text.clone(), FontId::new(size, family), color, width);
    job.halign = match align {
        ShapeTextAlign::Left => egui::Align::LEFT,
        ShapeTextAlign::Center => egui::Align::Center,
        ShapeTextAlign::Right => egui::Align::RIGHT,
    };
    let g = p.layout_job(job);
    let x = match align {
        ShapeTextAlign::Left => r.left() + inset,
        ShapeTextAlign::Center => r.center().x,
        ShapeTextAlign::Right => r.right() - inset,
    };
    let y = match anchor {
        ShapeTextAnchor::Top => r.top() + inset,
        ShapeTextAnchor::Middle => r.center().y - g.size().y / 2.0,
        ShapeTextAnchor::Bottom => r.bottom() - inset - g.size().y,
    };
    let pos = pos2(x, y);
    let clip = p.with_clip_rect(r.intersect(p.clip_rect()));
    // WordArt's drop shadow: the text again, offset down and right, under everything else.
    if let Some(sc) = f.text_shadow.and_then(|c| c.resolve(&wb.theme)).map(theme::color32) {
        let d = (size * 0.05).clamp(1.0, 24.0);
        clip.galley_with_override_text_color(pos + vec2(d, d), g.clone(), sc);
    }
    // egui has no stroked text: the outline is the text drawn in the outline colour, offset in
    // eight directions by the outline width, under the filled text.
    if let Some((c, w)) = f.text_outline
        && let Some(oc) = c.resolve(&wb.theme).map(theme::color32)
    {
        let d = (w * 96.0 / 72.0 * z / 2.0).clamp(0.5, 20.0);
        for (dx, dy) in [(-1.0, -1.0), (0.0, -1.0), (1.0, -1.0), (-1.0, 0.0), (1.0, 0.0), (-1.0, 1.0), (0.0, 1.0), (1.0, 1.0)] {
            clip.galley_with_override_text_color(pos + vec2(dx * d, dy * d), g.clone(), oc);
        }
    }
    clip.galley(pos, g, color);
}

/// Resolves and renders `ch` (chart `ci` of sheet `si`), at zoom `z`.
fn render_chart(p: &Painter, z: f32, wb: &Workbook, si: usize, ch: &gridcraft_engine::model::Chart) -> Drawing {
    #[cfg(test)]
    tests::RENDERS.with(|c| c.set(c.get() + 1));
    let data = gridcraft_chart::resolve(wb, si, ch);
    let m = EguiMeasure { painter: p, z };
    let labels = gridcraft_chart::ChartLabels { cumulative: crate::i18n::current(p.ctx()).tr("Cumulative %") };
    gridcraft_chart::render_drawing_with_labels(ch, &data, ch.anchor.width, ch.anchor.height, &m, &labels)
}

/// The primitives of chart `ci` of sheet `si`: from the frame cache when the workbook, zoom and
/// screen scale are those it was rendered for, else rendered now (see [`crate::chartcache`]).
fn chart_drawing(app: &SheetApp, p: &Painter, z: f32, wb: &Arc<Workbook>, si: usize, ci: usize, ch: &gridcraft_engine::model::Chart) -> Arc<Drawing> {
    // Only the active document's own workbook is cached: anything else cannot be tied to a uid.
    let Some(d) = app.session.active().filter(|d| Arc::ptr_eq(&d.wb, wb)) else {
        return Arc::new(render_chart(p, z, wb, si, ch));
    };
    // A series that calls NOW or RAND, directly or through a defined name, must be evaluated
    // again on every paint.
    if gridcraft_chart::has_volatile_series(wb, si, ch) {
        return Arc::new(render_chart(p, z, wb, si, ch));
    }
    let mut cache = app.chart_cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    cache.get(d.uid, wb, si, ci, (z, p.ctx().pixels_per_point()), || render_chart(p, z, wb, si, ch))
}

/// Resolved data for the selection overlay: cached while the workbook is unchanged, but a
/// volatile series must be re-evaluated every frame as its drawing is.
fn chart_data(app: &SheetApp, wb: &Arc<Workbook>, si: usize, ci: usize, ch: &gridcraft_engine::model::Chart) -> Arc<gridcraft_chart::ChartData> {
    if gridcraft_chart::has_volatile_series(wb, si, ch) {
        return Arc::new(gridcraft_chart::resolve(wb, si, ch));
    }
    let Some(d) = app.session.active().filter(|d| Arc::ptr_eq(&d.wb, wb)) else {
        return Arc::new(gridcraft_chart::resolve(wb, si, ch));
    };
    let mut cache = app.chart_cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    cache.data(d.uid, wb, si, ci, || gridcraft_chart::resolve(wb, si, ch))
}

pub(crate) fn anchor_rect(geo: &Geo, sh: &Sheet, a: &Anchor) -> Rect {
    let x = geo.x(sh, a.cell.col) + a.dx * geo.z;
    let y = geo.y(sh, a.cell.row) + a.dy * geo.z;
    Rect::from_min_size(pos2(x, y), vec2(a.width * geo.z, a.height.max(1.0) * geo.z))
}

/// The shapes one floating object painted (indices into the painter's layer) and its logical
/// rectangle, so a right-to-left sheet can move it as a whole instead of mirroring it.
pub(crate) struct PaintedObject {
    pub shapes: std::ops::Range<usize>,
    pub rect: Rect,
}

/// Ctrl+6 (Options › Advanced › "For objects, show: Nothing"): objects are neither drawn nor
/// clickable. Placeholders, which Excel no longer offers, show the objects.
pub(crate) fn objects_hidden(wb: &Workbook) -> bool {
    wb.show_objects == gridcraft_engine::model::ShowObjects::None
}

pub(crate) fn paint_objects(app: &SheetApp, p: &Painter, geo: &Geo, wb: &Arc<Workbook>, si: usize, sh: &Sheet) -> Vec<PaintedObject> {
    let mut painted = Vec::new();
    if objects_hidden(wb) {
        return painted;
    }
    // Source outlines stay in cell space beneath every floating object.
    if let Some((_, data)) = selected_chart_data(app, geo, wb, si, sh, p.clip_rect()) {
        paint_chart_data(p, geo, sh, &data);
    } else if let Some(ch) = sh.charts.iter().find(|ch| app.selected_chart() == Some(ch.id))
        && anchor_rect(geo, sh, &ch.anchor).intersects(p.clip_rect())
    {
        // Series that are not one block of cells: each series' values on this sheet.
        for s in &ch.series {
            if let Ok(gridcraft_engine::formula::Expr::Ref(rf)) = gridcraft_engine::formula::parse(&s.values)
                && rf.sheet_name().is_none_or(|n| n.eq_ignore_ascii_case(&sh.name))
            {
                let rr = geo.range_rect(sh, rf.range());
                let color = Tokens::get(p.ctx()).ref_color(0, true);
                for pane in geo.range_panes(rf.range()) {
                    let pp = p.with_clip_rect(pane.intersect(p.clip_rect()));
                    pp.rect_stroke(rr, 0.0, Stroke::new(1.5, color), StrokeKind::Inside);
                }
            }
        }
    }
    let mut done = |start: egui::layers::ShapeIdx, rect: Rect| painted.push(PaintedObject { shapes: start.0..p.add(egui::Shape::Noop).0, rect });
    // The grid paints the active workbook: its pictures are cached under it.
    let doc = app.session.active().map_or(0, |d| d.uid);
    for sp in &sh.shapes {
        let r = anchor_rect(geo, sh, &sp.anchor);
        if !r.intersects(p.clip_rect()) {
            continue;
        }
        let start = p.add(egui::Shape::Noop);
        let fill = sp.fill.resolve(&wb.theme).map(theme::color32).unwrap_or(Color32::TRANSPARENT);
        let line =
            if sp.format.no_line { Color32::TRANSPARENT } else { sp.line.resolve(&wb.theme).map(theme::color32).unwrap_or(Color32::DARK_GRAY) };
        let label = paint_shape_geometry(p, r, sp, wb, geo.z, fill, line);
        if label && !sp.text.is_empty() && !app.editing_text_box(sp.id) {
            paint_shape_text(p, wb, sp, r, geo.z);
        }
        if sp.rotation != 0.0 {
            turn_painted(p, start, r.center(), sp.rotation);
        }
        done(start, r);
    }
    for im in &sh.images {
        let r = anchor_rect(geo, sh, &im.anchor);
        if !r.intersects(p.clip_rect()) {
            continue;
        }
        let start = p.add(egui::Shape::Noop);
        if let Some(tex) = crate::floating_pictures::texture(p.ctx(), doc, im, r) {
            p.image(tex.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        } else {
            p.rect_filled(r, 0.0, Tokens::get(p.ctx()).sheet_track);
        }
        done(start, r);
    }
    for (ci, ch) in sh.charts.iter().enumerate() {
        let r = anchor_rect(geo, sh, &ch.anchor);
        if !r.intersects(p.clip_rect()) {
            continue;
        }
        let start = p.add(egui::Shape::Noop);
        // The renderer owns the area fill, including transparency; no synthetic card covers it.
        let drawing = chart_drawing(app, p, geo.z, wb, si, ci, ch);
        paint_prims(&p.with_clip_rect(r.intersect(p.clip_rect())), r.min, &drawing.prims, geo.z);
        if app.selected_chart() == Some(ch.id) {
            let data = chart_data(app, wb, si, ci, ch);
            if let Some((element, bounds)) = selected_element_bounds(p, ch, &data, &drawing) {
                let bounds = refresh_element_bounds(p, ch, &data, &drawing, element, bounds);
                let overlay = p.with_clip_rect(r);
                if let ChartElement::Series(index) = element {
                    let colors = series_colors(ch, &data, index);
                    let marks = series_selection_marks(&drawing, &colors, index);
                    paint_series_or_bounds(&overlay, &marks, bounds, r.min, geo.z);
                } else {
                    let bounds = Rect::from_min_max(r.min + bounds.min.to_vec2() * geo.z, r.min + bounds.max.to_vec2() * geo.z).expand(3.0);
                    overlay.rect_stroke(bounds, 0.0, Stroke::new(1.5, crate::theme::Tokens::get(p.ctx()).accent), StrokeKind::Outside);
                }
            }
        }
        // The source-data highlight below is in cell space: mirrored with the cells.
        done(start, r);
    }
    paint_slicers(p, geo, wb, si, sh);
    // Form controls sit above every other object.
    let hover = p.ctx().input(|i| i.pointer.hover_pos()).map(|h| geo.mirror_pos(h)).filter(|h| geo.in_cells(*h));
    for c in &sh.controls {
        let r = anchor_rect(geo, sh, &c.anchor);
        // A slider's value shows beside it while it is dragged.
        if !r.expand(24.0).intersects(p.clip_rect()) {
            continue;
        }
        let start = p.add(egui::Shape::Noop);
        crate::form_controls::paint(p, r, c, geo.z, crate::form_controls::look(app, geo, c, r, hover));
        done(start, r);
    }
    // The selected object's frame and handles go over every object, and move with it on a
    // right-to-left sheet.
    if let Some(o) = app.selected_object
        && let Some(r) = object_rect(geo, sh, o)
        && r.intersects(p.clip_rect())
    {
        let start = p.add(egui::Shape::Noop);
        let (deg, rotates, resizes) = frame_of(sh, o);
        crate::frame::paint(p, r, deg, rotates, resizes);
        done(start, r);
    }
    painted
}

/// Geometry of a slicer's parts within its screen rect.
pub struct SlicerLayout {
    pub header: Rect,
    /// Clear-filter button in the header.
    pub clear: Rect,
    /// One rect per value tile, in order.
    pub tiles: Vec<Rect>,
}

pub fn slicer_layout(rect: Rect, z: f32, n: usize, columns: u32) -> SlicerLayout {
    let header_h = 26.0 * z;
    let pad = 6.0 * z;
    let gap = 3.0 * z;
    let tile_h = 22.0 * z;
    let header = Rect::from_min_size(rect.min, vec2(rect.width(), header_h));
    let cb = 16.0 * z;
    let clear = Rect::from_min_size(pos2(header.right() - pad - cb, header.top() + (header_h - cb) / 2.0), vec2(cb, cb));
    let cols = columns.max(1) as f32;
    let inner_left = rect.left() + pad;
    let inner_top = header.bottom() + pad;
    let inner_w = (rect.width() - 2.0 * pad).max(1.0);
    let tile_w = ((inner_w - (cols - 1.0) * gap) / cols).max(1.0);
    let mut tiles = Vec::with_capacity(n);
    for i in 0..n {
        let col = (i as f32) % cols;
        let row = (i as f32 / cols).floor();
        let x = inner_left + col * (tile_w + gap);
        let y = inner_top + row * (tile_h + gap);
        tiles.push(Rect::from_min_size(pos2(x, y), vec2(tile_w, tile_h)));
    }
    SlicerLayout { header, clear, tiles }
}

fn paint_slicers(p: &Painter, geo: &Geo, wb: &Workbook, si: usize, sh: &Sheet) {
    let tk = theme::Tokens::get(p.ctx());
    for sl in &sh.slicers {
        let r = anchor_rect(geo, sh, &sl.anchor);
        if !r.intersects(p.clip_rect()) {
            continue;
        }
        let items = gridcraft_engine::cmd::slicer::slicer_items(wb, si, sl);
        let lay = slicer_layout(r, geo.z, items.len(), sl.columns);
        let radius = 4.0 * geo.z;
        // Card + soft shadow.
        p.rect_filled(r.translate(vec2(0.0, 1.5)), radius, Color32::from_black_alpha(18));
        p.rect_filled(r, radius, tk.window);
        p.rect_stroke(r, radius, Stroke::new(1.0, tk.separator), StrokeKind::Inside);
        // Header.
        p.rect_filled(lay.header, radius, tk.accent_soft);
        p.rect_filled(Rect::from_min_max(pos2(lay.header.left(), lay.header.bottom() - radius), lay.header.max), 0.0, tk.accent_soft);
        let cap = if sl.caption.is_empty() { sl.column.clone() } else { sl.caption.clone() };
        p.text(lay.header.left_center() + vec2(8.0 * geo.z, 0.0), Align2::LEFT_CENTER, cap, theme::ui_bold(12.5 * geo.z), tk.accent_dark);
        // Clear-filter button (tinted when a filter is active).
        let filtered = sl.selected.is_some();
        if let Some(icon) = crate::icons::from_name("filter") {
            crate::icons::paint(p, lay.clear, icon, if filtered { tk.accent } else { tk.text_dim });
        }
        // Value tiles.
        for ((val, on), tr) in items.iter().zip(&lay.tiles) {
            if !r.contains(tr.left_top()) {
                continue; // overflowed the card; skip (no scroll yet)
            }
            let (fill, fg) = if *on { (tk.accent, tk.on_accent) } else { (tk.hover, tk.text_dim) };
            p.rect_filled(*tr, 3.0 * geo.z, fill);
            let cp = p.with_clip_rect(tr.intersect(p.clip_rect()));
            cp.text(tr.left_center() + vec2(6.0 * geo.z, 0.0), Align2::LEFT_CENTER, val, theme::ui_font(12.0 * geo.z), fg);
        }
    }
}

/// What a click inside a slicer hit.
pub enum SlicerAction {
    Toggle(String),
    Clear,
}

/// A click on a slicer's value tile or clear button, if any. A click elsewhere in a slicer returns
/// `None` so the caller can treat it as a select/drag on the object.
pub fn slicer_click(geo: &Geo, sh: &Sheet, wb: &Workbook, si: usize, p: Pos2) -> Option<(u32, SlicerAction)> {
    if !geo.cells.contains(p) || objects_hidden(wb) {
        return None;
    }
    for sl in sh.slicers.iter().rev() {
        let r = anchor_rect(geo, sh, &sl.anchor);
        if !r.contains(p) {
            continue;
        }
        let items = gridcraft_engine::cmd::slicer::slicer_items(wb, si, sl);
        let lay = slicer_layout(r, geo.z, items.len(), sl.columns);
        if lay.clear.contains(p) {
            return Some((sl.id, SlicerAction::Clear));
        }
        for ((val, _on), tr) in items.iter().zip(&lay.tiles) {
            if r.contains(tr.left_top()) && tr.contains(p) {
                return Some((sl.id, SlicerAction::Toggle(val.clone())));
            }
        }
        return None; // inside this (topmost) slicer, but on its header/background → select/drag
    }
    None
}

/// The selected object's turn in degrees, and whether its frame shows a rotation handle and
/// resize handles (an ink stroke shows neither).
pub fn frame_of(sh: &Sheet, o: ObjRef) -> (f32, bool, bool) {
    match sh.shapes.iter().find(|s| o.kind == ObjKind::Shape && s.id == o.id) {
        Some(s) => (s.rotation, s.kind != ShapeKind::Ink, s.kind != ShapeKind::Ink),
        None => (0.0, false, true),
    }
}

/// How far from a corner of a selected chart's values outline a press still grabs it.
const DATA_HANDLE_REACH: f32 = 6.0;
/// The corners of a values outline, which drag it (#4389).
const DATA_HANDLES: [crate::objects::Handle; 4] =
    [crate::objects::Handle::TopLeft, crate::objects::Handle::TopRight, crate::objects::Handle::BottomLeft, crate::objects::Handle::BottomRight];

/// The selected chart and its data as blocks on sheet `si` (`sh`), while the chart lies on screen
/// within `clip`: the blocks a drag of its values outline previews, else where they are. `None`
/// when no chart is selected, its data is on another sheet or its series are not one block.
pub(crate) fn selected_chart_data(
    app: &SheetApp,
    geo: &Geo,
    wb: &Workbook,
    si: usize,
    sh: &Sheet,
    clip: Rect,
) -> Option<(u32, gridcraft_engine::chart_data::ChartData)> {
    if objects_hidden(wb) {
        return None;
    }
    let id = app.selected_chart()?;
    let ch = sh.charts.iter().find(|ch| ch.id == id)?;
    let dragged = match app.grid.drag {
        crate::grid::Drag::ChartData { chart, to, .. } if chart == id => Some(to),
        _ => None,
    };
    // A drag that scrolls the chart away keeps its preview: the block is still being dragged.
    if dragged.is_none() && !anchor_rect(geo, sh, &ch.anchor).intersects(clip) {
        return None;
    }
    let data = gridcraft_engine::chart_data::chart_data(wb, si, ch).filter(|d| d.sheet == si)?;
    Some((id, dragged.flatten().map_or(data, |to| data.moved(to))))
}

/// Where the handle on corner `h` of the values outline `rr` is painted.
fn data_handle_rect(h: crate::objects::Handle, rr: Rect) -> Rect {
    Rect::from_center_size(h.pos(rr), vec2(7.0, 7.0))
}

/// Outlines a chart's data as Excel does: series names in red, category labels in purple and
/// values in blue (#4390), with a handle on each corner of the values (#4389). Each pane clips
/// its own part, so frozen panes show the block once.
fn paint_chart_data(p: &Painter, geo: &Geo, sh: &Sheet, data: &gridcraft_engine::chart_data::ChartData) {
    let t = Tokens::get(p.ctx());
    let blocks = [(data.names, 1, false), (data.categories, 2, false), (Some(data.values), 0, true)];
    for (range, color, handles) in blocks.into_iter().filter_map(|(r, c, h)| r.map(|r| (r, t.ref_color(c, true), h))) {
        let rr = geo.range_rect(sh, range);
        for pane in geo.range_panes(range) {
            let pp = p.with_clip_rect(pane.intersect(p.clip_rect()));
            pp.rect_stroke(rr, 0.0, Stroke::new(1.5, color), StrokeKind::Inside);
            if handles {
                for h in DATA_HANDLES {
                    pp.rect_filled(data_handle_rect(h, rr), 0.0, Color32::WHITE);
                    pp.rect_filled(data_handle_rect(h, rr).shrink(1.0), 0.0, color);
                }
            }
        }
    }
}

/// The corner of the selected chart's values outline under `p`, with the chart and its values
/// block. Like [`hit`], only over the cell area and while objects show; the caller asks
/// [`hit`] first, since objects paint over the outline.
pub fn chart_data_handle(app: &SheetApp, geo: &Geo, sh: &Sheet, p: Pos2) -> Option<(u32, gridcraft_engine::core::RangeRef, crate::objects::Handle)> {
    if !geo.cells.contains(p) {
        return None;
    }
    let wb = &app.session.active()?.wb;
    let (id, data) = selected_chart_data(app, geo, wb, wb.active_sheet(), sh, geo.cells)?;
    let rr = geo.range_rect(sh, data.values);
    // Only a corner some pane paints: with frozen panes, a corner scrolled under the frozen band
    // is hidden, and the frozen cells it lies under keep the press.
    let panes = geo.range_panes(data.values);
    DATA_HANDLES
        .into_iter()
        .filter(|h| panes.iter().any(|pane| pane.intersects(data_handle_rect(*h, rr))))
        .map(|h| (h, h.pos(rr).distance(p)))
        .filter(|(_, d)| *d <= DATA_HANDLE_REACH)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(h, _)| (id, data.values, h))
}

/// Where object `o` sits on the sheet (logical coordinates), when it exists on `sh`.
pub fn object_rect(geo: &Geo, sh: &Sheet, o: ObjRef) -> Option<Rect> {
    sh.object_anchor(o).map(|a| anchor_rect(geo, sh, &a))
}

/// The resize handle of the selected object under `p`, with the object and its rect. Handles
/// reach a little outside their object, so they win over [`hit`], but like it only over the cell
/// area: a handle that lies under the headers, the formula bar or a scroll bar leaves the press
/// to them. Nothing while objects are hidden.
pub fn selected_handle(app: &SheetApp, geo: &Geo, sh: &Sheet, p: Pos2) -> Option<(ObjRef, Rect, crate::objects::Handle)> {
    if !geo.cells.contains(p) || app.session.active().is_some_and(|d| objects_hidden(&d.wb)) {
        return None;
    }
    let o = app.selected_object?;
    let r = object_rect(geo, sh, o)?;
    let (deg, _, resizes) = frame_of(sh, o);
    if !resizes {
        return None;
    }
    crate::objects::handle_at(r, crate::frame::turn(p, r.center(), -deg)).map(|h| (o, r, h))
}

/// The selected object and its rect when `p` is on its rotation handle.
pub fn selected_rotate(app: &SheetApp, geo: &Geo, sh: &Sheet, p: Pos2) -> Option<(ObjRef, Rect)> {
    if !geo.cells.contains(p) || app.session.active().is_some_and(|d| objects_hidden(&d.wb)) {
        return None;
    }
    let o = app.selected_object?;
    let r = object_rect(geo, sh, o)?;
    let (deg, rotates, _) = frame_of(sh, o);
    (rotates && matches!(crate::frame::grab_at(r, deg, true, p), Some(crate::frame::Grab::Rotate))).then_some((o, r))
}

/// The topmost object under `p` and its rect: form controls paint on top, so they are hit first,
/// then slicers, charts, pictures and shapes (equations included), each from the top of its stack.
/// Nothing is hit outside the cell area or while objects are hidden.
pub fn hit(app: &SheetApp, geo: &Geo, sh: &Sheet, p: Pos2) -> Option<(ObjRef, Rect)> {
    if !geo.cells.contains(p) || app.session.active().is_some_and(|d| objects_hidden(&d.wb)) {
        return None;
    }
    for c in sh.controls.iter().rev() {
        let r = anchor_rect(geo, sh, &c.anchor);
        if r.contains(p) {
            return Some((ObjRef::new(ObjKind::Control, c.id), r));
        }
    }
    for sl in sh.slicers.iter().rev() {
        let r = anchor_rect(geo, sh, &sl.anchor);
        if r.contains(p) {
            return Some((ObjRef::new(ObjKind::Slicer, sl.id), r));
        }
    }
    for ch in sh.charts.iter().rev() {
        let r = anchor_rect(geo, sh, &ch.anchor);
        if r.expand(4.0).contains(p) {
            return Some((ObjRef::new(ObjKind::Chart, ch.id), r));
        }
    }
    for im in sh.images.iter().rev() {
        let r = anchor_rect(geo, sh, &im.anchor);
        if r.contains(p) {
            return Some((ObjRef::new(ObjKind::Image, im.id), r));
        }
    }
    for s in sh.shapes.iter().rev() {
        let r = anchor_rect(geo, sh, &s.anchor);
        if r.expand(3.0).contains(crate::frame::turn(p, r.center(), -s.rotation)) {
            let kind = if s.kind == ShapeKind::Equation { ObjKind::Equation } else { ObjKind::Shape };
            return Some((ObjRef::new(kind, s.id), r));
        }
    }
    None
}

/// The colour ink is painted in: a highlighter (a stroke over 8 pt wide) is translucent, by its
/// width in points, so the live pen stroke and the committed ink agree at every zoom.
pub(crate) fn ink_color(line: Color32, width_pt: f32) -> Color32 {
    if width_pt > 8.0 { line.gamma_multiply(0.45) } else { line }
}

/// Turn everything painted on `p`'s layer since `start` by `deg` clockwise about `c`.
fn turn_painted(p: &Painter, start: egui::layers::ShapeIdx, c: Pos2, deg: f32) {
    let end = p.add(egui::Shape::Noop).0;
    let clip = p.clip_rect();
    p.ctx().graphics_mut(|g| {
        let list = g.entry(p.layer_id());
        for i in start.0..end {
            list.mutate_shape(egui::layers::ShapeIdx(i), |cs| {
                // A turned shape reaches past its own box: clip it to the sheet only.
                cs.clip_rect = clip;
                turn_shape(&mut cs.shape, c, deg);
            });
        }
    });
}

fn turn_shape(shape: &mut egui::Shape, c: Pos2, deg: f32) {
    use egui::Shape;
    let t = |q: &mut Pos2| *q = crate::frame::turn(*q, c, deg);
    match shape {
        Shape::Noop | Shape::Callback(_) | Shape::Band(_) => {}
        Shape::Vec(v) => v.iter_mut().for_each(|s| turn_shape(s, c, deg)),
        Shape::Circle(k) => t(&mut k.center),
        Shape::Ellipse(e) => {
            let pts = (0..64)
                .map(|i| {
                    let a = i as f32 / 64.0 * std::f32::consts::TAU;
                    crate::frame::turn(e.center + vec2(e.radius.x * a.cos(), e.radius.y * a.sin()), c, deg)
                })
                .collect();
            *shape = Shape::Path(PathShape::convex_polygon(pts, e.fill, e.stroke));
        }
        Shape::LineSegment { points, .. } => points.iter_mut().for_each(t),
        Shape::Path(path) => path.points.iter_mut().for_each(t),
        Shape::Rect(r) => {
            let pts = rounded_rect_points(r.rect, f32::from(r.corner_radius.nw)).into_iter().map(|q| crate::frame::turn(q, c, deg)).collect();
            *shape = Shape::Path(PathShape::convex_polygon(pts, r.fill, r.stroke));
        }
        Shape::Text(text) => {
            t(&mut text.pos);
            text.angle += deg.to_radians();
        }
        Shape::Mesh(m) => std::sync::Arc::make_mut(m).vertices.iter_mut().for_each(|v| t(&mut v.pos)),
        Shape::QuadraticBezier(b) => b.points.iter_mut().for_each(t),
        Shape::CubicBezier(b) => b.points.iter_mut().for_each(t),
    }
}

/// The outline of `r` with corners rounded by `radius`, clockwise from the top left.
fn rounded_rect_points(r: Rect, radius: f32) -> Vec<Pos2> {
    let rad = radius.min(r.width() / 2.0).min(r.height() / 2.0).max(0.0);
    if rad < 0.5 {
        return vec![r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()];
    }
    let corners = [
        (pos2(r.left() + rad, r.top() + rad), 180.0_f32),
        (pos2(r.right() - rad, r.top() + rad), 270.0),
        (pos2(r.right() - rad, r.bottom() - rad), 0.0),
        (pos2(r.left() + rad, r.bottom() - rad), 90.0),
    ];
    corners
        .into_iter()
        .flat_map(|(o, from)| (0..=8).map(move |i| (from + i as f32 * 90.0 / 8.0).to_radians()).map(move |a| o + vec2(a.cos(), a.sin()) * rad))
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::Cell;

    use gridcraft_chart::Measure;

    use super::*;

    thread_local! {
        /// Charts resolved and rendered on this thread (a test runs on its own thread).
        pub(crate) static RENDERS: Cell<usize> = const { Cell::new(0) };
    }

    /// The production measure is not monotone for labels with a line break: egui lays the text out
    /// line by line, so ending a prefix with `\n…` can be narrower than the shorter `iii…`. The
    /// chart's label fitting must not assume otherwise (#1152).
    #[test]
    fn egui_measure_shrinks_when_a_prefix_ends_in_a_line_break() {
        let ctx = egui::Context::default();
        ctx.set_fonts(theme::pinned_font_definitions());
        let mut checked = false;
        // Fonts are ready from the second pass on.
        for _ in 0..2 {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                let m = EguiMeasure { painter: ui.painter(), z: 1.0 };
                let (short, long) = (m.text_width("iii…", 11.0, false), m.text_width("iiii\n…", 11.0, false));
                checked = long < short;
            });
            out.textures_delta.clear();
        }
        assert!(checked);
    }
}

#[cfg(test)]
mod hit_tests {
    use gridcraft_engine::Session;
    use serde_json::json;

    use super::*;

    fn session_with(chart_type: &str, range: &str, values: serde_json::Value) -> Session {
        let mut session = Session::new();
        session.new_workbook();
        session.execute("range.setValues", json!({"range": "A1", "values": values})).unwrap();
        session.execute("insert.chart", json!({"type": chart_type, "range": range, "width": 320, "height": 240})).unwrap();
        session
    }

    fn chart_rect(chart: &gridcraft_engine::model::Chart) -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(chart.anchor.width, chart.anchor.height))
    }

    #[test]
    fn rtl_accessibility_surface_intersects_the_mirrored_cell_area() {
        let mut sh = gridcraft_engine::model::Sheet::new("S");
        sh.right_to_left = true;
        let geo = Geo::new(&sh, Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 100.0)), vec2(0.0, 0.0));
        // A chart at the logical right edge maps to the screen left edge, next to the mirrored
        // row-header boundary; intersecting with the unmirrored cells makes it vanish.
        let chart = Rect::from_min_max(pos2(geo.cells.right() - 20.0, 30.0), pos2(geo.cells.right(), 80.0));
        let visible = accessible_surface_rect(&geo, chart);
        assert!(visible.width() > 0.0 && visible.height() > 0.0, "the mirrored intersection is visible: {visible:?}");
        assert!((visible.left() - geo.mirror_rect(geo.cells).left()).abs() < 0.01);
        assert!(geo.mirror_rect(chart).intersect(geo.cells).width() <= 0.0, "mixing screen and logical cells has no overlap");
    }

    #[test]
    fn replacing_a_chart_clears_the_selection_in_every_window() {
        let ctx = egui::Context::default();
        set_element_scope(&ctx, (7, 1));
        select_element(&ctx, 4, ChartElement::Title);
        set_element_scope(&ctx, (7, 2));
        select_element(&ctx, 4, ChartElement::Legend);
        set_element_scope(&ctx, (7, 1));
        clear_element(&ctx, 4);
        assert_eq!(selected_element(&ctx, 4), ChartElement::ChartArea);
        set_element_scope(&ctx, (7, 2));
        assert_eq!(selected_element(&ctx, 4), ChartElement::ChartArea, "the other window's selection on the replaced chart is cleared too");
        // A window on a different workbook keeps its selection for a chart with the same id.
        set_element_scope(&ctx, (8, 2));
        select_element(&ctx, 4, ChartElement::Title);
        set_element_scope(&ctx, (7, 2));
        clear_element(&ctx, 4);
        set_element_scope(&ctx, (8, 2));
        assert_eq!(selected_element(&ctx, 4), ChartElement::Title);
    }

    #[test]
    fn removing_a_series_remaps_every_windows_selection() {
        let ctx = egui::Context::default();
        set_element_scope(&ctx, (7, 1));
        select_element(&ctx, 4, ChartElement::Series(0));
        set_element_scope(&ctx, (7, 2));
        select_element(&ctx, 4, ChartElement::Series(1));
        let bounds_key = bounds_id(&ctx, 4);
        ctx.data_mut(|d| d.insert_temp(bounds_key, (ChartElement::Series(1), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)))));
        set_element_scope(&ctx, (7, 3));
        select_element(&ctx, 4, ChartElement::Series(2));
        set_element_scope(&ctx, (7, 4));
        select_element(&ctx, 4, ChartElement::Title);
        set_element_scope(&ctx, (8, 2));
        select_element(&ctx, 4, ChartElement::Series(1));

        set_element_scope(&ctx, (7, 1));
        remap_removed_series(&ctx, 4, 0);
        assert_eq!(selected_element(&ctx, 4), ChartElement::Series(usize::MAX), "the removed series becomes a non-destructive sentinel");
        set_element_scope(&ctx, (7, 2));
        assert_eq!(selected_element(&ctx, 4), ChartElement::Series(0), "a higher series keeps its identity after the shift");
        assert!(ctx.data_mut(|d| d.get_temp::<(ChartElement, Rect)>(bounds_key)).is_none(), "the shifted selection's cached bounds are invalidated");
        set_element_scope(&ctx, (7, 3));
        assert_eq!(selected_element(&ctx, 4), ChartElement::Series(1));
        set_element_scope(&ctx, (7, 4));
        assert_eq!(selected_element(&ctx, 4), ChartElement::Title, "unrelated elements stay selected");
        set_element_scope(&ctx, (8, 2));
        assert_eq!(selected_element(&ctx, 4), ChartElement::Series(1), "another workbook keeps its own selection");
    }

    #[test]
    fn solid_pie_and_doughnut_slices_hit_their_series_and_the_hole_misses() {
        for kind in ["pie", "doughnut"] {
            let session = session_with(kind, "A1:B3", json!([["Region", "Share"], ["North", 60], ["South", 40]]));
            let wb = &session.doc().unwrap().wb;
            let chart = &wb.active().unwrap().charts[0];
            let rect = chart_rect(chart);
            let ctx = egui::Context::default();
            let mut checked = false;
            let mut out = ctx.run_ui(Default::default(), |ui| {
                let data = gridcraft_chart::resolve(wb, 0, chart);
                let m = EguiMeasure { painter: ui.painter(), z: 1.0 };
                let drawing = gridcraft_chart::render_drawing(chart, &data, chart.anchor.width, chart.anchor.height, &m);
                let wedge = drawing.prims.iter().find_map(|p| match p {
                    Prim::Wedge { cx, cy, r_outer, r_inner, a0, a1, .. } => Some((*cx, *cy, *r_outer, *r_inner, (*a0 + *a1) / 2.0)),
                    _ => None,
                });
                let (cx, cy, r_outer, r_inner, mid) = wedge.unwrap_or_else(|| panic!("{kind} draws wedges"));
                let radius = (r_inner + r_outer) / 2.0;
                let inside = rect.min + vec2(cx + radius * mid.sin(), cy - radius * mid.cos());
                let hit = element_at(ui, wb, 0, chart, rect, inside);
                assert_eq!(hit, ChartElement::Series(0), "{kind}: a click inside a slice selects its series, got {hit:?}");
                if kind == "doughnut" {
                    let cover = element_at(ui, wb, 0, chart, rect, rect.min + vec2(cx, cy));
                    assert!(!matches!(cover, ChartElement::Series(_)), "the doughnut hole does not hit a slice: {cover:?}");
                }
                checked = true;
            });
            out.textures_delta.clear();
            assert!(checked);
        }
    }

    #[test]
    fn a_picture_filled_data_label_background_selects_the_label() {
        use gridcraft_engine::model::{ChartDataLabels, ChartPictureFill, ChartSurface};
        /// A 1×1 opaque-red PNG.
        const RED_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP4z8DwHwAFAAH/VscvDQAAAABJRU5ErkJggg==";
        let session = session_with("column", "A1:B3", json!([["Month", "East"], ["Jan", 5], ["Feb", 7]]));
        let wb = &session.doc().unwrap().wb;
        let mut chart = wb.active().unwrap().charts[0].clone();
        chart.data_labels = true;
        chart.format.data_label_options = Some(ChartDataLabels {
            text: gridcraft_engine::model::ChartTextFormat { size: Some(72.0), ..Default::default() },
            fill: ChartSurface {
                picture: Some(ChartPictureFill {
                    data: std::sync::Arc::new(gridcraft_engine::model::b64::decode(RED_PNG_B64).unwrap_or_default()),
                    mime: "image/png".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
            ..Default::default()
        });
        let rect = chart_rect(&chart);
        let ctx = egui::Context::default();
        let mut checked = false;
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let data = gridcraft_chart::resolve(wb, 0, &chart);
            let m = EguiMeasure { painter: ui.painter(), z: 1.0 };
            let drawing = gridcraft_chart::render_drawing(&chart, &data, chart.anchor.width, chart.anchor.height, &m);
            let image = drawing
                .prims
                .iter()
                .enumerate()
                .find_map(|(i, p)| match p {
                    Prim::Image { x, y, w, h, .. } if drawing.is_data_label(i) && drawing.owner(i).is_some() => {
                        Some(Rect::from_min_size(pos2(*x, *y), vec2(*w, *h)))
                    }
                    _ => None,
                })
                .expect("the picture-filled data label draws tiles");
            // The text primitive's hit box, as `element_at` tests it.
            let text_boxes: Vec<Rect> = drawing
                .prims
                .iter()
                .filter_map(|p| {
                    let Prim::Text { x, y, text, size, bold, format, align, valign, rotation, .. } = p else { return None };
                    if *rotation != 0.0 {
                        return None;
                    }
                    let sz = ui.painter().layout_no_wrap(text.clone(), text_font(format, *size, *bold), Color32::BLACK).size();
                    let ax = match align {
                        HAlign::Left => 0.0,
                        HAlign::Center => 0.5,
                        HAlign::Right => 1.0,
                    };
                    let ay = match valign {
                        VAlign::Top => 0.0,
                        VAlign::Middle => 0.5,
                        VAlign::Bottom => 1.0,
                    };
                    let local = Rect::from_min_size(pos2(-sz.x * ax, -sz.y * ay), sz).expand(3.0);
                    Some(Rect::from_min_size(pos2(*x + local.min.x, *y + local.min.y), local.size()))
                })
                .collect();
            let mut probe = None;
            for yi in 0..=8 {
                for xi in 0..=8 {
                    let pt = image.min + vec2(image.width() * xi as f32 / 8.0, image.height() * yi as f32 / 8.0);
                    if !text_boxes.iter().any(|r| r.contains(pt)) {
                        probe = Some(pt);
                        break;
                    }
                }
                if probe.is_some() {
                    break;
                }
            }
            let probe = probe.expect("a point on the label's picture background outside the text box");
            let hit = element_at(ui, wb, 0, &chart, rect, rect.min + probe.to_vec2());
            assert_eq!(hit, ChartElement::DataLabels, "a click on the picture-backed label background selects the label");
            checked = true;
        });
        out.textures_delta.clear();
        assert!(checked);
    }

    #[test]
    fn a_click_on_an_overlaid_legend_swatch_selects_the_legend_and_a_bar_selects_its_series() {
        let session = session_with("column", "A1:C4", json!([["Month", "East", "West"], ["Jan", 5, 3], ["Feb", 7, 4], ["Mar", 9, 6]]));
        let wb = &session.doc().unwrap().wb;
        let mut chart = wb.active().unwrap().charts[0].clone();
        chart.format.legend_overlay = true;
        chart.format.legend_position = Some([0.8, 0.1]);
        let rect = chart_rect(&chart);
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let data = gridcraft_chart::resolve(wb, 0, &chart);
            let m = EguiMeasure { painter: ui.painter(), z: 1.0 };
            let drawing = gridcraft_chart::render_drawing(&chart, &data, chart.anchor.width, chart.anchor.height, &m);
            assert!(!drawing.legend.is_empty(), "the renderer tags the legend's primitives");
            let swatch = drawing
                .legend
                .iter()
                .find_map(|&(from, to)| {
                    drawing.prims[from..to].iter().find_map(|p| match p {
                        Prim::Rect { x, y, w, h, fill: Some(_), .. } => Some(Rect::from_min_size(pos2(*x, *y), vec2(*w, *h))),
                        _ => None,
                    })
                })
                .expect("a legend swatch box");
            let hit = element_at(ui, wb, 0, &chart, rect, rect.min + swatch.center().to_vec2());
            assert_eq!(hit, ChartElement::Legend, "clicking a legend swatch selects the Legend");

            let bar = drawing
                .prims
                .iter()
                .enumerate()
                .find_map(|(i, p)| {
                    if drawing.owner(i) != Some(0) || drawing.is_legend(i) {
                        return None;
                    }
                    match p {
                        Prim::Rect { x, y, w, h, .. } if *w > 10.0 && *h > 10.0 => Some(Rect::from_min_size(pos2(*x, *y), vec2(*w, *h))),
                        _ => None,
                    }
                })
                .expect("a bar owned by series 0");
            assert!(bar.center().x < rect.width() * 0.5, "the picked bar is on the left, away from the overlay legend: {bar:?}");
            let hit = element_at(ui, wb, 0, &chart, rect, rect.min + bar.center().to_vec2());
            assert_eq!(hit, ChartElement::Series(0), "a direct click on a bar still selects its series");
        });
        out.textures_delta.clear();
    }
}

#[cfg(test)]
mod selection_tests {
    use super::{Drawing, Prim, Rect, SeriesSelectionMark, merge_tiles, pos2, series_selection_marks, vec2};
    use std::sync::Arc;

    fn bar(x: f32, color: [u8; 4]) -> Prim {
        Prim::Rect { x, y: 3.0, w: 8.0, h: 12.0, fill: Some(color), stroke: None, radius: 0.0 }
    }

    fn tile(x: f32) -> Prim {
        Prim::Image {
            x,
            y: 20.0,
            w: 6.0,
            h: 6.0,
            data: Arc::new(vec![1, 2, 3]),
            mime: "image/png".into(),
            alpha: 1.0,
            source: None,
            clip: None,
            fallback: None,
            fallback_clip: None,
            decorative: false,
        }
    }

    #[test]
    fn marks_follow_ownership_when_two_series_share_a_colour() {
        let color = [30, 100, 180, 255];
        let drawing = Drawing {
            prims: vec![bar(2.0, color), bar(14.0, color), tile(20.0), tile(26.0)],
            owners: vec![Some(0), Some(1), Some(1), Some(1)],
            tiles: Vec::new(),
            legend: Vec::new(),
            labels: Vec::new(),
        };
        let first = series_selection_marks(&drawing, &[color], 0);
        assert_eq!(first.len(), 1, "series 0 is marked on its own bar only: {first:?}");
        let second = series_selection_marks(&drawing, &[color], 1);
        assert_eq!(second.len(), 2, "series 1 keeps its bar and its picture: {second:?}");
        assert!(
            second.iter().any(|m| matches!(m, SeriesSelectionMark::Shape(r) if *r == Rect::from_min_size(pos2(20.0, 20.0), vec2(12.0, 6.0)))),
            "the abutting tiles of a picture fill mark the box they cover: {second:?}"
        );
    }

    #[test]
    fn selection_merges_tiles_within_a_datum_and_keeps_other_datums_separate() {
        let color = [30, 100, 180, 255];
        let drawing = Drawing {
            prims: vec![tile(0.0), tile(4.0), tile(8.0)],
            owners: vec![Some(0), Some(0), Some(0)],
            tiles: vec![(0, 2), (2, 3)],
            legend: Vec::new(),
            labels: Vec::new(),
        };
        let marks = series_selection_marks(&drawing, &[color], 0);
        let boxes: Vec<Rect> = marks
            .iter()
            .filter_map(|m| match m {
                SeriesSelectionMark::Shape(r) => Some(*r),
                _ => None,
            })
            .collect();
        assert_eq!(boxes.len(), 2, "one mark per picture-filled datum: {boxes:?}");
        assert_eq!(boxes[0], Rect::from_min_size(pos2(0.0, 20.0), vec2(10.0, 6.0)), "tiles of one datum cover its box");
        assert_eq!(boxes[1], Rect::from_min_size(pos2(8.0, 20.0), vec2(6.0, 6.0)), "a touching tile of the next datum stays separate");
    }

    #[test]
    fn many_picture_filled_datums_are_marked_without_pairwise_intersections() {
        let color = [30, 100, 180, 255];
        let n = 2000;
        let prims: Vec<Prim> = (0..n).map(|i| tile(i as f32 * 20.0)).collect();
        let drawing =
            Drawing { prims, owners: vec![Some(0); n], tiles: (0..n).map(|i| (i, i + 1)).collect(), legend: Vec::new(), labels: Vec::new() };
        let marks = series_selection_marks(&drawing, &[color], 0);
        assert_eq!(marks.len(), n, "each stretched picture bar is marked once, from its own tile range");
    }

    #[test]
    fn touching_tiles_merge_into_the_boxes_they_cover() {
        let a = Rect::from_min_size(pos2(0.0, 0.0), vec2(4.0, 4.0));
        let b = Rect::from_min_size(pos2(4.0, 0.0), vec2(4.0, 4.0));
        let far = Rect::from_min_size(pos2(40.0, 0.0), vec2(4.0, 4.0));
        assert_eq!(merge_tiles(vec![a, b, far]), [a.union(b), far], "one box per tiled shape");
        assert_eq!(merge_tiles(vec![a]), [a]);
        assert!(merge_tiles(vec![]).is_empty());
    }

    #[test]
    fn selected_legend_bounds_follow_overlay_layout_without_another_hit() {
        use super::*;
        use gridcraft_engine::Session;
        use serde_json::json;
        let mut session = Session::new();
        session.new_workbook();
        session.execute("range.setValues", json!({"range":"A1","values":[["X","Measured","Comparison"],[1,2,3],[2,4,5],[3,6,7]]})).unwrap();
        session.execute("insert.chart", json!({"type":"line","range":"A1:C4"})).unwrap();
        let wb = &session.doc().unwrap().wb;
        let mut chart = wb.active().unwrap().charts[0].clone();
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let data = gridcraft_chart::resolve(wb, 0, &chart);
            let render = |chart: &gridcraft_engine::model::Chart| {
                gridcraft_chart::render_drawing(chart, &data, chart.anchor.width, chart.anchor.height, &EguiMeasure { painter: ui.painter(), z: 1.0 })
            };
            let before = element_bounds(ui.painter(), &chart, &data, &render(&chart), ChartElement::Legend, Rect::NOTHING);
            assert!(before.is_finite());
            select_element(&ctx, chart.id, ChartElement::Legend);
            let key = bounds_id(&ctx, chart.id);
            ctx.data_mut(|d| d.insert_temp(key, (ChartElement::Legend, before)));
            chart.format.legend_overlay = true;
            chart.format.legend_position = Some([0.2, 0.25]);
            let prims = render(&chart);
            let after = refresh_element_bounds(ui.painter(), &chart, &data, &prims, ChartElement::Legend, before);
            assert!(after.is_finite());
            assert!((after.center() - before.center()).length() > 20.0);
            assert_eq!(selected_element(&ctx, chart.id), ChartElement::Legend);
            assert_eq!(ctx.data_mut(|d| d.get_temp::<(ChartElement, Rect)>(key)).unwrap().1, after);
        });
        output.textures_delta.clear();
    }

    #[test]
    fn keyboard_selected_element_populates_bounds_without_hit_testing() {
        use super::*;
        use gridcraft_engine::Session;
        use serde_json::json;
        let mut session = Session::new();
        session.new_workbook();
        session.execute("range.setValues", json!({"range":"A1","values":[["X","Measured","Comparison"],[1,2,3],[2,4,5],[3,6,7]]})).unwrap();
        session.execute("insert.chart", json!({"type":"line","range":"A1:C4"})).unwrap();
        let wb = &session.doc().unwrap().wb;
        let chart = &wb.active().unwrap().charts[0];
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let data = gridcraft_chart::resolve(wb, 0, chart);
            let drawing = gridcraft_chart::render_drawing(
                chart,
                &data,
                chart.anchor.width,
                chart.anchor.height,
                &EguiMeasure { painter: ui.painter(), z: 1.0 },
            );
            select_element(&ctx, chart.id, ChartElement::Legend);
            let key = bounds_id(&ctx, chart.id);
            assert!(ctx.data_mut(|d| d.get_temp::<(ChartElement, Rect)>(key)).is_none());
            let (selected, bounds) = selected_element_bounds(ui.painter(), chart, &data, &drawing).unwrap();
            assert_eq!(selected, ChartElement::Legend);
            assert!(bounds.is_finite());
            assert_eq!(ctx.data_mut(|d| d.get_temp::<(ChartElement, Rect)>(key)).unwrap(), (selected, bounds));
        });
        output.textures_delta.clear();
    }

    #[test]
    fn a_line_only_series_falls_back_to_a_bounds_highlight() {
        let color = [30, 100, 180, 255];
        let prims = [Prim::Line { pts: vec![[1.0, 30.0], [10.0, 20.0], [20.0, 25.0]], color, width: 1.5, dash: false }];
        let drawing = Drawing::unowned(prims.to_vec());
        let marks = series_selection_marks(&drawing, &[color], 0);
        assert!(marks.is_empty(), "a line segment itself produces no mark");
        let bounds = Rect::from_min_max(pos2(1.0, 20.0), pos2(20.0, 30.0));
        let highlight = super::series_bounds_highlight(&marks, bounds, pos2(0.0, 0.0), 2.0).expect("a line-only series gets a bounds highlight");
        assert!(
            (highlight.width() - 44.0).abs() < 0.01 && (highlight.height() - 26.0).abs() < 0.01,
            "bounds scaled by zoom plus padding: {highlight:?}"
        );
        let with_points = Drawing::unowned(vec![Prim::Circle { cx: 10.0, cy: 20.0, r: 3.0, fill: Some(color), stroke: None }]);
        let point_marks = series_selection_marks(&with_points, &[color], 0);
        assert!(super::series_bounds_highlight(&point_marks, bounds, pos2(0.0, 0.0), 2.0).is_none(), "a series with marks keeps its marks");
    }

    #[test]
    fn series_selection_marks_bars_and_explicit_points_but_not_line_segments() {
        let color = [30, 100, 180, 255];
        let prims = [
            Prim::Rect { x: 2.0, y: 3.0, w: 8.0, h: 12.0, fill: Some(color), stroke: None, radius: 0.0 },
            Prim::Rect { x: 14.0, y: 5.0, w: 8.0, h: 10.0, fill: Some(color), stroke: None, radius: 0.0 },
            Prim::Line { pts: vec![[1.0, 30.0], [10.0, 20.0], [20.0, 25.0]], color, width: 1.5, dash: false },
            Prim::Circle { cx: 10.0, cy: 20.0, r: 3.0, fill: Some(color), stroke: None },
            Prim::Circle { cx: 20.0, cy: 25.0, r: 3.0, fill: Some(color), stroke: None },
        ];

        let marks = series_selection_marks(&Drawing::unowned(prims.to_vec()), &[color], 0);

        assert_eq!(marks.len(), 4);
        assert!(matches!(marks[0], SeriesSelectionMark::Shape(_)));
        assert!(matches!(marks[1], SeriesSelectionMark::Shape(_)));
        assert_eq!(marks[2..], [SeriesSelectionMark::Point(egui::pos2(10.0, 20.0)), SeriesSelectionMark::Point(egui::pos2(20.0, 25.0)),]);
    }
}

#[cfg(test)]
mod shape_preset_paint_tests {
    use gridcraft_engine::model::{Anchor, Color, EquationCache, ShapeFormat};
    use gridcraft_shapes::ShapePreset;

    use super::*;

    /// A shape painting its preset (or its legacy kind) into a plain painter, so the test sees the
    /// primitives the sheet would add.
    fn paint(preset: Option<ShapePreset>, kind: ShapeKind, fill: Color, line: Color, no_line: bool) -> Vec<egui::Shape> {
        let sp = Shape {
            id: 1,
            kind,
            preset,
            anchor: Anchor { width: 100.0, height: 60.0, ..Anchor::default() },
            fill,
            line,
            text: String::new(),
            format: ShapeFormat { no_line, ..ShapeFormat::default() },
            rotation: 0.0,
            math: EquationCache::default(),
        };
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let wb = &session.doc().unwrap().wb;
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let r = Rect::from_min_size(pos2(10.0, 20.0), vec2(sp.anchor.width, sp.anchor.height));
            let fill = sp.fill.resolve(&wb.theme).map(theme::color32).unwrap_or(Color32::TRANSPARENT);
            let line =
                if sp.format.no_line { Color32::TRANSPARENT } else { sp.line.resolve(&wb.theme).map(theme::color32).unwrap_or(Color32::DARK_GRAY) };
            assert!(paint_shape_geometry(ui.painter(), r, &sp, wb, 1.0, fill, line));
        });
        out.textures_delta.clear();
        out.shapes.into_iter().map(|s| s.shape).collect()
    }

    #[test]
    fn star5_preset_paints_its_geometry_filled_and_stroked() {
        let (fill, line) = (Color::rgb(200, 30, 40), Color::rgb(10, 20, 30));
        let painted = paint(Some(ShapePreset::Star5), ShapeKind::Rectangle, fill, line, false);
        let geometry = gridcraft_shapes::geometry(ShapePreset::Star5, 100.0, 60.0);
        let outline = &geometry[0].points;
        assert_eq!(painted.len(), 2, "a star is one fill mesh plus its outline");

        // The fill is a single mesh: shared vertices mean no AA seams between the ears and no
        // feathering hairlines outside the outline.
        let egui::Shape::Mesh(mesh) = &painted[0] else { panic!("expected a fill mesh, got {:?}", painted[0]) };
        assert_eq!(mesh.vertices.len(), outline.len());
        assert_eq!(mesh.indices.len(), 3 * (outline.len() - 2));
        assert!(mesh.vertices.iter().all(|v| v.color == Color32::from_rgb(200, 30, 40)));
        // Translated into the anchor rect, not painted at the origin.
        assert!(mesh.vertices.iter().all(|v| v.pos.x >= 10.0 && v.pos.y >= 20.0));
        assert!(mesh.vertices.iter().all(|v| v.pos.x <= 110.0 && v.pos.y <= 80.0));

        // The full outline is stroked on top, unfilled.
        let egui::Shape::Path(stroked) = &painted[1] else { panic!("expected the outline path") };
        assert_eq!(stroked.points.len(), outline.len());
        assert!(stroked.closed);
        assert_eq!(stroked.fill, Color32::TRANSPARENT);
        assert_eq!(stroked.stroke.color, egui::epaint::ColorMode::Solid(Color32::from_rgb(10, 20, 30)));
        assert_eq!(stroked.points, outline.iter().map(|q| pos2(10.0 + q[0], 20.0 + q[1])).collect::<Vec<_>>(),);
    }

    #[test]
    fn donut_preset_leaves_its_hole_transparent() {
        let (fill, line) = (Color::rgb(200, 30, 40), Color::rgb(10, 20, 30));
        let painted = paint(Some(ShapePreset::Donut), ShapeKind::Rectangle, fill, line, false);
        let paths = gridcraft_shapes::geometry(ShapePreset::Donut, 100.0, 60.0);
        assert!(paths[0].closed && !paths[0].hole, "the outer ellipse is the filled contour");
        assert!(paths[1].hole, "the inner ellipse is its hole");

        let meshes: Vec<&egui::Mesh> = painted
            .iter()
            .filter_map(|s| match s {
                egui::Shape::Mesh(m) => Some(&**m),
                _ => None,
            })
            .collect();
        assert_eq!(meshes.len(), 1, "the ring is one region, not a fill per contour");
        assert_eq!(meshes[0].vertices.len(), paths[0].points.len() + paths[1].points.len(), "outline then hole, shared in one mesh");

        // Both contours keep their boundary, and nothing is painted where the hole is.
        let stroked: Vec<&egui::epaint::PathShape> = painted
            .iter()
            .filter_map(|s| match s {
                egui::Shape::Path(p) => Some(p),
                _ => None,
            })
            .collect();
        assert_eq!(stroked.len(), 2, "the hole is still stroked");
        assert!(stroked.iter().all(|path| path.closed && path.fill == Color32::TRANSPARENT));
        // The box is 100x60 at (10, 20): the ring is 15 points wide, so 42 points from the centre
        // along x is filled and the centre itself is not.
        let (centre, ring) = (pos2(60.0, 50.0), pos2(102.0, 50.0));
        let v = |i: u32| meshes[0].vertices[i as usize].pos;
        let covers = |p: Pos2, [a, b, c]: [u32; 3]| {
            let side = |q: Pos2, r: Pos2| (r.x - q.x) * (p.y - q.y) - (r.y - q.y) * (p.x - q.x);
            let (d1, d2, d3) = (side(v(a), v(b)), side(v(b), v(c)), side(v(c), v(a)));
            !((d1 < 0.0 || d2 < 0.0 || d3 < 0.0) && (d1 > 0.0 || d2 > 0.0 || d3 > 0.0))
        };
        assert!(meshes[0].indices.chunks(3).any(|t| covers(ring, [t[0], t[1], t[2]])), "the ring itself is not filled");
        assert!(!meshes[0].indices.chunks(3).any(|t| covers(centre, [t[0], t[1], t[2]])), "a triangle covers the donut's centre");
    }

    #[test]
    fn every_closed_preset_path_paints_exactly_one_fill_mesh() {
        for preset in [ShapePreset::Heart, ShapePreset::Star5, ShapePreset::Ellipse, ShapePreset::RoundRect] {
            let painted = paint(Some(preset), ShapeKind::Rectangle, Color::rgb(200, 30, 40), Color::rgb(10, 20, 30), false);
            let paths = gridcraft_shapes::geometry(preset, 100.0, 60.0);
            let closed: Vec<_> = paths.iter().filter(|p| p.closed).collect();
            let meshes: Vec<_> = painted
                .iter()
                .filter_map(|s| match s {
                    egui::Shape::Mesh(mesh) => Some(mesh),
                    _ => None,
                })
                .collect();
            assert_eq!(meshes.len(), closed.len(), "{preset:?}: one fill mesh per closed path");
            for (mesh, path) in meshes.iter().zip(&closed) {
                let n = path.points.len();
                assert_eq!(mesh.vertices.len(), n, "{preset:?}");
                assert_eq!(mesh.indices.len(), 3 * (n - 2), "{preset:?}");
            }
            assert_eq!(painted.len(), 2 * closed.len(), "{preset:?}: a mesh and an outline per closed path");
        }
    }

    #[test]
    fn open_line_preset_strokes_without_filling() {
        let (fill, line) = (Color::rgb(200, 30, 40), Color::rgb(10, 20, 30));
        let painted = paint(Some(ShapePreset::Line), ShapeKind::Rectangle, fill, line, false);
        assert_eq!(painted.len(), 1);
        let egui::Shape::Path(path) = &painted[0] else { panic!("expected a path, got {:?}", painted[0]) };
        assert!(!path.closed);
        assert_eq!(path.fill, Color32::TRANSPARENT);
        assert_eq!(path.stroke.color, egui::epaint::ColorMode::Solid(Color32::from_rgb(10, 20, 30)));
        assert_eq!(path.points, vec![pos2(10.0, 20.0), pos2(110.0, 80.0)]);
    }

    #[test]
    fn preset_honours_no_line() {
        let painted = paint(Some(ShapePreset::Star5), ShapeKind::Rectangle, Color::rgb(200, 30, 40), Color::rgb(10, 20, 30), true);
        let egui::Shape::Mesh(mesh) = &painted[0] else { panic!("expected a fill mesh") };
        assert!(mesh.vertices.iter().all(|v| v.color == Color32::from_rgb(200, 30, 40)));
        let egui::Shape::Path(path) = &painted[1] else { panic!("expected the outline path") };
        assert_eq!(path.stroke.color, egui::epaint::ColorMode::TRANSPARENT);
        assert_eq!(path.fill, Color32::TRANSPARENT);
    }

    #[test]
    fn preset_less_rectangle_keeps_its_primitive_rectangles() {
        let painted = paint(None, ShapeKind::Rectangle, Color::rgb(200, 30, 40), Color::rgb(10, 20, 30), false);
        assert_eq!(painted.len(), 2, "a legacy rectangle is a fill and a stroke");
        let [egui::Shape::Rect(fill), egui::Shape::Rect(stroke)] = &painted[..] else { panic!("expected two rects") };
        assert_eq!(fill.fill, Color32::from_rgb(200, 30, 40));
        assert_eq!(stroke.stroke.color, Color32::from_rgb(10, 20, 30));
        assert_eq!(fill.rect, Rect::from_min_size(pos2(10.0, 20.0), vec2(100.0, 60.0)));
    }
}

#[cfg(test)]
mod chart_image_tests {
    use super::*;

    fn png(w: u32, h: u32, color: [u8; 4]) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(w, h, image::Rgba(color));
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    fn image_prim(data: &[u8], alpha: f32, source: Option<[f32; 4]>) -> Prim {
        image_prim_with_clip(data, alpha, source, None)
    }

    fn image_prim_with_clip(data: &[u8], alpha: f32, source: Option<[f32; 4]>, clip: Option<Vec<[f32; 2]>>) -> Prim {
        Prim::Image {
            x: 10.0,
            y: 20.0,
            w: 40.0,
            h: 30.0,
            data: Arc::new(data.to_vec()),
            mime: "image/png".into(),
            alpha,
            source,
            clip: clip.map(std::sync::Arc::new),
            fallback: None,
            fallback_clip: None,
            decorative: false,
        }
    }

    /// Paints `prims` in one frame and returns the shapes they added.
    fn paint(ctx: &egui::Context, prims: &[Prim]) -> Vec<egui::Shape> {
        let mut out = ctx.run_ui(Default::default(), |ui| {
            paint_prims(ui.painter(), pos2(5.0, 7.0), prims, 2.0);
        });
        let shapes = out.shapes.into_iter().map(|shape| shape.shape).collect();
        out.textures_delta.clear();
        shapes
    }

    fn mesh_textures(shapes: &[egui::Shape]) -> Vec<egui::TextureId> {
        let meshes: Vec<&egui::Mesh> = shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Mesh(mesh) => Some(&**mesh),
                _ => None,
            })
            .collect();
        for mesh in &meshes {
            assert_eq!(mesh.indices.len(), 6, "an image is a quad");
            assert_ne!(mesh.texture_id, egui::TextureId::default());
        }
        meshes.iter().map(|mesh| mesh.texture_id).collect()
    }

    fn mesh_texture(shapes: &[egui::Shape]) -> egui::TextureId {
        let ids = mesh_textures(shapes);
        assert_eq!(ids.len(), 1, "an image is one textured mesh");
        ids[0]
    }

    #[test]
    fn a_red_image_prim_decodes_to_red_and_paints_a_texture() {
        let data = png(1, 1, [255, 0, 0, 255]);
        let decoded = decode_image(&data).expect("a 1x1 PNG decodes");
        assert_eq!(decoded.size, [1, 1]);
        assert_eq!(decoded.pixels[0], Color32::from_rgba_unmultiplied(255, 0, 0, 255));

        let ctx = egui::Context::default();
        let shapes = paint(&ctx, &[image_prim(&data, 1.0, None)]);
        mesh_texture(&shapes);
        assert_eq!(image_cache(&ctx).lock().unwrap().entries.len(), 1);
    }

    #[test]
    fn repeated_frames_reuse_the_same_texture() {
        let data = png(2, 2, [0, 200, 0, 255]);
        let prim = image_prim(&data, 1.0, None);
        let ctx = egui::Context::default();
        let first = mesh_texture(&paint(&ctx, std::slice::from_ref(&prim)));
        let second = mesh_texture(&paint(&ctx, std::slice::from_ref(&prim)));
        assert_eq!(second, first, "a later frame reuses the texture");
        // Two prims over the same bytes (a tiled fill) share it as well.
        assert_eq!(mesh_textures(&paint(&ctx, &[prim.clone(), prim])), [first, first]);
        assert_eq!(image_cache(&ctx).lock().unwrap().entries.len(), 1);
    }

    #[test]
    fn the_crop_and_alpha_reach_the_painted_image() {
        let data = png(4, 4, [10, 20, 30, 255]);
        let ctx = egui::Context::default();
        let shapes = paint(&ctx, &[image_prim(&data, 0.5, Some([0.25, 0.5, 0.75, 1.0]))]);
        let egui::Shape::Mesh(mesh) = &shapes[0] else { panic!("expected a textured mesh") };
        assert_eq!(mesh.vertices[0].uv, pos2(0.25, 0.5));
        assert_eq!(mesh.vertices[3].uv, pos2(0.75, 1.0));
        assert_eq!(mesh.vertices[0].color, Color32::from_white_alpha(128));
    }

    #[test]
    fn a_clipped_image_paints_one_textured_mesh_inside_its_polygon() {
        let data = png(2, 2, [0, 0, 255, 255]);
        // A convex hexagon inside the prim's box (chart coords: 10..50 × 20..50).
        let clip: Vec<[f32; 2]> = (0..6)
            .map(|i| {
                let a = std::f32::consts::TAU * i as f32 / 6.0;
                [30.0 + 12.0 * a.cos(), 35.0 + 9.0 * a.sin()]
            })
            .collect();
        let ctx = egui::Context::default();
        let prim = image_prim_with_clip(&data, 0.5, Some([0.25, 0.5, 0.75, 1.0]), Some(clip.clone()));
        let shapes = paint(&ctx, std::slice::from_ref(&prim));
        assert_eq!(shapes.len(), 1, "a clipped image is one mesh");
        let egui::Shape::Mesh(mesh) = &shapes[0] else { panic!("expected a textured mesh, got {:?}", shapes[0]) };
        assert_ne!(mesh.texture_id, egui::TextureId::default());
        assert_eq!(mesh.vertices.len(), clip.len(), "one shared vertex per clip point");
        assert_eq!(mesh.indices.len(), 3 * (clip.len() - 2), "ear clipping triangulates an n-gon into n-2 triangles");
        assert!(mesh.vertices.iter().all(|v| v.color == Color32::from_white_alpha(128)), "the alpha tint reaches every vertex");
        // Each vertex sits on its clip point (inverse of `origin + q*z`), inside the polygon,
        // and its UV is that point's fraction of the image box mapped into the source crop.
        let contains = |q: [f32; 2]| {
            let mut inside = false;
            for (a, b) in clip.iter().zip(clip.iter().cycle().skip(1)).take(clip.len()) {
                if (a[1] > q[1]) != (b[1] > q[1]) && q[0] < (b[0] - a[0]) * (q[1] - a[1]) / (b[1] - a[1]) + a[0] {
                    inside = !inside;
                }
            }
            inside
        };
        for v in &mesh.vertices {
            let q = [(v.pos.x - 5.0) / 2.0, (v.pos.y - 7.0) / 2.0];
            assert!(clip.iter().any(|c| (c[0] - q[0]).abs() < 1e-4 && (c[1] - q[1]).abs() < 1e-4), "{q:?} is not a clip vertex");
            // Vertices sit on the polygon's boundary; the mesh never reaches outside it.
            let on_edge = clip.iter().zip(clip.iter().cycle().skip(1)).take(clip.len()).any(|(a, b)| {
                let (ab, aq) = ([b[0] - a[0], b[1] - a[1]], [q[0] - a[0], q[1] - a[1]]);
                let t = ((aq[0] * ab[0] + aq[1] * ab[1]) / (ab[0] * ab[0] + ab[1] * ab[1]).max(1e-6)).clamp(0.0, 1.0);
                (aq[0] - ab[0] * t).hypot(aq[1] - ab[1] * t) < 1e-3
            });
            assert!(on_edge || contains(q), "{q:?} is outside the clip polygon");
            let u = 0.25 + (q[0] - 10.0) / 40.0 * 0.5;
            let t = 0.5 + (q[1] - 20.0) / 30.0 * 0.5;
            assert!((v.uv.x - u).abs() < 1e-4 && (v.uv.y - t).abs() < 1e-4, "uv {:?} should be ({u}, {t})", v.uv);
        }
        // Clipping does not change the texture cache: the same bytes are one entry, reused.
        let again = paint(&ctx, std::slice::from_ref(&prim));
        let egui::Shape::Mesh(again) = &again[0] else { panic!("expected a textured mesh") };
        assert_eq!(again.texture_id, mesh.texture_id);
        assert_eq!(image_cache(&ctx).lock().unwrap().entries.len(), 1);
    }

    #[test]
    fn tiles_of_one_picture_are_resolved_once_per_paint() {
        let data = png(2, 2, [0, 0, 255, 255]);
        let prim = image_prim(&data, 1.0, None);
        let ctx = egui::Context::default();
        let tiles: Vec<Prim> = (0..8).map(|_| prim.clone()).collect();
        let ids = mesh_textures(&paint(&ctx, &tiles));
        assert!(ids.iter().all(|id| *id == ids[0]), "all eight tiles share one texture: {ids:?}");
        let shared = image_cache(&ctx);
        let cache = shared.lock().unwrap();
        assert_eq!(cache.resolves, 1, "one hashed payload per paint, not one per tile");
        assert_eq!(cache.uploads, 1, "one upload per paint");
    }

    #[test]
    fn a_picture_the_cache_cannot_keep_is_still_uploaded_once_per_paint() {
        let ctx = egui::Context::default();
        // Fill the persistent cache's item budget, so the picture painted below is not retained.
        for i in 0..super::MAX_IMAGE_CACHE_ITEMS {
            image_texture(&ctx, &png(1, 1, [i as u8, (i / 256) as u8, 7, 255]));
        }
        {
            let shared = image_cache(&ctx);
            let mut cache = shared.lock().unwrap();
            assert_eq!(cache.entries.len(), super::MAX_IMAGE_CACHE_ITEMS, "the budget is full");
            (cache.resolves, cache.uploads) = (0, 0);
        }
        let data = png(3, 3, [9, 9, 9, 255]);
        let prim = image_prim(&data, 1.0, None);
        let ids = mesh_textures(&paint(&ctx, &[prim.clone(), prim]));
        assert_eq!(ids[0], ids[1], "an unretained payload still reuses one texture across its tiles");
        let shared = image_cache(&ctx);
        let cache = shared.lock().unwrap();
        assert_eq!((cache.resolves, cache.uploads), (1, 1), "one decode and one upload for the paint");
    }

    #[test]
    fn fit_texture_shows_oversized_pictures_to_the_backend_limit() {
        let wide = egui::ColorImage::filled([100, 10], Color32::RED);
        let fitted = fit_texture(wide, 50).expect("a fitted picture");
        assert_eq!([fitted.width(), fitted.height()], [50, 5], "the aspect ratio survives the fit");
        let inside = egui::ColorImage::filled([40, 40], Color32::RED);
        let untouched = fit_texture(inside, 50).expect("an in-bounds picture");
        assert_eq!([untouched.width(), untouched.height()], [40, 40], "a picture within the limit is not resized");
    }

    #[test]
    fn the_uploaded_texture_fits_the_active_texture_limit() {
        // egui's own texture atlas needs a 1024-pixel side, so the limit under test is the smallest
        // one a real context can report while still being smaller than the picture.
        let data = png(1_300, 325, [3, 4, 5, 255]);
        let prim = image_prim(&data, 1.0, None);
        let ctx = egui::Context::default();
        let input = egui::RawInput { max_texture_side: Some(1024), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            paint_prims(ui.painter(), pos2(0.0, 0.0), std::slice::from_ref(&prim), 1.0);
        });
        out.textures_delta.clear();
        let shared = image_cache(&ctx);
        let cache = shared.lock().unwrap();
        let texture = cache.entries.values().next().and_then(|e| e.texture.clone()).expect("the picture uploaded");
        let size = texture.size_vec2();
        assert_eq!([size.x as usize, size.y as usize], [1024, 256], "uploaded to the backend's limit, not beyond it");
    }

    #[test]
    fn a_picture_free_chart_paints_only_what_it_did_before() {
        let ctx = egui::Context::default();
        let prims = [
            Prim::Rect { x: 0.0, y: 0.0, w: 30.0, h: 20.0, fill: Some([1, 2, 3, 255]), stroke: None, radius: 0.0 },
            Prim::Line { pts: vec![[0.0, 0.0], [30.0, 20.0]], color: [0, 0, 0, 255], width: 1.0, dash: false },
        ];
        let shapes = paint(&ctx, &prims);
        assert_eq!(shapes.len(), 2);
        assert!(matches!(shapes[0], egui::Shape::Rect(_)));
        assert!(shapes.iter().all(|shape| !matches!(shape, egui::Shape::Mesh(_))), "no image texture is made");
        assert!(image_cache(&ctx).lock().unwrap().entries.is_empty());
    }
}

#[cfg(test)]
mod baseline_area_tests {
    use super::{area_mesh, paired_strip_len};
    use egui::{Color32, Pos2};

    fn mesh_area(mesh: &egui::Mesh) -> f32 {
        mesh.indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|&[i0, i1, i2]| {
                let [a, b, c] = [mesh.vertices[i0 as usize].pos, mesh.vertices[i1 as usize].pos, mesh.vertices[i2 as usize].pos];
                ((b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)).abs() * 0.5
            })
            .sum()
    }

    #[test]
    fn baseline_crossing_area_is_split_into_simple_lobes() {
        // Top [0, 20, 0] over the constant y=10 baseline, as `decimate_area` lays it out.
        let v = vec![
            Pos2::new(0.0, 0.0),
            Pos2::new(10.0, 20.0),
            Pos2::new(20.0, 0.0),
            Pos2::new(20.0, 10.0),
            Pos2::new(10.0, 10.0),
            Pos2::new(0.0, 10.0),
        ];
        assert_eq!(paired_strip_len(&v), Some(3), "the outline is a paired top/base strip");
        let mesh = area_mesh(&v, Color32::BLACK);
        assert!(!mesh.indices.is_empty(), "the area has triangles");
        let area = mesh_area(&mesh);
        assert!((area - 100.0).abs() < 1.0, "both lobes are filled once: {area}");
    }

    #[test]
    fn a_clipped_area_that_crosses_its_baseline_fills_only_its_lobes() {
        // The clipped outline of an area whose values exceed the axis range crosses itself.
        let v = vec![Pos2::new(0.0, 10.0), Pos2::new(0.0, 0.0), Pos2::new(7.5, 15.0), Pos2::new(10.0, 15.0), Pos2::new(10.0, 10.0)];
        let mesh = area_mesh(&v, Color32::BLACK);
        let area = mesh_area(&mesh);
        assert!((area - 43.75).abs() < 0.5, "the two lobes are filled once: {area}");
    }

    #[test]
    fn a_plateau_is_not_mistaken_for_a_baseline() {
        // Top [80, 100, 100, 80] over the constant y=120 baseline: the repeated interior value
        // 100 must not be chosen as the baseline (that produced 11,200 of fill for a 5,600 area).
        let x = [50.0, 120.0, 190.0, 260.0];
        let y = [80.0, 100.0, 100.0, 80.0];
        let mut v: Vec<Pos2> = x.iter().zip(y).map(|(&x, y)| Pos2::new(x, y)).collect();
        v.extend(x.iter().rev().map(|&x| Pos2::new(x, 120.0)));
        assert_eq!(paired_strip_len(&v), Some(4), "the outline is a paired top/base strip");
        let mesh = area_mesh(&v, Color32::BLACK);
        let area = mesh_area(&mesh);
        assert!((area - 5600.0).abs() < 1.0, "the plateau area is filled once: {area}");
    }

    #[test]
    fn a_varying_base_keeps_its_sloping_bottom_edge() {
        // A stacked area run: top [30,30,30,10], base [20,20,20,0] reversed into the outline. The
        // three constant base vertices at y=20 must not trigger a split against a 20 baseline that
        // would replace the sloping bottom edge.
        let v = vec![
            Pos2::new(0.0, 30.0),
            Pos2::new(10.0, 30.0),
            Pos2::new(20.0, 30.0),
            Pos2::new(30.0, 10.0),
            Pos2::new(30.0, 0.0),
            Pos2::new(20.0, 20.0),
            Pos2::new(10.0, 20.0),
            Pos2::new(0.0, 20.0),
        ];
        let mesh = area_mesh(&v, Color32::BLACK);
        let area = mesh_area(&mesh);
        assert!((area - 300.0).abs() < 1.0, "the outlined area is filled exactly once: {area}");
    }

    #[test]
    fn a_top_vertex_on_the_baseline_keeps_the_final_area_segment() {
        // Top [10, -10, 0] over a zero baseline: the final data point lies on the baseline and also
        // begins the trailing baseline run; the negative-to-zero segment must still be filled.
        let v =
            vec![Pos2::new(0.0, 10.0), Pos2::new(10.0, -10.0), Pos2::new(20.0, 0.0), Pos2::new(20.0, 0.0), Pos2::new(10.0, 0.0), Pos2::new(0.0, 0.0)];
        let mesh = area_mesh(&v, Color32::BLACK);
        assert!(!mesh.indices.is_empty(), "the area has triangles");
        let area = mesh_area(&mesh);
        assert!((area - 100.0).abs() < 1.0, "both lobes including the final segment are filled once: {area}");
    }

    #[test]
    fn a_dense_paired_strip_fills_without_ear_clipping_and_keeps_arbitrary_outlines_general() {
        let n = 2000;
        let top: Vec<Pos2> = (0..n).map(|i| Pos2::new(i as f32, 50.0 + ((i * 37) % 20) as f32)).collect();
        let mut v = top.clone();
        v.extend((0..n).rev().map(|i| Pos2::new(i as f32, 150.0)));
        assert_eq!(paired_strip_len(&v), Some(n), "the dense area uses the linear strip path");
        let mesh = area_mesh(&v, Color32::BLACK);
        let expected: f32 = (0..n - 1).map(|i| (300.0 - top[i].y - top[i + 1].y) * 0.5).sum();
        assert!((mesh_area(&mesh) - expected).abs() <= expected * 0.001, "the dense strip area matches the trapezoids");
        // An arbitrary concave outline still takes the ear-clipping path.
        let arbitrary =
            vec![Pos2::new(0.0, 0.0), Pos2::new(10.0, 0.0), Pos2::new(10.0, 4.0), Pos2::new(4.0, 4.0), Pos2::new(4.0, 10.0), Pos2::new(0.0, 10.0)];
        assert_eq!(paired_strip_len(&arbitrary), None, "a non-strip outline keeps general triangulation");
    }
}
