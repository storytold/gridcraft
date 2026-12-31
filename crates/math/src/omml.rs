//! LaTeX to OMML, the open Office Math Markup of ECMA-376 Part 1 §22.1, through craft-math's
//! checked LaTeX reader and its DrawingML run writer. GridCraft adds its own policy: the source
//! must pass the RaTeX check the sheet draws with, runs without a colour of their own take the
//! shape's ink, and runs take the shape's size. Anything craft-math can't carry is an error, and
//! the caller saves the equation as text only.

use craft_math::Rgb;
use craft_math::math::{MAX_MATRIX_COLS, MAX_MATRIX_ROWS, MNode};
use craft_math::math_latex::parse_latex_checked;
use craft_math::math_tree::{child, child_count, each_run_mut};
use craft_math::omml::write_omath_drawingml;

use crate::MathError;

/// The run size when the caller's size is not a number, as a new text box's.
const DEFAULT_SIZE_PT: f32 = 11.0;

/// Stands for a group brace inside a text argument while craft-math reads the source: its reader
/// keeps the braces of `\text{a{b}c}` as characters, which Office would show. A noncharacter, and
/// a literal one in the source is refused below: the post-parse `retain` that drops these
/// markers would drop an original too, and the source must be saved as text instead.
const GROUP_MARK: char = '\u{FDD0}';

/// The commands whose argument craft-math reads as text.
const TEXT_ARGUMENTS: &[&str] = &["text", "textrm", "mbox", "hbox", "textnormal", "textbf", "textit", "emph", "textsf", "operatorname", "tag"];

/// `latex` as an `<m:oMath>` element (prefix `m` for the OMML namespace and `a` for DrawingML,
/// declared by the caller), with runs at `size_pt` points in the `ink` colour (none: the
/// paragraph's own). An explicit colour in the source wins over the ink, black included. Only
/// runs carry a colour: fraction bars, radical signs and brackets take the paragraph's.
pub fn to_omml(latex: &str, size_pt: f32, ink: Option<[u8; 3]>) -> Result<String, MathError> {
    // What the sheet can't draw is not saved as an equation either.
    // The pinned reader enters one root sequence and an atom and a sequence per
    // group. Beyond its limit it silently drops the rest, so keep the source as text.
    let max_groups = (craft_math::math::MAX_DEPTH - 1) / 2;
    crate::check_caps_at_depth(latex, crate::MAX_DEPTH.min(max_groups))?;
    if latex.contains(GROUP_MARK) {
        return Err(MathError::new("A noncharacter can't be saved as an Office equation.", None));
    }
    crate::guarded(|| {
        crate::parse(latex)?;
        let marked = mark_text_groups(latex)?;
        let mut nodes = parse_latex_checked(&marked).map_err(|what| MathError::new(format!("{what} can't be saved as an Office equation."), None))?;
        if !fits_drawingml_matrices(&nodes) {
            return Err(MathError::new(
                format!("An Office Math matrix can have at most {MAX_MATRIX_COLS} columns and {MAX_MATRIX_ROWS} rows."),
                None,
            ));
        }
        each_run_mut(&mut nodes, &mut |run| {
            run.text.retain(|c| c != GROUP_MARK);
            if let Some([r, g, b]) = ink {
                run.color.get_or_insert(Rgb(r, g, b));
            }
        });
        let size_pt = if size_pt.is_finite() { size_pt } else { DEFAULT_SIZE_PT };
        Ok(write_omath_drawingml(&nodes, size_pt))
    })
}

/// `latex` with the group braces inside text arguments turned into [`GROUP_MARK`]. A `$` there
/// starts math, which craft-math would keep as a character, so it is an error.
fn mark_text_groups(latex: &str) -> Result<String, MathError> {
    let mut out = String::with_capacity(latex.len());
    let mut chars = latex.chars().peekable();
    // A text command was just read, so a `{` next opens its argument.
    let mut text_next = false;
    // The groups open inside the text argument being read.
    let mut inner: Option<usize> = None;
    while let Some(c) = chars.next() {
        match c {
            // A comment ends with its line; its braces open nothing.
            '%' => {
                out.push(c);
                while let Some(n) = chars.next_if(|n| !matches!(n, '\r' | '\n')) {
                    out.push(n);
                }
                continue;
            }
            '\\' => {
                out.push(c);
                let mut word = String::new();
                while let Some(n) = chars.next_if(char::is_ascii_alphabetic) {
                    word.push(n);
                }
                // An escaped character (`\{`, `\$`, `\%`) is itself, not a group.
                if word.is_empty() {
                    out.extend(chars.next());
                }
                out.push_str(&word);
                if matches!(word.as_str(), "operatorname" | "tag") {
                    // The star may stand after white space.
                    while let Some(space) = chars.next_if(|c| matches!(c, ' ' | '\t' | '\r' | '\n')) {
                        out.push(space);
                    }
                    if chars.next_if_eq(&'*').is_some() {
                        out.push('*');
                    }
                }
                text_next = inner.is_none() && TEXT_ARGUMENTS.contains(&word.as_str());
                continue;
            }
            '{' => match inner {
                Some(n) => {
                    inner = Some(n + 1);
                    out.push(GROUP_MARK);
                }
                None => {
                    inner = text_next.then_some(0);
                    out.push(c);
                }
            },
            '}' => match inner {
                Some(n) if n > 0 => {
                    inner = Some(n - 1);
                    out.push(GROUP_MARK);
                }
                _ => {
                    inner = None;
                    out.push(c);
                }
            },
            '$' if inner.is_some() => return Err(MathError::new("Math inside text can't be saved as an Office equation.", None)),
            // White space between a command and its `{` doesn't end the wait.
            ' ' | '\t' | '\r' | '\n' => {
                out.push(c);
                continue;
            }
            _ => out.push(c),
        }
        text_next = false;
    }
    Ok(out)
}

// Let the XLSX caller save the source as text when the shared writer would clip a matrix.
fn fits_drawingml_matrices(nodes: &[MNode]) -> bool {
    nodes.iter().all(|node| match node {
        MNode::Matrix { rows, .. } => {
            rows.len() <= MAX_MATRIX_ROWS
                && rows.iter().all(|row| row.len() <= MAX_MATRIX_COLS && row.iter().all(|cell| fits_drawingml_matrices(cell)))
        }
        _ => (0..child_count(node)).filter_map(|index| child(node, index)).all(|arg| fits_drawingml_matrices(arg)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn om(s: &str) -> String {
        to_omml(s, 11.0, None).unwrap()
    }

    #[test]
    fn a_group_at_the_reader_cutoff_falls_back_instead_of_losing_the_suffix() {
        let nested = |n: usize| format!("{}x{}+y", "{".repeat(n), "}".repeat(n));
        assert!(om(&nested(31)).contains("x+y"));
        let source = nested(32);
        assert!(crate::check(&source).is_ok());
        assert!(to_omml(&source, 11.0, None).is_err());
    }

    #[test]
    fn groups_inside_text_show_no_braces_and_math_inside_text_falls_back() {
        for (source, text) in [
            (r"\text{a{b{}}c}", ">abc</m:t>"),
            (r"\operatorname{d{e}}", ">de</m:t>"),
            (r"\operatorname *{g{h}}", ">gh</m:t>"),
            (r"\text{\{f\}}", ">{f}</m:t>"),
        ] {
            let o = om(source);
            assert!(o.contains(text), "{source}: {o}");
        }
        let e = to_omml(r"\text{if $x>0$}", 11.0, None).unwrap_err();
        assert!(e.message.contains("inside text"), "{e:?}");
    }

    #[test]
    fn a_literal_group_mark_in_the_source_falls_back_instead_of_being_dropped() {
        // The post-parse retain drops every GROUP_MARK, generated or original, so a literal
        // noncharacter in pasted source must refuse the equation and keep the source as text.
        let e = to_omml("\\text{a\u{FDD0}b}", 11.0, None).unwrap_err();
        assert!(e.message.contains("noncharacter"), "{e:?}");
        assert!(to_omml("x+\u{FDD0}", 11.0, None).is_err());
    }

    #[test]
    fn runs_take_the_ink_and_an_explicit_colour_wins() {
        let ink = Some([0x1F, 0x4E, 0x79]);
        let o = to_omml("x+\\frac{1}{2}", 11.0, ink).unwrap();
        assert_eq!(o.matches("val=\"1F4E79\"").count(), o.matches("<m:t").count(), "every run carries the ink: {o}");
        assert!(!om("x+1").contains("<a:solidFill>"), "no ink: the paragraph's colour applies");

        // An explicit black stays black on a white ink, and covers only its own run.
        let o = to_omml("{\\color{black}x}y", 11.0, Some([0xFF, 0xFF, 0xFF])).unwrap();
        assert!(o.find("000000").is_some_and(|b| o.find("FFFFFF").is_some_and(|w| b < w)), "{o}");

        // The inner colour wins and the outer one returns after the group, over the ink too.
        let o = to_omml("\\color{red}a{\\color{blue}b}c", 11.0, ink).unwrap();
        let (r1, b, r2) = (o.find("FF0000"), o.find("0000FF"), o.rfind("FF0000"));
        assert!(r1 < b && b < r2, "{o}");
        assert!(!o.contains("val=\"1F4E79\""), "{o}");
    }

    #[test]
    fn runs_take_the_size_and_a_size_that_is_not_a_number_falls_back() {
        let size = |pt: f32| {
            let o = to_omml("x", pt, None).unwrap();
            o.split("sz=\"").nth(1).and_then(|r| r.split('"').next()).and_then(|v| v.parse::<u32>().ok())
        };
        assert!(size(24.0) > size(11.0), "a bigger shape writes bigger runs");
        assert_eq!(size(f32::NAN), size(DEFAULT_SIZE_PT));
    }

    #[test]
    fn a_matrix_that_office_math_would_clip_falls_back_to_text() {
        let nested_matrix = |columns| {
            let row = vec!["x"; columns - 1].join("&");
            format!(r"\frac{{1}}{{\begin{{pmatrix}}{row}&999\end{{pmatrix}}}}")
        };

        let xml = om(&nested_matrix(MAX_MATRIX_COLS));
        assert!(xml.contains(">999</m:t>"), "the last column survives: {xml}");
        let err = to_omml(&nested_matrix(MAX_MATRIX_COLS + 1), 11.0, None).unwrap_err();
        assert!(err.message.contains("Office Math matrix"), "{err:?}");
    }

    #[test]
    fn what_cannot_be_carried_is_an_error_for_the_text_fallback() {
        for (s, what) in [
            ("\\large x", "text size"),
            ("\\frac{\\tiny a}{b}", "text size"),
            ("\\scriptstyle x", "script style"),
            ("\\href{https://example.org}{x}", "link"),
            ("\\color{nocolour}x", "colour"),
            ("\\color{transparent}x", "translucent colour"),
            ("\\textcolor{#ff000080}{x}", "translucent colour"),
            ("\\begin{CD} A @>>> B \\end{CD}", "CD"),
        ] {
            let e = to_omml(s, 11.0, None).unwrap_err();
            assert!(e.message.contains(what), "{s}: {e:?}");
        }
        // What RaTeX refuses is refused before craft-math reads it.
        assert!(to_omml("\\frac{1}{", 11.0, None).is_err());
        assert!(to_omml(&"x".repeat(crate::MAX_SOURCE_BYTES + 1), 11.0, None).is_err());
        // Styles the sheet draws are kept: boxed text is ordinary text, a poor man's bold is bold.
        assert!(om("\\hbox{ab}").contains("<m:nor/>"));
        assert!(om("\\pmb{x}").contains("<m:sty m:val=\"b\"/>"));
        assert!(to_omml("\\displaystyle x", 11.0, None).is_ok());
    }
    #[test]
    fn only_a_trailing_empty_row_is_dropped() {
        // RaTeX drops the empty last row a trailing `\\` leaves (its `environments.rs`), and craft-math follows the same rule, so a blank row in the middle, written as `\\ \\` or
        // as `{}`, reaches Office as the sheet shows it. A RaTeX release that stopped dropping the
        // trailing row would show up here as a third row.
        assert_eq!(om("\\begin{matrix} a \\\\ b \\\\ \\end{matrix}").matches("<m:mr>").count(), 2);
        let cases = om("\\begin{cases} x \\\\ \\\\ y \\end{cases}");
        let rows = cases.split_once("<m:eqArr>").unwrap().1.split_once("</m:eqArr>").unwrap().0;
        assert_eq!(rows.matches("<m:e>").count() + rows.matches("<m:e/>").count(), 3);
        assert_eq!(om("\\begin{matrix} a \\\\ {} \\\\ b \\end{matrix}").matches("<m:mr>").count(), 3);
        assert_eq!(om("\\begin{matrix} \\\\ \\end{matrix}").matches("<m:mr>").count(), 1, "one blank row is still a row");
    }

    #[test]
    fn every_gallery_example_converts() {
        for s in [
            "x = \\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}",
            "a^2 + b^2 = c^2",
            "(x + a)^n = \\sum_{k=0}^{n} \\binom{n}{k} x^k a^{n-k}",
            "A = \\pi r^2",
            "e^{i\\pi} + 1 = 0",
            "\\begin{pmatrix} a & b \\\\ c & d \\end{pmatrix}",
            "f(x) = \\begin{cases} x & x \\ge 0 \\\\ -x & x < 0 \\end{cases}",
        ] {
            assert!(to_omml(s, 11.0, None).is_ok(), "{s}: {:?}", to_omml(s, 11.0, None));
        }
    }
}
