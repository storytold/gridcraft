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

/// Rebuilds the series of every PivotChart of a PivotTable after its report was written.
pub(super) fn rebind_charts(wb: &mut Workbook, sheet: &str, pivot: &str, origin: CellRef, out: &Output) {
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
            // Preserve explicit markers on surviving series matched by name (or position if unnamed).
            for (idx, s) in next.iter_mut().enumerate() {
                let prev = s
                    .name
                    .as_deref()
                    .map(norm_series_name)
                    .and_then(|key| ch.series.iter().find(|old| old.name.as_deref().map(norm_series_name).as_deref() == Some(key.as_str())))
                    .or_else(|| ch.series.get(idx).filter(|old| old.name.is_none() && s.name.is_none()));
                if let Some(old) = prev {
                    s.marker = old.marker;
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
    }
}
