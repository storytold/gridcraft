//! Signature help for declarations and a small verified intrinsic/host subset; never evaluates code.
use super::{
    Module, Snapshot,
    resolve::{self, Kind, Token},
};
#[derive(Clone, Debug)]
struct Parameter {
    text: String,
    name: String,
    variadic: bool,
}
#[derive(Clone, Debug)]
pub(super) struct Signature {
    pub name: String,
    pub result: String,
    head: String,
    parameters: Vec<Parameter>,
    tail: String,
    origin: &'static str,
}
impl Signature {
    fn parse(text: &str, origin: &'static str) -> Option<Self> {
        if text.len() > 4096 || text.contains('…') {
            return None;
        }
        let l = resolve::lex(text)?;
        let ts = &l.tokens;
        let open = ts.iter().position(|t| t.kind == Kind::Open)?;
        let name = ts.get(open.checked_sub(1)?)?.name()?.to_owned();
        let mut level = 1usize;
        let mut close = open + 1;
        let mut begin = close;
        let mut parts = Vec::new();
        while level > 0 {
            let t = ts.get(close)?;
            match t.kind {
                Kind::Open => {
                    level += 1;
                    if level > 32 {
                        return None;
                    }
                }
                Kind::Close => {
                    level -= 1;
                    if level == 0 && close > begin {
                        parts.push((begin, close));
                    }
                }
                Kind::Comma if level == 1 => {
                    parts.push((begin, close));
                    begin = close + 1;
                }
                _ => {}
            }
            close += 1;
        }
        if parts.len() > 32 {
            return None;
        }
        let mut parameters = Vec::new();
        for (from, to) in parts {
            let range = ts.get(from)?.at.start..ts.get(to.checked_sub(1)?)?.at.end;
            let name = ts
                .get(from..to)?
                .iter()
                .filter_map(Token::name)
                .find(|n| !["Optional", "ByVal", "ByRef", "ParamArray"].iter().any(|k| n.eq_ignore_ascii_case(k)))?
                .to_owned();
            parameters.push(Parameter { text: text.get(range)?.trim().into(), name, variadic: ts.get(from..to)?.iter().any(|t| t.is("ParamArray")) });
        }
        let tail = text.get(ts.get(close - 1)?.at.start..)?.trim().to_string();
        let result =
            if ts.get(close).is_some_and(|t| t.is("As")) { text.get(ts.get(close + 1)?.at.start..)?.trim().to_string() } else { String::new() };
        Some(Self { name, result, head: text.get(..ts.get(open)?.at.end)?.trim().into(), parameters, tail, origin })
    }
}
pub(super) fn draft_signatures(source: &str) -> Vec<Signature> {
    let Some(l) = resolve::lex(source) else { return Vec::new() };
    let mut out = Vec::new();
    let mut start = 0;
    for end in 0..=l.tokens.len() {
        if end < l.tokens.len() && l.tokens.get(end).is_some_and(|t| t.kind != Kind::Break) {
            continue;
        }
        let Some(ts) = l.tokens.get(start..end) else {
            break;
        };
        start = end + 1;
        let mut k = 0;
        while ts.get(k).is_some_and(|t| t.is("Public") || t.is("Private") || t.is("Friend") || t.is("Static")) {
            k += 1;
        }
        if !ts.get(k).is_some_and(|t| t.is("Sub") || t.is("Function") || t.is("Property")) {
            continue;
        }
        if ts.get(k).is_some_and(|t| t.is("Property")) && !ts.get(k + 1).is_some_and(|t| t.is("Get")) {
            continue;
        }
        let Some(range) = ts.first().zip(ts.last()).map(|(a, b)| a.at.start..b.at.end) else {
            continue;
        };
        if let Some(mut sig) = source.get(range).and_then(|s| Signature::parse(s, "Draft declaration")) {
            if sig.result.is_empty() && ts.get(k).is_some_and(|t| t.is("Function") || t.is("Property")) {
                sig.result = "Variant".into();
            }
            out.push(sig);
            if out.len() >= 128 {
                break;
            }
        }
    }
    out
}
fn builtin(name: &str) -> Option<Signature> {
    let text = match name.to_ascii_lowercase().as_str() {
        "weekday" => "Weekday(Date As Variant, Optional FirstDayOfWeek As Long) As Variant",
        "monthname" => "MonthName(Month As Long, Optional Abbreviate As Boolean) As String",
        "weekdayname" => "WeekdayName(Weekday As Long, Optional Abbreviate As Boolean, Optional FirstDayOfWeek As Long) As String",
        "filter" => "Filter(SourceArray As Variant, Match As String, Optional Include As Boolean, Optional Compare As Long) As Variant",
        "leftb" | "leftb$" => "LeftB(String As Variant, Length As Long) As Variant",
        "rightb" | "rightb$" => "RightB(String As Variant, Length As Long) As Variant",
        "midb" | "midb$" => "MidB(String As Variant, Start As Long, Optional Length As Long) As Variant",
        "ascb" => "AscB(String As String) As Integer",
        "chrb" | "chrb$" => "ChrB(CharCode As Long) As String",
        "chrw" | "chrw$" => "ChrW(CharCode As Long) As String",
        "qbcolor" => "QBColor(Color As Long) As Long",
        "sln" => "SLN(Cost As Double, Salvage As Double, Life As Double) As Double",
        "syd" => "SYD(Cost As Double, Salvage As Double, Life As Double, Period As Double) As Double",
        "partition" => "Partition(Number As Long, Start As Long, Stop As Long, Interval As Long) As Variant",
        "error" | "error$" => "Error(Optional ErrorNumber As Long) As String",
        "switch" => "Switch(ParamArray ExpressionsAndValues() As Variant) As Variant",
        "strconv" => "StrConv(String As Variant, Conversion As Integer, Optional LCID As Long) As Variant",
        "cverr" => "CVErr(Expression As Variant) As Variant",
        "iserror" => "IsError(Expression As Variant) As Boolean",
        "range" => "Range(Cell1 As Variant, Optional Cell2 As Variant) As Range",
        "union" => {
            "Union(Arg1 As Range, Arg2 As Range, Optional Arg3 As Range, Optional Arg4 As Range, Optional Arg5 As Range, Optional Arg6 As Range, Optional Arg7 As Range, Optional Arg8 As Range, Optional Arg9 As Range, Optional Arg10 As Range, Optional Arg11 As Range, Optional Arg12 As Range, Optional Arg13 As Range, Optional Arg14 As Range, Optional Arg15 As Range, Optional Arg16 As Range, Optional Arg17 As Range, Optional Arg18 As Range, Optional Arg19 As Range, Optional Arg20 As Range, Optional Arg21 As Range, Optional Arg22 As Range, Optional Arg23 As Range, Optional Arg24 As Range, Optional Arg25 As Range, Optional Arg26 As Range, Optional Arg27 As Range, Optional Arg28 As Range, Optional Arg29 As Range, Optional Arg30 As Range) As Range"
        }
        "intersect" => {
            "Intersect(Arg1 As Range, Arg2 As Range, Optional Arg3 As Range, Optional Arg4 As Range, Optional Arg5 As Range, Optional Arg6 As Range, Optional Arg7 As Range, Optional Arg8 As Range, Optional Arg9 As Range, Optional Arg10 As Range, Optional Arg11 As Range, Optional Arg12 As Range, Optional Arg13 As Range, Optional Arg14 As Range, Optional Arg15 As Range, Optional Arg16 As Range, Optional Arg17 As Range, Optional Arg18 As Range, Optional Arg19 As Range, Optional Arg20 As Range, Optional Arg21 As Range, Optional Arg22 As Range, Optional Arg23 As Range, Optional Arg24 As Range, Optional Arg25 As Range, Optional Arg26 As Range, Optional Arg27 As Range, Optional Arg28 As Range, Optional Arg29 As Range, Optional Arg30 As Range) As Range"
        }
        "cells" => "Cells(Optional RowIndex As Long, Optional ColumnIndex As Long) As Range",
        "mid" | "mid$" => "Mid(String As Variant, Start As Long, Optional Length As Long) As Variant",
        "replace" => {
            "Replace(Expression As String, Find As String, Replace As String, Optional Start As Long, Optional Count As Long, Optional Compare As Long) As String"
        }
        "split" => "Split(Expression As String, Optional Delimiter As String, Optional Limit As Long, Optional Compare As Long) As Variant",
        "instrrev" => "InStrRev(StringCheck As String, StringMatch As String, Optional Start As Long, Optional Compare As Long) As Variant",
        "instr" => return None, // The optional leading overload needs its own binding model.
        "len" | "lenb" => "Len(Expression As Variant) As Variant",
        "lbound" => "LBound(ArrayName As Variant, Optional Dimension As Long) As Long",
        "ubound" => "UBound(ArrayName As Variant, Optional Dimension As Long) As Long",
        "msgbox" => "MsgBox(Prompt As String, Optional Buttons As Long, Optional Title As String) As Integer",
        _ => return None,
    };
    Signature::parse(text, "VBA / GridCraft subset")
}
fn host(ty: &str, name: &str) -> Option<Signature> {
    match (ty.to_ascii_lowercase().as_str(), name.to_ascii_lowercase().as_str()) {
        ("formatconditions", "addcolorscale") => Signature::parse("AddColorScale(ColorScaleType As Long) As ColorScale", "VBA / GridCraft subset"),
        ("formatconditions", "addtop10") => Signature::parse("AddTop10() As Top10", "VBA / GridCraft subset"),
        ("formatconditions", "addaboveaverage") => Signature::parse("AddAboveAverage() As AboveAverage", "VBA / GridCraft subset"),
        ("formatconditions", "adduniquevalues") => Signature::parse("AddUniqueValues() As UniqueValues", "VBA / GridCraft subset"),
        ("formatconditions", "adddatabar") => Signature::parse("AddDatabar() As Databar", "VBA / GridCraft subset"),
        ("formatconditions", "addiconsetcondition") => Signature::parse("AddIconSetCondition() As IconSetCondition", "VBA / GridCraft subset"),
        ("conditionvalue", "modify") => Signature::parse("Modify(NewType As Long, Optional NewValue As Variant)", "VBA / GridCraft subset"),
        ("shapes", "addshape") => Signature::parse(
            "AddShape(Type As Long, Left As Single, Top As Single, Width As Single, Height As Single) As Shape",
            "VBA / GridCraft subset",
        ),
        ("shapes", "addtextbox") => Signature::parse(
            "AddTextbox(Orientation As Long, Left As Single, Top As Single, Width As Single, Height As Single) As Shape",
            "VBA / GridCraft subset",
        ),
        ("formatconditions", "add") => Signature::parse(
            "Add(Type As Long, Optional Operator As Long, Optional Formula1 As Variant, Optional Formula2 As Variant) As FormatCondition",
            "VBA / GridCraft subset",
        ),
        ("formatconditions", "item") => Signature::parse("Item(Index As Long) As FormatCondition", "VBA / GridCraft subset"),
        ("formatcondition", "modify") => Signature::parse(
            "Modify(Type As Long, Optional Operator As Long, Optional Formula1 As Variant, Optional Formula2 As Variant)",
            "VBA / GridCraft subset",
        ),
        ("formatcondition", "modifyappliestorange") => Signature::parse("ModifyAppliesToRange(Range As Range)", "VBA / GridCraft subset"),
        ("range", "addcomment") => Signature::parse("AddComment(Optional Text As String) As Comment", "VBA / GridCraft subset"),
        ("comment", "text") => Signature::parse(
            "Text(Optional Text As String, Optional Start As Long, Optional Overwrite As Boolean) As String",
            "VBA / GridCraft subset",
        ),
        ("hyperlinks", "add") => Signature::parse(
            "Add(Anchor As Range, Address As String, Optional SubAddress As String, Optional ScreenTip As String, Optional TextToDisplay As String) As Hyperlink",
            "VBA / GridCraft subset",
        ),
        ("comments", "item") => Signature::parse("Item(Index As Long) As Comment", "VBA / GridCraft subset"),
        ("hyperlinks", "item") => Signature::parse("Item(Index As Long) As Hyperlink", "VBA / GridCraft subset"),
        ("validation", "add") => Signature::parse(
            "Add(Type As Long, Optional AlertStyle As Long, Optional Operator As Long, Optional Formula1 As Variant, Optional Formula2 As Variant)",
            "VBA / GridCraft subset",
        ),
        ("validation", "modify") => Signature::parse(
            "Modify(Optional Type As Long, Optional AlertStyle As Long, Optional Operator As Long, Optional Formula1 As Variant, Optional Formula2 As Variant)",
            "VBA / GridCraft subset",
        ),
        ("application", "union" | "intersect") => builtin(name),
        ("range", "address" | "addresslocal") => Signature::parse(
            "Address(Optional RowAbsolute As Boolean, Optional ColumnAbsolute As Boolean, Optional ReferenceStyle As Long, Optional External As Boolean, Optional RelativeTo As Range) As String",
            "VBA / GridCraft subset",
        ),
        ("chartobjects", "add") => {
            Signature::parse("Add(Left As Double, Top As Double, Width As Double, Height As Double) As ChartObject", "VBA / GridCraft subset")
        }
        ("chart", "setsourcedata") => Signature::parse("SetSourceData(Source As Range, Optional PlotBy As Long)", "VBA / GridCraft subset"),
        ("seriescollection", "newseries") => Signature::parse("NewSeries() As Series", "VBA / GridCraft subset"),
        ("chartobjects", "item") => Signature::parse("Item(Index As Variant) As ChartObject", "VBA / GridCraft subset"),
        ("seriescollection", "item") => Signature::parse("Item(Index As Variant) As Series", "VBA / GridCraft subset"),
        ("listobjects", "add") => Signature::parse(
            "Add(Optional SourceType As Long, Optional Source As Range, Optional LinkSource As Variant, Optional XlListObjectHasHeaders As Long, Optional Destination As Range, Optional TableStyleName As String) As ListObject",
            "VBA / GridCraft subset",
        ),
        ("listrows", "add") => {
            Signature::parse("Add(Optional Position As Long, Optional AlwaysInsert As Boolean) As ListRow", "VBA / GridCraft subset")
        }
        ("listcolumns", "add") => Signature::parse("Add(Optional Position As Long) As ListColumn", "VBA / GridCraft subset"),
        ("listobject", "resize") => Signature::parse("Resize(Range As Range)", "VBA / GridCraft subset"),
        ("listobjects" | "listrows" | "listcolumns", "item") => Signature::parse("Item(Index As Variant) As Object", "VBA / GridCraft subset"),
        ("names", "add") => {
            Signature::parse("Add(Name As String, RefersTo As String, Optional Visible As Boolean) As Name", "VBA / GridCraft subset")
        }
        ("names" | "filters", "item") => Signature::parse("Item(Index As Variant) As Object", "VBA / GridCraft subset"),
        ("range", "offset") => {
            Signature::parse("Offset(Optional RowOffset As Long, Optional ColumnOffset As Long) As Range", "VBA / GridCraft subset")
        }
        ("range", "resize") => Signature::parse("Resize(Optional RowSize As Long, Optional ColumnSize As Long) As Range", "VBA / GridCraft subset"),
        ("range", "find") => Signature::parse(
            "Find(What As Variant, Optional After As Range, Optional LookIn As Long, Optional LookAt As Long, Optional SearchOrder As Long, Optional SearchDirection As Long, Optional MatchCase As Boolean, Optional MatchByte As Boolean, Optional SearchFormat As Variant) As Range",
            "VBA / GridCraft subset",
        ),
        ("range", "findnext") => Signature::parse("FindNext(Optional After As Range) As Range", "VBA / GridCraft subset"),
        ("range", "findprevious") => Signature::parse("FindPrevious(Optional After As Range) As Range", "VBA / GridCraft subset"),
        ("range", "sort") => Signature::parse(
            "Sort(Optional Key1 As Variant, Optional Order1 As Long, Optional Key2 As Variant, Optional Type As Variant, Optional Order2 As Long, Optional Key3 As Variant, Optional Order3 As Long, Optional Header As Long, Optional OrderCustom As Long, Optional MatchCase As Boolean, Optional Orientation As Long, Optional SortMethod As Long, Optional DataOption1 As Long, Optional DataOption2 As Long, Optional DataOption3 As Long)",
            "VBA / GridCraft subset",
        ),
        ("range", "autofilter") => Signature::parse(
            "AutoFilter(Optional Field As Long, Optional Criteria1 As Variant, Optional Operator As Long, Optional Criteria2 As Variant, Optional SubField As Variant, Optional VisibleDropDown As Boolean)",
            "VBA / GridCraft subset",
        ),
        ("range", "pastespecial") => Signature::parse(
            "PasteSpecial(Optional Paste As Long, Optional Operation As Long, Optional SkipBlanks As Boolean, Optional Transpose As Boolean)",
            "VBA / GridCraft subset",
        ),
        ("range", "copy") => Signature::parse("Copy(Optional Destination As Range)", "VBA / GridCraft subset"),
        ("range", "cut") => Signature::parse("Cut(Optional Destination As Range)", "VBA / GridCraft subset"),
        ("range", "insert") => Signature::parse("Insert(Optional Shift As Long, Optional CopyOrigin As Long)", "VBA / GridCraft subset"),
        ("range", "delete") => Signature::parse("Delete(Optional Shift As Long)", "VBA / GridCraft subset"),
        ("range", "specialcells") => Signature::parse("SpecialCells(Type As Long, Optional Value As Long) As Range", "VBA / GridCraft subset"),
        ("worksheet", "copy") => Signature::parse("Copy(Optional Before As Worksheet, Optional After As Worksheet)", "VBA / GridCraft subset"),
        ("worksheet", "move") => Signature::parse("Move(Optional Before As Worksheet, Optional After As Worksheet)", "VBA / GridCraft subset"),
        ("worksheet", "unprotect") => Signature::parse("Unprotect(Optional Password As String)", "VBA / GridCraft subset"),
        ("worksheet", "protect") => Signature::parse(
            "Protect(Optional Password As String, Optional DrawingObjects As Boolean, Optional Contents As Boolean, Optional Scenarios As Boolean, Optional UserInterfaceOnly As Boolean, Optional AllowFormattingCells As Boolean, Optional AllowFormattingColumns As Boolean, Optional AllowFormattingRows As Boolean, Optional AllowInsertingColumns As Boolean, Optional AllowInsertingRows As Boolean, Optional AllowInsertingHyperlinks As Boolean, Optional AllowDeletingColumns As Boolean, Optional AllowDeletingRows As Boolean, Optional AllowSorting As Boolean, Optional AllowFiltering As Boolean, Optional AllowUsingPivotTables As Boolean)",
            "VBA / GridCraft subset",
        ),
        ("workbook" | "worksheet" | "range", "printout") => Signature::parse(
            "PrintOut(Optional From As Variant, Optional To As Variant, Optional Copies As Variant, Optional Preview As Variant, Optional ActivePrinter As Variant, Optional PrintToFile As Variant, Optional Collate As Variant, Optional PrToFileName As Variant, Optional IgnorePrintAreas As Variant)",
            "VBA / GridCraft subset",
        ),
        ("workbook" | "worksheet" | "range", "printpreview") => {
            Signature::parse("PrintPreview(Optional EnableChanges As Boolean)", "VBA / GridCraft subset")
        }
        ("workbooks", "item") => Signature::parse("Item(Index As Variant) As Workbook", "VBA / GridCraft subset"),
        ("workbooks", "add") => Signature::parse("Add(Optional Template As Variant) As Workbook", "VBA / GridCraft subset"),
        ("workbooks", "open") => Signature::parse(
            "Open(Filename As String, Optional UpdateLinks As Variant, Optional ReadOnly As Variant, Optional Format As Variant, Optional Password As Variant, Optional WriteResPassword As Variant, Optional IgnoreReadOnlyRecommended As Variant, Optional Origin As Variant, Optional Delimiter As Variant, Optional Editable As Variant, Optional Notify As Variant, Optional Converter As Variant, Optional AddToMru As Variant, Optional Local As Variant, Optional CorruptLoad As Variant) As Workbook",
            "VBA / GridCraft subset",
        ),
        ("workbook", "colors") => Signature::parse("Colors(Optional Index As Variant) As Variant", "VBA / GridCraft subset"),
        ("application", "inchestopoints") => Signature::parse("InchesToPoints(Inches As Double) As Double", "VBA / GridCraft subset"),
        ("application", "centimeterstopoints") => Signature::parse("CentimetersToPoints(Centimeters As Double) As Double", "VBA / GridCraft subset"),
        ("workbook", "saveas") => Signature::parse(
            "SaveAs(Filename As String, Optional FileFormat As Long, Optional Password As String, Optional WriteResPassword As String, Optional ReadOnlyRecommended As Boolean, Optional CreateBackup As Boolean, Optional AccessMode As Long, Optional ConflictResolution As Long, Optional AddToMru As Boolean, Optional TextCodepage As Long, Optional TextVisualLayout As Long, Optional Local As Boolean)",
            "VBA / GridCraft subset",
        ),
        ("workbook", "close") => Signature::parse(
            "Close(Optional SaveChanges As Boolean, Optional Filename As String, Optional RouteWorkbook As Boolean)",
            "VBA / GridCraft subset",
        ),
        ("areas", "item") => Signature::parse("Item(Index As Long) As Range", "VBA / GridCraft subset"),
        ("worksheetfunction", "sumifs") => Signature::parse(
            "SumIfs(Arg1 As Range, Arg2 As Range, Arg3 As Variant, ParamArray AdditionalCriteria() As Variant) As Double",
            "GridCraft positional subset",
        ),
        ("worksheetfunction", "countifs") => Signature::parse(
            "CountIfs(Arg1 As Range, Arg2 As Variant, ParamArray AdditionalCriteria() As Variant) As Double",
            "GridCraft positional subset",
        ),
        ("worksheetfunction", "sumproduct") => {
            Signature::parse("SumProduct(Arg1 As Variant, ParamArray Arrays() As Variant) As Double", "GridCraft positional subset")
        }
        ("worksheetfunction", "text") => Signature::parse("Text(Arg1 As Variant, Arg2 As String) As String", "GridCraft positional subset"),
        ("range", "merge") => Signature::parse("Merge(Optional Across As Variant = False)", "VBA / GridCraft subset"),
        ("worksheets", "item") => Signature::parse("Item(Index As Variant) As Worksheet", "VBA / GridCraft subset"),
        ("application" | "workbook", "sheets" | "worksheets") => Signature::parse("Sheets(Index As Variant) As Worksheet", "VBA / GridCraft subset"),
        ("worksheet" | "application", "range" | "cells") | ("range", "cells") => builtin(name),
        _ => None,
    }
}
fn find(ms: &[Module], active: &str, source: &str, caret: usize, callee: &str) -> Option<Signature> {
    let l = resolve::lex(callee)?;
    let ts = &l.tokens;
    let name = ts.last()?.name()?;
    if ts.len() > 1 {
        let dot = ts.get(ts.len() - 2)?;
        if dot.kind != Kind::Dot {
            return None;
        }
        let receiver = callee.get(..dot.at.start)?.trim();
        let ty = resolve::resolve(ms, active, source, caret, receiver)?;
        if let Some(s) = resolve::member_symbol(ms, active, &ty, name) {
            if !matches!(s.kind.as_str(), "Sub" | "Function" | "Property Get" | "Declare") {
                return None;
            }
            return Signature::parse(&s.signature, "Saved project signature");
        }
        return host(&ty.name, name);
    }
    let own = ms.iter().find(|m| m.name.eq_ignore_ascii_case(active));
    if own.is_none_or(|m| m.source != source) {
        if let Some(sig) = draft_signatures(source).into_iter().find(|s| s.name.eq_ignore_ascii_case(name)) {
            return Some(sig);
        }
    } else if let Some(s) = own.and_then(|m| m.symbols.iter().find(|s| s.scope.is_empty() && s.name.eq_ignore_ascii_case(name))) {
        if !matches!(s.kind.as_str(), "Sub" | "Function" | "Property Get" | "Declare") {
            return None;
        }
        return Signature::parse(&s.signature, "Saved project signature");
    }
    let mut found = None;
    for m in ms.iter().filter(|m| m.kind == super::super::Kind::Standard && !m.name.eq_ignore_ascii_case(active)) {
        for s in m.symbols.iter().filter(|s| {
            s.scope.is_empty() && s.public && s.name.eq_ignore_ascii_case(name) && matches!(s.kind.as_str(), "Sub" | "Function" | "Declare")
        }) {
            if found.is_some() {
                return None;
            }
            found = Signature::parse(&s.signature, "Saved project signature");
        }
    }
    found.or_else(|| builtin(name))
}
#[derive(Clone, Debug)]
pub(super) struct Help {
    signature: Signature,
    active: Option<usize>,
    pub callee: String,
}
impl Help {
    pub fn parameter(&self) -> Option<&str> {
        self.signature.parameters.get(self.active?).map(|p| p.name.as_str())
    }
}
fn args(ts: &[Token]) -> Option<(usize, Option<String>)> {
    let mut level = 0usize;
    let mut ordinal = 0usize;
    let mut start = 0;
    for (i, t) in ts.iter().enumerate() {
        match t.kind {
            Kind::Open => {
                level += 1;
                if level > 32 {
                    return None;
                }
            }
            Kind::Close => level = level.checked_sub(1)?,
            Kind::Comma if level == 0 => {
                ordinal += 1;
                start = i + 1;
                if ordinal > 256 {
                    return None;
                }
            }
            Kind::Break => return None,
            _ => {}
        }
    }
    let named = if ts.get(start + 1).is_some_and(|t| t.kind == Kind::Named) { ts.get(start)?.name().map(str::to_owned) } else { None };
    Some((ordinal, named))
}
fn build(ms: &[Module], active: &str, source: &str, caret: usize, callee: &str, ts: &[Token]) -> Option<Help> {
    if callee.len() > 4096 {
        return None;
    }
    let signature = find(ms, active, source, caret, callee)?;
    let (ordinal, named) = args(ts)?;
    let selected = if let Some(name) = named {
        signature.parameters.iter().position(|p| p.name.eq_ignore_ascii_case(&name))
    } else if ordinal < signature.parameters.len() {
        Some(ordinal)
    } else {
        signature.parameters.last().filter(|p| p.variadic).map(|_| signature.parameters.len() - 1)
    };
    Some(Help { signature, active: selected, callee: callee.into() })
}
pub(super) fn help(ms: &[Module], active: &str, source: &str, caret: usize) -> Option<Help> {
    if source.len() > resolve::MAX_SCAN {
        return None;
    }
    let prefix = source.get(..super::byte_at(source, caret))?;
    let l = resolve::lex(prefix)?;
    if l.comment {
        return None;
    }
    let ts = &l.tokens;
    let mut stack = Vec::new();
    let mut start = 0;
    for (i, t) in ts.iter().enumerate() {
        match t.kind {
            Kind::Open => {
                stack.push(i);
                if stack.len() > 32 {
                    return None;
                }
            }
            Kind::Close => {
                stack.pop();
            }
            Kind::Break => {
                if !stack.is_empty() {
                    return None;
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    if let Some(open) = stack.iter().rev().find(|i| i.checked_sub(1).and_then(|j| ts.get(j)).is_some_and(|t| t.name().is_some())) {
        let begin = resolve::chain_start(ts, *open)?;
        let callee = prefix.get(ts.get(begin)?.at.start..ts.get(open.checked_sub(1)?)?.at.end)?;
        // A declaration is not an invocation, even when its parameter list is unfinished.
        if ts.get(start..begin)?.iter().any(|t| {
            t.is("Sub") || t.is("Function") || t.is("Property") || t.is("Declare") || t.is("Event") || t.is("Dim") || t.is("ReDim") || t.is("Const")
        }) {
            return None;
        }
        return build(ms, active, source, caret, callee, ts.get(open + 1..)?);
    }
    // Ordinary VBA call statements: Foo x, y and Call obj.Method(x, y).
    if ts.get(start).is_some_and(|t| t.is("Call")) {
        start += 1;
    }
    let mut end = start + 1;
    ts.get(start)?.name().or_else(|| if ts.get(start)?.kind == Kind::Dot { Some("") } else { None })?;
    if ts.get(start)?.kind == Kind::Dot {
        end += 1;
    }
    loop {
        if ts.get(end).is_some_and(|t| t.kind == Kind::Dot) && ts.get(end + 1).and_then(Token::name).is_some() {
            end += 2;
        } else if ts.get(end).is_some_and(|t| t.kind == Kind::Open) {
            // Ordinary method calls may have indexed receivers, e.g.
            // Range("A1:B2").Merge Across:=True. Include each balanced receiver
            // argument list before looking for the next member name.
            let mut level = 1usize;
            end += 1;
            while level > 0 {
                match ts.get(end)?.kind {
                    Kind::Open => level += 1,
                    Kind::Close => level -= 1,
                    _ => {}
                }
                end += 1;
            }
        } else {
            break;
        }
    }
    let callee_end = ts.get(end.checked_sub(1)?)?.at.end;
    if let Some(t) = ts.get(end) {
        if matches!(t.kind, Kind::Other | Kind::Named | Kind::Open) {
            return None;
        }
    } else {
        // A trailing space starts the first argument of a VBA call statement.
        // Keep ordinary member completion unchanged until that space is typed.
        let gap = prefix.get(callee_end..)?;
        if gap.is_empty() || !gap.chars().all(char::is_whitespace) {
            return None;
        }
    }
    let callee = prefix.get(ts.get(start)?.at.start..callee_end)?;
    build(ms, active, source, caret, callee, ts.get(end..)?)
}
#[derive(Default)]
pub(super) struct State {
    pub force: bool,
    pub visible: bool,
    source: String,
    caret: usize,
    initialized: bool,
    dismissed: bool,
    cached: Option<Help>,
}
impl State {
    #[cfg(test)]
    pub fn current_parameter(&self) -> Option<&str> {
        self.cached.as_ref().filter(|_| self.visible).and_then(Help::parameter)
    }
}
pub(super) fn show(
    ui: &mut egui::Ui,
    b: &mut super::super::Buffer,
    ms: &[Module],
    out: &crate::code_editor::FieldOutput,
    id: egui::Id,
    s: &Snapshot,
    completion_was_open: bool,
) {
    let state = &mut b.completion.help;
    let requested = std::mem::take(&mut state.force)
        || matches!(out.stop.as_ref(),Some(egui::Event::Key{key:egui::Key::Space,modifiers,..}) if modifiers.shift&&(modifiers.ctrl||modifiers.command));
    if s.busy || out.selection.0 != out.selection.1 || b.source.len() > resolve::MAX_SCAN || (!out.response.has_focus() && !requested) {
        state.visible = false;
        return;
    }
    let changed = !state.initialized || state.source != b.source || state.caret != out.selection.0;
    if changed || requested {
        state.cached = help(ms, &b.name, &b.source, out.selection.0);
        state.source = b.source.clone();
        state.caret = out.selection.0;
        state.initialized = true;
        state.dismissed = false;
    }
    if !completion_was_open && matches!(out.stop.as_ref(), Some(egui::Event::Key { key: egui::Key::Escape, .. })) {
        state.dismissed = true;
    }
    state.visible = state.cached.is_some() && !state.dismissed;
    if !state.visible {
        return;
    }
    let Some(help) = &state.cached else {
        return;
    };
    let l = s.language;
    let screen = ui.ctx().content_rect();
    let caret = out.caret.map(|r| r.left_top()).unwrap_or(ui.cursor().min);
    let width = (screen.width() - 16.0).clamp(120.0, 580.0);
    let pos = egui::pos2(
        caret.x.clamp(screen.left() + 4.0, (screen.right() - width - 8.0).max(screen.left() + 4.0)),
        (caret.y - 110.0).max(screen.top() + 4.0),
    );
    egui::Area::new(id.with("parameters")).order(egui::Order::Tooltip).fixed_pos(pos).interactable(false).show(ui.ctx(), |ui| {
        egui::Frame::popup(ui.style()).show(ui, |ui| {
            ui.set_max_width(width);
            ui.set_min_width(width.min(300.0));
            ui.weak(l.tr("Parameter help")).accessible_name(format!("Parameters for {}", help.callee));
            if let Some(name) = help.parameter() {
                ui.small(format!("{}: {name}", l.tr("Active parameter")));
            }
            let tokens = crate::theme::Tokens::get(ui.ctx());
            ui.horizontal_wrapped(|ui| {
                ui.monospace(&help.signature.head);
                for (i, p) in help.signature.parameters.iter().enumerate() {
                    if i > 0 {
                        ui.monospace(", ");
                    }
                    let text = egui::RichText::new(&p.text).monospace();
                    if help.active == Some(i) {
                        ui.label(text.strong().color(tokens.accent)).accessible_name(format!("Active parameter {}", p.name));
                    } else {
                        ui.label(text);
                    }
                }
                ui.monospace(&help.signature.tail);
            });
            ui.small(format!("{} · {}", l.tr(help.signature.origin), l.tr("Ctrl+Shift+Space · Escape closes")));
        });
    });
}

#[cfg(test)]
mod tests {
    use super::super::tests::{project, symbol};
    use super::*;
    fn parameter(source: &str) -> Option<String> {
        help(&project(), "Module1", source, source.chars().count()).and_then(|h| h.parameter().map(str::to_owned))
    }
    #[test]
    fn v56_feature_parameters() {
        assert_eq!(parameter(r#"Range("A1").Validation.Add Formula1:="#).as_deref(), Some("Formula1"));
        assert_eq!(parameter("ActiveSheet.Hyperlinks.Add(").as_deref(), Some("Anchor"));
        assert_eq!(parameter(r#"Range("A1").AddComment("#).as_deref(), Some("Text"));
    }
    #[test]
    fn range_v28_merge_signature_tracks_optional_named_across() {
        for source in [
            "Range(\"A1:B2\").Merge(",
            "Range(\"A1:B2\").Merge Across:=",
            "With Range(\"A1:B2\")\n.Merge(",
            "With Range(\"A1:B2\")\n.Merge Across:=",
            "Worksheets(\"a,b\").Range(\"A1:B2\").Merge Across:=",
        ] {
            assert_eq!(parameter(source).as_deref(), Some("Across"), "{source}");
        }
    }
    #[test]
    fn v24_signature_tracks_nested_calls_omitted_arguments_and_named_parameters() {
        for (source, expected) in [
            ("x=Replace(\"a,b\", Split(\"x,y\",", "Delimiter"),
            ("x=Replace(\"a,b\", Split(\"x,y\", \",\"),", "Replace"),
            ("x=Replace(\"a\",\"b\",\"c\",,", "Count"),
            ("x=Replace(\"a\", \"b\", Compare:=", "Compare"),
            ("x=Split(\"a\"\"b,", "Expression"),
            ("MsgBox \"a,b\",", "Buttons"),
            ("Call MsgBox(\"hello\",", "Buttons"),
        ] {
            assert_eq!(parameter(source).as_deref(), Some(expected), "{source}");
        }
        assert!(parameter("x=Replace(\"a\", Unknown:=").is_none());
        assert!(help(&project(), "Module1", "x=Len(1,2", 10).unwrap().active.is_none());
    }
    #[test]
    fn v24_draft_signatures_replace_stale_definitions_and_preserve_optional_defaults() {
        let source = "Private Function Quote(ByVal qty As Double, _\n Optional ByVal unit As String = \"a,b\") As Client\nEnd Function\nSub Main()\nx=Quote(1,";
        let h = help(&project(), "Module1", source, source.chars().count()).unwrap();
        assert_eq!(h.parameter(), Some("unit"));
        assert_eq!(h.signature.result, "Client");
        assert!(h.signature.parameters.get(1).unwrap().text.contains("\"a,b\""));
        assert_eq!(h.signature.origin, "Draft declaration");
        for source in ["Sub Main(ByVal quantity As Long", "' Replace(", "Rem Replace(", "x=Len(1)\n' comment", "Dim values(1,"] {
            assert!(help(&project(), "Module1", source, source.chars().count()).is_none(), "{source}");
        }
    }
    #[test]
    fn v24_member_signatures_use_saved_public_contracts_and_with_receiver() {
        let mut ms = project();
        let mut add = symbol("Add", "Sub", "", "", true);
        add.signature = "Sub Add(ByVal amount As Double, Optional ByVal note As String)".into();
        ms[1].symbols.push(add);
        let src = "Sub Main()\nDim client As Client\nclient.Add(1,";
        let h = help(&ms, "Module1", src, src.chars().count()).unwrap();
        assert_eq!(h.parameter(), Some("note"));
        let src = "Sub Main()\nDim client As Client\nWith client\n.Add 1,";
        assert_eq!(help(&ms, "Module1", src, src.chars().count()).unwrap().parameter(), Some("note"));
        let src = "With Sheets(\"A\").Range(\"A1\")\nx=.Offset(1,";
        assert_eq!(help(&ms, "Module1", src, src.chars().count()).unwrap().parameter(), Some("ColumnOffset"));
        let mut hidden = symbol("Secret", "Function", "Long", "", false);
        hidden.signature = "Function Secret(ByVal x As Long) As Long".into();
        ms[1].symbols.push(hidden);
        let src = "Sub Main()\nDim client As Client\nx=client.Secret(";
        assert!(help(&ms, "Module1", src, src.chars().count()).is_none());
    }
    #[test]
    fn v24_signature_understands_paramarray_arrays_grouping_and_limits() {
        let src = "Function Sum(ParamArray values() As Variant) As Double\nEnd Function\nSub Main()\nx=Sum(1,2,3,";
        assert_eq!(parameter(src).as_deref(), Some("values"));
        assert_eq!(parameter("x=Replace((1 + 2),").as_deref(), Some("Find"));
        assert!(help(&project(), "Module1", &"x".repeat(resolve::MAX_SCAN + 1), 1).is_none());
        assert!(
            Signature::parse(&format!("Sub F({})", (0..33).map(|n| format!("x{n} As Long")).collect::<Vec<_>>().join(",")), "Draft declaration")
                .is_none()
        );
        assert!(parameter(&format!("x=Replace({}", "(".repeat(40))).is_none());
    }
}

#[test]
fn v57_conditional_format_signatures_bind_named_and_positional_arguments() {
    fn parameter(text: &str) -> Option<String> {
        let h = help(&[], "Module1", text, text.chars().count())?;
        h.parameter().map(str::to_owned)
    }
    assert_eq!(parameter(r#"Range("A1").FormatConditions.Add("#).as_deref(), Some("Type"));
    assert_eq!(parameter(r#"Range("A1").FormatConditions.Add Formula1:="#).as_deref(), Some("Formula1"));
    assert_eq!(parameter(r#"Range("A1").FormatConditions(1).ModifyAppliesToRange "#).as_deref(), Some("Range"));
}

#[test]
fn v59_intrinsic_signature_help_handles_named_and_variadic_arguments() {
    for (source, expected) in [
        ("x=MonthName(Abbreviate:=", "Abbreviate"),
        ("x=Weekday(d,", "FirstDayOfWeek"),
        ("x=WeekdayName(1,False,", "FirstDayOfWeek"),
        ("x=Filter(SourceArray:=a,Match:=", "Match"),
        ("x=Partition(1,0,99,", "Interval"),
        ("x=Error(ErrorNumber:=", "ErrorNumber"),
        ("x=Switch(True,1,False,2,", "ExpressionsAndValues"),
    ] {
        let help = help(&[], "Module1", source, source.chars().count()).expect(source);
        assert_eq!(help.parameter(), Some(expected), "{source}");
    }
}

#[test]
fn v62_financial_and_worksheet_function_signatures_have_parameter_help() {
    for (source, want) in [
        ("x=SLN(Life:=", "Life"),
        ("x=SYD(100,0,5,", "Period"),
        ("x=WorksheetFunction.Text(1,", "Arg2"),
        ("x=WorksheetFunction.SumIfs(Range(\"A1\"),", "Arg2"),
    ] {
        let h = help(&[], "M", source, source.chars().count()).unwrap();
        assert!(h.parameter().unwrap().contains(want), "{source}");
    }
}

#[test]
fn v63_byte_and_color_signature_help_binds_names() {
    for (source, want) in
        [("x=LeftB(Length:=", "Length"), ("x=MidB(\"abc\",1,", "Length"), ("x=QBColor(Color:=", "Color"), ("x=ChrB(CharCode:=", "CharCode")]
    {
        assert!(help(&[], "M", source, source.chars().count()).unwrap().parameter().unwrap().contains(want), "{source}");
    }
}
