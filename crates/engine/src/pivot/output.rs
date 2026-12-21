use super::items::{Acc, FieldItems, Node, is_collapsed};
use super::{
    BorderLine, BorderStyle, Color, Fill, HAlign, HashMap, MAX_COLS, MAX_OUTPUT_CELLS, MAX_ROWS, NumFmt, PivotDataCell, PivotField, PivotLayout,
    PivotTable, Style, Value,
};
use gridcraft_model::CustomTableStyles;

// ---------------------------------------------------------------- output

/// What a report cell is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum CellKind {
    Empty,
    Header,
    RowLabel,
    ColLabel,
    Data,
    Subtotal,
    GrandTotal,
    Filter,
    Placeholder,
}

/// What a report row is (for row-wide styling).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum RowKind {
    Filter,
    Blank,
    Header,
    /// Item row; `true` for a parent item (bold).
    Item(bool),
    Subtotal,
    Grand,
    Placeholder,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OutCell {
    pub value: Value,
    pub kind: CellKind,
    pub indent: u8,
    pub num_fmt: Option<String>,
}

impl OutCell {
    fn empty() -> OutCell {
        OutCell { value: Value::Empty, kind: CellKind::Empty, indent: 0, num_fmt: None }
    }
}

/// A computed report: a dense grid relative to its top-left, with row kinds.
#[derive(Clone, Debug)]
pub struct Output {
    pub grid: Vec<Vec<OutCell>>,
    pub row_kinds: Vec<RowKind>,
    /// Rows above the body (report filters plus a blank row).
    pub body_offset: u32,
    pub width: u32,
    /// Grid rows of the innermost (or collapsed) items: a PivotChart's categories.
    pub chart_rows: Vec<u32>,
    /// Grid columns of item (not total) values with their series names: a PivotChart's series.
    pub chart_cols: Vec<(u32, String)>,
    /// Grid column holding the innermost row labels (`None` without row fields).
    pub label_col: Option<u32>,
    /// Every value cell with the items that locate it (for GETPIVOTDATA).
    pub data: Vec<PivotDataCell>,
}

impl Output {
    pub fn height(&self) -> u32 {
        self.grid.len() as u32
    }
    /// Value at (row, col) relative to the top-left.
    pub fn value(&self, r: usize, c: usize) -> Value {
        self.grid.get(r).and_then(|row| row.get(c)).map(|x| x.value.clone()).unwrap_or_default()
    }
}

pub(super) struct Grid {
    pub(super) rows: Vec<Vec<OutCell>>,
    pub(super) kinds: Vec<RowKind>,
    pub(super) width: usize,
}

impl Grid {
    pub(super) fn push_row(&mut self, kind: RowKind) -> Result<usize, String> {
        if (self.rows.len() as u64 + 1) * self.width.max(1) as u64 > MAX_OUTPUT_CELLS || self.rows.len() as u64 >= MAX_ROWS as u64 {
            return Err("The PivotTable report is too large.".into());
        }
        self.rows.push(vec![OutCell::empty(); self.width]);
        self.kinds.push(kind);
        Ok(self.rows.len() - 1)
    }
    pub(super) fn set(&mut self, r: usize, c: usize, value: Value, kind: CellKind, indent: u8, fmt: Option<String>) {
        if let Some(cell) = self.rows.get_mut(r).and_then(|row| row.get_mut(c)) {
            *cell = OutCell { value, kind, indent, num_fmt: fmt };
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LineKind {
    Item(bool),
    Subtotal,
    Grand,
}

pub(super) struct Line {
    pub(super) kind: LineKind,
    /// A category of a PivotChart: an innermost (or collapsed) item.
    pub(super) leaf: bool,
    pub(super) path: Vec<u32>,
    pub(super) values: bool,
    /// (column, value, indent, number format)
    pub(super) labels: Vec<(usize, Value, u8, Option<String>)>,
    /// The value field of the line when Σ Values sits in Rows (`None`: one per data column).
    pub(super) vi: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ColKind {
    Leaf,
    Subtotal,
    Grand,
}

/// Longest item caption Excel keeps; a subtotal caption repeats its parent's label for every value
/// field at every level, so a long source label is cut rather than multiplied.
const MAX_CAPTION_LABEL_CHARS: usize = 255;

/// `label` (cut to [`MAX_CAPTION_LABEL_CHARS`]) and `suffix`, as in "East Total".
pub(super) fn caption(label: &str, suffix: &str) -> String {
    let mut out: String = label.chars().take(MAX_CAPTION_LABEL_CHARS).collect();
    out.push(' ');
    out.push_str(suffix);
    out
}

pub(super) struct ColSpec {
    pub(super) kind: ColKind,
    pub(super) path: Vec<u32>,
}

pub(super) struct Ctx<'a> {
    pub(super) pt: &'a PivotTable,
    pub(super) rows: Vec<&'a PivotField>,
    pub(super) row_items: Vec<FieldItems>,
    pub(super) row_fmts: Vec<String>,
    /// Depth of Σ Values among the row fields when it sits in Rows (two or more value fields).
    pub(super) vpos: Option<usize>,
    /// Value field captions.
    pub(super) val_names: Vec<String>,
}

/// A label cell of a report line: (column, value, indent, number format).
type Label = (usize, Value, u8, Option<String>);

/// Whether an axis field shows subtotals (its own setting, else the table's).
pub(super) fn shows_subtotals(pt: &PivotTable, f: Option<&&PivotField>) -> bool {
    f.and_then(|f| f.subtotal).unwrap_or(pt.subtotals)
}

impl Ctx<'_> {
    /// (shown value, number format, item label, shown label) of a row item.
    fn label_cell(&self, depth: usize, item: u32) -> (Value, Option<String>, String, String) {
        let Some(it) = self.row_items.get(depth).and_then(|fi| fi.get(item)) else {
            return (Value::Empty, None, String::new(), String::new());
        };
        let fmt = if it.formatted && it.caption.is_none() { self.row_fmts.get(depth).cloned() } else { None };
        (it.shown_value(), fmt, it.label.clone(), it.shown_label().to_string())
    }

    /// (column, indent) of a row level (Σ Values counts as a level) in Compact/Outline form.
    fn level_cell(&self, level: usize) -> (usize, u8) {
        if self.pt.layout == PivotLayout::Outline { (level, 0) } else { (0, level.min(250) as u8) }
    }

    /// Σ Values comes right here, at row field depth `depth` (`vi`: the value field already chosen above).
    fn values_here(&self, depth: usize, vi: Option<usize>) -> bool {
        vi.is_none() && self.vpos == Some(depth)
    }

    /// Per-value subtotal lines of an item with Σ Values below it ("East Sum of Sales").
    fn value_subtotals(&self, col: usize, indent: u8, label: &str, prefix: &[u32], out: &mut Vec<Line>) {
        for (vi, name) in self.val_names.iter().enumerate() {
            out.push(Line {
                kind: LineKind::Subtotal,
                leaf: false,
                path: prefix.to_vec(),
                values: true,
                labels: vec![(col, Value::text(caption(label, name)), indent, None)],
                vi: Some(vi),
            });
        }
    }

    /// The Σ Values level at row field depth `depth`: one item per value field, each followed by
    /// the row fields below it (`nodes`) or, innermost, holding that value.
    fn flatten_values(&self, nodes: &[Node], depth: usize, prefix: &mut Vec<u32>, repeat: &mut Vec<Label>, out: &mut Vec<Line>) {
        let (col, indent) = self.level_cell(depth);
        for (vi, name) in self.val_names.iter().enumerate() {
            let mut labels = repeat.clone();
            labels.push((col, Value::text(name.as_str()), indent, None));
            let leaf = nodes.is_empty();
            out.push(Line { kind: LineKind::Item(!leaf), leaf, path: prefix.clone(), values: leaf, labels, vi: Some(vi) });
            if !leaf {
                self.flatten(nodes, depth, Some(vi), prefix, repeat, out);
            }
        }
    }

    /// Compact and Outline rows. `repeat` holds the labels of enclosing items repeated on each
    /// row (Outline, Repeat Item Labels).
    pub(super) fn flatten(
        &self,
        nodes: &[Node],
        depth: usize,
        vi: Option<usize>,
        prefix: &mut Vec<u32>,
        repeat: &mut Vec<Label>,
        out: &mut Vec<Line>,
    ) {
        if self.values_here(depth, vi) {
            self.flatten_values(nodes, depth, prefix, repeat, out);
            return;
        }
        let n = self.rows.len();
        let outline = self.pt.layout == PivotLayout::Outline;
        let field = self.rows.get(depth);
        let subtotals = shows_subtotals(self.pt, field);
        // Σ Values still to come below this level: totals need one line per value field.
        let values_below = vi.is_none() && self.vpos.is_some();
        let (col, indent) = self.level_cell(depth + usize::from(vi.is_some() && self.vpos.is_some()));
        for node in nodes {
            prefix.push(node.item);
            let (v, fmt, label, shown) = self.label_cell(depth, node.item);
            let collapsed = depth + 1 < n && field.is_some_and(|f| is_collapsed(f, &label));
            let leaf = depth + 1 >= n || collapsed || node.children.is_empty();
            let mut labels = repeat.clone();
            labels.push((col, v.clone(), indent, fmt.clone()));
            let pushed = !leaf && outline && field.is_some_and(|f| f.repeat_labels);
            if leaf && !values_below {
                out.push(Line { kind: LineKind::Item(depth + 1 < n), leaf: true, path: prefix.clone(), values: true, labels, vi });
            } else if leaf {
                out.push(Line { kind: LineKind::Item(true), leaf: false, path: prefix.clone(), values: false, labels, vi });
                // Outline gives each level its own column, so the captions go in the Values
                // column even when the levels between are collapsed away.
                let level = if outline { self.vpos.unwrap_or(depth + 1) } else { depth + 1 };
                self.flatten_values(&[], level, prefix, repeat, out);
            } else if values_below {
                // Subtotals per value field, below the group (one line can't hold them all).
                out.push(Line { kind: LineKind::Item(true), leaf: false, path: prefix.clone(), values: false, labels, vi });
                if pushed {
                    repeat.push((col, v, indent, fmt));
                }
                self.flatten(&node.children, depth + 1, None, prefix, repeat, out);
                if pushed {
                    repeat.pop();
                }
                if subtotals {
                    self.value_subtotals(col, indent, &shown, prefix, out);
                }
            } else {
                let top = subtotals && self.pt.subtotals_top;
                out.push(Line { kind: LineKind::Item(true), leaf: false, path: prefix.clone(), values: top, labels, vi });
                if pushed {
                    repeat.push((col, v, indent, fmt));
                }
                self.flatten(&node.children, depth + 1, vi, prefix, repeat, out);
                if pushed {
                    repeat.pop();
                }
                if subtotals && !self.pt.subtotals_top {
                    out.push(Line {
                        kind: LineKind::Subtotal,
                        leaf: false,
                        path: prefix.clone(),
                        values: true,
                        labels: vec![(col, Value::text(caption(&shown, "Total")), indent, None)],
                        vi,
                    });
                }
            }
            prefix.pop();
        }
    }

    /// Tabular form of [`Self::flatten_values`]: the first line also carries the parents' labels.
    fn flatten_tabular_values(
        &self,
        nodes: &[Node],
        depth: usize,
        prefix: &mut Vec<u32>,
        pending: &[Label],
        repeat: &mut Vec<Label>,
        out: &mut Vec<Line>,
    ) {
        for (vi, name) in self.val_names.iter().enumerate() {
            let mut labels: Vec<Label> = if vi == 0 { pending.to_vec() } else { repeat.clone() };
            labels.push((depth, Value::text(name.as_str()), 0, None));
            if nodes.is_empty() {
                out.push(Line { kind: LineKind::Item(false), leaf: true, path: prefix.clone(), values: true, labels, vi: Some(vi) });
            } else {
                self.flatten_tabular(nodes, depth, Some(vi), prefix, &labels, repeat, out);
            }
        }
    }

    /// Tabular rows: an item's label sits on its first child's row (`pending`); `repeat` holds
    /// the labels of enclosing items repeated on the other rows (Repeat Item Labels).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn flatten_tabular(
        &self,
        nodes: &[Node],
        depth: usize,
        vi: Option<usize>,
        prefix: &mut Vec<u32>,
        pending: &[Label],
        repeat: &mut Vec<Label>,
        out: &mut Vec<Line>,
    ) {
        if self.values_here(depth, vi) {
            self.flatten_tabular_values(nodes, depth, prefix, pending, repeat, out);
            return;
        }
        let n = self.rows.len();
        let field = self.rows.get(depth);
        let values_below = vi.is_none() && self.vpos.is_some();
        let col = depth + usize::from(vi.is_some() && self.vpos.is_some());
        for (i, node) in nodes.iter().enumerate() {
            prefix.push(node.item);
            let (v, fmt, label, shown) = self.label_cell(depth, node.item);
            let mut labels: Vec<Label> = if i == 0 { pending.to_vec() } else { repeat.clone() };
            labels.push((col, v.clone(), 0, fmt.clone()));
            let collapsed = depth + 1 < n && field.is_some_and(|f| is_collapsed(f, &label));
            if depth + 1 >= n || collapsed || node.children.is_empty() {
                if values_below {
                    self.flatten_tabular_values(&[], self.vpos.unwrap_or(depth + 1), prefix, &labels, repeat, out);
                } else {
                    out.push(Line { kind: LineKind::Item(false), leaf: true, path: prefix.clone(), values: true, labels, vi });
                }
            } else {
                let pushed = field.is_some_and(|f| f.repeat_labels);
                if pushed {
                    repeat.push((col, v, 0, fmt));
                }
                self.flatten_tabular(&node.children, depth + 1, vi, prefix, &labels, repeat, out);
                if pushed {
                    repeat.pop();
                }
                let subtotals = shows_subtotals(self.pt, field);
                if subtotals && values_below {
                    self.value_subtotals(col, 0, &shown, prefix, out);
                } else if subtotals {
                    out.push(Line {
                        kind: LineKind::Subtotal,
                        leaf: false,
                        path: prefix.clone(),
                        values: true,
                        labels: vec![(col, Value::text(caption(&shown, "Total")), 0, None)],
                        vi,
                    });
                }
            }
            prefix.pop();
        }
    }
}

pub(super) fn flatten_cols(
    nodes: &[Node],
    depth: usize,
    fields: &[&PivotField],
    items: &[FieldItems],
    pt: &PivotTable,
    prefix: &mut Vec<u32>,
    out: &mut Vec<ColSpec>,
) {
    let n = fields.len();
    let field = fields.get(depth);
    for node in nodes {
        prefix.push(node.item);
        let label = items.get(depth).map(|fi| fi.label(node.item)).unwrap_or_default();
        let collapsed = depth + 1 < n && field.is_some_and(|f| is_collapsed(f, &label));
        if depth + 1 >= n || collapsed || node.children.is_empty() {
            out.push(ColSpec { kind: ColKind::Leaf, path: prefix.clone() });
        } else {
            flatten_cols(&node.children, depth + 1, fields, items, pt, prefix, out);
            if shows_subtotals(pt, field) {
                out.push(ColSpec { kind: ColKind::Subtotal, path: prefix.clone() });
            }
        }
        prefix.pop();
    }
}

pub(super) type AggMap = HashMap<(Vec<u32>, Vec<u32>), Vec<Acc>>;

/// Where a value field's numbers come from.
#[derive(Clone, Copy)]
pub(super) enum ValSrc {
    /// A source column.
    Col(usize),
    /// A calculated field (index into the PivotTable's calculated fields).
    Calc(usize),
}

/// True when `col_groups` distinct column leaves (plus the grand-total column) times `values` value fields
/// (at least one data column per group) already exceed the sheet width. This is a lower bound on the final column count.
pub(super) fn data_cols_exceed_sheet(col_groups: usize, grand_total: bool, values: usize) -> bool {
    (col_groups + usize::from(grand_total)).saturating_mul(values.max(1)) > MAX_COLS as usize
}

// ---------------------------------------------------------------- styling and writing

/// Colours for a PivotTable style name (our own palette, keyed by the familiar
/// `PivotStyleLight1…28 / Medium1…28 / Dark1…28` names).
pub(super) struct Look {
    header_fill: Color,
    header_font: Color,
    line: Color,
    filter_fill: Color,
}

pub(super) fn look(style: &str) -> Look {
    let rest = style.strip_prefix("PivotStyle").unwrap_or(style);
    let (fam, n) = ["Light", "Medium", "Dark"]
        .iter()
        .find_map(|f| rest.strip_prefix(f).map(|num| (*f, num.parse::<u32>().unwrap_or(16))))
        .unwrap_or(("Light", 16));
    let k = n.saturating_sub(1) % 7;
    let acc = if k == 0 { None } else { Some(3 + k as u8) };
    let tone = |tint: i16| match acc {
        Some(a) => Color::Theme(a, tint),
        None => Color::Theme(1, tint.clamp(-1000, 1000)),
    };
    match fam {
        "Dark" => Look { header_fill: Color::Theme(1, 0), header_font: Color::Theme(0, 0), line: tone(0), filter_fill: tone(600) },
        "Medium" => Look { header_fill: tone(0), header_font: Color::Theme(0, 0), line: tone(0), filter_fill: tone(800) },
        _ => Look { header_fill: tone(800), header_font: Color::Auto, line: tone(400), filter_fill: tone(800) },
    }
}

pub(super) fn cell_style(lk: &Look, rk: RowKind, cell: &OutCell, last_header: bool) -> Style {
    let mut s = Style::default();
    match rk {
        RowKind::Header => {
            s.font.bold = true;
            s.fill = Fill::solid(lk.header_fill);
            s.font.color = lk.header_font;
            if last_header {
                s.borders.bottom = BorderLine { style: BorderStyle::Thin, color: lk.line };
            }
        }
        RowKind::Filter => {
            s.fill = Fill::solid(lk.filter_fill);
            s.font.bold = last_header;
        }
        RowKind::Item(parent) => s.font.bold = parent,
        RowKind::Subtotal => s.font.bold = true,
        RowKind::Grand => {
            s.font.bold = true;
            s.borders.top = BorderLine { style: BorderStyle::Thin, color: lk.line };
        }
        RowKind::Placeholder => {
            s.font.italic = true;
            s.font.color = Color::Theme(1, 500);
        }
        RowKind::Blank => {}
    }
    if matches!(cell.kind, CellKind::RowLabel | CellKind::ColLabel | CellKind::Subtotal | CellKind::GrandTotal) && !cell.value.is_number() {
        s.align.h = HAlign::Left;
    }
    if matches!(cell.kind, CellKind::RowLabel | CellKind::ColLabel) && cell.value.is_number() {
        s.align.h = HAlign::Left;
    }
    s.align.indent = cell.indent.min(15);
    if let Some(f) = &cell.num_fmt {
        s.num_fmt = NumFmt::new(f);
    }
    s
}

/// A report cell in a custom style from the file: the style's whole-table format, then its column
/// and row stripes on a body line, then the format of the cell's part over it (what the part states
/// wins, a bold turned off too). A part the style doesn't set stays plain, as in Excel; the report
/// filters take no whole-table format. `body`: the line's place among the body lines (items and
/// subtotals), counted from the first. The layout's alignment, indent and number format are kept.
pub(super) fn custom_cell_style(cs: &CustomParts, rk: RowKind, body: Option<usize>, col: usize, laid: Style) -> Style {
    if rk == RowKind::Placeholder {
        return laid;
    }
    let mut s = Style::default();
    let part = match rk {
        RowKind::Filter if col == 0 => Some("pageFieldLabels"),
        RowKind::Filter => Some("pageFieldValues"),
        RowKind::Header => Some("headerRow"),
        RowKind::Item(true) => Some("firstRowSubheading"),
        RowKind::Subtotal => Some("firstSubtotalRow"),
        RowKind::Grand => Some("totalRow"),
        _ => None,
    };
    let whole = (rk != RowKind::Filter).then_some("wholeTable");
    let col_stripe = body.and(cs.col_stripes).map(|sizes| stripe(col, sizes, "firstColumnStripe", "secondColumnStripe"));
    let row_stripe = body.zip(cs.row_stripes).map(|(line, sizes)| stripe(line, sizes, "firstRowStripe", "secondRowStripe"));
    for e in whole.into_iter().chain(col_stripe).chain(row_stripe).chain(part).filter_map(|k| cs.part(k)) {
        lay_over(&mut s, e);
    }
    Style { align: laid.align, num_fmt: laid.num_fmt, ..s }
}

/// The stripe at place `at`: the first stripe covers `sizes[0]` places, the second the next
/// `sizes[1]`, and so on in turn.
fn stripe(at: usize, sizes: [u32; 2], first: &'static str, second: &'static str) -> &'static str {
    let cycle = sizes[0] as usize + sizes[1] as usize;
    if at % cycle.max(1) < sizes[0] as usize { first } else { second }
}

/// The parts of a custom style that a report paints.
const CUSTOM_PARTS: [&str; 11] = [
    "wholeTable",
    "firstColumnStripe",
    "secondColumnStripe",
    "firstRowStripe",
    "secondRowStripe",
    "headerRow",
    "totalRow",
    "firstRowSubheading",
    "firstSubtotalRow",
    "pageFieldLabels",
    "pageFieldValues",
];

/// The formats a report paints with, from the custom PivotTable style it names: one per part, and
/// the sizes of the stripes the PivotTable shows.
pub(super) struct CustomParts {
    parts: Vec<(&'static str, Style)>,
    /// Lines of the first and second row stripes, when the PivotTable shows row stripes.
    row_stripes: Option<[u32; 2]>,
    /// Columns of the first and second column stripes, when the PivotTable shows column stripes.
    col_stripes: Option<[u32; 2]>,
}

impl CustomParts {
    /// The parts of the custom PivotTable style `pt` names, if the workbook has it.
    pub(super) fn of(wb: &gridcraft_model::Workbook, pt: &PivotTable) -> Option<Self> {
        let all = &wb.custom_table_styles;
        let style = all.pivot_style(&pt.style)?;
        let sizes = |first, second| [CustomTableStyles::stripe_size(style, first), CustomTableStyles::stripe_size(style, second)];
        Some(Self {
            parts: CUSTOM_PARTS.iter().filter_map(|k| Some((*k, all.element(style, k)?.clone()))).collect(),
            row_stripes: pt.show_row_stripes.then(|| sizes("firstRowStripe", "secondRowStripe")),
            col_stripes: pt.show_col_stripes.then(|| sizes("firstColumnStripe", "secondColumnStripe")),
        })
    }

    fn part(&self, kind: &str) -> Option<&Style> {
        self.parts.iter().find(|(k, _)| *k == kind).map(|(_, s)| s)
    }
}

/// Each report line's place among the body lines (item and subtotal lines), counted from the
/// first; `None` for any other line.
pub(super) fn body_lines(kinds: &[RowKind]) -> Vec<Option<usize>> {
    let first = kinds.iter().position(|k| matches!(k, RowKind::Item(_) | RowKind::Subtotal | RowKind::Grand));
    kinds
        .iter()
        .enumerate()
        .map(|(ri, k)| match (k, first) {
            (RowKind::Item(_) | RowKind::Subtotal, Some(f)) => Some(ri - f),
            _ => None,
        })
        .collect()
}

/// Puts what the differential format `e` states over `s`: its fill, font colour and borders when
/// set, and bold, italic, strike and underline when set or stated off.
fn lay_over(s: &mut Style, e: &Style) {
    if e.fill.pattern != gridcraft_model::PatternType::None {
        s.fill = e.fill;
    }
    if e.font.color != Color::Auto {
        s.font.color = e.font.color;
    }
    let st = &e.dxf_stated;
    if e.font.bold || st.bold {
        s.font.bold = e.font.bold;
    }
    if e.font.italic || st.italic {
        s.font.italic = e.font.italic;
    }
    if e.font.strike || st.strike {
        s.font.strike = e.font.strike;
    }
    if e.font.underline != gridcraft_model::Underline::None || st.underline {
        s.font.underline = e.font.underline;
    }
    let b = &mut s.borders;
    for (dst, src) in [(&mut b.left, e.borders.left), (&mut b.right, e.borders.right), (&mut b.top, e.borders.top), (&mut b.bottom, e.borders.bottom)]
    {
        if !src.is_none() {
            *dst = src;
        }
    }
}

/// A cell's own style with the report style `report` under it, as Excel shows a PivotTable style
/// beneath a cell's formatting: the report's fill, font colour, borders, bold, italic, strike and
/// underline show where the cell sets none. `plain`, the font colour of unformatted cells, sets
/// none. The rest (number format, alignment, font face and size) stays the cell's.
pub(super) fn under_cell(own: &Style, report: Style, plain: Color) -> Style {
    let mut top = own.clone();
    if top.font.color == plain {
        top.font.color = Color::Auto;
    }
    let mut laid = report;
    lay_over(&mut laid, &top);
    let mut s = own.clone();
    s.fill = laid.fill;
    // The style has no diagonals: the cell keeps its own.
    s.borders = gridcraft_model::Borders { diag_down: own.borders.diag_down, diag_up: own.borders.diag_up, ..laid.borders };
    if laid.font.color != Color::Auto {
        s.font.color = laid.font.color;
    }
    s.font.bold = laid.font.bold;
    s.font.italic = laid.font.italic;
    s.font.strike = laid.font.strike;
    s.font.underline = laid.font.underline;
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captions_cut_a_long_parent_label() {
        assert_eq!(caption("East", "Total"), "East Total");
        let long = "é".repeat(100_000);
        let c = caption(&long, "Sum of Sales");
        assert_eq!(c.chars().count(), MAX_CAPTION_LABEL_CHARS + " Sum of Sales".len());
        assert!(c.ends_with(" Sum of Sales"));
    }
}
