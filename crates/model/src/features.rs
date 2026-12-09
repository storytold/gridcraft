//! Sheet features beyond cells: tables, conditional formatting, data validation, comments,
//! hyperlinks, charts, images, autofilter, print settings.

use gridcraft_core::{CellRef, RangeRef};
use serde::{Deserialize, Serialize};

use crate::style::{Color, Style};

pub use gridcraft_shapes::ShapePreset;

/// The preset an `a:prstGeom/@prst` token names, if it is one of the ECMA-376 [`ShapePreset`]s.
pub fn preset_from_xml_name(name: &str) -> Option<ShapePreset> {
    ShapePreset::ALL.iter().copied().find(|preset| preset.xml_name() == name)
}

mod pivot;
mod print;

pub use pivot::{
    PIVOT_INDEXER, PivotCalcField, PivotDataCell, PivotDateGroup, PivotField, PivotFilter, PivotFunc, PivotIndexer, PivotItemRef, PivotLayout,
    PivotLookup, PivotScopeItem, PivotShowAs, PivotSort, PivotTable, PivotValue, pivot_key,
};
pub use print::{EditRange, HfPage, LineInfo, Orientation, PageOrder, PrintSettings, SheetProtection, password_hash};

// ---------------------------------------------------------------- tables

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TotalsFn {
    #[default]
    None,
    Average,
    Count,
    CountNums,
    Max,
    Min,
    Sum,
    StdDev,
    Var,
    Custom,
}

impl TotalsFn {
    /// SUBTOTAL function number.
    pub fn subtotal_code(&self) -> Option<u32> {
        Some(match self {
            TotalsFn::Average => 101,
            TotalsFn::Count => 103,
            TotalsFn::CountNums => 102,
            TotalsFn::Max => 104,
            TotalsFn::Min => 105,
            TotalsFn::Sum => 109,
            TotalsFn::StdDev => 107,
            TotalsFn::Var => 110,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TableColumn {
    pub name: String,
    pub totals: TotalsFn,
    /// Totals row label (first column) or custom formula.
    pub totals_label: Option<String>,
    /// Calculated column formula.
    pub formula: Option<String>,
    /// `uniqueName`: the name XML maps know the column by.
    #[serde(default)]
    pub unique_name: Option<String>,
    /// `queryTableFieldId`: the field of the table's query table this column shows. It moves with
    /// the column; inserted columns have none.
    #[serde(default)]
    pub query_field_id: Option<u32>,
    /// Binding to an element of an XML map. It moves with the column and goes when the column is
    /// deleted; inserted columns are unmapped.
    #[serde(default)]
    pub xml: Option<XmlColumnPr>,
}

/// A table column's binding to an XML map (`<xmlColumnPr>`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct XmlColumnPr {
    pub map_id: u32,
    pub xpath: String,
    /// `xmlDataType` as written in the file (`string`, `boolean`, `integer`…).
    pub data_type: String,
    pub denormalized: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Table {
    pub id: u32,
    pub name: String,
    /// Whole table including header and totals rows.
    pub range: RangeRef,
    pub header_row: bool,
    pub totals_row: bool,
    pub columns: Vec<TableColumn>,
    pub style: String,
    pub banded_rows: bool,
    pub banded_cols: bool,
    pub first_col: bool,
    pub last_col: bool,
    pub filter_button: bool,
    /// Criteria of the table's AutoFilter (column offset within the table → criterion). With
    /// criteria present, hidden data rows are filtered out rather than hidden by hand, which
    /// SUBTOTAL distinguishes.
    #[serde(default)]
    pub filter: Vec<(u32, FilterCriterion)>,
    /// `tableType` when it isn't a plain worksheet table: `xml` for a table bound to an XML map.
    #[serde(default)]
    pub table_type: Option<String>,
    /// The connection (`xl/connections.xml`) an XML table is bound through.
    #[serde(default)]
    pub connection_id: Option<u32>,
    /// The XML of the table's query table part (`xl/queryTables/…`), kept as read so the table
    /// stays attached to its data connection. Never refreshed.
    #[serde(default)]
    pub query_table: Option<String>,
}

impl Table {
    pub fn data_range(&self) -> Option<RangeRef> {
        let r0 = self.range.start.row + self.header_row as u32;
        let r1 = self.range.end.row.checked_sub(self.totals_row as u32)?;
        if r1 < r0 {
            return None;
        }
        Some(RangeRef::new(CellRef::new(r0, self.range.start.col), CellRef::new(r1, self.range.end.col)))
    }
    pub fn header_range(&self) -> Option<RangeRef> {
        self.header_row.then(|| RangeRef::new(self.range.start, CellRef::new(self.range.start.row, self.range.end.col)))
    }
    pub fn totals_range(&self) -> Option<RangeRef> {
        self.totals_row.then(|| RangeRef::new(CellRef::new(self.range.end.row, self.range.start.col), self.range.end))
    }
    pub fn column_index(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c.name.eq_ignore_ascii_case(name))
    }
}

// ---------------------------------------------------------------- conditional formatting

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CfOperator {
    Between,
    NotBetween,
    Equal,
    NotEqual,
    Greater,
    Less,
    GreaterOrEqual,
    LessOrEqual,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum CfValueKind {
    Min,
    Max,
    Number(f64),
    Percent(f64),
    Percentile(f64),
    Formula(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum CfRule {
    /// Cell value compared with one or two formulas.
    CellIs {
        op: CfOperator,
        a: String,
        b: Option<String>,
        style: Box<Style>,
    },
    /// Custom formula (relative to the top-left cell of the range).
    Expression {
        formula: String,
        style: Box<Style>,
    },
    ContainsText {
        text: String,
        style: Box<Style>,
    },
    NotContainsText {
        text: String,
        style: Box<Style>,
    },
    BeginsWith {
        text: String,
        style: Box<Style>,
    },
    EndsWith {
        text: String,
        style: Box<Style>,
    },
    Blanks {
        style: Box<Style>,
    },
    NoBlanks {
        style: Box<Style>,
    },
    Errors {
        style: Box<Style>,
    },
    NoErrors {
        style: Box<Style>,
    },
    Duplicate {
        style: Box<Style>,
    },
    Unique {
        style: Box<Style>,
    },
    /// Top/bottom N or N percent.
    Top10 {
        bottom: bool,
        percent: bool,
        rank: u32,
        style: Box<Style>,
    },
    AboveAverage {
        below: bool,
        equal: bool,
        std_dev: u8,
        style: Box<Style>,
    },
    /// `yesterday`, `today`, `tomorrow`, `last7Days`, `lastWeek`, `thisWeek`, `nextWeek`, `lastMonth`, `thisMonth`, `nextMonth`.
    TimePeriod {
        period: String,
        style: Box<Style>,
    },
    ColorScale {
        stops: Vec<(CfValueKind, Color)>,
    },
    DataBar {
        min: CfValueKind,
        max: CfValueKind,
        color: Color,
        gradient: bool,
        show_value: bool,
    },
    /// Icon set name (`3Arrows`, `3TrafficLights1`, `4Rating`, `5Quarters`…).
    IconSet {
        set: String,
        thresholds: Vec<CfValueKind>,
        reverse: bool,
        show_value: bool,
    },
}

impl CfRule {
    /// The formulas written for the rule's range's top-left cell (and read at each cell
    /// relative to it): a cell-value rule's values and an expression. What moving the rule
    /// re-hosts. Thresholds (colour scale, data bar, icon set) are read as written.
    pub fn relative_formulas_mut(&mut self) -> Vec<&mut String> {
        match self {
            CfRule::CellIs { a, b, .. } => std::iter::once(a).chain(b.as_mut()).collect(),
            CfRule::Expression { formula, .. } => vec![formula],
            _ => Vec::new(),
        }
    }

    /// [`CfRule::formulas_mut`], read only.
    pub fn formulas(&self) -> Vec<&String> {
        let kinds: Vec<&CfValueKind> = match self {
            CfRule::CellIs { a, b, .. } => return std::iter::once(a).chain(b.as_ref()).collect(),
            CfRule::Expression { formula, .. } => return vec![formula],
            CfRule::ColorScale { stops } => stops.iter().map(|(k, _)| k).collect(),
            CfRule::DataBar { min, max, .. } => vec![min, max],
            CfRule::IconSet { thresholds, .. } => thresholds.iter().collect(),
            _ => Vec::new(),
        };
        kinds
            .into_iter()
            .filter_map(|k| match k {
                CfValueKind::Formula(t) => Some(t),
                _ => None,
            })
            .collect()
    }

    /// All the rule's formulas, thresholds included: what an edit that moves references
    /// rewrites.
    pub fn formulas_mut(&mut self) -> Vec<&mut String> {
        let kinds: Vec<&mut CfValueKind> = match self {
            CfRule::CellIs { a, b, .. } => return std::iter::once(a).chain(b.as_mut()).collect(),
            CfRule::Expression { formula, .. } => return vec![formula],
            CfRule::ColorScale { stops } => stops.iter_mut().map(|(k, _)| k).collect(),
            CfRule::DataBar { min, max, .. } => vec![min, max],
            CfRule::IconSet { thresholds, .. } => thresholds.iter_mut().collect(),
            _ => Vec::new(),
        };
        kinds
            .into_iter()
            .filter_map(|k| match k {
                CfValueKind::Formula(t) => Some(t),
                _ => None,
            })
            .collect()
    }

    /// The differential style a matching rule applies; colour scales, data bars and icon sets have none.
    pub fn style(&self) -> Option<&Style> {
        match self {
            CfRule::CellIs { style, .. }
            | CfRule::Expression { style, .. }
            | CfRule::ContainsText { style, .. }
            | CfRule::NotContainsText { style, .. }
            | CfRule::BeginsWith { style, .. }
            | CfRule::EndsWith { style, .. }
            | CfRule::Blanks { style }
            | CfRule::NoBlanks { style }
            | CfRule::Errors { style }
            | CfRule::NoErrors { style }
            | CfRule::Duplicate { style }
            | CfRule::Unique { style }
            | CfRule::Top10 { style, .. }
            | CfRule::AboveAverage { style, .. }
            | CfRule::TimePeriod { style, .. } => Some(style),
            CfRule::ColorScale { .. } | CfRule::DataBar { .. } | CfRule::IconSet { .. } => None,
        }
    }
}

impl Validation {
    /// The validation's formulas (for its range's top-left cell).
    pub fn formulas_mut(&mut self) -> Vec<&mut String> {
        std::iter::once(&mut self.f1).chain(self.f2.as_mut()).collect()
    }

    /// [`Validation::formulas_mut`], read only.
    pub fn formulas(&self) -> Vec<&String> {
        std::iter::once(&self.f1).chain(self.f2.as_ref()).collect()
    }
}

/// Number of icons in an icon set (`3Arrows` → 3, `5Quarters` → 5), always 3 to 5.
pub fn icon_count(set: &str) -> usize {
    set.chars().next().and_then(|c| c.to_digit(10)).unwrap_or(3).clamp(3, 5) as usize
}

/// Excel's default icon-set thresholds: one per icon, the first being the lower bound,
/// then even percent steps (`0, 33, 67` for three icons).
pub fn default_icon_thresholds(set: &str) -> Vec<CfValueKind> {
    let k = icon_count(set);
    (0..k).map(|i| CfValueKind::Percent((i as f64 * 100.0 / k as f64).round())).collect()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CondFormat {
    pub ranges: Vec<RangeRef>,
    pub rule: CfRule,
    pub priority: u32,
    pub stop_if_true: bool,
}

// ---------------------------------------------------------------- data validation

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ValidationKind {
    #[default]
    Any,
    Whole,
    Decimal,
    List,
    Date,
    Time,
    TextLength,
    Custom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ErrorStyle {
    #[default]
    Stop,
    Warning,
    Information,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Validation {
    pub ranges: Vec<RangeRef>,
    pub kind: ValidationKind,
    pub op: CfOperator,
    /// Formula 1 (list source: `"a,b,c"` literal list or `=$A$1:$A$5`).
    pub f1: String,
    pub f2: Option<String>,
    pub allow_blank: bool,
    pub in_cell_dropdown: bool,
    pub input_title: String,
    pub input_message: String,
    pub show_input: bool,
    pub error_title: String,
    pub error_message: String,
    pub error_style: ErrorStyle,
    pub show_error: bool,
}

impl Default for Validation {
    fn default() -> Self {
        Validation {
            ranges: vec![],
            kind: ValidationKind::Any,
            op: CfOperator::Between,
            f1: String::new(),
            f2: None,
            allow_blank: true,
            in_cell_dropdown: true,
            input_title: String::new(),
            input_message: String::new(),
            show_input: true,
            error_title: String::new(),
            error_message: String::new(),
            error_style: ErrorStyle::Stop,
            show_error: true,
        }
    }
}

// ---------------------------------------------------------------- comments, links

/// A note (classic comment) or a threaded comment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Comment {
    pub author: String,
    pub text: String,
    /// Replies of a threaded comment (author, text).
    pub replies: Vec<(String, String)>,
    pub threaded: bool,
    pub resolved: bool,
    pub visible: bool,
    /// Threaded comments: when the thread (first entry) and each reply were written, ISO 8601 as
    /// read from the file (`dT`); empty when unknown, e.g. for comments made here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dates: Vec<String>,
    /// Where the note's box sits and how big it is, as read from the file; `None` (a note made
    /// here, or a file without the shape) writes the default box next to the cell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_box: Option<NoteBox>,
}

/// A note box's place and size, from the note's VML shape: Excel's `<x:Anchor>` with its corners
/// stored relative to the note's cell, so the box moves with the note when rows or columns are
/// inserted or deleted, and the shape's width and height.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct NoteBox {
    /// Top-left corner: columns and rows from the note's cell (negative = left of or above it),
    /// then the pixel offset into that column and row.
    pub from: NoteCorner,
    /// Bottom-right corner, the same way.
    pub to: NoteCorner,
    /// The shape's width and height in points (the VML style's `width`/`height`), when given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_pt: Option<(f64, f64)>,
}

/// One corner of a [`NoteBox`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteCorner {
    pub col: i64,
    pub col_px: u32,
    pub row: i64,
    pub row_px: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hyperlink {
    /// URL, `mailto:`, a file path (`Book.xlsx`, `Book.xlsx#Sheet1!A2`), or an in-workbook location
    /// like `Sheet2!A1`.
    pub target: String,
    pub tooltip: Option<String>,
    /// The target is outside this workbook (Excel's "Existing File or Web Page"): a relationship in
    /// the file, not a `location`. A bare file name can't be told from a defined name by its text.
    #[serde(default)]
    pub external: bool,
}

// ---------------------------------------------------------------- drawing objects

/// How a floating object is pinned to the grid when its cells move or resize. Mirrors Excel's
/// Format ▸ Size and Properties ▸ Properties, stored in the file as the anchor's `editAs`:
/// `twoCell` (absent `editAs`), `oneCell` and `absolute`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AnchorMode {
    /// Move and size with cells (Excel's default; `<xdr:twoCellAnchor>`).
    #[default]
    MoveAndSize,
    /// Move but don't size with cells (`<xdr:twoCellAnchor editAs="oneCell">` / `<xdr:oneCellAnchor>`).
    MoveOnly,
    /// Don't move or size with cells (`editAs="absolute"` / `<xdr:absoluteAnchor>`).
    Absolute,
}

/// Position of a floating object: top-left cell plus offset, size in points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Anchor {
    pub cell: CellRef,
    pub dx: f32,
    pub dy: f32,
    pub width: f32,
    pub height: f32,
    /// How the object follows its anchor cell when rows/columns move (sort, insert, delete).
    #[serde(default)]
    pub mode: AnchorMode,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChartKind {
    #[default]
    ColumnClustered,
    ColumnStacked,
    ColumnStacked100,
    BarClustered,
    BarStacked,
    BarStacked100,
    Line,
    LineMarkers,
    LineStacked,
    LineStacked100,
    LineStacked100Markers,
    Pie,
    Doughnut,
    Area,
    AreaStacked,
    AreaStacked100,
    Scatter,
    ScatterLines,
    Bubble,
    Radar,
    Histogram,
    Pareto,
    Waterfall,
    Funnel,
    Treemap,
    Sunburst,
    BoxWhisker,
    Stock,
    Combo,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LegendPos {
    None,
    #[default]
    Bottom,
    Top,
    Left,
    Right,
}

/// Quartile calculation for a box & whisker series.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum QuartileMethod {
    #[default]
    Exclusive,
    Inclusive,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Series {
    /// Formula text for the series name (`Sheet1!$B$1`) or a literal.
    pub name: Option<String>,
    pub categories: Option<String>,
    pub values: String,
    /// X values for scatter / bubble sizes.
    pub bubble_sizes: Option<String>,
    pub color: Option<Color>,
    /// Combo charts: this series drawn as a line on the secondary axis.
    pub secondary: bool,
    pub kind: Option<ChartKind>,
    /// Draw line segments as a smoothed (spline) curve.
    #[serde(default)]
    pub smooth: bool,
    /// Box & whisker quartiles; Excel defaults to exclusive.
    #[serde(default)]
    pub quartiles: QuartileMethod,
    /// Trendlines fitted to this series (Excel allows several per series).
    #[serde(default)]
    pub trendlines: Vec<Trendline>,
    /// Number format of literal values (an array constant, such as a PivotChart's cached
    /// points). Values that reference cells use the cells' format instead.
    #[serde(default)]
    pub number_format: Option<String>,
    /// The categories are a multi-level block (a PivotChart's `multiLvlStrRef`): a column (or
    /// row) of cells per level, the innermost last. Only the innermost level is drawn, one
    /// label per point. The reference is kept, and XLSX saves it as a `multiLvlStrRef` with a
    /// cache of every level; a PivotChart reads that back with this flag set again.
    #[serde(default)]
    pub innermost_categories: bool,
}

/// Regression a trendline fits (`c:trendlineType`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrendlineKind {
    #[default]
    Linear,
    /// `y = c·e^(b·x)`.
    Exponential,
    /// `y = c·ln(x) + b`.
    Logarithmic,
    /// Polynomial of this order (2..=6).
    Polynomial(u8),
    /// `y = c·x^b`.
    Power,
    /// Average of this many consecutive points (2..=255).
    MovingAverage(u32),
}

/// DrawingML preset line dash (`a:prstDash`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LineDash {
    #[default]
    Solid,
    Dot,
    Dash,
    LgDash,
    DashDot,
    LgDashDot,
    LgDashDotDot,
    SysDash,
    SysDot,
    SysDashDot,
    SysDashDotDot,
}

/// A chart trendline (Add Chart Element ▸ Trendline, Format Trendline pane).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Trendline {
    pub kind: TrendlineKind,
    /// Custom name shown in the legend; `None` = automatic ("Linear (Sales)").
    pub name: Option<String>,
    /// Forecast past the last point, in x units (categories on a category axis).
    pub forward: f64,
    /// Forecast before the first point, in x units.
    pub backward: f64,
    /// Set Intercept: fixed y at x = 0 (linear, exponential, polynomial).
    pub intercept: Option<f64>,
    pub display_equation: bool,
    pub display_r_squared: bool,
    /// Line colour; `None` = the series colour.
    pub color: Option<Color>,
    /// Line width in points; `None` = default.
    pub width: Option<f32>,
    /// Line dash; `None` = default.
    pub dash: Option<LineDash>,
}

impl Trendline {
    /// Longest forward / backward forecast kept from a file or a command, in x units. Excel's own
    /// limit is unconfirmed; the renderer additionally bounds the forecast by the plot's slot budget.
    pub const MAX_FORECAST: f64 = 100_000.0;

    /// A forecast distance as stored: finite, not negative (NaN and infinity become 0) and at most
    /// [`Self::MAX_FORECAST`].
    pub fn clamp_forecast(v: f64) -> f64 {
        if v.is_finite() && v > 0.0 { v.min(Self::MAX_FORECAST) } else { 0.0 }
    }
}

/// Charts saved before `hole_size` existed were drawn with a 50% hole. New charts and charts read
/// from XLSX set 75 explicitly (Excel's default), so only a missing JSON field keeps the old look.
fn default_hole_size() -> u8 {
    50
}

/// Data labels show their value by default, so an absent option field means "shown".
fn default_true() -> bool {
    true
}

/// User overrides for a chart axis.
///
/// `minimum`, `maximum`, and `major_unit` are optional numeric-axis overrides; invalid or
/// incompatible values are ignored by the renderer. Logarithmic axes require positive bounds.
/// `major_tick` and `minor_tick` accept the DrawingML values `in`, `out`, and `cross`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartAxis {
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
    pub major_unit: Option<f64>,
    pub logarithmic: bool,
    pub reversed: bool,
    pub number_format: Option<String>,
    pub major_tick: Option<String>,
    pub minor_tick: Option<String>,
    pub minor_unit: Option<f64>,
    /// Display units (Format Axis ▸ Display units), the divisor applied to the axis labels
    /// (for example 1000 for thousands); `None` shows the values unscaled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_unit: Option<f64>,
    /// Whether the axis title shows the display unit's name ("Thousands").
    #[serde(default)]
    pub display_unit_label: bool,
    pub line: ChartStroke,
    pub tick_line: ChartStroke,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartStroke {
    /// Explicit RGBA color; `None` keeps the renderer's automatic color.
    pub color: Option<[u8; 4]>,
    /// Width in chart points; `None` keeps the automatic width and zero suppresses the stroke.
    pub width: Option<f32>,
}

/// DrawingML effects (`a:effectLst`) applied to one chart object.
///
/// Every member is optional; an all-default block means "no effects, use the renderer's defaults"
/// and is omitted from JSON. Lengths are chart points and angles are degrees clockwise.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartEffects {
    pub blur: Option<ChartBlur>,
    pub outer_shadow: Option<ChartShadow>,
    pub inner_shadow: Option<ChartShadow>,
    pub glow: Option<ChartGlow>,
    pub soft_edge: Option<ChartSoftEdge>,
    pub reflection: Option<ChartReflection>,
}

impl ChartEffects {
    /// Whether no effect is set; such a block renders like an absent one.
    pub fn is_default(&self) -> bool {
        self.blur.is_none()
            && self.outer_shadow.is_none()
            && self.inner_shadow.is_none()
            && self.glow.is_none()
            && self.soft_edge.is_none()
            && self.reflection.is_none()
    }
}

/// A Gaussian blur (`a:blur`); `radius` is in points.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartBlur {
    pub radius: f32,
}

/// An inner or outer shadow (`a:innerShdw` / `a:outerShdw`).
///
/// `alpha` is 0–100 percent opacity, `blur` and `distance` are in points, `direction` is degrees
/// clockwise from DrawingML's zero (3 o'clock), and `align` is one of `tl`, `t`, `tr`, `l`, `ctr`,
/// `r`, `bl`, `b`, `br`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartShadow {
    pub color: Option<[u8; 4]>,
    pub alpha: Option<u8>,
    pub blur: Option<f32>,
    pub distance: Option<f32>,
    pub direction: Option<f32>,
    pub align: Option<String>,
    pub rotate_with_shape: Option<bool>,
}

/// A glow (`a:glow`); `radius` is in points and `alpha` is 0–100 percent opacity.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartGlow {
    pub color: Option<[u8; 4]>,
    pub alpha: Option<u8>,
    pub radius: Option<f32>,
}

/// A soft (feathered) edge (`a:softEdge`); `radius` is in points.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartSoftEdge {
    pub radius: f32,
}

/// A mirrored reflection (`a:reflection`).
///
/// `blur`, `distance`, `start_pos`, and `end_pos` are in points, `size_x`/`size_y` are percentages
/// of the shape, `direction` is degrees clockwise, and the alpha endpoints are 0–100 percent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartReflection {
    pub blur: Option<f32>,
    pub start_alpha: Option<u8>,
    pub end_alpha: Option<u8>,
    pub start_pos: Option<f32>,
    pub end_pos: Option<f32>,
    pub distance: Option<f32>,
    pub direction: Option<f32>,
    pub size_x: Option<f32>,
    pub size_y: Option<f32>,
    pub rotate_with_shape: Option<bool>,
}

/// One stop of a chart gradient. `pos` is in permille (0 is the start, 1000 the end) and `alpha`
/// is 0–100 percent opacity when set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartGradientStop {
    pub pos: u16,
    pub color: [u8; 4],
    pub alpha: Option<u8>,
}

impl Default for ChartGradientStop {
    fn default() -> Self {
        Self { pos: 0, color: [0, 0, 0, 255], alpha: None }
    }
}

/// The predefined shapes a gradient path can take.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChartGradientPath {
    #[default]
    Linear,
    Circle,
    Rect,
    Shape,
}

/// A gradient fill: at least two stops, optionally a linear angle or a non-linear path.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartGradient {
    pub stops: Vec<ChartGradientStop>,
    /// Linear gradient angle in degrees clockwise; normalized to 0–360 by [`Self::sanitized`].
    pub angle: Option<f32>,
    /// Gradient shape; forced to [`ChartGradientPath::Linear`] when `angle` is set.
    pub path: Option<ChartGradientPath>,
}

impl ChartGradient {
    /// A two-stop gradient from `from` to `to`, suitable as a preset base.
    pub fn two_stop(from: [u8; 4], to: [u8; 4]) -> Self {
        Self {
            stops: vec![ChartGradientStop { pos: 0, color: from, alpha: None }, ChartGradientStop { pos: 1000, color: to, alpha: None }],
            angle: None,
            path: None,
        }
    }

    /// The gradient clamped to what can be rendered, or `None` when fewer than two stops remain.
    ///
    /// Stops are clamped to 0–1000 permille, stably sorted by position, deduplicated (the last
    /// stop at a position wins), and capped at ten. A finite angle is normalized to 0–360 and
    /// forces the linear path; a non-finite angle is dropped.
    pub fn sanitized(&self) -> Option<Self> {
        let mut stops: Vec<ChartGradientStop> =
            self.stops.iter().map(|stop| ChartGradientStop { pos: stop.pos.min(1000), color: stop.color, alpha: stop.alpha }).collect();
        stops.sort_by_key(|stop| stop.pos);
        stops.dedup_by(|next, kept| {
            let same = next.pos == kept.pos;
            if same {
                *kept = next.clone();
            }
            same
        });
        if stops.len() < 2 {
            return None;
        }
        stops.truncate(10);
        let angle = self.angle.filter(|angle| angle.is_finite()).map(|angle| angle.rem_euclid(360.0));
        Some(Self { stops, angle, path: if angle.is_some() { Some(ChartGradientPath::Linear) } else { self.path } })
    }
}

/// The DrawingML `a:pattFill@prst` preset names, in schema order.
pub const PATTERN_PRESETS: [&str; 54] = [
    "pct5",
    "pct10",
    "pct20",
    "pct25",
    "pct30",
    "pct40",
    "pct50",
    "pct60",
    "pct70",
    "pct75",
    "pct80",
    "pct90",
    "horz",
    "vert",
    "ltHorz",
    "ltVert",
    "dkHorz",
    "dkVert",
    "narHorz",
    "narVert",
    "dashHorz",
    "dashVert",
    "cross",
    "dnDiag",
    "upDiag",
    "ltDnDiag",
    "ltUpDiag",
    "dkDnDiag",
    "dkUpDiag",
    "wdDnDiag",
    "wdUpDiag",
    "dashDnDiag",
    "dashUpDiag",
    "diagCross",
    "smCheck",
    "lgCheck",
    "smGrid",
    "lgGrid",
    "dotGrid",
    "smConfetti",
    "lgConfetti",
    "horzBrick",
    "diagBrick",
    "solidDmnd",
    "openDmnd",
    "dotDmnd",
    "plaid",
    "sphere",
    "weave",
    "divot",
    "shingle",
    "wave",
    "trellis",
    "zigZag",
];

/// A preset pattern fill (`a:pattFill`): a [`PATTERN_PRESETS`] name drawn in `foreground` over
/// `background`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartPattern {
    /// The `a:pattFill@prst` token; [`Self::sanitized`] keeps only the known presets.
    pub preset: String,
    pub foreground: [u8; 4],
    pub background: [u8; 4],
}

impl Default for ChartPattern {
    fn default() -> Self {
        Self { preset: String::new(), foreground: [0, 0, 0, 255], background: [255, 255, 255, 255] }
    }
}

impl ChartPattern {
    /// The pattern when its preset is a known one, else `None`; the colours are kept as they are.
    pub fn sanitized(self) -> Option<Self> {
        PATTERN_PRESETS.contains(&self.preset.as_str()).then_some(self)
    }
}

/// How a picture fill repeats across the shape (`a:tile`).
///
/// Offsets are percentages of the picture and may be negative; scales are percentages where 100
/// keeps the picture's own size. [`Self::sanitized`] drops non-finite values and clamps the rest.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartTile {
    /// Horizontal offset in percent (−100 to 100).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset_x: Option<f32>,
    /// Vertical offset in percent (−100 to 100).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset_y: Option<f32>,
    /// Horizontal scale in percent (0 to 100).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_x: Option<f32>,
    /// Vertical scale in percent (0 to 100).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_y: Option<f32>,
    /// DrawingML `a:tile@algn` alignment token, such as `tl`, `ctr`, or `br`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
    /// DrawingML `a:tile@flip` token: `none`, `x`, `y`, or `xy`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror: Option<String>,
}

impl ChartTile {
    /// The tile clamped to what can be rendered, or `None` when nothing is set.
    ///
    /// Non-finite offsets and scales are dropped; offsets are clamped to −100–100 percent and
    /// scales to 0–100 percent. Empty alignment and mirror tokens are dropped.
    pub fn sanitized(self) -> Option<Self> {
        let token = |value: Option<String>| value.map(|value| value.trim().to_ascii_lowercase()).filter(|value| !value.is_empty());
        let tile = Self {
            offset_x: self.offset_x.and_then(|value| value.is_finite().then(|| value.clamp(-100.0, 100.0))),
            offset_y: self.offset_y.and_then(|value| value.is_finite().then(|| value.clamp(-100.0, 100.0))),
            scale_x: self.scale_x.and_then(|value| value.is_finite().then(|| value.clamp(0.0, 100.0))),
            scale_y: self.scale_y.and_then(|value| value.is_finite().then(|| value.clamp(0.0, 100.0))),
            align: token(self.align),
            mirror: token(self.mirror),
        };
        (tile != Self::default()).then_some(tile)
    }
}

/// A picture fill (`a:blipFill`): encoded image bytes, optionally cropped and tiled.
///
/// `data` uses the same shared, base64-in-JSON byte representation as [`Image::data`], so copies
/// of a workbook (undo steps included) keep sharing one payload.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartPictureFill {
    /// Encoded image bytes (PNG/JPEG/GIF/BMP/TIFF/EMF/WMF), base64 in JSON; shared like an
    /// [`Image`]'s bytes.
    #[serde(with = "crate::b64::shared")]
    pub data: std::sync::Arc<Vec<u8>>,
    /// The image's MIME type, one of `image/png`, `image/jpeg`, `image/gif`, `image/bmp`,
    /// `image/tiff`, `image/x-emf`, or `image/x-wmf`.
    pub mime: String,
    /// Opacity in percent (0–100); `None` is fully opaque.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alpha: Option<u8>,
    /// Tiling; `None` stretches the picture across the fill.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tile: Option<ChartTile>,
    /// Crop rectangle `[left, top, right, bottom]` in percent of the picture (0–100).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_rect: Option<[f32; 4]>,
}

impl ChartPictureFill {
    /// The fill clamped to what can be rendered, or `None` when it cannot: empty data or a MIME
    /// type other than `image/png|jpeg|gif|bmp|tiff|emf|wmf` (the `x-emf`/`x-wmf` spellings and
    /// `image/jpg` are accepted and normalized). Alpha is clamped to 0–100, tiling and the crop
    /// rectangle are sanitized, and non-finite crop values become 0.
    pub fn sanitized(self) -> Option<Self> {
        if self.data.is_empty() {
            return None;
        }
        let lower = self.mime.trim().to_ascii_lowercase();
        let mime = match lower.as_str() {
            "image/png" => "image/png",
            "image/jpeg" | "image/jpg" => "image/jpeg",
            "image/gif" => "image/gif",
            "image/bmp" => "image/bmp",
            "image/tiff" => "image/tiff",
            "image/emf" | "image/x-emf" => "image/x-emf",
            "image/wmf" | "image/x-wmf" => "image/x-wmf",
            _ => return None,
        }
        .to_string();
        let source_rect = self.source_rect.map(|rect| {
            let mut rect = rect.map(|value| if value.is_finite() { value.clamp(0.0, 100.0) } else { 0.0 });
            if rect[0] > rect[2] {
                rect.swap(0, 2);
            }
            if rect[1] > rect[3] {
                rect.swap(1, 3);
            }
            rect
        });
        Some(Self {
            data: self.data,
            mime,
            alpha: self.alpha.map(|alpha| alpha.min(100)),
            tile: self.tile.and_then(ChartTile::sanitized),
            source_rect,
        })
    }
}

/// Text overrides for one chart role, such as `title`, `x_axis`, or `legend`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartTextFormat {
    pub name: Option<String>,
    pub size: Option<f32>,
    pub color: Option<[u8; 4]>,
    /// Gradient fill; when present the solid `color` is ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gradient: Option<ChartGradient>,
    /// Pattern fill; when present the solid `color` and `gradient` are ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<ChartPattern>,
    /// Picture fill; when present the solid `color`, `gradient`, and `pattern` are ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<ChartPictureFill>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    /// Drawn in capitals (`cap="all"` in a file's text properties).
    #[serde(default)]
    pub caps: bool,
    /// Whether `cap` was explicitly stated in the XML; `cap="none"` resets capitals.
    #[serde(skip)]
    pub has_caps: bool,
    /// Effects written into the text's `a:effectLst`.
    #[serde(default, skip_serializing_if = "ChartEffects::is_default")]
    pub effects: ChartEffects,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartSurface {
    pub fill: Option<[u8; 4]>,
    /// Gradient fill; when present the solid `fill` is ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gradient: Option<ChartGradient>,
    /// Pattern fill; when present the solid `fill` and `gradient` are ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<ChartPattern>,
    /// Picture fill; when present the solid `fill`, `gradient`, and `pattern` are ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<ChartPictureFill>,
    pub border: Option<[u8; 4]>,
    pub border_width: Option<f32>,
    /// Effects written into the surface's `a:effectLst`.
    #[serde(default, skip_serializing_if = "ChartEffects::is_default")]
    pub effects: ChartEffects,
}

impl ChartSurface {
    /// Whether no fill, border, gradient, or effect is set; such a surface is omitted from JSON
    /// and renders like an absent one.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The solid fill that applies: a gradient, pattern, or picture, when present, replaces it.
    pub fn solid_fill(&self) -> Option<[u8; 4]> {
        if self.gradient.is_some() || self.pattern.is_some() || self.picture.is_some() { None } else { self.fill }
    }
}

/// Visual overrides for one point of a series; absent properties retain the series' own values.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartPointFormat {
    pub fill_color: Option<[u8; 4]>,
    /// Gradient fill; when present the solid `fill_color` is ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gradient: Option<ChartGradient>,
    /// Pattern fill; when present the solid `fill_color` and `gradient` are ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<ChartPattern>,
    pub line_color: Option<[u8; 4]>,
    pub line_width: Option<f32>,
    pub marker: Option<String>,
    pub marker_size: Option<f32>,
}

/// Visual overrides for one series; absent properties retain renderer or workbook defaults.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartSeriesFormat {
    pub line_width: Option<f32>,
    pub dashed: bool,
    pub no_line: bool,
    pub marker: Option<String>,
    pub marker_size: Option<f32>,
    pub border_width: Option<f32>,
    pub fill_color: Option<[u8; 4]>,
    /// Gradient fill; when present the solid `fill_color` is ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gradient: Option<ChartGradient>,
    /// Pattern fill; when present the solid `fill_color` and `gradient` are ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<ChartPattern>,
    /// Picture fill; when present the solid `fill_color`, `gradient`, and `pattern` are ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<ChartPictureFill>,
    /// The series' fill before an override was applied. Chartex keeps it so clearing the
    /// override restores the original automatic or explicit series colour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_fill_color: Option<Color>,
    pub line_color: Option<[u8; 4]>,
    pub marker_fill: Option<[u8; 4]>,
    pub marker_no_fill: bool,
    pub marker_border_color: Option<[u8; 4]>,
    pub marker_border_width: Option<f32>,
    pub smooth: Option<bool>,
    /// Effects written into the series' `a:effectLst`.
    #[serde(default, skip_serializing_if = "ChartEffects::is_default")]
    pub effects: ChartEffects,
    /// Per-point overrides (`c:dPt`), keyed by the point's position in the series data.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub points: std::collections::BTreeMap<u16, ChartPointFormat>,
    /// Per-point data-label overrides (`c:dLbls/c:dLbl`) that belong to this series alone. The
    /// same point index in another series keeps its own label; a chart-group `c:dLbls` remains
    /// in [`ChartDataLabels::points`].
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub label_points: std::collections::BTreeMap<u16, ChartPointLabels>,
}

impl ChartSeriesFormat {
    /// The override for the point at `index`, if any.
    pub fn point(&self, index: u16) -> Option<&ChartPointFormat> {
        self.points.get(&index)
    }

    /// The solid fill that applies: a gradient, pattern, or picture, when present, replaces it.
    pub fn solid_fill(&self) -> Option<[u8; 4]> {
        if self.gradient.is_some() || self.pattern.is_some() || self.picture.is_some() { None } else { self.fill_color }
    }
}

/// Overrides for one point's data label (Add Chart Element ▸ Data Labels, applied to a single
/// point). `delete` hides that point's label; the content flags are optional so an absent one
/// keeps the chart-group setting rather than turning it off.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartPointLabels {
    /// Hides this point's label without touching the chart-group settings.
    pub delete: bool,
    pub show_value: Option<bool>,
    pub show_series_name: Option<bool>,
    pub show_category_name: Option<bool>,
    pub show_percentage: Option<bool>,
    pub show_legend_key: Option<bool>,
    /// DrawingML label position; `None` keeps the chart-group default.
    pub position: Option<String>,
    /// Number format for this point's value; `None` keeps the chart-group format.
    pub number_format: Option<String>,
    pub fill: ChartSurface,
    pub text: ChartTextFormat,
}

/// The content and look of a chart's data labels (Add Chart Element ▸ Data Labels ▸ More
/// Options). [`Chart::data_labels`](crate::Chart) remains the master switch; these options apply
/// when it is on.
///
/// `position` holds a DrawingML label position (`center`, `insideEnd`, `insideBase`,
/// `outsideEnd`, `bestFit`, ...) and `number_format` an Excel number format; both are validated by
/// the writer, not here.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartDataLabels {
    #[serde(default = "default_true")]
    pub show_value: bool,
    pub show_series_name: bool,
    pub show_category_name: bool,
    pub show_percentage: bool,
    pub show_legend_key: bool,
    /// Separator between the shown parts; `None` uses Excel's default.
    pub separator: Option<String>,
    /// DrawingML label position; `None` keeps the chart kind's default.
    pub position: Option<String>,
    /// Number format for the values; `None` uses the series' own format.
    pub number_format: Option<String>,
    pub fill: ChartSurface,
    pub text: ChartTextFormat,
    /// Per-point label overrides (`c:dLbl`), keyed by the point's index in the series data. These
    /// are the chart group's overrides, which apply to that index in every series of the group;
    /// a series' own block lives in [`ChartSeriesFormat::label_points`].
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub points: std::collections::BTreeMap<u16, ChartPointLabels>,
}

impl Default for ChartDataLabels {
    fn default() -> Self {
        Self {
            show_value: true,
            show_series_name: false,
            show_category_name: false,
            show_percentage: false,
            show_legend_key: false,
            separator: None,
            position: None,
            number_format: None,
            fill: ChartSurface::default(),
            text: ChartTextFormat::default(),
            points: std::collections::BTreeMap::new(),
        }
    }
}

impl ChartDataLabels {
    /// Whether every option is at its default, which shows the value only.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Optional chart-wide, axis, series, and text formatting.
///
/// `series` is keyed by series index. Text roles inherit unspecified values from the `chart` role
/// through [`Self::text_style`]. Missing values otherwise leave rendering defaults in effect.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartFormat {
    /// Legend box fill and border (Format Legend ▸ Fill & Line).
    #[serde(default, skip_serializing_if = "ChartSurface::is_default")]
    pub legend: ChartSurface,
    /// Data label content and formatting; `None` keeps the chart kind's defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_label_options: Option<ChartDataLabels>,
    pub legend_overlay: bool,
    pub legend_position: Option<[f32; 2]>,
    pub trendline_label_position: Option<[f32; 2]>,
    pub text: std::collections::BTreeMap<String, ChartTextFormat>,
    pub horizontal_gridline: ChartStroke,
    pub vertical_gridline: ChartStroke,
    pub x_axis: ChartAxis,
    pub y_axis: ChartAxis,
    pub vertical_gridlines: bool,
    pub border_width: Option<f32>,
    pub series: std::collections::BTreeMap<usize, ChartSeriesFormat>,
    pub chart_area: ChartSurface,
    pub plot_area: ChartSurface,
    pub gap_width: Option<f32>,
    pub overlap: Option<f32>,
    /// Alt-text title, the drawing frame's `xdr:cNvPr@title` (Excel limits it to 255 characters).
    #[serde(default)]
    pub alt_title: Option<String>,
    /// Alt-text description, the drawing frame's `xdr:cNvPr@descr` (Excel limits it to 32767).
    #[serde(default)]
    pub alt_description: Option<String>,
    /// Marks the chart as decorative (`adec:decorative`, Office 2019+); such an object carries no
    /// description, so setting this clears `alt_description`.
    #[serde(default)]
    pub alt_decorative: bool,
}

impl ChartFormat {
    /// Whether every setting is at its default; alt text (all three fields included) makes it
    /// non-default.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The override for a point of `series`, created (with the series' format) when missing.
    pub fn point_mut(&mut self, series: usize, index: u16) -> &mut ChartPointFormat {
        self.series.entry(series).or_default().points.entry(index).or_default()
    }

    /// Drops a point override, then the series' format if nothing else is set.
    pub fn clear_point(&mut self, series: usize, index: u16) {
        if let Some(format) = self.series.get_mut(&series) {
            format.points.remove(&index);
            if *format == ChartSeriesFormat::default() {
                self.series.remove(&series);
            }
        }
    }

    /// Resolves a text role by taking its explicit properties, then falling back to `chart`.
    ///
    /// This is a shallow field-by-field merge; values absent from both roles remain unset so the
    /// renderer can apply role-specific defaults.
    pub fn text_style(&self, role: &str) -> ChartTextFormat {
        let base = self.text.get("chart").cloned().unwrap_or_default();
        let local = self.text.get(role).cloned().unwrap_or_default();
        // The four fill choices are one choice: a role that supplies its own colour, gradient,
        // pattern, or picture must not also inherit the chart's picture behind it.
        let local_fill = local.color.is_some() || local.gradient.is_some() || local.pattern.is_some() || local.picture.is_some();
        let (color, gradient, pattern, picture) = if local_fill {
            (local.color, local.gradient, local.pattern, local.picture)
        } else {
            (base.color, base.gradient, base.pattern, base.picture)
        };
        ChartTextFormat {
            name: local.name.or(base.name),
            size: local.size.or(base.size),
            color,
            gradient,
            pattern,
            picture,
            bold: local.bold.or(base.bold),
            italic: local.italic.or(base.italic),
            caps: if local.has_caps { local.caps } else { base.caps || local.caps },
            has_caps: local.has_caps || base.has_caps,
            effects: if local.effects.is_default() { base.effects } else { local.effects },
        }
    }
}

/// A chart's data table (`c:dTable`), independent of the chart legend.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartDataTable {
    pub show_keys: bool,
    pub horizontal_border: bool,
    pub vertical_border: bool,
    pub outline: bool,
}

impl Default for ChartDataTable {
    fn default() -> Self {
        Self { show_keys: true, horizontal_border: true, vertical_border: true, outline: true }
    }
}

/// The bevel applied to a 3-D shape's top or bottom face (`a:bevelT`/`a:bevelB`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BevelPreset {
    #[default]
    Circle,
    RelaxedInset,
    Cross,
    CoolSlant,
    Angle,
    SoftRound,
    Convex,
    Slope,
    Divot,
    Riblet,
    HardEdge,
    ArtDeco,
}

impl BevelPreset {
    /// The `a:bevelT@prst` name Excel writes.
    pub fn xml(self) -> &'static str {
        match self {
            BevelPreset::Circle => "circle",
            BevelPreset::RelaxedInset => "relaxedInset",
            BevelPreset::Cross => "cross",
            BevelPreset::CoolSlant => "coolSlant",
            BevelPreset::Angle => "angle",
            BevelPreset::SoftRound => "softRound",
            BevelPreset::Convex => "convex",
            BevelPreset::Slope => "slope",
            BevelPreset::Divot => "divot",
            BevelPreset::Riblet => "riblet",
            BevelPreset::HardEdge => "hardEdge",
            BevelPreset::ArtDeco => "artDeco",
        }
    }

    pub fn from_xml(name: &str) -> Option<Self> {
        Some(match name {
            "circle" => BevelPreset::Circle,
            "relaxedInset" => BevelPreset::RelaxedInset,
            "cross" => BevelPreset::Cross,
            "coolSlant" => BevelPreset::CoolSlant,
            "angle" => BevelPreset::Angle,
            "softRound" => BevelPreset::SoftRound,
            "convex" => BevelPreset::Convex,
            "slope" => BevelPreset::Slope,
            "divot" => BevelPreset::Divot,
            "riblet" => BevelPreset::Riblet,
            "hardEdge" => BevelPreset::HardEdge,
            "artDeco" => BevelPreset::ArtDeco,
            _ => return None,
        })
    }
}

/// A bevel's width and height in points (Excel's 0–1584 pt range).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bevel3d {
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub preset: BevelPreset,
}

impl Default for Bevel3d {
    fn default() -> Self {
        Self { width: 3.0, height: 3.0, preset: BevelPreset::Circle }
    }
}

/// A 3-D rotation in degrees (`a:rot` in a camera or light rig).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rotation3d {
    #[serde(default)]
    pub x: f32,
    #[serde(default)]
    pub y: f32,
    #[serde(default)]
    pub z: f32,
}

/// DrawingML 3-D shape properties (`a:sp3d`): bevels, material, extrusion and contour.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Sp3d {
    #[serde(default)]
    pub bevel_top: Option<Bevel3d>,
    #[serde(default)]
    pub bevel_bottom: Option<Bevel3d>,
    /// The `a:sp3d@prstMaterial` preset (`legacyMetal`, `matte`, `plastic`, `clear`, …).
    #[serde(default)]
    pub material: Option<String>,
    /// Extrusion height in points (`a:sp3d/a:extrusionH`, stored as EMU in XLSX).
    #[serde(default)]
    pub extrusion_height: Option<f32>,
    /// Contour width in points (`a:sp3d/a:contourW`, stored as EMU in XLSX).
    #[serde(default)]
    pub contour_width: Option<f32>,
    /// Z offset in points (`a:sp3d/a:z`).
    #[serde(default)]
    pub z: Option<f32>,
}

/// A light rig (`a:lightRig`): preset, direction and optional rotation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LightRig3d {
    pub rig: String,
    pub direction: String,
    #[serde(default)]
    pub rotation: Option<Rotation3d>,
}

impl Default for LightRig3d {
    fn default() -> Self {
        Self { rig: "threePt".into(), direction: "t".into(), rotation: None }
    }
}

/// A camera (`a:camera`): preset, field of view, zoom and rotation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Camera3d {
    pub preset: String,
    #[serde(default)]
    pub fov: Option<f32>,
    #[serde(default)]
    pub zoom: Option<f32>,
    #[serde(default)]
    pub rotation: Option<Rotation3d>,
}

impl Default for Camera3d {
    fn default() -> Self {
        Self { preset: "orthographicFront".into(), fov: None, zoom: None, rotation: None }
    }
}

/// A chart's 3-D scene (`a:scene3d`): camera, light rig and optional backdrop.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Scene3d {
    pub camera: Camera3d,
    pub light: LightRig3d,
    #[serde(default)]
    pub backdrop: Option<String>,
}

/// A chart's 3-D view (`c:view3D`): rotation in degrees, depth and perspective.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct View3d {
    /// Rotation about the horizontal axis, Excel's −90…90 elevation.
    pub rot_x: i16,
    /// Rotation about the vertical axis, Excel's 0…360.
    pub rot_y: i16,
    /// Rotation about the depth axis, −360…360.
    #[serde(default)]
    pub rot_z: i16,
    /// Depth as a percentage of the chart's width (Excel 20…2000).
    pub depth_percent: u16,
    /// Right-angle axes: draw the plot box without perspective.
    pub right_angle_axes: bool,
    /// Perspective in degrees (0…120), used when `right_angle_axes` is false.
    #[serde(default)]
    pub perspective: Option<u16>,
}

impl Default for View3d {
    fn default() -> Self {
        // Excel's 3-D column default: 15° elevation, 20° rotation, full depth.
        Self { rot_x: 15, rot_y: 20, rot_z: 0, depth_percent: 100, right_angle_axes: true, perspective: None }
    }
}

/// Everything that makes a chart three-dimensional: the view, the chart-area 3-D format and the
/// scene's camera/lighting. A chart with `None` is drawn flat.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Chart3d {
    pub view: View3d,
    #[serde(default)]
    pub format: Option<Sp3d>,
    #[serde(default)]
    pub scene: Option<Scene3d>,
    /// `c:shape` of a 3-D bar/column group: `box`, `cylinder`, `cone` (pointing up),
    /// `coneToMax` (pointing down) or `pyramid`.
    #[serde(default = "default_bar_shape")]
    pub bar_shape: String,
}

fn default_bar_shape() -> String {
    "box".into()
}

/// Preset materials offered by Excel's 3-D Format page.
pub const MATERIALS_3D: &[&str] = &[
    "legacyMatte",
    "legacyPlastic",
    "legacyMetal",
    "legacyWireframe",
    "matte",
    "plastic",
    "metal",
    "warmMatte",
    "translucentPowder",
    "powder",
    "clear",
    "flat",
    "softmetal",
];

/// Light rigs offered by Excel's 3-D Format page.
pub const LIGHT_RIGS_3D: &[&str] = &[
    "threePt",
    "balanced",
    "brightRoom",
    "chorus",
    "contrasting",
    "flat",
    "flood",
    "freezing",
    "glow",
    "harsh",
    "morning",
    "soft",
    "sunrise",
    "sunset",
];

/// Light directions (`ST_LightRigDirection`).
pub const LIGHT_DIRECTIONS_3D: &[&str] = &["t", "tl", "tr", "b", "bl", "br", "l", "r"];

/// Camera presets (`ST_PresetCameraType`), the orthographic and perspective views Excel offers.
pub const CAMERA_PRESETS_3D: &[&str] = &[
    "orthographicFront",
    "perspectiveFront",
    "perspectiveLeft",
    "perspectiveRight",
    "perspectiveAbove",
    "perspectiveBelow",
    "perspectiveAboveLeftFacing",
    "perspectiveAboveRightFacing",
    "isometricTopUp",
    "isometricTopDown",
    "isometricBottomUp",
    "isometricBottomDown",
    "isometricLeftUp",
    "isometricLeftDown",
    "isometricRightUp",
    "isometricRightDown",
    "isometricOffAxis1Left",
    "isometricOffAxis1Right",
    "isometricOffAxis1Top",
    "isometricOffAxis2Left",
    "isometricOffAxis2Right",
    "isometricOffAxis2Top",
    "isometricOffAxis3Left",
    "isometricOffAxis3Right",
    "isometricOffAxis3Bottom",
    "isometricOffAxis4Left",
    "isometricOffAxis4Right",
    "isometricOffAxis4Bottom",
    "obliqueTop",
    "obliqueBottom",
    "obliqueLeft",
    "obliqueRight",
    "orthographicTop",
    "orthographicBottom",
    "orthographicLeft",
    "orthographicRight",
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chart {
    pub id: u32,
    pub kind: ChartKind,
    pub anchor: Anchor,
    pub title: Option<String>,
    pub series: Vec<Series>,
    pub legend: LegendPos,
    pub data_labels: bool,
    #[serde(default)]
    pub data_table: Option<ChartDataTable>,
    pub gridlines: bool,
    pub style: u32,
    /// Doughnut hole size as a percentage of the plot radius (Excel's 10–90 range). New charts and
    /// XLSX imports use Excel's 75; a document saved before this field existed reads as 50.
    #[serde(default = "default_hole_size")]
    pub hole_size: u8,
    /// Pie/doughnut first slice angle in degrees clockwise from 12 o'clock (0–359).
    #[serde(default)]
    pub first_slice_angle: u16,
    pub x_title: Option<String>,
    pub y_title: Option<String>,
    /// Source range when created from a selection (for Switch Row/Column).
    pub source: Option<String>,
    pub by_rows: bool,
    /// A PivotChart's PivotTable (`Sheet2!PivotTable1`): its series are rebuilt from the report
    /// whenever the PivotTable is refreshed or its layout changes.
    #[serde(default)]
    pub pivot: Option<String>,
    #[serde(default)]
    pub format: ChartFormat,
    /// Three-dimensional view and formatting (`c:view3D`, `a:scene3d`, `a:sp3d`). `None` draws
    /// the chart flat; a chart read from a 3-D chart part gains one even without `c:view3D`.
    #[serde(default)]
    pub three_d: Option<Chart3d>,
}

/// Whether a series of kind `b` can be drawn in a chart of kind `a` without making it a combo:
/// the same kind, or a line or 100% stacked line with or without markers, or a scatter with or
/// without lines.
pub fn same_family(a: ChartKind, b: ChartKind) -> bool {
    use ChartKind::*;
    a == b
        || matches!(
            (a, b),
            (Line | LineMarkers, Line | LineMarkers)
                | (LineStacked100 | LineStacked100Markers, LineStacked100 | LineStacked100Markers)
                | (Scatter | ScatterLines, Scatter | ScatterLines)
        )
}

/// The kind a combo chart's series `i` with its own kind `own` is drawn as.
fn combo_series_kind(own: Option<ChartKind>, i: usize) -> ChartKind {
    match own {
        // A combination chart's bars stand upright: its categories run across.
        Some(ChartKind::BarClustered) => ChartKind::ColumnClustered,
        Some(ChartKind::BarStacked) => ChartKind::ColumnStacked,
        Some(ChartKind::BarStacked100) => ChartKind::ColumnStacked100,
        // A combination chart is drawn on category axes: its pies, doughnuts, bubbles and chartex
        // kinds (histogram, waterfall, funnel, treemap, sunburst, box & whisker) as clustered
        // columns, its scatter and radar series as lines (a markers-only scatter with markers).
        Some(
            ChartKind::Pie
            | ChartKind::Doughnut
            | ChartKind::Bubble
            | ChartKind::Histogram
            | ChartKind::Waterfall
            | ChartKind::Funnel
            | ChartKind::Treemap
            | ChartKind::Sunburst
            | ChartKind::BoxWhisker,
        ) => ChartKind::ColumnClustered,
        Some(ChartKind::Scatter) => ChartKind::LineMarkers,
        Some(ChartKind::ScatterLines | ChartKind::Radar) => ChartKind::Line,
        Some(k) if k != ChartKind::Combo => k,
        _ if i == 0 => ChartKind::ColumnClustered,
        _ => ChartKind::Line,
    }
}

/// The types whose series on one pair of axes share one grouping (clustered or stacked).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Grouped {
    Column,
    Line,
    Area,
}

fn grouped(k: ChartKind) -> Option<Grouped> {
    use ChartKind::*;
    match k {
        ColumnClustered | ColumnStacked | ColumnStacked100 => Some(Grouped::Column),
        Line | LineMarkers | LineStacked | LineStacked100 | LineStacked100Markers => Some(Grouped::Line),
        Area | AreaStacked | AreaStacked100 => Some(Grouped::Area),
        _ => None,
    }
}

/// Kind `k` drawn in the grouping of `first`, the first series of its type on its axes: columns
/// and areas take its kind; a line is stacked when it is, stacked to 100% (keeping its own
/// markers) when it is, and unstacked (keeping its own markers) when it isn't.
fn regroup(k: ChartKind, first: ChartKind) -> ChartKind {
    use ChartKind::*;
    let marked = matches!(k, LineMarkers | LineStacked100Markers);
    match (grouped(k), first) {
        (Some(Grouped::Line), LineStacked) => LineStacked,
        (Some(Grouped::Line), LineStacked100 | LineStacked100Markers) => {
            if marked {
                LineStacked100Markers
            } else {
                LineStacked100
            }
        }
        (Some(Grouped::Line), _) => {
            if marked {
                LineMarkers
            } else {
                Line
            }
        }
        _ => first,
    }
}

impl Chart {
    /// The kind series `i` is drawn as, and saved as (the one rule the renderer and every file
    /// format share).
    ///
    /// In a combo chart: the series' own kind, else a column for the first series and a line
    /// for the rest. A combo is drawn on category axes, so bars stand upright as columns; pies,
    /// doughnuts, bubbles and chartex kinds are clustered columns; scatter series are lines with
    /// markers, and scatter-with-lines and radar series plain lines. The series of one type on
    /// one pair of axes share the first one's grouping (as Excel keeps them): a stacked column
    /// after a clustered one is clustered.
    ///
    /// In any other chart: the chart's kind, or the series' own kind where it is of the same
    /// family ([`same_family`]: a line's own markers, a scatter's own lines).
    pub fn series_kind(&self, i: usize) -> ChartKind {
        let own = self.series.get(i).and_then(|s| s.kind).filter(|k| *k != ChartKind::Combo);
        match (self.kind, own) {
            (ChartKind::Combo, own) => {
                let k = combo_series_kind(own, i);
                let Some(t) = grouped(k) else { return k };
                let secondary = self.series.get(i).is_some_and(|s| s.secondary);
                let first = self.series.iter().enumerate().take(i).find_map(|(j, s)| {
                    #[cfg(any(test, feature = "test-support"))]
                    work::visit();
                    let kj = combo_series_kind(s.kind, j);
                    (s.secondary == secondary && grouped(kj) == Some(t)).then_some(kj)
                });
                first.map_or(k, |f| regroup(k, f))
            }
            (k, Some(own)) if same_family(k, own) => own,
            (k, _) => k,
        }
    }

    /// The kind every series is drawn as ([`Chart::series_kind`]), in one pass.
    pub fn series_kinds(&self) -> Vec<ChartKind> {
        if self.kind != ChartKind::Combo {
            return (0..self.series.len()).map(|i| self.series_kind(i)).collect();
        }
        let mut firsts: Vec<(Grouped, bool, ChartKind)> = Vec::new();
        self.series
            .iter()
            .enumerate()
            .map(|(i, s)| {
                #[cfg(any(test, feature = "test-support"))]
                work::visit();
                let k = combo_series_kind(s.kind, i);
                let Some(t) = grouped(k) else { return k };
                match firsts.iter().find(|(ft, sec, _)| *ft == t && *sec == s.secondary) {
                    Some((_, _, f)) => regroup(k, *f),
                    None => {
                        firsts.push((t, s.secondary, k));
                        k
                    }
                }
            })
            .collect()
    }

    /// Sets the chart's kind and each series' own kind from the kinds a file draws its series
    /// as (XLSX chart groups, ODS `chart:class`), one per series in order; `empty` is the
    /// chart's kind when it has no series. Series of one family make a chart of the first's
    /// kind, a series keeping its own kind only where it differs (a line's own markers, a
    /// scatter's own lines); series of other families make a combination chart, every series
    /// keeping its kind, except that the series of one type on one pair of axes share the first
    /// one's grouping, as [`Chart::series_kinds`] draws and every format saves them (a stacked
    /// column after a clustered one on the same axes is kept clustered; on the other axes it
    /// stays stacked). Each series' own kind is then the kind it is drawn as. Set the series'
    /// axes (`secondary`) first.
    pub fn set_drawn_kinds(&mut self, drawn: &[ChartKind], empty: ChartKind) {
        let first = drawn.first().copied().unwrap_or(empty);
        let combo = drawn.iter().any(|k| !same_family(*k, first));
        self.kind = if combo { ChartKind::Combo } else { first };
        for (s, k) in self.series.iter_mut().zip(drawn) {
            s.kind = (combo || *k != first).then_some(*k);
        }
        if combo {
            let kinds = self.series_kinds();
            for (s, k) in self.series.iter_mut().zip(kinds) {
                s.kind = Some(k);
            }
        }
    }

    /// Data tables belong to category-axis column, bar, line and area charts.
    pub fn supports_data_table(&self) -> bool {
        let eligible = |kind| {
            matches!(
                kind,
                ChartKind::ColumnClustered
                    | ChartKind::ColumnStacked
                    | ChartKind::ColumnStacked100
                    | ChartKind::BarClustered
                    | ChartKind::BarStacked
                    | ChartKind::BarStacked100
                    | ChartKind::Line
                    | ChartKind::LineMarkers
                    | ChartKind::LineStacked
                    | ChartKind::LineStacked100
                    | ChartKind::LineStacked100Markers
                    | ChartKind::Area
                    | ChartKind::AreaStacked
                    | ChartKind::AreaStacked100
            )
        };
        eligible(self.kind) || (self.kind == ChartKind::Combo && self.series_kinds().into_iter().all(eligible))
    }

    /// Whether Excel has a 3-D plot container for this chart's kind (columns, bars, lines, areas
    /// and pie). A combination chart is written as its 2-D groups.
    pub fn supports_3d(&self) -> bool {
        matches!(
            self.kind,
            ChartKind::ColumnClustered
                | ChartKind::ColumnStacked
                | ChartKind::ColumnStacked100
                | ChartKind::BarClustered
                | ChartKind::BarStacked
                | ChartKind::BarStacked100
                | ChartKind::Line
                | ChartKind::LineMarkers
                | ChartKind::LineStacked
                | ChartKind::LineStacked100
                | ChartKind::LineStacked100Markers
                | ChartKind::Area
                | ChartKind::AreaStacked
                | ChartKind::AreaStacked100
                | ChartKind::Pie
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Image {
    pub id: u32,
    pub anchor: Anchor,
    /// Encoded bytes (PNG/JPEG), base64 in JSON. Shared, so a copy of the sheet (an undo step)
    /// doesn't copy the picture.
    #[serde(with = "crate::b64::shared")]
    pub data: std::sync::Arc<Vec<u8>>,
    pub mime: String,
    pub alt: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShapeKind {
    #[default]
    Rectangle,
    RoundedRectangle,
    Ellipse,
    Triangle,
    Line,
    Arrow,
    TextBox,
    /// An icon from GridCraft's own icon set; `Shape::text` holds the icon name.
    Icon,
    /// A freehand ink stroke; `Shape::text` holds the points as `x,y;x,y;…` relative to the
    /// anchor (sheet points), `Shape::line` the ink colour and `fill` unused.
    Ink,
    /// Decorative text (`insert.wordArt`): a transparent shape whose `Shape::text` is drawn with
    /// the large, filled/outlined/shadowed text properties of `Shape::format`.
    WordArt,
    /// An equation: `Shape::text` holds its LaTeX source, `Shape::line` its ink colour
    /// (`Color::Auto` for the sheet's text colour) and `Shape::math` its cached layout.
    Equation,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shape {
    pub id: u32,
    pub kind: ShapeKind,
    /// The ECMA-376 preset this shape was drawn as (`a:prstGeom/@prst`), when it has one.
    /// `kind` stays the geometric fallback for presets without a legacy kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<ShapePreset>,
    pub anchor: Anchor,
    pub fill: Color,
    pub line: Color,
    pub text: String,
    /// Outline visibility and text formatting (DrawingML `a:ln`, `a:bodyPr`, `a:pPr`, `a:rPr`).
    #[serde(default)]
    pub format: ShapeFormat,
    /// Degrees clockwise about the anchor rect's centre, in `[0, 360)`.
    #[serde(default)]
    pub rotation: f32,
    /// An equation's layout, rebuilt from `text` and never saved.
    #[serde(skip)]
    pub math: EquationCache,
}

/// The laid-out form of an equation's LaTeX source. It is derived data: rebuilt by
/// [`EquationCache::refresh`] whenever the source changes, never saved, and ignored when shapes
/// are compared. Painters read it and never lay equations out themselves, so nothing in a paint
/// path can reach the layout engine.
///
/// An entry answers only for the source it was built from, compared in full: a hash match alone
/// is not enough, so two sources whose hashes collide never share a layout. A source over
/// [`gridcraft_math::MAX_SOURCE_BYTES`] never lays out, so [`EquationCache::get`] answers for it
/// by its length alone, with [`gridcraft_math::SOURCE_TOO_LONG`], and an entry built from one holds
/// neither the source nor its hash: a painter asking every frame about a source of megabytes read
/// from a file does no work on it.
#[derive(Clone, Debug, Default)]
pub struct EquationCache {
    /// A hash of the source the entry was built from (a quick first check).
    key: u64,
    /// The source's length in bytes.
    len: usize,
    /// The source itself, when it is within the length cap.
    source: Option<std::sync::Arc<str>>,
    layout: Option<Result<std::sync::Arc<gridcraft_math::MathList>, gridcraft_math::MathError>>,
}

impl PartialEq for EquationCache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

fn source_key(src: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    #[cfg(test)]
    equation_cache_tests::HASHES.with(|h| h.set(h.get() + 1));
    let mut h = std::collections::hash_map::DefaultHasher::new();
    src.hash(&mut h);
    h.finish()
}

impl EquationCache {
    /// Whether this entry was built from `src`. Over the cap the length is the match (an entry for
    /// such a source is always the same error); within it, the hash and then the source itself.
    fn holds(&self, src: &str) -> bool {
        if self.layout.is_none() || self.len != src.len() {
            return false;
        }
        if src.len() > gridcraft_math::MAX_SOURCE_BYTES {
            return self.source.is_none();
        }
        self.key == source_key(src) && self.source.as_deref() == Some(src)
    }

    /// Makes this the entry for `src`, with `layout`. A source over the cap is neither copied nor
    /// hashed.
    fn store(&mut self, src: &str, layout: Result<std::sync::Arc<gridcraft_math::MathList>, gridcraft_math::MathError>) {
        let within = src.len() <= gridcraft_math::MAX_SOURCE_BYTES;
        self.key = if within { source_key(src) } else { 0 };
        self.len = src.len();
        self.source = within.then(|| std::sync::Arc::from(src));
        self.layout = Some(layout);
    }

    /// The layout of `src`, or why it has none; `None` until [`EquationCache::refresh`] has run
    /// for this source. A source over [`gridcraft_math::MAX_SOURCE_BYTES`] is answered at once,
    /// whatever the entry holds, by its length alone.
    pub fn get(&self, src: &str) -> Option<Result<&gridcraft_math::MathList, &gridcraft_math::MathError>> {
        if src.len() > gridcraft_math::MAX_SOURCE_BYTES {
            return Some(Err(&*gridcraft_math::SOURCE_TOO_LONG));
        }
        if !self.holds(src) {
            return None;
        }
        self.layout.as_ref().map(|r| r.as_ref().map(|l| l.as_ref()))
    }

    /// Lays `src` out again unless the cache already holds its layout. True when it did.
    pub fn refresh(&mut self, src: &str) -> bool {
        if self.holds(src) {
            return false;
        }
        self.store(src, gridcraft_math::layout(src).map(std::sync::Arc::new));
        true
    }

    /// Records that `src` was not laid out, and why, without running the layout engine.
    pub fn refuse(&mut self, src: &str, message: &str) {
        self.store(src, Err(gridcraft_math::MathError { span: None, message: message.to_string() }));
    }
}

/// What a form control on the sheet is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ControlKind {
    #[default]
    Button,
    Slider,
    Spin,
}

impl ControlKind {
    /// The kind's name in the window: Button, Slider, Spin Button.
    pub fn label(self) -> &'static str {
        match self {
            ControlKind::Button => "Button",
            ControlKind::Slider => "Slider",
            ControlKind::Spin => "Spin Button",
        }
    }
}

/// The largest value a slider or spin button takes (Excel's scroll bar limit). Values are whole
/// numbers from 0 to this.
pub const CONTROL_MAX: u32 = 30_000;

/// What a button runs when it is pressed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ControlAction {
    /// Runs a macro of the workbook on `input`, optionally sending its output to `output`.
    Macro {
        name: String,
        #[serde(default)]
        input: MacroInput,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
    },
    /// Runs one GridCraft command with fixed parameters.
    Command {
        id: String,
        #[serde(default)]
        params: serde_json::Value,
    },
}

/// The range a button's macro runs on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MacroInput {
    /// The selection when the button is pressed.
    #[default]
    Selection,
    /// Always this range (`B2:D9` or `Data!B2:D9`).
    Fixed(String),
}

/// A form control (button, slider, spin button) floating over the sheet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FormControl {
    pub id: u32,
    pub kind: ControlKind,
    pub anchor: Anchor,
    /// The name shown in the Selection Pane (`Button 3`); empty means the kind and id.
    pub name: String,
    /// The caption of a button.
    pub text: String,
    /// The linked cell as reference text: `$B$2` on the control's own sheet, or `Sheet2!$B$2`.
    /// Structural edits rewrite it like a formula reference.
    pub link: Option<String>,
    /// The current value of a slider or spin button (the linked cell holds it too).
    pub value: u32,
    pub min: u32,
    pub max: u32,
    /// Incremental change: one arrow click or arrow key.
    pub step: u32,
    /// Page change (sliders): a click on the track, or Page Up / Page Down.
    pub page: u32,
    /// A slider lies horizontally (false: vertically).
    pub horizontal: bool,
    /// What a button runs.
    pub action: Option<ControlAction>,
    /// Printed with the sheet.
    pub print: bool,
    /// Locked when the sheet is protected.
    pub locked: bool,
}

impl Default for FormControl {
    fn default() -> Self {
        FormControl {
            id: 0,
            kind: ControlKind::default(),
            anchor: Anchor::default(),
            name: String::new(),
            text: String::new(),
            link: None,
            value: 0,
            min: 0,
            max: 100,
            step: 1,
            page: 10,
            horizontal: true,
            action: None,
            print: true,
            locked: true,
        }
    }
}

impl FormControl {
    /// The name shown for the control: its own, else `Button 3`, `Slider 4`, `Spin Button 5`.
    pub fn display_name(&self) -> String {
        if self.name.trim().is_empty() { format!("{} {}", self.kind.label(), self.id) } else { self.name.clone() }
    }

    /// Checks the numbers of a slider or spin button: 0 ≤ min < max ≤ 30000, 1 ≤ step ≤ max − min,
    /// and (sliders) page ≥ step. Each rule has its own message.
    pub fn check_numbers(&self) -> Result<(), String> {
        if self.kind == ControlKind::Button {
            return Ok(());
        }
        if self.max > CONTROL_MAX {
            return Err(format!("Maximum value can be at most {CONTROL_MAX}."));
        }
        if self.min > CONTROL_MAX {
            return Err(format!("Minimum value must be a whole number from 0 to {CONTROL_MAX}."));
        }
        if self.min >= self.max {
            return Err(format!("Maximum value ({}) must be greater than Minimum value ({}).", self.max, self.min));
        }
        if self.step < 1 {
            return Err("Incremental change must be at least 1.".into());
        }
        let span = self.max - self.min;
        if self.step > span {
            return Err(format!("Incremental change ({}) can be at most Maximum minus Minimum ({span}).", self.step));
        }
        if self.kind == ControlKind::Slider {
            if self.page < self.step {
                return Err(format!("Page change ({}) must be at least the incremental change ({}).", self.page, self.step));
            }
            if self.page > CONTROL_MAX {
                return Err(format!("Page change can be at most {CONTROL_MAX}."));
            }
        }
        Ok(())
    }

    /// `v` clamped to min..max and snapped to the nearest step from min (max stays reachable).
    pub fn snap(&self, v: f64) -> u32 {
        let (min, max) = (self.min.min(CONTROL_MAX), self.max.min(CONTROL_MAX).max(self.min.min(CONTROL_MAX)));
        if !v.is_finite() || v <= min as f64 {
            return min;
        }
        if v >= max as f64 {
            return max;
        }
        let step = self.step.max(1) as f64;
        let snapped = (min as f64 + ((v - min as f64) / step).round() * step).clamp(min as f64, max as f64);
        // When the step doesn't divide the range, the maximum is a stop of its own.
        if (max as f64 - v).abs() < (snapped - v).abs() { max } else { snapped as u32 }
    }
}

/// The kinds of floating object a sheet holds. Commands name an object by kind and
/// workbook-unique id (`{kind: "chart", id}`); [`ObjKind::name`] is that parameter's spelling.
/// Equations are stored as shapes ([`ShapeKind::Equation`]) but select, open and delete as their
/// own kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ObjKind {
    Chart,
    Image,
    Shape,
    Slicer,
    Equation,
    Control,
}

impl ObjKind {
    pub const ALL: [ObjKind; 6] = [ObjKind::Chart, ObjKind::Image, ObjKind::Shape, ObjKind::Slicer, ObjKind::Equation, ObjKind::Control];

    /// The name used in command parameters.
    pub fn name(self) -> &'static str {
        match self {
            ObjKind::Chart => "chart",
            ObjKind::Image => "image",
            ObjKind::Shape => "shape",
            ObjKind::Slicer => "slicer",
            ObjKind::Equation => "equation",
            ObjKind::Control => "control",
        }
    }

    /// The kind named `s` (any letter case).
    pub fn parse(s: &str) -> Option<ObjKind> {
        ObjKind::ALL.into_iter().find(|k| k.name().eq_ignore_ascii_case(s))
    }
}

/// One floating object on a sheet: its kind and its workbook-unique id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ObjRef {
    pub kind: ObjKind,
    pub id: u32,
}

impl ObjRef {
    pub fn new(kind: ObjKind, id: u32) -> ObjRef {
        ObjRef { kind, id }
    }
}

/// Horizontal alignment of a shape's text (`a:pPr algn`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShapeTextAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// Vertical anchor of a shape's text in its box (`a:bodyPr anchor`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShapeTextAnchor {
    #[default]
    Top,
    Middle,
    Bottom,
}

/// How a shape's outline and text look. The text properties apply to the whole text (the first
/// paragraph's and first run's properties when a file has several).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShapeFormat {
    /// No outline (`a:ln/a:noFill`), whatever `Shape::line` says.
    pub no_line: bool,
    /// Text size in points (`a:rPr sz` / 100); `None` is the default size.
    pub font_size: Option<f32>,
    pub bold: bool,
    pub italic: bool,
    /// Typeface (`a:latin typeface`); `None` is the default font.
    pub font: Option<String>,
    /// Text fill colour; `None` is the default (black in text boxes).
    pub text_color: Option<Color>,
    /// Text outline (`a:rPr/a:ln`): colour and width in points.
    pub text_outline: Option<(Color, f32)>,
    /// Text drop shadow colour (`a:rPr/a:effectLst/a:outerShdw`); `None` is no shadow.
    pub text_shadow: Option<Color>,
    /// `None`: the shape's default (left for text boxes, centred for other shapes).
    pub align: Option<ShapeTextAlign>,
    /// `None`: the shape's default (top for text boxes, middle for other shapes).
    pub anchor: Option<ShapeTextAnchor>,
    /// Paragraphs run right to left (`a:pPr rtl`).
    pub rtl: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SparklineKind {
    #[default]
    Line,
    Column,
    WinLoss,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sparkline {
    pub cell: CellRef,
    pub source: String,
    pub kind: SparklineKind,
    pub color: Color,
    pub markers: bool,
}

// ---------------------------------------------------------------- filter & sort

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum FilterCriterion {
    /// Show rows whose display text is one of these (case-insensitive); `blanks` includes empty.
    Values {
        values: Vec<String>,
        blanks: bool,
        /// Exact checklist identities from dropdown or selected-cell UI actions so rows whose
        /// formatted display text collides (for example under Show Formulas) stay distinct.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        identities: Vec<String>,
    },
    /// Custom: one or two comparisons (`op` like `>=`, `=*abc*`), joined by and/or.
    Custom {
        a: (String, String),
        b: Option<(String, String)>,
        and: bool,
    },
    Top10 {
        bottom: bool,
        percent: bool,
        count: u32,
    },
    AboveAverage(bool),
    FillColor(Color),
    FontColor(Color),
    /// Rows whose cell shows icon `id` (0-based; `None` = no icon) of conditional-format icon set
    /// `set` (`iconFilter`). Kept from files; re-applying the filter leaves those rows as they are.
    Icon {
        set: String,
        id: Option<u32>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AutoFilter {
    pub range: RangeRef,
    /// Column offset within `range` → criterion.
    pub criteria: Vec<(u32, FilterCriterion)>,
}

/// A slicer: an on-sheet filter widget bound to one column of a table. Clicking its value tiles
/// sets that column's `FilterCriterion::Values` in the sheet's [`AutoFilter`] and re-applies it,
/// so a slicer is just a visual front-end over the existing filter machinery.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Slicer {
    pub id: u32,
    /// Name of the table this slicer filters.
    pub table: String,
    /// Header name of the filtered column within the table.
    pub column: String,
    /// Caption shown in the slicer header (defaults to the column name).
    pub caption: String,
    pub anchor: Anchor,
    /// Selected display values. `None` means every value (no filter from this slicer); an empty
    /// list means nothing is selected (all rows hidden), matching Excel's "clear all buttons".
    pub selected: Option<Vec<String>>,
    /// Number of button columns in the layout (Excel default 1).
    pub columns: u32,
}

/// Work counters for growth tests here and in other crates (`test-support`; never in a shipped
/// build): a test compares the counts at two input sizes instead of timing the work.
#[cfg(any(test, feature = "test-support"))]
pub mod work {
    thread_local! {
        /// Series a combo chart's kind lookups have visited on this thread.
        static SERIES_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    pub(crate) fn visit() {
        SERIES_VISITS.with(|n| n.set(n.get().saturating_add(1)));
    }

    /// The series visited since the last call, and starts counting again.
    pub fn take_series_visits() -> usize {
        SERIES_VISITS.with(|n| n.replace(0))
    }
}

#[cfg(test)]
mod series_kind_tests {
    use super::{Chart, ChartKind, Series};

    fn chart(kind: ChartKind, own: &[Option<ChartKind>]) -> Chart {
        Chart {
            id: 1,
            kind,
            anchor: Default::default(),
            title: None,
            series: own.iter().map(|k| Series { kind: *k, ..Series::default() }).collect(),
            legend: Default::default(),
            data_labels: false,
            data_table: None,
            gridlines: true,
            style: 2,
            hole_size: 75,
            first_slice_angle: 0,
            x_title: None,
            y_title: None,
            source: None,
            by_rows: false,
            pivot: None,
            three_d: None,
            format: Default::default(),
        }
    }

    fn drawn(c: &Chart) -> Vec<ChartKind> {
        (0..c.series.len()).map(|i| c.series_kind(i)).collect()
    }

    #[test]
    fn combo_series_default_to_a_column_then_lines_and_bars_and_pies_stand_upright() {
        use ChartKind::*;
        let c = chart(Combo, &[None, None, Some(Combo), Some(Area), Some(BarClustered), Some(Doughnut)]);
        assert_eq!(drawn(&c), vec![ColumnClustered, Line, Line, Area, ColumnClustered, ColumnClustered]);
        for (bar, column) in [(BarStacked, ColumnStacked), (BarStacked100, ColumnStacked100)] {
            assert_eq!(drawn(&chart(Combo, &[Some(bar), Some(Line)])), vec![column, Line]);
        }
        // On a combo's category axes scatter and radar series are lines (a markers-only scatter
        // keeps its markers) and bubbles are columns.
        let c = chart(Combo, &[Some(Scatter), Some(ScatterLines), Some(Radar), Some(Bubble)]);
        assert_eq!(drawn(&c), vec![LineMarkers, Line, Line, ColumnClustered]);
        // Out of range: the default for that position, never a panic.
        assert_eq!(c.series_kind(usize::MAX), Line);
    }

    #[test]
    fn outside_a_combo_a_series_keeps_only_its_own_markers_or_lines() {
        use ChartKind::*;
        assert_eq!(drawn(&chart(Line, &[None, Some(LineMarkers), Some(Area)])), vec![Line, LineMarkers, Line]);
        assert_eq!(drawn(&chart(ScatterLines, &[Some(Scatter), Some(Line)])), vec![Scatter, ScatterLines]);
        assert_eq!(drawn(&chart(ColumnClustered, &[Some(Line)])), vec![ColumnClustered]);
        assert_eq!(
            drawn(&chart(LineStacked100Markers, &[Some(LineStacked100), None, Some(LineMarkers)])),
            vec![LineStacked100, LineStacked100Markers, LineStacked100Markers]
        );
    }

    #[test]
    fn combo_series_of_one_type_on_one_axis_share_the_first_grouping() {
        use ChartKind::*;
        let c = chart(
            Combo,
            &[Some(ColumnStacked), Some(ColumnClustered), Some(Pie), Some(LineStacked), Some(LineMarkers), Some(Area), Some(AreaStacked100)],
        );
        assert_eq!(drawn(&c), vec![ColumnStacked, ColumnStacked, ColumnStacked, LineStacked, LineStacked, Area, Area]);
        assert_eq!(c.series_kinds(), drawn(&c));
        // An unstacked line keeps its own markers; a stacked one after it is unstacked.
        let c = chart(Combo, &[Some(Line), Some(LineMarkers), Some(LineStacked)]);
        assert_eq!(drawn(&c), vec![Line, LineMarkers, Line]);
        // Lines after a 100% stacked one are stacked to 100%, each keeping its own markers; a
        // 100% stacked line after a stacked one is stacked, and after an unstacked one unstacked.
        let c = chart(Combo, &[Some(LineStacked100), Some(LineMarkers), Some(LineStacked), Some(LineStacked100Markers)]);
        assert_eq!(drawn(&c), vec![LineStacked100, LineStacked100Markers, LineStacked100, LineStacked100Markers]);
        assert_eq!(c.series_kinds(), drawn(&c));
        let c = chart(Combo, &[Some(LineStacked), Some(LineStacked100Markers)]);
        assert_eq!(drawn(&c), vec![LineStacked, LineStacked]);
        let c = chart(Combo, &[Some(LineMarkers), Some(LineStacked100), Some(LineStacked100Markers)]);
        assert_eq!(drawn(&c), vec![LineMarkers, Line, LineMarkers]);
        // Each pair of axes has its own first.
        let mut c = chart(Combo, &[Some(ColumnClustered), Some(ColumnStacked)]);
        c.series[1].secondary = true;
        assert_eq!(drawn(&c), vec![ColumnClustered, ColumnStacked]);
        assert_eq!(c.series_kinds(), drawn(&c));
    }

    /// A series' own markers or lines outside a combo are honoured wherever they come from: an
    /// XLSX file's per-series markers, or a kind left in an older GridCraft JSON workbook by a
    /// type change made before `chart.set` cleared series kinds on a change of type (not
    /// migrated: the two can't be told apart).
    /// A file's per-series kinds make a chart of one family, or a combo, that draws them so.
    #[test]
    fn drawn_kinds_set_the_chart_and_its_series() {
        use ChartKind::*;
        let mut c = chart(ColumnClustered, &[None, None, None]);
        c.set_drawn_kinds(&[Line, LineMarkers, Line], ColumnClustered);
        assert_eq!((c.kind, c.series.iter().map(|s| s.kind).collect::<Vec<_>>()), (Line, vec![None, Some(LineMarkers), None]));
        assert_eq!(c.series_kinds(), vec![Line, LineMarkers, Line]);
        c.set_drawn_kinds(&[ColumnStacked, Line, Area], ColumnClustered);
        assert_eq!(c.kind, Combo);
        assert_eq!(c.series_kinds(), vec![ColumnStacked, Line, Area]);
        let mut empty = chart(ColumnClustered, &[]);
        empty.set_drawn_kinds(&[], Radar);
        assert_eq!(empty.kind, Radar);
    }

    /// Series of one type on one pair of axes keep the first one's grouping, so the kinds a
    /// file gives them are stored as they are drawn and saved; on the other axes they keep their
    /// own.
    #[test]
    fn drawn_kinds_of_one_type_share_a_grouping_per_pair_of_axes() {
        use ChartKind::*;
        let mut c = chart(ColumnClustered, &[None, None, None, None]);
        c.set_drawn_kinds(&[ColumnClustered, ColumnStacked, ColumnStacked, Line], ColumnClustered);
        assert_eq!(
            c.series.iter().map(|s| s.kind).collect::<Vec<_>>(),
            vec![Some(ColumnClustered); 3].into_iter().chain([Some(Line)]).collect::<Vec<_>>()
        );
        assert_eq!(c.series.iter().map(|s| s.kind).collect::<Vec<_>>(), c.series_kinds().into_iter().map(Some).collect::<Vec<_>>());
        let mut c = chart(ColumnClustered, &[None, None, None, None]);
        c.series[1].secondary = true;
        c.series[2].secondary = true;
        c.set_drawn_kinds(&[ColumnClustered, ColumnStacked, ColumnStacked, Line], ColumnClustered);
        assert_eq!(c.series_kinds(), vec![ColumnClustered, ColumnStacked, ColumnStacked, Line]);
        assert_eq!(c.series.iter().map(|s| s.kind).collect::<Vec<_>>(), c.series_kinds().into_iter().map(Some).collect::<Vec<_>>());
    }

    #[test]
    fn a_leftover_kind_in_the_same_family_is_drawn() {
        use ChartKind::*;
        let json = serde_json::to_value(chart(Line, &[None, Some(LineMarkers)])).unwrap();
        let c: Chart = serde_json::from_value(json).unwrap();
        assert_eq!(drawn(&c), vec![Line, LineMarkers]);
        assert_eq!(drawn(&chart(ScatterLines, &[Some(Scatter)])), vec![Scatter]);
    }

    #[test]
    fn a_combo_supports_a_data_table_by_its_drawn_kinds() {
        use ChartKind::*;
        assert!(chart(Combo, &[None, None]).supports_data_table());
        // Its scatter series are drawn as lines on its category axes; stock series have no table.
        assert!(chart(Combo, &[None, Some(Scatter)]).supports_data_table());
        assert!(!chart(Combo, &[None, Some(Stock)]).supports_data_table());
    }
}

#[cfg(test)]
mod trendline_forecast_tests {
    use super::Trendline;

    #[test]
    fn clamp_forecast_bounds_hostile_values() {
        assert_eq!(Trendline::clamp_forecast(2.5), 2.5);
        assert_eq!(Trendline::clamp_forecast(0.0), 0.0);
        assert_eq!(Trendline::clamp_forecast(-4.0), 0.0);
        assert_eq!(Trendline::clamp_forecast(f64::NAN), 0.0);
        assert_eq!(Trendline::clamp_forecast(f64::INFINITY), 0.0);
        assert_eq!(Trendline::clamp_forecast(f64::NEG_INFINITY), 0.0);
        assert_eq!(Trendline::clamp_forecast(1e300), Trendline::MAX_FORECAST);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The four fill fields are one choice: a chart-level picture fill must not show behind a
    /// role that supplies its own colour, while size-only overrides still inherit.
    #[test]
    fn a_role_fill_wins_over_the_chart_picture() {
        let mut f = ChartFormat::default();
        f.text.insert("chart".into(), ChartTextFormat { picture: Some(ChartPictureFill::default()), size: Some(20.0), ..Default::default() });
        f.text.insert("title".into(), ChartTextFormat { color: Some([1, 2, 3, 255]), ..Default::default() });
        let style = f.text_style("title");
        assert_eq!(style.color, Some([1, 2, 3, 255]));
        assert!(style.picture.is_none(), "the chart picture must not show behind the title's colour");

        f.text.insert("x_axis".into(), ChartTextFormat { bold: Some(true), ..Default::default() });
        let size_only = f.text_style("x_axis");
        assert_eq!(size_only.size, Some(20.0), "a size-only role still inherits the chart fill");
        assert!(size_only.picture.is_some());
    }

    #[test]
    fn chart_without_hole_size_keeps_the_legacy_hole() {
        let chart = Chart {
            id: 1,
            kind: ChartKind::Doughnut,
            anchor: Anchor::default(),
            title: None,
            series: vec![],
            legend: LegendPos::Right,
            data_labels: false,
            data_table: None,
            gridlines: false,
            style: 1,
            hole_size: 75,
            first_slice_angle: 0,
            x_title: None,
            y_title: None,
            source: None,
            by_rows: false,
            pivot: None,
            three_d: None,
            format: Default::default(),
        };
        let mut json = serde_json::to_value(&chart).expect("serialize chart");
        json.as_object_mut().expect("chart object").remove("hole_size");
        let legacy: Chart = serde_json::from_value(json).expect("deserialize legacy chart");
        assert_eq!(legacy.hole_size, 50, "documents saved before hole_size existed keep the old 50% hole");
        assert_eq!(chart.hole_size, 75, "new charts keep Excel's 75% default");
    }

    #[test]
    fn chart_text_format_caps_defaults_and_roundtrips() {
        let legacy: ChartTextFormat = serde_json::from_str(r#"{"size":12.0,"bold":true}"#).expect("deserialize");
        assert!(!legacy.caps, "an absent caps field is off");
        let style = ChartTextFormat { size: Some(11.0), color: Some([1, 2, 3, 255]), caps: true, ..Default::default() };
        let json = serde_json::to_string(&style).expect("serialize");
        assert_eq!(serde_json::from_str::<ChartTextFormat>(&json).expect("deserialize"), style);
        let format = ChartFormat {
            text: [("chart".to_string(), ChartTextFormat { caps: true, ..Default::default() })].into_iter().collect(),
            ..Default::default()
        };
        assert!(format.text_style("title").caps, "roles inherit the chart's capitals");
        assert_eq!(ChartTextFormat::default(), ChartTextFormat { size: None, ..Default::default() });
    }

    fn picture(data: &[u8]) -> ChartPictureFill {
        ChartPictureFill { data: std::sync::Arc::new(data.to_vec()), mime: "image/png".into(), ..Default::default() }
    }

    #[test]
    fn a_picture_fill_roundtrips_sharing_its_bytes() {
        let fill = ChartPictureFill {
            data: std::sync::Arc::new((0..=255u8).collect()),
            mime: "image/png".into(),
            alpha: Some(40),
            tile: Some(ChartTile {
                offset_x: Some(12.5),
                offset_y: Some(-4.0),
                scale_x: Some(80.0),
                scale_y: Some(75.0),
                align: Some("ctr".into()),
                mirror: Some("xy".into()),
            }),
            source_rect: Some([5.0, 10.0, 90.0, 80.0]),
        };
        let json = serde_json::to_string(&fill).expect("serialize");
        let back: ChartPictureFill = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, fill);
        assert_eq!(*back.data, *fill.data);
        let clone = fill.clone();
        assert!(std::sync::Arc::ptr_eq(&clone.data, &fill.data), "a copy shares the picture payload");
        let value: serde_json::Value = serde_json::from_str(&json).expect("json");
        assert_eq!(value["data"].as_str(), Some(crate::b64::encode(&fill.data).as_str()), "bytes are base64, not an array");
        assert_eq!(back.tile.as_ref().and_then(|tile| tile.align.as_deref()), Some("ctr"));
        assert_eq!(back.source_rect, Some([5.0, 10.0, 90.0, 80.0]));
    }

    #[test]
    fn picture_tiling_is_sanitized_and_survives_serde() {
        let tile = ChartTile {
            offset_x: Some(-250.0),
            offset_y: Some(f32::NAN),
            scale_x: Some(400.0),
            scale_y: Some(25.0),
            align: Some(" CTR ".into()),
            mirror: Some(String::new()),
        };
        let sanitized = tile.sanitized().expect("tile");
        assert_eq!(sanitized.offset_x, Some(-100.0));
        assert_eq!(sanitized.offset_y, None);
        assert_eq!(sanitized.scale_x, Some(100.0));
        assert_eq!(sanitized.scale_y, Some(25.0));
        assert_eq!(sanitized.align.as_deref(), Some("ctr"));
        assert_eq!(sanitized.mirror, None);
        assert!(ChartTile::default().sanitized().is_none(), "an empty tile is not a tile");
        let fill = ChartPictureFill { tile: Some(sanitized.clone()), ..picture(b"png") };
        let back: ChartPictureFill = serde_json::from_str(&serde_json::to_string(&fill).expect("serialize")).expect("deserialize");
        assert_eq!(back.tile, Some(sanitized));
    }

    #[test]
    fn picture_fill_sanitize_rejects_empty_data_and_unknown_mime() {
        assert!(picture(b"").sanitized().is_none(), "no bytes, no fill");
        let mut fill = picture(b"png");
        fill.mime = "image/svg+xml".into();
        assert!(fill.clone().sanitized().is_none(), "svg is not an accepted chart picture fill");
        fill.mime = "IMAGE/PNG".into();
        assert_eq!(fill.clone().sanitized().expect("known mime").mime, "image/png");
        fill.mime = "image/jpg".into();
        assert_eq!(fill.clone().sanitized().expect("jpg alias").mime, "image/jpeg");
        fill.mime = "image/emf".into();
        assert_eq!(fill.sanitized().expect("emf").mime, "image/x-emf");

        let mut fill = picture(b"png");
        fill.alpha = Some(250);
        fill.source_rect = Some([120.0, f32::NAN, 10.0, 85.0]);
        let sanitized = fill.sanitized().expect("sanitized");
        assert_eq!(sanitized.alpha, Some(100));
        assert_eq!(sanitized.source_rect, Some([10.0, 0.0, 100.0, 85.0]), "clamped, finite, and ordered");
        assert_eq!(picture(b"png").sanitized().expect("png").mime, "image/png");
    }

    #[test]
    fn a_picture_fill_suppresses_the_solid_fill() {
        let fill = picture(b"png");
        let surface = ChartSurface { fill: Some([1, 2, 3, 255]), picture: Some(fill.clone()), ..Default::default() };
        assert_eq!(surface.solid_fill(), None);
        let series = ChartSeriesFormat { fill_color: Some([1, 2, 3, 255]), picture: Some(fill), ..Default::default() };
        assert_eq!(series.solid_fill(), None);
        assert_eq!(ChartSurface { fill: Some([1, 2, 3, 255]), ..Default::default() }.solid_fill(), Some([1, 2, 3, 255]));
    }

    #[test]
    fn a_default_chart_format_omits_pictures_and_stays_default() {
        for value in [
            serde_json::to_value(ChartSurface::default()).expect("surface"),
            serde_json::to_value(ChartSeriesFormat::default()).expect("series"),
            serde_json::to_value(ChartTextFormat::default()).expect("text"),
        ] {
            assert!(value.get("picture").is_none(), "an absent picture is not written: {value}");
        }
        assert!(ChartFormat::default().is_default());
        let mut format = ChartFormat::default();
        format.text.insert("chart".into(), ChartTextFormat { picture: Some(picture(b"png")), ..Default::default() });
        assert!(!format.is_default(), "a picture is a real override");
    }

    #[test]
    fn text_roles_inherit_the_chart_picture() {
        let base = picture(b"png");
        let local = picture(b"jpeg");
        let format = ChartFormat {
            text: [
                ("chart".to_string(), ChartTextFormat { picture: Some(base.clone()), ..Default::default() }),
                ("title".to_string(), ChartTextFormat { size: Some(10.0), ..Default::default() }),
                ("x_axis".to_string(), ChartTextFormat { picture: Some(local.clone()), ..Default::default() }),
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        };
        assert_eq!(format.text_style("title").picture, Some(base.clone()));
        assert_eq!(format.text_style("x_axis").picture, Some(local));
        assert_eq!(format.text_style("legend").picture, Some(base), "roles without their own picture inherit the chart's");
    }

    #[test]
    fn point_formats_roundtrip_by_index() {
        let mut format = ChartFormat::default();
        format.point_mut(0, 1).marker = Some("circle".into());
        *format.point_mut(0, 3) = ChartPointFormat { fill_color: Some([9, 8, 7, 255]), line_width: Some(2.5), ..Default::default() };
        let json = serde_json::to_string(&format).expect("serialize");
        let back: ChartFormat = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, format);
        assert_eq!(back.series[&0].points.len(), 2);
        assert_eq!(back.series[&0].point(1).and_then(|p| p.marker.as_deref()), Some("circle"));
    }

    #[test]
    fn a_point_gradient_roundtrips_and_is_not_dropped() {
        let gradient = ChartGradient::two_stop([4, 5, 6, 255], [7, 8, 9, 255]);
        let mut format = ChartFormat::default();
        format.point_mut(0, 1).gradient = Some(gradient.clone());
        assert!(!format.is_default(), "a gradient-only point is a real override");
        assert_eq!(format.series[&0].points.len(), 1);

        // Clearing another point must not drop the gradient-only one, nor its series entry.
        format.clear_point(0, 9);
        assert_eq!(format.series[&0].point(1).and_then(|p| p.gradient.clone()).as_ref(), Some(&gradient));
        assert!(!format.is_default());

        let json = serde_json::to_string(&format).expect("serialize");
        let back: ChartFormat = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, format);
        assert_eq!(back.series[&0].point(1).and_then(|p| p.gradient.clone()).as_ref(), Some(&gradient));

        let point_json = serde_json::to_value(format.series[&0].point(1).expect("point")).expect("serialize point");
        assert_eq!(point_json["gradient"]["stops"].as_array().map(Vec::len), Some(2));
        assert!(point_json.get("gradient").is_some());
    }

    #[test]
    fn a_point_without_a_gradient_omits_it() {
        let point = ChartPointFormat::default();
        let json = serde_json::to_value(&point).expect("serialize");
        assert!(json.get("gradient").is_none(), "an absent point gradient is not written");
        let back: ChartPointFormat = serde_json::from_value(json).expect("deserialize");
        assert_eq!(back, point);
    }

    #[test]
    fn a_point_pattern_roundtrips_and_is_not_dropped() {
        let pattern = diag_cross_pattern();
        let mut format = ChartFormat::default();
        format.point_mut(0, 1).pattern = Some(pattern.clone());
        assert!(!format.is_default(), "a pattern-only point is a real override");
        assert_ne!(format.series[&0].point(1).expect("point"), &ChartPointFormat::default());
        assert_eq!(format.series[&0].points.len(), 1);

        // Clearing another point must not drop the pattern-only one, nor its series entry.
        format.clear_point(0, 9);
        assert_eq!(format.series[&0].point(1).and_then(|p| p.pattern.clone()).as_ref(), Some(&pattern));
        assert!(!format.is_default());

        let json = serde_json::to_string(&format).expect("serialize");
        let back: ChartFormat = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, format);
        assert_eq!(back.series[&0].point(1).and_then(|p| p.pattern.clone()).as_ref(), Some(&pattern));

        let point_json = serde_json::to_value(format.series[&0].point(1).expect("point")).expect("serialize point");
        assert_eq!(point_json["pattern"]["preset"], "diagCross");
        assert_eq!(point_json["pattern"]["foreground"], serde_json::json!([10, 20, 30, 255]));
        assert_eq!(point_json["pattern"]["background"], serde_json::json!([200, 210, 220, 128]));
    }

    #[test]
    fn a_point_without_a_pattern_omits_it() {
        let point = ChartPointFormat::default();
        let json = serde_json::to_value(&point).expect("serialize");
        assert!(json.get("pattern").is_none(), "an absent point pattern is not written");
        let back: ChartPointFormat = serde_json::from_value(json).expect("deserialize");
        assert_eq!(back, point);
        assert_eq!(ChartPointFormat::default(), ChartPointFormat { pattern: None, ..Default::default() });
    }

    #[test]
    fn a_default_chart_format_loads_with_no_points() {
        let format: ChartFormat = serde_json::from_str("{}").expect("deserialize");
        assert!(format.series.is_empty());
        assert!(format.is_default());
        let series: ChartSeriesFormat = serde_json::from_str(r#"{"line_width":2.0}"#).expect("deserialize");
        assert!(series.points.is_empty());
        let json = serde_json::to_value(&series).expect("serialize");
        assert!(json.get("points").is_none(), "an empty map is not written");
    }

    #[test]
    fn clearing_the_only_point_restores_default() {
        let mut format = ChartFormat::default();
        format.point_mut(2, 4).fill_color = Some([1, 2, 3, 255]);
        assert!(!format.is_default());
        format.clear_point(2, 4);
        assert!(format.is_default(), "the empty series entry is dropped too");
        assert!(format.series.is_empty());
        assert!(format.point_mut(0, 0).fill_color.is_none(), "a fresh point starts empty");
    }

    #[test]
    fn point_mut_replaces_an_existing_entry() {
        let mut format = ChartFormat::default();
        format.point_mut(0, 2).marker = Some("square".into());
        format.point_mut(0, 2).marker = Some("star".into());
        assert_eq!(format.series[&0].points.len(), 1);
        assert_eq!(format.series[&0].point(2).and_then(|p| p.marker.as_deref()), Some("star"));
    }

    #[test]
    fn a_legend_surface_roundtrips_and_is_omitted_when_default() {
        let plain = ChartFormat::default();
        let json = serde_json::to_value(&plain).expect("serialize");
        assert!(json.get("legend").is_none(), "a default legend surface is not written");
        assert!(plain.is_default());

        let format = ChartFormat {
            legend: ChartSurface { fill: Some([1, 2, 3, 255]), border: Some([4, 5, 6, 255]), border_width: Some(1.25), ..Default::default() },
            ..Default::default()
        };
        assert!(!format.is_default(), "a formatted legend is a real override");
        let json = serde_json::to_string(&format).expect("serialize");
        let back: ChartFormat = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, format);
        assert_eq!(back.legend.fill, Some([1, 2, 3, 255]));
        assert_eq!(back.legend.border, Some([4, 5, 6, 255]));
        assert_eq!(back.legend.border_width, Some(1.25));
    }

    #[test]
    fn axis_display_units_roundtrip_and_are_omitted_when_absent() {
        let axis = ChartAxis::default();
        let json = serde_json::to_value(&axis).expect("serialize");
        assert!(json.get("display_unit").is_none(), "an absent display unit is not written");
        assert_eq!(json["display_unit_label"], false);

        let axis = ChartAxis { display_unit: Some(1000.0), display_unit_label: true, ..Default::default() };
        let json = serde_json::to_string(&axis).expect("serialize");
        let back: ChartAxis = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, axis);
        assert_eq!(back.display_unit, Some(1000.0));
        assert!(back.display_unit_label);

        let legacy: ChartAxis = serde_json::from_str(r#"{"minimum":0.0}"#).expect("deserialize");
        assert_eq!(legacy.display_unit, None);
        assert!(!legacy.display_unit_label);

        let format = ChartFormat {
            x_axis: ChartAxis { display_unit: Some(1_000_000.0), display_unit_label: true, ..Default::default() },
            ..Default::default()
        };
        assert!(!format.is_default());
        let json = serde_json::to_string(&format).expect("serialize");
        assert_eq!(serde_json::from_str::<ChartFormat>(&json).expect("deserialize"), format);
    }

    #[test]
    fn data_label_options_roundtrip_every_field() {
        let labels = ChartDataLabels {
            show_value: false,
            show_series_name: true,
            show_category_name: true,
            show_percentage: true,
            show_legend_key: true,
            separator: Some(", ".into()),
            position: Some("outsideEnd".into()),
            number_format: Some("#,##0.0".into()),
            fill: ChartSurface { fill: Some([9, 8, 7, 255]), ..Default::default() },
            text: ChartTextFormat { size: Some(9.0), bold: Some(true), ..Default::default() },
            points: Default::default(),
        };
        assert!(!labels.is_default());
        let json = serde_json::to_string(&labels).expect("serialize");
        let back: ChartDataLabels = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, labels);
        assert!(!back.show_value);
        assert!(back.show_series_name);
        assert!(back.show_category_name);
        assert!(back.show_percentage);
        assert!(back.show_legend_key);
        assert_eq!(back.separator.as_deref(), Some(", "));
        assert_eq!(back.position.as_deref(), Some("outsideEnd"));
        assert_eq!(back.number_format.as_deref(), Some("#,##0.0"));
        assert_eq!(back.fill.fill, Some([9, 8, 7, 255]));
        assert_eq!(back.text.size, Some(9.0));
        assert_eq!(back.text.bold, Some(true));
    }

    #[test]
    fn a_default_data_label_block_shows_the_value_only() {
        let labels = ChartDataLabels::default();
        assert!(labels.is_default());
        assert!(labels.show_value);
        assert!(!labels.show_series_name && !labels.show_category_name && !labels.show_percentage && !labels.show_legend_key);
        assert!(labels.separator.is_none() && labels.position.is_none() && labels.number_format.is_none());

        let empty: ChartDataLabels = serde_json::from_str("{}").expect("deserialize");
        assert_eq!(empty, labels, "a missing value switch still shows the value");
        let json = serde_json::to_value(&labels).expect("serialize");
        assert_eq!(json["show_value"], true);
    }

    #[test]
    fn point_data_labels_roundtrip_by_index_and_are_omitted_when_empty() {
        let mut labels = ChartDataLabels::default();
        labels.points.insert(1, ChartPointLabels { show_value: Some(false), ..Default::default() });
        labels.points.insert(3, ChartPointLabels { delete: true, number_format: Some("0.0".into()), ..Default::default() });
        assert!(!labels.is_default(), "point overrides are a real change");
        let json = serde_json::to_string(&labels).expect("serialize");
        let back: ChartDataLabels = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, labels);
        assert_eq!(back.points.len(), 2);
        assert_eq!(back.points[&1].show_value, Some(false));
        assert!(back.points[&3].delete);
        assert_eq!(back.points[&3].number_format.as_deref(), Some("0.0"));

        let empty: ChartDataLabels = serde_json::from_str("{}").expect("deserialize");
        assert!(empty.points.is_empty());
        let value = serde_json::to_value(&empty).expect("serialize");
        assert!(value.get("points").is_none(), "an empty point map is not written");
    }

    #[test]
    fn data_label_options_are_optional_and_do_not_disturb_defaults() {
        let plain = ChartFormat::default();
        let json = serde_json::to_value(&plain).expect("serialize");
        assert!(json.get("data_label_options").is_none(), "absent label options are not written");
        assert!(json.get("legend").is_none());
        assert!(json["x_axis"].get("display_unit").is_none());
        assert!(json["y_axis"].get("display_unit").is_none());
        assert!(plain.is_default());

        let format = ChartFormat { data_label_options: Some(ChartDataLabels::default()), ..Default::default() };
        assert!(!format.is_default(), "an explicit label block is an override");

        let format = ChartFormat { data_label_options: Some(ChartDataLabels { show_series_name: true, ..Default::default() }), ..Default::default() };
        let json = serde_json::to_string(&format).expect("serialize");
        let back: ChartFormat = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, format);
        assert!(back.data_label_options.is_some_and(|labels| labels.show_series_name && labels.show_value));
    }

    fn full_effects() -> ChartEffects {
        ChartEffects {
            blur: Some(ChartBlur { radius: 3.5 }),
            outer_shadow: Some(ChartShadow {
                color: Some([0, 0, 0, 255]),
                alpha: Some(35),
                blur: Some(5.0),
                distance: Some(3.0),
                direction: Some(90.0),
                align: Some("b".into()),
                rotate_with_shape: Some(false),
            }),
            inner_shadow: Some(ChartShadow {
                color: Some([255, 255, 255, 255]),
                alpha: Some(50),
                blur: Some(2.0),
                distance: Some(1.0),
                direction: Some(270.0),
                align: Some("ctr".into()),
                rotate_with_shape: Some(true),
            }),
            glow: Some(ChartGlow { color: Some([68, 114, 196, 255]), alpha: Some(40), radius: Some(5.0) }),
            soft_edge: Some(ChartSoftEdge { radius: 2.0 }),
            reflection: Some(ChartReflection {
                blur: Some(1.5),
                start_alpha: Some(80),
                end_alpha: Some(0),
                start_pos: Some(0.0),
                end_pos: Some(3.0),
                distance: Some(2.0),
                direction: Some(90.0),
                size_x: Some(100.0),
                size_y: Some(50.0),
                rotate_with_shape: Some(false),
            }),
        }
    }

    #[test]
    fn each_effect_roundtrips_on_a_surface_a_series_and_a_text_format() {
        let one_of_each = [
            ChartEffects { blur: Some(ChartBlur { radius: 1.25 }), ..Default::default() },
            ChartEffects { outer_shadow: Some(ChartShadow { blur: Some(2.0), ..Default::default() }), ..Default::default() },
            ChartEffects { inner_shadow: Some(ChartShadow { distance: Some(1.5), ..Default::default() }), ..Default::default() },
            ChartEffects { glow: Some(ChartGlow { radius: Some(4.0), ..Default::default() }), ..Default::default() },
            ChartEffects { soft_edge: Some(ChartSoftEdge { radius: 0.75 }), ..Default::default() },
            ChartEffects { reflection: Some(ChartReflection { end_alpha: Some(10), ..Default::default() }), ..Default::default() },
        ];
        for effects in &one_of_each {
            let surface = ChartSurface { effects: effects.clone(), ..Default::default() };
            let back: ChartSurface = serde_json::from_str(&serde_json::to_string(&surface).expect("serialize")).expect("deserialize");
            assert_eq!(back, surface);

            let series = ChartSeriesFormat { effects: effects.clone(), ..Default::default() };
            let back: ChartSeriesFormat = serde_json::from_str(&serde_json::to_string(&series).expect("serialize")).expect("deserialize");
            assert_eq!(back, series);

            let text = ChartTextFormat { effects: effects.clone(), ..Default::default() };
            let back: ChartTextFormat = serde_json::from_str(&serde_json::to_string(&text).expect("serialize")).expect("deserialize");
            assert_eq!(back, text);
        }

        // The whole block survives on each carrier and inside a chart format.
        let effects = full_effects();
        let format = ChartFormat {
            text: [("title".to_string(), ChartTextFormat { effects: effects.clone(), ..Default::default() })].into_iter().collect(),
            series: [(0, ChartSeriesFormat { effects: effects.clone(), ..Default::default() })].into_iter().collect(),
            chart_area: ChartSurface { effects: effects.clone(), ..Default::default() },
            plot_area: ChartSurface { effects: effects.clone(), ..Default::default() },
            ..Default::default()
        };
        let json = serde_json::to_string(&format).expect("serialize");
        let back: ChartFormat = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, format);
        assert_eq!(back.chart_area.effects, effects);
    }

    #[test]
    fn an_all_default_effects_block_is_default_and_is_not_written() {
        assert!(ChartEffects::default().is_default());
        assert!(!full_effects().is_default());

        let surface = ChartSurface { effects: ChartEffects::default(), ..Default::default() };
        let json = serde_json::to_value(&surface).expect("serialize");
        assert!(json.get("effects").is_none(), "an all-default effects block is not written");
        assert_eq!(surface, ChartSurface::default());

        let format = ChartFormat {
            text: [("chart".to_string(), ChartTextFormat::default())].into_iter().collect(),
            series: [(0, ChartSeriesFormat::default())].into_iter().collect(),
            ..Default::default()
        };
        let json = serde_json::to_value(&format).expect("serialize");
        assert!(json.as_object().expect("format object").get("effects").is_none());
        assert!(json["chart_area"].get("effects").is_none());
        assert!(json["text"]["chart"].get("effects").is_none());
        assert!(json["series"]["0"].get("effects").is_none());

        let plain = ChartFormat {
            chart_area: ChartSurface { effects: ChartEffects::default(), ..Default::default() },
            plot_area: ChartSurface { effects: ChartEffects::default(), ..Default::default() },
            ..Default::default()
        };
        assert!(plain.is_default(), "all-default effects do not make a format non-default");

        let mut set = ChartFormat::default();
        set.plot_area.effects.soft_edge = Some(ChartSoftEdge { radius: 2.0 });
        assert!(!set.is_default(), "a real effect makes the format non-default");
    }

    #[test]
    fn text_roles_inherit_effects_and_default_floats_are_finite() {
        let blur = ChartEffects { blur: Some(ChartBlur { radius: 2.0 }), ..Default::default() };
        let format = ChartFormat {
            text: [("chart".to_string(), ChartTextFormat { effects: blur.clone(), ..Default::default() })].into_iter().collect(),
            ..Default::default()
        };
        assert_eq!(format.text_style("title").effects, blur);

        assert!(ChartBlur::default().radius.is_finite());
        assert!(ChartSoftEdge::default().radius.is_finite());
        assert!(ChartShadow::default().blur.is_none() && ChartGlow::default().radius.is_none());
        assert!(ChartReflection::default().start_alpha.is_none());
    }

    fn three_stop_gradient() -> ChartGradient {
        ChartGradient {
            stops: vec![
                ChartGradientStop { pos: 0, color: [10, 20, 30, 255], alpha: Some(20) },
                ChartGradientStop { pos: 500, color: [40, 50, 60, 255], alpha: None },
                ChartGradientStop { pos: 1000, color: [70, 80, 90, 255], alpha: Some(100) },
            ],
            angle: Some(45.0),
            path: Some(ChartGradientPath::Linear),
        }
    }

    #[test]
    fn a_gradient_roundtrips_on_a_surface_a_series_and_a_text_format() {
        let gradient = three_stop_gradient();
        let surface = ChartSurface { gradient: Some(gradient.clone()), ..Default::default() };
        let back: ChartSurface = serde_json::from_str(&serde_json::to_string(&surface).expect("serialize")).expect("deserialize");
        assert_eq!(back, surface);

        let series = ChartSeriesFormat { gradient: Some(gradient.clone()), ..Default::default() };
        let back: ChartSeriesFormat = serde_json::from_str(&serde_json::to_string(&series).expect("serialize")).expect("deserialize");
        assert_eq!(back, series);

        let text = ChartTextFormat { gradient: Some(gradient.clone()), ..Default::default() };
        let back: ChartTextFormat = serde_json::from_str(&serde_json::to_string(&text).expect("serialize")).expect("deserialize");
        assert_eq!(back, text);

        let format = ChartFormat {
            chart_area: ChartSurface { gradient: Some(gradient.clone()), ..Default::default() },
            plot_area: ChartSurface { gradient: Some(gradient.clone()), ..Default::default() },
            ..Default::default()
        };
        let back: ChartFormat = serde_json::from_str(&serde_json::to_string(&format).expect("serialize")).expect("deserialize");
        assert_eq!(back, format);
        assert_eq!(back.chart_area.gradient.as_ref().map(|g| g.stops.len()), Some(3));
    }

    #[test]
    fn a_gradient_needs_two_stops_after_sanitizing() {
        assert_eq!(ChartGradient::default().sanitized(), None, "no stops cannot render");
        let one = ChartGradient { stops: vec![ChartGradientStop { pos: 400, color: [1, 2, 3, 255], alpha: None }], ..Default::default() };
        assert_eq!(one.sanitized(), None, "one stop is not a gradient");
        assert!(ChartGradient::two_stop([0, 0, 0, 255], [255, 255, 255, 255]).sanitized().is_some());
    }

    #[test]
    fn too_many_stops_are_clamped_to_ten() {
        let stops = (0..12).map(|i| ChartGradientStop { pos: i * 90, color: [i as u8; 4], alpha: None }).collect();
        let sanitized = ChartGradient { stops, ..Default::default() }.sanitized().expect("twelve stops sanitize");
        assert_eq!(sanitized.stops.len(), 10);
    }

    #[test]
    fn stops_are_sorted_deduplicated_and_clamped() {
        let later = ChartGradientStop { pos: 800, color: [2, 2, 2, 255], alpha: None };
        let gradient = ChartGradient {
            stops: vec![
                ChartGradientStop { pos: 800, color: [1, 1, 1, 255], alpha: None },
                ChartGradientStop { pos: 200, color: [9, 9, 9, 255], alpha: None },
                later.clone(),
                ChartGradientStop { pos: 5000, color: [4, 4, 4, 255], alpha: None },
                ChartGradientStop { pos: 1000, color: [5, 5, 5, 255], alpha: None },
            ],
            ..Default::default()
        };
        let sanitized = gradient.sanitized().expect("two or more distinct positions");
        assert_eq!(sanitized.stops.iter().map(|stop| stop.pos).collect::<Vec<_>>(), vec![200, 800, 1000]);
        assert_eq!(sanitized.stops[1], later, "the last stop at a position wins");
        assert_eq!(sanitized.stops[2].color, [5, 5, 5, 255], "positions above 1000 clamp and dedupe");
    }

    #[test]
    fn the_angle_is_normalized_and_forces_the_linear_path() {
        let mut gradient = three_stop_gradient();
        gradient.path = Some(ChartGradientPath::Rect);
        gradient.angle = Some(450.0);
        let sanitized = gradient.sanitized().expect("three stops");
        assert_eq!(sanitized.angle, Some(90.0));
        assert_eq!(sanitized.path, Some(ChartGradientPath::Linear));

        gradient.angle = Some(-90.0);
        assert_eq!(gradient.sanitized().expect("three stops").angle, Some(270.0));

        gradient.angle = Some(360.0);
        assert_eq!(gradient.sanitized().expect("three stops").angle, Some(0.0));

        gradient.angle = Some(f32::INFINITY);
        let sanitized = gradient.sanitized().expect("three stops");
        assert_eq!(sanitized.angle, None, "a non-finite angle is dropped");
        assert_eq!(sanitized.path, Some(ChartGradientPath::Rect), "a dropped angle leaves the path alone");
    }

    #[test]
    fn two_stop_builds_a_preset_gradient() {
        let gradient = ChartGradient::two_stop([1, 2, 3, 255], [4, 5, 6, 255]);
        assert_eq!(gradient.stops.len(), 2);
        assert_eq!((gradient.stops[0].pos, gradient.stops[1].pos), (0, 1000));
        assert_eq!((gradient.stops[0].color, gradient.stops[1].color), ([1, 2, 3, 255], [4, 5, 6, 255]));
        assert!(gradient.angle.is_none() && gradient.path.is_none());
    }

    #[test]
    fn default_gradients_are_omitted_and_do_not_change_defaults() {
        let surface = ChartSurface { gradient: None, ..Default::default() };
        let json = serde_json::to_value(&surface).expect("serialize");
        assert!(json.get("gradient").is_none());

        let text = ChartTextFormat::default();
        let json = serde_json::to_value(&text).expect("serialize");
        assert!(json.get("gradient").is_none());

        let series = ChartSeriesFormat::default();
        let json = serde_json::to_value(&series).expect("serialize");
        assert!(json.get("gradient").is_none());

        let format = ChartFormat {
            chart_area: ChartSurface { gradient: None, ..Default::default() },
            plot_area: ChartSurface { gradient: None, ..Default::default() },
            ..Default::default()
        };
        let json = serde_json::to_value(&format).expect("serialize");
        assert!(json["chart_area"].get("gradient").is_none());
        assert!(json["plot_area"].get("gradient").is_none());
        assert!(format.is_default(), "an absent gradient keeps the format default");
    }

    #[test]
    fn a_gradient_replaces_the_solid_fill() {
        let mut surface = ChartSurface { fill: Some([1, 2, 3, 255]), ..Default::default() };
        assert_eq!(surface.solid_fill(), Some([1, 2, 3, 255]));
        surface.gradient = Some(ChartGradient::two_stop([4, 5, 6, 255], [7, 8, 9, 255]));
        assert_eq!(surface.solid_fill(), None, "the gradient wins over the solid fill");

        let mut series = ChartSeriesFormat { fill_color: Some([1, 2, 3, 255]), ..Default::default() };
        assert_eq!(series.solid_fill(), Some([1, 2, 3, 255]));
        series.gradient = Some(ChartGradient::two_stop([4, 5, 6, 255], [7, 8, 9, 255]));
        assert_eq!(series.solid_fill(), None);
    }

    #[test]
    fn the_preset_list_holds_each_schema_name_once() {
        assert_eq!(PATTERN_PRESETS.len(), 54);
        let mut seen = std::collections::HashSet::new();
        for preset in PATTERN_PRESETS {
            assert!(seen.insert(preset), "{preset} is listed twice");
        }
        assert!(PATTERN_PRESETS.contains(&"pct5") && PATTERN_PRESETS.contains(&"zigZag"));
    }

    fn diag_cross_pattern() -> ChartPattern {
        ChartPattern { preset: "diagCross".into(), foreground: [10, 20, 30, 255], background: [200, 210, 220, 128] }
    }

    #[test]
    fn a_pattern_roundtrips_on_a_surface_a_series_and_a_text_format() {
        let pattern = diag_cross_pattern();
        let surface = ChartSurface { pattern: Some(pattern.clone()), ..Default::default() };
        let back: ChartSurface = serde_json::from_str(&serde_json::to_string(&surface).expect("serialize")).expect("deserialize");
        assert_eq!(back, surface);
        let json = serde_json::to_value(&surface).expect("serialize");
        assert_eq!(json["pattern"]["preset"], "diagCross");
        assert_eq!(json["pattern"]["foreground"], serde_json::json!([10, 20, 30, 255]));
        assert_eq!(json["pattern"]["background"], serde_json::json!([200, 210, 220, 128]));

        let series = ChartSeriesFormat { pattern: Some(pattern.clone()), ..Default::default() };
        let back: ChartSeriesFormat = serde_json::from_str(&serde_json::to_string(&series).expect("serialize")).expect("deserialize");
        assert_eq!(back, series);

        let text = ChartTextFormat { pattern: Some(pattern.clone()), ..Default::default() };
        let back: ChartTextFormat = serde_json::from_str(&serde_json::to_string(&text).expect("serialize")).expect("deserialize");
        assert_eq!(back, text);

        let format = ChartFormat {
            chart_area: ChartSurface { pattern: Some(pattern.clone()), ..Default::default() },
            plot_area: ChartSurface { pattern: Some(pattern), ..Default::default() },
            ..Default::default()
        };
        let back: ChartFormat = serde_json::from_str(&serde_json::to_string(&format).expect("serialize")).expect("deserialize");
        assert_eq!(back, format);
    }

    #[test]
    fn only_a_known_pattern_preset_survives_sanitizing() {
        let valid = diag_cross_pattern();
        assert_eq!(valid.clone().sanitized(), Some(valid), "a schema preset keeps its colours unchanged");
        for preset in ["", "DiagCross", "solid", "pct15", "noFill"] {
            let pattern = ChartPattern { preset: preset.into(), ..Default::default() };
            assert_eq!(pattern.sanitized(), None, "{preset:?} is not a pattern preset");
        }
        assert_eq!(ChartPattern::default().sanitized(), None, "the default carries no preset");
    }

    #[test]
    fn a_pattern_replaces_the_solid_fill() {
        let mut surface = ChartSurface { fill: Some([1, 2, 3, 255]), ..Default::default() };
        assert_eq!(surface.solid_fill(), Some([1, 2, 3, 255]));
        surface.pattern = Some(diag_cross_pattern());
        assert_eq!(surface.solid_fill(), None, "the pattern wins over the solid fill");
        surface.gradient = Some(ChartGradient::two_stop([4, 5, 6, 255], [7, 8, 9, 255]));
        assert_eq!(surface.solid_fill(), None, "a pattern beside a gradient still suppresses the fill");

        let mut series = ChartSeriesFormat { fill_color: Some([1, 2, 3, 255]), ..Default::default() };
        assert_eq!(series.solid_fill(), Some([1, 2, 3, 255]));
        series.pattern = Some(diag_cross_pattern());
        assert_eq!(series.solid_fill(), None);
    }

    #[test]
    fn default_patterns_are_omitted_and_do_not_change_defaults() {
        assert!(ChartSurface::default().is_default());
        let json = serde_json::to_value(ChartSurface::default()).expect("serialize");
        assert!(json.get("pattern").is_none());
        let json = serde_json::to_value(ChartTextFormat::default()).expect("serialize");
        assert!(json.get("pattern").is_none());
        let json = serde_json::to_value(ChartSeriesFormat::default()).expect("serialize");
        assert!(json.get("pattern").is_none());

        let format = ChartFormat {
            chart_area: ChartSurface { pattern: None, ..Default::default() },
            plot_area: ChartSurface { pattern: None, ..Default::default() },
            ..Default::default()
        };
        let json = serde_json::to_value(&format).expect("serialize");
        assert!(json["chart_area"].get("pattern").is_none());
        assert!(json["plot_area"].get("pattern").is_none());
        assert!(format.is_default(), "an absent pattern keeps the format default");
    }
}

#[cfg(test)]
mod equation_cache_tests {
    use super::{EquationCache, source_key};

    thread_local! {
        /// How many sources `source_key` has hashed on this thread.
        pub(super) static HASHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    fn glyphs(c: &EquationCache, src: &str) -> Option<String> {
        let list = c.get(src)?.ok()?;
        Some(list.items.iter().filter_map(|i| if let gridcraft_math::Item::Glyph(g) = i { Some(g.ch) } else { None }).collect())
    }

    #[test]
    fn a_hash_collision_never_returns_another_sources_layout() {
        let (a, b) = ("x^2", "y^3");
        let mut c = EquationCache::default();
        assert!(c.refresh(a));
        assert_eq!(glyphs(&c, a).as_deref(), Some("x2"));
        // Forge a collision: the entry claims `b`'s hash; `b` has `a`'s length, so only the
        // full comparison tells them apart.
        c.key = source_key(b);
        assert!(c.get(b).is_none(), "`b` is a miss, not `a`'s layout");
        assert!(c.refresh(b), "`b` is laid out afresh");
        assert_eq!(glyphs(&c, b).as_deref(), Some("y3"));
        assert!(c.get(a).is_none(), "the entry is `b`'s now");
        // A refusal does not answer for a colliding source either.
        c.refuse(a, "not laid out");
        c.key = source_key(b);
        assert!(c.get(b).is_none());
    }

    #[test]
    fn sources_over_the_cap_are_not_copied_hashed_or_laid_out() {
        let long = "x".repeat(gridcraft_math::MAX_SOURCE_BYTES + 1);
        let mut c = EquationCache::default();
        HASHES.with(|h| h.set(0));
        assert!(matches!(c.get(&long), Some(Err(e)) if e.message.contains("4096")), "answered before any refresh");
        assert!(c.refresh(&long));
        assert!(c.source.is_none(), "an over-cap source is not kept");
        assert_eq!(c.key, 0, "nor hashed");
        assert!(matches!(c.get(&long), Some(Err(_))));
        assert!(!c.refresh(&long), "still cached");
        let other = "y".repeat(gridcraft_math::MAX_SOURCE_BYTES + 1);
        assert!(matches!(c.get(&other), Some(Err(_))), "another over-cap source gets the same answer");
        assert_eq!(HASHES.with(|h| h.get()), 0, "nothing over the cap is hashed");
        // Within the cap the lookup is unchanged: a hash, then the source compared in full.
        assert!(c.refresh("x"));
        assert!(c.get("x").is_some_and(|r| r.is_ok()));
        assert!(HASHES.with(|h| h.get()) >= 2);
    }

    #[test]
    #[allow(clippy::disallowed_methods)] // tests run only off wasm, where the clock exists
    fn a_source_of_a_megabyte_is_looked_up_without_being_read() {
        // The sheet painter asks the cache every frame and the PDF export every draw; a source
        // read from a file can be megabytes, and the lookup must not scan it each time.
        let big = "l".repeat(1 << 20);
        let mut c = EquationCache::default();
        c.refuse(&big, "budget");
        HASHES.with(|h| h.set(0));
        let start = std::time::Instant::now();
        for _ in 0..1000 {
            assert!(matches!(c.get(&big), Some(Err(_))));
        }
        let took = start.elapsed();
        assert_eq!(HASHES.with(|h| h.get()), 0, "a thousand lookups read nothing");
        assert!(took < std::time::Duration::from_millis(500), "{took:?}");
    }
}
