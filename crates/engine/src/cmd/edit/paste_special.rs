use super::clipboard::{What, update_pasted_hyperlink};
use super::{
    Cell, CellRef, EngineError, Formula, Json, RangeRef, Result, Session, StyleId, Value, bad, bool_param, cell_param_on, edit, json, str_param,
    target_sheet,
};

#[allow(clippy::cognitive_complexity)] // The command applies the selected paste mode in one atomic edit.
pub(super) fn paste_special(s: &mut Session, p: &Json) -> Result<Json> {
    let Some(clip) = s.clipboard.clone() else { return Err(EngineError::Other("Nothing to paste.".into())) };
    let what = match str_param(p, "what").unwrap_or("all") {
        "all" => What::All,
        "formulas" => What::Formulas,
        "values" => What::Values,
        "formats" => What::Formats,
        "comments" | "notes" => What::Comments,
        "validation" => What::Validation,
        "allExceptBorders" => What::AllExceptBorders,
        "columnWidths" => What::ColumnWidths,
        "formulasAndNumberFormats" => What::FormulasAndNumberFormats,
        "valuesAndNumberFormats" => What::ValuesAndNumberFormats,
        other => return Err(bad("edit.pasteSpecial", format!("unknown `what`: {other}"))),
    };
    let op = str_param(p, "operation").unwrap_or("none").to_string();
    let skip_blanks = bool_param(p, "skipBlanks").unwrap_or(false);
    let transpose = bool_param(p, "transpose").unwrap_or(false);
    let link = bool_param(p, "link").unwrap_or(false);
    if link && !clip.areas.is_empty() {
        return Err(EngineError::Other("This action won't work on multiple selections.".into()));
    }
    let dest_sheet = target_sheet(s, p)?;
    let sel = s.doc()?.selection.current();
    let at = cell_param_on(s, p, "at", dest_sheet)?.unwrap_or(sel.start);
    // Whole columns or rows paste whole (the copy keeps only their used part as its text), so
    // what the destination columns hold further down is replaced too, as in Excel. The cells are
    // visited sparsely below, so this costs what the columns hold, not 1,048,576 rows.
    let whole = clip.areas.is_empty() && (clip.selected.is_full_cols() || clip.selected.is_full_rows()) && clip.selected.contains_range(&clip.range);
    let src = if whole { clip.selected } else { clip.range };
    let (h, w) = if transpose { (src.width(), src.height()) } else { (src.height(), src.width()) };
    // Tile the copy over a larger destination that is a multiple of its size. A selection
    // narrower than the copy but a multiple of its height takes it down every row, at the copy's
    // width (and a shorter one a multiple of its width across), as in Excel.
    let multiple = sel.height() % h == 0 && sel.width() % w == 0;
    let down = sel.width() < w && sel.height() > h && sel.height() % h == 0;
    let across = sel.height() < h && sel.width() > w && sel.width() % w == 0;
    // The cells the tiles cover: the selection itself, or for `down`/`across` the selection at the
    // copy's width/height, which can be much larger than what was selected.
    let area = if down {
        u64::from(sel.height()) * u64::from(w)
    } else if across {
        u64::from(h) * u64::from(sel.width())
    } else {
        sel.count()
    };
    let tile = (multiple || down || across)
        && !sel.is_single()
        && cell_param_on(s, p, "at", dest_sheet)?.is_none()
        && !sel.is_full_cols()
        && !sel.is_full_rows()
        && area <= 4_000_000;
    let (tiles_r, tiles_c) = if tile { ((sel.height() / h).max(1), (sel.width() / w).max(1)) } else { (1, 1) };
    // A single cell or row repeated down a filtered selection skips the rows the filter hides; a
    // taller block is pasted straight down, hidden rows included, as in Excel.
    let skip_rows = match s.doc()?.wb.sheet(dest_sheet) {
        Some(sh) if tile && h == 1 => super::filtered_rows(sh, sel),
        _ => Default::default(),
    };
    // Excel refuses a paste that would run off the sheet (whole columns pasted below row 1, whole
    // rows right of column A, a whole column transposed) instead of pasting part of it.
    if at.offset(i64::from(tiles_r * h) - 1, i64::from(tiles_c * w) - 1).is_none() {
        return Err(EngineError::Other("The copied cells don't fit here: paste them where the whole copied area fits on the sheet.".into()));
    }
    // Paste Link writes a formula into every cell, blank ones included, so it is the one paste
    // whose work grows with the area rather than with what the source holds.
    let link_src = clip.range;
    if link && link_src.count().saturating_mul(u64::from(tiles_r) * u64::from(tiles_c)) > MAX_PASTE_LINK_CELLS {
        return Err(EngineError::Other("Too many cells to paste as links at once.".into()));
    }
    let same_doc = s.doc()?.uid == clip.doc_uid;
    // A cut in this workbook moves its cells: the source is emptied before the destination is
    // written. As in Excel, it moves only as a plain Paste onto one cell or an area of its own size
    // and shape. Every other way (a Paste Special option, tiling over a larger or differently shaped
    // area, a row the filter hides) would write the cut cells somewhere other than one place, or not
    // at all, after their source was gone, so it is refused here, before anything changes, and the
    // cut stays pending.
    let cut_move = clip.cut && same_doc;
    if cut_move {
        let plain = what == What::All && !link && !skip_blanks && !transpose && op == "none";
        if !plain {
            return Err(EngineError::Other("Cut cells can only be pasted with Paste. To use Paste Special, copy them instead.".into()));
        }
        let anchored = cell_param_on(s, p, "at", dest_sheet)?.is_some() || sel.is_single();
        if !anchored && (sel.height() != h || sel.width() != w) {
            return Err(EngineError::Other(
                "The cut cells and the paste area aren't the same size and shape: select one cell, or an area the size of the cut cells.".into(),
            ));
        }
        // The rows the cut itself would land on, whatever the paste would skip: an anchored or
        // taller block is pasted straight down, so `skip_rows` (which only a tiled single row uses)
        // can't tell whether it would write into a hidden row.
        if let Some(end) = at.offset(i64::from(h) - 1, i64::from(w) - 1) {
            let dest = RangeRef::new(at, end);
            if s.doc()?.wb.sheet(dest_sheet).is_some_and(|sh| !super::filtered_rows(sh, dest).is_empty()) {
                return Err(EngineError::Other("The cut area can't be pasted into rows the filter hides.".into()));
            }
        }
    }
    let src_wb = clip.wb.clone();
    let Some(src_sheet) = src_wb.sheet(clip.sheet) else { return Err(EngineError::Other("The copied sheet no longer exists.".into())) };
    // Tabs moved, inserted or deleted since the copy change the source's index, so a cut takes its
    // cells from, and a link names, the sheet found by identity, never whatever sits at the old
    // index (#3867).
    let live_src = if same_doc { clip.live_sheet(&s.doc()?.wb) } else { None };
    if cut_move && live_src.is_none() {
        return Err(EngineError::Other("The cut cells' sheet no longer exists.".into()));
    }
    let src_index = live_src.unwrap_or(clip.sheet);
    let src_sheet_name = live_src.and_then(|i| s.doc().ok()?.wb.sheet(i).map(|sh| sh.name.clone())).unwrap_or_else(|| src_sheet.name.clone());
    // A cut moves its block as it is, as Excel's does: it can't be transposed, tiled over a
    // larger selection or pasted skipping blanks (the move's references, rules and arrays follow
    // the whole block unturned, and its rules replace the destination's under every cell).
    if cut_move && (transpose || skip_blanks || tiles_r > 1 || tiles_c > 1) {
        return Err(EngineError::Other("The cut area can only be pasted as it is: paste it without Transpose or Skip Blanks, into one cell.".into()));
    }
    // Notes on a protected sheet are locked: refuse the paste that would add or replace one.
    let notes_locked = crate::cmd::insert::links::check_notes_unlocked(s, dest_sheet).is_err();
    // Only a plain Paste All replaces the destination's notes and hyperlinks: Paste Link and a
    // paste with an operation keep them, as they keep the cell's format.
    let replace_notes = what == What::All && !link && op == "none";
    let unlocked = s.doc()?.unlocked_ranges.clone();
    let before_wb = s.doc()?.wb.clone();
    edit(s, |cx| {
        // Notes and column widths write no cell, formats and validation none unless linked (a linked
        // paste writes a formula into every cell): only the rest is an entry that grows a table.
        let writes_content = !(matches!(what, What::Comments | What::ColumnWidths) || (!link && matches!(what, What::Formats | What::Validation)));
        cx.entry = writes_content;
        // Styles from another workbook must be re-interned.
        let dest_name = cx.wb.sheet(dest_sheet).map(|sh| sh.name.clone()).unwrap_or_default();
        let mut style_map = std::collections::HashMap::new();
        let mut map_style = |id: StyleId, wb: &mut gridcraft_model::Workbook| -> StyleId {
            if same_doc {
                return id;
            }
            *style_map.entry(id).or_insert_with(|| wb.styles.intern(src_wb.styles.get(id).clone()))
        };
        let mut moved_formulas = std::collections::BTreeMap::new();
        let mut moved_pictures = std::collections::BTreeMap::new();
        let mut moved_tables: Vec<MovedTable> = Vec::new();
        // A cut moves the rules its cells hold now, not the clipboard's: rules cleared or added
        // since the cut would otherwise come back or be lost.
        let live_source = if cut_move { cx.wb.sheet(src_index).cloned() } else { None };
        if cut_move {
            // Remove the source first (contents and formats), and fix references to it.
            let source = cx.sheet_mut(src_index)?;
            moved_pictures = source.cell_pictures.iter().filter(|(c, _)| src.contains(**c)).map(|(c, p)| (*c, p.clone())).collect();
            let taken = source.take_cells(src);
            // Notes, hyperlinks, merged areas and whole tables sit beside the cells, and a cut
            // takes them with the block: the destination is written from the clipboard snapshot
            // taken before the cut, so removing them here loses nothing and leaves the old place
            // clean instead of leaving one merged block, one note, or an empty table shell behind.
            source.comments.retain(|c, _| !src.contains(*c));
            source.hyperlinks.retain(|c, _| !src.contains(*c));
            source.merges.retain(|m| !src.contains_range(m));
            if clip.areas.is_empty() {
                let mut kept = Vec::with_capacity(source.tables.len());
                for t in std::mem::take(&mut source.tables) {
                    if src.contains_range(&t.range) {
                        let hosted_autofilter =
                            source.autofilter.as_ref().filter(|af| af.range.start.row == t.range.start.row && af.range.intersects(&t.range)).cloned();
                        let mut filter_hidden_rows = Vec::new();
                        if !t.filter.is_empty()
                            && let Some(data) = t.data_range()
                        {
                            filter_hidden_rows.extend((data.start.row..=data.end.row).filter(|&r| source.is_row_hidden(r)));
                        }
                        if let Some(af) = &hosted_autofilter {
                            if !af.criteria.is_empty() {
                                filter_hidden_rows
                                    .extend((af.range.start.row.saturating_add(1)..=af.range.end.row).filter(|&r| source.is_row_hidden(r)));
                            }
                            source.autofilter = None;
                        }
                        moved_tables.push(MovedTable { table: t, hosted_autofilter, filter_hidden_rows });
                    } else {
                        kept.push(t);
                    }
                }
                source.tables = kept;
            }
            for (c, _) in &taken {
                cx.touch(src_index, *c);
            }
            moved_formulas = taken.into_iter().collect();
        }
        // The cells of the copied block that hold something (or that a link reads), as offsets
        // inside it. Blank source cells matter only where the destination holds something.
        let source_offsets: std::collections::BTreeSet<(u32, u32)> = if link {
            (0..link_src.height()).flat_map(|r| (0..link_src.width()).map(move |c| (r, c))).collect()
        } else {
            let offset = |c: CellRef| (c.row - src.start.row, c.col - src.start.col);
            let mut held: std::collections::BTreeSet<(u32, u32)> = src_sheet.cells.iter_range(src).map(|(c, _)| offset(c)).collect();
            let side =
                src_sheet.spill.keys().chain(src_sheet.cell_pictures.keys()).chain(src_sheet.comments.keys()).chain(src_sheet.hyperlinks.keys());
            held.extend(side.chain(moved_formulas.keys()).chain(moved_pictures.keys()).filter(|c| src.contains(**c)).map(|c| offset(*c)));
            held
        };
        let skip_cells = matches!(what, What::Validation | What::ColumnWidths);
        // A blank source cell clears (or reformats) a destination cell that holds something, so
        // those cells join the visit. One scan of the whole pasted area sorts them by tile.
        let mut dest_held: std::collections::BTreeMap<(u32, u32), Vec<(u32, u32)>> = Default::default();
        if !link && !skip_cells {
            let pasted = RangeRef::new(at, at.offset_clamped(i64::from(tiles_r * h) - 1, i64::from(tiles_c * w) - 1));
            let held = cx.wb.sheet(dest_sheet).into_iter().flat_map(|sh| {
                // A cell holding only a note or hyperlink joins the visit only when the paste
                // replaces those; otherwise a blank source would write into it (an operation
                // turns empty plus empty into 0).
                let notes = replace_notes.then(|| sh.comments.keys().chain(sh.hyperlinks.keys())).into_iter().flatten();
                sh.cells
                    .iter_range(pasted)
                    .map(|(c, _)| c)
                    .chain(sh.cell_pictures.keys().copied().filter(|c| pasted.contains(*c)))
                    .chain(notes.copied().filter(|c| pasted.contains(*c)))
            });
            for d in held.collect::<Vec<_>>() {
                let (dr, dc) = (d.row - at.row, d.col - at.col);
                let local = (dr % h, dc % w);
                dest_held.entry((dr / h, dc / w)).or_default().push(if transpose { (local.1, local.0) } else { local });
            }
        }
        let no_cells = std::collections::BTreeSet::new();
        for tr in 0..tiles_r {
            for tc in 0..tiles_c {
                let merged;
                let offsets = match dest_held.get(&(tr, tc)) {
                    Some(extra) => {
                        merged = source_offsets.iter().chain(extra).copied().collect::<std::collections::BTreeSet<_>>();
                        &merged
                    }
                    None if skip_cells => &no_cells,
                    None => &source_offsets,
                };
                for &(r, c) in offsets {
                    let sc = CellRef::new(src.start.row + r, src.start.col + c);
                    let (dr, dc) = if transpose { (c, r) } else { (r, c) };
                    let Some(dest) = at.offset((tr * h + dr) as i64, (tc * w + dc) as i64) else { continue };
                    if skip_rows.contains(&dest.row) {
                        continue;
                    }
                    let src_cell = if cut_move { moved_formulas.get(&sc).cloned() } else { src_sheet.cell(sc).cloned() };
                    let src_val = src_sheet.value(sc);
                    let src_picture = if cut_move { moved_pictures.get(&sc) } else { src_sheet.cell_pictures.get(&sc) }.cloned();
                    if skip_blanks
                        && src_picture.is_none()
                        && src_val.is_empty()
                        && src_cell.as_ref().is_none_or(|x| x.formula.is_none() && x.py.is_none())
                    {
                        // A note on an otherwise blank cell still pastes in Comments and All modes,
                        // while leaving the destination cell's value and formula untouched.
                        if matches!(what, What::Comments | What::All)
                            && let Some(cm) = src_sheet.comments.get(&sc).cloned()
                        {
                            if notes_locked {
                                return Err(EngineError::Other(crate::cmd::PROTECTED.into()));
                            }
                            cx.sheet_mut(dest_sheet)?.comments.insert(dest, cm);
                            cx.touch(dest_sheet, dest);
                        }
                        continue;
                    }
                    let old = cx.wb.sheet(dest_sheet).and_then(|sh| sh.cell(dest)).cloned().unwrap_or_default();
                    let old_picture = cx.wb.sheet(dest_sheet).and_then(|sh| sh.cell_pictures.get(&dest)).cloned();
                    let mut new_picture = old_picture.clone();
                    let mut new = old.clone();
                    let shift = |cell: &Cell| -> Option<std::sync::Arc<Formula>> {
                        let f = cell.formula.as_ref()?;
                        let e = f.expr()?;
                        if cut_move {
                            // A moved formula still reads cells on its original sheet. Qualify
                            // those references before the workbook-wide move adjustment below.
                            let e = if dest_sheet != src_index {
                                e.map(&mut |x| match x {
                                    gridcraft_formula::Expr::Ref(mut r) if r.sheet == gridcraft_formula::SheetSel::Current => {
                                        r.sheet = gridcraft_formula::SheetSel::Named(src_sheet_name.clone());
                                        gridcraft_formula::Expr::Ref(r)
                                    }
                                    other => other,
                                })
                            } else {
                                e
                            };
                            let mut moved = Formula::from_expr(e);
                            // The array range moves with its formula.
                            let (dr, dc) = (dest.row as i64 - sc.row as i64, dest.col as i64 - sc.col as i64);
                            moved.array = f.array.and_then(|a| Some(RangeRef::new(a.start.offset(dr, dc)?, a.end.offset(dr, dc)?)));
                            moved.dynamic = f.dynamic;
                            return Some(std::sync::Arc::new(moved));
                        }
                        let moved = if transpose {
                            // A transposed paste turns the references instead of shifting them (#2450).
                            gridcraft_formula::adjust::transpose_relative(e, sc, dest)
                        } else {
                            gridcraft_formula::adjust::shift_relative(e, dest.row as i64 - sc.row as i64, dest.col as i64 - sc.col as i64)
                        };
                        Some(std::sync::Arc::new(Formula { dynamic: f.dynamic, ..Formula::from_expr(moved) }))
                    };
                    let moved_py = |cell: &Cell| -> Result<Option<std::sync::Arc<gridcraft_model::PyCode>>> {
                        let Some(py) = cell.py.clone() else { return Ok(None) };
                        if !cut_move || dest_sheet == src_index {
                            return Ok(Some(py));
                        }
                        let qualified = gridcraft_model::python::rewrite_xl(&py.code, |reference| {
                            let e = gridcraft_formula::parse(reference).ok()?.map(&mut |x| match x {
                                gridcraft_formula::Expr::Ref(mut r) if r.sheet == gridcraft_formula::SheetSel::Current => {
                                    r.sheet = gridcraft_formula::SheetSel::Named(src_sheet_name.clone());
                                    gridcraft_formula::Expr::Ref(r)
                                }
                                other => other,
                            });
                            Some(gridcraft_formula::print(&e))
                        });
                        Ok(Some(match qualified {
                            Some(code) => {
                                let moved = gridcraft_model::PyCode { code, ..(*py).clone() };
                                check_python_fits(&moved, &dest_name, dest)?;
                                std::sync::Arc::new(moved)
                            }
                            None => py,
                        }))
                    };
                    if link {
                        let sheet_prefix = if live_src == Some(dest_sheet) {
                            String::new()
                        } else {
                            format!("{}!", gridcraft_formula::quote_sheet(&src_sheet_name))
                        };
                        new.formula = Some(std::sync::Arc::new(Formula::new(&format!("={sheet_prefix}{}", sc.a1()))));
                        new.value = Value::Empty;
                        new.py = None;
                        new_picture = None;
                    } else {
                        let sc_cell = src_cell.clone().unwrap_or_default();
                        match what {
                            What::All | What::AllExceptBorders => {
                                new_picture = src_picture.clone();
                                new.formula = shift(&sc_cell);
                                new.value = if new.formula.is_some() { Value::Empty } else { sc_cell.value.clone() };
                                new.py = moved_py(&sc_cell)?;
                                let st = map_style(sc_cell.style, &mut cx.wb);
                                new.style = if what == What::AllExceptBorders {
                                    let borders = cx.wb.styles.get(old.style).borders;
                                    cx.wb.styles.derive(st, |s| s.borders = borders)
                                } else {
                                    st
                                };
                            }
                            What::Formulas | What::FormulasAndNumberFormats => {
                                new_picture = src_picture.clone();
                                new.formula = shift(&sc_cell);
                                new.value = if new.formula.is_some() { Value::Empty } else { sc_cell.value.clone() };
                                new.py = moved_py(&sc_cell)?;
                                if what == What::FormulasAndNumberFormats {
                                    let nf = src_wb.styles.get(sc_cell.style).num_fmt.clone();
                                    new.style = cx.wb.styles.derive(old.style, |s| s.num_fmt = nf);
                                }
                            }
                            What::Values | What::ValuesAndNumberFormats => {
                                new_picture = src_picture.clone();
                                new.formula = None;
                                new.py = None;
                                new.value = src_val.clone();
                                if what == What::ValuesAndNumberFormats {
                                    let nf = src_wb.styles.get(sc_cell.style).num_fmt.clone();
                                    new.style = cx.wb.styles.derive(old.style, |s| s.num_fmt = nf);
                                }
                            }
                            What::Formats => new.style = map_style(sc_cell.style, &mut cx.wb),
                            What::Comments | What::Validation | What::ColumnWidths => {}
                        }
                        // Operations combine numbers with what is already there.
                        if op != "none"
                            && matches!(what, What::All | What::Values | What::ValuesAndNumberFormats | What::Formulas)
                            && new.formula.is_none()
                            && new.py.is_none()
                        {
                            if old_picture.is_some() || new_picture.is_some() {
                                new_picture = None;
                                new.value = Value::Error(gridcraft_core::CellError::Value);
                            }
                            let a = old.value.clone();
                            let b = new.value.clone();
                            // Numbers stored as text take part (multiplying by 1 turns them into
                            // numbers); other text and errors stay as they are.
                            if let (Ok(x), Ok(y)) = (a.to_number(), b.to_number())
                                && (a.is_number() || a.is_empty() || a.is_text())
                                && (b.is_number() || b.is_empty())
                            {
                                new.value = match op.as_str() {
                                    "add" => Value::number(x + y),
                                    "subtract" => Value::number(x - y),
                                    "multiply" => Value::number(x * y),
                                    "divide" => {
                                        if y == 0.0 {
                                            Value::Error(gridcraft_core::CellError::Div0)
                                        } else {
                                            Value::number(x / y)
                                        }
                                    }
                                    _ => b.clone(),
                                };
                            } else if (a.is_text() || a.is_error()) && (b.is_number() || b.is_empty()) {
                                new.value = a;
                            }
                            // A formula already there is kept and combined with the pasted number.
                            if let Some(f) = &old.formula
                                && let Ok(y) = b.to_number()
                                && (b.is_number() || b.is_empty())
                                && let Some(sym) = match op.as_str() {
                                    "add" => Some('+'),
                                    "subtract" => Some('-'),
                                    "multiply" => Some('*'),
                                    "divide" => Some('/'),
                                    _ => None,
                                }
                            {
                                let text = format!("=({}){sym}{}", f.text, gridcraft_core::number_to_text(y));
                                new.formula = Some(std::sync::Arc::new(Formula::new(&text)));
                                new.value = Value::Empty;
                            }
                        }
                    }
                    let hyperlink = if what == What::All { src_sheet.hyperlinks.get(&sc).cloned() } else { None };
                    let src_note = src_sheet.comments.get(&sc).cloned();
                    // The protection check after the edit compares cell contents only, so removing
                    // a locked cell's note or link is refused here, as Clear does.
                    if replace_notes
                        && let Some(sh) = cx.wb.sheet(dest_sheet)
                        && sh.is_protected()
                        && ((src_note.is_none() && sh.comments.contains_key(&dest)) || (hyperlink.is_none() && sh.hyperlinks.contains_key(&dest)))
                        && cx.wb.styles.get(sh.style_id(dest)).protection.locked
                        && let Some(m) = super::locked_cell_error(sh, dest, &unlocked)
                    {
                        return Err(EngineError::Other(m));
                    }
                    if hyperlink.is_some() || writes_content {
                        let inherits_style = !matches!(what, What::All | What::AllExceptBorders);
                        update_pasted_hyperlink(cx, dest_sheet, dest, hyperlink.clone(), Some(&mut new), inherits_style)?;
                    }
                    if what == What::Comments && notes_locked && src_note.is_some() {
                        return Err(EngineError::Other(crate::cmd::PROTECTED.into()));
                    }
                    let sh = cx.sheet_mut(dest_sheet)?;
                    if replace_notes && hyperlink.is_none() {
                        sh.hyperlinks.remove(&dest);
                    }
                    if matches!(what, What::All | What::Comments) {
                        match src_note {
                            Some(comment) => {
                                sh.comments.insert(dest, comment);
                            }
                            None if replace_notes => {
                                sh.comments.remove(&dest);
                            }
                            None => {}
                        }
                    }
                    if what != What::Comments {
                        sh.set_cell(dest, new);
                    }
                    if let Some(picture) = new_picture {
                        sh.cell_pictures.insert(dest, picture);
                    }
                    cx.touch(dest_sheet, dest);
                }
            }
        }
        let pasted = RangeRef::new(at, at.offset_clamped(i64::from(tiles_r * h) - 1, i64::from(tiles_c * w) - 1));
        // A cut takes its rules along itself (`move_cut_rules`, below).
        if !link && !cut_move && matches!(what, What::All | What::AllExceptBorders | What::Validation) {
            paste_validations(cx, src_sheet, src, dest_sheet, pasted, PasteMode { transpose, skip_blanks, skip_rows: &skip_rows })?;
        }
        if what == What::ColumnWidths {
            // Each pasted column takes the width of the column copied to it (transposed, the
            // copied rows land in columns and all take the last copied column's width).
            let cols = cx.sheet_mut(dest_sheet)?;
            for dc in 0..pasted.width() {
                let info = if transpose {
                    (0..src.width()).rev().find_map(|c| src_sheet.cols.get(&(src.start.col + c)).copied())
                } else {
                    src_sheet.cols.get(&(src.start.col + dc % w)).copied()
                };
                if let Some(info) = info {
                    cols.cols.insert(pasted.start.col + dc, info);
                }
            }
        }
        // Whole tables inside the copied or cut block travel with a plain Paste.
        if cut_move {
            move_pasted_tables(cx, &before_wb, (clip.sheet, dest_sheet), (&src_sheet_name, &dest_name), (src, at), moved_tables)?;
        } else if what == What::All && !link && !transpose && !skip_blanks && op == "none" && clip.areas.is_empty() && skip_rows.is_empty() {
            copy_pasted_tables(cx, &before_wb, (&src_wb, clip.sheet), (src, at), dest_sheet, (tiles_r, tiles_c), (h, w))?;
        }
        // Merged areas inside the copied block travel with it.
        if matches!(what, What::All | What::Formats) {
            let merges: Vec<RangeRef> = src_sheet.merges.iter().filter(|m| src.contains_range(m)).copied().collect();
            // Every tile of a tiled paste gets its own copy of the merge. The tiles do not overlap,
            // so the destination's merges are cleared once, after every new one is known, instead
            // of once per tile (which would cost the square of the tile count).
            let mut placed: Vec<RangeRef> = Vec::new();
            for m in merges {
                let (r0, c0) = (i64::from(m.start.row - src.start.row), i64::from(m.start.col - src.start.col));
                let (r1, c1) = (i64::from(m.end.row - src.start.row), i64::from(m.end.col - src.start.col));
                let (dr0, dc0, dr1, dc1) = if transpose { (c0, r0, c1, r1) } else { (r0, c0, r1, c1) };
                for tr in 0..tiles_r {
                    for tc in 0..tiles_c {
                        let (tro, tco) = (i64::from(tr * h), i64::from(tc * w));
                        if let (Some(a), Some(b)) = (at.offset(tro + dr0, tco + dc0), at.offset(tro + dr1, tco + dc1)) {
                            let nm = RangeRef::new(a, b);
                            // A filter hides the tile's rows: they took no cells, so they take no merge.
                            if skip_rows.range(nm.start.row..=nm.end.row).next().is_none() {
                                placed.push(nm);
                            }
                        }
                    }
                }
            }
            if !placed.is_empty() {
                let mut touched: Vec<CellRef> = Vec::new();
                {
                    let sh = cx.sheet_mut(dest_sheet)?;
                    // A table can't hold merged cells (Excel removes the table on open): the
                    // cells are pasted there unmerged.
                    placed.retain(|nm| !sh.tables.iter().any(|t| t.range.intersects(nm)));
                    // The placed merges, looked up by position: comparing every existing merge or
                    // spill with every placed one would cost their product on a large tiled paste.
                    let index = MergeIndex::new(std::mem::take(&mut placed));
                    let mut checks = 0u64;
                    let mut removed: Option<CellRef> = None;
                    sh.merges.retain(|x| {
                        let keep = !index.any_intersecting(*x, &mut checks);
                        if !keep {
                            removed = Some(removed.map_or(x.end, |e| CellRef::new(e.row.max(x.end.row), e.col.max(x.end.col))));
                        }
                        keep
                    });
                    sh.merges.extend(index.rects.iter().copied());
                    // A merged cell blocks a dynamic array's spill, so an array whose spill the new
                    // merges cover is evaluated again (formatting a merge does the same). Without
                    // this the stale spilled values keep showing under the merge.
                    touched.extend(sh.spill_ranges.iter().filter(|(_, r)| index.any_intersecting(**r, &mut checks)).map(|(a, _)| *a));
                    // A replaced merge may have blocked a spill: as in Unmerge, the blocked formula
                    // anchors that could reach it are evaluated again.
                    if let Some(end) = removed {
                        let blocked = sh
                            .cells
                            .iter_range(RangeRef::new(CellRef::new(0, 0), end))
                            .filter(|(_, x)| (x.formula.is_some() || x.py.is_some()) && x.value == Value::Error(gridcraft_core::CellError::Spill));
                        touched.extend(blocked.map(|(c, _)| c));
                    }
                }
                // These cells are only evaluated again, not entered: they must not grow a table.
                // A cell the paste itself wrote stays an entry.
                if !touched.is_empty() {
                    let written: std::collections::HashSet<_> = cx.changed.iter().copied().collect();
                    for a in touched {
                        if !written.contains(&(dest_sheet, a)) {
                            cx.recalc_only.push((dest_sheet, a));
                        }
                        cx.touch(dest_sheet, a);
                    }
                }
            }
        }
        if let Some(live) = &live_source {
            move_cut_rules(cx, live, (src_index, dest_sheet), src, at)?;
            // References elsewhere to the moved block now point to its new place.
            let e = if dest_sheet == src_index {
                gridcraft_formula::adjust::Edit::Move { from: src, to_row: at.row, to_col: at.col }
            } else {
                gridcraft_formula::adjust::Edit::MoveToSheet { from: src, to_sheet: dest_name.clone(), to_row: at.row, to_col: at.col }
            };
            rewrite_all_formulas(&mut cx.wb, &src_sheet_name, &e)?;
            cx.structural = true;
        }
        let end = at.offset_clamped((tiles_r * h) as i64 - 1, (tiles_c * w) as i64 - 1);
        *cx.sel = crate::Selection { active: at, anchor: at, ranges: vec![RangeRef::new(at, end)] };
        Ok(())
    })?;
    // Formulas and validation from an untrusted file leave the destination untrusted; plain values,
    // formats (cell styles and merged areas, no conditional formats), column widths and notes
    // carry nothing active. A linked paste writes a formula into every cell whatever `what` says,
    // except for column widths and notes, which write no cells at all.
    let passive =
        matches!(what, What::ColumnWidths | What::Comments) || (!link && matches!(what, What::Formats | What::Values | What::ValuesAndNumberFormats));
    if !same_doc && !passive {
        let d = s.doc_mut()?;
        d.trust = d.trust.receive(clip.trust);
    }
    if cut_move {
        s.clipboard = None;
    }
    Ok(json!({"pasted": s.doc()?.selection.a1()}))
}

/// Most cells one Paste Link writes (it writes a formula into every cell of the copied area,
/// blank ones included).
const MAX_PASTE_LINK_CELLS: u64 = 1_048_576;
/// Most validation ranges one paste adds (a rule covering part of a small block tiled over a huge
/// selection makes one range per tile).
const MAX_PASTE_VALIDATION_RANGES: usize = 100_000;

/// How a validation paste lays the rules out: transposed or not, keeping the destination's rule under
/// blank source cells, and leaving the rows a filter hides as they are.
#[derive(Clone, Copy)]
struct PasteMode<'a> {
    transpose: bool,
    skip_blanks: bool,
    skip_rows: &'a std::collections::BTreeSet<u32>,
}

/// Merged areas a paste places, which never overlap one another, sorted by their top-left cell so
/// the ones that can meet a range are found by binary search instead of by a scan of them all.
struct MergeIndex {
    rects: Vec<RangeRef>,
    /// The tallest and widest placed merge: one starting further up or left can't reach a range.
    max_h: u32,
    max_w: u32,
}

impl MergeIndex {
    fn new(mut rects: Vec<RangeRef>) -> Self {
        rects.sort_unstable_by_key(|r| (r.start.row, r.start.col));
        let max_h = rects.iter().map(RangeRef::height).max().unwrap_or(1);
        let max_w = rects.iter().map(RangeRef::width).max().unwrap_or(1);
        MergeIndex { rects, max_h, max_w }
    }

    /// Whether a placed merge meets `x`. `checks` counts the merges compared with it.
    fn any_intersecting(&self, x: RangeRef, checks: &mut u64) -> bool {
        let rects = self.rects.as_slice();
        let lo_row = x.start.row.saturating_sub(self.max_h.saturating_sub(1));
        let lo_col = x.start.col.saturating_sub(self.max_w.saturating_sub(1));
        let mut i = rects.partition_point(|r| r.start.row < lo_row);
        while let Some(first) = rects.get(i)
            && first.start.row <= x.end.row
        {
            let row = first.start.row;
            let group = rects.get(i..).unwrap_or_default();
            let group = group.get(..group.partition_point(|r| r.start.row == row)).unwrap_or_default();
            let from = group.partition_point(|r| r.start.col < lo_col);
            for r in group.get(from..).unwrap_or_default().iter().take_while(|r| r.start.col <= x.end.col) {
                *checks += 1;
                if r.intersects(&x) {
                    return true;
                }
            }
            i += group.len().max(1);
        }
        false
    }
}

/// `range` less the rows in `skip`: the runs of rows between them, as ranges of its columns.
fn without_rows(range: RangeRef, skip: &std::collections::BTreeSet<u32>) -> Vec<RangeRef> {
    let mut out = Vec::new();
    let mut next = range.start.row;
    for &row in skip.range(range.start.row..=range.end.row) {
        if row > next {
            out.push(RangeRef::new(CellRef::new(next, range.start.col), CellRef::new(row - 1, range.end.col)));
        }
        next = row + 1;
    }
    if next <= range.end.row {
        out.push(RangeRef::new(CellRef::new(next, range.start.col), CellRef::new(range.end.row, range.end.col)));
    }
    out
}

/// Pasting validation works on ranges, as Excel stores it: the pasted rectangle is cut out of the
/// destination's rules (cells whose source had no rule end up with none), then each source rule
/// that covers part of the copied block `src` comes along as one rule over the translated parts.
/// `size` is one tile's (height, width) at the destination; `pasted` is all the tiles together.
fn paste_validations(
    cx: &mut crate::cmd::Ctx<'_>,
    src_sheet: &gridcraft_model::Sheet,
    src: RangeRef,
    dest_sheet: usize,
    pasted: RangeRef,
    mode: PasteMode<'_>,
) -> Result<()> {
    let PasteMode { transpose, skip_blanks, skip_rows } = mode;
    let (h, w) = if transpose { (src.width(), src.height()) } else { (src.height(), src.width()) };
    let (tiles_r, tiles_c) = (pasted.height() / h.max(1), pasted.width() / w.max(1));
    let mut rules = Vec::new();
    // Under Skip Blanks the destination keeps its rule below a blank source cell that has none, so
    // only the destination of cells that hold something (and of the rules) is cleared. Nothing is
    // collected when no destination rule is under the paste.
    let mut cleared: Vec<RangeRef> = Vec::new();
    let dest_rules =
        cx.wb.sheet(dest_sheet).is_some_and(|sh| sh.validations.iter().any(|dv| dv.ranges.iter().any(|r| r.intersection(&pasted).is_some())));
    if skip_blanks && dest_rules {
        let mut cells = Vec::new();
        for (sc, cell) in src_sheet.cells.iter_range(src) {
            if cell.formula.is_none() && cell.py.is_none() && src_sheet.value(sc).is_empty() {
                continue;
            }
            let (r, c) = (sc.row - src.start.row, sc.col - src.start.col);
            let (r, c) = if transpose { (c, r) } else { (r, c) };
            for tr in 0..tiles_r {
                for tc in 0..tiles_c {
                    if let Some(d) = pasted.start.offset(i64::from(tr * h + r), i64::from(tc * w + c))
                        && !skip_rows.contains(&d.row)
                    {
                        cells.push((d.row, d.col));
                    }
                }
            }
        }
        // Coalesce populated cells into horizontal runs, then join identical runs in adjacent
        // rows. The range limit applies to the cuts, not the number of populated cells.
        cells.sort_unstable();
        let mut runs: Vec<RangeRef> = Vec::new();
        let mut i = 0;
        while i < cells.len() {
            let (row, start_col) = cells[i];
            let mut end_col = start_col;
            i += 1;
            while i < cells.len() && cells[i].0 == row && cells[i].1 <= end_col.saturating_add(1) {
                end_col = end_col.max(cells[i].1);
                i += 1;
            }
            runs.push(RangeRef::new(CellRef::new(row, start_col), CellRef::new(row, end_col)));
        }
        let mut last_run_by_columns = std::collections::BTreeMap::<(u32, u32), usize>::new();
        for run in runs {
            let columns = (run.start.col, run.end.col);
            if let Some(&index) = last_run_by_columns.get(&columns)
                && cleared[index].end.row.saturating_add(1) == run.start.row
            {
                cleared[index].end.row = run.end.row;
            } else {
                let index = cleared.len();
                cleared.push(run);
                last_run_by_columns.insert(columns, index);
            }
        }
    }
    let mut total = 0usize;
    for dv in &src_sheet.validations {
        let parts: Vec<RangeRef> = dv.ranges.iter().filter_map(|r| r.intersection(&src)).collect();
        let Some(first) = dv.ranges.first().map(|r| r.start) else { continue };
        if parts.is_empty() {
            continue;
        }
        let mut ranges = Vec::new();
        if parts.contains(&src) {
            ranges.push(pasted);
        } else {
            total = total.saturating_add(parts.len().saturating_mul(tiles_r as usize).saturating_mul(tiles_c as usize));
            if total > MAX_PASTE_VALIDATION_RANGES {
                return Err(EngineError::Other("Too many separate validation areas to paste at once.".into()));
            }
            for tr in 0..tiles_r {
                for tc in 0..tiles_c {
                    let Some(origin) = pasted.start.offset(i64::from(tr * h), i64::from(tc * w)) else { continue };
                    for p in &parts {
                        let (r0, c0) = (p.start.row - src.start.row, p.start.col - src.start.col);
                        let (r1, c1) = (p.end.row - src.start.row, p.end.col - src.start.col);
                        let ((r0, c0), (r1, c1)) = if transpose { ((c0, r0), (c1, r1)) } else { ((r0, c0), (r1, c1)) };
                        let Some(a) = origin.offset(i64::from(r0), i64::from(c0)) else { continue };
                        let b = origin.offset_clamped(i64::from(r1), i64::from(c1));
                        ranges.push(RangeRef::new(a, b));
                    }
                }
            }
        }
        // The rows a filter hides keep what they have.
        let ranges: Vec<RangeRef> = ranges.into_iter().flat_map(|r| without_rows(r, skip_rows)).collect();
        let Some(anchor) = ranges.first().map(|r| r.start) else { continue };
        let mut rule = dv.clone();
        // Relative references move with the rule, as pasted formulas do: they are written for the
        // rule's first cell.
        rule.f1 = super::super::data::move_rule_formula(&dv.f1, first, anchor);
        rule.f2 = dv.f2.as_ref().map(|f| super::super::data::move_rule_formula(f, first, anchor));
        rule.ranges = ranges;
        rules.push(rule);
    }
    if cleared.len() > MAX_PASTE_VALIDATION_RANGES {
        return Err(EngineError::Other("Too many separate validation areas to paste at once.".into()));
    }
    let sh = cx.sheet_mut(dest_sheet)?;
    if skip_blanks {
        cleared.extend(rules.iter().flat_map(|r| r.ranges.iter().copied()));
        super::super::data::remove_validation_cells(&mut sh.validations, &cleared);
    } else {
        super::super::data::remove_validation_cells(&mut sh.validations, &without_rows(pasted, skip_rows));
    }
    sh.validations.extend(rules);
    Ok(())
}

/// A cut, or Move Columns, takes its cells' conditional formats and validation with it, from
/// sheet `from` to the block at `at` on sheet `to`, replacing the rules there. The moved parts'
/// formulas are handled as the moved cells' are: kept written for where their cells were (on
/// another sheet, with their references to it named), so the reference rewrite for the move
/// shifts those into the block once. `snapshot` is the source sheet before the block moved.
pub(crate) fn move_cut_rules(
    cx: &mut crate::cmd::Ctx,
    snapshot: &gridcraft_model::Sheet,
    (from, to): (usize, usize),
    src: RangeRef,
    at: CellRef,
) -> Result<()> {
    let mut cfs: Vec<gridcraft_model::CondFormat> = crate::cmd::data::moved_rule_parts(&snapshot.cond_formats, src, at);
    let mut dvs: Vec<gridcraft_model::Validation> = crate::cmd::data::moved_rule_parts(&snapshot.validations, src, at);
    if from != to {
        let name = |t: &mut String| {
            if let Ok(e) = gridcraft_formula::parse(t.trim_start_matches('=')) {
                let e = e.map(&mut |x| match x {
                    gridcraft_formula::Expr::Ref(mut r) if r.sheet == gridcraft_formula::SheetSel::Current => {
                        r.sheet = gridcraft_formula::SheetSel::Named(snapshot.name.clone());
                        gridcraft_formula::Expr::Ref(r)
                    }
                    other => other,
                });
                *t = format!("{}{}", if t.starts_with('=') { "=" } else { "" }, gridcraft_formula::print(&e));
            }
        };
        // Every formula, thresholds included: an unnamed reference would read the destination sheet.
        cfs.iter_mut().flat_map(|r| r.rule.formulas_mut()).for_each(name);
        dvs.iter_mut().flat_map(|r| r.formulas_mut()).for_each(name);
    }
    place_moved_rules(cx, (from, to), src, at, (cfs, dvs))
}

/// Takes the rules off the cells of `src` on sheet `from` and puts `parts` (the moved parts of
/// them, as [`move_cut_rules`] builds them) on the block at `at` on sheet `to`, in place of the
/// rules there.
pub(crate) fn place_moved_rules(
    cx: &mut crate::cmd::Ctx,
    (from, to): (usize, usize),
    src: RangeRef,
    at: CellRef,
    (cfs, dvs): (Vec<gridcraft_model::CondFormat>, Vec<gridcraft_model::Validation>),
) -> Result<()> {
    let source = cx.sheet_mut(from)?;
    crate::cmd::data::remove_rule_cells(&mut source.cond_formats, &[src]);
    crate::cmd::data::remove_rule_cells(&mut source.validations, &[src]);
    let block = RangeRef::new(at, at.offset_clamped(i64::from(src.height()) - 1, i64::from(src.width()) - 1));
    let dest = cx.sheet_mut(to)?;
    crate::cmd::data::remove_rule_cells(&mut dest.cond_formats, &[block]);
    crate::cmd::data::remove_rule_cells(&mut dest.validations, &[block]);
    dest.cond_formats.extend(cfs);
    dest.validations.extend(dvs);
    Ok(())
}

/// Applies a reference adjustment to every reference the workbook holds
/// ([`Workbook::rewrite_references`]) and its Python cells, and moves the legacy array ranges
/// on `target`.
///
/// [`Workbook::rewrite_references`]: gridcraft_model::Workbook::rewrite_references
pub(crate) fn rewrite_all_formulas(wb: &mut gridcraft_model::Workbook, target: &str, e: &gridcraft_formula::adjust::Edit) -> Result<()> {
    rewrite_all_formulas_many(wb, target, std::slice::from_ref(e))
}

/// [`rewrite_all_formulas`] for several edits applied in order, visiting each formula once.
pub(crate) fn rewrite_all_formulas_many(wb: &mut gridcraft_model::Workbook, target: &str, edits: &[gridcraft_formula::adjust::Edit]) -> Result<()> {
    use gridcraft_formula::adjust::Edit;
    let adjust_all =
        |host: &str, expr: gridcraft_formula::Expr| edits.iter().fold(expr, |expr, e| gridcraft_formula::adjust::adjust(expr, host, target, e));
    wb.rewrite_references(&|host, expr| adjust_all(host.name, expr));
    // Rows and columns inserted or deleted on the target sheet move its legacy array ranges too
    // (a cut moves its arrays itself).
    let moves_arrays = |e: &&Edit| matches!(e, Edit::Insert { .. } | Edit::Delete { .. } | Edit::InsertCells { .. } | Edit::DeleteCells { .. });
    if edits.iter().any(|e| moves_arrays(&e))
        && let Some(si) = wb.sheet_index(target)
        && let Some(sheet) = wb.sheet_mut(si)
    {
        let arrays: Vec<(CellRef, std::sync::Arc<Formula>)> =
            sheet.cells.iter().filter_map(|(c, cell)| cell.formula.clone().filter(|f| f.array.is_some()).map(|f| (c, f))).collect();
        for (c, f) in arrays {
            let array = edits.iter().filter(moves_arrays).fold(f.array, |a, e| a.and_then(|a| crate::cmd::sheet::map_range(a, e)));
            if array != f.array
                && let Some(cell) = sheet.cells.get_mut(c)
            {
                cell.formula = Some(std::sync::Arc::new(Formula { array, ..(*f).clone() }));
            }
        }
    }
    rewrite_python_refs(wb, &adjust_all)
}

/// Rewrites the `xl("…")` literals in every Python cell with `f`, which maps a reference held on
/// sheet `host` to its new form. Every reference-moving edit (insert and delete of lines or cells,
/// cut-move, sheet rename and delete) runs it, as it adjusts formulas. A literal is only replaced
/// when the reference it names changed, and text that doesn't parse is kept. A cell's cached
/// result is kept while its references still name the same data (a rename, a move); a reference
/// the edit deleted (`#REF!`), or one that grew or shrank (rows or columns inserted or deleted
/// inside it), leaves the result stale, so the cell is new code (`#BLOCKED!`) and the
/// recalculation removes its spill. A rewrite that would
/// make a cell's code longer than one cell holds (a longer sheet name, `Z1` becoming `AA1`) refuses
/// the whole edit, which then changes nothing: see [`check_python_fits`].
pub(crate) fn rewrite_python_refs(
    wb: &mut gridcraft_model::Workbook,
    f: &impl Fn(&str, gridcraft_formula::Expr) -> gridcraft_formula::Expr,
) -> Result<()> {
    for si in 0..wb.sheets.len() {
        let Some(sh) = wb.sheets.get(si) else { continue };
        let host = sh.name.clone();
        let mut new_code: Vec<(CellRef, String, bool)> = Vec::new();
        for (c, cell) in sh.cells.iter() {
            let Some(py) = &cell.py else { continue };
            let mut lost = false;
            let changed = gridcraft_model::python::rewrite_xl(&py.code, |reference| {
                let expr = gridcraft_formula::parse(reference).ok()?;
                let before = gridcraft_formula::print(&expr);
                let after = gridcraft_formula::print(&f(&host, expr));
                lost |= (after.contains("#REF!") && !before.contains("#REF!")) || area_shape(&before) != area_shape(&after);
                (after != before).then_some(after)
            });
            if let Some(code) = changed {
                check_python_fits(&gridcraft_model::PyCode { code: code.clone(), object: py.object, ..Default::default() }, &host, c)?;
                new_code.push((c, code, lost));
            }
        }
        if new_code.is_empty() {
            continue;
        }
        let Some(sh) = wb.sheet_mut(si) else { continue };
        for (c, code, lost) in new_code {
            if let Some(cell) = sh.cells.get_mut(c)
                && let Some(py) = cell.py.as_mut()
            {
                let py = std::sync::Arc::make_mut(py);
                py.code = code;
                if lost {
                    py.output = None;
                    cell.value = Value::Error(gridcraft_core::CellError::Blocked);
                }
            }
        }
    }
    Ok(())
}

/// The rows and columns a printed reference covers (`A1:B3`, `Sheet2!$A$1`, `C:E`), or `None`
/// for any other form (a name, an error).
fn area_shape(reference: &str) -> Option<(u32, u32)> {
    let r = RangeRef::parse(reference.rsplit('!').next()?)?;
    Some((r.height(), r.width()))
}

/// Refuses Python code an edit has made longer than one cell holds: the limit `python.set`
/// enforces and opening a file applies (code over it is dropped to its value on open). The edit
/// is refused rather than made, so no code is lost and none keeps a reference the edit moved.
pub(crate) fn check_python_fits(py: &gridcraft_model::PyCode, sheet: &str, at: CellRef) -> Result<()> {
    if py.fits() {
        return Ok(());
    }
    Err(EngineError::Other(format!(
        "The edit would make the Python code in {}!{} longer than Excel's {}-character formula limit, so nothing was changed. Shorten the code first.",
        gridcraft_formula::quote_sheet(sheet),
        at.a1(),
        gridcraft_model::python::MAX_FORMULA_CHARS
    )))
}

fn collect_legacy_array_ranges(sh: &gridcraft_model::Sheet) -> Vec<RangeRef> {
    sh.cells.iter().filter_map(|(_, x)| x.formula.as_ref().and_then(|f| f.array).filter(|a| !a.is_single())).collect()
}

fn check_formula_len(text: &str) -> Result<()> {
    let body = text.strip_prefix('=').unwrap_or(text);
    if body.len() > gridcraft_formula::MAX_FORMULA_LEN && body.chars().count() > gridcraft_formula::MAX_FORMULA_LEN {
        return Err(EngineError::Other(format!("Formula is longer than {} characters.", gridcraft_formula::MAX_FORMULA_LEN)));
    }
    Ok(())
}

fn rebind_table_name(e: gridcraft_formula::Expr, old: &str, new: &str, shadowed: bool) -> gridcraft_formula::Expr {
    if old.eq_ignore_ascii_case(new) {
        return e;
    }
    let mut bound = Vec::new();
    crate::cmd::insert::table::map_scoped(e, &mut bound, &mut |x, bound| match x {
        gridcraft_formula::Expr::Struct(mut st) if st.table.eq_ignore_ascii_case(old) => {
            st.table = new.to_string();
            gridcraft_formula::Expr::Struct(st)
        }
        gridcraft_formula::Expr::Name(n) if !shadowed && n.eq_ignore_ascii_case(old) && !bound.iter().any(|b| b.eq_ignore_ascii_case(old)) => {
            if bound.iter().any(|b| b.eq_ignore_ascii_case(new)) {
                gridcraft_formula::Expr::Struct(gridcraft_formula::StructRef {
                    table: new.to_string(),
                    specifiers: vec![gridcraft_formula::StructItem::Data],
                    col_start: None,
                    col_end: None,
                })
            } else {
                gridcraft_formula::Expr::Name(new.to_string())
            }
        }
        other => other,
    })
}

fn rebind_copied_table_cell_formulas(sh: &mut gridcraft_model::Sheet, range: RangeRef, old: &str, new: &str, shadowed: bool) -> Result<()> {
    if old.eq_ignore_ascii_case(new) {
        return Ok(());
    }
    let coords: Vec<CellRef> = sh.cells.iter_range(range).filter(|(_, x)| x.formula.is_some()).map(|(c, _)| c).collect();
    for c in coords {
        if let Some(cell) = sh.cells.get_mut(c)
            && let Some(f) = &cell.formula
            && let Some(expr) = f.expr()
        {
            let mut next = Formula::from_expr(rebind_table_name(expr, old, new, shadowed));
            if next.text != f.text {
                check_formula_len(&next.text)?;
                next.array = f.array;
                next.dynamic = f.dynamic;
                cell.formula = Some(std::sync::Arc::new(next));
            }
        }
    }
    Ok(())
}

fn relocate_table_formula(text: &str, transform: impl FnOnce(gridcraft_formula::Expr) -> gridcraft_formula::Expr) -> Result<String> {
    let has_eq = text.starts_with('=');
    let Ok(expr) = gridcraft_formula::parse(text) else { return Ok(text.to_string()) };
    let out = gridcraft_formula::print(&transform(expr));
    check_formula_len(&out)?;
    Ok(if has_eq { format!("={out}") } else { out })
}

fn relocate_table_column_formulas(
    t: &mut gridcraft_model::Table,
    mut transform: impl FnMut(gridcraft_formula::Expr) -> gridcraft_formula::Expr,
) -> Result<()> {
    for col in &mut t.columns {
        if let Some(f) = col.formula.as_deref()
            && !f.is_empty()
        {
            col.formula = Some(relocate_table_formula(f, &mut transform)?);
        }
        if col.totals == gridcraft_model::TotalsFn::Custom
            && let Some(f) = col.totals_label.as_deref()
            && !f.is_empty()
        {
            col.totals_label = Some(relocate_table_formula(f, &mut transform)?);
        }
    }
    Ok(())
}

struct MovedTable {
    table: gridcraft_model::Table,
    hosted_autofilter: Option<gridcraft_model::AutoFilter>,
    filter_hidden_rows: Vec<u32>,
}

fn move_pasted_tables(
    cx: &mut crate::cmd::Ctx<'_>,
    before_wb: &gridcraft_model::Workbook,
    (src_sheet, dest_sheet): (usize, usize),
    (src_sheet_name, dest_name): (&str, &str),
    (src, at): (RangeRef, CellRef),
    moved_tables: Vec<MovedTable>,
) -> Result<()> {
    if moved_tables.is_empty() {
        return Ok(());
    }
    // Setting `cx.structural = true` below bypasses commit's array check; enforce it for the cell
    // writes already made in this edit.
    crate::cmd::check_arrays(before_wb, &cx.wb)?;
    let legacy_arrays = cx.wb.sheet(dest_sheet).map(collect_legacy_array_ranges).unwrap_or_default();
    let dr = at.row as i64 - src.start.row as i64;
    let dc = at.col as i64 - src.start.col as i64;
    let move_edit = if dest_sheet == src_sheet {
        gridcraft_formula::adjust::Edit::Move { from: src, to_row: at.row, to_col: at.col }
    } else {
        gridcraft_formula::adjust::Edit::MoveToSheet { from: src, to_sheet: dest_name.to_string(), to_row: at.row, to_col: at.col }
    };
    let mut stale_source_rows: Vec<u32> = Vec::new();
    let mut moved_autofilter: Option<gridcraft_model::AutoFilter> = None;
    for mt in moved_tables {
        let mut t = mt.table;
        let Some(a) = t.range.start.offset(dr, dc) else { continue };
        let Some(b) = t.range.end.offset(dr, dc) else { continue };
        let dest_range = RangeRef::new(a, b);
        if cx.wb.sheet(dest_sheet).is_some_and(|sh| sh.tables.iter().any(|existing| existing.range.intersects(&dest_range))) {
            return Err(EngineError::Other("A table can't overlap another table.".into()));
        }
        if legacy_arrays.iter().any(|a| a.intersects(&dest_range)) {
            return Err(EngineError::Other("Multi-cell array formulas aren't allowed in tables.".into()));
        }
        relocate_table_column_formulas(&mut t, |e| {
            let e = if dest_sheet != src_sheet {
                e.map(&mut |x| match x {
                    gridcraft_formula::Expr::Ref(mut r) if r.sheet == gridcraft_formula::SheetSel::Current => {
                        r.sheet = gridcraft_formula::SheetSel::Named(src_sheet_name.to_string());
                        gridcraft_formula::Expr::Ref(r)
                    }
                    other => other,
                })
            } else {
                e
            };
            gridcraft_formula::adjust::adjust(e, dest_name, src_sheet_name, &move_edit)
        })?;
        t.range = dest_range;
        if dest_sheet != src_sheet || dr != 0 {
            t.filter.clear();
            stale_source_rows.extend(mt.filter_hidden_rows);
        } else if let Some(mut af) = mt.hosted_autofilter
            && let (Some(fa), Some(fb)) = (af.range.start.offset(dr, dc), af.range.end.offset(dr, dc))
        {
            af.range = RangeRef::new(fa, fb);
            moved_autofilter = Some(af);
        }
        crate::cmd::data::clear_overlapping_autofilter(&mut cx.wb, dest_sheet, dest_range);
        let sh = cx.sheet_mut(dest_sheet)?;
        sh.merges.retain(|m| !m.intersects(&dest_range));
        sh.tables.push(t);
        cx.structural = true;
    }
    if !stale_source_rows.is_empty() {
        stale_source_rows.sort_unstable();
        stale_source_rows.dedup();
        crate::cmd::data::restore_filter_rows(&mut cx.wb, src_sheet, &stale_source_rows);
    }
    if let Some(af) = moved_autofilter
        && let Some(sh) = cx.wb.sheet_mut(dest_sheet)
        && sh.autofilter.is_none()
    {
        sh.autofilter = Some(af);
    }
    Ok(())
}

fn copy_pasted_tables(
    cx: &mut crate::cmd::Ctx<'_>,
    before_wb: &gridcraft_model::Workbook,
    (src_wb, src_sheet_idx): (&gridcraft_model::Workbook, usize),
    (src, at): (RangeRef, CellRef),
    dest_sheet: usize,
    (tiles_r, tiles_c): (u32, u32),
    (h, w): (u32, u32),
) -> Result<()> {
    let Some(src_sheet) = src_wb.sheet(src_sheet_idx) else { return Ok(()) };
    let src_tables: Vec<&gridcraft_model::Table> = src_sheet.tables.iter().filter(|t| src.contains_range(&t.range)).collect();
    if src_tables.is_empty() {
        return Ok(());
    }
    // Setting `cx.structural = true` below bypasses commit's array check; enforce it for the cell
    // writes already made in this edit.
    crate::cmd::check_arrays(before_wb, &cx.wb)?;
    let legacy_arrays = cx.wb.sheet(dest_sheet).map(collect_legacy_array_ranges).unwrap_or_default();
    let mut names = TableNameAllocator::new(&cx.wb);
    for tr in 0..tiles_r {
        for tc in 0..tiles_c {
            for t in &src_tables {
                let off_r = t.range.start.row - src.start.row;
                let off_c = t.range.start.col - src.start.col;
                let Some(a) = at.offset(i64::from(tr * h + off_r), i64::from(tc * w + off_c)) else { continue };
                let Some(b) = a.offset(i64::from(t.range.height()) - 1, i64::from(t.range.width()) - 1) else { continue };
                let dest_range = RangeRef::new(a, b);
                if cx.wb.sheet(dest_sheet).is_some_and(|sh| sh.tables.iter().any(|existing| existing.range.intersects(&dest_range))) {
                    continue;
                }
                if legacy_arrays.iter().any(|a| a.intersects(&dest_range)) {
                    return Err(EngineError::Other("Multi-cell array formulas aren't allowed in tables.".into()));
                }
                let id = cx.wb.next_object_id();
                let name = names.allocate(&t.name);
                let shadowed = src_wb.name(&t.name, src_sheet_idx).is_some();
                let mut copy = (*t).clone();
                copy.id = id;
                copy.name = name;
                let dr = dest_range.start.row as i64 - t.range.start.row as i64;
                let dc = dest_range.start.col as i64 - t.range.start.col as i64;
                let new_name = copy.name.clone();
                relocate_table_column_formulas(&mut copy, |e| {
                    rebind_table_name(gridcraft_formula::adjust::shift_relative(e, dr, dc), &t.name, &new_name, shadowed)
                })?;
                for col in &mut copy.columns {
                    col.xml = None;
                    col.unique_name = None;
                    col.query_field_id = None;
                }
                copy.range = dest_range;
                copy.filter.clear();
                copy.table_type = None;
                copy.connection_id = None;
                copy.query_table = None;
                crate::cmd::data::clear_overlapping_autofilter(&mut cx.wb, dest_sheet, dest_range);
                let sh = cx.sheet_mut(dest_sheet)?;
                rebind_copied_table_cell_formulas(sh, dest_range, &t.name, &new_name, shadowed)?;
                sh.merges.retain(|m| !m.intersects(&dest_range));
                sh.tables.push(copy);
                cx.structural = true;
            }
        }
    }
    Ok(())
}

/// Allocates unique, valid, length-bounded table names across all tiles of a single paste without
/// re-scanning the workbook on every clone.
struct TableNameAllocator {
    taken: std::collections::HashSet<String>,
    next_suffix: std::collections::HashMap<String, u32>,
}

impl TableNameAllocator {
    fn new(wb: &gridcraft_model::Workbook) -> Self {
        let mut taken = std::collections::HashSet::new();
        for sh in &wb.sheets {
            for t in &sh.tables {
                taken.insert(t.name.to_ascii_lowercase());
            }
        }
        for n in &wb.names {
            taken.insert(n.name.to_ascii_lowercase());
        }
        Self { taken, next_suffix: std::collections::HashMap::new() }
    }

    fn allocate(&mut self, base: &str) -> String {
        if !base.is_empty() && crate::cmd::insert::table::valid_table_name(base) && self.taken.insert(base.to_ascii_lowercase()) {
            return base.to_string();
        }
        let stem = base.trim_end_matches(|c: char| c.is_ascii_digit());
        let (raw_prefix, default_start) = if stem.is_empty() || !crate::cmd::insert::table::valid_table_name(stem) {
            ("Table", 1u32)
        } else if stem.len() < base.len() {
            (stem, 1u32)
        } else {
            (stem, 2u32)
        };
        let probe = format!("{raw_prefix}{default_start}");
        let prefix =
            if CellRef::parse(&probe).is_some() || crate::cmd::formulas::is_r1c1(&probe) { format!("{raw_prefix}_") } else { raw_prefix.to_string() };
        let key = prefix.to_ascii_lowercase();
        let mut n = self.next_suffix.get(&key).copied().unwrap_or(default_start);
        loop {
            let suffix = n.to_string();
            let max_prefix = 255usize.saturating_sub(suffix.len());
            let mut cand: String = prefix.chars().take(max_prefix).collect();
            cand.push_str(&suffix);
            n = n.saturating_add(1);
            if crate::cmd::insert::table::valid_table_name(&cand) && self.taken.insert(cand.to_ascii_lowercase()) {
                self.next_suffix.insert(key, n);
                return cand;
            }
        }
    }
}

#[cfg(test)]
mod merge_index_tests {
    use super::*;

    fn rows_of(col: u32, n: u32) -> Vec<RangeRef> {
        (0..n).map(|r| RangeRef::new(CellRef::new(r, col), CellRef::new(r, col + 1))).collect()
    }

    /// A second tiled paste of 100,000 one-row merges, beside and then over the first, compares
    /// each existing merge with a handful of placed ones, not with all 100,000.
    #[test]
    fn successive_tiled_pastes_check_a_bounded_number_of_candidates() {
        let n = 100_000;
        let existing = rows_of(3, n);
        for (col, hits) in [(6, 0), (3, n as usize)] {
            let index = MergeIndex::new(rows_of(col, n));
            let mut checks = 0u64;
            let met = existing.iter().filter(|x| index.any_intersecting(**x, &mut checks)).count();
            assert_eq!(met, hits);
            assert!(checks <= 2 * u64::from(n), "{checks} candidate checks for {n} merges");
        }
    }

    #[test]
    fn finds_a_merge_that_starts_above_or_left_of_the_range() {
        let index =
            MergeIndex::new(vec![RangeRef::new(CellRef::new(0, 0), CellRef::new(4, 4)), RangeRef::new(CellRef::new(10, 10), CellRef::new(10, 10))]);
        let mut checks = 0;
        assert!(index.any_intersecting(RangeRef::new(CellRef::new(4, 4), CellRef::new(6, 6)), &mut checks));
        assert!(!index.any_intersecting(RangeRef::new(CellRef::new(5, 0), CellRef::new(9, 9)), &mut checks));
        assert!(index.any_intersecting(RangeRef::new(CellRef::new(0, 9), CellRef::new(20, 10)), &mut checks));
    }
}
