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
    let bytes = read_regular(path, &name)?;
    from_bytes(&name, &bytes)
}

/// The bytes of the regular file at `path`, at most [`MAX_FILE`] of them. Anything else (a named
/// pipe would block the window until something writes to it, a device may never end) is refused,
/// and the read stops past the limit even for a file that grows after the check.
fn read_regular(path: &Path, name: &str) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let couldnt = |e: std::io::Error| format!("Couldn't read {name}: {e}");
    let too_large = |size: u64| format!("{name} is too large to attach ({} MB; the limit is {} MB).", size / (1024 * 1024), MAX_FILE / (1024 * 1024));
    let not_a_file = || format!("{name} can't be attached: it isn't a file.");
    let file = open(path, name)?;
    // What was opened, not only what the path named a moment before.
    let meta = file.metadata().map_err(couldnt)?;
    if !meta.is_file() {
        return Err(not_a_file());
    }
    if meta.len() > MAX_FILE as u64 {
        return Err(too_large(meta.len()));
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE as u64 + 1).read_to_end(&mut bytes).map_err(couldnt)?;
    if bytes.len() > MAX_FILE {
        return Err(too_large(bytes.len() as u64));
    }
    Ok(bytes)
}

/// Opens `path` to read. Under an agent's request it is opened through the agent folder it is in,
/// so the file checked is the file read even if the path is swapped for a link meanwhile; the
/// person's own files open as usual. Anything but a regular file is refused before it is opened.
#[cfg(not(target_arch = "wasm32"))]
fn open(path: &Path, name: &str) -> Result<std::fs::File, String> {
    let path = path.to_str().ok_or_else(|| format!("Couldn't read {name}: its path isn't valid text."))?;
    gridcraft_engine::file_access::open_read(path).map_err(|e| format!("Couldn't read {name} ({e})."))
}

#[cfg(target_arch = "wasm32")]
fn open(path: &Path, name: &str) -> Result<std::fs::File, String> {
    std::fs::File::open(path).map_err(|e| format!("Couldn't read {name}: {e}"))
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

/// Most cells read from one workbook: a few far-apart cells make a huge used range of blanks.
const MAX_CELLS: u64 = 1_000_000;

/// Every sheet's used range as tab-separated rows of the text each cell shows.
fn workbook_text(name: &str, bytes: &[u8]) -> Result<String, String> {
    let (wb, _warnings) = gridcraft_engine::io::open_bytes(name, bytes).map_err(|e| format!("Couldn't read {name}: {e}"))?;
    let mut out = String::new();
    let mut cells_left = MAX_CELLS;
    for sheet in &wb.sheets {
        out.push_str(&format!("## Sheet: {}\n", sheet.name));
        let Some(range) = sheet.used_range() else {
            out.push_str("(empty)\n\n");
            continue;
        };
        let width = u64::from(range.end.col - range.start.col) + 1;
        for row in range.start.row..=range.end.row {
            if cells_left < width {
                out.push_str("[… the rest of the workbook was left out: it has too many cells]\n");
                return Ok(out);
            }
            cells_left -= width;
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

    /// Two far-apart cells make a used range of hundreds of millions of blanks: reading stops at
    /// the cell budget and says so.
    #[test]
    fn a_sparse_workbook_is_read_within_the_cell_budget() {
        let mut csv = String::from("1\n");
        csv.push_str(&"\n".repeat(19_998));
        csv.push_str(&",".repeat(16_383));
        csv.push_str("2\n");
        let text = workbook_text("far.csv", csv.as_bytes()).unwrap_or_else(|e| panic!("{e}"));
        assert!(text.contains("too many cells"), "{}", text.len());
    }

    /// Only files are attached: a folder (like a pipe or a device) is refused before it is read.
    #[test]
    fn only_regular_files_are_read() {
        assert!(load(&std::env::temp_dir()).is_err());
    }

    /// Under an agent's request, a link in the agent folder to a file outside it isn't attached.
    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_agent_folder_is_not_attached() {
        use gridcraft_engine::file_access::{AutomationRoots, confine};
        let base = std::env::temp_dir().join(format!("gridcraft-attach-link-{}", std::process::id()));
        let folder = base.join("agents");
        std::fs::create_dir_all(&folder).expect("a temporary folder");
        let outside = base.join("secret.txt");
        std::fs::write(&outside, "secret").expect("written");
        std::fs::write(folder.join("notes.txt"), "notes").expect("written");
        let link = folder.join("link.txt");
        std::os::unix::fs::symlink(&outside, &link).expect("a link");
        let roots = AutomationRoots::new(Some(&folder), Some(&folder)).ok().flatten().expect("roots");
        let inside = confine(Some(&roots), || load(&folder.join("notes.txt")));
        let through_link = confine(Some(&roots), || load(&link));
        let _ = std::fs::remove_dir_all(&base);
        assert!(inside.is_ok(), "{:?}", inside.err());
        assert!(through_link.is_err());
    }
}
