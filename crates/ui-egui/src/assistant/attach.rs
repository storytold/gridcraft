//! Files attached to a message: pictures and PDFs go to the model as they are; spreadsheets are
//! read with GridCraft's own importer and go as tables; other text files go as text.

use std::path::Path;

use gridcraft_engine::core::CellRef;
use serde_json::{Value as Json, json};

/// Largest picture the model takes.
const MAX_IMAGE: usize = 5 * 1024 * 1024;
/// Largest PDF.
const MAX_PDF: usize = 20 * 1024 * 1024;
/// Largest file read for its text or as a workbook.
const MAX_FILE: usize = 30 * 1024 * 1024;
/// Most characters of text one attachment adds to the message.
const MAX_TEXT: usize = 200_000;

/// What the file is, as the model gets it.
#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Image { media_type: &'static str, data: String },
    Pdf { data: String },
    Text(String),
}

/// One file attached to the next message.
#[derive(Clone, Debug, PartialEq)]
pub struct Attachment {
    pub name: String,
    kind: Kind,
}

impl Attachment {
    /// The content block that carries the file in a user message.
    pub fn block(&self) -> Json {
        match &self.kind {
            Kind::Image { media_type, data } => json!({"type": "image", "source": {"type": "base64", "media_type": media_type, "data": data}}),
            Kind::Pdf { data } => {
                json!({"type": "document", "source": {"type": "base64", "media_type": "application/pdf", "data": data}, "title": self.name})
            }
            Kind::Text(text) => json!({"type": "text", "text": format!("<attachment name=\"{}\">\n{text}\n</attachment>", self.name)}),
        }
    }
}

/// Reads a file to attach, or says why it can't be attached.
pub fn load(path: &Path) -> Result<Attachment, String> {
    let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
    let size = std::fs::metadata(path).map_err(|e| format!("Couldn't read {name}: {e}"))?.len();
    if size > MAX_FILE as u64 {
        return Err(format!("{name} is too large to attach ({} MB; the limit is {} MB).", size / (1024 * 1024), MAX_FILE / (1024 * 1024)));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("Couldn't read {name}: {e}"))?;
    from_bytes(&name, &bytes)
}

/// [`load`], from the file's name and bytes.
pub fn from_bytes(name: &str, bytes: &[u8]) -> Result<Attachment, String> {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let kind = match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" => {
            if bytes.len() > MAX_IMAGE {
                return Err(format!("{name} is too large: pictures can be up to {} MB.", MAX_IMAGE / (1024 * 1024)));
            }
            let media_type = match ext.as_str() {
                "png" => "image/png",
                "gif" => "image/gif",
                "webp" => "image/webp",
                _ => "image/jpeg",
            };
            Kind::Image { media_type, data: base64(bytes) }
        }
        "pdf" => {
            if bytes.len() > MAX_PDF {
                return Err(format!("{name} is too large: PDFs can be up to {} MB.", MAX_PDF / (1024 * 1024)));
            }
            Kind::Pdf { data: base64(bytes) }
        }
        "xlsx" | "xlsm" | "xltx" | "xltm" | "xls" | "xlsb" | "ods" => Kind::Text(workbook_text(name, bytes)?),
        _ => match std::str::from_utf8(bytes) {
            Ok(text) => Kind::Text(cut(text.to_string())),
            Err(_) => return Err(format!("{name} can't be attached: attach pictures, PDFs, spreadsheets or text files.")),
        },
    };
    Ok(Attachment { name: name.to_string(), kind })
}

/// Every sheet's used range as tab-separated rows of the text each cell shows.
fn workbook_text(name: &str, bytes: &[u8]) -> Result<String, String> {
    let (wb, _warnings) = gridcraft_engine::io::open_bytes(name, bytes).map_err(|e| format!("Couldn't read {name}: {e}"))?;
    let mut out = String::new();
    for sheet in &wb.sheets {
        out.push_str(&format!("## Sheet: {}\n", sheet.name));
        let Some(range) = sheet.used_range() else {
            out.push_str("(empty)\n\n");
            continue;
        };
        for row in range.start.row..=range.end.row {
            let cells: Vec<String> = (range.start.col..=range.end.col)
                .map(|col| gridcraft_engine::display::cell_text(&wb, sheet, CellRef::new(row, col)).replace(['\t', '\n'], " "))
                .collect();
            out.push_str(cells.join("\t").trim_end());
            out.push('\n');
            if out.len() > MAX_TEXT {
                return Ok(cut(out));
            }
        }
        out.push('\n');
    }
    Ok(out)
}

/// Text cut to [`MAX_TEXT`], with a note when it was cut.
fn cut(mut text: String) -> String {
    if text.len() > MAX_TEXT {
        let mut end = MAX_TEXT;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str("\n[… the rest of the file was left out: it is too long]");
    }
    text
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], chunk.get(1).copied().unwrap_or(0), chunk.get(2).copied().unwrap_or(0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn files_become_the_right_blocks() {
        let png = from_bytes("chart.PNG", &[1, 2, 3]).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(png.block()["source"]["media_type"], "image/png");
        let pdf = from_bytes("report.pdf", b"%PDF-1.4").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(pdf.block()["type"], "document");
        let csv = from_bytes("data.csv", b"a,b\n1,2\n").unwrap_or_else(|e| panic!("{e}"));
        assert!(csv.block()["text"].as_str().unwrap_or("").contains("a,b\n1,2"));
        assert!(from_bytes("tool.exe", &[0xff, 0xfe, 0x00, 0x9f]).is_err());
    }

    #[test]
    fn a_workbook_is_read_as_tables() {
        let att = from_bytes("data.csv", b"Name,Qty\nApples,3\n").unwrap_or_else(|e| panic!("{e}"));
        assert!(matches!(att.kind, Kind::Text(_)));
        let text = workbook_text("data.csv", b"Name,Qty\nApples,3\n").unwrap_or_else(|e| panic!("{e}"));
        assert!(text.contains("Name\tQty"), "{text}");
        assert!(text.contains("Apples\t3"), "{text}");
    }
}
