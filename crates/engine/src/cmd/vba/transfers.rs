//! Sheet/block transfers use per-operation rollback inside the macro's document groups.
use super::{Json, Result, Session, Target, bad, books, json};
use gridcraft_model::{
    Sheet, SheetUid, Visibility, Workbook,
    style::{Color, Theme},
};
use std::{collections::BTreeMap, sync::Arc};
fn fail(s: &str) -> crate::EngineError {
    bad("host/workbooks", s)
}
fn contained(e: &gridcraft_formula::Expr, name: &str) -> bool {
    e.references().iter().all(|r| match &r.sheet {
        gridcraft_formula::SheetSel::Current => true,
        gridcraft_formula::SheetSel::Named(n) => n.eq_ignore_ascii_case(name),
        _ => false,
    })
}
fn static_dependencies(e: &gridcraft_formula::Expr, wb: &Workbook, si: usize, block: bool) -> bool {
    let mut valid = true;
    e.walk(&mut |node| match node {
        gridcraft_formula::Expr::Call(n, _) if n.eq_ignore_ascii_case("INDIRECT") => valid = false,
        gridcraft_formula::Expr::Struct(r) if block || (!r.table.is_empty() && wb.table(&r.table).is_none_or(|(i, _)| i != si)) => valid = false,
        gridcraft_formula::Expr::Name(n) if wb.table(n).is_some_and(|(i, _)| block || i != si) => valid = false,
        _ => {}
    });
    valid
}
// Only inspect reference-bearing fields. Titles and prompts may contain punctuation.
fn metadata_refs(sh: &Sheet, mut visit: impl FnMut(&str) -> Result<()>) -> Result<()> {
    for chart in &sh.charts {
        for source in chart.source.iter().chain(chart.pivot.iter()) {
            visit(source)?;
        }
        for series in &chart.series {
            for source in std::iter::once(&series.values).chain(series.categories.iter()).chain(series.bubble_sizes.iter()) {
                visit(source)?;
            }
            if let Some(name) = &series.name
                && (name.starts_with('=') || gridcraft_formula::parse_name(name).is_ok_and(|e| !e.references().is_empty()))
            {
                visit(name)?;
            }
        }
    }
    for rule in &sh.validations {
        visit(&rule.f1)?;
        if let Some(f) = &rule.f2 {
            visit(f)?;
        }
    }
    for cf in &sh.cond_formats {
        for f in cf.rule.formulas() {
            visit(f)?;
        }
    }
    for spark in &sh.sparklines {
        visit(&spark.source)?;
    }
    Ok(())
}
fn guard_incoming(text: &str, source: &str, same: bool, block: Option<gridcraft_core::RangeRef>) -> Result<()> {
    if text.is_empty() || (!same && !text.contains('!')) {
        return Ok(());
    }
    let expr = gridcraft_formula::parse_name(text.trim_start_matches('=')).map_err(|_| fail("unparsed dependency"))?;
    if expr.references().iter().any(|v| {
        let on_source = match &v.sheet {
            gridcraft_formula::SheetSel::Current => same,
            gridcraft_formula::SheetSel::Named(n) => n.eq_ignore_ascii_case(source),
            _ => true,
        };
        on_source && block.is_none_or(|r| v.range().intersects(&r))
    }) {
        return Err(fail("metadata or a defined name requires external-link rebinding"));
    }
    Ok(())
}
fn check_sheet(wb: &Workbook, si: usize, moving: bool) -> Result<()> {
    let sh = wb.sheet(si).ok_or_else(|| fail("worksheet no longer exists"))?;
    if wb.protected_structure {
        return Err(fail("workbook structure is protected"));
    }
    if wb.styles.len() > 65536 || sh.cells.len() > 200_000 || sh.images.iter().map(|i| i.data.len()).sum::<usize>() > 8 << 20 {
        return Err(fail("sheet transfer resource limit"));
    }
    if sh.preserved.as_ref().is_some_and(|p| !p.is_empty())
        || !sh.pivots.is_empty()
        || !sh.slicers.is_empty()
        || !wb.phonetics.is_empty()
        || sh.tables.iter().any(|t| t.connection_id.is_some() || t.table_type.is_some())
    {
        return Err(fail("sheet has package, pivot, phonetic or external-table dependencies"));
    }
    for (_, c) in sh.cells.iter() {
        if c.py.is_some() {
            return Err(fail("Python references require rebinding"));
        }
        if let Some(f) = &c.formula
            && !f.expr().is_some_and(|e| contained(&e, &sh.name) && static_dependencies(&e, wb, si, false))
        {
            return Err(fail("formula requires another worksheet"));
        }
    }
    for n in &wb.names {
        if n.scope.is_none() || n.scope == Some(si) {
            if !gridcraft_formula::parse_name(&n.formula).ok().is_some_and(|e| contained(&e, &sh.name) && static_dependencies(&e, wb, si, false)) {
                return Err(fail("defined name requires another worksheet"));
            }
            if moving && n.scope.is_none() {
                return Err(fail("workbook names require external-link rebinding on Move"));
            }
        } else if moving {
            guard_incoming(&n.formula, &sh.name, false, None)?;
        }
    }
    metadata_refs(sh, |text| {
        if text.contains('!') {
            let e = gridcraft_formula::parse_name(text.trim_start_matches('=')).map_err(|_| fail("unparsed metadata reference"))?;
            if !contained(&e, &sh.name) {
                return Err(fail("sheet metadata refers to another worksheet"));
            }
        }
        Ok(())
    })?;
    if moving {
        if sh.visibility == Visibility::Visible && wb.sheets.iter().filter(|s| s.visibility == Visibility::Visible).count() <= 1 {
            return Err(fail("cannot move the last visible worksheet"));
        }
        for (_, other) in wb.sheets.iter().enumerate().filter(|(i, _)| *i != si) {
            metadata_refs(other, |text| guard_incoming(text, &sh.name, false, None))?;
            for (_, c) in other.cells.iter() {
                if c.formula.as_ref().and_then(|f| f.expr()).is_some_and(|e| {
                    e.references().iter().any(|r| {
                        matches!(&r.sheet,gridcraft_formula::SheetSel::Named(n) if n.eq_ignore_ascii_case(&sh.name))
                            || matches!(r.sheet, gridcraft_formula::SheetSel::Span(..))
                    })
                }) {
                    return Err(fail("other worksheets require external links to the moved sheet"));
                }
            }
        }
    }
    Ok(())
}
fn colors(v: &mut Json, theme: &Theme, depth: usize) -> Result<()> {
    if depth > 64 {
        return Err(fail("metadata nesting limit"));
    }
    if v.as_object().is_some_and(|o| o.len() == 1 && (o.contains_key("Theme") || o.contains_key("Indexed"))) {
        let c: Color = serde_json::from_value(v.clone()).map_err(|_| fail("invalid color"))?;
        if let Some([r, g, b]) = c.resolve(theme) {
            *v = json!({"Rgb":(u32::from(r)<<16)|(u32::from(g)<<8)|u32::from(b)});
        }
        return Ok(());
    }
    match v {
        Json::Array(a) => {
            for v in a {
                colors(v, theme, depth + 1)?
            }
        }
        Json::Object(o) => {
            for v in o.values_mut() {
                colors(v, theme, depth + 1)?
            }
        }
        _ => {}
    }
    Ok(())
}
fn materialize<T: serde::Serialize + serde::de::DeserializeOwned>(v: &T, theme: &Theme) -> Result<T> {
    struct Limited(Vec<u8>);
    impl std::io::Write for Limited {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            if self.0.len().saturating_add(b.len()) > 32 << 20 {
                return Err(std::io::Error::other("transfer exceeds 32 MiB"));
            }
            self.0.extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut out = Limited(Vec::new());
    serde_json::to_writer(&mut out, v).map_err(|e| fail(&e.to_string()))?;
    let b = out.0;
    let mut v = serde_json::from_slice(&b).map_err(|e| fail(&e.to_string()))?;
    colors(&mut v, theme, 0)?;
    serde_json::from_value(v).map_err(|e| fail(&e.to_string()))
}
fn make_sheet(source: &Workbook, si: usize, dest: &mut Workbook, moving: bool) -> Result<Sheet> {
    let original = source.sheet(si).ok_or_else(|| fail("source worksheet missing"))?;
    let mut sh: Sheet = materialize(original, &source.theme)?;
    sh.uid = if moving { original.uid } else { SheetUid::fresh() };
    sh.file_id = 0;
    if dest.sheet_index(&sh.name).is_some() {
        if !sh.charts.is_empty() || !sh.cond_formats.is_empty() || !sh.validations.is_empty() || !sh.sparklines.is_empty() {
            return Err(fail("rename metadata references before transferring to a namesake"));
        }
        let base = sh.name.clone();
        sh.name = (2..=1025)
            .map(|n| {
                let x = format!(" ({n})");
                format!("{}{x}", base.chars().take(31 - x.chars().count()).collect::<String>().trim_end())
            })
            .find(|n| dest.sheet_index(n).is_none())
            .ok_or_else(|| fail("no free sheet name"))?;
    }
    let mut styles = BTreeMap::new();
    for (id, style) in source.styles.iter() {
        if style.num_fmt.as_str().to_ascii_lowercase().contains("[color") {
            return Err(fail("indexed number-format colors require rebinding"));
        }
        let mut style: gridcraft_model::style::Style = materialize(style, &source.theme)?;
        style.font.minor = false;
        styles.insert(id, dest.styles.intern(style));
    }
    for at in sh.cells.iter().map(|(at, _)| at).collect::<Vec<_>>() {
        if let Some(c) = sh.cells.get_mut(at) {
            c.style = *styles.get(&c.style).ok_or_else(|| fail("invalid style"))?;
            if let Some(f) = &c.formula
                && let Some(e) = f.expr()
            {
                c.formula = Some(Arc::new(gridcraft_model::Formula {
                    dynamic: f.dynamic,
                    array: f.array,
                    ..gridcraft_model::Formula::from_expr(gridcraft_formula::adjust::rename_sheet(e, &original.name, &sh.name))
                }));
            }
        }
    }
    for info in sh.rows.values_mut().chain(sh.cols.values_mut()) {
        if let Some(id) = info.style {
            info.style = Some(*styles.get(&id).ok_or_else(|| fail("invalid row style"))?);
        }
    }
    let count = sh.charts.len() + sh.images.len() + sh.shapes.len() + sh.controls.len();
    if count > 10_000 {
        return Err(fail("drawing limit"));
    }
    let ids = dest.free_object_ids(count);
    if ids.len() != count {
        return Err(fail("no drawing identities"));
    }
    let mut ids = ids.into_iter();
    for id in sh
        .charts
        .iter_mut()
        .map(|o| &mut o.id)
        .chain(sh.images.iter_mut().map(|o| &mut o.id))
        .chain(sh.shapes.iter_mut().map(|o| &mut o.id))
        .chain(sh.controls.iter_mut().map(|o| &mut o.id))
    {
        *id = ids.next().ok_or_else(|| fail("drawing identity missing"))?;
    }
    for t in &mut sh.tables {
        if dest.table(&t.name).is_some() {
            return Err(fail("table name already exists"));
        }
        if moving && let Some(old) = original.tables.iter().find(|old| old.name == t.name) {
            t.uid = old.uid;
            t.shape_uid = old.shape_uid;
            t.columns_uid = old.columns_uid;
        } else {
            t.uid = gridcraft_model::TableUid::fresh();
            t.shape_uid = gridcraft_model::TableUid::fresh();
            t.columns_uid = gridcraft_model::TableUid::fresh();
        }
    }
    if moving {
        for (shape, old) in sh.shapes.iter_mut().zip(&original.shapes) {
            shape.uid = old.uid;
        }
        for (chart, old) in sh.charts.iter_mut().zip(&original.charts) {
            chart.uid = old.uid;
            for (series, old_series) in chart.series.iter_mut().zip(&old.series) {
                series.uid = old_series.uid;
            }
        }
    }
    Ok(sh)
}
pub(super) fn atomic<T>(s: &mut Session, owner: u64, ids: &[u64], f: impl FnOnce(&mut Session) -> Result<T>) -> Result<T> {
    let disabled = s.vba.disabled.clone();
    let mut groups = Vec::new();
    for id in ids {
        groups.push(books::scoped(s, owner, *id, |s| s.group_begin("VBA transfer"))?);
    }
    let result = f(s);
    for g in groups.into_iter().rev() {
        if result.is_ok() {
            s.group_end(g)?;
        } else {
            let _ = s.group_rollback(g);
        }
    }
    if result.is_err() {
        s.vba.disabled = disabled;
    }
    result
}
pub(super) fn sheet(s: &mut Session, p: &Json) -> Result<Json> {
    let owner = books::root(s)?;
    let project = s.doc()?.uid;
    let (source, src) = books::range_descriptor(s, p.get("source").ok_or_else(|| fail("source required"))?)?;
    let moving = p.get("method").and_then(Json::as_str) == Some("move");
    let (wb, si, code) = books::scoped(s, owner, source, |s| {
        let Target::Sheet(si) = super::target(s, &src)? else {
            return Err(fail("source must be Worksheet"));
        };
        check_sheet(&s.doc()?.wb, si, moving)?;
        let name = s.doc()?.wb.sheet(si).and_then(|sh| sh.code_name.clone());
        let code = if let Some(name) = name {
            super::request(s, "macros/modules", json!({}))?
                .get("modules")
                .and_then(Json::as_array)
                .and_then(|ms| ms.iter().find(|m| m.get("name").and_then(Json::as_str).is_some_and(|n| n.eq_ignore_ascii_case(&name))))
                .map(|m| (name, m["source"].clone()))
        } else {
            None
        };
        Ok((s.doc()?.wb.clone(), si, code))
    })?;
    let new = p.get("destination").is_none();
    let (dest, dst) = if let Some(d) = p.get("destination") {
        books::range_descriptor(s, d)?
    } else {
        let v = books::call(s, &json!({"op":"add","deferActivate":true}))?;
        let id = v.get("uid").and_then(Json::as_str).and_then(|n| n.parse().ok()).ok_or_else(|| fail("cannot create workbook"))?;
        (id, Json::Null)
    };
    let result = atomic(s, owner, &[source, dest], |s| {
        books::scoped(s, owner, dest, |s| {
            let mut to = (*s.doc()?.wb).clone();
            if to.protected_structure || to.date_system != wb.date_system {
                return Err(fail("destination protected or incompatible date system"));
            }
            if to.sheets.len() >= 1024 {
                return Err(fail("worksheet limit"));
            }
            let at = if new {
                to.sheets.clear();
                0
            } else {
                let Target::Sheet(i) = super::target(s, &dst)? else {
                    return Err(fail("destination must be Worksheet"));
                };
                i + usize::from(p.get("after") == Some(&json!(true)))
            };
            let mut sh = make_sheet(&wb, si, &mut to, moving)?;
            if new && sh.visibility != Visibility::Visible {
                return Err(fail("new workbook needs a visible worksheet"));
            }
            let mut names = to.names_mut();
            for n in names.iter_mut() {
                if let Some(i) = n.scope.as_mut()
                    && *i >= at
                {
                    *i += 1;
                }
            }
            let old_name = wb.sheet(si).ok_or_else(|| fail("source missing"))?.name.clone();
            for n in wb.names.iter().filter(|n| n.scope.is_none() || n.scope == Some(si)) {
                if names.iter().any(|o| o.name.eq_ignore_ascii_case(&n.name) && o.scope.is_none() == n.scope.is_none()) {
                    return Err(fail("defined name already exists"));
                }
                let mut n = n.clone();
                if n.scope.is_some() {
                    n.scope = Some(at);
                }
                if let Ok(e) = gridcraft_formula::parse_name(&n.formula) {
                    n.formula = gridcraft_formula::print(&gridcraft_formula::adjust::rename_sheet(e, &old_name, &sh.name));
                }
                names.push(n);
            }
            drop(names);
            if let Some((name, _)) = &code {
                let modules = super::request(s, "macros/modules", json!({}))?;
                let used = |n: &str| {
                    modules
                        .get("modules")
                        .and_then(Json::as_array)
                        .is_some_and(|ms| ms.iter().any(|m| m.get("name").and_then(Json::as_str).is_some_and(|v| v.eq_ignore_ascii_case(n))))
                };
                sh.code_name = Some(if !used(name) {
                    name.clone()
                } else {
                    (2..=1025).map(|n| format!("SheetCode{n}")).find(|n| !used(n)).ok_or_else(|| fail("code name limit"))?
                });
            }
            let code_name = sh.code_name.clone();
            to.sheets.insert(at, Arc::new(sh));
            to.set_active_sheet(at);
            super::super::edit(s, |cx| {
                cx.wb = to;
                cx.structural = true;
                *cx.sel = crate::Selection::default();
                Ok(json!({}))
            })?;
            if let Some((_, text)) = &code
                && let Some(name) = code_name
            {
                let v = super::request(s, "macros/saveModule", json!({"name":name,"source":text,"kind":"document"}))?;
                if v.get("compileError").is_some() {
                    return Err(fail("worksheet code compile error"));
                }
                s.vba.disabled.insert(dest);
            }
            s.doc_mut()?.sheet_selections = vec![crate::Selection::default(); s.doc()?.wb.sheets.len()];
            s.doc_mut()?.trust = s.doc()?.trust.receive(s.documents().iter().find(|d| d.uid == source).ok_or_else(|| fail("source closed"))?.trust);
            Ok(())
        })?;
        if moving {
            books::scoped(s, owner, source, |s| {
                s.execute("home.deleteSheet", json!({"sheet":si}))?;
                if let Some((name, _)) = &code {
                    super::request(s, "macros/deleteModule", json!({"name":name,"detached":true,"context":super::events::context(s)?}))?;
                }
                Ok(())
            })?;
        }
        Ok(())
    });
    if result.is_err() && new {
        books::discard_created(s, owner, dest)?;
    }
    if let Some(i) = s.document_index(project) {
        s.set_active(i);
    }
    result?;
    books::activate(s, dest)?;
    let d = s.documents().iter().find(|d| d.uid == dest).ok_or_else(|| fail("destination closed"))?;
    let sh = d.wb.active().ok_or_else(|| fail("destination missing"))?;
    Ok(json!({"uid":dest.to_string(),"name":sh.name,"sheetUid":sh.uid.get()}))
}
pub(super) fn cut(s: &mut Session, p: &Json) -> Result<Json> {
    let owner = books::root(s)?;
    let (source, src) = books::range_descriptor(s, p.get("source").ok_or_else(|| fail("source required"))?)?;
    let (dest, dst) = books::range_descriptor(s, p.get("destination").ok_or_else(|| fail("destination required"))?)?;
    let (wb, si, r) = books::scoped(s, owner, source, |s| {
        let Target::Range(si, r) = super::target(s, &src)? else {
            return Err(fail("Cut requires a Range"));
        };
        let wb = &s.doc()?.wb;
        let sh = wb.sheet(si).ok_or_else(|| fail("worksheet missing"))?;
        if r.count() > 1_000_000
            || !wb.names.is_empty()
            || sh.tables.iter().any(|t| t.range.intersects(&r))
            || sh.cond_formats.iter().any(|f| f.ranges.iter().any(|a| a.intersects(&r)))
            || sh.validations.iter().any(|v| v.ranges.iter().any(|a| a.intersects(&r)))
        {
            return Err(fail("Cut requires a bounded block without names, tables or rule dependencies"));
        }
        if sh.merges.iter().any(|m| m.intersects(&r) && !r.contains_range(m)) {
            return Err(fail("Cut must contain merged areas completely"));
        }
        for (i, other) in wb.sheets.iter().enumerate() {
            metadata_refs(other, |text| guard_incoming(text, &sh.name, i == si, Some(r)))?;
            for (at, c) in other.cells.iter() {
                if c.py.is_some() {
                    return Err(fail("Python references require rebinding"));
                }
                if let Some(f) = &c.formula {
                    let e = f.expr().ok_or_else(|| fail("unparsed formula prevents Cut"))?;
                    if i == si && r.contains(at) {
                        if !contained(&e, &sh.name)
                            || !static_dependencies(&e, wb, si, true)
                            || e.references().iter().any(|v| !r.contains_range(&v.range()))
                        {
                            return Err(fail("moved formula needs cells outside the block"));
                        }
                    } else if e.references().iter().any(|v| match &v.sheet {
                        gridcraft_formula::SheetSel::Current => i == si && v.range().intersects(&r),
                        gridcraft_formula::SheetSel::Named(n) => n.eq_ignore_ascii_case(&sh.name) && v.range().intersects(&r),
                        gridcraft_formula::SheetSel::Span(..) => true,
                    }) {
                        return Err(fail("other formulas require external-link rebinding"));
                    }
                }
            }
        }
        Ok((wb.clone(), si, r))
    })?;
    let clipboard = s.clipboard.clone();
    let result = atomic(s, owner, &[source, dest], |s| {
        books::scoped(s, owner, source, |s| {
            let old = s.doc()?.selection.clone();
            let v = s.execute("edit.cut", json!({"sheet":si,"range":r.a1()}));
            s.doc_mut()?.selection = old;
            v?;
            Ok(())
        })?;
        if let Some(c) = s.clipboard.as_mut() {
            c.cut = false;
        }
        books::scoped(s, owner, dest, |s| {
            let Target::Range(di, to) = super::target(s, &dst)? else {
                return Err(fail("destination must be Range"));
            };
            if to.start.offset(i64::from(r.height()) - 1, i64::from(r.width()) - 1).is_none() {
                return Err(fail("destination outside worksheet"));
            }
            let old = s.doc()?.selection.clone();
            let v = s.execute("edit.pasteSpecial", json!({"sheet":di,"at":to.start.a1(),"what":"all"}));
            s.doc_mut()?.selection = old;
            v?;
            let from = wb.sheet(si).ok_or_else(|| fail("source missing"))?;
            let name = s.doc()?.wb.sheet(di).ok_or_else(|| fail("destination missing"))?.name.clone();
            super::super::edit(s, |cx| {
                for (at, c) in from.cells.iter_range(r) {
                    if let Some(f) = &c.formula
                        && let Some(e) = f.expr()
                    {
                        let dr = i64::from(to.start.row) - i64::from(r.start.row);
                        let dc = i64::from(to.start.col) - i64::from(r.start.col);
                        let target = at.offset(dr, dc).ok_or_else(|| fail("formula outside worksheet"))?;
                        let edit = gridcraft_formula::adjust::Edit::Move { from: r, to_row: to.start.row, to_col: to.start.col };
                        let e = gridcraft_formula::adjust::adjust(e, &from.name, &from.name, &edit);
                        let e = gridcraft_formula::adjust::rename_sheet(e, &from.name, &name);
                        let f = gridcraft_model::Formula {
                            dynamic: f.dynamic,
                            array: f.array.and_then(|a| Some(gridcraft_core::RangeRef::new(a.start.offset(dr, dc)?, a.end.offset(dr, dc)?))),
                            ..gridcraft_model::Formula::from_expr(e)
                        };
                        if let Some(c) = cx.sheet_mut(di)?.cells.get_mut(target) {
                            c.formula = Some(Arc::new(f));
                        }
                        cx.touch(di, target);
                    }
                }
                Ok(json!({}))
            })?;
            Ok(())
        })?;
        books::scoped(s, owner, source, |s| {
            super::super::edit(s, |cx| {
                let sh = cx.sheet_mut(si)?;
                let taken = sh.take_cells(r);
                sh.comments.retain(|at, _| !r.contains(*at));
                sh.hyperlinks.retain(|at, _| !r.contains(*at));
                sh.cell_pictures.retain(|at, _| !r.contains(*at));
                sh.merges.retain(|m| !r.contains_range(m));
                for (at, _) in taken {
                    cx.touch(si, at);
                }
                Ok(json!({}))
            })
        })?;
        Ok(())
    });
    s.clipboard = clipboard;
    result?;
    for (id, path, from) in [(source, src, true), (dest, dst, false)] {
        if !from && p.get("skipDestinationEvent") == Some(&json!(true)) {
            continue;
        }
        books::scoped(s, owner, id, |s| {
            let Target::Range(si, range) = super::target(s, &path)? else {
                return Err(fail("invalid event target"));
            };
            let range = if from {
                r
            } else {
                gridcraft_core::RangeRef::new(
                    range.start,
                    range.start.offset(i64::from(r.height()) - 1, i64::from(r.width()) - 1).ok_or_else(|| fail("invalid event bounds"))?,
                )
            };
            let e = super::events::descriptor(s, "Change", Some(si), Some(range))?;
            books::deliver(s, vec![e])?;
            Ok(())
        })?;
    }
    Ok(json!({}))
}

#[cfg(test)]
mod dependency_tests {
    use super::*;
    #[test]
    fn local_name_on_another_sheet_prevents_move() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("home.insertSheet", json!({"name":"Keep"})).unwrap();
        s.execute("formulas.defineName", json!({"name":"Amount","scope":"Keep","refersTo":"=Sheet1!$A$1"})).unwrap();
        let wb = &s.doc().unwrap().wb;
        let index = wb.sheet_index("Sheet1").unwrap();
        assert!(check_sheet(wb, index, false).is_ok());
        assert!(check_sheet(wb, index, true).is_err());
    }
    #[test]
    fn cut_only_rejects_intersecting_metadata() {
        let area = Some(gridcraft_core::RangeRef::cell(gridcraft_core::CellRef::new(0, 0)));
        assert!(guard_incoming("Data!$A$1:$A$9", "Data", false, area).is_err());
        assert!(guard_incoming("Data!$B$1:$B$9", "Data", false, area).is_ok());
        assert!(guard_incoming("A1", "Data", true, area).is_err());
    }
}
