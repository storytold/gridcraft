//! VBA embedded chart operations over the native chart model and ordinary undo groups.
use super::{EngineError, Json, Result, Session, Target, bad, json, target};
use gridcraft_core::{CellRef, RangeRef, Value};
use gridcraft_model::{Anchor, Chart, ChartKind, LegendPos, Series, SheetUid};
const MAX_CHARTS: usize = 1024;
const MAX_SERIES: usize = 255;
const MAX_POINTS: u64 = 100_000;
fn field<'a>(v: &'a Json, key: &str) -> &'a Json {
    v.get(key).unwrap_or(&Json::Null)
}
fn fail(s: &str) -> EngineError {
    bad("host/sync", s)
}
fn id(p: &Json, key: &str) -> Result<u64> {
    p.get(key).and_then(Json::as_str).and_then(|s| s.parse().ok()).filter(|n| *n > 0).ok_or_else(|| fail("invalid chart identity"))
}
fn validate(c: &Chart) -> Result<()> {
    if c.series.len() > MAX_SERIES {
        return Err(fail("chart series budget exceeded"));
    }
    let mut budget = 4usize << 20;
    for text in c
        .name
        .iter()
        .chain(c.title.iter())
        .chain(c.source.iter())
        .chain(c.series.iter().flat_map(|s| s.name.iter().chain(s.categories.iter()).chain(std::iter::once(&s.values))))
    {
        budget = budget.checked_sub(text.len().saturating_mul(6).saturating_add(64)).ok_or_else(|| fail("chart text budget exceeded"))?;
    }
    Ok(())
}
fn chart(s: &Session, si: usize, uid: u64) -> Result<Chart> {
    let c = s.doc()?.wb.sheet(si).and_then(|sh| sh.charts.iter().find(|c| c.uid.get() == uid)).ok_or_else(|| fail("chart reference has expired"))?;
    validate(c)?;
    Ok(c.clone())
}

fn name(c: &Chart) -> String {
    c.name.clone().unwrap_or_else(|| format!("Chart {}", c.id))
}
fn kind(n: i64) -> Result<ChartKind> {
    Ok(match n {
        51 => ChartKind::ColumnClustered,
        52 => ChartKind::ColumnStacked,
        53 => ChartKind::ColumnStacked100,
        57 => ChartKind::BarClustered,
        58 => ChartKind::BarStacked,
        59 => ChartKind::BarStacked100,
        4 => ChartKind::Line,
        65 => ChartKind::LineMarkers,
        63 => ChartKind::LineStacked,
        5 => ChartKind::Pie,
        -4120 => ChartKind::Doughnut,
        1 => ChartKind::Area,
        76 => ChartKind::AreaStacked,
        77 => ChartKind::AreaStacked100,
        -4169 => ChartKind::Scatter,
        74 => ChartKind::ScatterLines,
        15 => ChartKind::Bubble,
        -4151 => ChartKind::Radar,
        _ => return Err(fail("unsupported Excel chart type")),
    })
}
fn kind_number(k: ChartKind) -> Option<i32> {
    Some(match k {
        ChartKind::ColumnClustered => 51,
        ChartKind::ColumnStacked => 52,
        ChartKind::ColumnStacked100 => 53,
        ChartKind::BarClustered => 57,
        ChartKind::BarStacked => 58,
        ChartKind::BarStacked100 => 59,
        ChartKind::Line => 4,
        ChartKind::LineMarkers => 65,
        ChartKind::LineStacked => 63,
        ChartKind::Pie => 5,
        ChartKind::Doughnut => -4120,
        ChartKind::Area => 1,
        ChartKind::AreaStacked => 76,
        ChartKind::AreaStacked100 => 77,
        ChartKind::Scatter => -4169,
        ChartKind::ScatterLines => 74,
        ChartKind::Bubble => 15,
        ChartKind::Radar => -4151,
        ChartKind::Combo => -4152,
        _ => return None,
    })
}
fn legend_number(l: LegendPos) -> i32 {
    match l {
        LegendPos::Bottom => -4107,
        LegendPos::Top => -4160,
        LegendPos::Left => -4131,
        LegendPos::Right => -4152,
        LegendPos::None => 0,
    }
}
fn legend(n: i64) -> Result<LegendPos> {
    Ok(match n {
        -4107 => LegendPos::Bottom,
        -4160 => LegendPos::Top,
        -4131 => LegendPos::Left,
        -4152 => LegendPos::Right,
        _ => return Err(fail("unsupported legend position")),
    })
}
fn addr(s: &Session, si: usize, c: CellRef) -> Result<Json> {
    let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
    Ok(json!({"address":format!("{}!{}",gridcraft_formula::quote_sheet(&sh.name),c.a1())}))
}
fn series_name(s: &Session, si: usize, se: &Series, index: usize) -> Result<String> {
    let Some(n) = se.name.as_deref() else {
        return Ok(format!("Series {}", index + 1));
    };
    if n.starts_with('"') && n.ends_with('"') && n.len() >= 2 {
        return Ok(n.get(1..n.len() - 1).unwrap_or("").replace("\"\"", "\""));
    }
    if matches!(gridcraft_formula::parse(n.trim_start_matches('=')),Ok(gridcraft_formula::Expr::Ref(ref rf)) if rf.range().count()==1) {
        return Ok(gridcraft_calc::evaluate(&s.doc()?.wb, si, CellRef::default(), n.trim_start_matches('=')).display());
    }
    Ok(n.to_owned())
}
fn meta(s: &Session, si: usize, c: &Chart) -> Result<Json> {
    validate(c)?;
    if c.series.len() > MAX_SERIES {
        return Err(fail("chart series budget exceeded"));
    }
    let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
    let left = sh.col_left(c.anchor.cell.col) + f64::from(c.anchor.dx);
    let top = sh.row_top(c.anchor.cell.row) + f64::from(c.anchor.dy);
    let mut budget = 4usize << 20;
    let mut series = Vec::new();
    for (i, se) in c.series.iter().enumerate() {
        let n = series_name(s, si, se, i)?;
        budget = budget.checked_sub(n.len().saturating_mul(6).saturating_add(256)).ok_or_else(|| fail("chart metadata budget exceeded"))?;
        series.push(json!({"uid":se.uid.get().to_string(),"name":n,"index":i+1,"charttype":kind_number(se.kind.unwrap_or(c.kind)),"axisgroup":if se.secondary{2}else{1}}));
    }
    for text in [c.name.as_deref(), c.title.as_deref()].into_iter().flatten() {
        budget = budget.checked_sub(text.len().saturating_mul(6)).ok_or_else(|| fail("chart metadata budget exceeded"))?;
    }
    Ok(
        json!({"uid":c.uid.get().to_string(),"name":name(c),"index":sh.charts.iter().position(|x|x.uid.get()==c.uid.get()).map(|i|i+1),"left":left,"top":top,"width":c.anchor.width,"height":c.anchor.height,"charttype":kind_number(c.kind),"hastitle":c.title.is_some(),"title":c.title,"haslegend":c.legend!=LegendPos::None,"legend":legend_number(c.legend),"plotby":if c.by_rows{1}else{2},"series":series,"topleftcell":addr(s,si,c.anchor.cell)?,"bottomrightcell":addr(s,si,CellRef::new(sh.row_at(top+f64::from(c.anchor.height)),sh.col_at(left+f64::from(c.anchor.width))))?}),
    )
}
fn number(v: &Json) -> Result<f64> {
    v.as_f64().filter(|n| n.is_finite()).ok_or_else(|| fail("finite chart coordinate required"))
}
fn integer(v: &Json) -> Result<i64> {
    let n = number(v)?;
    if n.fract() != 0. || n.abs() > i32::MAX as f64 {
        return Err(fail("integer chart option required"));
    }
    Ok(n as i64)
}
fn text(v: &Json) -> Result<String> {
    v.as_str().filter(|s| s.len() <= 65_536 && !s.contains('\0')).map(str::to_owned).ok_or_else(|| fail("chart text exceeds limits"))
}
pub(super) fn bounds(s: &Session, si: usize, coords: &[f64]) -> Result<Anchor> {
    let [left, top, width, height] = coords else {
        return Err(fail("four chart coordinates required"));
    };
    if coords.iter().any(|n| !n.is_finite() || *n < 0. || *n > 1e7) || *width <= 0. || *height <= 0. {
        return Err(fail("invalid chart bounds"));
    }
    let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
    let cell = CellRef::new(sh.row_at(*top), sh.col_at(*left));
    Ok(Anchor {
        cell,
        dx: (left - sh.col_left(cell.col)) as f32,
        dy: (top - sh.row_top(cell.row)) as f32,
        width: *width as f32,
        height: *height as f32,
        ..Default::default()
    })
}
fn source(s: &Session, v: &Json) -> Result<(usize, RangeRef)> {
    match target(s, v)? {
        Target::Range(si, r) if r.count() <= MAX_POINTS => Ok((si, r)),
        _ => Err(fail("chart source requires one bounded range in this workbook")),
    }
}
fn qualified(s: &Session, si: usize, r: RangeRef) -> Result<String> {
    let n = &s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?.name;
    Ok(format!(
        "{}!${}${}:${}${}",
        gridcraft_formula::quote_sheet(n),
        gridcraft_core::col_to_letters(r.start.col),
        r.start.row + 1,
        gridcraft_core::col_to_letters(r.end.col),
        r.end.row + 1
    ))
}

fn series_source(s: &Session, v: &Json) -> Result<String> {
    if let Some(r) = v.get("range") {
        let (si, r) = source(s, r)?;
        if r.width() != 1 && r.height() != 1 {
            return Err(fail("series source must be one row or column"));
        }
        return qualified(s, si, r);
    }
    let items =
        v.get("items").and_then(Json::as_array).filter(|a| a.len() as u64 <= MAX_POINTS).ok_or_else(|| fail("series requires a range or vector"))?;
    let mut out = String::from("{");
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        match item {
            Json::Number(n) if n.as_f64().is_some_and(f64::is_finite) => out.push_str(&n.to_string()),
            Json::Bool(b) => out.push_str(if *b { "TRUE" } else { "FALSE" }),
            Json::String(t) => {
                out.push('"');
                out.push_str(&t.replace('"', "\"\""));
                out.push('"');
            }
            Json::Null => out.push_str("\"\""),
            _ => return Err(fail("unsupported series vector value")),
        };
        if out.len() > 1 << 20 {
            return Err(fail("series vector exceeds 1 MiB"));
        }
    }
    out.push('}');
    Ok(out)
}
fn rebuild(s: &Session, c: &mut Chart, si: usize, r: RangeRef, plot: i64) -> Result<()> {
    if !matches!(plot, 1 | 2) {
        return Err(fail("PlotBy must be xlRows or xlColumns"));
    }
    let n = if plot == 1 { r.height() } else { r.width() };
    if n as usize > MAX_SERIES + 2 {
        return Err(fail("too many chart series"));
    }
    let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
    c.series = crate::cmd::insert::series_from_range(sh, r, plot == 1);
    crate::cmd::insert::scatter_x_from_first(c.kind, &mut c.series);
    if c.series.len() > MAX_SERIES {
        return Err(fail("too many chart series"));
    }
    c.source = Some(qualified(s, si, r)?);
    c.by_rows = plot == 1;
    Ok(())
}
fn replace(s: &mut Session, si: usize, c: Chart) -> Result<Json> {
    validate(&c)?;
    let uid = c.uid.get();
    super::super::edit(s, |cx| {
        let sh = cx.sheet_mut(si)?;
        let old = sh.charts.iter_mut().find(|old| old.uid.get() == uid).ok_or_else(|| fail("chart has expired"))?;
        *old = c;
        Ok(Json::Null)
    })?;
    meta(s, si, &chart(s, si, uid)?)
}
pub(super) fn call(s: &mut Session, si: usize, args: &Json) -> Result<Json> {
    let p =
        args.as_array().filter(|a| a.len() == 1).and_then(|a| a.first()).filter(|v| v.is_object()).ok_or_else(|| fail("invalid chart arguments"))?;
    let op = p.get("op").and_then(Json::as_str).ok_or_else(|| fail("chart operation required"))?;
    if op == "list" {
        let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
        if sh.charts.len() > MAX_CHARTS {
            return Err(fail("too many charts"));
        }
        let mut budget = 4usize << 20;
        let mut out = Vec::new();
        for c in &sh.charts {
            let n = name(c);
            budget = budget.checked_sub(n.len().saturating_mul(6).saturating_add(128)).ok_or_else(|| fail("chart collection exceeds limits"))?;
            out.push(json!({"uid":c.uid.get().to_string(),"name":n}));
        }
        return Ok(json!(out));
    }
    let mut existing = if matches!(op, "add" | "deleteAll") { None } else { Some(chart(s, si, id(p, "uid")?)?) };
    if let Some(c) = &existing {
        if p.get("series")
            .and_then(Json::as_str)
            .and_then(|s| s.parse::<u64>().ok())
            .is_some_and(|uid| uid > 0 && !c.series.iter().any(|se| se.uid.get() == uid))
        {
            return Err(fail("series reference has expired"));
        }
        if op == "get" {
            return meta(s, si, c);
        }
        if op == "values" {
            let se = c.series.iter().find(|se| se.uid.get() == id(p, "series").unwrap_or(0)).ok_or_else(|| fail("series has expired"))?;
            if p.get("property").and_then(Json::as_str) == Some("xvalues") && se.categories.is_none() {
                let result = gridcraft_calc::evaluate(&s.doc()?.wb, si, CellRef::default(), &se.values);
                let n = match &result {
                    Value::Array(a) => a.data.len(),
                    _ if se.values.is_empty() => 0,
                    _ => 1,
                };
                if n as u64 > MAX_POINTS {
                    return Err(fail("series point limit exceeded"));
                }
                return Ok(json!((1..=n).collect::<Vec<_>>()));
            }
            let formula = match p.get("property").and_then(Json::as_str) {
                Some("values") => &se.values,
                Some("xvalues") => se.categories.as_deref().unwrap_or(""),
                _ => return Err(fail("unknown series value property")),
            };
            let result = if formula.is_empty() { Value::Empty } else { gridcraft_calc::evaluate(&s.doc()?.wb, si, CellRef::default(), formula) };
            let items = match &result {
                Value::Array(a) if a.data.len() as u64 <= MAX_POINTS => a.iter().collect::<Vec<_>>(),
                Value::Array(_) => return Err(fail("series result exceeds point limit")),
                v => vec![v],
            };
            let mut budget = 4usize << 20;
            let mut out = Vec::new();
            for value in items {
                let v = crate::cmd::inspect::value_json(value);
                let bytes = serde_json::to_vec(&v).map_err(|e| fail(&e.to_string()))?;
                budget = budget.checked_sub(bytes.len().saturating_add(1)).ok_or_else(|| fail("series result exceeds frame budget"))?;
                out.push(v);
            }
            return Ok(json!(out));
        }
    }
    if s.doc()?.wb.sheet(si).is_some_and(|sh| sh.is_protected()) {
        return Err(EngineError::Other(crate::cmd::PROTECTED.into()));
    }
    s.grouped("VBA chart operation", |s| {
        if op == "add" {
            if s.doc()?.wb.sheet(si).is_none_or(|sh| sh.charts.len() >= MAX_CHARTS) {
                return Err(fail("chart count limit exceeded"));
            }
            let a = p
                .get("bounds")
                .and_then(Json::as_array)
                .ok_or_else(|| fail("chart bounds required"))?
                .iter()
                .map(number)
                .collect::<Result<Vec<_>>>()?;
            let c = Chart {
                uid: SheetUid::fresh(),
                name: None,
                id: s.doc()?.wb.next_object_id(),
                kind: ChartKind::ColumnClustered,
                anchor: bounds(s, si, &a)?,
                title: None,
                series: Vec::new(),
                legend: LegendPos::Bottom,
                data_labels: false,
                data_table: None,
                gridlines: true,
                style: 1,
                hole_size: 75,
                first_slice_angle: 0,
                x_title: None,
                y_title: None,
                source: None,
                by_rows: false,
                pivot: None,
            };
            let uid = c.uid.get();
            super::super::edit(s, |cx| {
                cx.sheet_mut(si)?.charts.push(c);
                Ok(Json::Null)
            })?;
            return meta(s, si, &chart(s, si, uid)?);
        }
        if op == "deleteAll" {
            return super::super::edit(s, |cx| {
                cx.sheet_mut(si)?.charts.clear();
                Ok(Json::Null)
            });
        }
        let mut c = existing.take().ok_or_else(|| fail("chart required"))?;
        let object = p.get("kind").and_then(Json::as_str).unwrap_or("");
        if op == "delete" && matches!(object, "object" | "chart") {
            let uid = c.uid.get();
            return super::super::edit(s, |cx| {
                cx.sheet_mut(si)?.charts.retain(|c| c.uid.get() != uid);
                Ok(Json::Null)
            });
        }
        if c.pivot.is_some() {
            return Err(fail("VBA editing of PivotCharts requires the PivotTable model"));
        }
        if op == "source" {
            let (data_si, r) = source(s, field(p, "source"))?;
            rebuild(s, &mut c, data_si, r, integer(field(p, "plotBy"))?)?;
            return replace(s, si, c);
        }
        if op == "newSeries" {
            if c.series.len() >= MAX_SERIES {
                return Err(fail("series count limit exceeded"));
            }
            let se = Series::default();
            let uid = se.uid.get();
            c.series.push(se);
            c.source = None;
            let mut out = replace(s, si, c)?;
            out.as_object_mut().ok_or_else(|| fail("invalid chart metadata"))?.insert("seriesUid".into(), json!(uid.to_string()));
            return Ok(out);
        }
        if op == "delete" {
            match object {
                "title" => c.title = None,
                "legend" => c.legend = LegendPos::None,
                "series" => {
                    let uid = id(p, "series")?;
                    c.series.retain(|se| se.uid.get() != uid);
                    c.source = None;
                }
                _ => return Err(fail("unsupported chart deletion")),
            };
            return replace(s, si, c);
        }
        if op != "set" {
            return Err(fail("unknown chart operation"));
        }
        let prop = p.get("property").and_then(Json::as_str).unwrap_or("");
        let v = field(p, "value");
        match (object, prop) {
            ("object", "name") => {
                let n = text(v)?;
                if n.is_empty()
                    || n.chars().count() > 255
                    || s.doc()?
                        .wb
                        .sheet(si)
                        .is_some_and(|sh| sh.charts.iter().any(|o| o.uid.get() != c.uid.get() && name(o).eq_ignore_ascii_case(&n)))
                {
                    return Err(fail("invalid or duplicate chart name"));
                }
                c.name = Some(n);
            }
            ("object", "left" | "top" | "width" | "height") => {
                let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
                let mut a = [
                    sh.col_left(c.anchor.cell.col) + f64::from(c.anchor.dx),
                    sh.row_top(c.anchor.cell.row) + f64::from(c.anchor.dy),
                    f64::from(c.anchor.width),
                    f64::from(c.anchor.height),
                ];
                let slot = match prop {
                    "left" => 0,
                    "top" => 1,
                    "width" => 2,
                    _ => 3,
                };
                if let Some(slot) = a.get_mut(slot) {
                    *slot = number(v)?;
                }
                let mode = c.anchor.mode;
                c.anchor = bounds(s, si, &a)?;
                c.anchor.mode = mode;
            }
            ("chart", "charttype") => {
                c.kind = kind(integer(v)?)?;
                for se in &mut c.series {
                    se.kind = None;
                }
            }
            ("chart", "hastitle") => {
                let yes = v.as_bool().ok_or_else(|| fail("Boolean HasTitle required"))?;
                if yes {
                    c.title.get_or_insert_with(|| "Chart".into());
                } else {
                    c.title = None;
                }
            }
            ("chart", "haslegend") => {
                let yes = v.as_bool().ok_or_else(|| fail("Boolean HasLegend required"))?;
                if yes && c.legend == LegendPos::None {
                    c.legend = LegendPos::Bottom;
                }
                if !yes {
                    c.legend = LegendPos::None;
                }
            }
            ("chart", "plotby") => {
                let f = c.source.as_deref().ok_or_else(|| fail("PlotBy requires SetSourceData first"))?;
                let parsed = gridcraft_formula::parse(f).map_err(|_| fail("invalid chart source"))?;
                let gridcraft_formula::Expr::Ref(rf) = parsed else {
                    return Err(fail("unsupported chart source"));
                };
                let source_si = match &rf.sheet {
                    gridcraft_formula::SheetSel::Current => si,
                    gridcraft_formula::SheetSel::Named(n) => s.doc()?.wb.sheet_index(n).ok_or_else(|| fail("chart source worksheet missing"))?,
                    _ => return Err(fail("3-D chart sources are unsupported")),
                };
                rebuild(s, &mut c, source_si, rf.range(), integer(v)?)?;
            }
            ("title", "text" | "caption") if c.title.is_some() => c.title = Some(text(v)?),
            ("legend", "position") if c.legend != LegendPos::None => c.legend = legend(integer(v)?)?,
            ("series", "name" | "values" | "xvalues" | "charttype" | "axisgroup") => {
                let uid = id(p, "series")?;
                let value = if matches!(prop, "values" | "xvalues") { Some(series_source(s, v)?) } else { None };
                if prop == "charttype" {
                    let next = kind(integer(v)?)?;
                    if c.kind != ChartKind::Combo && next != c.kind && c.series.len() > 1 {
                        let old = c.kind;
                        for item in &mut c.series {
                            item.kind.get_or_insert(old);
                        }
                        c.kind = ChartKind::Combo;
                    } else if c.series.len() == 1 {
                        c.kind = next;
                    }
                }
                let se = c.series.iter_mut().find(|se| se.uid.get() == uid).ok_or_else(|| fail("series reference has expired"))?;
                match prop {
                    "name" => {
                        let n=text(v)?;
                        if n.starts_with('=') {
                            if !matches!(gridcraft_formula::parse(n.trim_start_matches('=')),Ok(gridcraft_formula::Expr::Ref(ref r)) if r.range().count()==1) {return Err(fail("series name formula requires one cell"));}
                            se.name=Some(n.trim_start_matches('=').to_owned());
                        } else { se.name=Some(format!("\"{}\"",n.replace('"',"\"\""))); }
                    },
                    "values" => se.values = value.ok_or_else(|| fail("missing series values"))?,
                    "xvalues" => se.categories = value,
                    "charttype" => se.kind = Some(kind(integer(v)?)?),
                    "axisgroup" => {
                        let n = integer(v)?;
                        if !matches!(n, 1 | 2) {
                            return Err(fail("invalid AxisGroup"));
                        }
                        se.secondary = n == 2;
                    }
                    _ => return Err(fail("invalid series property")),
                };
                if matches!(prop,"values"|"xvalues") { c.source = None; }
            }
            _ => return Err(fail("unsupported chart property")),
        }
        replace(s, si, c)
    })
}
