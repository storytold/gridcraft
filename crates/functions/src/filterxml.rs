//! FILTERXML: what an XPath expression selects from an XML document.

use gridcraft_core::parse::parse_input;
use gridcraft_core::{Array, CellError, Value};

use crate::util::{R, text};
use crate::{Arg, Ctx, xml, xpath};

/// A selected text as a cell value: text that reads as a number, date, time or
/// percentage (as typed input would) becomes that number; everything else, including `TRUE`,
/// error names and a leading apostrophe, stays text exactly as written.
fn cell_value(s: String, c: &dyn Ctx) -> Value {
    match parse_input(&s, c.date_system()).value {
        Value::Number(n) => Value::Number(n),
        _ => Value::from(s),
    }
}

/// FILTERXML(xml, xpath): what an XPath expression selects from an XML document. Several matches
/// come back as a column; a match with no value (an empty element, or one with child elements) is
/// `#VALUE!` in its own row only.
///
/// Reading and evaluating are charged to the cell's work budget ([`Ctx::spend_work`]), so the same
/// call repeated over the elements of an array argument shares one limit; once it is spent the
/// result is `#CALC!`.
pub(crate) fn filterxml(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    if c.exhausted() {
        return Err(CellError::Calc);
    }
    let source = text(a, 0)?;
    let path = text(a, 1)?;
    // Reading the document and the expression is linear in their length.
    let read = u64::try_from(source.len().saturating_add(path.len()) / 4).unwrap_or(u64::MAX);
    if !c.spend_work(read) {
        return Err(CellError::Calc);
    }
    let dom = xml::parse(&source).ok_or(CellError::Value)?;
    let expr = xpath::parse(&path).ok_or(CellError::Value)?;
    let (found, spent) = xpath::evaluate(&dom, &expr);
    if !c.spend_work(u64::try_from(spent).unwrap_or(u64::MAX)) {
        return Err(CellError::Calc);
    }
    let found = found.ok_or(CellError::Value)?;
    let mut values: Vec<Value> = found.into_iter().map(|t| t.map_or(Value::Error(CellError::Value), |t| cell_value(t, c))).collect();
    match values.len() {
        0 => Err(CellError::Value),
        1 => values.pop().ok_or(CellError::Value),
        n => Array::new(n, 1, values).map(|arr| Value::Array(arr.into())).ok_or(CellError::Value),
    }
}

#[cfg(test)]
mod tests {
    use gridcraft_core::{CellError, Value};

    use crate::util::testutil::{e, ev, t};

    fn run(xml: &str, path: &str) -> Value {
        ev("FILTERXML", vec![t(xml), t(path)])
    }

    fn column(v: Value) -> Vec<Value> {
        let Value::Array(a) = v else { panic!("expected a column, got {v:?}") };
        assert_eq!(a.cols, 1);
        a.data.clone()
    }

    fn bad() -> Value {
        Value::Error(CellError::Value)
    }

    #[test]
    fn one_match_is_a_value_several_are_a_column() {
        assert_eq!(run("<r><v>x</v></r>", "//v"), Value::from("x"));
        assert_eq!(column(run("<r><v>7</v><v>9</v></r>", "//v")), [Value::from(7.0), Value::from(9.0)]);
        assert_eq!(run("<r><v a='p'/><v a='q'/></r>", "//v[2]/@a"), Value::from("q"));
        assert_eq!(run("<r><v>1</v></r>", "//w"), bad());
    }

    #[test]
    fn text_stays_text_but_numbers_and_dates_convert() {
        for s in ["TRUE", "true", "FALSE", "#N/A", "#DIV/0!", "'abc", "=1+1", "1,5", "abc", "12abc"] {
            assert_eq!(run(&format!("<r><v>{}</v></r>", s.replace('\'', "&apos;")), "//v"), Value::from(s), "{s}");
        }
        assert_eq!(column(run("<r><v>1</v><v>#N/A</v></r>", "//v")), [Value::from(1.0), Value::from("#N/A")]);
        for (s, n) in [(" 3 ", 3.0), ("1.5", 1.5), ("1E3", 1000.0), ("50%", 0.5), ("12:30", (12.0 * 60.0 + 30.0) / 1440.0), ("2026-01-02", 46_024.0)]
        {
            assert_eq!(run(&format!("<r><v>{s}</v></r>"), "//v"), Value::from(n), "{s}");
        }
    }

    #[test]
    fn a_node_without_a_value_fails_its_own_row_only() {
        let rows = column(run("<t><s>a</s><s></s><s>b</s></t>", "//s"));
        assert_eq!(rows, [Value::from("a"), bad(), Value::from("b")]);
        let rows = column(run("<r><v>1</v><v><w>2</w></v><v>3</v></r>", "//v"));
        assert_eq!(rows, [Value::from(1.0), bad(), Value::from(3.0)]);
        // Alone, such a node is simply #VALUE!.
        assert_eq!(run("<r><v/></r>", "//v"), bad());
        assert_eq!(run("<r><v><w>2</w></v></r>", "//v"), bad());
    }

    #[test]
    fn mixed_content_and_nested_matches_fail_only_their_row() {
        // Text around a child element is still an element with child elements.
        assert_eq!(column(run("<r><v>a<w/>b</v><v>c</v></r>", "//v")), [bad(), Value::from("c")]);
        // `//v` selects an outer and an inner `v`: the outer has a child element, the inner a value.
        assert_eq!(column(run("<r><v><v>1</v></v></r>", "//v")), [bad(), Value::from(1.0)]);
        // A comment alone is no text.
        assert_eq!(column(run("<r><v><!--c--></v><v>2</v></r>", "//v")), [bad(), Value::from(2.0)]);
    }

    #[test]
    fn dates_follow_the_workbook_date_system() {
        let mut c = Ctx1904;
        let a = [crate::Arg::val("<r><v>2026-01-02</v></r>"), crate::Arg::val("//v")];
        let v = super::filterxml(&a, &mut c);
        assert_eq!(v, Ok(Value::from(46_024.0 - 1462.0)));
    }

    struct Ctx1904;

    impl crate::Ctx for Ctx1904 {
        fn date_system(&self) -> gridcraft_core::DateSystem {
            gridcraft_core::DateSystem::D1904
        }
        fn now_serial(&self) -> f64 {
            0.0
        }
        fn random(&mut self) -> f64 {
            0.0
        }
    }

    #[test]
    fn positions_count_per_parent_unless_grouped() {
        let x = "<r><g><v>1</v><v>2</v></g><g><v>3</v></g></r>";
        assert_eq!(column(run(x, "//v[1]")), [Value::from(1.0), Value::from(3.0)]);
        assert_eq!(run(x, "(//v)[3]"), Value::from(3.0));
    }

    #[test]
    fn large_results_are_not_cut_short() {
        let many = format!("<r>{}</r>", "<v>1</v>".repeat(4_000));
        let rows = column(run(&many, "//v"));
        assert_eq!(rows.len(), 4_000);
        assert!(rows.iter().all(|v| *v == Value::from(1.0)));
        let long = "x".repeat(32_000);
        assert_eq!(run(&format!("<r><v>{long}</v></r>"), "//v"), Value::from(long.as_str()));
        let deep = format!("{}1{}", "<a>".repeat(200), "</a>".repeat(200));
        assert_eq!(run(&deep, "//a[not(a)]"), Value::from(1.0));
    }

    #[test]
    fn attribute_values_are_trimmed() {
        assert_eq!(run("<r><v a=' abc '/></r>", "//v/@a"), Value::from("abc"));
        assert_eq!(run("<r><v a='  4 '/></r>", "//v/@a"), Value::from(4.0));
        assert_eq!(run("<r><v a='TRUE'/></r>", "//v/@a"), Value::from("TRUE"));
        // Elements and attributes come out together in document order.
        assert_eq!(column(run("<r><v a='x'>1</v></r>", "//v | //@a")), [Value::from(1.0), Value::from("x")]);
    }

    #[test]
    fn names_match_as_written() {
        assert_eq!(run("<r xmlns='urn:x'><v>1</v></r>", "//v"), Value::from(1.0));
        assert_eq!(run("<p:r xmlns:p='urn:x'><p:v>1</p:v></p:r>", "//v"), bad());
        assert_eq!(run("<p:r xmlns:p='urn:x'><p:v>1</p:v></p:r>", "//p:v"), Value::from(1.0));
        assert_eq!(run("<r><v p:a='k' xmlns:p='urn:x'/></r>", "//v/@p:a"), Value::from("k"));
    }

    #[test]
    fn only_elements_and_attributes_are_values() {
        let x = "<r><v>1</v><v>2</v></r>";
        assert_eq!(run(x, "count(//v)"), bad());
        assert_eq!(run(x, "//v/text()"), bad());
        assert_eq!(run(x, "string(//v)"), bad());
        assert_eq!(run(x, "//v = 1"), bad());
        assert_eq!(run(x, "/"), bad());
        assert_eq!(run("<r><!--c--><v>1</v></r>", "//comment()"), bad());
        // One text node in a union spoils the whole result, not just its row.
        assert_eq!(run(x, "//v | //v/text()"), bad());
    }

    #[test]
    fn predicates_unions_and_attribute_paths_select_nodes() {
        let x = "<r><v a='x'>1</v><v a='y'>2</v><w>5</w></r>";
        assert_eq!(run(x, "//v[@a='y']"), Value::from(2.0));
        assert_eq!(run(x, "//v[last()]"), Value::from(2.0));
        assert_eq!(run(x, "//v[.='2']"), Value::from(2.0));
        assert_eq!(run(x, "(//v)[2]"), Value::from(2.0));
        assert_eq!(column(run(x, "//v|//w")), [Value::from(1.0), Value::from(2.0), Value::from(5.0)]);
        assert_eq!(column(run(x, "//@a")), [Value::from("x"), Value::from("y")]);
        assert_eq!(column(run(x, "/r/*")), [Value::from(1.0), Value::from(2.0), Value::from(5.0)]);
        assert_eq!(column(run(x, "//v[@a]")), [Value::from(1.0), Value::from(2.0)]);
    }

    #[test]
    fn spaces_and_non_ascii_names_in_the_path() {
        assert_eq!(run("<r><v>1</v></r>", " //v"), Value::from(1.0));
        assert_eq!(run("<r><v>1</v></r>", "//v "), Value::from(1.0));
        assert_eq!(run("<r><vé>1</vé></r>", "//vé"), Value::from(1.0));
        assert_eq!(run("<r><v a=' x'>1</v></r>", "//v[@a = ' x']"), Value::from(1.0));
        // A name with a combining mark after its first letter.
        assert_eq!(run("<r><e\u{301}>1</e\u{301}></r>", "//e\u{301}"), Value::from(1.0));
    }

    #[test]
    fn a_value_of_white_space_alone_is_no_value() {
        let rows = column(run("<r><v><![CDATA[ ]]></v><v> a </v></r>", "//v"));
        assert_eq!(rows, [bad(), Value::from(" a ")]);
    }

    #[test]
    fn white_space_inside_continued_text_is_kept() {
        assert_eq!(run("<r><v><![CDATA[a]]> <![CDATA[b]]></v></r>", "//v"), Value::from("a b"));
    }

    /// Counts the work FILTERXML charges, against a fixed budget.
    struct Budget {
        left: u64,
    }

    impl crate::Ctx for Budget {
        fn date_system(&self) -> gridcraft_core::DateSystem {
            gridcraft_core::DateSystem::D1900
        }
        fn now_serial(&self) -> f64 {
            0.0
        }
        fn random(&mut self) -> f64 {
            0.0
        }
        fn exhausted(&self) -> bool {
            self.left == 0
        }
        fn spend_work(&mut self, units: u64) -> bool {
            let enough = units <= self.left;
            self.left = self.left.saturating_sub(units);
            enough && self.left > 0
        }
    }

    /// FILTERXML repeated over the elements of an array argument draws on one budget, so the
    /// elements after it runs out are #CALC! instead of each starting afresh.
    #[test]
    fn calls_over_an_array_share_one_work_budget() {
        let doc = format!("<r>{}</r>", "<a>1</a>".repeat(200));
        let docs = Value::Array(std::sync::Arc::new(gridcraft_core::Array::new(4, 1, vec![Value::from(doc.as_str()); 4]).unwrap()));
        let spec = crate::lookup("FILTERXML").unwrap();
        let args = [crate::Arg::val(docs), crate::Arg::val("//a[1]")];
        let one = {
            let mut c = Budget { left: u64::MAX };
            let _ = super::filterxml(&[crate::Arg::val(doc.as_str()), crate::Arg::val("//a[1]")], &mut c);
            u64::MAX - c.left
        };
        let mut c = Budget { left: one * 2 + one / 2 };
        let rows = column(crate::call(spec, &args, &mut c));
        assert_eq!(rows[..2], [Value::from(1.0), Value::from(1.0)]);
        assert_eq!(rows[3], Value::Error(CellError::Calc));
    }

    #[test]
    fn entities_cdata_and_comments_in_text() {
        assert_eq!(run("<r><v>&lt;&#x41;&#66;</v></r>", "//v"), Value::from("<AB"));
        assert_eq!(run("<r><v><![CDATA[a<b]]></v></r>", "//v"), Value::from("a<b"));
        assert_eq!(run("<?xml version='1.0'?><r><v>a<!--c-->b</v></r>", "//v"), Value::from("ab"));
    }

    #[test]
    fn malformed_input_and_bad_arguments() {
        for (xml, path) in [
            ("<r>", "//r"),
            ("", "//r"),
            ("<r/>", ""),
            ("<a/><b/>", "//a"),
            ("<!DOCTYPE r><r/>", "//r"),
            ("<r>&nope;</r>", "//r"),
            ("<r>&#1;</r>", "//r"),
            ("<r/>", "//"),
            ("<r/>", "1 div 0"),
        ] {
            assert_eq!(run(xml, path), bad(), "{xml} {path}");
        }
        assert_eq!(ev("FILTERXML", vec![e(CellError::Div0), t("//a")]), Value::Error(CellError::Div0));
        assert_eq!(ev("FILTERXML", vec![t("<a/>"), e(CellError::NA)]), Value::Error(CellError::NA));
    }

    #[test]
    fn hostile_input_is_bounded() {
        let sum = format!("1{}", "+1".repeat(15_000));
        let union = format!("//a{}", "|//a".repeat(15_000));
        for path in [sum, union] {
            assert_eq!(run("<r><a>1</a></r>", &path), bad());
        }
        let xml = format!("<a>{}</a>", "xy".repeat(16_000));
        let concat = format!("concat({})", vec!["."; 16_000].join(","));
        assert_eq!(run(&xml, &concat), bad());
        let spread = format!("<r>{}{}</r>", "xy".repeat(15_000), "<a/>".repeat(600));
        assert_eq!(run(&spread, "//a[contains(/, 'zz')]"), bad());
        let deep = format!("{}{}", "<a>".repeat(300), "</a>".repeat(300));
        assert_eq!(run(&deep, "//a"), bad());
        assert_eq!(run(&"<a>".repeat(10_000), "//a"), bad());
        let laughs = "<!DOCTYPE l [<!ENTITY a 'aaaa'><!ENTITY b '&a;&a;&a;&a;'>]><l>&b;</l>";
        assert_eq!(run(laughs, "//l"), bad());
        assert_eq!(run("<r><a>1</a></r>", &format!("//a[{}]", "9".repeat(30_000))), bad());
        assert_eq!(run("<r>&#xD800;&#0;</r>", "//r"), bad());
        // Reading the text of many empty elements costs work too, though every string is empty.
        let empties = format!("<r>{}</r>", "<v/>".repeat(4_000));
        let concat = format!("//v[concat({})='']", vec!["/"; 4_000].join(","));
        assert_eq!(run(&empties, &concat), bad());
        // Many cheap parts in one expression cost work each time a predicate repeats them: 1,000
        // candidates times 10,000 empty arguments is past the budget, though no node is walked.
        let many = format!("<r>{}</r>", "<v/>".repeat(1_000));
        let concat = format!("//v[concat({})='']", vec!["''"; 10_000].join(","));
        assert_eq!(run(&many, &concat), bad());
        let wide = format!("<r>{}</r>", "<a>1</a>".repeat(40_000));
        assert_eq!(run(&wide, "//a[//a=//a]"), bad());
    }

    /// Every truncation of a document and of an XPath, and each character swapped for markup, gives
    /// a value or `#VALUE!` without panicking.
    #[test]
    fn mutated_documents_and_paths_never_panic() {
        let xml = "<?xml version='1.0'?><p:r xmlns:p='urn:x' a=\"1\"><!--c--><v b=' 2 '>&lt;&#x41;<![CDATA[x]]></v><p:v>é</p:v></p:r>";
        let path = "//v[@b = '2' and last()]/@b | (//p:v)[1]";
        let cut = |s: &str| s.char_indices().map(|(i, _)| s[..i].to_string()).collect::<Vec<_>>();
        let swapped = |s: &str| {
            let chars: Vec<char> = s.chars().collect();
            let mut out = vec![];
            for i in 0..chars.len() {
                for m in ['<', '>', '&', '\'', '"', '/', '[', ']', '(', ':', '@', ';', '#', '\u{0}'] {
                    let mut c = chars.clone();
                    c[i] = m;
                    out.push(c.into_iter().collect::<String>());
                }
            }
            out
        };
        for x in cut(xml).into_iter().chain(swapped(xml)) {
            let _ = run(&x, path);
        }
        for p in cut(path).into_iter().chain(swapped(path)) {
            let _ = run(xml, &p);
        }
    }
}
