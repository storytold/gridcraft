use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::{Area, BinOp, Ev, Expr, Reference, SheetSel, UnOp, Value, Workbook, may_be_cut};
use gridcraft_core::{CellRef, MAX_COLS, MAX_ROWS, RangeRef};

/// SUMIF and AVERAGEIF with a sum range: Excel sizes the sum range like the criteria range.
pub(super) fn resizes_sum_range(name: &str, args: usize) -> bool {
    args == 3 && matches!(name, "SUMIF" | "AVERAGEIF")
}

/// Height and width of a single-area reference or an array argument.
pub(super) fn ev_shape(ev: &Ev) -> Option<(u32, u32)> {
    match ev {
        Ev::R(areas) => match areas.as_slice() {
            [a] => Some((a.range.height(), a.range.width())),
            _ => None,
        },
        Ev::V(Value::Array(a)) => Some((u32::try_from(a.rows).unwrap_or(u32::MAX), u32::try_from(a.cols).unwrap_or(u32::MAX))),
        Ev::V(_) => Some((1, 1)),
        Ev::L(_) => None,
    }
}

/// The range SUMIF/AVERAGEIF add up: from the sum range's top-left cell, as many rows and columns
/// as the criteria range (`height` × `width`), cut off at the sheet's edge.
pub fn resized_sum_range(sum: RangeRef, height: u32, width: u32) -> RangeRef {
    let row = sum.start.row.saturating_add(height.saturating_sub(1)).min(MAX_ROWS - 1);
    let col = sum.start.col.saturating_add(width.saturating_sub(1)).min(MAX_COLS - 1);
    RangeRef::new(sum.start, CellRef::new(row, col))
}

/// Collects the static references of an expression with their sheets resolved; `dynamic` is
/// set when the formula uses INDIRECT/OFFSET/tables (or a name that can't be resolved now) whose
/// targets can change between recalcs.
///
/// Defined names are resolved here, not treated as dynamic: a name holding a range contributes
/// that range, a name holding a LAMBDA contributes the references inside its body (its
/// parameters, and LET variables, are bound names, not lookups), names referring to names follow
/// the chain to a bounded depth. A column of cells calling one LAMBDA name is then an ordinary
/// static dependency, re-evaluated when its inputs change and only then. Changing a name's
/// definition is a structural edit (full rebuild), and the engine re-resolves the readers of the
/// hidden names its commands rewrite without one, in manual mode too (their values then wait for
/// the next calculation, their precedents don't), so the graph follows the definitions. Names with
/// relative references (evaluated relative to the using cell), unknown names, unparsable names,
/// sheet-scoped names used from another sheet, cycles between names and chains deeper than the
/// bound stay dynamic. A LAMBDA name calling itself is not a cycle here: the call reads what its
/// body reads. The evaluator reads a definition in a LET and LAMBDA scope of its own
/// (`Evaluator::name` in `eval.rs`), so a name the definition doesn't bind is the defined name of
/// that spelling whatever the caller binds, and a name's areas don't depend on its caller.
///
/// The cases that stay dynamic, in one list (docs/target-app-parity.md points here):
/// - INDIRECT, OFFSET and the volatile functions (`call_reads`), in a formula or a name;
/// - tables (structured references, and a name that is not defined, as a table name is);
/// - names with relative references, and unparsable names;
/// - a sheet prefix naming no sheet, and a sheet-scoped name used from another sheet;
/// - cycles between names, and chains deeper than [`NAME_DEPTH`];
/// - a name given to SUMIF or AVERAGEIF as a range (the sum range is sized from the criteria
///   range, known statically only for plain references);
/// - a spill reference (`A1#`) in an operand of the range operator, directly or through a name;
/// - a LET variable, LAMBDA parameter or recursive self-call in an operand of the range operator;
/// - a database function, in a formula or in a name's definition (its computed criteria read
///   cells shifted from the criteria cells' references, see `computed_criterion`);
/// - GETPIVOTDATA given anything but a plain reference into a report, on a report whose index
///   isn't built yet, and in a name's definition (`call_reads`);
/// - a formula that holds a name, a LET variable, a LAMBDA parameter or a call to a function not
///   built in, and whose areas (its references, the boxes of its range operands, the areas of the
///   names it reads) include one the evaluator may cut to the sheet's used range ([`may_be_cut`]:
///   whole columns or rows, or a block over 16,384 cells running to the sheet's edge, or over
///   1,048,576 cells): what the cut array holds (its shape, its blanks) depends on cells outside the
///   area, which the graph has no edge for. A formula holding such an area and no name is static
///   (`=ROWS(A:A+0)` misses the used range growing). This follows `read_range` and `trim_lines`;
///   TRIMRANGE cuts every reference by its own rule: its result depends only on the cells inside
///   the area while the part of the area inside the used range holds at most `MAX_CELLS` cells,
///   and past that it is `#NUM!`, which cells outside the area bring about by growing the used
///   range. Such an area holds over 1,048,576 cells, so [`may_be_cut`] counts it as well;
/// - a formula that holds a name, a LET variable, a LAMBDA parameter or a call to a function not
///   built in, and calls SUBTOTAL or AGGREGATE, itself or in a definition it reads: these two
///   charge the sizes left after cutting each reference argument to the used range against a budget
///   of `MAX_CELLS` cells per call, so past it their result depends on cells no reference names.
///   Arguments can repeat (a name, a LET variable, a recursive LAMBDA's union), so the walk does not
///   try to bound them. With plain references only, such a call is static, and past the budget it
///   can miss a change;
/// - while the workbook's iterative calculation is on, a formula that holds a name, a LET variable,
///   a LAMBDA parameter or a call to a function not built in, as every such formula was before names
///   were resolved: a loop through such a formula, or fed by one, then moves at every calculation.
///   [`crate::Calc`] remembers the setting its graph was built for and builds it again when the
///   workbook's setting differs;
/// - past the graph build's bounds: [`MAX_PRECEDENT_NODES`], [`MAX_NAME_AREAS`],
///   [`MAX_BUILD_NAME_AREAS`] and [`MAX_BUILD_NAME_TEXT`].
///
/// These bounds share one rule: each counts what a graph build visits, resolves, keeps or copies
/// before doing it, and past one the formula is dynamic.
///
/// Resolves names through a fresh [`NameCache`]; a graph build resolving many formulas shares one
/// through [`precedents_with`].
pub fn precedents(wb: &Workbook, sheet: usize, e: &Expr) -> (Vec<Area>, bool) {
    precedents_with(wb, sheet, e, &mut NameCache::default())
}

/// [`precedents`] with the defined names resolved through `names`, shared across the formulas of
/// one graph build.
pub fn precedents_with(wb: &Workbook, sheet: usize, e: &Expr, names: &mut NameCache) -> (Vec<Area>, bool) {
    // Room for the formula's list and a few nested ones (a range's operands, a name's
    // definition), without growing.
    let mut taken = Vec::with_capacity(4);
    taken.push(Taken::default());
    let mut walk = Walk {
        wb,
        names,
        nodes: 0,
        from_names: 0,
        overflowed: false,
        taken,
        database: false,
        spill: false,
        names_met: false,
        budgeted: false,
        bound_only: HashMap::new(),
    };
    let (mut out, mut dynamic) = walk.collect(sheet, e, 0);
    // A database function's computed criteria read cells no reference names (see
    // `computed_criterion`): a formula calling one is dynamic.
    dynamic |= walk.database;
    // Dynamic by the SUBTOTAL and AGGREGATE rule in the list on `precedents`.
    dynamic |= walk.names_met && walk.budgeted;
    // Dynamic by the iterative calculation rule in the list on `precedents`.
    dynamic |= walk.names_met && wb.calc.iterative;
    // Each area once: a formula mentioning a name or a range k times depends on it once.
    remove_repeats(&mut out);
    // Dynamic by the rule in the list on `precedents` for an area the evaluator may cut. The
    // formula's list holds its references, the boxes of its range operands (each covering the
    // references and names' areas inside it, and cut where one of them is: a box only grows) and
    // the areas of the names it reads, those of the names their definitions read included. A name
    // whose areas the walk drops (past a bound) is dynamic, and so is the formula reading it. This
    // is the one place the rule is applied.
    if walk.names_met && !dynamic {
        dynamic = out.iter().any(|a| may_be_cut(&a.range));
    }
    (out, dynamic)
}

/// The references `e` writes, in reading order, with their sheets resolved: each reference where it
/// stands, and after the references inside a range operation (`D4:INDEX(A1:A4,4)`) one box per
/// sheet around them, the cells the operation may span. What a call reads beyond its arguments
/// comes ahead of them, as [`precedents`] collects it (SUMIF's resized sum range, the report
/// GETPIVOTDATA reads). Names and LET variables give nothing here; [`precedents`] has those. Trace
/// Error scans these first, so the cell it finds doesn't depend on how the graph orders or merges a
/// formula's areas. Past [`MAX_PRECEDENT_NODES`] nodes, the rest of `e` gives nothing.
pub fn references_in_order(wb: &Workbook, sheet: usize, e: &Expr) -> Vec<Area> {
    enum Step<'e> {
        Visit(&'e Expr),
        /// The innermost range operation open is done.
        Close,
    }
    let mut out = Vec::new();
    let mut sheets = SheetLookup::default();
    // The boxes of each range operation being visited, innermost last. Each area grows the
    // innermost; a range closing adds its boxes to `out` and grows the enclosing range's with them,
    // which gives the boxes of all its areas, inner boxes included, without passing over them again.
    let mut ranges: Vec<Boxes> = Vec::new();
    let mut pending = vec![Step::Visit(e)];
    let mut nodes = 0usize;
    while let Some(step) = pending.pop() {
        let x = match step {
            Step::Visit(x) => x,
            Step::Close => {
                let boxes = ranges.pop().map(|b| b.list).unwrap_or_default();
                if let Some(outer) = ranges.last_mut() {
                    for &area in &boxes {
                        outer.add(area);
                    }
                }
                out.extend(boxes);
                continue;
            }
        };
        nodes = nodes.saturating_add(1);
        if nodes > MAX_PRECEDENT_NODES {
            break;
        }
        let before = out.len();
        // Children are pushed in reverse so they pop left to right.
        match x {
            Expr::Ref(r) => {
                let mut ctx = SheetCtx { wb, sheets: &mut sheets, sheet };
                push_area(&mut ctx, Collected { list: &mut out, distinct: None }, r, r.range(), usize::MAX);
            }
            Expr::Binary(BinOp::Range, a, b) => {
                ranges.push(Boxes::default());
                pending.push(Step::Close);
                pending.push(Step::Visit(b));
                pending.push(Step::Visit(a));
            }
            Expr::Binary(_, a, b) => {
                pending.push(Step::Visit(b));
                pending.push(Step::Visit(a));
            }
            Expr::Unary(_, y) | Expr::Paren(y) => pending.push(Step::Visit(y)),
            Expr::Array(rows) => pending.extend(rows.iter().flatten().rev().map(Step::Visit)),
            Expr::Call(n, args) => {
                // What the call reads in place of what is written, ahead of its arguments, as the
                // graph walk has it (`visit_call`): SUMIF's and AVERAGEIF's sum range resized to the
                // criteria range, GETPIVOTDATA's report.
                let mut ctx = SheetCtx { wb, sheets: &mut sheets, sheet };
                call_reads(&mut ctx, n, args, false, Collected { list: &mut out, distinct: None }, &mut false);
                pending.extend(args.iter().rev().map(Step::Visit));
            }
            Expr::Invoke(callee, args) => {
                pending.extend(args.iter().rev().map(Step::Visit));
                pending.push(Step::Visit(callee));
            }
            Expr::Name(_) | Expr::Struct(_) | Expr::Number(_) | Expr::Text(_) | Expr::Bool(_) | Expr::Error(_) | Expr::Missing => {}
        }
        if let (Some(innermost), Some(added)) = (ranges.last_mut(), out.get(before..)) {
            for &area in added {
                innermost.add(area);
            }
        }
    }
    out
}

/// Lists of up to this many areas, or boxes, are searched by comparison rather than through a set
/// or an index: most formulas hold a handful of areas, and a set costs an allocation and a hash per
/// area. A speed switch, not a limit: the result is the same either way.
pub(crate) const SCANNED_UP_TO: usize = 16;

/// Removes the repeats from `list`, keeping the first of each area in order.
fn remove_repeats(list: &mut Vec<Area>) {
    if list.len() <= SCANNED_UP_TO {
        // Each area is compared with those kept before it, which move to the front.
        let mut kept = 0;
        for i in 0..list.len() {
            let Some(&area) = list.get(i) else { break };
            if !list.get(..kept).is_some_and(|before| before.contains(&area)) {
                if let Some(slot) = list.get_mut(kept) {
                    *slot = area;
                }
                kept += 1;
            }
        }
        list.truncate(kept);
        return;
    }
    let mut distinct: HashSet<Area, std::hash::BuildHasherDefault<crate::recalc::FxHasher>> =
        HashSet::with_capacity_and_hasher(list.len(), Default::default());
    list.retain(|a| distinct.insert(*a));
}

/// Names referring to names are followed this many levels before the formula is called dynamic.
/// The level has no recorded basis: it is not derived from an Excel limit or measured. A deeper
/// chain is dynamic (rule 1 on `Walk`).
pub(crate) const NAME_DEPTH: usize = 8;

/// Most expression nodes one precedent walk visits, before giving up and marking the formula
/// dynamic. Every node of the formula counts one, and so does every node of the name definitions the
/// walk resolves (a name the cache already holds costs nothing), except an inner link of a chain of one
/// shape, which counts with the chain's outermost node: a parenthesis directly inside a parenthesis,
/// a `%` directly on a `%`, an operator other than a range as the left operand of another, a range as
/// the left operand of a range, and an invoked result invoked again. The walk's explicit stack holds
/// at most the children of the nodes visited, plus two steps for each, so its memory grows
/// linearly with the tree; an inner link is not counted, so on a long chain built in code, rather
/// than parsed, the stack can hold more steps than this bound. The same flag (`link` on
/// [`Step::Visit`]) decides that a chain of ranges shares one box list, so a change to this
/// counting rule must not change that. The number was set by the fix for #2183, a round figure
/// with no recorded basis or measurement, but what it bounds has changed: that count took every
/// node of the formula, and this one skips the inner links of chains of one shape and adds the nodes
/// of the name definitions the walk resolves, so a formula reaches the bound at another size than it
/// did before names became static precedents.
const MAX_PRECEDENT_NODES: usize = 1_000_000;

/// Most areas one defined name contributes, and most a formula takes from the names it mentions,
/// before the name or the formula is called dynamic. A name's areas are stored in the graph for
/// every formula reading it, so a name of many single cells, or one summing many such names, would
/// otherwise make each short formula reading it as large as all of them; dynamic is the
/// conservative answer: the formula recalculates every pass (rule 1 on `Walk` names the known
/// exceptions). A formula's own references don't count. In a definition, a span of sheets
/// (`First:Last!A1`) counts one area per sheet at each mention, and a range operand the boxes it
/// closes into, one per sheet at each mention, against the list they join (the definition's, or an
/// enclosing range operand's): the list as it stands, and where that passes this bound, the list
/// without its repeats (see `fit`).
///
/// The level is the most distinct single-sheet cell references a formula can write out itself
/// within Excel's limit of [`gridcraft_formula::MAX_FORMULA_LEN`] (8,192) characters, so a name
/// brings as many as a formula could hold without one: the [`TWO_CHARACTER_CELLS`] (`A1` to `Z9`)
/// at three characters each with the comma, and the rest at four (`A10,`):
/// 234 + (8,192 - 702) / 4 = 234 + 1,872 = 2,106. A span of sheets counts one area per sheet, so a
/// shorter formula can write more areas than that.
pub(crate) const MAX_NAME_AREAS: usize = TWO_CHARACTER_CELLS + (gridcraft_formula::MAX_FORMULA_LEN - 3 * TWO_CHARACTER_CELLS) / 4;

/// Cells whose reference is two characters long, `A1` to `Z9` (see [`MAX_NAME_AREAS`]).
const TWO_CHARACTER_CELLS: usize = 26 * 9;

/// Most areas the formulas of one graph build may take from names, all together, each area counted
/// once whatever its size. A name of [`MAX_NAME_AREAS`] areas read from a whole column of cells
/// would store them once per cell (a million readers: two thousand million areas); past this budget
/// (a million areas of 24 bytes, about 25 MB) the further readers are dynamic. The graph indexes a
/// range of up to 64 columns once per column, as it does for a formula's own references, so the
/// memory of that index is not what this budget bounds. A workbook of tens of thousands of LAMBDA
/// calls over a named range stores a few areas per reader, far below it. The names a build
/// resolves keep their own areas too, as many again at most: a definition that is only another
/// name (`copy_k = wide_name`) costs three bytes of text but copies all the areas of the name it
/// repeats, so past this budget the further names are dynamic, and a workbook of many such names
/// costs no more than this. Each name resolved counts too, as the areas its entry in [`NameCache`]
/// would fill ([`entry_areas`]), whatever its summary keeps: a name is resolved once per sheet
/// using it, so a few thousand names defined as `1` used from a few hundred sheets would otherwise
/// keep a million entries charged nothing here. The boxes a name keeps for range operands count
/// too, one area each, and are kept only when they are fewer than its areas ([`Summary`]).
///
/// The level is Excel's 1,048,576 rows: a full column of formulas, each reading a name of one area,
/// stays static. The areas handed to the formulas and what the names keep (their areas, entries
/// and boxes) are two counts, each against this budget, so what the names keep does not
/// take from that column; one reader more is dynamic, which is how every reader of a name is
/// calculated without names as precedents.
pub(crate) const MAX_BUILD_NAME_AREAS: usize = 1 << 20;

/// What a name resolved for one sheet counts against [`MAX_BUILD_NAME_AREAS`]: the bytes of its
/// entry in [`NameCache`] and of its lower-cased spelling (`spelled` bytes), in areas.
fn entry_areas(spelled: usize) -> usize {
    std::mem::size_of::<(NameKey, NameEntry)>().saturating_add(spelled).div_ceil(std::mem::size_of::<Area>())
}

/// Most definition text one graph build walks to resolve names, in bytes, counted by the text of
/// each definition it resolves (their trees are stored, parsed when written). A workbook-wide name
/// is resolved for each sheet that uses it (its unqualified references point at that sheet), so a
/// thousand long names used from two hundred sheets would walk 1.6 GB of definitions; past this
/// budget the further names are dynamic. A workbook of LAMBDA names used from a few sheets walks a
/// few kilobytes.
pub(crate) const MAX_BUILD_NAME_TEXT: usize = 4 << 20;

/// A name as the walk resolves it: lower-cased, its scope, and the sheet its unqualified
/// references resolve against.
type NameKey = (String, Option<usize>, usize);

/// The defined names of a workbook by lower-cased name and scope, built once for a graph build or a
/// recalculation pass: [`Workbook::name`] scans every name at every lookup, so a build of many
/// formulas over many names cost formulas × names.
pub struct NameIndex {
    by_name: HashMap<(String, Option<usize>), usize>,
}

impl NameIndex {
    pub fn new(wb: &Workbook) -> Self {
        #[cfg(test)]
        NAME_INDEXES_BUILT.with(|n| n.set(n.get().saturating_add(1)));
        let mut by_name = HashMap::new();
        for (i, n) in wb.names.iter().enumerate() {
            by_name.entry((n.name.to_ascii_lowercase(), n.scope)).or_insert(i);
        }
        NameIndex { by_name }
    }

    /// Where in `wb.names` the name `name` seen from `sheet` is, as [`Workbook::name`] finds it: one
    /// scoped to that sheet first, then a workbook-wide one. Its unindexed twin is
    /// [`Workbook::name_position`], which must find the same name.
    pub fn find(&self, name: &str, sheet: usize) -> Option<usize> {
        let lower = name.to_ascii_lowercase();
        self.by_name.get(&(lower.clone(), Some(sheet))).or_else(|| self.by_name.get(&(lower, None))).copied()
    }

    /// Where in `wb.names` the workbook-wide name `name` is (for `[0]!name`), as
    /// [`Workbook::workbook_name_position`] finds it.
    pub fn find_workbook(&self, name: &str) -> Option<usize> {
        self.by_name.get(&(name.to_ascii_lowercase(), None)).copied()
    }
}

/// Name lookups of one graph build or one recalculation pass answered by a scan of the workbook's
/// names ([`Workbook::name_position`]) before [`NameLookup`] builds a [`NameIndex`] at the next one.
/// A speed switch, not a limit: the scan and the index find the same name, so no result depends on
/// it. A build or pass that looks up few names scans for them, since indexing all the defined names
/// costs more than a few scans; past this many lookups the index pays for itself.
pub(crate) const NAME_LOOKUPS_SCANNED: usize = 16;

#[cfg(test)]
thread_local! {
    /// [`NameIndex`]es built on this thread, which a test reads.
    pub(crate) static NAME_INDEXES_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Finds defined names for one graph build or one recalculation pass: by a scan of the workbook's
/// names for the first [`NAME_LOOKUPS_SCANNED`] lookups, then through a [`NameIndex`] built at the
/// next one. An edit that looks up a few names in a workbook of many doesn't pay for an index of
/// all of them, and a build or pass that looks up many doesn't scan the list at each.
#[derive(Default)]
pub struct NameLookup {
    index: Option<NameIndex>,
    scans: usize,
}

impl NameLookup {
    /// Where in `wb.names` the name `name` seen from `sheet` is (see [`NameIndex::find`]).
    pub fn find(&mut self, wb: &Workbook, name: &str, sheet: usize) -> Option<usize> {
        if let Some(index) = &self.index {
            return index.find(name, sheet);
        }
        if self.scans < NAME_LOOKUPS_SCANNED {
            self.scans += 1;
            return wb.name_position(name, sheet);
        }
        self.index.insert(NameIndex::new(wb)).find(name, sheet)
    }

    /// Where in `wb.names` the workbook-wide name `name` is (see [`NameIndex::find_workbook`]).
    pub fn find_workbook(&mut self, wb: &Workbook, name: &str) -> Option<usize> {
        if let Some(index) = &self.index {
            return index.find_workbook(name);
        }
        if self.scans < NAME_LOOKUPS_SCANNED {
            self.scans += 1;
            return wb.workbook_name_position(name);
        }
        self.index.insert(NameIndex::new(wb)).find_workbook(name)
    }
}

/// The sheets of a workbook by ASCII-lowercased name, built once for a graph build or a
/// recalculation pass: [`Workbook::sheet_index`] scans every sheet at every lookup, so many
/// formulas reading late sheets cost formulas × sheets name comparisons.
pub struct SheetIndex {
    by_name: HashMap<String, usize>,
}

impl SheetIndex {
    pub fn new(wb: &Workbook) -> Self {
        #[cfg(test)]
        SHEET_INDEXES_BUILT.with(|n| n.set(n.get().saturating_add(1)));
        let mut by_name = HashMap::with_capacity(wb.sheets.len());
        for (i, s) in wb.sheets.iter().enumerate() {
            by_name.entry(s.name.to_ascii_lowercase()).or_insert(i);
        }
        SheetIndex { by_name }
    }

    /// The index of the sheet named `name`, as [`Workbook::sheet_index`] finds it: ASCII
    /// case-insensitive, with the first sheet in `wb.sheets` winning.
    pub fn find(&self, name: &str) -> Option<usize> {
        if !name.bytes().any(|b| b.is_ascii_uppercase()) {
            return self.by_name.get(name).copied();
        }
        let mut buf = [0u8; 128];
        if let Some(slot) = buf.get_mut(..name.len()) {
            slot.copy_from_slice(name.as_bytes());
            slot.make_ascii_lowercase();
            if let Ok(lower) = std::str::from_utf8(slot) {
                return self.by_name.get(lower).copied();
            }
        }
        self.by_name.get(&name.to_ascii_lowercase()).copied()
    }
}

/// Sheet lookups of one graph build or one recalculation pass answered by a scan of the workbook's
/// sheets ([`Workbook::sheet_index`]) before [`SheetLookup`] builds a [`SheetIndex`] at the next
/// one. A speed switch, not a limit: the scan and the index find the same sheet, so no result
/// depends on it.
pub(crate) const SHEET_LOOKUPS_SCANNED: usize = 16;

#[cfg(test)]
thread_local! {
    /// [`SheetIndex`]es built on this thread, which a test reads.
    pub(crate) static SHEET_INDEXES_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Finds sheets for one graph build or one recalculation pass: by a scan of the workbook's sheets
/// for the first [`SHEET_LOOKUPS_SCANNED`] lookups, then through a [`SheetIndex`] built at the
/// next one. An edit that resolves a few sheet names in a workbook of many doesn't pay for an
/// index of all of them, and a build or pass that resolves many doesn't scan the sheet list at
/// each.
#[derive(Default)]
pub struct SheetLookup {
    index: Option<SheetIndex>,
    scans: usize,
}

impl SheetLookup {
    /// The index of the sheet named `name` (see [`SheetIndex::find`]).
    pub fn find(&mut self, wb: &Workbook, name: &str) -> Option<usize> {
        if let Some(index) = &self.index {
            return index.find(name);
        }
        if self.scans < SHEET_LOOKUPS_SCANNED {
            self.scans += 1;
            return wb.sheet_index(name);
        }
        self.index.insert(SheetIndex::new(wb)).find(name)
    }
}

/// What each defined name contributes to the formulas using it, resolved once per graph build.
///
/// The workbook's names don't change while a graph is built, so a name read from thousands of
/// cells, or mentioned many times inside another name's definition, is resolved the first time
/// and looked up after that, once per sheet it is used from (unqualified references point at that
/// sheet). The work of a build is then linear in the size of the definitions times the sheets using
/// them, however often they are referenced, and bounded by [`MAX_BUILD_NAME_TEXT`]; followed afresh
/// at every mention, a chain of names each mentioning the previous one k times would cost k^depth
/// per use. A name met again from its own definition (a recursive LAMBDA) adds nothing; met again
/// from deeper down the chain it is a cycle, and the names on it are dynamic. A chain cut by
/// [`NAME_DEPTH`] is dynamic from the cut up to the formula, and the cache keeps that answer for
/// those names even where a shorter chain reaches them later: dynamic is the conservative answer,
/// only a slower one, as rule 1 on `Walk` says with its exceptions.
#[derive(Default)]
pub struct NameCache {
    /// Keyed by the name, its scope and the sheet its unqualified references resolve against.
    entries: HashMap<NameKey, NameEntry>,
    /// Finds the workbook's names (see [`NameLookup`]).
    lookup: NameLookup,
    /// Finds the workbook's sheets (see [`SheetLookup`]).
    sheets: SheetLookup,
    /// Areas handed to the formulas of the build from the names they mention, counted against
    /// [`MAX_BUILD_NAME_AREAS`].
    stored: usize,
    /// Characters of definitions resolved in the build, counted against [`MAX_BUILD_NAME_TEXT`].
    parsed: usize,
    /// Areas kept in `entries` for the names resolved in the build, the entries themselves
    /// ([`entry_areas`]) and the boxes they keep for range operands (one area each, see
    /// [`Summary`]), counted against [`MAX_BUILD_NAME_AREAS`].
    cached: usize,
}

impl NameCache {
    /// What the names resolved so far keep, counted against the build's budget on areas: their
    /// areas, entries and boxes.
    #[cfg(test)]
    pub(crate) fn cached(&self) -> usize {
        self.cached
    }

    /// Boxes the names resolved so far keep for range operands ([`Summary`]'s `boxes`).
    #[cfg(test)]
    pub(crate) fn boxes_kept(&self) -> usize {
        self.entries.values().map(|e| if let NameEntry::Resolved(s) = e { s.boxes.as_ref().map_or(0, Vec::len) } else { 0 }).sum()
    }

    /// Names resolved so far, one entry per name and sheet.
    #[cfg(test)]
    pub(crate) fn entries(&self) -> usize {
        self.entries.len()
    }

    /// What a name of `spelled` bytes resolved for one sheet counts against the build's budget on
    /// areas ([`entry_areas`]).
    #[cfg(test)]
    pub(crate) fn entry_charge(spelled: usize) -> usize {
        entry_areas(spelled)
    }

    /// A cache whose budget on areas taken from names counts on from `stored`.
    pub fn with_stored(stored: usize) -> Self {
        NameCache { stored, ..Default::default() }
    }

    /// Areas handed to formulas from names so far, the count [`NameCache::with_stored`] takes.
    pub fn stored(&self) -> usize {
        self.stored
    }

    /// Gives back what a formula was charged, before it is resolved again or removed.
    pub fn give_back(&mut self, areas: usize) {
        self.stored = self.stored.saturating_sub(areas);
    }
}

enum NameEntry {
    /// Being resolved further up the current chain, entered at `depth`: met again from its own
    /// definition it is a direct self-call, from deeper down a cycle.
    Resolving {
        depth: usize,
    },
    Resolved(Summary),
}

/// What a defined name brings to the formulas using it, whichever use resolved it as far as the
/// range-operand position goes: each use applies its own ([`Walk::apply`]). The caller's bound
/// names don't reach the definition (see [`precedents`]). Where the order of resolution matters (a
/// chain cut at [`NAME_DEPTH`], a cycle), the summary errs towards dynamic (see [`Walk`]).
struct Summary {
    /// Shared with the range operands holding the name as its boxes (see [`Deferred`]).
    areas: Rc<[Area]>,
    /// One box per sheet around `areas` ([`bounding_boxes`]), made at the name's first use in a
    /// range's operand: all a range operand takes from the name for its own box. Kept only when
    /// fewer than `areas`, and charged to [`NameCache`]'s `cached` before it is kept, one area per
    /// box; empty when the boxes would not shorten the list or past that budget.
    boxes: Option<Vec<Area>>,
    dynamic: bool,
    /// Whether the definition holds a spill reference, those of the names it uses included.
    spill: bool,
    /// Whether the definition calls SUBTOTAL or AGGREGATE, those of the names it uses included.
    budgeted: bool,
}

/// The workbook, its per-build or per-walk sheet lookup, and the formula's home sheet, bundled for
/// [`push_area`] and [`call_reads`].
struct SheetCtx<'a> {
    wb: &'a Workbook,
    sheets: &'a mut SheetLookup,
    sheet: usize,
}

impl SheetCtx<'_> {
    fn index(&mut self, name: &str) -> Option<usize> {
        self.sheets.find(self.wb, name)
    }
}

/// Adds `range` to `into.list` on the sheet(s) `r` names, or on `ctx.sheet` for an unqualified
/// reference; a sheet that doesn't exist contributes nothing (evaluation reports #REF!). A span of
/// sheets adds one area per sheet, at each mention: where they don't [`fit`] in `into.list` within
/// `most` it adds none and returns false, so repeating a span in a definition never takes the list
/// past `most` areas. The boxes a range operand closes into are counted the same way against the
/// list they join (`Walk::collect`). `into.distinct` is what the list's [`Taken`] knows of its
/// repeats. The range is put in order first, so every reader of the graph's areas takes the start
/// to be at or before the end.
fn push_area(ctx: &mut SheetCtx<'_>, into: Collected<'_>, r: &Reference, range: RangeRef, most: usize) -> bool {
    let Collected { list: out, mut distinct } = into;
    let range = RangeRef::new(range.start, range.end);
    match &r.sheet {
        SheetSel::Current => out.push(Area { sheet: ctx.sheet, range }),
        SheetSel::Named(n) => {
            if let Some(i) = ctx.index(n) {
                out.push(Area { sheet: i, range });
            }
        }
        SheetSel::Span(a, b) => {
            if let Some(i) = ctx.index(a)
                && let Some(j) = ctx.index(b)
            {
                let sheets = i.abs_diff(j).saturating_add(1);
                if !fit(out, distinct.as_deref_mut(), sheets, most) {
                    return false;
                }
                // A span whose areas the list already holds without repeats would add only repeats,
                // which the next removal drops: they are counted, not added.
                let span = (i.min(j), i.max(j), range);
                if let Some(d) = distinct {
                    if d.spans.contains(&span) {
                        d.repeats = d.repeats.saturating_add(sheets);
                        return true;
                    }
                    d.spans_added.push(span);
                }
                for s in i.min(j)..=i.max(j) {
                    out.push(Area { sheet: s, range });
                }
            }
        }
    }
    true
}

/// Whether `extra` more areas fit in `list` within `most`, the `extra` counted in full whether or
/// not `list` holds them. Where they would not, the repeats are removed from `list` (its first of
/// each kept, in order) and it is counted again: repeats are removed from a definition's areas
/// after collecting anyway, so a reference written many times before a span of sheets counts as it
/// does after the span, and a span of up to half `most` sheets, repeated alone in a definition,
/// fits however often it is written. Only the areas added since the last removal are looked at
/// (`distinct` holds the ones before, which have no repeats; without it the whole list is): a
/// definition repeating a span of 1,053 sheets 300 times would otherwise pass over a full list of
/// 2,106 areas at each mention. `distinct` holds no more areas than the list held at a removal,
/// at most `most` after a count that fits plus the areas added since. Past a count that fails
/// even so, the name is dynamic and stores no areas, and the walk adds no more references or boxes
/// to it (`Walk::collect`). A range operand's list may hold names as their boxes (see `Walk::apply`):
/// it is counted with their areas, which are put back in their place before repeats are removed.
fn fit(list: &mut Vec<Area>, distinct: Option<&mut Distinct>, extra: usize, most: usize) -> bool {
    let mut spare = Distinct::default();
    let distinct = match distinct {
        Some(d) => d,
        None => &mut spare,
    };
    if list.len().saturating_add(distinct.repeats).saturating_add(distinct.hidden).saturating_add(extra) <= most {
        return true;
    }
    distinct.expand(list);
    let added = list.split_off(distinct.clean.min(list.len()));
    #[cfg(test)]
    AREAS_SIFTED.with(|n| n.set(n.get().saturating_add(added.len())));
    list.extend(added.into_iter().filter(|a| distinct.seen.insert(*a)));
    distinct.clean = list.len();
    distinct.repeats = 0;
    let Distinct { spans, spans_added, .. } = distinct;
    spans.extend(spans_added.drain(..));
    list.len().saturating_add(extra) <= most
}

#[cfg(test)]
thread_local! {
    /// Areas [`fit`] looked at on this thread to remove repeats, which a test reads.
    pub(crate) static AREAS_SIFTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The first `clean` areas of a list being collected, which hold no repeats, and the set of them:
/// [`fit`] removes repeats from the areas after them only. `spans` are the spans of sheets (first
/// sheet, last sheet, range) whose areas are all among those, and `spans_added` those added since
/// the last removal; a span of `spans` mentioned again only counts its areas in `repeats`, the
/// repeats the list would hold had they been added, which every count includes and the next
/// removal clears. The spans kept are at most those written in the definition. `deferred` are the
/// names a range operand's list holds as their boxes, in the order they joined it, all after
/// `clean`, and `hidden` the areas they would add beyond their boxes, which every count includes
/// until [`Distinct::expand`] puts their areas back.
#[derive(Default)]
struct Distinct {
    seen: HashSet<Area, std::hash::BuildHasherDefault<crate::recalc::FxHasher>>,
    clean: usize,
    repeats: usize,
    spans: HashSet<(usize, usize, RangeRef), std::hash::BuildHasherDefault<crate::recalc::FxHasher>>,
    spans_added: Vec<(usize, usize, RangeRef)>,
    deferred: Vec<Deferred>,
    hidden: usize,
}

/// A name in a range operand's list as its boxes: the `boxes` areas from `at` stand for `areas`.
struct Deferred {
    at: usize,
    boxes: usize,
    areas: Rc<[Area]>,
}

impl Distinct {
    /// Puts the areas of the names `list` holds as their boxes back in place of the boxes: the list
    /// is then what it would be had the names added their areas.
    fn expand(&mut self, list: &mut Vec<Area>) {
        let Some(first) = self.deferred.first() else { return };
        let mut at = first.at.min(list.len());
        let mut tail = list.split_off(at).into_iter();
        for d in self.deferred.drain(..) {
            list.extend(tail.by_ref().take(d.at.saturating_sub(at)));
            let _boxes = tail.by_ref().take(d.boxes).count();
            list.extend_from_slice(&d.areas);
            at = d.at.saturating_add(d.boxes);
        }
        list.extend(tail);
        self.hidden = 0;
    }
}

/// What a list being collected already holds (see `Walk::taken`).
#[derive(Default)]
struct Taken {
    /// The names whose areas it holds: a name mentioned again adds nothing.
    names: HashSet<NameKey>,
    /// Its areas without repeats, as far as [`fit`] has removed them.
    areas: Distinct,
}

/// A list being collected and, when it has one, the state of its repeats (see `fit`), which travel
/// together into [`call_reads`].
struct Collected<'l> {
    list: &'l mut Vec<Area>,
    distinct: Option<&'l mut Distinct>,
}

/// Most areas a list being collected may hold after a span of sheets, or the boxes of a range
/// operand, are added to it (see `fit`): in a name's definition (`depth` > 0) [`MAX_NAME_AREAS`],
/// past which the name is dynamic anyway; a formula's own references don't count.
fn most_areas(depth: usize) -> usize {
    if depth > 0 { MAX_NAME_AREAS } else { usize::MAX }
}

/// What a function call reads beyond its arguments' own references: SUMIF and AVERAGEIF the
/// cells of the sum range they really read (see `resized_sum_range`), dynamic when the criteria
/// range's size isn't known statically; GETPIVOTDATA the report its reference points into;
/// INDIRECT, OFFSET and the volatile functions, read at evaluation (dynamic). `in_definition`: the
/// call sits in a name's definition, not in the formula itself. `written` is the name as parsed:
/// the evaluator resizes the sum range by it (`Evaluator::builtin`), so `_xlws._xlfn.SUMIF`, which
/// parses to `_XLFN.SUMIF` and runs SUMIF, reads the sum range as written. GETPIVOTDATA and the
/// volatile functions go by the registry's name for the built-in, which errs towards dynamic.
fn call_reads(ctx: &mut SheetCtx<'_>, written: &str, args: &[Expr], in_definition: bool, into: Collected<'_>, dynamic: &mut bool) {
    let n = gridcraft_functions::lookup(written).map_or(written, |f| f.name);
    let Collected { list: out, distinct } = into;
    // GETPIVOTDATA reads the report cells, so it depends on the whole report its reference points
    // into (pivot commands recalculate everything). Any other reference is dynamic, and so is a
    // call in a name's definition: the report would be looked up on the sheet that resolved the
    // name, and a name's summary doesn't depend on the use that resolved it. A report without its
    // index (a pivot read from a file) builds one from the source at its first lookup, and a build
    // that fails is tried again at the next: no edge leads from the source to the call, so it is
    // dynamic while the index isn't set.
    if n == "GETPIVOTDATA" {
        let report = match args.get(1) {
            Some(Expr::Ref(r)) if !in_definition => {
                let si = match &r.sheet {
                    SheetSel::Current => Some(ctx.sheet),
                    SheetSel::Named(name) => ctx.index(name),
                    SheetSel::Span(..) => None,
                };
                si.and_then(|i| {
                    ctx.wb
                        .sheet(i)?
                        .pivots
                        .iter()
                        .find(|p| p.last_range.is_some_and(|lr| lr.intersects(&r.range())))
                        .and_then(|p| p.last_range.map(|lr| (i, lr, p.data_index.cells().is_some())))
                })
            }
            _ => None,
        };
        match report {
            Some((si, lr, indexed)) => {
                // Normalize corners in case an in-memory `last_range` was set reversed.
                out.push(Area { sheet: si, range: RangeRef::new(lr.start, lr.end) });
                *dynamic |= !indexed;
            }
            None => *dynamic = true,
        }
    }
    if resizes_sum_range(written, args.len()) {
        match (args.first(), args.get(2)) {
            (Some(Expr::Ref(c)), Some(Expr::Ref(s))) => {
                let (crit, sum) = (c.range(), s.range());
                let most = if in_definition { MAX_NAME_AREAS } else { usize::MAX };
                *dynamic |= !push_area(ctx, Collected { list: out, distinct }, s, resized_sum_range(sum, crit.height(), crit.width()), most);
            }
            (_, Some(Expr::Number(_) | Expr::Text(_) | Expr::Bool(_) | Expr::Error(_) | Expr::Array(_) | Expr::Missing)) => {}
            _ => *dynamic = true,
        }
    }
    if matches!(n, "INDIRECT" | "OFFSET" | "NOW" | "TODAY" | "RAND" | "RANDBETWEEN" | "RANDARRAY" | "CELL" | "INFO") {
        *dynamic = true;
    }
}

#[cfg(test)]
thread_local! {
    /// Looks [`bounding_boxes`] took on this thread to place the areas it was given, which a test
    /// reads: one per box compared while the boxes are scanned, one per probe of the index after.
    pub(crate) static BOXES_LOOKED_AT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Counts one look of [`bounding_boxes`] (see [`BOXES_LOOKED_AT`]).
fn looked() {
    #[cfg(test)]
    BOXES_LOOKED_AT.with(|n| n.set(n.get().saturating_add(1)));
}

/// One box per sheet around `areas`, in the order the sheets first appear: what a range with a
/// computed end covers. Past a few boxes, each area finds its sheet's box through an index: a span
/// of sheets in an operand (`(First:Last!A1):A2`) brings one area per sheet, and a scan of the
/// boxes made so far would cost the square of the number of sheets. Fewer than
/// [`SCANNED_UP_TO`] boxes are scanned, which costs less than building the index.
fn bounding_boxes(areas: &[Area]) -> Vec<Area> {
    let mut boxes = Boxes::default();
    for &area in areas {
        boxes.add(area);
    }
    boxes.list
}

/// The boxes [`bounding_boxes`] makes, grown one area at a time, so a walk can keep one for each
/// range operation it is inside and close it without passing over the areas again.
#[derive(Default)]
struct Boxes {
    list: Vec<Area>,
    /// Holds every box once there are `SCANNED_UP_TO` of them.
    by_sheet: HashMap<usize, usize, std::hash::BuildHasherDefault<crate::recalc::FxHasher>>,
}

impl Boxes {
    /// Grows the box of `area`'s sheet to cover it, or adds one for that sheet after the others.
    fn add(&mut self, area: Area) {
        let at = if self.list.len() < SCANNED_UP_TO {
            self.list.iter().position(|b| {
                looked();
                b.sheet == area.sheet
            })
        } else {
            looked();
            self.by_sheet.get(&area.sheet).copied()
        };
        match at.and_then(|i| self.list.get_mut(i)) {
            Some(x) => x.range = x.range.union(&area.range),
            None => {
                self.list.push(area);
                if self.list.len() == SCANNED_UP_TO {
                    self.by_sheet.extend(self.list.iter().enumerate().map(|(i, b)| (b.sheet, i)));
                } else if self.list.len() > SCANNED_UP_TO {
                    self.by_sheet.insert(area.sheet, self.list.len().saturating_sub(1));
                }
            }
        }
    }
}

/// The precedent walk over one formula and the definitions of the names it resolves. Two rules
/// hold throughout:
///
/// 1. Anything the walk can't resolve, or meets past one of its bounds, makes the formula dynamic.
///    That is the conservative answer, only a slower one: the formula recalculates every pass.
///    Two exceptions stay static in a formula holding no name, LET variable, LAMBDA parameter
///    or call to a function not built in: an area the evaluator may cut to the used range
///    ([`may_be_cut`]), and SUBTOTAL or AGGREGATE with plain references past their cell budget
///    (the list on [`precedents`]).
///    Three known shapes are exceptions. A dynamic formula (INDIRECT, OFFSET) that read an array's
///    cells before a later round of the same calculation laid the array out keeps a stale value
///    until a full recalculation: the known regression of names as static precedents, which a
///    direct reference shows too (#4469). When another formula reads an array's spill cells
///    through a name, the name behaves as a direct reference does: a loop of that shape runs to
///    the round limit, where it previously stopped after two evaluations; it is wrong both ways
///    (#4470). And a formula holding a LET over a name that reads an array, whose own spill
///    collides with that array, can recalculate to the round limit and stop in a different state
///    from a full recalculation, where it was dynamic before and settled in two to four rounds
///    (the example is in `docs/gaps.md`, §2).
/// 2. A name's [`Summary`] doesn't depend on the use that resolved it: whether the use sits in a
///    range's operand is applied at each use, from the summary.
///    Where the order of resolution matters (a chain cut at [`NAME_DEPTH`], a cycle), the summary
///    errs towards dynamic, by rule 1.
struct Walk<'w, 'n> {
    wb: &'w Workbook,
    names: &'n mut NameCache,
    /// Nodes visited so far, counted against [`MAX_PRECEDENT_NODES`].
    nodes: usize,
    /// Areas the formula has taken from the names it mentions itself, counted against
    /// [`MAX_NAME_AREAS`].
    from_names: usize,
    /// Whether the name being resolved went past [`MAX_NAME_AREAS`]: it then stores none.
    overflowed: bool,
    /// What each list being collected already holds (the formula's, a definition's, a computed
    /// range's; innermost last): the names whose areas it holds, and its areas without repeats.
    taken: Vec<Taken>,
    /// Whether the walk met a database function, whose computed criteria it can't follow: the
    /// formula is then dynamic (see [`precedents_with`]).
    database: bool,
    /// Whether the definition being resolved (or the formula) met a spill reference so far, those
    /// of the names it uses included: a name holding one, met in a range's operand, is dynamic.
    spill: bool,
    /// Whether the walk met a name: a defined name, a LET variable or LAMBDA parameter (bound or
    /// used), or a call to a function not built in.
    names_met: bool,
    /// Whether the formula calls SUBTOTAL or AGGREGATE, itself or in a definition it reads (the
    /// summaries hand it on), and for a definition being resolved, whether it does.
    budgeted: bool,
    /// The spellings (case-folded) of the LET variables and LAMBDA parameters this walk bound,
    /// numbered in the order first met: [`Bound`] holds the numbers. They are dropped with the
    /// walk, so a build of many formulas binding their own names doesn't keep their spellings.
    bound_only: HashMap<String, usize>,
}

#[cfg(test)]
thread_local! {
    /// Bound names compared on this thread with a name looked up, which a test reads: one per hash
    /// lookup.
    pub(crate) static BOUND_NAMES_COMPARED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Counts one bound name compared (see [`BOUND_NAMES_COMPARED`]).
fn compared() {
    #[cfg(test)]
    BOUND_NAMES_COMPARED.with(|c| c.set(c.get().saturating_add(1)));
}

/// The LAMBDA parameters and LET variables in scope, as the numbers of their spellings (the
/// walk's `bound_only`): a stack of them, innermost last, which the scopes push and pop, and how
/// often each spelling stands on it, so that a name bound in two nested scopes stays bound when
/// the inner one ends. Whether a name is bound costs one hash, not one comparison per bound name:
/// a LAMBDA can have over two hundred parameters and a body mentioning a name hundreds of times.
#[derive(Default)]
struct Bound {
    stack: Vec<usize>,
    counts: HashMap<usize, usize, std::hash::BuildHasherDefault<crate::recalc::FxHasher>>,
}

impl Bound {
    fn push(&mut self, spelling: usize) {
        self.stack.push(spelling);
        let count = self.counts.entry(spelling).or_insert(0);
        *count = count.saturating_add(1);
    }

    /// Ends the scope of the last `count` names bound.
    fn pop(&mut self, count: usize) {
        for _ in 0..count {
            let Some(spelling) = self.stack.pop() else { return };
            if let Some(left) = self.counts.get_mut(&spelling) {
                *left = left.saturating_sub(1);
                if *left == 0 {
                    self.counts.remove(&spelling);
                }
            }
        }
    }

    fn contains(&self, spelling: usize) -> bool {
        compared();
        self.counts.contains_key(&spelling)
    }

    /// How many spellings are bound, each counted once.
    fn distinct(&self) -> usize {
        self.counts.len()
    }
}

/// Where a name is used: `depth` counts the defined names entered on the way there (bounded by
/// [`NAME_DEPTH`]). `in_range` says the use sits inside an operand of a range operator, whose box
/// would have to cover what a LET variable or LAMBDA parameter there reads: the formula is dynamic
/// instead.
#[derive(Clone, Copy)]
struct Site {
    depth: usize,
    in_range: bool,
}

/// A LET/LAMBDA parameter, case-folded as the evaluator compares names (`same_name`, in any
/// script). (An optional parameter written `[x]` parses as a structured reference, not a name, so
/// it never reaches the walk as one.)
fn bound_name(n: &str) -> String {
    gridcraft_formula::fold_name(n)
}

impl Walk<'_, '_> {
    /// The number of the spelling `folded`, if this walk bound a name so spelled.
    fn find_spelling(&self, folded: &str) -> Option<usize> {
        self.bound_only.get(folded).copied()
    }

    /// The number of the bound name `folded`, numbered the first time this walk meets it.
    fn bound_spelling(&mut self, folded: String) -> usize {
        let next = self.bound_only.len();
        *self.bound_only.entry(folded).or_insert(next)
    }

    /// Adds the precedents a defined name contributes when used from `sheet` to `out`, resolving it
    /// through `names` the first time and looking it up after that. The evaluator reads a definition
    /// in a LET and LAMBDA scope of its own, so the caller's bound names don't reach it. The
    /// engine's `name_readers` must match every name this resolves. The order of resolution is the
    /// one `Evaluator::name` in `eval.rs` declares.
    fn name(&mut self, sheet: usize, name: &str, out: &mut Vec<Area>, dynamic: &mut bool, site: Site) {
        let wb = self.wb;
        // Found as the evaluator finds it: `[0]!Name` only as the workbook-wide name; otherwise
        // split at the last `!`, the sheet used as is, since the parser stores it unquoted.
        let position = match name.strip_prefix(gridcraft_formula::WORKBOOK_NAME_PREFIX) {
            Some(bare) => self.names.lookup.find_workbook(wb, bare),
            None => match name.rsplit_once('!') {
                Some((sheet_name, bare)) => match self.names.sheets.find(wb, sheet_name) {
                    Some(i) => self.names.lookup.find(wb, bare, i),
                    None => {
                        *dynamic = true;
                        return;
                    }
                },
                None => self.names.lookup.find(wb, name, sheet),
            },
        };
        let Some((position, definition)) = position.and_then(|i| Some((i, wb.names.get(i)?))) else {
            // Not a defined name: a table name (data body known only at evaluation) or a typo
            // (#NAME?). Either way, evaluate every time.
            *dynamic = true;
            return;
        };
        // A sheet-scoped name used from another sheet (`Sheet1!F`): a LAMBDA it yields runs its body
        // against the calling cell's sheet, not the scope sheet its references are resolved against
        // here, so the cells it reads aren't known statically.
        if definition.scope.is_some_and(|s| s != sheet) {
            *dynamic = true;
            return;
        }
        let name_sheet = definition.scope.unwrap_or(sheet);
        let key = (definition.name.to_ascii_lowercase(), definition.scope, name_sheet);
        // Looked up before the depth bound: a hit doesn't recurse.
        match self.names.entries.get(&key) {
            // A direct self-call (a recursive LAMBDA): it reads what the body being collected reads,
            // nothing more. In a range's operand, its result's cells are not known: dynamic.
            Some(NameEntry::Resolving { depth }) if depth.saturating_add(1) == site.depth => {
                *dynamic |= site.in_range;
                return;
            }
            Some(NameEntry::Resolving { .. }) => {
                // A longer cycle (A→B→A): B's entry lacks A's areas, so the names on it are dynamic.
                *dynamic = true;
                return;
            }
            Some(NameEntry::Resolved(_)) => return self.apply(&key, out, dynamic, site),
            None => {}
        }
        let parsed = self.names.parsed.saturating_add(definition.formula.len());
        // The entry is charged before it is made; past the budget the name gets none and is
        // dynamic, while the names already resolved are still looked up above.
        let cached = self.names.cached.saturating_add(entry_areas(key.0.len()));
        if site.depth >= NAME_DEPTH || parsed > MAX_BUILD_NAME_TEXT || cached > MAX_BUILD_NAME_AREAS {
            *dynamic = true;
            return;
        }
        self.names.parsed = parsed;
        self.names.cached = cached;
        let summary = self.resolve(&key, wb.names.parsed(position), name_sheet, site.depth);
        self.names.entries.insert(key.clone(), NameEntry::Resolved(summary));
        self.apply(&key, out, dynamic, site);
    }

    /// Resolves the definition of the name `key`, its stored parse `expr` (`None` when it doesn't
    /// parse), entered at `depth`, against `name_sheet`, within the build's budgets.
    fn resolve(&mut self, key: &NameKey, expr: Option<&std::sync::Arc<Expr>>, name_sheet: usize, depth: usize) -> Summary {
        let mut summary = Summary { areas: Rc::default(), boxes: None, dynamic: true, spill: false, budgeted: false };
        let mut areas = Vec::new();
        let outer_spill = std::mem::replace(&mut self.spill, false);
        let outer_budgeted = std::mem::replace(&mut self.budgeted, false);
        match expr {
            Some(expr) if !gridcraft_formula::adjust::has_relative_refs(expr) => {
                self.names.entries.insert(key.clone(), NameEntry::Resolving { depth });
                let outer_overflowed = std::mem::replace(&mut self.overflowed, false);
                self.taken.push(Taken::default());
                (areas, summary.dynamic) = self.collect(name_sheet, expr, depth + 1);
                self.taken.pop();
                if std::mem::replace(&mut self.overflowed, outer_overflowed) {
                    areas.clear();
                }
                // Stored once each: a definition mentioning a range k times contributes it once.
                let mut distinct = HashSet::new();
                areas.retain(|a| distinct.insert(*a));
            }
            _ => {}
        }
        if areas.len() > MAX_NAME_AREAS {
            areas = Vec::new();
            summary.dynamic = true;
        }
        let cached = self.names.cached.saturating_add(areas.len());
        if cached > MAX_BUILD_NAME_AREAS {
            areas = Vec::new();
            summary.dynamic = true;
        } else {
            self.names.cached = cached;
        }
        summary.areas = areas.into();
        summary.spill = std::mem::replace(&mut self.spill, outer_spill);
        summary.budgeted = std::mem::replace(&mut self.budgeted, outer_budgeted);
        summary
    }

    /// Applies the summary of the resolved name `key` at one use: the use is dynamic where the name
    /// is, or where a name holding a spill reference sits in a range's operand; the definition being
    /// resolved around the use (if any) takes on the name's spill reference; and the name's areas
    /// join `out` (in a range's operand, its boxes standing for them), within the budgets of
    /// [`Walk::may_add`], unless `out` holds them already.
    fn apply(&mut self, key: &NameKey, out: &mut Vec<Area>, dynamic: &mut bool, site: Site) {
        let Some(NameEntry::Resolved(summary)) = self.names.entries.get(key) else {
            return;
        };
        *dynamic |= summary.dynamic || (summary.spill && site.in_range);
        self.spill |= summary.spill;
        self.budgeted |= summary.budgeted;
        let count = summary.areas.len();
        // Mentioned again where its areas were already added: they would only be removed again as
        // repeats, so nothing is added or counted.
        if self.taken.last().is_some_and(|t| t.names.contains(key)) {
            return;
        }
        // The repeats a span left uncounted in `out`, and the areas of the names it holds as their
        // boxes (see `Distinct`), count as held.
        let held = out.len().saturating_add(self.taken.last().map_or(0, |t| t.areas.repeats.saturating_add(t.areas.hidden)));
        if !self.may_add(held, count, site) {
            *dynamic = true;
            return;
        }
        let NameCache { entries, cached, .. } = &mut *self.names;
        if let Some(NameEntry::Resolved(summary)) = entries.get_mut(key) {
            let Summary { areas, boxes, .. } = summary;
            // In a range's operand (`out` is the operand's own list, which closes into one box per
            // sheet) the name's boxes stand for its areas, which give the same boxes: a name used in
            // many range operands is not copied, nor passed over, at each. Its areas are counted as
            // held all the same, and put back where a count would fail (`fit`). The boxes are kept
            // only when they are fewer than the areas and fit in the build's budget on what names
            // keep, charged before they are kept; otherwise the name keeps an empty list, and its
            // range operands take its areas.
            let boxes = if site.in_range {
                Some(&*boxes.get_or_insert_with(|| {
                    let mut made = bounding_boxes(areas);
                    made.shrink_to_fit();
                    let charged = cached.saturating_add(made.capacity());
                    if made.len() < areas.len() && charged <= MAX_BUILD_NAME_AREAS {
                        *cached = charged;
                        made
                    } else {
                        Vec::new()
                    }
                }))
            } else {
                None
            };
            match (boxes, self.taken.last_mut()) {
                (Some(boxes), Some(t)) if !boxes.is_empty() => {
                    t.areas.deferred.push(Deferred { at: out.len(), boxes: boxes.len(), areas: Rc::clone(areas) });
                    t.areas.hidden = t.areas.hidden.saturating_add(areas.len().saturating_sub(boxes.len()));
                    out.extend_from_slice(boxes);
                }
                _ => out.extend_from_slice(areas),
            }
        }
        if let Some(t) = self.taken.last_mut() {
            t.names.insert(key.clone());
        }
    }

    /// Whether `n` more areas from a name may join the `held` areas collected so far: inside another
    /// name's definition, while that name stays within [`MAX_NAME_AREAS`] (past it, it is dynamic
    /// anyway, so collecting stops there rather than after the definition, and none is added once
    /// it is past: a range operand's list starts empty, so its count alone would let each operand
    /// take a name's areas again), and for a name the formula mentions itself, as
    /// [`Walk::may_take`] counts them.
    fn may_add(&mut self, held: usize, n: usize, site: Site) -> bool {
        if site.depth > 0 {
            let fits = !self.overflowed && held.saturating_add(n) <= MAX_NAME_AREAS;
            self.overflowed |= !fits;
            fits
        } else {
            self.may_take(n)
        }
    }

    /// Whether the formula may take `n` more areas from a name it mentions itself, counting them
    /// when it may: at most [`MAX_NAME_AREAS`] for the formula, and [`MAX_BUILD_NAME_AREAS`] for all
    /// the formulas of the graph build, since a name's areas are stored again for every reader.
    fn may_take(&mut self, n: usize) -> bool {
        self.from_names = self.from_names.saturating_add(n);
        let stored = self.names.stored.saturating_add(n);
        if self.from_names > MAX_NAME_AREAS || stored > MAX_BUILD_NAME_AREAS {
            return false;
        }
        self.names.stored = stored;
        true
    }

    /// Walks `root`, a formula or (`depth` > 0) the definition of the name entered last, and returns
    /// its static references and whether it is dynamic: whether anything in it can't be resolved
    /// now. The walk keeps its own stack of [`Step`]s, so its native stack use doesn't grow with
    /// the expression's nesting; it recurses only into a name's definition, through
    /// [`Walk::name`], which [`NAME_DEPTH`] bounds.
    fn collect<'e>(&mut self, sheet: usize, root: &'e Expr, depth: usize) -> (Vec<Area>, bool) {
        let wb = self.wb;
        // The areas of `root`, and one list for each range operator whose operands are being
        // visited (innermost last), which closes into the enclosing list as bounding boxes.
        let mut out = Vec::new();
        let mut ranges: Vec<Vec<Area>> = Vec::new();
        let mut state =
            Collecting { pending: vec![Step::Visit { expr: root, in_range: false, link: false }], bound: Bound::default(), dynamic: false };
        while let Some(step) = state.pending.pop() {
            let (e, in_range, link) = match step {
                Step::Visit { expr, in_range, link } => (expr, in_range, link),
                Step::Close => {
                    self.taken.pop();
                    if let Some(inner) = ranges.pop() {
                        // The boxes count against the list they join as a span of sheets does
                        // (`push_area`): the operand's list counted its own spans only, so a range
                        // operand repeated in a definition would otherwise collect without bound
                        // before repeats are removed. Past `overflowed` none is built: the name
                        // stores no areas.
                        if self.overflowed {
                            state.dynamic = true;
                            continue;
                        }
                        let boxes = bounding_boxes(&inner);
                        let list = ranges.last_mut().unwrap_or(&mut out);
                        if !fit(list, self.taken.last_mut().map(|t| &mut t.areas), boxes.len(), most_areas(depth)) {
                            state.dynamic = true;
                            self.overflowed = true;
                        } else {
                            list.extend(boxes);
                        }
                    }
                    continue;
                }
                Step::Bind(variable) => {
                    self.names_met = true;
                    let spelling = self.bound_spelling(bound_name(variable));
                    state.bound.push(spelling);
                    continue;
                }
                Step::Unbind(count) => {
                    state.bound.pop(count);
                    continue;
                }
                Step::Lookup { name, in_range } => {
                    self.names_met = true;
                    // Every bound name has a number, so a spelling without one isn't bound; with
                    // nothing bound, or for a name no binding can stand for (`may_be_bound`), none
                    // is looked up.
                    let spelling = (state.bound.distinct() > 0 && gridcraft_formula::may_be_bound(name))
                        .then(|| bound_name(name))
                        .and_then(|f| self.find_spelling(&f));
                    if !spelling.is_some_and(|n| state.bound.contains(n)) {
                        let list = ranges.last_mut().unwrap_or(&mut out);
                        self.name(sheet, name, list, &mut state.dynamic, Site { depth, in_range });
                    } else {
                        state.dynamic |= in_range;
                    }
                    continue;
                }
            };
            // Past the node bound the answer is conservative: the formula recalculates every time.
            if !link {
                self.nodes = self.nodes.saturating_add(1);
                if self.nodes > MAX_PRECEDENT_NODES {
                    state.dynamic = true;
                    continue;
                }
            }
            let visit = |expr: &'e Expr, link: bool| Step::Visit { expr, in_range, link };
            match e {
                // Past `overflowed` the name stores no areas (and is dynamic already), so none is
                // added: a span failing to `fit` again would remove repeats again.
                Expr::Ref(_) if self.overflowed => {}
                Expr::Ref(r) => {
                    let distinct = self.taken.last_mut().map(|t| &mut t.areas);
                    let mut ctx = SheetCtx { wb, sheets: &mut self.names.sheets, sheet };
                    let into = Collected { list: ranges.last_mut().unwrap_or(&mut out), distinct };
                    if !push_area(&mut ctx, into, r, r.range(), most_areas(depth)) {
                        state.dynamic = true;
                        self.overflowed = true;
                    }
                }
                // Looked up next, before any other step.
                Expr::Name(n) => state.pending.push(Step::Lookup { name: n, in_range }),
                Expr::Struct(_) => state.dynamic = true,
                Expr::Array(rows) => state.pending.extend(rows.iter().flatten().rev().map(|x| visit(x, false))),
                Expr::Unary(UnOp::Percent, a) => state.pending.push(visit(a, matches!(**a, Expr::Unary(UnOp::Percent, _)))),
                // The spill operator (`A1#`): in a range's operand the spill's extent, not the anchor
                // cell, sets the box, so the formula is dynamic.
                Expr::Unary(UnOp::Spill, a) => {
                    self.spill = true;
                    state.dynamic |= in_range;
                    state.pending.push(visit(a, false));
                }
                Expr::Paren(a) => state.pending.push(visit(a, matches!(**a, Expr::Paren(_)))),
                Expr::Unary(_, a) => state.pending.push(visit(a, false)),
                // A range ending in a function's result (`A1:INDEX(B1:B9,n)`), or a chain of plain
                // references the parser can't fold into one (`A1:B2:C3`), covers the cells between the
                // references inside it, not only those references. A range whose left operand is a
                // range (`X:(B1):(C1)`) is one list: its operands, the left one's included, fill it, and
                // it closes once. A trim reference (`A1:.B9`) is the range operator with a modifier.
                Expr::Binary(BinOp::Range, a, b) => {
                    if !link {
                        // The range's own list: a name already added to the enclosing list still counts
                        // towards its box.
                        ranges.push(Vec::new());
                        self.taken.push(Taken::default());
                        state.pending.push(Step::Close);
                    }
                    state.pending.push(Step::Visit { expr: b, in_range: true, link: false });
                    state.pending.push(Step::Visit { expr: a, in_range: true, link: matches!(**a, Expr::Binary(BinOp::Range, ..)) });
                }
                Expr::Binary(_, a, b) => {
                    state.pending.push(visit(b, false));
                    state.pending.push(visit(a, matches!(&**a, Expr::Binary(op, ..) if *op != BinOp::Range)));
                }
                Expr::Invoke(callee, args) => {
                    state.pending.extend(args.iter().rev().map(|x| visit(x, false)));
                    state.pending.push(visit(callee, matches!(**callee, Expr::Invoke(..))));
                }
                Expr::Call(n, args) => self.visit_call(sheet, Site { depth, in_range }, n, args, ranges.last_mut().unwrap_or(&mut out), &mut state),
                Expr::Number(_) | Expr::Text(_) | Expr::Bool(_) | Expr::Error(_) | Expr::Missing => {}
            }
        }
        (out, state.dynamic)
    }

    /// Queues a call's steps: a LAMBDA body, its parameters bound until an `Unbind`; LET values,
    /// each then a `Bind`, the result and an `Unbind`; else the arguments and, last, a `Lookup` of a
    /// callee not built in, so its areas count against [`MAX_NAME_AREAS`] after theirs.
    fn visit_call<'e>(&mut self, sheet: usize, site: Site, n: &'e str, args: &'e [Expr], list: &mut Vec<Area>, state: &mut Collecting<'e>) {
        let visit = |expr: &'e Expr, link: bool| Step::Visit { expr, in_range: site.in_range, link };
        // The built-in the evaluator runs, by the registry's name for it: the registry strips every
        // `_xlfn.` and `_xlws.` prefix the parser leaves (`_xlws._xlfn.DSUM` parses to `_XLFN.DSUM`
        // and runs DSUM). The functions the evaluator implements itself go by the name as parsed,
        // as its dispatch reads them.
        let spec = gridcraft_functions::lookup(n);
        let into = Collected { list, distinct: self.taken.last_mut().map(|t| &mut t.areas) };
        let mut ctx = SheetCtx { wb: self.wb, sheets: &mut self.names.sheets, sheet };
        call_reads(&mut ctx, n, args, site.depth > 0, into, &mut state.dynamic);
        // A database function makes the formula dynamic (see `precedents_with`), and inside a
        // name's definition the name too, for every formula reading it.
        if spec.is_some_and(|f| f.category == gridcraft_functions::Category::Database) {
            self.database = true;
            state.dynamic |= site.depth > 0;
        }
        // Their budget on cut sizes (see `precedents_with`); the parser upper-cases calls, as the
        // evaluator's dispatch reads them.
        self.budgeted |= matches!(n, "SUBTOTAL" | "AGGREGATE");
        match (n, args.split_last()) {
            // Parameters are bound inside the body only; the body is the last argument.
            ("LAMBDA", Some((body, parameters))) => {
                let mut added = 0;
                for p in parameters {
                    if let Expr::Name(pn) = p {
                        let spelling = self.bound_spelling(bound_name(pn));
                        state.bound.push(spelling);
                        added += 1;
                    }
                }
                self.names_met |= added > 0;
                state.pending.push(Step::Unbind(added));
                state.pending.push(visit(body, false));
            }
            // Each LET variable is bound for the values after it and for the result.
            ("LET", Some((result, pairs))) if args.len() >= 3 => {
                let added = pairs.chunks(2).filter(|pair| matches!(pair, [Expr::Name(_), _])).count();
                state.pending.push(Step::Unbind(added));
                state.pending.push(visit(result, false));
                for pair in pairs.chunks(2).rev() {
                    match pair {
                        [Expr::Name(variable), value] => {
                            state.pending.push(Step::Bind(variable));
                            state.pending.push(visit(value, false));
                        }
                        [other] => state.pending.push(visit(other, false)),
                        _ => {}
                    }
                }
            }
            _ => {
                // Not a built-in: a defined name holding a LAMBDA (its body's references are
                // this cell's precedents too), or unknown (#NAME?, evaluated every time),
                // looked up after the arguments.
                if spec.is_none() && !is_special(n) {
                    state.pending.push(Step::Lookup { name: n, in_range: site.in_range });
                }
                state.pending.extend(args.iter().rev().map(|x| visit(x, false)));
            }
        }
    }
}

/// The state of one [`Walk::collect`] loop, which a visited call also changes.
struct Collecting<'e> {
    /// The steps still to run.
    pending: Vec<Step<'e>>,
    /// The LAMBDA parameters and LET variables in scope, which are not name lookups.
    bound: Bound,
    /// Whether anything met so far can't be resolved now.
    dynamic: bool,
}

/// One entry of [`Walk::collect`]'s explicit stack. Steps run last in, first out: a node queues its
/// children in reverse, so they run left to right, and a step queued before them runs after all of
/// them.
enum Step<'e> {
    /// Visit an expression and queue what it holds.
    Visit {
        expr: &'e Expr,
        /// Inside an operand of a range operator (see [`Site`]).
        in_range: bool,
        /// An inner link of a chain of one shape. It means two things: the node is not counted
        /// against [`MAX_PRECEDENT_NODES`] (it counts with the chain's outermost node), and, for a
        /// range that is the left operand of a range, no list of its own is opened and closed: its
        /// operands fill the parent range's list.
        link: bool,
    },
    /// The operands of a range operator have been visited: the list they filled closes into the
    /// enclosing one, one box per sheet.
    Close,
    /// A LET variable's value has been visited: the variable is bound for what comes after it.
    Bind(&'e str),
    /// The scope of the last `count` LET variables or LAMBDA parameters ends.
    Unbind(usize),
    /// Look up a name met in the expression, or the callee of a call to a function that isn't built
    /// in once its arguments have been visited: a LET variable or LAMBDA parameter in scope, or a
    /// defined name ([`Walk::name`]).
    Lookup { name: &'e str, in_range: bool },
}

pub(super) fn is_special(n: &str) -> bool {
    matches!(
        n,
        "IF" | "IFS"
            | "IFERROR"
            | "IFNA"
            | "CHOOSE"
            | "SWITCH"
            | "ROW"
            | "COLUMN"
            | "ROWS"
            | "COLUMNS"
            | "AREAS"
            | "ISREF"
            | "ISFORMULA"
            | "FORMULATEXT"
            | "SHEET"
            | "SHEETS"
            | "OFFSET"
            | "INDIRECT"
            | "INDEX"
            | "CELL"
            | "TRIMRANGE"
            | "GETPIVOTDATA"
            | "SUBTOTAL"
            | "AGGREGATE"
            | "TEXT"
            | "LET"
            | "LAMBDA"
            | "ISOMITTED"
            | "MAP"
            | "REDUCE"
            | "SCAN"
            | "BYROW"
            | "BYCOL"
            | "MAKEARRAY"
    )
}

/// Names of functions the evaluator implements itself (merged into the function list for UI).
pub const SPECIAL_FUNCTIONS: &[&str] = &[
    "IF",
    "IFS",
    "IFERROR",
    "IFNA",
    "CHOOSE",
    "SWITCH",
    "ROW",
    "COLUMN",
    "ROWS",
    "COLUMNS",
    "AREAS",
    "ISREF",
    "ISFORMULA",
    "FORMULATEXT",
    "SHEET",
    "SHEETS",
    "OFFSET",
    "INDIRECT",
    "INDEX",
    "CELL",
    "TRIMRANGE",
    "GETPIVOTDATA",
    "SUBTOTAL",
    "AGGREGATE",
    "TEXT",
    "LET",
    "LAMBDA",
    "ISOMITTED",
    "MAP",
    "REDUCE",
    "SCAN",
    "BYROW",
    "BYCOL",
    "MAKEARRAY",
];

pub fn is_known_function(n: &str) -> bool {
    is_special(&n.to_ascii_uppercase()) || gridcraft_functions::lookup(n).is_some()
}
