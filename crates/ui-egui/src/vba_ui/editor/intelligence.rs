//! Read-only project browser and bounded completion. Suggestions never evaluate VBA.
use super::{Draft, Json, Module, Snapshot};
mod resolve;
mod signature;
#[derive(Clone, Debug, Default)]
pub(super) struct Symbol {
    pub name: String,
    pub kind: String,
    pub ty: String,
    pub scope: String,
    pub line: u32,
    pub public: bool,
    pub signature: String,
}
impl Symbol {
    pub fn parse(v: &Json) -> Result<Self, String> {
        let text = |k: &str, max| {
            v.get(k)
                .and_then(Json::as_str)
                .filter(|s| s.len() <= max && !s.contains(['\0', '\n', '\r']))
                .map(str::to_owned)
                .ok_or_else(|| format!("Invalid symbol {k}"))
        };
        Ok(Self {
            name: text("name", 1024)?,
            kind: text("kind", 64)?,
            ty: text("type", 1024)?,
            scope: text("scope", 1024)?,
            line: v["line"].as_u64().filter(|n| *n <= 1_048_576).ok_or("Invalid symbol line")? as u32,
            public: v["public"].as_bool().ok_or("Invalid symbol visibility")?,
            signature: text("signature", 4096)?,
        })
    }
}
#[derive(Default)]
pub(super) struct Browser {
    pub query: String,
    pub selected: Option<(String, Symbol)>,
}
#[derive(Clone, Debug)]
pub(super) struct Candidate {
    pub name: String,
    pub detail: String,
}
#[derive(Default)]
pub(super) struct Completion {
    pub open: bool,
    pub force: bool,
    pub selected: usize,
    help: signature::State,
    anchor: Option<egui::Pos2>,
    popup: Option<egui::Rect>,
    context: Option<Context>,
    items: Vec<Candidate>,
    caret: usize,
}
#[derive(Clone, Debug)]
pub(super) struct Context {
    pub start: usize,
    pub end: usize,
    pub prefix: String,
    pub receiver: Option<String>,
}
fn ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}
fn byte_at(s: &str, n: usize) -> usize {
    s.char_indices().nth(n).map(|(i, _)| i).unwrap_or(s.len())
}
pub(super) fn context(s: &str, caret: usize) -> Option<Context> {
    let end = byte_at(s, caret);
    let prefix = s.get(..end)?;
    // The syntax highlighter already understands VBA escaped quotes and Rem comments.
    if super::super::super::code_editor::highlight(prefix, super::super::super::code_editor::Lang::Vba).iter().any(|(r, t)| {
        r.end == end
            && r.start < end
            && match t {
                super::super::super::code_editor::Token::Comment => !prefix.ends_with('\n'),
                super::super::super::code_editor::Token::String => {
                    let span = prefix.get(r.clone()).unwrap_or_default();
                    let quotes = span.chars().filter(|c| *c == '"').count();
                    quotes % 2 != 0
                }
                _ => false,
            }
    }) {
        return None;
    }
    let start = prefix.char_indices().rev().take_while(|(_, c)| ident(*c)).last().map(|(i, _)| i).unwrap_or(end);
    let word = prefix.get(start..)?;
    if word.len() > 255 {
        return None;
    }
    let before = prefix.get(..start)?.trim_end();
    let receiver = if let Some(v) = before.strip_suffix('.') { Some(resolve::receiver(v)?) } else { None };
    Some(Context { start, end, prefix: word.into(), receiver })
}
// Conservative draft declaration lookup: ordinary Dim/Static/module variables and parameters.
fn draft_type(source: &str, line: usize, name: &str, wanted_scope: &str) -> Option<String> {
    let mut scope = String::new();
    let mut global = None;
    let mut local = None;
    for text in source.lines().take(line) {
        let text = text.trim();
        let head = text.split_whitespace().next().unwrap_or_default();
        if text.to_ascii_lowercase().starts_with("end sub")
            || text.to_ascii_lowercase().starts_with("end function")
            || text.to_ascii_lowercase().starts_with("end property")
        {
            scope.clear();
            continue;
        }
        if !["Dim", "Static", "Public", "Private", "Friend", "Sub", "Function", "Property"].iter().any(|k| head.eq_ignore_ascii_case(k)) {
            continue;
        }
        let spans = crate::code_editor::highlight(text, crate::code_editor::Lang::Vba);
        let mut tokens = Vec::new();
        let mut word = String::new();
        for (at, ch) in text.char_indices() {
            if spans.iter().any(|(r, t)| r.contains(&at) && matches!(t, crate::code_editor::Token::Comment | crate::code_editor::Token::String)) {
                if !word.is_empty() {
                    tokens.push(std::mem::take(&mut word));
                }
                continue;
            }
            if ident(ch) {
                if word.len() < 255 {
                    word.push(ch);
                }
            } else {
                if !word.is_empty() {
                    tokens.push(std::mem::take(&mut word));
                }
                if matches!(ch, '(' | ')' | ',' | '.') {
                    tokens.push(ch.to_string());
                }
            }
            if tokens.len() >= 256 {
                break;
            }
        }
        if !word.is_empty() {
            tokens.push(word);
        }
        if let Some(i) =
            tokens.iter().position(|t| t.eq_ignore_ascii_case("Sub") || t.eq_ignore_ascii_case("Function") || t.eq_ignore_ascii_case("Property"))
        {
            let mut index = i + 1;
            if tokens.get(i).is_some_and(|t| t.eq_ignore_ascii_case("Property")) {
                index += 1;
            }
            scope = tokens.get(index).cloned().unwrap_or_default();
        }
        if !scope.is_empty() && !scope.eq_ignore_ascii_case(wanted_scope) {
            continue;
        }
        if let Some(i) = tokens.iter().position(|t| t.eq_ignore_ascii_case(name)) {
            let mut j = i + 1;
            if tokens.get(j).is_some_and(|s| s == "(") {
                let mut nesting = 0usize;
                while let Some(t) = tokens.get(j) {
                    j += 1;
                    if t == "(" {
                        nesting += 1;
                    }
                    if t == ")" {
                        nesting = nesting.saturating_sub(1);
                        if nesting == 0 {
                            break;
                        }
                    }
                }
            }
            if !tokens.get(j).is_some_and(|s| s.eq_ignore_ascii_case("As")) {
                continue;
            }
            j += 1;
            if tokens.get(j).is_some_and(|s| s.eq_ignore_ascii_case("New")) {
                j += 1;
            }
            if let Some(first) = tokens.get(j) {
                let mut ty = first.clone();
                while tokens.get(j + 1).is_some_and(|s| s == ".") && tokens.get(j + 2).is_some() && ty.len() < 1024 {
                    if let Some(part) = tokens.get(j + 2) {
                        ty.push('.');
                        ty.push_str(part);
                    }
                    j += 2;
                }
                if scope.is_empty() {
                    global = Some(ty.clone());
                } else {
                    local = Some(ty.clone());
                }
            }
        }
    }
    local.or(global)
}
fn host_members(ty: &str) -> &'static [(&'static str, &'static str)] {
    match ty.to_ascii_lowercase().as_str() {
        "shapes" => &[("AddShape", "Shape"), ("AddTextbox", "Shape"), ("Item", "Shape"), ("Count", "Long"), ("Parent", "Worksheet")],
        "shape" => &[
            ("ID", "Long"),
            ("Name", "String"),
            ("Left", "Single"),
            ("Top", "Single"),
            ("Width", "Single"),
            ("Height", "Single"),
            ("Rotation", "Single"),
            ("Fill", "FillFormat"),
            ("Line", "LineFormat"),
            ("TextFrame", "TextFrame"),
            ("Delete", ""),
        ],
        "fillformat" => &[("ForeColor", "ColorFormat"), ("Visible", "Long")],
        "lineformat" => &[("ForeColor", "ColorFormat"), ("Visible", "Long"), ("Weight", "Single")],
        "colorformat" => &[("RGB", "Long")],
        "textframe" => &[("Characters", "Characters")],
        "characters" => &[("Text", "String")],
        "colorscalecriteria" => &[("Item", "ColorScaleCriterion"), ("Count", "Long")],
        "colorscalecriterion" => &[("Type", "Long"), ("Value", "Variant"), ("FormatColor", "FormatColor")],
        "formatcolor" => &[("Color", "Long"), ("ColorIndex", "Long")],
        "conditionvalue" => &[("Type", "Long"), ("Value", "Variant"), ("Modify", "")],
        "iconcriteria" => &[("Item", "IconCriterion"), ("Count", "Long")],
        "iconcriterion" => &[("Type", "Long"), ("Value", "Variant"), ("Operator", "Long")],
        "top10" => &[
            ("Rank", "Long"),
            ("Percent", "Boolean"),
            ("TopBottom", "Long"),
            ("Font", "Font"),
            ("Interior", "Interior"),
            ("Borders", "Borders"),
            ("Priority", "Long"),
            ("Delete", ""),
        ],
        "aboveaverage" => {
            &[("AboveBelow", "Long"), ("NumStdDev", "Long"), ("Font", "Font"), ("Interior", "Interior"), ("Borders", "Borders"), ("Delete", "")]
        }
        "uniquevalues" => &[("DupeUnique", "Long"), ("Font", "Font"), ("Interior", "Interior"), ("Borders", "Borders"), ("Delete", "")],
        "colorscale" => &[("ColorScaleCriteria", "ColorScaleCriteria"), ("AppliesTo", "Range"), ("Priority", "Long"), ("Delete", "")],
        "databar" => &[
            ("MinPoint", "ConditionValue"),
            ("MaxPoint", "ConditionValue"),
            ("BarColor", "FormatColor"),
            ("ShowValue", "Boolean"),
            ("BarFillType", "Long"),
            ("Priority", "Long"),
            ("Delete", ""),
        ],
        "iconsetcondition" => {
            &[("IconCriteria", "IconCriteria"), ("ReverseOrder", "Boolean"), ("ShowIconOnly", "Boolean"), ("Priority", "Long"), ("Delete", "")]
        }
        "formatconditions" => &[
            ("AddTop10", "Top10"),
            ("AddAboveAverage", "AboveAverage"),
            ("AddUniqueValues", "UniqueValues"),
            ("AddColorScale", "ColorScale"),
            ("AddDatabar", "Databar"),
            ("AddIconSetCondition", "IconSetCondition"),
            ("Add", "FormatCondition"),
            ("Item", "FormatCondition"),
            ("Count", "Long"),
            ("Delete", ""),
            ("Parent", "Range"),
        ],
        "formatcondition" => &[
            ("Modify", ""),
            ("Delete", ""),
            ("AppliesTo", "Range"),
            ("ModifyAppliesToRange", ""),
            ("Priority", "Long"),
            ("SetFirstPriority", ""),
            ("SetLastPriority", ""),
            ("StopIfTrue", "Boolean"),
            ("Type", "Long"),
            ("Operator", "Long"),
            ("Formula1", "String"),
            ("Formula2", "String"),
            ("Font", "Font"),
            ("Interior", "Interior"),
            ("NumberFormat", "String"),
            ("Borders", "Borders"),
            ("Parent", "FormatConditions"),
        ],
        "comment" => &[("Author", "String"), ("Text", "String"), ("Visible", "Boolean"), ("Parent", "Range"), ("Delete", "")],
        "comments" => &[("Count", "Long"), ("Item", "Comment")],
        "hyperlinks" => &[("Count", "Long"), ("Item", "Hyperlink"), ("Add", "Hyperlink"), ("Delete", "")],
        "hyperlink" => &[
            ("Address", "String"),
            ("SubAddress", "String"),
            ("ScreenTip", "String"),
            ("TextToDisplay", "String"),
            ("Range", "Range"),
            ("Delete", ""),
        ],
        "validation" => &[
            ("Add", ""),
            ("Delete", ""),
            ("Modify", ""),
            ("Type", "Long"),
            ("Formula1", "String"),
            ("Formula2", "String"),
            ("Operator", "Long"),
            ("InCellDropdown", "Boolean"),
            ("IgnoreBlank", "Boolean"),
            ("ShowInput", "Boolean"),
            ("ShowError", "Boolean"),
            ("InputTitle", "String"),
            ("InputMessage", "String"),
            ("ErrorTitle", "String"),
            ("ErrorMessage", "String"),
            ("AlertStyle", "Long"),
        ],
        "range" => &[
            ("Calculate", ""),
            ("Comment", "Comment"),
            ("AddComment", "Comment"),
            ("ClearComments", ""),
            ("Validation", "Validation"),
            ("FormatConditions", "FormatConditions"),
            ("Hyperlinks", "Hyperlinks"),
            ("ClearHyperlinks", ""),
            ("PrintOut", ""),
            ("PrintPreview", ""),
            ("Value", "Variant"),
            ("Value2", "Variant"),
            ("Formula", "Variant"),
            ("HasFormula", "Variant"),
            ("Locked", "Variant"),
            ("FormulaHidden", "Variant"),
            ("NumberFormat", "String"),
            ("Address", "String"),
            ("Font", "Font"),
            ("Interior", "Interior"),
            ("Borders", "Borders"),
            ("Cells", "Range"),
            ("Rows", "Range"),
            ("Columns", "Range"),
            ("Offset", "Range"),
            ("Resize", "Range"),
            ("Find", "Range"),
            ("FindNext", "Range"),
            ("FindPrevious", "Range"),
            ("Sort", ""),
            ("AutoFilter", ""),
            ("Copy", ""),
            ("Cut", ""),
            ("PasteSpecial", ""),
            ("Insert", ""),
            ("Delete", ""),
            ("CurrentRegion", "Range"),
            ("SpecialCells", "Range"),
            ("Areas", "Areas"),
            ("ListObject", "ListObject"),
            ("RowHeight", "Variant"),
            ("ColumnWidth", "Variant"),
            ("Height", "Double"),
            ("Width", "Double"),
            ("AutoFit", ""),
            ("Merge", ""),
            ("UnMerge", ""),
            ("MergeArea", "Range"),
            ("MergeCells", "Variant"),
            ("WrapText", "Variant"),
            ("HorizontalAlignment", "Variant"),
            ("VerticalAlignment", "Variant"),
            ("ClearContents", ""),
            ("ClearFormats", ""),
            ("Clear", ""),
        ],
        "worksheet" | "activesheet" => &[
            ("Calculate", ""),
            ("Shapes", "Shapes"),
            ("Comments", "Comments"),
            ("Hyperlinks", "Hyperlinks"),
            ("PageSetup", "PageSetup"),
            ("PrintOut", ""),
            ("PrintPreview", ""),
            ("Name", "String"),
            ("Range", "Range"),
            ("Cells", "Range"),
            ("Rows", "Range"),
            ("Columns", "Range"),
            ("Copy", ""),
            ("Move", ""),
            ("Protect", ""),
            ("Unprotect", ""),
            ("Visible", "Long"),
            ("ProtectContents", "Boolean"),
            ("ListObjects", "ListObjects"),
            ("ChartObjects", "ChartObjects"),
            ("Names", "Names"),
            ("AutoFilter", "AutoFilter"),
            ("AutoFilterMode", "Boolean"),
            ("FilterMode", "Boolean"),
            ("ShowAllData", ""),
        ],
        "application" => &[
            ("Calculate", ""),
            ("Calculation", "Long"),
            ("ChartObjects", "ChartObjects"),
            ("Workbooks", "Workbooks"),
            ("ActiveWorkbook", "Workbook"),
            ("ThisWorkbook", "Workbook"),
            ("InchesToPoints", "Double"),
            ("CentimetersToPoints", "Double"),
            ("Union", "Range"),
            ("Intersect", "Range"),
            ("Names", "Names"),
            ("ActiveSheet", "Worksheet"),
            ("Sheets", "Worksheets"),
            ("Worksheets", "Worksheets"),
            ("Range", "Range"),
            ("Cells", "Range"),
            ("EnableEvents", "Boolean"),
            ("WorksheetFunction", "WorksheetFunction"),
        ],
        "workbooks" => &[
            ("Count", "Long"),
            ("Item", "Workbook"),
            ("Add", "Workbook"),
            ("Open", "Workbook"),
            ("Parent", "Application"),
            ("Application", "Application"),
        ],
        "workbook" | "thisworkbook" => &[
            ("Activate", ""),
            ("ReadOnly", "Boolean"),
            ("Colors", "Variant"),
            ("ResetColors", ""),
            ("PrintOut", ""),
            ("PrintPreview", ""),
            ("Names", "Names"),
            ("Name", "String"),
            ("ActiveSheet", "Worksheet"),
            ("Sheets", "Worksheets"),
            ("Worksheets", "Worksheets"),
            ("Save", ""),
            ("SaveAs", ""),
            ("Close", ""),
            ("Saved", "Boolean"),
            ("FullName", "String"),
            ("Path", "String"),
        ],
        "pagesetup" => &[
            ("Orientation", "Variant"),
            ("PaperSize", "Variant"),
            ("LeftMargin", "Variant"),
            ("RightMargin", "Variant"),
            ("TopMargin", "Variant"),
            ("BottomMargin", "Variant"),
            ("HeaderMargin", "Variant"),
            ("FooterMargin", "Variant"),
            ("PrintArea", "Variant"),
            ("PrintTitleRows", "Variant"),
            ("PrintTitleColumns", "Variant"),
            ("Zoom", "Variant"),
            ("FitToPagesWide", "Variant"),
            ("FitToPagesTall", "Variant"),
            ("CenterHorizontally", "Variant"),
            ("CenterVertically", "Variant"),
            ("PrintGridlines", "Variant"),
            ("PrintHeadings", "Variant"),
            ("Order", "Variant"),
            ("LeftHeader", "Variant"),
            ("CenterHeader", "Variant"),
            ("RightHeader", "Variant"),
            ("LeftFooter", "Variant"),
            ("CenterFooter", "Variant"),
            ("RightFooter", "Variant"),
            ("Parent", "Worksheet"),
            ("Application", "Application"),
        ],
        "chartobjects" => &[
            ("Add", "ChartObject"),
            ("Item", "ChartObject"),
            ("Count", "Long"),
            ("Delete", ""),
            ("Parent", "Worksheet"),
            ("Application", "Application"),
        ],
        "chartobject" => &[
            ("Chart", "Chart"),
            ("Name", "String"),
            ("Index", "Long"),
            ("Left", "Double"),
            ("Top", "Double"),
            ("Width", "Double"),
            ("Height", "Double"),
            ("TopLeftCell", "Range"),
            ("BottomRightCell", "Range"),
            ("Delete", ""),
            ("Parent", "Worksheet"),
            ("Application", "Application"),
        ],
        "chart" => &[
            ("SetSourceData", ""),
            ("ChartType", "Long"),
            ("HasTitle", "Boolean"),
            ("ChartTitle", "ChartTitle"),
            ("HasLegend", "Boolean"),
            ("Legend", "Legend"),
            ("PlotBy", "Long"),
            ("SeriesCollection", "SeriesCollection"),
            ("Delete", ""),
            ("Parent", "ChartObject"),
            ("Application", "Application"),
        ],
        "charttitle" => &[("Text", "String"), ("Caption", "String"), ("Delete", ""), ("Parent", "Chart"), ("Application", "Application")],
        "legend" => &[("Position", "Long"), ("Delete", ""), ("Parent", "Chart"), ("Application", "Application")],
        "seriescollection" => &[("NewSeries", "Series"), ("Item", "Series"), ("Count", "Long"), ("Parent", "Chart"), ("Application", "Application")],
        "series" => &[
            ("Name", "String"),
            ("Index", "Long"),
            ("Values", "Variant"),
            ("XValues", "Variant"),
            ("ChartType", "Long"),
            ("AxisGroup", "Long"),
            ("Delete", ""),
            ("Parent", "Chart"),
            ("Application", "Application"),
        ],
        "listobjects" => &[("Item", "ListObject"), ("Add", "ListObject"), ("Count", "Long"), ("Parent", "Worksheet")],
        "listobject" => &[
            ("Name", "String"),
            ("DisplayName", "String"),
            ("Range", "Range"),
            ("DataBodyRange", "Range"),
            ("HeaderRowRange", "Range"),
            ("TotalsRowRange", "Range"),
            ("ListRows", "ListRows"),
            ("ListColumns", "ListColumns"),
            ("AutoFilter", "AutoFilter"),
            ("TableStyle", "String"),
            ("ShowTotals", "Boolean"),
            ("ShowHeaders", "Boolean"),
            ("ShowAutoFilter", "Boolean"),
            ("ShowTableStyleRowStripes", "Boolean"),
            ("ShowTableStyleColumnStripes", "Boolean"),
            ("ShowTableStyleFirstColumn", "Boolean"),
            ("ShowTableStyleLastColumn", "Boolean"),
            ("Index", "Long"),
            ("SourceType", "Long"),
            ("Resize", ""),
            ("Delete", ""),
            ("Unlist", ""),
            ("Parent", "Worksheet"),
        ],
        "listrows" => &[("Item", "ListRow"), ("Add", "ListRow"), ("Count", "Long"), ("Parent", "ListObject")],
        "listcolumns" => &[("Item", "ListColumn"), ("Add", "ListColumn"), ("Count", "Long"), ("Parent", "ListObject")],
        "listrow" => &[("Range", "Range"), ("Index", "Long"), ("Delete", ""), ("Parent", "ListObject")],
        "listcolumn" => &[
            ("Name", "String"),
            ("Range", "Range"),
            ("DataBodyRange", "Range"),
            ("TotalsRowRange", "Range"),
            ("TotalsCalculation", "Long"),
            ("Index", "Long"),
            ("Delete", ""),
            ("Parent", "ListObject"),
        ],
        "names" => &[("Item", "Name"), ("Add", "Name"), ("Count", "Long"), ("Parent", "Workbook")],
        "name" => {
            &[("Name", "String"), ("RefersTo", "String"), ("RefersToRange", "Range"), ("Visible", "Boolean"), ("Comment", "String"), ("Delete", "")]
        }
        "autofilter" => &[("Range", "Range"), ("Filters", "Filters"), ("FilterMode", "Boolean"), ("ShowAllData", ""), ("ApplyFilter", "")],
        "filters" => &[("Item", "Filter"), ("Count", "Long")],
        "filter" => &[("On", "Boolean"), ("Criteria1", "Variant"), ("Criteria2", "Variant"), ("Operator", "Long")],
        "font" => &[
            ("Bold", "Variant"),
            ("Italic", "Variant"),
            ("Color", "Variant"),
            ("ColorIndex", "Variant"),
            ("Size", "Variant"),
            ("Name", "Variant"),
            ("Parent", "Range"),
        ],
        "interior" => &[("Color", "Variant"), ("ColorIndex", "Variant"), ("Parent", "Range")],
        "borders" => &[
            ("Item", "Border"),
            ("Count", "Long"),
            ("Color", "Variant"),
            ("ColorIndex", "Variant"),
            ("LineStyle", "Variant"),
            ("Weight", "Variant"),
            ("Parent", "Range"),
        ],
        "border" => &[("Color", "Variant"), ("ColorIndex", "Variant"), ("LineStyle", "Variant"), ("Weight", "Variant"), ("Parent", "Range")],
        "areas" => &[("Item", "Range"), ("Count", "Long")],
        "worksheetfunction" => &[
            ("Sum", "Double"),
            ("Max", "Double"),
            ("Min", "Double"),
            ("Average", "Double"),
            ("Count", "Double"),
            ("CountA", "Double"),
            ("VLookup", "Variant"),
            ("HLookup", "Variant"),
            ("Match", "Variant"),
            ("Index", "Variant"),
            ("CountIf", "Double"),
            ("SumIf", "Double"),
            ("SumIfs", "Double"),
            ("CountIfs", "Double"),
            ("SumProduct", "Double"),
            ("Text", "String"),
            ("Round", "Double"),
            ("RoundUp", "Double"),
            ("RoundDown", "Double"),
            ("IfError", "Variant"),
            ("If", "Variant"),
        ],
        "worksheets" => &[("Item", "Worksheet"), ("Count", "Long")],
        "debug" => &[("Print", "")],
        "err" => &[("Number", "Long"), ("Description", "String"), ("Source", "String"), ("Raise", ""), ("Clear", "")],
        _ => &[],
    }
}
fn scope_at(source: &str, line: usize) -> String {
    let mut scope = String::new();
    for text in source.lines().take(line) {
        let text = text.trim_start();
        let mut words = text.split_whitespace();
        let mut word = words.next().unwrap_or_default();
        if word.eq_ignore_ascii_case("End") {
            if words.next().is_some_and(|w| ["Sub", "Function", "Property"].iter().any(|k| w.eq_ignore_ascii_case(k))) {
                scope.clear();
            }
            continue;
        }
        if ["Public", "Private", "Friend", "Static"].iter().any(|k| word.eq_ignore_ascii_case(k)) {
            word = words.next().unwrap_or_default();
        }
        if word.eq_ignore_ascii_case("Property") {
            words.next();
            word = "Function";
        }
        if word.eq_ignore_ascii_case("Sub") || word.eq_ignore_ascii_case("Function") {
            scope = words.next().unwrap_or_default().split('(').next().unwrap_or_default().to_string();
        }
    }
    scope
}
fn draft_words(source: &str, add: &mut impl FnMut(&str, &str)) {
    let spans = crate::code_editor::highlight(source, crate::code_editor::Lang::Vba);
    let mut skip = spans.iter().filter(|(_, t)| matches!(t, crate::code_editor::Token::Comment | crate::code_editor::Token::String)).peekable();
    let mut word = String::new();
    let mut count = 0;
    for (at, ch) in source.char_indices() {
        while skip.peek().is_some_and(|(r, _)| r.end <= at) {
            skip.next();
        }
        let hidden = skip.peek().is_some_and(|(r, _)| r.contains(&at));
        if !hidden && ident(ch) && word.len() < 255 {
            word.push(ch);
        } else if !word.is_empty() {
            add(&word, "Draft identifier");
            word.clear();
            count += 1;
            if count >= 2048 {
                break;
            }
        }
    }
    if !word.is_empty() {
        add(&word, "Draft identifier");
    }
}
pub(super) fn candidates(modules: &[Module], name: &str, source: &str, caret: usize) -> Option<(Context, Vec<Candidate>)> {
    if source.len() > super::MAX_SOURCE {
        return None;
    }
    let context = context(source, caret)?;
    let active = modules.iter().find(|m| m.name.eq_ignore_ascii_case(name));
    let line = source.chars().take(caret).filter(|c| *c == '\n').count() + 1;
    let scope = scope_at(source, line);
    let saved = active.is_some_and(|m| m.source == source);
    let mut result = Vec::new();
    let mut add = |n: &str, d: &str| {
        if result.len() < 512
            && n.to_ascii_lowercase().starts_with(&context.prefix.to_ascii_lowercase())
            && !result.iter().any(|c: &Candidate| c.name.eq_ignore_ascii_case(n))
        {
            result.push(Candidate { name: n.into(), detail: d.into() });
        }
    };
    if let Some(receiver) = &context.receiver {
        if let Some(ty) = resolve::resolve(modules, name, source, caret, receiver) {
            for (member, detail) in resolve::members(modules, name, &ty) {
                add(&member, &detail);
            }
        }
    } else {
        if let Some(m) = active {
            for s in m.symbols.iter().filter(|s| s.scope.eq_ignore_ascii_case(&scope) && !s.scope.is_empty()) {
                add(&s.name, &s.signature);
            }
            for s in m.symbols.iter().filter(|s| s.scope.is_empty()) {
                add(&s.name, &s.signature);
            }
        }
        for m in modules {
            add(&m.name, "Project module");
            for s in &m.symbols {
                if s.public && s.scope.is_empty() {
                    add(&s.name, &s.signature);
                }
            }
        }
        if !saved {
            draft_words(source, &mut add);
        }
        for n in [
            "Dim",
            "As",
            "Sub",
            "Function",
            "End",
            "If",
            "Then",
            "Else",
            "For",
            "Each",
            "Next",
            "Do",
            "Loop",
            "While",
            "With",
            "Set",
            "Nothing",
            "True",
            "False",
            "Range",
            "Cells",
            "Sheets",
            "Worksheets",
            "ActiveSheet",
            "ThisWorkbook",
            "ActiveWorkbook",
            "Workbooks",
            "Application",
            "WorksheetFunction",
            "AscB",
            "ChrB",
            "LeftB",
            "RightB",
            "MidB",
            "InStrB",
            "QBColor",
            "SLN",
            "SYD",
            "Calculate",
            "xlCalculationAutomatic",
            "xlCalculationManual",
            "xlCalculationSemiautomatic",
            "Debug",
            "Err",
            "xlWBATWorksheet",
            "xlCenter",
            "xlLeft",
            "xlRight",
            "xlGeneral",
            "xlFill",
            "xlJustify",
            "xlDistributed",
            "xlCenterAcrossSelection",
            "xlTop",
            "xlBottom",
            "xlPortrait",
            "xlLandscape",
            "xlPaperA4",
            "xlPaperLetter",
            "xlDownThenOver",
            "xlOverThenDown",
            "StrConv",
            "Weekday",
            "MonthName",
            "WeekdayName",
            "Switch",
            "Filter",
            "Partition",
            "Error",
            "Error$",
            "vbUpperCase",
            "vbLowerCase",
            "vbProperCase",
            "vbUnicode",
            "vbFromUnicode",
            "CVErr",
            "IsError",
            "MsgBox",
            "Len",
            "LBound",
            "UBound",
        ] {
            add(n, "VBA / GridCraft subset");
        }
    }
    result.sort_by_cached_key(|c| {
        let rank = if context.receiver.is_some() {
            ["Value", "Value2", "Formula", "NumberFormat", "Font", "ClearContents"].iter().position(|n| *n == c.name)
        } else {
            None
        };
        (rank.unwrap_or(10), c.name.to_ascii_lowercase())
    });
    Some((context, result))
}
pub(super) fn insert(source: &mut String, ctx: &Context, name: &str) -> Option<usize> {
    if source.get(ctx.start..ctx.end)? != ctx.prefix {
        return None;
    }
    let len = source.len().checked_sub(ctx.end.checked_sub(ctx.start)?)?.checked_add(name.len())?;
    if len > super::MAX_SOURCE {
        return None;
    }
    source.replace_range(ctx.start..ctx.end, name);
    Some(source.get(..ctx.start)?.chars().count() + name.chars().count())
}
pub(super) fn browser(ui: &mut egui::Ui, d: &mut Draft, s: &Snapshot) {
    let l = s.language;
    ui.heading(l.tr("Object Browser"));
    let label = ui.label(l.tr("Search project symbols"));
    ui.add(egui::TextEdit::singleline(&mut d.browser.query).char_limit(256).desired_width(360.0)).labelled_by(label.id);
    ui.weak(l.tr("Parsed project symbols. External COM type libraries are not loaded."));
    let q = d.browser.query.to_ascii_lowercase();
    let mut selected = None;
    egui::ScrollArea::vertical().id_salt("vba_symbols").max_height((ui.available_height() - 145.0).max(80.0)).show(ui, |ui| {
        let mut count = 0;
        for m in &d.modules {
            for sym in &m.symbols {
                if count >= 256 {
                    break;
                }
                let text = format!(
                    "{}{} · {} · {}",
                    m.name,
                    if sym.scope.is_empty() { String::new() } else { format!(".{}", sym.scope) },
                    sym.kind,
                    sym.name
                );
                if !q.is_empty() && !text.to_ascii_lowercase().contains(&q) {
                    continue;
                }
                count += 1;
                if ui.selectable_label(false, &text).accessible_name(format!("Browse {} {} {} {}", m.name, sym.scope, sym.kind, sym.name)).clicked() {
                    selected = Some((m.name.clone(), sym.clone()));
                }
            }
            if m.symbols_truncated {
                ui.weak(format!("{}: {}", m.name, l.tr("Symbol limit reached")));
            }
        }
        if count == 0 {
            ui.weak(l.tr("No matching project symbols. Save and refresh the project."));
        }
    });
    if let Some(v) = selected {
        d.browser.selected = Some(v);
    }
    let mut go = None;
    if let Some((module, sym)) = &d.browser.selected {
        ui.separator();
        ui.monospace(&sym.signature);
        ui.label(format!("{module} · {}", if sym.public { "Public" } else { "Private/local" }));
        if ui.add_enabled(sym.line > 0, egui::Button::new(l.tr("Go to definition"))).clicked() {
            go = Some((module.clone(), sym.line));
        }
    }
    if let Some((name, line)) = go
        && let Some(m) = d.modules.iter().find(|m| m.name == name)
    {
        let kind = m.kind;
        let target = s.objects.iter().find(|o| o.name.eq_ignore_ascii_case(&name)).map(|o| o.target.clone());
        match d.open(&name, kind, target) {
            Ok(()) => {
                if let Some(b) = d.active_mut() {
                    b.caret = Some(super::debugger::line_start(&b.source, line as usize));
                }
            }
            Err(error) => {
                d.record("Browser", &error);
                d.console = true;
            }
        }
    }
}

pub(super) fn complete(
    ui: &mut egui::Ui,
    b: &mut super::Buffer,
    modules: &[Module],
    out: &crate::code_editor::FieldOutput,
    id: egui::Id,
    s: &Snapshot,
) {
    let l = s.language;
    if s.busy {
        b.completion = Default::default();
        return;
    }
    let key = out.stop.as_ref().and_then(|e| if let egui::Event::Key { key, .. } = e { Some(*key) } else { None });
    let requested = std::mem::take(&mut b.completion.force)
        || matches!(out.stop.as_ref(), Some(egui::Event::Key { key: egui::Key::Space, modifiers, .. }) if !modifiers.shift && (modifiers.ctrl || modifiers.command));
    let dot = out.response.changed() && b.source.get(..byte_at(&b.source, out.selection.0)).is_some_and(|v| v.ends_with('.'));
    if requested || dot {
        b.completion.open = true;
        b.completion.selected = 0;
    }
    if !b.completion.open {
        return;
    }
    if key == Some(egui::Key::Escape) {
        b.completion.open = false;
        return;
    }
    if out.selection.0 != out.selection.1 {
        b.completion.open = false;
        return;
    }
    if !out.response.has_focus()
        && !requested
        && !b.completion.popup.is_some_and(|r| ui.input(|i| i.pointer.interact_pos()).is_some_and(|p| r.contains(p)))
    {
        b.completion.open = false;
        return;
    }
    if requested || out.response.changed() || b.completion.context.is_none() || b.completion.caret != out.selection.0 {
        let Some((context, items)) = candidates(modules, &b.name, &b.source, out.selection.0) else {
            b.completion.open = false;
            return;
        };
        b.completion.context = Some(context);
        b.completion.items = items;
        b.completion.caret = out.selection.0;
    }
    let Some(context) = b.completion.context.clone() else {
        return;
    };
    let items = b.completion.items.clone();
    b.completion.selected = b.completion.selected.min(items.len().saturating_sub(1));
    match key {
        Some(egui::Key::ArrowDown) => b.completion.selected = (b.completion.selected + 1).min(items.len().saturating_sub(1)),
        Some(egui::Key::ArrowUp) => b.completion.selected = b.completion.selected.saturating_sub(1),
        _ => {}
    }
    let mut accept =
        if matches!(key, Some(egui::Key::Enter | egui::Key::Tab)) { items.get(b.completion.selected).map(|c| c.name.clone()) } else { None };
    let screen = ui.ctx().content_rect();
    let anchor = out.caret.map(|r| r.left_bottom()).or(b.completion.anchor).unwrap_or(ui.cursor().min);
    b.completion.anchor = Some(anchor);
    let width = (screen.width() - 28.0).clamp(120.0, 550.0);
    let height = (screen.height() - 50.0).clamp(60.0, 184.0);
    let top =
        if screen.bottom() - anchor.y < height + 20.0 && anchor.y - screen.top() > height + 45.0 { anchor.y - height - 43.0 } else { anchor.y + 3.0 };
    let pos = egui::pos2(anchor.x.min((screen.right() - width - 20.0).max(screen.left())), top);
    let t = crate::theme::Tokens::get(ui.ctx());
    let popup = egui::Area::new(id.with("completion")).order(egui::Order::Foreground).fixed_pos(pos).show(ui.ctx(), |ui| {
        egui::Frame::popup(ui.style()).fill(t.menu_bg).stroke(egui::Stroke::new(1.0, t.input_border)).show(ui, |ui| {
            ui.set_width(width);
            ui.horizontal_top(|ui| {
                let wide = width >= 430.0;
                let list = if wide { width * 0.44 } else { width };
                ui.vertical(|ui| {
                    ui.set_width(list);
                    egui::ScrollArea::vertical().max_height(height).auto_shrink([false, true]).show(ui, |ui| {
                        if items.is_empty() {
                            ui.label(l.tr("No matching suggestions"));
                        }
                        for (i, c) in items.iter().enumerate() {
                            let selected = i == b.completion.selected;
                            let r = ui
                                .add_sized([ui.available_width(), 21.0], egui::Button::selectable(selected, egui::RichText::new(&c.name).monospace()))
                                .accessible_name(format!("Complete {}", c.name));
                            if selected && (requested || dot || out.response.changed() || key.is_some()) {
                                r.scroll_to_me(Some(egui::Align::Center));
                            }
                            if r.clicked() {
                                accept = Some(c.name.clone());
                            }
                        }
                    });
                });
                if wide && let Some(c) = items.get(b.completion.selected) {
                    ui.separator();
                    ui.vertical(|ui| {
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new(&c.detail).monospace().color(t.accent));
                        ui.separator();
                        let pt = l == crate::i18n::Language::PtBr;
                        let help = match c.name.as_str() {
                            "Value" if pt => "Lê ou define o valor da célula ou do intervalo.",
                            "Value" => "Reads or sets the value of a cell or range.",
                            "Value2" if pt => "Retorna o valor sem conversão para Date ou Currency.",
                            "Value2" => "Returns the value without Date or Currency conversion.",
                            "Formula" if pt => "Lê ou define a fórmula do intervalo.",
                            "Formula" => "Reads or sets the range formula.",
                            "Validation" if pt => "Configura as regras de entrada de dados.",
                            "Validation" => "Configures data validation rules.",
                            _ => l.tr("Saved declarations and VBA suggestions"),
                        };
                        ui.label(help);
                        ui.add_space(7.0);
                        ui.weak("Tab   ·   Enter   ·   Esc");
                    });
                }
            });
        });
    });
    b.completion.popup = Some(popup.response.rect);
    if let Some(name) = accept {
        if let Some(caret) = insert(&mut b.source, &context, &name) {
            b.caret = Some(caret);
            ui.memory_mut(|m| m.request_focus(id));
        }
        b.completion.open = false;
    }
}

pub(super) fn request_parameters(b: &mut super::Buffer) {
    b.completion.help.force = true;
}
pub(super) fn parameters_requested(b: &super::Buffer) -> bool {
    b.completion.help.force
}
pub(super) fn parameters_open(b: &super::Buffer) -> bool {
    b.completion.help.visible
}
pub(super) fn parameter_help(
    ui: &mut egui::Ui,
    b: &mut super::Buffer,
    modules: &[Module],
    out: &crate::code_editor::FieldOutput,
    id: egui::Id,
    s: &Snapshot,
    completion_was_open: bool,
) {
    signature::show(ui, b, modules, out, id, s, completion_was_open);
}
#[cfg(test)]
pub(super) fn active_parameter(b: &super::Buffer) -> Option<&str> {
    b.completion.help.current_parameter()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn v58_nested_members_resolve_without_running_macros() {
        let modules = Vec::new();
        for (source, wanted) in [
            (r#"Range("A1").FormatConditions.AddColorScale(3).ColorScaleCriteria(2).FormatColor."#, "Color"),
            (r#"Range("A1").FormatConditions.AddDatabar.MinPoint."#, "Modify"),
            (r#"ActiveSheet.Shapes.AddShape(1, 0, 0, 100, 40).Fill.ForeColor."#, "RGB"),
            (r#"ActiveSheet.Shapes(1).TextFrame.Characters."#, "Text"),
            (r#"Range("A1").FormatConditions.AddTop10.Borders(9)."#, "LineStyle"),
        ] {
            let (_, items) = candidates(&modules, "Module1", source, source.chars().count()).unwrap();
            assert!(items.iter().any(|c| c.name == wanted), "{source}");
        }
    }
    pub(super) fn symbol(name: &str, kind: &str, ty: &str, scope: &str, public: bool) -> Symbol {
        Symbol { name: name.into(), kind: kind.into(), ty: ty.into(), scope: scope.into(), public, line: 1, signature: format!("{name} As {ty}") }
    }
    pub(super) fn project() -> Vec<Module> {
        let source = "Sub Main()\nDim customer As Client\ncustomer.Am\nEnd Sub";
        vec![
            Module {
                name: "Module1".into(),
                kind: super::super::Kind::Standard,
                source: source.into(),
                procedures: Vec::new(),
                executable: Vec::new(),
                symbols: vec![symbol("Main", "Sub", "", "", true), symbol("customer", "local", "Client", "Main", false)],
                symbols_truncated: false,
            },
            Module {
                name: "Client".into(),
                kind: super::super::Kind::Class,
                source: String::new(),
                procedures: Vec::new(),
                executable: Vec::new(),
                symbols: vec![symbol("Amount", "variable", "Double", "", true), symbol("Hidden", "variable", "Long", "", false)],
                symbols_truncated: false,
            },
        ]
    }
    #[test]
    fn completion_is_scoped_case_insensitive_utf8_safe_and_excludes_comments() {
        let ms = project();
        let source = &ms[0].source;
        let caret = source.find("customer.Am").unwrap() + "customer.Am".len();
        let (ctx, items) = candidates(&ms, "Module1", source, caret).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "Amount");
        let mut text = source.clone();
        insert(&mut text, &ctx, "Amount").unwrap();
        assert!(text.contains("customer.Amount\nEnd Sub"));
        for text in ["' customer.Am", "Rem customer.Am", "x=\"customer.Am", "x=\"a\"\"customer.Am"] {
            assert!(context(text, text.chars().count()).is_none(), "{text}");
        }
        let source = "' ação\nRange(\"A1\").va";
        let (ctx, items) = candidates(&ms, "Module1", source, source.chars().count()).unwrap();
        assert!(items.iter().any(|i| i.name == "Value"));
        let mut text = source.into();
        let caret = insert(&mut text, &ctx, "Value").unwrap();
        assert_eq!(caret, text.chars().count());
        assert_eq!(text, "' ação\nRange(\"A1\").Value");
    }
    #[test]
    fn workbook_v41_completion_follows_global_and_indexed_books_without_execution() {
        let ms = project();
        for (source, name) in [
            ("Workbooks(1).Wo", "Worksheets"),
            ("Application.Workbooks.Add().Re", "ReadOnly"),
            ("Workbooks.Open(\"input.xlsx\").Wo", "Worksheets"),
            ("Application.ActiveWorkbook.Ac", "Activate"),
            ("Workbooks.Item(2).Worksheets(1).Ra", "Range"),
        ] {
            let (_, items) = candidates(&ms, "Module1", source, source.chars().count()).unwrap();
            assert!(items.iter().any(|i| i.name == name), "{source}");
        }
    }
    #[test]
    fn calculation_v61_completion_resolves_each_scope() {
        for (source, names) in [
            ("Application.Cal", vec!["Calculate", "Calculation"]),
            ("Worksheets(1).Cal", vec!["Calculate"]),
            ("Range(\"A1\").Cal", vec!["Calculate"]),
        ] {
            let (_, items) = candidates(&project(), "Module1", source, source.chars().count()).unwrap();
            for name in names {
                assert!(items.iter().any(|item| item.name == name), "{source}: {name}");
            }
        }
    }

    #[test]
    fn objects_v31_completion_follows_indexed_collections_and_new_range_methods() {
        let ms = project();
        for (source, name) in [
            ("ThisWorkbook.Names(1).Re", "RefersToRange"),
            ("ActiveSheet.ListObjects(1).ListColumns(2).Da", "DataBodyRange"),
            ("ActiveSheet.ChartObjects(1).Chart.ChartTitle.Te", "Text"),
            ("ActiveSheet.ChartObjects(1).Chart.SeriesCollection(1).Val", "Values"),
            ("ActiveSheet.ChartObjects.Add(0,0,100,100).Cha", "Chart"),
            ("Worksheets(1).ListObjects.Add().ListRows.Add().Ra", "Range"),
            ("Range(\"A1\").ListObject.To", "TotalsRowRange"),
            ("ActiveSheet.AutoFilter.Filters(2).Cr", "Criteria1"),
            ("Application.Union(Range(\"A1\"),Range(\"B2\")).Fo", "Font"),
            ("Names.Add(\"Totals\",\"=Sheet1!$A$1\").Vi", "Visible"),
        ] {
            let (_, items) = candidates(&ms, "Module1", source, source.chars().count()).unwrap();
            assert!(items.iter().any(|i| i.name == name), "{source}");
        }
    }
    #[test]
    fn range_v28_completion_includes_merge_and_alignment_and_chains_mergearea() {
        let ms = project();
        for (source, names) in [
            ("Range(\"A1\").Me", vec!["Merge", "MergeCells", "MergeArea"]),
            ("Range(\"A1\").MergeArea.Ho", vec!["HorizontalAlignment"]),
            ("With Range(\"A1\")\n.Wr", vec!["WrapText"]),
            ("x=xlCe", vec!["xlCenter", "xlCenterAcrossSelection"]),
        ] {
            let (_, items) = candidates(&ms, "Module1", source, source.chars().count()).unwrap();
            for name in names {
                assert!(items.iter().any(|i| i.name == name), "{source}: {name}");
            }
        }
    }
    #[test]
    fn unsaved_types_are_not_guessed_from_stale_metadata_and_draft_words_are_available() {
        let ms = project();
        let source = "Sub Main()\nDim customer As Other\ncustomer.";
        let (_, items) = candidates(&ms, "Module1", source, source.chars().count()).unwrap();
        assert!(items.is_empty());
        let source = "Sub Main()\nDim invoiceTotal As Double\ninvoiceT";
        let (_, items) = candidates(&ms, "Module1", source, source.chars().count()).unwrap();
        assert!(items.iter().any(|i| i.name == "invoiceTotal"));
    }
}

#[test]
fn v56_members_and_chains() {
    for (text, want) in [
        (r#"Range("A1")."#, "Value"),
        (r#"Range("A1").Validation."#, "Formula1"),
        (r#"ActiveSheet.Hyperlinks(1)."#, "Address"),
        (r#"Range("A1").Comment."#, "Text"),
    ] {
        let (_, items) = candidates(&[], "Sales", text, text.chars().count()).unwrap();
        assert!(items.iter().any(|i| i.name == want), "{text} {want}");
        if want == "Value" {
            assert!(items.len() > 32);
            assert_eq!(items.first().unwrap().name, "Value");
        }
    }
}

#[test]
fn v57_conditional_format_chains_offer_rule_and_format_members() {
    for (text, want) in [
        (r#"Range("A1").FormatConditions."#, "Add"),
        (r#"Range("A1").FormatConditions(1)."#, "StopIfTrue"),
        (r#"Range("A1").FormatConditions(1).Font."#, "Bold"),
        (r#"Range("A1").FormatConditions(1).AppliesTo."#, "Address"),
        ("Sub Main()\nDim rule As FormatCondition\nrule.", "ModifyAppliesToRange"),
    ] {
        let (_, items) = candidates(&[], "Module1", text, text.chars().count()).unwrap();
        assert!(items.iter().any(|i| i.name == want), "{text} {want}");
    }
}

#[test]
fn v59_easy_intrinsics_and_existing_aggregates_are_suggested() {
    for (source, expected) in [
        ("x=Week", vec!["Weekday", "WeekdayName"]),
        ("x=Mon", vec!["MonthName"]),
        ("x=Fil", vec!["Filter"]),
        ("x=Par", vec!["Partition"]),
        ("x=Swi", vec!["Switch"]),
        ("x=Err", vec!["Error"]),
        ("x=WorksheetFunction.Co", vec!["Count", "CountA", "CountIf"]),
        ("x=WorksheetFunction.Su", vec!["Sum", "SumIf"]),
    ] {
        let (_, items) = candidates(&tests::project(), "Module1", source, source.chars().count()).unwrap();
        for name in expected {
            assert!(items.iter().any(|item| item.name == name), "{source}: {name}");
        }
    }
}

#[test]
fn v62_easy_members_and_depreciation_are_suggested() {
    for (source, names) in [
        ("Range(\"A1\").Ha", vec!["HasFormula"]),
        ("Range(\"A1\").Lo", vec!["Locked"]),
        ("Range(\"A1\").Fo", vec!["FormulaHidden"]),
        ("WorksheetFunction.Su", vec!["SumIfs", "SumProduct"]),
        ("WorksheetFunction.Co", vec!["CountIfs"]),
        ("WorksheetFunction.Te", vec!["Text"]),
        ("x=SL", vec!["SLN"]),
        ("x=SY", vec!["SYD"]),
    ] {
        let (_, items) = candidates(&tests::project(), "Module1", source, source.chars().count()).unwrap();
        for name in names {
            assert!(items.iter().any(|i| i.name == name), "{source}: {name}");
        }
    }
}

#[test]
fn v63_byte_and_color_intrinsics_are_suggested() {
    for (source, want) in [("x=LeftB", "LeftB"), ("x=InStrB", "InStrB"), ("x=QB", "QBColor"), ("x=ChrB", "ChrB")] {
        let (_, items) = candidates(&tests::project(), "Module1", source, source.chars().count()).unwrap();
        assert!(items.iter().any(|i| i.name == want), "{source}");
    }
}
