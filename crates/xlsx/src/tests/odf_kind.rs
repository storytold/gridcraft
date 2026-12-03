//! A document or a presentation with a spreadsheet's extension is refused by what it is, not as an unknown package (OpenDocument 1.3
//! Part 3 §3.3: the `mimetype` entry).

use super::make_zip;
use crate::read_xlsx;

fn refusal(mimetype: &str) -> String {
    let bytes = make_zip(&[("mimetype", mimetype.as_bytes()), ("content.xml", b"<office:document-content/>")]);
    match read_xlsx(&bytes) {
        Ok(_) => panic!("an OpenDocument file was read as a workbook"),
        Err(e) => e.to_string(),
    }
}

#[test]
fn a_text_document_and_a_presentation_are_named_for_what_they_are() {
    let text = refusal("application/vnd.oasis.opendocument.text");
    let slides = refusal("application/vnd.oasis.opendocument.presentation");
    assert!(text.contains("text document") && !text.contains("presentation"), "{text}");
    assert!(slides.contains("presentation") && !slides.contains("text document"), "{slides}");
    assert!(!refusal("application/octet-stream").contains("text document"), "an unknown kind keeps the general message");
}
