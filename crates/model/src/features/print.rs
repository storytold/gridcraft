use super::{CellRef, RangeRef};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Orientation {
    #[default]
    Portrait,
    Landscape,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrintSettings {
    pub orientation: Orientation,
    /// Paper size name (`Letter`, `A4`, `Legal`…; see [`crate::paper`]). Empty means no paper is
    /// stated, so the printer's or locale's paper applies: a reader may leave it so for a file
    /// that states none (none does yet). Print layout falls back to Letter and XLSX writes no
    /// `paperSize`. New sheets default to Letter.
    pub paper: String,
    /// Margins in inches: left, right, top, bottom, header, footer.
    pub margins: [f32; 6],
    pub print_area: Option<RangeRef>,
    pub title_rows: Option<(u32, u32)>,
    pub title_cols: Option<(u32, u32)>,
    /// Percent scale, or fit to pages (wide, tall).
    pub scale: u16,
    pub fit_to: Option<(u16, u16)>,
    pub gridlines: bool,
    pub headings: bool,
    /// Print worksheet cells without graphics or gridlines (XLSX `pageSetup draft`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub draft: bool,
    pub center_h: bool,
    pub center_v: bool,
    /// XLSX `pageSetup errors`. Absent uses Displayed without adding metadata on save.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_print_mode: Option<ErrorPrintMode>,
    /// The header and footer of odd pages, and of every page unless the variants below apply.
    pub header: String,
    pub footer: String,
    pub row_breaks: Vec<u32>,
    pub col_breaks: Vec<u32>,
    /// The sheet's XLSX `pageSetup blackAndWhite` flag. Preserve an explicit off value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub black_and_white: Option<bool>,
    /// Different First Page: the sheet's first printed page uses `first_header`/`first_footer`.
    #[serde(default)]
    pub different_first: bool,
    /// Different Odd & Even Pages: even-numbered pages use `even_header`/`even_footer`.
    #[serde(default)]
    pub different_odd_even: bool,
    #[serde(default)]
    pub first_header: String,
    #[serde(default)]
    pub first_footer: String,
    #[serde(default)]
    pub even_header: String,
    #[serde(default)]
    pub even_footer: String,
    /// Scale with Document / Align with Page Margins (both on unless a file turned them off).
    #[serde(default = "yes")]
    pub hf_scale_with_doc: bool,
    #[serde(default = "yes")]
    pub hf_align_with_margins: bool,
    /// Page Setup › Sheet › Page order: the sequence pages are numbered and printed in when the
    /// sheet is more than one page wide and tall.
    #[serde(default)]
    pub page_order: PageOrder,
    /// Left out when the whole workbook prints or exports to PDF, unless every visible sheet is
    /// (an OpenDocument sheet's `table:print="false"`; Excel has no such flag).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub excluded: bool,
    /// Page Setup › Page › First page number: the number the sheet's first printed page takes,
    /// or `None` for Automatic (XLSX `pageSetup firstPageNumber` with `useFirstPageNumber`). Left
    /// out of a JSON workbook when Automatic, so files without it are written as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_page_number: Option<u32>,

    /// Pictures in header and footer sections (`&G`, #1257), at most one per section and kind
    /// of page. A picture prints where its section's header or footer text has `&G`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hf_pictures: Vec<HfPicture>,
    /// Imported XLSX `pageSetup cellComments` for legacy notes. An absent setting stays absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_print_mode: Option<NotePrintMode>,
}

/// SpreadsheetML cell-error display for print (ISO/IEC 29500-1, ST_PrintError).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorPrintMode {
    Displayed,
    Blank,
    Dash,
    #[serde(rename = "NA", alias = "na")]
    Na,
}

impl ErrorPrintMode {
    pub fn id(self) -> &'static str {
        match self {
            Self::Displayed => "displayed",
            Self::Blank => "blank",
            Self::Dash => "dash",
            Self::Na => "NA",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        match id {
            "displayed" => Some(Self::Displayed),
            "blank" => Some(Self::Blank),
            "dash" => Some(Self::Dash),
            "NA" => Some(Self::Na),
            _ => None,
        }
    }
}

/// Most pictures a sheet's headers and footers hold: one per section (3) × header or footer ×
/// kind of page (odd, first, even).
pub const MAX_HF_PICTURES: usize = 18;

/// A picture in a header or footer section.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HfPicture {
    /// The pages it prints on.
    pub page: HfPage,
    /// In the footer (else the header).
    pub footer: bool,
    /// The section: 0 left, 1 centre, 2 right.
    pub section: u8,
    /// Printed size in points (before Scale with Document).
    pub width: f32,
    pub height: f32,
    /// Encoded bytes (PNG, JPEG…) as the file holds them, base64 in JSON. Shared, so an undo
    /// step doesn't copy the picture.
    #[serde(with = "crate::b64::shared")]
    pub data: std::sync::Arc<Vec<u8>>,
    /// Its media type (`image/png`).
    pub mime: String,
    /// Its title (Excel keeps the inserted file's name).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// Excel's crop and colour settings for it (`cropleft`, `gain`, `grayscale`…), kept as read
    /// and written back; GridCraft doesn't apply them yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub adjust: Vec<(String, String)>,
}

impl HfPicture {
    /// Whether it is the picture of section `section` of the header (`footer` false) or footer
    /// of pages of kind `page`.
    pub fn is_at(&self, page: HfPage, footer: bool, section: usize) -> bool {
        self.page == page && self.footer == footer && usize::from(self.section) == section
    }
}

fn yes() -> bool {
    true
}

/// The sequence of a sheet's pages (XLSX `pageSetup pageOrder`, ECMA-376 `ST_PageOrder`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PageOrder {
    /// Down the first column of pages, then down the next one (Excel's default).
    #[default]
    DownThenOver,
    /// Across the first row of pages, then across the next one.
    OverThenDown,
}

impl PageOrder {
    /// The id `pageLayout.pageSetup` takes and XLSX writes.
    pub fn id(self) -> &'static str {
        match self {
            PageOrder::DownThenOver => "downThenOver",
            PageOrder::OverThenDown => "overThenDown",
        }
    }
    pub fn parse(id: &str) -> Option<PageOrder> {
        match id {
            "downThenOver" => Some(PageOrder::DownThenOver),
            "overThenDown" => Some(PageOrder::OverThenDown),
            _ => None,
        }
    }
    /// The 0-based place in the printed sequence of the page in page row `row` and page column
    /// `col`, on a sheet `rows` pages tall and `cols` pages wide.
    pub fn index(self, row: usize, col: usize, rows: usize, cols: usize) -> usize {
        match self {
            PageOrder::DownThenOver => col.saturating_mul(rows).saturating_add(row),
            PageOrder::OverThenDown => row.saturating_mul(cols).saturating_add(col),
        }
    }
}

/// How XLSX requests printing the sheet's legacy notes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NotePrintMode {
    None,
    AsDisplayed,
    AtEnd,
}

impl NotePrintMode {
    pub fn id(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::AsDisplayed => "asDisplayed",
            Self::AtEnd => "atEnd",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        match id {
            "none" => Some(Self::None),
            "asDisplayed" => Some(Self::AsDisplayed),
            "atEnd" => Some(Self::AtEnd),
            _ => None,
        }
    }
}

/// Which header/footer pair a printed page uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HfPage {
    Odd,
    Even,
    First,
}

impl HfPage {
    pub fn id(self) -> &'static str {
        match self {
            HfPage::Odd => "odd",
            HfPage::Even => "even",
            HfPage::First => "first",
        }
    }
    pub fn parse(id: &str) -> Option<HfPage> {
        match id {
            "odd" | "all" => Some(HfPage::Odd),
            "even" => Some(HfPage::Even),
            "first" => Some(HfPage::First),
            _ => None,
        }
    }
}

impl PrintSettings {
    /// The pair used by page `number` (1-based, as `&P` prints it); `first` is the sheet's first page.
    pub fn hf_page(&self, first: bool, number: usize) -> HfPage {
        if self.different_first && first {
            HfPage::First
        } else if self.different_odd_even && number.is_multiple_of(2) {
            HfPage::Even
        } else {
            HfPage::Odd
        }
    }
    /// The header (`footer` false) or footer of a page kind.
    pub fn hf(&self, page: HfPage, footer: bool) -> &String {
        match (page, footer) {
            (HfPage::Odd, false) => &self.header,
            (HfPage::Odd, true) => &self.footer,
            (HfPage::Even, false) => &self.even_header,
            (HfPage::Even, true) => &self.even_footer,
            (HfPage::First, false) => &self.first_header,
            (HfPage::First, true) => &self.first_footer,
        }
    }
    pub fn hf_mut(&mut self, page: HfPage, footer: bool) -> &mut String {
        match (page, footer) {
            (HfPage::Odd, false) => &mut self.header,
            (HfPage::Odd, true) => &mut self.footer,
            (HfPage::Even, false) => &mut self.even_header,
            (HfPage::Even, true) => &mut self.even_footer,
            (HfPage::First, false) => &mut self.first_header,
            (HfPage::First, true) => &mut self.first_footer,
        }
    }
    /// Any header or footer text at all (on any kind of page).
    pub fn has_header_footer(&self) -> bool {
        [&self.header, &self.footer, &self.first_header, &self.first_footer, &self.even_header, &self.even_footer].iter().any(|t| !t.is_empty())
    }
}

impl Default for PrintSettings {
    fn default() -> Self {
        PrintSettings {
            orientation: Orientation::Portrait,
            paper: "Letter".into(),
            margins: [0.7, 0.7, 0.75, 0.75, 0.3, 0.3],
            print_area: None,
            title_rows: None,
            title_cols: None,
            scale: 100,
            fit_to: None,
            gridlines: false,
            headings: false,
            draft: false,
            center_h: false,
            center_v: false,
            error_print_mode: None,
            header: String::new(),
            footer: String::new(),
            row_breaks: vec![],
            col_breaks: vec![],
            black_and_white: None,
            different_first: false,
            different_odd_even: false,
            first_header: String::new(),
            first_footer: String::new(),
            even_header: String::new(),
            even_footer: String::new(),
            hf_scale_with_doc: true,
            hf_align_with_margins: true,
            page_order: PageOrder::DownThenOver,
            excluded: false,
            first_page_number: None,
            hf_pictures: vec![],
            note_print_mode: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SheetProtection {
    /// Hash of the password, never the password itself. XLSX `sheetProtection` writes its Excel
    /// form ([`crate::PasswordHash::excel`]); a digest alone has none and is not written there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<crate::PasswordHash>,
    /// The internal hash older GridCraft JSON workbooks stored ([`password_hash`]); still
    /// verified when unprotecting, never written for new passwords.
    #[serde(rename = "password_hash", default, skip_serializing_if = "Option::is_none")]
    pub legacy_password_hash: Option<u64>,
    pub select_locked: bool,
    pub select_unlocked: bool,
    pub format_cells: bool,
    pub format_columns: bool,
    pub format_rows: bool,
    pub insert_columns: bool,
    pub insert_rows: bool,
    pub delete_columns: bool,
    pub delete_rows: bool,
    pub sort: bool,
    pub autofilter: bool,
}

/// Review › Allow Edit Ranges: cells that stay editable on a protected sheet, with or without a
/// password (XLSX `<protectedRange>`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EditRange {
    pub title: String,
    pub ranges: Vec<RangeRef>,
    pub password: Option<crate::PasswordHash>,
    /// Windows permissions (`securityDescriptor`), kept as read from the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security_descriptor: Option<String>,
}

impl EditRange {
    pub fn contains(&self, c: CellRef) -> bool {
        self.ranges.iter().any(|r| r.contains(c))
    }
}

/// The non-cryptographic password hash older GridCraft versions stored for sheet protection
/// (only verified now, see [`SheetProtection::legacy_password_hash`]).
pub fn password_hash(pw: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325 ^ 0x5348_4545_5443;
    for b in pw.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Outline grouping info for a row or column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LineInfo {
    /// Size in pixels at 96 dpi; `None` = default (rows auto-fit to content).
    pub size: Option<f32>,
    /// An imported XLSX column width when converting it to pixels loses precision.
    #[serde(skip)]
    pub xlsx_width: Option<f64>,
    pub hidden: bool,
    pub outline: u8,
    pub collapsed: bool,
    pub style: Option<crate::style::StyleId>,
    /// The size was set by the user. Rows without it follow their content's height; columns
    /// without it widen when a number format makes their numbers wider (`home.increaseDecimal`…).
    #[serde(default)]
    pub custom: bool,
}

impl LineInfo {
    /// A size edit replaces the original file width, including edits that land on the same pixel.
    pub fn set_size(&mut self, size: Option<f32>) {
        self.size = size;
        self.xlsx_width = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_order_numbers_pages_and_old_settings_load_down_then_over() {
        // Two pages tall, three wide: (row, col) → place in the printed sequence.
        let place = |order: PageOrder| [(0, 0), (1, 0), (0, 1), (1, 1), (0, 2), (1, 2)].map(|(r, c)| order.index(r, c, 2, 3));
        assert_eq!(place(PageOrder::DownThenOver), [0, 1, 2, 3, 4, 5]);
        assert_eq!(place(PageOrder::OverThenDown), [0, 3, 1, 4, 2, 5]);
        assert_eq!(PageOrder::OverThenDown.index(usize::MAX, usize::MAX, usize::MAX, usize::MAX), usize::MAX);
        for order in [PageOrder::DownThenOver, PageOrder::OverThenDown] {
            assert_eq!(PageOrder::parse(order.id()), Some(order));
        }
        assert_eq!(PageOrder::parse("OverThenDown"), None);
        // Saved under the same id the command takes; settings saved before the field existed load
        // with Excel's default.
        let mut p = PrintSettings { page_order: PageOrder::OverThenDown, ..Default::default() };
        let mut saved = serde_json::to_value(&p).unwrap();
        assert_eq!(saved["page_order"], "overThenDown");
        assert!(saved.as_object_mut().unwrap().remove("page_order").is_some());
        p = serde_json::from_value(saved).unwrap();
        assert_eq!(p, PrintSettings::default());
    }

    #[test]
    fn excluded_is_saved_only_when_set_and_old_settings_load_included() {
        let saved = serde_json::to_value(PrintSettings::default()).unwrap();
        assert!(saved.get("excluded").is_none());
        let p = PrintSettings { excluded: true, ..Default::default() };
        let saved = serde_json::to_value(&p).unwrap();
        assert_eq!(saved["excluded"], true);
        assert_eq!(serde_json::from_value::<PrintSettings>(saved).unwrap(), p);
    }

    #[test]
    fn first_page_number_is_saved_only_when_set() {
        // Automatic writes nothing, so a JSON workbook without a first page number is unchanged and
        // one saved before the field existed loads as Automatic.
        let saved = serde_json::to_value(PrintSettings::default()).unwrap();
        assert!(saved.get("first_page_number").is_none(), "{saved}");
        assert_eq!(serde_json::from_value::<PrintSettings>(saved).unwrap().first_page_number, None);
        let p = PrintSettings { first_page_number: Some(7), ..Default::default() };
        let saved = serde_json::to_value(&p).unwrap();
        assert_eq!(saved["first_page_number"], 7);
        assert_eq!(serde_json::from_value::<PrintSettings>(saved).unwrap(), p);
    }
}
