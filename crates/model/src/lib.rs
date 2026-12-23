//! The GridCraft document model: workbooks, sheets, a copy-on-write cell store, interned
//! styles, defined names, tables, conditional formats, validation, comments, charts and print
//! settings. Pure data; calculation lives in `gridcraft-calc`.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

::core::cfg_select! { craft_wingman => { ::craft_ai_agents::wingman::host!(); } _ => {
pub mod b64;
pub mod cell;
mod cellmap;
pub mod custom_properties;
pub mod features;
pub mod macros;
pub mod paper;
pub mod password;
pub mod preserved;
pub mod python;
pub mod sheet;
pub mod store;
pub mod style;
pub mod workbook;

pub use cell::{Cell, CellPicture, Formula};
pub use custom_properties::CustomProperties;
pub use features::*;
pub use macros::*;
pub use password::PasswordHash;
pub use preserved::{DroppedPart, Preserved, PreservedChart, PreservedPart, PreservedRel, PreservedSheet, PreservedXml};
pub use python::{PyCode, PyOutput};
pub use sheet::{DEFAULT_COL_WIDTH, DEFAULT_ROW_HEIGHT, LineIndex, Sheet, SheetUid, SheetViewMode, SheetViewZooms, Visibility, points_to_chars};
pub use store::CellStore;
pub use style::{
    Alignment, BorderLine, BorderStyle, Borders, Color, Fill, Font, HAlign, NumFmt, PatternType, ReadingOrder, Style, StyleId, StyleTable, Theme,
    Underline, VAlign, VertAlign,
};
pub use workbook::{
    CalcMode, CalcSettings, DefinedName, DefinedNames, DocProps, EQUATION_BUDGET_MESSAGE, IndirectReferenceSyntax, MAX_EQUATION_LAYOUT_BYTES,
    NamesMut, PhoneticProps, PhoneticRun, PhoneticString, RefHost, ScriptDefault, ShowObjects, TextDefaults, Workbook, WorkbookView,
    WriteReservation,
};

/// Font used for new workbooks. Only a name: renderers substitute an available open font
/// (e.g. the metric-compatible Carlito) when it isn't installed.
pub const DEFAULT_FONT: &str = "Calibri";
pub const DEFAULT_FONT_SIZE: f32 = 11.0;
}} // wingman:host
