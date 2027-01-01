use std::collections::HashMap;

use gridcraft_formula::{Expr, SheetSel};
use gridcraft_model::Marker;

use super::output::Output;
use super::{CellRef, Chart, PivotLookup, Series, Workbook, quote_sheet};

// ---------------------------------------------------------------- PivotCharts

/// The link a PivotChart stores to its PivotTable: `Sheet2!PivotTable1`.
pub fn chart_link(sheet: &str, pivot: &str) -> String {
    format!("{}!{pivot}", quote_sheet(sheet))
}

/// (sheet, PivotTable name) of a PivotChart link; a leading `[Book.xlsx]` is ignored.
pub fn parse_chart_link(link: &str) -> Option<(String, String)> {
    let t = link.trim();
    let t = match t.strip_prefix('[') {
        Some(rest) => rest.split_once(']').map(|(_, r)| r).unwrap_or(rest),
        None => t,
    };
    let (sheet, name) = t.rsplit_once('!')?;
    let sheet = sheet.trim();
    let sheet = gridcraft_core::unquote_sheet(sheet);
    let name = name.trim();
    if sheet.is_empty() || name.is_empty() {
        return None;
    }
    Some((sheet, name.to_string()))
}

/// Whether a PivotChart link points at `pivot` on `sheet`.
pub fn links_to(link: &str, sheet: &str, pivot: &str) -> bool {
    parse_chart_link(link).is_some_and(|(s, n)| s.eq_ignore_ascii_case(sheet) && n.eq_ignore_ascii_case(pivot))
}

/// An absolute reference to `col` over grid `rows` (contiguous runs joined into a union).
fn rows_ref(sheet: &str, origin: CellRef, col: u32, rows: &[u32]) -> Option<String> {
    let q = quote_sheet(sheet);
    let c = origin.col.checked_add(col)?;
    let letters = gridcraft_core::col_to_letters(c);
    let mut parts: Vec<String> = Vec::new();
    let mut i = 0;
    while let Some(&start) = rows.get(i) {
        let mut end = start;
        while rows.get(i + 1).is_some_and(|n| Some(*n) == end.checked_add(1)) {
            end += 1;
            i += 1;
        }
        i += 1;
        let (a, b) = (origin.row.checked_add(start)? + 1, origin.row.checked_add(end)? + 1);
        parts.push(if a == b { format!("{q}!${letters}${a}") } else { format!("{q}!${letters}${a}:${letters}${b}") });
    }
    match parts.len() {
        0 => None,
        1 => parts.pop(),
        _ => Some(format!("({})", parts.join(","))),
    }
}

/// Most category rows a PivotChart plots.
const MAX_CHART_ROWS: usize = 10_000;

/// Most series a PivotChart gets: the chart renderer reads at most 255 series, and each one owns
/// reference text as long as its category rows, copied into every linked chart.
const MAX_CHART_SERIES: usize = 255;

/// A PivotChart's series for a report written at `origin`: categories are the innermost row
/// items, one series per item column (column items × value fields); totals are left out.
pub fn chart_series(sheet: &str, origin: CellRef, out: &Output) -> Vec<Series> {
    let rows: Vec<u32> = out.chart_rows.iter().copied().take(MAX_CHART_ROWS).collect();
    let categories = out.label_col.and_then(|c| rows_ref(sheet, origin, c, &rows));
    out.chart_cols
        .iter()
        .take(MAX_CHART_SERIES)
        .filter_map(|(c, name)| {
            Some(Series {
                name: Some(format!("\"{}\"", name.replace('"', "\"\""))),
                categories: categories.clone(),
                values: rows_ref(sheet, origin, *c, &rows)?,
                bubble_sizes: None,
                color: None,
                secondary: false,
                kind: None,
                quartiles: Default::default(),
                smooth: false,
                marker: Default::default(),
                trendlines: Vec::new(),
                number_format: None,
                innermost_categories: false,
            })
        })
        .collect()
}

fn norm_series_name(n: &str) -> String {
    let t = n.trim();
    t.strip_prefix('"').and_then(|q| q.strip_suffix('"')).map(|q| q.replace("\"\"", "\"")).unwrap_or_else(|| t.to_string())
}

/// Resolves a series' name formula (quoted literal, `=`/`!`-qualified cell/range ref such as
/// `Data!$B$1` / `=Data!$B$1:$B$2`, or defined name) against `wb` so imported PivotCharts match
/// rebuilt literal series names without misreading bare literals like `"Q1"` as cell `Q1`.
fn resolve_series_name(wb: &Workbook, sheet: usize, name: Option<&str>) -> Option<String> {
    let t = name?.trim();
    if t.is_empty() {
        return None;
    }
    if t.starts_with('"') && t.ends_with('"') && t.len() >= 2 {
        return Some(norm_series_name(t));
    }
    let expr_text = t.trim_start_matches('=').trim();
    let is_defined = wb.name_reference(sheet, expr_text).is_some_and(|(_, _, def)| def.is_some());
    if !(t.starts_with('=') || t.contains('!') || is_defined) {
        return Some(t.to_string());
    }
    let collect_range = |sh: &gridcraft_model::Sheet, rr: gridcraft_core::RangeRef| -> Vec<String> {
        let mut parts = Vec::new();
        let mut seen = 0usize;
        'outer: for row in rr.start.row..=rr.end.row {
            for col in rr.start.col..=rr.end.col {
                if seen >= 8 {
                    break 'outer;
                }
                seen += 1;
                let cell = CellRef::new(row, col);
                let v = sh.value(cell);
                if !v.is_empty() {
                    let fmt = wb.styles.get(sh.style_id(cell)).num_fmt.as_str();
                    parts.push(crate::display::format(&v, fmt, wb).text);
                }
            }
        }
        parts
    };
    if let Ok(Expr::Ref(r)) = gridcraft_formula::parse(expr_text) {
        let target = match &r.sheet {
            SheetSel::Current => Some(sheet),
            SheetSel::Named(n) => wb.sheet_index(n),
            SheetSel::Span(..) => None,
        };
        if let Some(sh) = target.and_then(|idx| wb.sheet(idx)) {
            let parts = collect_range(sh, r.range());
            if !parts.is_empty() {
                return Some(parts.join(" - "));
            }
        }
    }
    if is_defined && let Some(areas) = wb.reference_areas(sheet, expr_text) {
        let mut parts = Vec::new();
        for (si, rr) in areas {
            if let Some(sh) = wb.sheet(si) {
                for p in collect_range(sh, rr) {
                    if parts.len() >= 8 {
                        break;
                    }
                    parts.push(p);
                }
            }
        }
        if !parts.is_empty() {
            return Some(parts.join(" - "));
        }
    }
    if is_defined || t.starts_with('=') {
        let formula = format!("={expr_text}");
        let val = gridcraft_calc::evaluate(wb, sheet, CellRef::new(0, 0), &formula);
        let mut parts = Vec::new();
        match &val {
            gridcraft_core::Value::Array(a) => {
                'arr: for r in 0..a.rows {
                    for c in 0..a.cols {
                        if parts.len() >= 8 {
                            break 'arr;
                        }
                        if let Some(v) = a.get(r, c)
                            && !v.is_empty()
                            && !matches!(v, gridcraft_core::Value::Error(_))
                        {
                            parts.push(v.display());
                        }
                    }
                }
            }
            v if !v.is_empty() && !matches!(v, gridcraft_core::Value::Error(_)) => parts.push(v.display()),
            _ => {}
        }
        if !parts.is_empty() {
            return Some(parts.join(" - "));
        }
    }
    Some(norm_series_name(t))
}

pub(super) type MarkerSnapshot = HashMap<(usize, u32), Vec<(Option<String>, Marker)>>;

/// Snapshots resolved `(series_name, marker)` pairs for every PivotChart linked to `pivot` on
/// `sheet` before the old pivot report cells are cleared or overwritten.
pub(super) fn snapshot_chart_markers(wb: &Workbook, sheet: &str, pivot: &str) -> MarkerSnapshot {
    let linked = |ch: &Chart| ch.pivot.as_deref().is_some_and(|l| links_to(l, sheet, pivot));
    let mut snap = MarkerSnapshot::new();
    for (si, sh) in wb.sheets.iter().enumerate() {
        for ch in sh.charts.iter().filter(|c| linked(c)) {
            let entries = ch.series.iter().map(|old| (resolve_series_name(wb, si, old.name.as_deref()), old.marker)).collect();
            snap.insert((si, ch.id), entries);
        }
    }
    snap
}

/// Rebuilds the series of every PivotChart of a PivotTable after its report was written.
#[cfg(test)]
pub(super) fn rebind_charts(wb: &mut Workbook, sheet: &str, pivot: &str, origin: CellRef, out: &Output) {
    let snap = snapshot_chart_markers(wb, sheet, pivot);
    rebind_charts_with(wb, sheet, pivot, origin, out, &snap);
}

/// Rebuilds the series of every PivotChart of a PivotTable using a pre-refresh marker snapshot.
pub(super) fn rebind_charts_with(wb: &mut Workbook, sheet: &str, pivot: &str, origin: CellRef, out: &Output, snap: &MarkerSnapshot) {
    let linked = |ch: &Chart| ch.pivot.as_deref().is_some_and(|l| links_to(l, sheet, pivot));
    let hits: Vec<usize> = (0..wb.sheets.len()).filter(|i| wb.sheet(*i).is_some_and(|sh| sh.charts.iter().any(linked))).collect();
    if hits.is_empty() {
        return;
    }
    let series = chart_series(sheet, origin, out);
    for i in hits {
        let Some(sh) = wb.sheet_mut(i) else { continue };
        for ch in sh.charts.iter_mut().filter(|c| linked(c)) {
            let mut next = series.clone();
            let old_entries: Vec<(Option<String>, Marker)> = snap
                .get(&(i, ch.id))
                .cloned()
                .unwrap_or_else(|| ch.series.iter().map(|old| (old.name.as_deref().map(norm_series_name), old.marker)).collect());
            let mut used = vec![false; old_entries.len()];
            // Preserve explicit markers on surviving series matched 1-to-1 by resolved name (or
            // position when both are unnamed) so duplicate names never alias the first series.
            for (idx, s) in next.iter_mut().enumerate() {
                let matched = if let Some(key) = s.name.as_deref().map(norm_series_name) {
                    old_entries.iter().enumerate().find(|(j, (old_name, _))| !used[*j] && old_name.as_deref() == Some(key.as_str())).map(|(j, _)| j)
                } else {
                    old_entries.get(idx).filter(|(old_name, _)| !used[idx] && old_name.is_none()).map(|_| idx)
                };
                if let Some(j) = matched
                    && let Some((_, marker)) = old_entries.get(j)
                {
                    used[j] = true;
                    s.marker = *marker;
                }
            }
            ch.series = next;
        }
    }
}

/// Clears a pivot's last output area.
pub fn clear_output(wb: &mut Workbook, sheet: usize, idx: usize) {
    let Some(shm) = wb.sheet_mut(sheet) else { return };
    let Some(r) = shm.pivots.get(idx).and_then(|p| p.last_range) else { return };
    shm.take_cells(r);
    if let Some(p) = shm.pivots.get_mut(idx) {
        p.last_range = None;
        p.data_index = PivotLookup::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pivot_chart_gets_at_most_the_series_the_renderer_reads() {
        let out = Output {
            grid: vec![],
            row_kinds: vec![],
            body_offset: 0,
            width: 1000,
            chart_rows: vec![1, 2, 3],
            chart_cols: (1..1000).map(|c| (c, format!("S{c}"))).collect(),
            label_col: Some(0),
            data: vec![],
        };
        assert_eq!(chart_series("Sheet1", CellRef::new(0, 0), &out).len(), MAX_CHART_SERIES);
    }

    #[test]
    fn rebind_charts_preserves_existing_series_markers_and_defaults_new_series() {
        use gridcraft_model::{Anchor, ChartAxis, ChartKind, LegendPos, Marker, MarkerSymbol};
        let mut wb = Workbook::new();
        let marker_north = Marker { symbol: Some(MarkerSymbol::Diamond), size: Some(10) };
        if let Some(sh) = wb.sheet_mut(0) {
            sh.charts.push(Chart {
                id: 1,
                kind: ChartKind::LineMarkers,
                anchor: Anchor::default(),
                title: None,
                series: vec![
                    Series { name: Some("\"North\"".into()), values: "Sheet1!$B$2:$B$4".into(), marker: marker_north, ..Series::default() },
                    Series {
                        name: Some("\"Removed\"".into()),
                        values: "Sheet1!$C$2:$C$4".into(),
                        marker: Marker { symbol: Some(MarkerSymbol::Triangle), size: Some(8) },
                        ..Series::default()
                    },
                ],
                legend: LegendPos::Bottom,
                data_labels: false,
                data_table: None,
                gridlines: true,
                style: 2,
                hole_size: 75,
                first_slice_angle: 0,
                x_title: None,
                y_title: None,
                x_axis: ChartAxis::default(),
                x2_axis: ChartAxis::default(),
                show_x2_axis: false,
                y_axis: ChartAxis::default(),
                y2_axis: ChartAxis::default(),
                source: None,
                by_rows: false,
                pivot: Some("Sheet1!PT1".into()),
            });
        }
        let out = Output {
            grid: vec![],
            row_kinds: vec![],
            body_offset: 0,
            width: 3,
            chart_rows: vec![1, 2, 3],
            chart_cols: vec![(1, "West".into()), (2, "North".into())],
            label_col: Some(0),
            data: vec![],
        };
        rebind_charts(&mut wb, "Sheet1", "PT1", CellRef::new(0, 0), &out);
        let sers = &wb.sheet(0).unwrap().charts[0].series;
        assert_eq!(sers.len(), 2);
        assert_eq!(sers[0].marker, Marker::default(), "new series West gets default marker");
        assert_eq!(sers[1].marker, marker_north, "surviving series North preserves its marker even after reorder");

        // A10: Cell-reference series names (e.g. imported PivotChart `Sheet1!$B$1`) resolve
        // before headers are overwritten, and duplicate series names consume matches 1-to-1.
        let marker_d1 = Marker { symbol: Some(MarkerSymbol::Diamond), size: Some(10) };
        let marker_d2 = Marker { symbol: Some(MarkerSymbol::Square), size: Some(7) };
        if let Some(sh) = wb.sheet_mut(0) {
            sh.set_value(CellRef::new(0, 1), gridcraft_core::Value::Text("North".into()));
            sh.set_value(CellRef::new(0, 2), gridcraft_core::Value::Text("North".into()));
            sh.charts[0].series = vec![
                Series { name: Some("Sheet1!$B$1".into()), values: "Sheet1!$B$2:$B$4".into(), marker: marker_d1, ..Series::default() },
                Series { name: Some("Sheet1!$C$1".into()), values: "Sheet1!$C$2:$C$4".into(), marker: marker_d2, ..Series::default() },
            ];
        }
        let snap = snapshot_chart_markers(&wb, "Sheet1", "PT1");
        // Overwrite header cells as pivot refresh does before rebinding.
        if let Some(sh) = wb.sheet_mut(0) {
            sh.set_value(CellRef::new(0, 1), gridcraft_core::Value::Empty);
            sh.set_value(CellRef::new(0, 2), gridcraft_core::Value::Empty);
        }
        let dup_out = Output {
            grid: vec![],
            row_kinds: vec![],
            body_offset: 0,
            width: 3,
            chart_rows: vec![1, 2, 3],
            chart_cols: vec![(1, "North".into()), (2, "North".into())],
            label_col: Some(0),
            data: vec![],
        };
        rebind_charts_with(&mut wb, "Sheet1", "PT1", CellRef::new(0, 0), &dup_out, &snap);
        let sers = &wb.sheet(0).unwrap().charts[0].series;
        assert_eq!(sers.len(), 2);
        assert_eq!(sers[0].marker, marker_d1);
        assert_eq!(sers[1].marker, marker_d2, "second duplicate-named series must keep its own distinct marker");

        // Leading '=' cell refs and multi-level column PivotTable headers (`B1:B2` -> "2024 - North").
        let marker_ml = Marker { symbol: Some(MarkerSymbol::Star), size: Some(9) };
        if let Some(sh) = wb.sheet_mut(0) {
            sh.set_value(CellRef::new(0, 1), gridcraft_core::Value::Text("2024".into()));
            sh.set_value(CellRef::new(1, 1), gridcraft_core::Value::Text("North".into()));
            sh.charts[0].series =
                vec![Series { name: Some("=Sheet1!$B$1:$B$2".into()), values: "Sheet1!$B$3:$B$5".into(), marker: marker_ml, ..Series::default() }];
        }
        let ml_snap = snapshot_chart_markers(&wb, "Sheet1", "PT1");
        if let Some(sh) = wb.sheet_mut(0) {
            sh.set_value(CellRef::new(0, 1), gridcraft_core::Value::Empty);
            sh.set_value(CellRef::new(1, 1), gridcraft_core::Value::Empty);
        }
        let ml_out = Output {
            grid: vec![],
            row_kinds: vec![],
            body_offset: 0,
            width: 2,
            chart_rows: vec![2, 3, 4],
            chart_cols: vec![(1, "2024 - North".into())],
            label_col: Some(0),
            data: vec![],
        };
        rebind_charts_with(&mut wb, "Sheet1", "PT1", CellRef::new(0, 0), &ml_out, &ml_snap);
        assert_eq!(wb.sheet(0).unwrap().charts[0].series[0].marker, marker_ml);

        // AX-6: Bare literal `"Q1"` is NOT misread as cell Q1, while a defined name resolves cleanly.
        let marker_q1 = Marker { symbol: Some(MarkerSymbol::Plus), size: Some(6) };
        let marker_dn = Marker { symbol: Some(MarkerSymbol::X), size: Some(8) };
        wb.names_mut().push(gridcraft_model::DefinedName {
            name: "RegionHdr".into(),
            formula: "Sheet1!$D$1".into(),
            scope: None,
            comment: String::new(),
            hidden: false,
        });
        if let Some(sh) = wb.sheet_mut(0) {
            // Put unrelated text in cell Q1 (col 16) to ensure bare literal "Q1" ignores cell Q1.
            sh.set_value(CellRef::new(0, 16), gridcraft_core::Value::Text("WrongCell".into()));
            sh.set_value(CellRef::new(0, 3), gridcraft_core::Value::Text("South".into()));
            sh.charts[0].series = vec![
                Series { name: Some("Q1".into()), values: "Sheet1!$B$2:$B$4".into(), marker: marker_q1, ..Series::default() },
                Series { name: Some("RegionHdr".into()), values: "Sheet1!$C$2:$C$4".into(), marker: marker_dn, ..Series::default() },
            ];
        }
        let q1_snap = snapshot_chart_markers(&wb, "Sheet1", "PT1");
        let q1_out = Output {
            grid: vec![],
            row_kinds: vec![],
            body_offset: 0,
            width: 3,
            chart_rows: vec![1, 2, 3],
            chart_cols: vec![(1, "Q1".into()), (2, "South".into())],
            label_col: Some(0),
            data: vec![],
        };
        rebind_charts_with(&mut wb, "Sheet1", "PT1", CellRef::new(0, 0), &q1_out, &q1_snap);
        let sers = &wb.sheet(0).unwrap().charts[0].series;
        assert_eq!(sers[0].marker, marker_q1, "bare literal Q1 must not read cell Q1");
        assert_eq!(sers[1].marker, marker_dn, "defined name RegionHdr must resolve to South");

        // Formatted numeric PivotTable header cell (0.5 with "0%" -> "50%") preserves its marker.
        let marker_pct = Marker { symbol: Some(MarkerSymbol::Triangle), size: Some(11) };
        let pct_style = wb.styles.intern(gridcraft_model::Style { num_fmt: gridcraft_model::NumFmt::new("0%"), ..Default::default() });
        if let Some(sh) = wb.sheet_mut(0) {
            sh.set_value(CellRef::new(0, 4), gridcraft_core::Value::Number(0.5));
            sh.set_style(CellRef::new(0, 4), pct_style);
            sh.charts[0].series =
                vec![Series { name: Some("Sheet1!$E$1".into()), values: "Sheet1!$E$2:$E$4".into(), marker: marker_pct, ..Series::default() }];
        }
        let pct_snap = snapshot_chart_markers(&wb, "Sheet1", "PT1");
        let pct_out = Output {
            grid: vec![],
            row_kinds: vec![],
            body_offset: 0,
            width: 2,
            chart_rows: vec![1, 2, 3],
            chart_cols: vec![(1, "50%".into())],
            label_col: Some(0),
            data: vec![],
        };
        rebind_charts_with(&mut wb, "Sheet1", "PT1", CellRef::new(0, 0), &pct_out, &pct_snap);
        assert_eq!(wb.sheet(0).unwrap().charts[0].series[0].marker, marker_pct);
    }
}
