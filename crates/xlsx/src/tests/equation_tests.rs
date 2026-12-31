//! Equations in xlsx: Office Math with a plain-text fallback, the LaTeX source in `descr`, and
//! Office Math alone (as other writers save it) read back into LaTeX.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::sync::Arc;

use gridcraft_core::CellRef;
use gridcraft_model::*;

use crate::{read_xlsx, write_xlsx};

fn equation(id: u32, cell: &str, latex: &str, ink: Color) -> Shape {
    Shape {
        id,
        kind: ShapeKind::Equation,
        anchor: Anchor { cell: CellRef::parse(cell).unwrap(), width: 200.0, height: 60.0, mode: AnchorMode::MoveOnly, ..Default::default() },
        fill: Color::Auto,
        line: ink,
        text: latex.into(),
        format: Default::default(),
        math: Default::default(),
        rotation: 0.0,
    }
}

fn book(shapes: Vec<Shape>) -> Workbook {
    let mut wb = Workbook::new();
    let mut sh = (*wb.sheets[0]).clone();
    for mut s in shapes {
        s.math.refresh(&s.text.clone());
        sh.shapes.push(s);
    }
    wb.sheets[0] = Arc::new(sh);
    wb
}

fn unzip(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut m = BTreeMap::new();
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        let mut b = Vec::new();
        f.read_to_end(&mut b).unwrap();
        m.insert(f.name().unwrap().to_string(), b);
    }
    m
}

fn rezip(parts: &BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data) in parts {
        out.start_file(name.as_str(), zip::write::SimpleFileOptions::default()).unwrap();
        out.write_all(data).unwrap();
    }
    out.finish().unwrap().into_inner()
}

fn drawing(parts: &BTreeMap<String, Vec<u8>>) -> String {
    String::from_utf8(parts.iter().find(|(k, _)| k.starts_with("xl/drawings/drawing")).unwrap().1.clone()).unwrap()
}

fn shapes(wb: &Workbook) -> Vec<Shape> {
    wb.sheets[0].shapes.clone()
}

/// Whether the drawing `d` describes an equation with `src`: `descr="gridcraft:latex:<16 hex>:src"`.
fn described(d: &str, src: &str) -> bool {
    d.match_indices("descr=\"gridcraft:latex:").any(|(i, m)| {
        let rest = &d[i + m.len()..];
        rest.len() > 17
            && rest.as_bytes()[..16].iter().all(u8::is_ascii_hexdigit)
            && rest[16..].starts_with(':')
            && rest[17..].starts_with(&format!("{src}\""))
    })
}

#[test]
fn equations_write_office_math_with_a_text_fallback_and_read_back() {
    let quad = "x = \\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}";
    let cd = "\\begin{CD} A @>f>> B \\end{CD}";
    let wb = book(vec![
        equation(1, "B2", quad, Color::Rgb(0x1F4E79)),
        equation(2, "B8", cd, Color::Auto),
        equation(3, "B12", "a < b \\text{ \"q\" }\nc", Color::Auto),
    ]);
    let bytes = write_xlsx(&wb).unwrap();
    let parts = unzip(&bytes);
    let d = drawing(&parts);
    // The quadratic formula: a choice with Office Math and a fallback with the source as text.
    assert!(d.contains("<mc:Choice xmlns:a14=\"http://schemas.microsoft.com/office/drawing/2010/main\" Requires=\"a14\">"));
    assert!(d.contains("<a14:m><m:oMathPara xmlns:m=\"http://schemas.openxmlformats.org/officeDocument/2006/math\">"));
    assert!(d.contains("<m:f>") && d.contains("<m:num>") && d.contains("<m:rad>"));
    assert!(described(&d, "x = \\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}"), "{d}");
    assert!(d.contains("<a:t>x = \\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}</a:t>"), "the fallback shows the source");
    assert!(d.contains("<a:srgbClr val=\"1F4E79\"/>"), "the ink colour is kept");
    // The colour sits on the Office Math runs themselves, not only on the text fallback (which
    // the reader would take if the Choice were ever filtered out).
    let math = &d[d.find("<a14:m>").unwrap()..d.find("</a14:m>").unwrap()];
    assert!(
        math.contains("<a:solidFill><a:srgbClr val=\"1F4E79\"/></a:solidFill><a:latin typeface=\"Cambria Math\"/></a:rPr>"),
        "the Office Math runs carry the ink colour: {math}"
    );
    // A commutative diagram is outside the Office Math subset: text only, no choice.
    assert_eq!(d.matches("<mc:AlternateContent").count(), 2, "{d}");
    assert!(described(&d, "\\begin{CD} A @&gt;f&gt;&gt; B \\end{CD}"), "{d}");
    // Read back: the source wins, exactly, including quotes and a newline.
    let (back, _) = read_xlsx(&bytes).unwrap();
    let s = shapes(&back);
    assert_eq!(s.len(), 3);
    assert!(s.iter().all(|x| x.kind == ShapeKind::Equation));
    assert_eq!(s[0].text, quad);
    assert_eq!(s[0].line, Color::Rgb(0x1F4E79));
    assert_eq!(s[1].text, cd);
    assert_eq!(s[2].text, "a < b \\text{ \"q\" }\nc");
    assert_eq!(s[0].anchor.mode, AnchorMode::MoveOnly);
    assert!((s[0].anchor.width - 200.0).abs() < 1.0);
}

// Adjacent symbols of the same style can share one DrawingML run.
fn preserved_runs(xml: &str) -> impl Iterator<Item = &str> {
    xml.split(r#"<m:t xml:space="preserve">"#).skip(1).map(|s| s.split_once("</m:t>").unwrap().0)
}

#[test]
fn native_office_math_export_keeps_nonbreaking_space_runs() {
    let cases = [
        (r"x_i~+y^2", '\u{a0}', false, &["<m:sSub>", "<m:sSup>"][..]),
        (r"\frac{x}{y}~", '\u{a0}', true, &["<m:f>"][..]),
        (r"\frac{x}{y}\nobreakspace", '\u{a0}', true, &["<m:f>"][..]),
        (r"\text{if }x", ' ', false, &[][..]),
    ];
    for (source, gap, trailing, structures) in cases {
        let wb = book(vec![equation(1, "B2", source, Color::Rgb(0x1F4E79))]);
        let d = drawing(&unzip(&write_xlsx(&wb).unwrap()));
        // Inspect the native math, independently of the stored source marker and text fallback.
        let (_, math) = d.split_once("<m:oMath>").expect("the shape remains structured Office Math");
        let (math, _) = math.split_once("</m:oMath>").unwrap();
        let text: String = preserved_runs(math).collect();
        assert_eq!(text.matches(gap).count(), 1, "{source}: {math}");
        let other_gap = if gap == ' ' { '\u{a0}' } else { ' ' };
        assert!(!text.contains(other_gap), "{source}: {math}");
        let run = format!(r#"<m:t xml:space="preserve">{gap}</m:t>"#);
        if trailing {
            assert!(math.ends_with(&format!("{run}</m:r>")), "{source}: {math}");
        }
        for structure in structures {
            assert!(math.contains(structure), "{source} lost {structure}: {math}");
        }
        assert!(math.contains(r#"<a:solidFill><a:srgbClr val="1F4E79"/></a:solidFill>"#), "{source}: {math}");
    }
}

#[test]
fn office_math_without_a_source_is_converted_to_latex() {
    let quad = "x = \\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}";
    let sum = "\\sum_{k=0}^{n} \\binom{n}{k} \\le \\infty";
    let trailing_nbsp = r"\frac{x}{y}~";
    let wb = book(vec![equation(1, "B2", quad, Color::Auto), equation(2, "B8", sum, Color::Auto), equation(3, "B14", trailing_nbsp, Color::Auto)]);
    let mut parts = unzip(&write_xlsx(&wb).unwrap());
    // Strip GridCraft's source, as a file saved by another application would be.
    let name = parts.keys().find(|k| k.starts_with("xl/drawings/drawing")).unwrap().clone();
    let mut d = drawing(&parts);
    while let Some(a) = d.find(" descr=\"gridcraft:latex:") {
        let b = d[a + 8..].find('"').unwrap() + a + 9;
        d.replace_range(a..b, "");
    }
    assert!(!d.contains("gridcraft:latex"));
    parts.insert(name, d.into_bytes());
    let (back, _) = read_xlsx(&rezip(&parts)).unwrap();
    let s = shapes(&back);
    assert_eq!(s.len(), 3);
    assert_eq!(s[2].text, trailing_nbsp, "the markerless fraction retains its final nonbreaking space");
    for (x, src) in s.iter().zip([quad, sum, trailing_nbsp]) {
        assert_eq!(x.kind, ShapeKind::Equation, "{}", x.text);
        // The conversion lays out to the same glyphs as the original.
        let glyphs = |t: &str| -> String {
            gridcraft_math::layout(t)
                .unwrap()
                .items
                .iter()
                .filter_map(|i| if let gridcraft_math::Item::Glyph(g) = i { Some(g.ch) } else { None })
                .collect()
        };
        assert_eq!(glyphs(&x.text), glyphs(src), "{} from {src}", x.text);
    }
}

#[test]
fn office_math_with_nonbreaking_spaces_stays_editable() {
    let cases = [
        ("x_i+y^2", "+", &["<m:sSub>", "<m:sSup>"][..]),
        ("x<y", "&lt;", &[][..]),
        (r"x\&y", "&amp;", &[][..]),
        (r"\frac{x}{y}", "x", &["<m:f>"][..]),
    ];
    for (src, operator, structures) in cases {
        let mut text_box = equation(2, "G2", "literal\u{a0}caret^2", Color::Auto);
        text_box.kind = ShapeKind::TextBox;
        let wb = book(vec![equation(1, "B2", src, Color::Auto), text_box]);
        let baseline = unzip(&write_xlsx(&wb).unwrap());
        let name = baseline.keys().find(|key| key.starts_with("xl/drawings/drawing")).unwrap().clone();
        let document = drawing(&baseline).replace("descr=\"gridcraft:latex:", "descr=\"external:");
        let mut runs = preserved_runs(&document).filter(|s| s.contains(operator));
        let content = runs.next().unwrap();
        assert!(runs.next().is_none(), "{src}");
        let run = format!(r#"<m:t xml:space="preserve">{content}</m:t>"#);
        for gap in [' ', '\u{a0}'] {
            let mut parts = baseline.clone();
            let spaced = content.replacen(operator, &format!("{gap}{operator}{gap}"), 1);
            let spaced = format!(r#"<m:t xml:space="preserve">{spaced}</m:t>"#);
            parts.insert(name.clone(), document.replacen(&run, &spaced, 1).into_bytes());
            let (imported, _) = read_xlsx(&rezip(&parts)).unwrap();
            let objects = shapes(&imported);
            assert_eq!(objects.len(), 2);
            assert_eq!(objects[0].kind, ShapeKind::Equation, "{src}: {:?}", objects[0].text);
            assert_eq!(objects[0].text.contains('~'), gap == '\u{a0}');
            assert_eq!((objects[1].kind, objects[1].text.as_str()), (ShapeKind::TextBox, "literal\u{a0}caret^2"));
            let bytes = write_xlsx(&imported).unwrap();
            let drawing = drawing(&unzip(&bytes));
            assert_eq!(drawing.matches("<m:oMath>").count(), 1, "{src}");
            for structure in structures {
                assert!(drawing.contains(structure), "{src} lost {structure}");
            }
            assert!(preserved_runs(&drawing).any(|s| s.contains(operator)), "{src} lost {operator}");
            let (reopened, _) = read_xlsx(&bytes).unwrap();
            let reopened = shapes(&reopened);
            assert_eq!(reopened[0].kind, ShapeKind::Equation);
            assert_eq!(reopened[0].text, objects[0].text);
            assert_eq!((reopened[1].kind, reopened[1].text.as_str()), (ShapeKind::TextBox, "literal\u{a0}caret^2"));
        }
    }
}

#[test]
fn a_text_box_stays_a_text_box_and_hostile_sources_survive() {
    let mut wb = book(vec![equation(1, "B2", &"{".repeat(40), Color::Auto), equation(2, "B6", "\u{0}\u{1F600} & ]]> <!-- -->", Color::Auto)]);
    let mut sh = (*wb.sheets[0]).clone();
    sh.shapes.push(Shape {
        id: 3,
        kind: ShapeKind::TextBox,
        anchor: Anchor { cell: CellRef::parse("D2").unwrap(), width: 80.0, height: 30.0, ..Default::default() },
        fill: Color::Auto,
        line: Color::Auto,
        text: "plain".into(),
        format: Default::default(),
        math: Default::default(),
        rotation: 0.0,
    });
    wb.sheets[0] = Arc::new(sh);
    let (back, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    let s = shapes(&back);
    assert_eq!(s.len(), 3);
    assert_eq!(s[0].text, "{".repeat(40));
    assert_eq!(s[0].kind, ShapeKind::Equation);
    assert_eq!(s[1].text, "\u{1F600} & ]]> <!-- -->", "XML-illegal characters are dropped, the rest kept");
    assert_eq!(s[2].kind, ShapeKind::TextBox);
    assert_eq!(s[2].text, "plain");
}

#[test]
fn office_math_edited_elsewhere_reads_back_as_edited() {
    // GridCraft writes the source in the description and Office Math in the body. Another
    // application that edits the Office Math (Excel) leaves the description alone; the marker in
    // the description no longer matches the body, so the Office Math is converted and the stale
    // source dropped, and the next save writes the edited equation.
    let wb = book(vec![equation(1, "B2", "x^2", Color::Rgb(0x1F4E79))]);
    let mut parts = unzip(&write_xlsx(&wb).unwrap());
    let name = parts.keys().find(|k| k.starts_with("xl/drawings/drawing")).unwrap().clone();
    let mut d = drawing(&parts);
    assert!(described(&d, "x^2"));
    // Excel's edit: the base `x` becomes `y`, in the Office Math only.
    let (m0, m1) = (d.find("<m:oMath>").unwrap(), d.find("</m:oMath>").unwrap());
    let edited = d[m0..m1].replacen(">x</m:t>", ">y</m:t>", 1);
    assert_ne!(edited, d[m0..m1]);
    d.replace_range(m0..m1, &edited);
    parts.insert(name, d.into_bytes());
    let (back, _) = read_xlsx(&rezip(&parts)).unwrap();
    let s = shapes(&back);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].kind, ShapeKind::Equation);
    assert_eq!(s[0].text, "{y}^{2}", "the edited Office Math, converted");
    assert_eq!(s[0].line, Color::Rgb(0x1F4E79));
    // Saving writes the edited equation; the old source is gone.
    let again = drawing(&unzip(&write_xlsx(&back).unwrap()));
    assert!(described(&again, "{y}^{2}") && !again.contains("x^2"), "{again}");
}

#[test]
fn a_marker_over_garbage_office_math_falls_back_without_panicking() {
    // Office Math that is not the marker's and not in the subset either: the Choice is left
    // alone and the fallback text box, which carries the description, is read as the equation.
    let wb = book(vec![equation(1, "B2", "x^2", Color::Auto)]);
    let mut parts = unzip(&write_xlsx(&wb).unwrap());
    let name = parts.keys().find(|k| k.starts_with("xl/drawings/drawing")).unwrap().clone();
    let mut d = drawing(&parts);
    let (m0, m1) = (d.find("<m:oMath>").unwrap(), d.find("</m:oMath>").unwrap());
    d.replace_range(m0..m1 + "</m:oMath>".len(), "<m:oMath><m:unknown/><m:r/><m:t>junk</m:t><m:oMath/><m:e/></m:oMath>");
    parts.insert(name.clone(), d.into_bytes());
    let (back, _) = read_xlsx(&rezip(&parts)).unwrap();
    let s = shapes(&back);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].kind, ShapeKind::Equation);
    assert_eq!(s[0].text, "x^2");
    // A description whose marker is malformed is not GridCraft's source: with Office Math the
    // maths is converted; without it the box is text.
    let d2 = drawing(&unzip(&write_xlsx(&wb).unwrap())).replace("descr=\"gridcraft:latex:", "descr=\"gridcraft:latex:zz:");
    parts.insert(name, d2.into_bytes());
    let (back, _) = read_xlsx(&rezip(&parts)).unwrap();
    let s = shapes(&back);
    assert_eq!(s.len(), 1);
    assert_eq!((s[0].kind, s[0].text.as_str()), (ShapeKind::Equation, "{x}^{2}"));
}

#[test]
fn office_math_outside_the_subset_reads_the_fallback() {
    let wb = book(vec![equation(1, "B2", "x^2", Color::Auto)]);
    let mut parts = unzip(&write_xlsx(&wb).unwrap());
    let name = parts.keys().find(|k| k.starts_with("xl/drawings/drawing")).unwrap().clone();
    let mut d = drawing(&parts);
    // Another writer: no GridCraft source, Office Math the reader does not convert,
    // and a fallback text box with its own text.
    while let Some(a) = d.find(" descr=\"gridcraft:latex:") {
        let b = d[a + 8..].find('"').unwrap() + a + 9;
        d.replace_range(a..b, "");
    }
    let (m0, m1) = (d.find("<m:oMath>").unwrap(), d.find("</m:oMath>").unwrap());
    d.replace_range(m0..m1 + "</m:oMath>".len(), "<m:oMath><m:unknown><m:e><m:r><m:t>y</m:t></m:r></m:e></m:unknown></m:oMath>");
    let fb = d.find("<mc:Fallback>").unwrap();
    let t = d[fb..].find("<a:t>x^2</a:t>").unwrap() + fb;
    d.replace_range(t..t + "<a:t>x^2</a:t>".len(), "<a:t>the writer's fallback</a:t>");
    parts.insert(name, d.into_bytes());
    let (back, _) = read_xlsx(&rezip(&parts)).unwrap();
    let s = shapes(&back);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].kind, ShapeKind::TextBox, "not an equation");
    assert_eq!(s[0].text, "the writer's fallback", "the fallback is read, not the empty Office Math box");
}

#[test]
fn hostile_sources_round_trip_exactly() {
    // Sources built from the characters XML and LaTeX treat specially: each is saved (as Office
    // Math with a fallback, or as text) and read back as the same equation source.
    const PARTS: &[&str] = &[
        "x",
        "\\frac{a}{b}",
        "\"",
        "'",
        "<",
        ">",
        "&",
        "&amp;",
        "]]>",
        "<!--",
        "\n",
        "\t",
        "\r",
        "\r\n",
        " ",
        "\u{e9}",
        "\u{1F600}",
        "\u{4E2D}",
        "{",
        "}",
        "^",
        "_",
        "\\\\",
        "%",
    ];
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    let mut sources = Vec::new();
    for _ in 0..200 {
        let mut s = String::from("x");
        for _ in 0..1 + next(10) {
            s.push_str(PARTS[next(PARTS.len())]);
        }
        sources.push(s);
    }
    let shapes_in: Vec<Shape> = sources.iter().enumerate().map(|(i, s)| equation(i as u32 + 1, &format!("B{}", i * 4 + 2), s, Color::Auto)).collect();
    let (back, _) = read_xlsx(&write_xlsx(&book(shapes_in)).unwrap()).unwrap();
    let s = shapes(&back);
    assert_eq!(s.len(), sources.len());
    for (x, src) in s.iter().zip(&sources) {
        assert_eq!(x.kind, ShapeKind::Equation, "{src:?}");
        assert_eq!(&x.text, src, "the source survives exactly");
    }
}

#[test]
fn office_math_beside_text_or_other_math_is_not_an_equation() {
    // Another writer's text box: no GridCraft source, and Office Math the reader converts, but
    // sharing the box with ordinary text or with a second equation. Taking it as one equation
    // would drop the rest, so it stays a text box (or the writer's fallback is read).
    let saved = || {
        let wb = book(vec![equation(1, "B2", "x^2", Color::Auto)]);
        let parts = unzip(&write_xlsx(&wb).unwrap());
        let name = parts.keys().find(|k| k.starts_with("xl/drawings/drawing")).unwrap().clone();
        let mut d = drawing(&parts);
        while let Some(a) = d.find(" descr=\"gridcraft:latex:") {
            let b = d[a + 8..].find('"').unwrap() + a + 9;
            d.replace_range(a..b, "");
        }
        (parts, name, d)
    };
    let read = |mut parts: BTreeMap<String, Vec<u8>>, name: String, d: String| {
        parts.insert(name, d.into_bytes());
        shapes(&read_xlsx(&rezip(&parts)).unwrap().0)
    };
    let math_para = |d: &str| {
        let a = d.find("<a:p><a:pPr algn=\"ctr\"/><a14:m>").unwrap();
        let b = d[a..].find("</a:p>").unwrap() + a + "</a:p>".len();
        d[a..b].to_string()
    };

    // 1. In the a14 choice, a text run before the maths: the fallback is read instead.
    let (parts, name, mut d) = saved();
    let at = d.find("<a14:m>").unwrap();
    d.insert_str(at, "<a:r><a:rPr lang=\"en-US\"/><a:t>Solve: </a:t></a:r>");
    let fb = d.find("<mc:Fallback>").unwrap();
    let t = d[fb..].find("<a:t>x^2</a:t>").unwrap() + fb;
    d.replace_range(t..t + "<a:t>x^2</a:t>".len(), "<a:t>Solve: x squared</a:t>");
    let s = read(parts, name, d);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].kind, ShapeKind::TextBox, "{:?}", s[0].text);
    assert_eq!(s[0].text, "Solve: x squared", "the writer's fallback keeps the text");

    // 2. A plain text box (no alternate content) with the same paragraph keeps its text.
    let (parts, name, d) = saved();
    let (c0, c1) = (d.find("<mc:Choice").unwrap(), d.find("</mc:Choice>").unwrap());
    let choice = &d[c0..c1];
    let sp = choice[choice.find("<xdr:sp ").unwrap()..].to_string();
    let sp = sp.replacen("<a14:m>", "<a:r><a:rPr lang=\"en-US\"/><a:t>Solve: </a:t></a:r><a14:m>", 1);
    let (a0, a1) = (d.find("<mc:AlternateContent").unwrap(), d.find("</mc:AlternateContent>").unwrap() + "</mc:AlternateContent>".len());
    let mut d2 = d.clone();
    d2.replace_range(a0..a1, &sp);
    let s = read(parts, name, d2);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].kind, ShapeKind::TextBox, "{:?}", s[0].text);
    assert!(s[0].text.contains("Solve:"), "the text is kept: {:?}", s[0].text);

    // 3. Two equations in one box: not read as the first one alone.
    let (parts, name, d) = saved();
    let para = math_para(&d);
    let at = d.find(&para).unwrap() + para.len();
    let mut d3 = d.clone();
    d3.insert_str(at, &para);
    let s = read(parts, name, d3);
    assert_eq!(s.len(), 1);
    assert_ne!(s[0].kind, ShapeKind::Equation, "two equations are not one");
}

#[test]
fn a_brace_with_scripts_on_both_sides_round_trips() {
    // `\underbrace{x}_{n}^{2}`: the label is the brace's limit and the exponent a superscript
    // around the whole. With GridCraft's source in the description, the marker matches the body
    // and the source comes back as written; with the source stripped (a file another application
    // saved) the Office Math is converted and the exponent is still there.
    let src = "\\underbrace{x}_{n}^{2}";
    let wb = book(vec![equation(1, "B2", src, Color::Auto)]);
    let bytes = write_xlsx(&wb).unwrap();
    let mut parts = unzip(&bytes);
    let mut d = drawing(&parts);
    // The brace sits in the limit, and the limit is the base of the superscript.
    let (sup, lim, brace) = (d.find("<m:sSup>"), d.find("<m:limLow>"), d.find("<m:groupChr>"));
    assert!(sup.is_some() && sup < lim && lim < brace, "{d}");
    assert!(d.contains("</m:limLow></m:e><m:sup><m:r>"), "{d}");
    assert!(described(&d, src), "{d}");
    let (back, _) = read_xlsx(&bytes).unwrap();
    assert_eq!(shapes(&back)[0].text, src, "the marker matches its own Office Math, so the source is taken");
    let name = parts.keys().find(|k| k.starts_with("xl/drawings/drawing")).unwrap().clone();
    while let Some(a) = d.find(" descr=\"gridcraft:latex:") {
        let b = d[a + 8..].find('"').unwrap() + a + 9;
        d.replace_range(a..b, "");
    }
    parts.insert(name, d.into_bytes());
    let (converted, _) = read_xlsx(&rezip(&parts)).unwrap();
    let s = shapes(&converted);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].kind, ShapeKind::Equation);
    assert_eq!(s[0].text, "{\\underbrace{x}_{n}}^{2}", "converted from the Office Math, with both scripts");
}

#[test]
fn a_text_edit_to_an_equation_without_office_math_reads_back_as_the_edit() {
    // An equation outside the subset (`\begin{CD}`) is written as a text box with the source as
    // its text and the marker of that box in its description. Another application that edits the
    // text leaves the description alone, as Excel does; the marker then no longer matches, so the
    // box is read as a text box with the edited text, not as the stale source, which the next
    // save would have written over the edit.
    let cd = "\\begin{CD} A @>f>> B \\end{CD}";
    let wb = book(vec![equation(1, "B2", cd, Color::Auto)]);
    let mut parts = unzip(&write_xlsx(&wb).unwrap());
    let name = parts.keys().find(|k| k.starts_with("xl/drawings/drawing")).unwrap().clone();
    let mut d = drawing(&parts);
    assert!(!d.contains("<m:oMath>"), "{d}");
    let (back, _) = read_xlsx(&rezip(&parts)).unwrap();
    assert_eq!((shapes(&back)[0].kind, shapes(&back)[0].text.as_str()), (ShapeKind::Equation, cd), "unedited, the source is taken");
    // Excel's edit: the text of the box, not the description.
    let t0 = d.find("<a:t>").unwrap();
    let t1 = d[t0..].find("</a:t>").unwrap() + t0 + "</a:t>".len();
    d.replace_range(t0..t1, "<a:t>edited in Excel</a:t>");
    parts.insert(name, d.into_bytes());
    let (back, _) = read_xlsx(&rezip(&parts)).unwrap();
    let s = shapes(&back);
    assert_eq!(s.len(), 1);
    assert_eq!((s[0].kind, s[0].text.as_str()), (ShapeKind::TextBox, "edited in Excel"), "the edit, not the stale source");
    // The fallback box of an equation with Office Math carries the marker of its own text, not
    // the Office Math's, so a reader left with the fallback alone (the Choice gone) still takes
    // the source.
    let mut parts = unzip(&write_xlsx(&book(vec![equation(1, "B2", "x^2", Color::Auto)])).unwrap());
    let name = parts.keys().find(|k| k.starts_with("xl/drawings/drawing")).unwrap().clone();
    let mut d = drawing(&parts);
    let markers: Vec<String> = d.match_indices("descr=\"gridcraft:latex:").map(|(i, m)| d[i + m.len()..i + m.len() + 16].to_string()).collect();
    assert_eq!(markers.len(), 2, "{d}");
    assert_ne!(markers[0], markers[1], "the Choice and the Fallback each carry their own body's marker");
    let (c0, c1) = (d.find("<mc:Choice").unwrap(), d.find("</mc:Choice>").unwrap() + "</mc:Choice>".len());
    d.replace_range(c0..c1, "");
    parts.insert(name, d.into_bytes());
    let (back, _) = read_xlsx(&rezip(&parts)).unwrap();
    let s = shapes(&back);
    assert_eq!((s.len(), s[0].kind, s[0].text.as_str()), (1, ShapeKind::Equation, "x^2"), "the fallback alone still reads as the equation");
}

#[test]
fn a_paragraph_split_in_an_equation_without_office_math_reads_back_as_the_edit() {
    // The marker joins run text across paragraphs, so splitting the one paragraph of a plain-text
    // equation box into two without changing a character leaves it equal to the description's.
    // The box's text, paragraphs included, is compared with what the writer wrote as well, so
    // the split reads back as a text box with two paragraphs instead of the stale source.
    let cd = "\\begin{CD} A @>f>> B \\end{CD}";
    let wb = book(vec![equation(1, "B2", cd, Color::Auto)]);
    let mut parts = unzip(&write_xlsx(&wb).unwrap());
    let name = parts.keys().find(|k| k.starts_with("xl/drawings/drawing")).unwrap().clone();
    let mut d = drawing(&parts);
    let (p0, p1) = (d.find("<a:p>").unwrap(), d.find("</a:p>").unwrap() + "</a:p>".len());
    let para = d[p0..p1].to_string();
    let (t0, t1) = (para.find("<a:t>").unwrap() + "<a:t>".len(), para.find("</a:t>").unwrap());
    let cut = t0 + para[t0..t1].find(' ').unwrap() + 1;
    let split = format!("{}{}{}{}", &para[..cut], &para[t1..], &para[..t0], &para[cut..]);
    assert_eq!(split.matches("<a:p>").count(), 2);
    d.replace_range(p0..p1, &split);
    parts.insert(name, d.into_bytes());
    let (back, _) = read_xlsx(&rezip(&parts)).unwrap();
    let s = shapes(&back);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].kind, ShapeKind::TextBox, "the split is an edit: {}", s[0].text);
    // The cut falls after the first space, which stays in the first paragraph, so the text read
    // back is the source with a newline after that space, and nothing else moved or dropped.
    assert_eq!(s[0].text, cd.replacen(' ', " \n", 1), "the split text, exactly");
}

/// The saved Office Math of `src` with its first run coloured green (as a coloured source is
/// written when the converter carries `\color`), read back; `keep_descr` keeps GridCraft's own
/// source in the description, else the equation is another writer's Office Math.
fn first_run_green(src: &str, ink: Color, keep_descr: bool) -> Shape {
    let wb = book(vec![equation(1, "B2", src, ink)]);
    let mut parts = unzip(&write_xlsx(&wb).unwrap());
    let name = parts.keys().find(|k| k.starts_with("xl/drawings/drawing")).unwrap().clone();
    let mut d = drawing(&parts);
    let at = d.find("<a:rPr lang=\"en-US\"").unwrap();
    let close = d[at..].find('>').unwrap() + at + 1;
    let green = "<a:solidFill><a:srgbClr val=\"008000\"/></a:solidFill>";
    match d[close..].starts_with("<a:solidFill>") {
        true => {
            let end = d[close..].find("</a:solidFill>").unwrap() + close + "</a:solidFill>".len();
            d.replace_range(close..end, green);
        }
        false => d.insert_str(close, green),
    }
    if !keep_descr {
        let a = d.find(" descr=\"gridcraft:latex:").unwrap();
        let b = d[a + 8..].find('"').unwrap() + a + 9;
        d.replace_range(a..b, "");
    }
    parts.insert(name, d.into_bytes());
    let s = shapes(&read_xlsx(&rezip(&parts)).unwrap().0);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].kind, ShapeKind::Equation);
    s[0].clone()
}

#[test]
fn a_coloured_run_in_gridcraft_s_own_equation_is_not_the_frames_ink() {
    // `b` and `+d` have no colour of their own: they take the frame's ink, not the green of the
    // first run, which would paint the whole equation green after reopening the file.
    let src = "{\\color{green}a+{\\color{black}b}+c}+d";
    assert_eq!(first_run_green(src, Color::Auto, true).line, Color::Auto);
    assert_eq!(first_run_green(src, Color::Rgb(0x1F4E79), true).line, Color::Rgb(0x1F4E79));
    // A source without a colour command keeps reading the run colour (files saved before the
    // paragraph carried the ink), and another writer's Office Math too.
    assert_eq!(first_run_green("a+b", Color::Auto, true).line, Color::Rgb(0x008000));
    assert_eq!(first_run_green("a+b", Color::Auto, false).line, Color::Rgb(0x008000));
}

#[test]
fn another_writer_s_paragraph_end_colour_is_not_the_frames_ink() {
    // Another writer's Office Math with a green first run and a blue paragraph end: the blue
    // `a:endParaRPr` is that writer's formatting, not GridCraft's saved ink, so the first run's
    // colour stays the frame's ink as before.
    let s = first_run_green("a+b", Color::Rgb(0x0000FF), false);
    assert_eq!(s.line, Color::Rgb(0x008000));
}

#[test]
fn an_equation_whose_office_math_was_rewritten_reads_its_first_run_as_the_frames_ink() {
    // GridCraft's description is still there, but another application changed the Office Math
    // (`b` became `c`), so the marker no longer matches and the equation is rebuilt from the
    // Office Math. The blue paragraph end GridCraft saved is not its ink any more: the green
    // first run stands in, and the next save writes that back instead of the stale blue.
    let wb = book(vec![equation(1, "B2", "a+b", Color::Rgb(0x0000FF))]);
    let mut parts = unzip(&write_xlsx(&wb).unwrap());
    let name = parts.keys().find(|k| k.starts_with("xl/drawings/drawing")).unwrap().clone();
    let mut d = drawing(&parts);
    assert!(d.contains(">a+b</m:t>"), "{d}");
    d = d.replacen(">a+b</m:t>", ">a+c</m:t>", 1);
    let at = d.find("<a:rPr lang=\"en-US\"").unwrap();
    let close = d[at..].find('>').unwrap() + at + 1;
    let green = "<a:solidFill><a:srgbClr val=\"008000\"/></a:solidFill>";
    match d[close..].starts_with("<a:solidFill>") {
        true => {
            let end = d[close..].find("</a:solidFill>").unwrap() + close + "</a:solidFill>".len();
            d.replace_range(close..end, green);
        }
        false => d.insert_str(close, green),
    }
    parts.insert(name, d.into_bytes());
    let s = shapes(&read_xlsx(&rezip(&parts)).unwrap().0);
    assert_eq!((s.len(), s[0].kind, s[0].text.as_str()), (1, ShapeKind::Equation, "a+c"), "rebuilt from the Office Math");
    assert_eq!(s[0].line, Color::Rgb(0x008000));
}

#[test]
fn a_coloured_equation_without_office_math_keeps_its_frame_ink() {
    // `\begin{CD}` is outside the Office Math subset, so the equation is saved as the plain-text
    // box alone, whose runs all carry the frame's ink; the colour command in the source does not
    // make that ink Automatic on reopening.
    let src = "{\\color{red}A} \\begin{CD} A @>f>> B \\end{CD}";
    for ink in [Color::Rgb(0x0000FF), Color::Auto] {
        let bytes = write_xlsx(&book(vec![equation(1, "B2", src, ink)])).unwrap();
        assert!(!drawing(&unzip(&bytes)).contains("<a14:m>"), "written without Office Math");
        let s = shapes(&read_xlsx(&bytes).unwrap().0);
        assert_eq!((s.len(), s[0].kind, s[0].text.as_str(), s[0].line), (1, ShapeKind::Equation, src, ink));
    }
}

#[test]
fn nested_colours_keep_the_frame_ink_through_save_and_reopen() {
    // The combined round trip: the uncoloured parts (`b`, `+d`) take the frame's ink, so saving
    // and reopening, twice, must leave that ink as it was rather than the source's green.
    let src = "{\\color{green}a+{\\color{black}b}+c}+d";
    for ink in [Color::Auto, Color::Rgb(0x1F4E79)] {
        let mut wb = book(vec![equation(1, "B2", src, ink)]);
        for _ in 0..2 {
            let bytes = write_xlsx(&wb).unwrap();
            assert!(drawing(&unzip(&bytes)).contains("<a14:m>"), "written as Office Math");
            wb = read_xlsx(&bytes).unwrap().0;
            let s = shapes(&wb);
            assert_eq!((s.len(), s[0].kind, s[0].text.as_str(), s[0].line), (1, ShapeKind::Equation, src, ink));
        }
    }
}

#[test]
fn a_workbook_saved_before_the_paragraph_carried_the_ink_keeps_its_explicit_frame_ink() {
    // The earlier writer dropped the source's colours, put the frame's ink on every Office Math
    // run and wrote no fill on the paragraph end: give every run the ink and strip that fill from
    // a saved equation to get the same bytes. The styled runs (`\\mathbf`, `\\text`) also carry
    // an `m:rPr` of Office Math style beside the `a:rPr`.
    let src = "{\\color{green}a+{\\color{black}\\mathbf{b}}+\\text{c}}+d";
    let wb = book(vec![equation(1, "B2", src, Color::Rgb(0x1F4E79))]);
    let mut parts = unzip(&write_xlsx(&wb).unwrap());
    let name = parts.keys().find(|k| k.starts_with("xl/drawings/drawing")).unwrap().clone();
    let d = drawing(&parts);
    assert!(d.contains("<m:rPr><m:sty"), "a styled run writes an Office Math run style: {d}");
    let at = d.find("<a:endParaRPr").unwrap();
    let open_end = d[at..].find('>').unwrap() + at + 1;
    let close = d[open_end..].find("</a:endParaRPr>").unwrap() + open_end;
    assert!(d[open_end..close].contains("1F4E79"), "the paragraph end carries the ink: {d}");
    let mut legacy = format!("{}{}", &d[..open_end], &d[close..]);
    let (m0, m1) = (legacy.find("<m:oMath>").unwrap(), legacy.find("</m:oMath>").unwrap());
    let mut math = legacy[m0..m1].to_string();
    let mut from = 0;
    while let Some(i) = math[from..].find("<a:srgbClr val=\"") {
        let v = from + i + "<a:srgbClr val=\"".len();
        math.replace_range(v..v + 6, "1F4E79");
        from = v + 6;
    }
    legacy.replace_range(m0..m1, &math);
    assert!(legacy.matches("1F4E79").count() > 1, "every run still carries the ink");
    parts.insert(name, legacy.into_bytes());
    let s = shapes(&read_xlsx(&rezip(&parts)).unwrap().0);
    assert_eq!((s.len(), s[0].kind, s[0].text.as_str(), s[0].line), (1, ShapeKind::Equation, src, Color::Rgb(0x1F4E79)));
}

#[test]
fn the_plain_text_stand_in_for_an_equation_is_drawn_at_a_normal_size() {
    // A source Office Math cannot hold is saved as the text box alone; a source it can hold has
    // the same box as its fallback. Neither takes the (large) size the equation is drawn at.
    let wb = book(vec![equation(1, "B2", "\\begin{CD} A @>f>> B \\end{CD}", Color::Auto), equation(2, "B8", "x^2", Color::Auto)]);
    let d = drawing(&unzip(&write_xlsx(&wb).unwrap()));
    let text_runs: Vec<&str> =
        d.match_indices("<a:r><a:rPr").map(|(i, _)| &d[i..i + d[i..].find("</a:rPr>").or_else(|| d[i..].find("/>")).unwrap()]).collect();
    assert_eq!(text_runs.len(), 2, "{d}");
    for r in text_runs {
        assert!(r.contains(" sz=\"1100\""), "{r}");
    }
    // The Office Math box keeps the size of the equation.
    assert!(!d.contains("<a:endParaRPr lang=\"en-US\" sz=\"1100\"/>"), "{d}");
}

#[test]
fn rejected_office_math_without_a_saved_source_keeps_visible_text() {
    let wb = book(vec![equation(1, "B2", "x^2", Color::Auto)]);
    let original = unzip(&write_xlsx(&wb).unwrap());
    let name = original.keys().find(|k| k.starts_with("xl/drawings/drawing")).unwrap().clone();
    let d = drawing(&original);
    let c0 = d.find("<mc:Choice").unwrap();
    let c1 = d.find("</mc:Choice>").unwrap();
    let choice = &d[c0..c1];
    let mut sp = choice[choice.find("<xdr:sp ").unwrap()..].to_string();
    while let Some(a) = sp.find(" descr=\"gridcraft:latex:") {
        let b = sp[a + 8..].find('"').unwrap() + a + 9;
        sp.replace_range(a..b, "");
    }
    let a0 = d.find("<mc:AlternateContent").unwrap();
    let a1 = d.find("</mc:AlternateContent>").unwrap() + "</mc:AlternateContent>".len();
    for (body, expected) in [
        ("<a:p><a14:m><m:oMath><m:r><m:t>x^2</m:t></m:r></m:oMath></a14:m></a:p>", "x^2"),
        (
            "<a:p><a:r><a:t>Solve: </a:t></a:r><a14:m><m:oMath><m:r><m:t>x^2</m:t></m:r></m:oMath></a14:m><a:r><a:t> please</a:t></a:r></a:p><a:p><a:r><a:t>next</a:t></a:r></a:p>",
            "Solve: x^2 please\nnext",
        ),
        ("<a:p><a14:m><m:oMath><m:unknown><m:r><m:t>λ^2</m:t></m:r></m:unknown></m:oMath></a14:m></a:p>", "λ^2"),
    ] {
        let mut shape = sp.clone();
        let start = shape.find("<xdr:txBody>").unwrap();
        let end = shape.find("</xdr:txBody>").unwrap() + "</xdr:txBody>".len();
        shape.replace_range(start..end, &format!("<xdr:txBody>{body}</xdr:txBody>"));
        let mut xml = d.clone();
        xml.replace_range(a0..a1, &shape);
        let mut parts = original.clone();
        parts.insert(name.clone(), xml.into_bytes());
        let back = shapes(&read_xlsx(&rezip(&parts)).unwrap().0);
        assert_eq!(back.len(), 1);
        assert_ne!(back[0].kind, ShapeKind::Equation);
        assert_eq!(back[0].text, expected);
        let again = shapes(&read_xlsx(&write_xlsx(&book(back)).unwrap()).unwrap().0);
        assert_eq!(again[0].text, expected);
    }
}
