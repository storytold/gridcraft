//! Reader/writer for the Spreadsheet Data Model container (`xl/model/item.data`).
//!
//! Excel stores a Power Pivot model as an Analysis Services backup stream in
//! `xl/model/item.data`. The container is page aligned (4096 bytes) and has three sections:
//!
//! 1. a fixed one-page header: a UTF-16LE byte order mark, the
//!    `STREAM_STORAGE_SIGNATURE_)!@#$%^&*(` signature, then a `<BackupLog>` XML document padded
//!    with zeros;
//! 2. the files section, beginning with the UTF-16LE BOM and the `<Partitions>` document, then
//!    every file. Each file is followed by a four-byte CRC-32 trailer. Files other than the
//!    partitions document and the backup log are stored as a sequence of *xpress8* chunks:
//!    `u16 uncompressed_len`, `u16 compressed_len`, then the body. When the two lengths are equal
//!    the body is stored verbatim; otherwise it is a raw MS-XCA plain LZ77 (XPRESS) stream. A
//!    chunk is at most 4096 uncompressed bytes in the files Excel writes;
//! 3. the virtual directory: a UTF-16LE `<VirtualDirectory>` document (no BOM) listing each
//!    file's opaque storage path, stored size and offset, padded to the next page.
//!
//! Measure definitions are not separate files: the cube's `MdxScript` file stores them in the
//! `-- PowerPivot measures command --` command text as
//!
//! ```text
//! CREATE MEASURE 'Sales'[Total Sales]=SUM(Sales[Amount])
//! ;
//! ```
//!
//! The terminator goes on its own line: a formula may end in a `//` line comment, and sharing
//! the line would put the `;` inside it. The sibling `<CalculationProperties>` element stores the
//! display format. This module
//! reads those definitions and rewrites the script while preserving every other file's stored
//! bytes, the backup log's manifests and the virtual directory's bookkeeping.
//!
//! The codec is the plain LZ77 variant of `[MS-XCA]` section 2.3/2.4, not the LZ77+Huffman
//! variant. `write_measures` stores the rewritten script as verbatim (uncompressed) xpress8
//! chunks, which the format permits; every untouched file keeps its original bytes and CRC.

use std::borrow::Cow;

use quick_xml::escape::unescape;
use quick_xml::events::{BytesDecl, BytesEnd, BytesPI, BytesStart, BytesText, Event};
use quick_xml::{Reader, Writer, XmlVersion};
use serde::{Deserialize, Serialize};

mod model_data;
mod model_io;
mod vertipaq;
pub mod xpress8;

pub use model_data::{ModelColumnData, ModelData, ModelRelationship, ModelTableData, RelationshipMultiplicity};
pub use model_io::{ModelColumnMetrics, column_metrics, read_model, stored_contents, write_model};

/// Page size of the Spreadsheet Data Model container.
pub const PAGE_SIZE: usize = 4096;

/// Signature stored after the header BOM.
const SIGNATURE: &str = "STREAM_STORAGE_SIGNATURE_)!@#$%^&*(";

/// Maximum container size accepted by the parser (512 MiB).
pub const MAX_CONTAINER_BYTES: usize = 512 * 1024 * 1024;
/// Maximum virtual-directory XML size accepted (16 MiB).
const MAX_VDIR_BYTES: usize = 16 * 1024 * 1024;
/// Maximum number of files listed by the virtual directory.
const MAX_FILES: usize = 100_000;
/// Maximum size of one decompressed embedded file (256 MiB).
const MAX_FILE_CONTENT: usize = 256 * 1024 * 1024;
/// Maximum XML element nesting accepted in the container's metadata.
const MAX_XML_DEPTH: usize = 256;
/// Number of uncompressed bytes per chunk when writing.
const WRITE_CHUNK: usize = PAGE_SIZE;

/// A measure definition read from a Power Pivot model.
///
/// `table` is the measure's home table, `name` the measure name, `formula` the DAX expression
/// and `format` the Excel number-format string (`""` for General). The format is authoritative on
/// write: `""` resets a stored measure to General rather than leaving its old format in place.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelMeasure {
    pub table: String,
    pub name: String,
    pub formula: String,
    #[serde(default)]
    pub format: String,
}

/// Errors returned by the model-file reader/writer.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ModelFileError {
    /// The input is not a Spreadsheet Data Model stream.
    #[error("not a Spreadsheet Data Model stream: {0}")]
    Format(String),
    /// The container is structurally corrupt.
    #[error("corrupt model file: {0}")]
    Corrupt(String),
    /// A compressed file cannot be decoded.
    #[error("invalid Xpress data: {0}")]
    Compression(String),
    /// The model has no MdxScript file to hold measures.
    #[error("model contains no MdxScript file")]
    NoMeasureScript,
    /// A measure has an empty name, table or formula.
    #[error("invalid measure: {0}")]
    InvalidMeasure(String),
    /// The requested output would exceed the configured limits.
    #[error("model file exceeds the supported size limit")]
    TooLarge,
    /// The model contains a construct this reader or writer does not implement.
    #[error("unsupported model construct: {0}")]
    Unsupported(String),
    /// The caller's model cannot be written into this container.
    #[error("invalid model: {0}")]
    InvalidModel(String),
}

type Result<T, E = ModelFileError> = std::result::Result<T, E>;

// ---------------------------------------------------------------------------------------------
// CRC-32
// ---------------------------------------------------------------------------------------------

/// Builds the CRC table for the non-reflected CRC-32 described by [MS-XLDM] section 2.1.2.2.1.1.
const fn crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut value = (i as u32) << 24;
        let mut bit = 0;
        while bit < 8 {
            value = if value & 0x8000_0000 != 0 { (value << 1) ^ 0x04C1_1DB7 } else { value << 1 };
            bit += 1;
        }
        table[i] = value;
        i += 1;
    }
    table
}

static CRC_TABLE: [u32; 256] = crc_table();

/// CRC-32 used by the container's file-end markers: poly `0x04C11DB7`, init `0xFFFFFFFF`,
/// final XOR `0xFFFFFFFF`, computed over the stored bytes of the file.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        let index = ((crc >> 24) as u8 ^ byte) as usize;
        crc = (crc << 8) ^ CRC_TABLE.get(index).copied().unwrap_or(0);
    }
    crc ^ 0xFFFF_FFFF
}

// ---------------------------------------------------------------------------------------------
// Plain XPRESS (MS-XCA LZ77) decoder
// ---------------------------------------------------------------------------------------------

fn read_u16(input: &[u8], pos: &mut usize) -> Result<u16> {
    let end = pos.checked_add(2).ok_or_else(|| ModelFileError::Compression("offset overflow".into()))?;
    let bytes = input.get(*pos..end).ok_or_else(|| ModelFileError::Compression("truncated stream".into()))?;
    *pos = end;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

/// Decodes one raw MS-XCA plain LZ77 buffer into exactly `expected` bytes.
///
/// This is the `COMPRESSION_FORMAT_XPRESS` (3) variant: 32-bit flag words, most significant bit
/// first, a literal byte for a zero flag and a two-byte match token for a one flag. Every read
/// and copy is bounds checked and the output length is bounded by the caller.
fn xpress_decompress(input: &[u8], expected: usize) -> Result<Vec<u8>> {
    if expected > MAX_FILE_CONTENT {
        return Err(ModelFileError::TooLarge);
    }
    xpress8::decompress(input, expected).map_err(ModelFileError::Compression)
}

// ---------------------------------------------------------------------------------------------
// UTF-16 and XML helpers
// ---------------------------------------------------------------------------------------------

fn decode_utf16(bytes: &[u8], strip_bom: bool) -> Result<String> {
    if !bytes.len().is_multiple_of(2) {
        return Err(ModelFileError::Corrupt("odd UTF-16 byte length".into()));
    }
    let mut units = Vec::with_capacity(bytes.len() / 2);
    let mut index = 0usize;
    while index + 1 < bytes.len() {
        units.push(u16::from_le_bytes([bytes[index], bytes[index + 1]]));
        index += 2;
    }
    let mut start = 0usize;
    if strip_bom && units.first() == Some(&0xFEFF) {
        start = 1;
    }
    String::from_utf16(&units[start..]).map_err(|_| ModelFileError::Corrupt("invalid UTF-16 text".into()))
}

fn encode_utf16(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len().saturating_mul(2));
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

/// The `StoragePath` text of one `<BackupFile>` entry, XML-decoded and trimmed the way
/// [`parse_xml`] leaves node text for [`Self::script_from_log`]: named entities
/// (`&amp;`), decimal (`&#83;`) and hexadecimal (`&#x53;`) references resolve, and anything
/// else (an unknown entity, a literal `&`) stays verbatim.
fn decode_storage_path(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(hash) = rest.find('&') {
        out.push_str(rest.get(..hash).unwrap_or(""));
        let after = rest.get(hash + 1..).unwrap_or("");
        let Some(semi) = after.find(';') else {
            out.push_str(rest.get(hash..).unwrap_or(""));
            break;
        };
        let entity = after.get(..semi).unwrap_or("");
        if let Some(decoded) = decode_storage_entity(entity) {
            out.push_str(&decoded);
        } else {
            out.push_str(rest.get(hash..hash + 1 + semi + 1).unwrap_or(""));
        }
        rest = after.get(semi + 1..).unwrap_or("");
    }
    out.push_str(rest);
    out.trim().to_string()
}

/// One XML entity body (the text between `&` and `;`): `amp`, `&#83;`, `&#x53;` and the other
/// predefined entities. Surrogates and out-of-range code points do not decode — the raw text is
/// kept so the comparison simply misses, exactly as a damaged log entry should.
fn decode_storage_entity(entity: &str) -> Option<String> {
    if let Some(named) = quick_xml::escape::resolve_predefined_entity(entity) {
        return Some(named.to_string());
    }
    let rest = entity.strip_prefix('#')?;
    let (digits, radix) = match rest.strip_prefix('x').or_else(|| rest.strip_prefix('X')) {
        Some(hex) => (hex, 16),
        None => (rest, 10),
    };
    if digits.is_empty() || digits.len() > 7 {
        return None;
    }
    let code = u32::from_str_radix(digits, radix).ok()?;
    char::from_u32(code).map(|c| c.to_string())
}

/// Returns the text of the first `<tag>` element in `xml` (no attributes are expected).
fn tag_text<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)?.checked_add(open.len())?;
    let end = xml.get(start..)?.find(&close)?.checked_add(start)?;
    xml.get(start..end)
}

fn tag_text_required(xml: &str, tag: &str) -> Result<String> {
    tag_text(xml, tag).map(|value| value.trim().to_string()).ok_or_else(|| ModelFileError::Corrupt(format!("missing <{tag}> in model metadata")))
}

fn parse_usize_tag(xml: &str, tag: &str) -> Result<usize> {
    let value = tag_text_required(xml, tag)?;
    value.parse::<usize>().map_err(|_| ModelFileError::Corrupt(format!("invalid <{tag}> value")))
}

fn parse_bool_tag(xml: &str, tag: &str) -> Result<bool> {
    let value = tag_text_required(xml, tag)?;
    match value.as_str() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        _ => Err(ModelFileError::Corrupt(format!("invalid <{tag}> boolean"))),
    }
}

/// Replaces the text of one element, preserving the tag itself.
fn replace_tag_text(xml: &str, tag: &str, value: &str) -> Result<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open).ok_or_else(|| ModelFileError::Corrupt(format!("missing <{tag}>")))?;
    let content_start = start.checked_add(open.len()).ok_or_else(|| ModelFileError::Corrupt("offset overflow".into()))?;
    let content_end = xml
        .get(content_start..)
        .and_then(|rest| rest.find(&close))
        .and_then(|relative| content_start.checked_add(relative))
        .ok_or_else(|| ModelFileError::Corrupt(format!("missing </{tag}>")))?;
    let mut out = String::with_capacity(xml.len().saturating_add(value.len()));
    out.push_str(xml.get(..content_start).ok_or_else(|| ModelFileError::Corrupt("slice".into()))?);
    out.push_str(value);
    out.push_str(xml.get(content_end..).ok_or_else(|| ModelFileError::Corrupt("slice".into()))?);
    Ok(out)
}

fn esc(text: &str) -> String {
    quick_xml::escape::escape(text).into_owned()
}

// ---------------------------------------------------------------------------------------------
// Minimal XML tree used for the virtual directory, the backup log and the MdxScript document
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
struct XmlNode {
    name: String,
    attrs: Vec<(String, String)>,
    text: String,
    children: Vec<XmlNode>,
    /// What the node is. Anything but an element has an empty name, so no lookup by element name
    /// ever selects it, and keeps its markup's raw content in `text`.
    markup: Markup,
}

/// The kind of an [`XmlNode`]: an element, or markup that is not one but must survive a rewrite.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Markup {
    #[default]
    Element,
    /// `<!--text-->`.
    Comment,
    /// `<?text?>`.
    Instruction,
    /// `<?xml text?>`; `attrs` holds its `version`, `encoding` and `standalone`.
    Declaration,
    /// `<!DOCTYPE text>`.
    Doctype,
}

/// A parsed XML document: the root element with the comments, processing instructions and
/// declaration around it, so a rewrite keeps them.
#[derive(Clone, Debug, Default)]
struct XmlDocument {
    before: Vec<XmlNode>,
    root: XmlNode,
    after: Vec<XmlNode>,
}

impl XmlNode {
    fn local_name(&self) -> &str {
        local_name(&self.name)
    }

    fn child(&self, name: &str) -> Option<&XmlNode> {
        self.children.iter().find(|child| child.local_name() == name)
    }

    fn child_mut(&mut self, name: &str) -> Option<&mut XmlNode> {
        self.children.iter_mut().find(|child| child.local_name() == name)
    }

    fn find_descendant(&self, name: &str) -> Option<&XmlNode> {
        if self.local_name() == name {
            return Some(self);
        }
        self.children.iter().find_map(|child| child.find_descendant(name))
    }

    fn find_descendant_mut(&mut self, name: &str) -> Option<&mut XmlNode> {
        if self.local_name() == name {
            return Some(self);
        }
        self.children.iter_mut().find_map(|child| child.find_descendant_mut(name))
    }
}

fn local_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn xml_error(error: impl std::fmt::Display) -> ModelFileError {
    ModelFileError::Corrupt(format!("XML parse error: {error}"))
}

fn parse_xml(xml: &str) -> Result<XmlNode> {
    parse_document(xml).map(|document| document.root)
}

/// Parses `xml` keeping its comments, processing instructions, declaration and doctype, inside the
/// root element and around it, so [`serialize_document`] writes them back.
fn parse_document(xml: &str) -> Result<XmlDocument> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut root: Option<XmlNode> = None;
    let mut before = Vec::new();
    let mut after = Vec::new();
    let mut markup = |stack: &mut Vec<XmlNode>, root: &Option<XmlNode>, markup: Markup, text: String, attrs: Vec<(String, String)>| {
        let node = XmlNode { text, attrs, markup, ..XmlNode::default() };
        match stack.last_mut() {
            Some(parent) => parent.children.push(node),
            None if root.is_none() => before.push(node),
            None => after.push(node),
        }
    };

    loop {
        match reader.read_event() {
            Ok(Event::Start(event)) => {
                if stack.len() >= MAX_XML_DEPTH {
                    return Err(ModelFileError::Corrupt("XML nesting is too deep".into()));
                }
                stack.push(start_node(&event)?);
            }
            Ok(Event::Empty(event)) => {
                let node = start_node(&event)?;
                attach_node(&mut stack, &mut root, node)?;
            }
            Ok(Event::End(_)) => {
                let node = stack.pop().ok_or_else(|| ModelFileError::Corrupt("unbalanced XML end tag".into()))?;
                attach_node(&mut stack, &mut root, node)?;
            }
            Ok(Event::Comment(event)) => markup(&mut stack, &root, Markup::Comment, event.into_inner().into_owned(), Vec::new()),
            Ok(Event::PI(event)) => markup(&mut stack, &root, Markup::Instruction, event.into_inner().into_owned(), Vec::new()),
            Ok(Event::DocType(event)) => markup(&mut stack, &root, Markup::Doctype, event.into_inner().into_owned(), Vec::new()),
            Ok(Event::Decl(event)) => {
                // Only what the declaration states is kept; reading a document never depended on
                // a well-formed declaration, so a damaged one is not an error here either.
                let mut attrs = Vec::new();
                if let Ok(version) = event.version() {
                    attrs.push(("version".to_string(), version.into_owned()));
                }
                if let Some(Ok(encoding)) = event.encoding() {
                    attrs.push(("encoding".to_string(), encoding.into_owned()));
                }
                if let Some(Ok(standalone)) = event.standalone() {
                    attrs.push(("standalone".to_string(), standalone.into_owned()));
                }
                markup(&mut stack, &root, Markup::Declaration, String::new(), attrs);
            }
            Ok(Event::Text(event)) => {
                let escaped = event.into_inner();
                let text = unescape(escaped.as_ref()).map_err(xml_error)?;
                if let Some(node) = stack.last_mut() {
                    node.text.push_str(text.as_ref());
                }
            }
            Ok(Event::CData(event)) => {
                let text = event.into_inner();
                if let Some(node) = stack.last_mut() {
                    node.text.push_str(text.as_ref());
                }
            }
            Ok(Event::GeneralRef(event)) => {
                let Some(node) = stack.last_mut() else { continue };
                match event.resolve_char_ref() {
                    Ok(Some(character)) => node.text.push(character),
                    Ok(None) => {
                        let name = event.into_inner();
                        if let Some(value) =
                            quick_xml::escape::resolve_predefined_entity(&name).or_else(|| quick_xml::escape::resolve_xml_entity(&name))
                        {
                            node.text.push_str(value);
                        } else {
                            node.text.push('&');
                            node.text.push_str(name.as_ref());
                            node.text.push(';');
                        }
                    }
                    Err(error) => return Err(xml_error(error)),
                }
            }
            Ok(Event::Eof) => break,
            Err(error) => return Err(xml_error(error)),
        }
    }

    if !stack.is_empty() {
        return Err(ModelFileError::Corrupt("unclosed XML element".into()));
    }
    let root = root.ok_or_else(|| ModelFileError::Corrupt("empty XML document".into()))?;
    Ok(XmlDocument { before, root, after })
}

fn start_node(event: &BytesStart<'_>) -> Result<XmlNode> {
    // quick-xml 0.42 parses from `str`, so element and attribute names arrive as valid UTF-8.
    let name = event.name().as_ref().to_string();
    let mut attrs = Vec::new();
    for attribute in event.attributes().with_checks(false) {
        let attribute = attribute.map_err(xml_error)?;
        let key = attribute.key.as_ref().to_string();
        let value = attribute.normalized_value(XmlVersion::Implicit1_0).map_err(xml_error)?.into_owned();
        attrs.push((key, value));
    }
    Ok(XmlNode { name, attrs, text: String::new(), children: Vec::new(), ..XmlNode::default() })
}

fn attach_node(stack: &mut [XmlNode], root: &mut Option<XmlNode>, node: XmlNode) -> Result<()> {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(node);
    } else if root.is_none() {
        *root = Some(node);
    } else {
        return Err(ModelFileError::Corrupt("multiple XML roots".into()));
    }
    Ok(())
}

fn write_xml_node(node: &XmlNode, writer: &mut Writer<Vec<u8>>) -> Result<()> {
    let event = match node.markup {
        Markup::Element => None,
        Markup::Comment => Some(Event::Comment(BytesText::from_escaped(node.text.as_str()))),
        Markup::Instruction => Some(Event::PI(BytesPI::new(node.text.as_str()))),
        Markup::Doctype => Some(Event::DocType(BytesText::from_escaped(node.text.as_str()))),
        Markup::Declaration => {
            let attr = |name: &str| node.attrs.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str());
            // The document is written back as UTF-8 whatever it was read from, so a declared
            // encoding names UTF-8 rather than the source's (a stale `UTF-16` would misdescribe it).
            Some(Event::Decl(BytesDecl::new(attr("version").unwrap_or("1.0"), attr("encoding").map(|_| "UTF-8"), attr("standalone"))))
        }
    };
    if let Some(event) = event {
        writer.write_event(event).map_err(xml_error)?;
        return Ok(());
    }
    let mut start = BytesStart::new(node.name.as_str());
    for (key, value) in &node.attrs {
        start.push_attribute((key.as_str(), value.as_str()));
    }
    if node.children.is_empty() && node.text.is_empty() {
        writer.write_event(Event::Empty(start)).map_err(xml_error)?;
        return Ok(());
    }
    writer.write_event(Event::Start(start)).map_err(xml_error)?;
    if !node.text.is_empty() {
        writer.write_event(Event::Text(BytesText::new(&node.text))).map_err(xml_error)?;
    }
    for child in &node.children {
        write_xml_node(child, writer)?;
    }
    writer.write_event(Event::End(BytesEnd::new(node.name.as_str()))).map_err(xml_error)?;
    Ok(())
}

fn serialize_xml(root: &XmlNode) -> Result<String> {
    let mut writer = Writer::new(Vec::new());
    write_xml_node(root, &mut writer)?;
    String::from_utf8(writer.into_inner()).map_err(|_| ModelFileError::Corrupt("XML writer produced invalid UTF-8".into()))
}

/// [`serialize_xml`] for a whole document: the markup before and after the root is written back
/// in place, one item per line as XML lays a prolog out.
fn serialize_document(document: &XmlDocument) -> Result<String> {
    let mut writer = Writer::new(Vec::new());
    for node in &document.before {
        write_xml_node(node, &mut writer)?;
        writer.get_mut().push(b'\n');
    }
    write_xml_node(&document.root, &mut writer)?;
    for node in &document.after {
        writer.get_mut().push(b'\n');
        write_xml_node(node, &mut writer)?;
    }
    String::from_utf8(writer.into_inner()).map_err(|_| ModelFileError::Corrupt("XML writer produced invalid UTF-8".into()))
}

fn push_text_element(name: &str, text: &str) -> XmlNode {
    XmlNode { name: name.to_string(), attrs: Vec::new(), text: text.to_string(), children: Vec::new(), ..XmlNode::default() }
}

// ---------------------------------------------------------------------------------------------
// Container structures
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Header {
    xml: String,
    error_code: bool,
    apply_compression: bool,
    data_offset: usize,
    vdir_offset: usize,
    vdir_size: usize,
    files: usize,
}

impl Header {
    fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < PAGE_SIZE {
            return Err(ModelFileError::Format("model stream is shorter than one page".into()));
        }
        if data.first().copied() != Some(0xFF) || data.get(1).copied() != Some(0xFE) {
            return Err(ModelFileError::Format("missing UTF-16 byte order mark".into()));
        }
        let signature = decode_utf16(data.get(2..72).ok_or_else(|| ModelFileError::Format("short signature".into()))?, true)?;
        if signature != SIGNATURE {
            return Err(ModelFileError::Format("stream storage signature mismatch".into()));
        }
        let raw = decode_utf16(data.get(72..PAGE_SIZE).ok_or_else(|| ModelFileError::Format("short header".into()))?, false)?;
        let xml = match raw.find("</BackupLog>") {
            Some(index) => raw.get(..index + "</BackupLog>".len()).unwrap_or(&raw).to_string(),
            None => return Err(ModelFileError::Corrupt("unterminated <BackupLog> header".into())),
        };
        let error_code = parse_bool_tag(&xml, "ErrorCode")?;
        let apply_compression = parse_bool_tag(&xml, "ApplyCompression")?;
        let vdir_offset = parse_usize_tag(&xml, "m_cbOffsetHeader")?;
        let vdir_size = parse_usize_tag(&xml, "DataSize")?;
        let files = parse_usize_tag(&xml, "Files")?;
        let data_offset = parse_usize_tag(&xml, "m_cbOffsetData")?;
        // The header fills the first page, so the files section cannot start inside it: a smaller
        // offset would let a file alias the header, and the rebuild places files after it anyway.
        if data_offset < PAGE_SIZE {
            return Err(ModelFileError::Corrupt(format!("the files section starts at {data_offset}, inside the header page")));
        }
        Ok(Self { xml, error_code, apply_compression, data_offset, vdir_offset, vdir_size, files })
    }
}

#[derive(Clone, Debug)]
struct VdirEntry {
    path: String,
    size: usize,
    offset: usize,
    delete: String,
    created: String,
    access: String,
    last_write: String,
}

fn parse_vdir(bytes: &[u8]) -> Result<Vec<VdirEntry>> {
    if bytes.len() > MAX_VDIR_BYTES {
        return Err(ModelFileError::TooLarge);
    }
    let text = decode_utf16(bytes, true)?;
    let root = parse_xml(&text)?;
    let mut entries = Vec::new();
    for child in root.children.iter().filter(|child| child.local_name() == "BackupFile") {
        if entries.len() >= MAX_FILES {
            return Err(ModelFileError::TooLarge);
        }
        let text_of = |name: &str| child.child(name).map(|node| node.text.trim().to_string()).unwrap_or_default();
        let size = text_of("Size").parse::<usize>().map_err(|_| ModelFileError::Corrupt("invalid virtual-directory size".into()))?;
        let offset = text_of("m_cbOffsetHeader").parse::<usize>().map_err(|_| ModelFileError::Corrupt("invalid virtual-directory offset".into()))?;
        let path = text_of("Path");
        if path.is_empty() {
            return Err(ModelFileError::Corrupt("virtual-directory entry has no path".into()));
        }
        entries.push(VdirEntry {
            path,
            size,
            offset,
            delete: text_of("Delete"),
            created: text_of("CreatedTimestamp"),
            access: text_of("Access"),
            last_write: text_of("LastWriteTime"),
        });
    }
    Ok(entries)
}

/// Checks that every stored file lies inside the data section and no two partially overlap.
///
/// Files live between the data section's start and the virtual directory; running past either end
/// would let an entry alias the directory or the header. Two entries may share a range (the writer
/// deduplicates identical files), but a partial overlap means one file's bytes start inside
/// another's.
fn validate_entry_ranges(entries: &[VdirEntry], data_offset: usize, vdir_offset: usize) -> Result<()> {
    for entry in entries {
        let end = entry.offset.checked_add(entry.size).ok_or_else(|| ModelFileError::Corrupt("file offset overflow".into()))?;
        if end > vdir_offset || entry.offset < data_offset {
            return Err(ModelFileError::Corrupt(format!("file {} lies outside the data section", entry.path)));
        }
    }
    let mut ranges: Vec<(usize, usize, &str)> =
        entries.iter().filter(|entry| entry.size > 0).map(|entry| (entry.offset, entry.offset + entry.size, entry.path.as_str())).collect();
    ranges.sort_unstable();
    for pair in ranges.windows(2) {
        let ((start, end, path), (next_start, next_end, next_path)) = (pair[0], pair[1]);
        if end > next_start && (start, end) != (next_start, next_end) {
            return Err(ModelFileError::Corrupt(format!("files {path} and {next_path} overlap")));
        }
    }
    Ok(())
}

struct Container<'a> {
    header: Header,
    entries: Vec<VdirEntry>,
    data: &'a [u8],
}

impl<'a> Container<'a> {
    fn parse(data: &'a [u8]) -> Result<Self> {
        if data.len() > MAX_CONTAINER_BYTES {
            return Err(ModelFileError::TooLarge);
        }
        let header = Header::parse(data)?;
        if !header.vdir_offset.is_multiple_of(PAGE_SIZE) {
            return Err(ModelFileError::Corrupt("virtual directory is not page aligned".into()));
        }
        let vdir_end =
            header.vdir_offset.checked_add(header.vdir_size).ok_or_else(|| ModelFileError::Corrupt("virtual-directory offset overflow".into()))?;
        if vdir_end > data.len() || header.vdir_size > MAX_VDIR_BYTES {
            return Err(ModelFileError::Corrupt("virtual directory lies outside the file".into()));
        }
        let vdir_bytes = data.get(header.vdir_offset..vdir_end).ok_or_else(|| ModelFileError::Corrupt("virtual directory bounds".into()))?;
        let entries = parse_vdir(vdir_bytes)?;
        if entries.len() != header.files {
            return Err(ModelFileError::Corrupt(format!("virtual directory lists {} files but the header declares {}", entries.len(), header.files)));
        }
        validate_entry_ranges(&entries, header.data_offset, header.vdir_offset)?;
        let container = Self { header, entries, data };
        if container.header.error_code {
            // Validate every CRC once, including files this reader never decodes: a corrupt
            // container must be rejected as a whole rather than only when a file is touched.
            for entry in &container.entries {
                let stored = container.entry_bytes(entry)?;
                if stored.len() < 4 {
                    return Err(ModelFileError::Corrupt(format!("file {} has no CRC trailer", entry.path)));
                }
                let split = stored.len() - 4;
                let payload = stored.get(..split).ok_or_else(|| ModelFileError::Corrupt("file body".into()))?;
                let trailer = stored.get(split..).ok_or_else(|| ModelFileError::Corrupt("CRC trailer".into()))?;
                let expected = u32::from_le_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]);
                if crc32(payload) != expected {
                    return Err(ModelFileError::Corrupt(format!("CRC mismatch in file {}", entry.path)));
                }
            }
        }
        Ok(container)
    }

    fn entry_bytes(&self, entry: &VdirEntry) -> Result<&'a [u8]> {
        let end = entry.offset.checked_add(entry.size).ok_or_else(|| ModelFileError::Corrupt("file offset overflow".into()))?;
        self.data.get(entry.offset..end).ok_or_else(|| ModelFileError::Corrupt("file bounds".into()))
    }

    /// Decodes one embedded file, validating its CRC trailer and chunk framing.
    fn decode_entry(&self, entry: &VdirEntry) -> Result<Vec<u8>> {
        let stored = self.entry_bytes(entry)?;
        let (body, expected_crc) = if self.header.error_code {
            if stored.len() < 4 {
                return Err(ModelFileError::Corrupt(format!("file {} has no CRC trailer", entry.path)));
            }
            let split = stored.len() - 4;
            let trailer = stored.get(split..).ok_or_else(|| ModelFileError::Corrupt("CRC trailer".into()))?;
            let value = u32::from_le_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]);
            (stored.get(..split).ok_or_else(|| ModelFileError::Corrupt("file body".into()))?, Some(value))
        } else {
            (stored, None)
        };
        if let Some(expected) = expected_crc {
            let actual = crc32(body);
            if actual != expected {
                return Err(ModelFileError::Corrupt(format!("CRC mismatch in file {}", entry.path)));
            }
        }
        if !self.header.apply_compression {
            return Ok(body.to_vec());
        }
        // The partitions document and the backup log are stored as UTF-16 XML with a BOM rather
        // than in xpress8 chunks.
        if body.starts_with(&[0xFF, 0xFE]) {
            return Ok(body.to_vec());
        }
        if body.is_empty() {
            return Ok(Vec::new());
        }
        decode_chunk_stream(body, &entry.path)
    }

    /// Returns the entry index of the cube's MDX script.
    ///
    /// The virtual directory only has opaque storage paths; the backup log maps them back to
    /// names such as `MdxScript.1.scr.xml`. If the log cannot be read, the files are scanned for
    /// an XML document containing `<MdxScript>`.
    fn measure_script_index(&self) -> Result<Option<usize>> {
        if let Some(log_index) = self.entries.iter().position(|entry| entry.path.eq_ignore_ascii_case("LOG"))
            && let Ok(log_content) = self.decode_entry(&self.entries[log_index])
            && let Ok(text) = log_text(&log_content)
            && let Ok(root) = parse_xml(&text)
            && let Some(index) = self.script_from_log(&root)
        {
            return Ok(Some(index));
        }
        for (index, entry) in self.entries.iter().enumerate() {
            if let Ok(content) = self.decode_entry(entry) {
                let text = content_text(&content);
                // Parse the candidate rather than searching for the literal tag: the script may
                // use a prefix (`<as:MdxScript>`) that a text search cannot see, and a comment
                // that merely mentions the element is not the script.
                if parse_xml(&text).is_ok_and(|root| root.find_descendant("MdxScript").is_some()) {
                    return Ok(Some(index));
                }
            }
        }
        Ok(None)
    }

    fn script_from_log(&self, root: &XmlNode) -> Option<usize> {
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if node.local_name() == "BackupFile" {
                let path = node.child("Path").map(|child| child.text.trim()).unwrap_or("");
                let storage = node.child("StoragePath").map(|child| child.text.trim()).unwrap_or("");
                let lower = path.to_ascii_lowercase();
                if (lower.contains("mdxscript") || lower.ends_with(".scr.xml"))
                    && let Some(index) = self.entries.iter().position(|entry| entry.path == storage)
                {
                    return Some(index);
                }
            }
            stack.extend(node.children.iter());
        }
        None
    }
}

/// Decodes one file body made of `u16 uncompressed_len, u16 compressed_len, body` chunks.
///
/// Equal lengths mean the body is stored verbatim. A compressed chunk must declare more than
/// eight bytes, at least eight compressed bytes and strictly fewer compressed bytes than its
/// declared output, as required by the Xpress8 acceptance rules.
fn decode_chunk_stream(body: &[u8], path: &str) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut pos = 0usize;
    while pos < body.len() {
        let uncompressed = read_u16(body, &mut pos)? as usize;
        let compressed = read_u16(body, &mut pos)? as usize;
        if compressed == 0 {
            return Err(ModelFileError::Compression(format!("zero-length chunk in file {path}")));
        }
        let end = pos.checked_add(compressed).ok_or_else(|| ModelFileError::Compression("chunk offset overflow".into()))?;
        let chunk = body.get(pos..end).ok_or_else(|| ModelFileError::Compression("truncated chunk".into()))?;
        pos = end;
        let decoded = if uncompressed == compressed {
            Cow::Borrowed(chunk)
        } else {
            if uncompressed > 8 * 1024 * 8 {
                return Err(ModelFileError::Compression("chunk declares more than 64 KiB".into()));
            }
            if uncompressed <= 8 || compressed < 8 || compressed >= uncompressed {
                return Err(ModelFileError::Compression("invalid compressed chunk lengths".into()));
            }
            Cow::Owned(xpress_decompress(chunk, uncompressed).map_err(|error| ModelFileError::Compression(format!("{path}: {error}")))?)
        };
        if output.len().checked_add(decoded.len()).is_none_or(|len| len > MAX_FILE_CONTENT) {
            return Err(ModelFileError::TooLarge);
        }
        output.extend_from_slice(&decoded);
    }
    Ok(output)
}

fn content_text(content: &[u8]) -> Cow<'_, str> {
    if content.starts_with(&[0xFF, 0xFE]) {
        match decode_utf16(content, true) {
            Ok(text) => Cow::Owned(text),
            Err(_) => Cow::Owned(String::new()),
        }
    } else {
        String::from_utf8_lossy(content)
    }
}

fn log_text(content: &[u8]) -> Result<String> {
    decode_utf16(content, true)
}

// ---------------------------------------------------------------------------------------------
// Measure parsing
// ---------------------------------------------------------------------------------------------

fn normalize_reference(reference: &str) -> String {
    let mut value = reference.trim();
    if let Some(rest) = value.strip_prefix("Measures.") {
        value = rest.trim();
    }
    if value.starts_with('[') && value.ends_with(']') && value.len() >= 2 {
        // The brackets are syntax, not part of the name: `[ Net ]` names the measure ` Net `, so
        // the delimiters come off without trimming the identifier they enclose.
        value = &value[1..value.len() - 1];
    }
    value.replace("]]", "]")
}

/// Whether two spellings name the same measure. Analysis Services resolves member names
/// case-insensitively — the identity `validate_measures` enforces — so `Net` and `NET` are one
/// member wherever a script declaration, a caller name and a property reference meet.
fn same_measure_name(left: &str, right: &str) -> bool {
    left.to_lowercase() == right.to_lowercase()
}

fn skip_ws(bytes: &[u8], mut index: usize) -> usize {
    while bytes.get(index).is_some_and(|byte| byte.is_ascii_whitespace()) {
        index += 1;
    }
    index
}

fn parse_quoted_table(bytes: &[u8], start: usize) -> Option<(String, usize)> {
    let close = match *bytes.get(start)? {
        b'\'' => b'\'',
        b'[' => b']',
        _ => return None,
    };
    let mut index = start + 1;
    let mut value: Vec<u8> = Vec::new();
    loop {
        let byte = *bytes.get(index)?;
        if byte == close {
            // A doubled delimiter is an escaped delimiter inside the name.
            if bytes.get(index + 1) == Some(&close) {
                value.push(close);
                index += 2;
            } else {
                return Some((String::from_utf8(value).ok()?, index + 1));
            }
        } else {
            value.push(byte);
            index += 1;
        }
    }
}

fn parse_measure_statements(text: &str) -> Result<Vec<ModelMeasure>> {
    let bytes = text.as_bytes();
    let mut measures = Vec::new();
    let mut cursor = 0usize;
    const KEYWORD: &[u8] = b"CREATE MEASURE";
    while cursor < bytes.len() {
        // A declaration only counts at the start of a statement: a `CREATE MEASURE` inside a
        // comment is a comment, and a statement such as `CALCULATE` after one stays untouched.
        let start = skip_trivia(bytes, cursor);
        if start >= bytes.len() {
            break;
        }
        let end = find_statement_end(bytes, start);
        let statement = bytes.get(start..end).unwrap_or_default();
        if !(statement.len() >= KEYWORD.len() && statement_slice_ci(statement, 0, KEYWORD)) {
            cursor = if end < bytes.len() { end + 1 } else { bytes.len() };
            continue;
        }
        let position = start;
        let mut index = position + KEYWORD.len();
        index = skip_ws(bytes, index);
        let (table, after_table) = parse_quoted_table(bytes, index).ok_or_else(|| {
            ModelFileError::Corrupt(format!(
                "malformed CREATE MEASURE table name near {:?}",
                text.get(position..).map(|rest| rest.get(..80).unwrap_or(rest)).unwrap_or("")
            ))
        })?;
        index = skip_ws(bytes, after_table);
        let (name, after_name) = parse_quoted_table(bytes, index).ok_or_else(|| {
            ModelFileError::Corrupt(format!(
                "malformed CREATE MEASURE measure name near {:?}",
                text.get(position..).map(|rest| rest.get(..80).unwrap_or(rest)).unwrap_or("")
            ))
        })?;
        index = skip_ws(bytes, after_name);
        if bytes.get(index).copied() != Some(b'=') {
            return Err(ModelFileError::Corrupt("CREATE MEASURE without '='".into()));
        }
        index += 1;
        let formula_start = index;
        let end = find_statement_end(bytes, formula_start);
        let formula = text.get(formula_start..end).ok_or_else(|| ModelFileError::Corrupt("measure formula bounds".into()))?.trim().to_string();
        measures.push(ModelMeasure { table, name, formula, format: String::new() });
        cursor = if end < bytes.len() { end + 1 } else { bytes.len() };
    }
    Ok(measures)
}

/// The first index at or after `from` that is not whitespace or inside a comment.
///
/// Comments are the two line forms and the block form [`find_statement_end`] understands, so a
/// `CREATE MEASURE` inside one is never mistaken for a declaration.
fn skip_trivia(bytes: &[u8], from: usize) -> usize {
    let mut index = from;
    while index < bytes.len() {
        match (bytes[index], bytes.get(index + 1).copied()) {
            (b' ' | b'\t' | b'\r' | b'\n', _) => index += 1,
            (b'/', Some(b'/')) | (b'-', Some(b'-')) => {
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
            }
            (b'/', Some(b'*')) => {
                index += 2;
                while index < bytes.len() && !(bytes[index] == b'*' && bytes.get(index + 1) == Some(&b'/')) {
                    index += 1;
                }
                index = index.saturating_add(2).min(bytes.len());
            }
            _ => return index,
        }
    }
    index
}

/// Whether `bytes[at..]` starts with `prefix`, ASCII case-insensitively.
fn statement_slice_ci(bytes: &[u8], at: usize, prefix: &[u8]) -> bool {
    bytes.get(at..at.saturating_add(prefix.len())).is_some_and(|slice| slice.eq_ignore_ascii_case(prefix))
}

/// Finds the `;` terminating a measure formula, skipping quoted strings, bracketed identifiers
/// and comments.
fn find_statement_end(bytes: &[u8], start: usize) -> usize {
    scan_statement(bytes, start).0
}

/// [`find_statement_end`] plus whether the scan ended inside a string, a bracketed identifier or
/// a block comment. Such a formula would swallow the `;` that frames it when it is stored.
fn scan_statement(bytes: &[u8], start: usize) -> (usize, bool) {
    let mut index = start;
    let mut in_double = false;
    let mut in_single = false;
    let mut in_bracket = false;
    let mut line_comment = false;
    let mut block_comment = false;
    while index < bytes.len() {
        let byte = bytes[index];
        let next = bytes.get(index + 1).copied();
        if line_comment {
            if byte == b'\n' || byte == b'\r' {
                line_comment = false;
            }
            index += 1;
            continue;
        }
        if block_comment {
            if byte == b'*' && next == Some(b'/') {
                block_comment = false;
                index += 2;
            } else {
                index += 1;
            }
            continue;
        }
        if in_double {
            if byte == b'"' {
                if next == Some(b'"') {
                    index += 2;
                } else {
                    in_double = false;
                    index += 1;
                }
            } else {
                index += 1;
            }
            continue;
        }
        if in_single {
            if byte == b'\'' {
                if next == Some(b'\'') {
                    index += 2;
                } else {
                    in_single = false;
                    index += 1;
                }
            } else {
                index += 1;
            }
            continue;
        }
        if in_bracket {
            if byte == b']' {
                if next == Some(b']') {
                    index += 2;
                } else {
                    in_bracket = false;
                    index += 1;
                }
            } else {
                index += 1;
            }
            continue;
        }
        match byte {
            b'"' => {
                in_double = true;
                index += 1;
            }
            b'\'' => {
                in_single = true;
                index += 1;
            }
            b'[' => {
                in_bracket = true;
                index += 1;
            }
            b'/' if next == Some(b'/') => {
                line_comment = true;
                index += 2;
            }
            b'-' if next == Some(b'-') => {
                // DAX accepts `--` as a line comment; without this arm a quote or bracket in the
                // comment opens a string and hides the `;` on the next line.
                line_comment = true;
                index += 2;
            }
            b'/' if next == Some(b'*') => {
                block_comment = true;
                index += 2;
            }
            b';' => return (index, false),
            _ => index += 1,
        }
    }
    // A line comment ends with the line, so the newline before a framing `;` closes it; any other
    // construct still open at the end of the text is not closed and would take the `;` with it.
    (index, in_double || in_single || in_bracket || block_comment)
}

fn format_from_property(node: &XmlNode) -> String {
    let raw = node.child("FormatString").map(|child| child.text.trim()).unwrap_or("");
    if raw.is_empty() {
        return String::new();
    }
    if raw.len() >= 2 && raw.starts_with('\'') && raw.ends_with('\'') {
        return raw.get(1..raw.len() - 1).unwrap_or("").replace("''", "'");
    }
    raw.to_string()
}

fn measures_from_script(xml: &str) -> Result<Vec<ModelMeasure>> {
    let root = parse_xml(xml)?;
    let mut properties: Vec<(String, String)> = Vec::new();
    if let Some(calculation_properties) = root.find_descendant("CalculationProperties") {
        for property in calculation_properties.children.iter().filter(|child| child.local_name() == "CalculationProperty") {
            let reference = property.child("CalculationReference").map(|node| normalize_reference(&node.text)).unwrap_or_default();
            properties.push((reference, format_from_property(property)));
        }
    }
    let mut measures = Vec::new();
    let Some(script) = root.find_descendant("MdxScript") else {
        return Ok(measures);
    };
    if let Some(commands) = script.child("Commands") {
        for command in commands.children.iter().filter(|child| child.local_name() == "Command") {
            let Some(text) = command.child("Text").map(|node| node.text.as_str()) else {
                continue;
            };
            let mut parsed = parse_measure_statements(text)?;
            for measure in &mut parsed {
                if let Some((_, format)) = properties.iter().find(|(reference, _)| same_measure_name(reference, &measure.name)) {
                    measure.format = format.clone();
                }
            }
            measures.extend(parsed);
        }
    }
    Ok(measures)
}

// ---------------------------------------------------------------------------------------------
// Writing helpers
// ---------------------------------------------------------------------------------------------

fn mdx_table(table: &str) -> String {
    format!("'{}'", table.replace('\'', "''"))
}

fn mdx_name(name: &str) -> String {
    format!("[{}]", name.replace(']', "]]"))
}

/// The `CREATE MEASURE` statement a measure is stored as, terminated on its own line.
///
/// The terminator carries no trailing newline: an in-place replacement keeps whatever separator
/// the script already had after the `;`, so rewriting the same measure is a stable no-op.
fn measure_statement(measure: &ModelMeasure) -> String {
    format!("CREATE MEASURE {}{}={}\n;", mdx_table(&measure.table), mdx_name(&measure.name), measure.formula)
}

/// The Power Pivot command header Excel writes above the measures of one command.
const MEASURE_COMMAND_HEADER: &str = "----------------------------------------------------------\n-- PowerPivot measures command (do not modify manually) --\n----------------------------------------------------------";

fn measure_command(measure: &ModelMeasure) -> XmlNode {
    let text = format!("{MEASURE_COMMAND_HEADER}\n\n\n{}\n", measure_statement(measure));
    let mut annotations =
        XmlNode { name: "Annotations".to_string(), attrs: Vec::new(), text: String::new(), children: Vec::new(), ..XmlNode::default() };
    for (name, value) in [("FullName", measure.name.as_str()), ("Table", measure.table.as_str())] {
        let mut annotation =
            XmlNode { name: "Annotation".to_string(), attrs: Vec::new(), text: String::new(), children: Vec::new(), ..XmlNode::default() };
        annotation.children.push(push_text_element("Name", name));
        annotation.children.push(push_text_element("Value", value));
        annotations.children.push(annotation);
    }
    let mut command = XmlNode { name: "Command".to_string(), attrs: Vec::new(), text: String::new(), children: Vec::new(), ..XmlNode::default() };
    command.children.push(push_text_element("Text", &text));
    command.children.push(annotations);
    command
}

/// The comments and whitespace in front of a measure statement, verbatim.
///
/// `statement` starts at the previous terminator, so it carries what precedes the measure: a
/// user's comment, and above the command's first measure the Power Pivot header. A resubmitted
/// measure is replaced in place and no second header is ever written for it (only a command
/// [`measure_command`] creates for a new measure gets one), so all of it is kept.
fn measure_leading_text(statement: &str) -> &str {
    statement.get(..skip_trivia(statement.as_bytes(), 0)).unwrap_or_default()
}

/// Points a rewritten command's `FullName`/`Table` annotations at the measure that replaced the
/// one they described: a resubmitted measure can change its home table or the case of its name,
/// and the annotations [`measure_command`] writes must keep describing the declaration.
fn update_command_annotations(command: &mut XmlNode, replaced: &[(String, usize)], measures: &[ModelMeasure]) {
    let Some(annotations) = command.child_mut("Annotations") else { return };
    let value_of = |annotation: &XmlNode, name: &str| {
        annotation.child("Name").is_some_and(|node| node.text.trim() == name).then(|| annotation.child("Value").map(|node| node.text.clone()))
    };
    let full_name = annotations.children.iter().filter(|child| child.local_name() == "Annotation").find_map(|child| value_of(child, "FullName"));
    let Some(Some(full_name)) = full_name else { return };
    let Some(measure) = replaced.iter().find(|(old, _)| same_measure_name(old, full_name.trim())).and_then(|(_, index)| measures.get(*index)) else {
        return;
    };
    for annotation in annotations.children.iter_mut().filter(|child| child.local_name() == "Annotation") {
        let new = match annotation.child("Name").map(|node| node.text.trim()) {
            Some("FullName") => &measure.name,
            Some("Table") => &measure.table,
            _ => continue,
        };
        if let Some(value) = annotation.child_mut("Value") {
            value.text.clone_from(new);
        }
    }
}

fn decimal_places(format: &str) -> usize {
    let section = format.split(';').next().unwrap_or(format);
    let Some(dot) = section.find('.') else {
        return 0;
    };
    let mut count = 0usize;
    for byte in section.as_bytes().iter().skip(dot + 1) {
        if *byte == b'0' || *byte == b'#' {
            count += 1;
        } else {
            break;
        }
    }
    count
}

fn format_attributes(format: &str) -> Vec<(&'static str, String)> {
    let trimmed = format.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("general") {
        return vec![("Format", "General".to_string())];
    }
    let lower = trimmed.to_ascii_lowercase();
    let thousand = trimmed.contains(',');
    let decimals = decimal_places(trimmed);
    // Excel rejects a `Currency` (and `Date`) format annotation written by a third party even
    // when the attribute set matches its own output, so keep the number kind numeric and let the
    // FormatString carry the currency/date layout. Percentage, Scientific and the two number
    // kinds are accepted by Excel and round-trip through CalculationProperties.
    let kind = if lower.contains('%') {
        "Percentage"
    } else if lower.contains("e+") || lower.contains("e-") {
        "Scientific"
    } else if decimals == 0 && !trimmed.contains('.') {
        "NumberWhole"
    } else {
        "NumberDecimal"
    };
    let mut attrs = vec![("Format", kind.to_string())];
    if decimals > 0 {
        attrs.push(("Accuracy", decimals.to_string()));
    }
    if thousand {
        attrs.push(("ThousandSeparator", "True".to_string()));
    }
    attrs
}

fn format_string_expression(format: &str) -> String {
    if format.trim().is_empty() {
        return "''".to_string();
    }
    format!("'{}'", format.replace('\'', "''"))
}

fn calculation_property(measure: &ModelMeasure) -> XmlNode {
    let mut property =
        XmlNode { name: "CalculationProperty".to_string(), attrs: Vec::new(), text: String::new(), children: Vec::new(), ..XmlNode::default() };
    property.children.push(push_text_element("CalculationReference", &mdx_name(&measure.name)));
    property.children.push(push_text_element("CalculationType", "Member"));
    property.children.push(push_text_element("Description", ""));
    property.children.push(push_text_element("FormatString", &format_string_expression(&measure.format)));
    for empty in
        ["ForeColor", "BackColor", "FontName", "FontSize", "FontFlags", "NonEmptyBehavior", "AssociatedMeasureGroupID", "DisplayFolder", "Language"]
    {
        property.children.push(push_text_element(empty, ""));
    }

    let mut annotations =
        XmlNode { name: "Annotations".to_string(), attrs: Vec::new(), text: String::new(), children: Vec::new(), ..XmlNode::default() };
    for (name, value) in [("Type", "User"), ("IsPrivate", "False")] {
        let mut annotation =
            XmlNode { name: "Annotation".to_string(), attrs: Vec::new(), text: String::new(), children: Vec::new(), ..XmlNode::default() };
        annotation.children.push(push_text_element("Name", name));
        annotation.children.push(push_text_element("Value", value));
        annotations.children.push(annotation);
    }
    annotations.children.push(format_annotation(&measure.format));
    property.children.push(annotations);
    property.children.push(push_text_element("Translations", ""));
    property
}

/// The `Format` annotation: a `Name` marker and a `Value` holding the typed payload Excel reads.
fn format_annotation(format: &str) -> XmlNode {
    let mut annotation =
        XmlNode { name: "Annotation".to_string(), attrs: Vec::new(), text: String::new(), children: Vec::new(), ..XmlNode::default() };
    annotation.children.push(push_text_element("Name", "Format"));
    let mut value = XmlNode { name: "Value".to_string(), attrs: Vec::new(), text: String::new(), children: Vec::new(), ..XmlNode::default() };
    let mut format_element = XmlNode {
        name: "Format".to_string(),
        attrs: format_attributes(format).into_iter().map(|(key, value)| (key.to_string(), value)).collect(),
        text: String::new(),
        children: Vec::new(),
        ..XmlNode::default()
    };
    // The annotation's payload is in no namespace even though the outer document has a default
    // namespace; Excel writes `xmlns=""` here.
    format_element.attrs.push(("xmlns".to_string(), String::new()));
    value.children.push(format_element);
    annotation.children.push(value);
    annotation
}

fn command_text(node: &XmlNode) -> &str {
    node.child("Text").map(|text| text.text.as_str()).unwrap_or("")
}

fn is_measure_command(node: &XmlNode) -> bool {
    let text = command_text(node).to_ascii_lowercase();
    text.contains("create measure") || text.contains("powerpivot measures command")
}

fn ensure_child<'a>(parent: &'a mut XmlNode, name: &str) -> &'a mut XmlNode {
    if let Some(index) = parent.children.iter().position(|child| child.local_name() == name) {
        &mut parent.children[index]
    } else {
        let prefix = element_prefix(&parent.name).to_string();
        parent.children.push(XmlNode {
            name: format!("{prefix}{name}"),
            attrs: Vec::new(),
            text: String::new(),
            children: Vec::new(),
            ..XmlNode::default()
        });
        let index = parent.children.len().saturating_sub(1);
        &mut parent.children[index]
    }
}

fn rewrite_script(xml: &str, measures: &[ModelMeasure]) -> Result<String> {
    // The document is parsed whole: its declaration, comments and processing instructions are
    // part of the stored script and survive a measure edit.
    let mut document = parse_document(xml)?;
    apply_script_edits(&mut document.root, measures)?;
    let rewritten = serialize_document(&document)?;
    // The reader rejects a logical script above `MAX_FILE_CONTENT`; the compressed form can hide
    // that size, so refuse to write a script the next read would refuse.
    if rewritten.len() > MAX_FILE_CONTENT {
        return Err(ModelFileError::TooLarge);
    }
    Ok(rewritten)
}

/// Applies measure edits to a parsed `<Load>` document. Kept separate so the root wrapper is
/// never discarded.
fn apply_script_edits(root: &mut XmlNode, measures: &[ModelMeasure]) -> Result<()> {
    let script = root.find_descendant_mut("MdxScript").ok_or(ModelFileError::NoMeasureScript)?;
    // Generated elements go into the namespace the script itself uses: a document that writes
    // `<as:MdxScript>` without a default namespace must not receive unprefixed children.
    let prefix = element_prefix(&script.name).to_string();
    let mut unplaced: Vec<usize> = (0..measures.len()).collect();
    // Measures the old script declared and the caller did not resubmit. Only their properties are
    // dropped: a `CREATE MEMBER` or another retained calculation keeps its property untouched.
    let mut dropped: Vec<String> = Vec::new();
    {
        let commands = ensure_child(&mut *script, "Commands");
        let mut kept = Vec::new();
        for child in commands.children.drain(..) {
            if child.local_name() != "Command" || !is_measure_command(&child) {
                kept.push(child);
                continue;
            }
            // Rewrite the command's statements in place: Analysis Services executes a script's
            // calculations in order, so a retained command must keep its position relative to the
            // measures it uses, and a resubmitted measure must not move behind the others.
            let text = command_text(&child).to_string();
            let mut rewritten = String::new();
            // The declarations replaced in this command: (old name, index of the new measure).
            let mut replaced: Vec<(String, usize)> = Vec::new();
            let mut cursor = 0usize;
            while cursor < text.len() {
                let bytes = text.as_bytes();
                let end = find_statement_end(bytes, cursor);
                let stop = if end < bytes.len() { end + 1 } else { bytes.len() };
                let statement = text.get(cursor..stop).unwrap_or_default();
                // The statement is classified by parsing it, not by looking for the keyword: a
                // comment that merely mentions `CREATE MEASURE` must not take the command it
                // precedes (a `CALCULATE;`) with it. A declaration that does not parse is the
                // same error `read_measures` reports: keeping it verbatim would write a script
                // the reader then refuses, while the write reported success.
                match parse_measure_statements(statement)?.first() {
                    Some(measured) => {
                        // The incoming list is authoritative: a statement the caller did not
                        // resubmit is dropped, a resubmitted one is replaced by its definition.
                        let position = unplaced
                            .iter()
                            .position(|index| measures.get(*index).is_some_and(|measure| same_measure_name(&measure.name, &measured.name)));
                        if let Some(position) = position {
                            let index = unplaced.remove(position);
                            if let Some(measure) = measures.get(index) {
                                rewritten.push_str(measure_leading_text(statement));
                                rewritten.push_str(&measure_statement(measure));
                                replaced.push((measured.name.clone(), index));
                            }
                        } else {
                            dropped.push(measured.name.clone());
                        }
                    }
                    None => rewritten.push_str(statement),
                }
                cursor = stop;
                if end >= text.len() {
                    break;
                }
            }
            if rewritten.trim().is_empty() {
                continue;
            }
            let mut command = child;
            if let Some(text) = command.child_mut("Text") {
                text.text = rewritten;
            }
            update_command_annotations(&mut command, &replaced, measures);
            kept.push(command);
        }
        commands.children = kept;
        // Declarations the script did not have yet are appended after the existing commands.
        for index in unplaced {
            let Some(measure) = measures.get(index) else { continue };
            let mut command = measure_command(measure);
            prefix_generated(&mut command, &prefix);
            commands.children.push(command);
        }
    }
    {
        let properties = ensure_child(&mut *script, "CalculationProperties");
        // A retained measure keeps the property Excel wrote: only the format the caller supplied
        // is applied, so `DisplayFolder`, `Description`, `Translations` and the other fields
        // survive an edit of a different measure. A property that belongs to another calculation
        // (a `CREATE MEMBER`, for example) is kept unless its measure was removed. References are
        // matched by the same case-insensitive identity the engine applies (`validate_measures`):
        // a script declaring `Net` whose property says `[NET]` loses declaration and property
        // together when the measure goes, and a measure resubmitted under another case keeps the
        // property — and its fields — instead of getting a duplicate.
        let mut retained: Vec<(String, XmlNode)> = Vec::new();
        let mut kept: Vec<XmlNode> = Vec::new();
        for child in properties.children.drain(..) {
            if child.local_name() != "CalculationProperty" {
                kept.push(child);
                continue;
            }
            let reference = child.child("CalculationReference").map(|node| normalize_reference(&node.text)).unwrap_or_default();
            if measures.iter().any(|measure| same_measure_name(&measure.name, &reference)) {
                retained.push((reference, child));
            } else if !dropped.iter().any(|name| same_measure_name(name, &reference)) {
                kept.push(child);
            }
        }
        properties.children = kept;
        for measure in measures {
            let position = retained.iter().position(|(reference, _)| same_measure_name(reference, &measure.name));
            let property = match position {
                // A retained property's names already carry the prefix it was read with; only
                // the elements the update creates are put into that namespace.
                Some(position) => {
                    let (_, mut property) = retained.remove(position);
                    update_property_format(&mut property, &measure.format);
                    property
                }
                None => {
                    let mut property = calculation_property(measure);
                    prefix_generated(&mut property, &prefix);
                    property
                }
            };
            properties.children.push(property);
        }
    }
    Ok(())
}

/// The namespace prefix an element name carries (`as:MdxScript` → `as:`), or `""` when it is
/// unprefixed (a document that declares a default namespace).
fn element_prefix(name: &str) -> &str {
    match name.find(':') {
        Some(index) => &name[..=index],
        None => "",
    }
}

/// Puts a generated subtree into the engine namespace the script uses.
///
/// The `Format` annotation's payload is the one element that stays out of it: Excel writes it with
/// `xmlns=""` inside the annotation, so it is left untouched.
fn prefix_generated(node: &mut XmlNode, prefix: &str) {
    if prefix.is_empty() {
        return;
    }
    let payload = node.local_name() == "Format" && node.attrs.iter().any(|(name, value)| name == "xmlns" && value.is_empty());
    if !payload {
        node.name = format!("{prefix}{}", node.name);
    }
    for child in &mut node.children {
        prefix_generated(child, prefix);
    }
}

/// Applies the caller's format to a retained property's `FormatString` and its `Format`
/// annotation. `""` is General, so an empty format resets a stored measure instead of meaning
/// "unchanged": the measure reads back as `format`.
///
/// The property was read from the script, so its names already carry their namespace prefix: an
/// element created here takes the property's own prefix, and nothing already there is prefixed
/// again.
fn update_property_format(property: &mut XmlNode, format: &str) {
    let prefix = element_prefix(&property.name).to_string();
    let expression = format_string_expression(format);
    match property.children.iter_mut().find(|child| child.local_name() == "FormatString") {
        Some(string) => string.text = expression,
        None => {
            let mut string = push_text_element("FormatString", &expression);
            prefix_generated(&mut string, &prefix);
            property.children.push(string);
        }
    }
    let Some(annotations) = property.children.iter_mut().find(|child| child.local_name() == "Annotations") else { return };
    let mut replacement = format_annotation(format);
    prefix_generated(&mut replacement, &prefix);
    match annotations.children.iter_mut().find(|child| is_format_annotation(child)) {
        Some(slot) => *slot = replacement,
        None => annotations.children.push(replacement),
    }
}

/// Whether an annotation carries the `Format` payload this module writes.
fn is_format_annotation(node: &XmlNode) -> bool {
    node.local_name() == "Annotation" && node.child("Name").is_some_and(|name| name.text == "Format")
}

// ---------------------------------------------------------------------------------------------
// Encoding and rebuilding
// ---------------------------------------------------------------------------------------------

fn encode_file(content: &[u8], compressed: bool, error_code: bool) -> Result<Vec<u8>> {
    let mut blob = Vec::new();
    // Files whose logical payload is UTF-16 with a BOM (PARTITIONS and the backup log) stay raw.
    if compressed && !content.starts_with(&[0xFF, 0xFE]) {
        for chunk in content.chunks(WRITE_CHUNK) {
            let length = u16::try_from(chunk.len()).map_err(|_| ModelFileError::TooLarge)?;
            match xpress8::compress(chunk) {
                Some(encoded) => {
                    let compressed_length = u16::try_from(encoded.len()).map_err(|_| ModelFileError::TooLarge)?;
                    blob.extend_from_slice(&length.to_le_bytes());
                    blob.extend_from_slice(&compressed_length.to_le_bytes());
                    blob.extend_from_slice(&encoded);
                }
                None => {
                    blob.extend_from_slice(&length.to_le_bytes());
                    blob.extend_from_slice(&length.to_le_bytes());
                    blob.extend_from_slice(chunk);
                }
            }
        }
    } else {
        blob.extend_from_slice(content);
    }
    if error_code {
        blob.extend_from_slice(&crc32(&blob).to_le_bytes());
    }
    Ok(blob)
}

fn align_up(value: usize, alignment: usize) -> Result<usize> {
    let remainder = value % alignment;
    if remainder == 0 { Ok(value) } else { value.checked_add(alignment - remainder).ok_or(ModelFileError::TooLarge) }
}

fn build_vdir(entries: &[VdirEntry], blobs: &[Vec<u8>], offsets: &[usize]) -> Result<String> {
    let mut xml = String::from("<VirtualDirectory>");
    for (index, entry) in entries.iter().enumerate() {
        let blob = blobs.get(index).ok_or_else(|| ModelFileError::Corrupt("vdir blob mismatch".into()))?;
        let offset = offsets.get(index).ok_or_else(|| ModelFileError::Corrupt("vdir offset mismatch".into()))?;
        xml.push_str("<BackupFile><Path>");
        xml.push_str(&esc(&entry.path));
        xml.push_str("</Path><Size>");
        xml.push_str(&blob.len().to_string());
        xml.push_str("</Size><m_cbOffsetHeader>");
        xml.push_str(&offset.to_string());
        xml.push_str("</m_cbOffsetHeader><Delete>");
        xml.push_str(&esc(&entry.delete));
        xml.push_str("</Delete><CreatedTimestamp>");
        xml.push_str(&esc(&entry.created));
        xml.push_str("</CreatedTimestamp><Access>");
        xml.push_str(&esc(&entry.access));
        xml.push_str("</Access><LastWriteTime>");
        xml.push_str(&esc(&entry.last_write));
        xml.push_str("</LastWriteTime></BackupFile>");
    }
    xml.push_str("</VirtualDirectory>");
    Ok(xml)
}

fn rebuild(header: &Header, entries: &[VdirEntry], blobs: &[Vec<u8>]) -> Result<Vec<u8>> {
    let mut offsets = Vec::with_capacity(entries.len());
    // The files section starts where the container put it (page aligned); the header records
    // that offset, so a rebuild keeps the two in agreement whatever the source declared.
    let data_start = align_up(header.data_offset.max(PAGE_SIZE), PAGE_SIZE)?;
    let mut position = data_start;
    for blob in blobs {
        offsets.push(position);
        position = position.checked_add(blob.len()).ok_or(ModelFileError::TooLarge)?;
    }
    let vdir_offset = align_up(position, PAGE_SIZE)?;
    let vdir_xml = build_vdir(entries, blobs, &offsets)?;
    let vdir_bytes = encode_utf16(&vdir_xml);
    if vdir_bytes.len() > MAX_VDIR_BYTES {
        return Err(ModelFileError::TooLarge);
    }

    let mut header_xml = replace_tag_text(&header.xml, "m_cbOffsetHeader", &vdir_offset.to_string())?;
    header_xml = replace_tag_text(&header_xml, "DataSize", &vdir_bytes.len().to_string())?;
    header_xml = replace_tag_text(&header_xml, "Files", &entries.len().to_string())?;
    header_xml = replace_tag_text(&header_xml, "m_cbOffsetData", &data_start.to_string())?;
    let header_bytes = encode_utf16(&header_xml);
    if header_bytes.len() + 72 > PAGE_SIZE {
        return Err(ModelFileError::Corrupt("header no longer fits in one page".into()));
    }

    let total = align_up(vdir_offset.checked_add(vdir_bytes.len()).ok_or(ModelFileError::TooLarge)?, PAGE_SIZE)?;
    if total > MAX_CONTAINER_BYTES {
        return Err(ModelFileError::TooLarge);
    }
    let mut output = Vec::with_capacity(total);
    output.extend_from_slice(&[0xFF, 0xFE]);
    output.extend_from_slice(&encode_utf16(SIGNATURE));
    output.extend_from_slice(&header_bytes);
    output.resize(PAGE_SIZE, 0);
    // A files section that starts past the first page is preceded by zero padding.
    output.resize(data_start, 0);
    for (index, blob) in blobs.iter().enumerate() {
        let expected = offsets.get(index).copied().ok_or_else(|| ModelFileError::Corrupt("file offset mismatch".into()))?;
        if output.len() != expected {
            return Err(ModelFileError::Corrupt("file layout is not contiguous".into()));
        }
        output.extend_from_slice(blob);
    }
    if output.len() > vdir_offset {
        return Err(ModelFileError::Corrupt("files section overlaps the virtual directory".into()));
    }
    output.resize(vdir_offset, 0);
    output.extend_from_slice(&vdir_bytes);
    output.resize(total, 0);
    Ok(output)
}

fn update_log_content(content: &[u8], storage_path: &str, new_size: usize) -> Result<Option<Vec<u8>>> {
    let text = decode_utf16(content.strip_prefix(&[0xFF, 0xFE]).unwrap_or(content), true)?;
    let mut changed = false;
    let mut output = String::with_capacity(text.len());
    let mut cursor = 0usize;
    // `script_from_log` parses the log as XML and matches by local element name, so a namespace
    // prefix cannot hide an entry; match the same way here.
    while let Some((start, _, _, end)) = find_element_span(&text, cursor, "BackupFile") {
        let block = text.get(start..end).ok_or_else(|| ModelFileError::Corrupt("LOG entry bounds".into()))?;
        // The reader XML-decodes the `StoragePath` text (`&#83;CRIPT` reads as `SCRIPT`); do the
        // same or a size-changing rewrite returns a container with a stale log Size.
        let is_target = find_element_span(block, 0, "StoragePath")
            .and_then(|(_, open_end, close_start, _)| block.get(open_end..close_start))
            .is_some_and(|raw| decode_storage_path(raw) == storage_path.trim());
        if is_target {
            let Some(updated) = replace_element_text(block, "Size", &new_size.to_string()) else {
                return Err(ModelFileError::Corrupt(format!("the LOG entry for {storage_path} has no Size element")));
            };
            output.push_str(text.get(cursor..start).ok_or_else(|| ModelFileError::Corrupt("LOG bounds".into()))?);
            output.push_str(&updated);
            cursor = end;
            changed = true;
            continue;
        }
        output.push_str(text.get(cursor..end).ok_or_else(|| ModelFileError::Corrupt("LOG bounds".into()))?);
        cursor = end;
    }
    output.push_str(text.get(cursor..).ok_or_else(|| ModelFileError::Corrupt("LOG bounds".into()))?);
    if !changed {
        return Ok(None);
    }
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend_from_slice(&encode_utf16(&output));
    Ok(Some(bytes))
}

/// The next `<[prefix:]name …>…</[prefix:]name>` element: `(start, inner_start, inner_end, end)`.
fn find_element_span(text: &str, from: usize, name: &str) -> Option<(usize, usize, usize, usize)> {
    let mut cursor = from;
    while let Some((open_start, open_end)) = find_tag(text, cursor, name, false) {
        if let Some((close_start, close_end)) = find_tag(text, open_end, name, true) {
            return Some((open_start, open_end, close_start, close_end));
        }
        cursor = open_end;
    }
    None
}

/// The next `<[prefix:]name …>` (or `</…>`) tag whose local name is `name`: `(start, after '>')`.
fn find_tag(text: &str, from: usize, name: &str, closing: bool) -> Option<(usize, usize)> {
    let mut search = from;
    while let Some(at) = text.get(search..)?.find('<') {
        let start = search + at;
        let body = text.get(start..)?;
        let after = if closing { body.strip_prefix("</") } else { body.strip_prefix('<') };
        if let Some(after) = after
            && !after.starts_with('!')
            && !after.starts_with('?')
        {
            let name_len = after.find(|c: char| c.is_whitespace() || c == '>' || c == '/').unwrap_or(after.len());
            let tag = after.get(..name_len)?;
            let local = tag.rsplit(':').next().unwrap_or(tag);
            if local.eq_ignore_ascii_case(name)
                && let Some(offset) = after.find('>')
            {
                return Some((start, start + (body.len() - after.len()) + offset + 1));
            }
        }
        search = start + 1;
    }
    None
}

/// `element` with the text of its `<[prefix:]name>` child replaced; `None` when it has none.
fn replace_element_text(element: &str, name: &str, value: &str) -> Option<String> {
    let (_, inner_start, inner_end, _) = find_element_span(element, 0, name)?;
    let mut out = String::with_capacity(element.len() + value.len());
    out.push_str(element.get(..inner_start)?);
    out.push_str(value);
    out.push_str(element.get(inner_end..)?);
    Some(out)
}

// ---------------------------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------------------------

/// Returns `true` when `data` starts with the Spreadsheet Data Model signature.
pub fn is_model_file(data: &[u8]) -> bool {
    data.len() >= 72
        && data.first().copied() == Some(0xFF)
        && data.get(1).copied() == Some(0xFE)
        && decode_utf16(data.get(2..72).unwrap_or_default(), true).is_ok_and(|signature| signature == SIGNATURE)
}

/// Reads the measure definitions from a `xl/model/item.data` stream.
///
/// The returned order is the order of the `CREATE MEASURE` statements in the cube's MDX script.
/// A model without user measures yields an empty vector.
pub fn read_measures(data: &[u8]) -> Result<Vec<ModelMeasure>> {
    let container = Container::parse(data)?;
    let Some(index) = container.measure_script_index()? else {
        return Ok(Vec::new());
    };
    let entry = container.entries.get(index).ok_or_else(|| ModelFileError::Corrupt("script index".into()))?;
    let content = container.decode_entry(entry)?;
    let text = content_text(&content);
    measures_from_script(&text)
}

/// Rejects a measure the stored script could not represent: `measure_command` would write
/// `CREATE MEASURE 'T'[]=` or an empty formula, which Excel cannot parse.
///
/// Both public writers call this, so [`write_measures`] and
/// [`crate::model_file::write_model`] enforce the same rules for the same type.
pub(super) fn validate_measures(measures: &[ModelMeasure]) -> Result<()> {
    let mut seen = std::collections::BTreeSet::new();
    for measure in measures {
        if measure.name.trim().is_empty() || measure.table.trim().is_empty() {
            return Err(ModelFileError::InvalidMeasure("table and name must not be empty".into()));
        }
        if measure.formula.trim().is_empty() {
            return Err(ModelFileError::InvalidMeasure(format!("measure {} has an empty formula", measure.name)));
        }
        // `measure_statement` frames the formula as `=…\n;`: a top-level `;` would end the
        // statement early (the rest reads as a stray statement), and an unclosed string, bracket
        // or block comment would swallow the terminator. Either way the stored script would not
        // read back as the formula that was written.
        let (end, open) = scan_statement(measure.formula.as_bytes(), 0);
        if end != measure.formula.len() || open {
            return Err(ModelFileError::InvalidMeasure(format!(
                "measure {} has a formula that does not fit the script framing (a top-level ';' or an unclosed string, bracket or comment)",
                measure.name
            )));
        }
        // Analysis Services resolves member names case-insensitively, so `Net` and `net` are the
        // same measure: a script declaring both is refused by the engine, not written.
        if !seen.insert(measure.name.to_lowercase()) {
            return Err(ModelFileError::InvalidMeasure(format!("measure {} is declared twice", measure.name)));
        }
    }
    Ok(())
}

/// Rewrites the model's measure definitions and returns a complete replacement stream.
///
/// All files other than the cube's MDX script keep their original stored bytes (including their
/// CRC trailers). The script is re-encoded as verbatim xpress8 chunks, the backup log's size for
/// the script is updated, and the virtual directory and header offsets are recomputed. The
/// result remains page aligned.
pub fn write_measures(data: &[u8], measures: &[ModelMeasure]) -> Result<Vec<u8>> {
    validate_measures(measures)?;
    let container = Container::parse(data)?;
    let script_index = container.measure_script_index()?.ok_or(ModelFileError::NoMeasureScript)?;
    let script_entry = container.entries.get(script_index).ok_or_else(|| ModelFileError::Corrupt("script index".into()))?;
    let script_content = container.decode_entry(script_entry)?;
    let script_text = content_text(&script_content);
    let new_xml = rewrite_script(&script_text, measures)?;
    let new_script_blob = encode_file(new_xml.as_bytes(), container.header.apply_compression, container.header.error_code)?;

    let mut blobs: Vec<Vec<u8>> = Vec::with_capacity(container.entries.len());
    for (index, entry) in container.entries.iter().enumerate() {
        if index == script_index {
            blobs.push(new_script_blob.clone());
        } else {
            blobs.push(container.entry_bytes(entry)?.to_vec());
        }
    }

    // Keep the backup log's per-file Size in sync with the rewritten script. A log that cannot be
    // decoded is an error: skipping it would leave the script's old Size in a container that is
    // otherwise rebuilt around the new one.
    if let Some(log_index) = container.entries.iter().position(|entry| entry.path.eq_ignore_ascii_case("LOG")) {
        let log_content = container.decode_entry(&container.entries[log_index])?;
        if let Some(updated) = update_log_content(&log_content, &script_entry.path, new_xml.len())? {
            let blob = encode_file(&updated, false, container.header.error_code)?;
            if let Some(slot) = blobs.get_mut(log_index) {
                *slot = blob;
            }
        }
    }

    rebuild(&container.header, &container.entries, &blobs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn abc_stream() -> Vec<u8> {
        // [MS-XCA] section "LZ77": 300 bytes of "abc" compressed with Plain LZ77.
        vec![0xff, 0xff, 0xff, 0x1f, 0x61, 0x62, 0x63, 0x17, 0x00, 0x0f, 0xff, 0x26, 0x01]
    }

    #[test]
    fn decodes_the_ms_xca_plain_lz77_example() -> Result<()> {
        let decoded = xpress_decompress(&abc_stream(), 300)?;
        assert_eq!(decoded.len(), 300);
        assert!(decoded.chunks(3).all(|chunk| chunk == b"abc"));
        Ok(())
    }

    #[test]
    fn decodes_literal_only_stream() {
        // Four zero flag bytes followed by 32 literals.
        let mut stream = vec![0u8; 4];
        stream.extend_from_slice(b"0123456789abcdef0123456789abcdef");
        let decoded = xpress_decompress(&stream, 32);
        assert_eq!(decoded.as_deref(), Ok(b"0123456789abcdef0123456789abcdef".as_slice()));
    }

    #[test]
    fn rejects_truncated_stream() {
        let error = xpress_decompress(&[0x00], 4);
        assert!(error.is_err());
    }

    #[test]
    fn crc_matches_known_vector() {
        // CRC-32/MPEG-2 of "123456789" is 0x0376E6E7.
        assert_eq!(crc32(b"123456789"), 0xFC89_1918);
    }

    /// A container with one entry per `(path, text)` pair, in the order given.
    fn container_with(entries: &[(&str, &str)]) -> Result<Vec<u8>> {
        let header_xml = "<BackupLog><BackupRestoreSyncVersion>150</BackupRestoreSyncVersion><Fault>false</Fault><faultcode>43981</faultcode><ErrorCode>true</ErrorCode><EncryptionFlag>false</EncryptionFlag><EncryptionKey>6</EncryptionKey><ApplyCompression>true</ApplyCompression><m_cbOffsetHeader>4096</m_cbOffsetHeader><DataSize>0</DataSize><Files>1</Files><ObjectID>00000000-0000-0000-0000-000000000000</ObjectID><m_cbOffsetData>4096</m_cbOffsetData></BackupLog>".to_string();
        let header = Header {
            xml: header_xml,
            error_code: true,
            apply_compression: true,
            data_offset: PAGE_SIZE,
            vdir_offset: PAGE_SIZE,
            vdir_size: 0,
            files: entries.len(),
        };
        let mut vdir = Vec::with_capacity(entries.len());
        let mut blobs = Vec::with_capacity(entries.len());
        for (path, text) in entries {
            vdir.push(VdirEntry {
                path: (*path).to_string(),
                size: 0,
                offset: PAGE_SIZE,
                delete: "false".to_string(),
                created: "0".to_string(),
                access: "0".to_string(),
                last_write: "0".to_string(),
            });
            blobs.push(encode_file(text.as_bytes(), true, true)?);
        }
        rebuild(&header, &vdir, &blobs)
    }

    fn synthetic_container(script: &str) -> Result<Vec<u8>> {
        container_with(&[("SCRIPT", script)])
    }

    /// The decoded MDX script of `data`.
    fn script_text(data: &[u8]) -> Result<String> {
        let container = Container::parse(data)?;
        let index = container.measure_script_index()?.ok_or_else(|| ModelFileError::Corrupt("script".into()))?;
        let entry = container.entries.get(index).ok_or_else(|| ModelFileError::Corrupt("script".into()))?;
        let content = container.decode_entry(entry)?;
        Ok(content_text(&content).into_owned())
    }

    #[test]
    fn reads_and_writes_measures_round_trip() -> Result<()> {
        let script = "<Load xmlns=\"http://schemas.microsoft.com/analysisservices/2003/engine\"><ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands><Command><Text>CALCULATE;</Text></Command></Commands><CalculationProperties/></MdxScript></ObjectDefinition></Load>";
        let container = synthetic_container(script)?;
        assert!(read_measures(&container)?.is_empty());
        assert!(read_measures(&container)?.is_empty());
        assert!(matches!(read_measures(b"not a model"), Err(ModelFileError::Format(_)) | Err(ModelFileError::Corrupt(_))));
        // The script path is not the cube's MdxScript file name; the fallback scan still finds
        // the document and the writer operates on it.
        let measure = ModelMeasure {
            table: "Sales".to_string(),
            name: "Total Sales".to_string(),
            formula: "SUM(Sales[Amount])".to_string(),
            format: "0.00".to_string(),
        };
        let updated = write_measures(&container, std::slice::from_ref(&measure))?;
        let measures = read_measures(&updated)?;
        assert_eq!(measures, vec![measure]);
        Ok(())
    }

    /// The load wrapper every synthetic script uses (prefixed names, no default namespace).
    fn load(body: &str) -> String {
        format!("<Load xmlns:as=\"http://schemas.microsoft.com/analysisservices/2003/engine\">{body}</Load>")
    }

    #[test]
    fn finds_a_prefixed_script_and_skips_a_comment_candidate() -> Result<()> {
        // A file that merely mentions `<MdxScript>` in a comment must not be chosen as the script,
        // and a script written as `<as:MdxScript>` (no default namespace) must still be found when
        // the backup log cannot locate it.
        let comment = "<!-- the cube's <MdxScript> lives elsewhere -->";
        let script = load(
            "<as:ObjectDefinition><as:MdxScript><as:Name>MdxScript</as:Name><as:Commands><as:Command><as:Text>CREATE MEASURE 'Sales'[Net]=1;\n</as:Text></as:Command></as:Commands><as:CalculationProperties/></as:MdxScript></as:ObjectDefinition>",
        );
        let container = container_with(&[("COMMENT", comment), ("SCRIPT", &script)])?;
        let measures = read_measures(&container)?;
        assert_eq!(measures.len(), 1, "{measures:?}");
        assert_eq!(measures[0].name, "Net");
        Ok(())
    }

    #[test]
    fn replacements_keep_the_script_order() -> Result<()> {
        // Analysis Services executes calculations in order: replacing the measure must not move a
        // retained command in front of the measure it uses.
        let script = load(
            "<ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands>\
<Command><Text>CREATE MEASURE 'Sales'[A]=1;\n</Text></Command>\
<Command><Text>CALCULATE 'Sales'[A];\n</Text></Command></Commands>\
<CalculationProperties/></MdxScript></ObjectDefinition>",
        );
        let container = synthetic_container(&script)?;
        let measure =
            ModelMeasure { table: "Sales".to_string(), name: "A".to_string(), formula: "SUM(Sales[Amount])".to_string(), format: String::new() };
        let updated = write_measures(&container, std::slice::from_ref(&measure))?;
        let text = script_text(&updated)?;
        let replaced = text.find("SUM(Sales[Amount])").expect("the replacement");
        let command = text.find("CALCULATE").expect("the retained command");
        assert!(replaced < command, "the replacement must stay before the command that uses it: {text}");
        assert_eq!(read_measures(&updated)?, vec![measure.clone()]);
        // Resubmitting the same measure is stable: its position and the script's bytes do not move.
        let again = write_measures(&updated, std::slice::from_ref(&measure))?;
        assert_eq!(script_text(&again)?, text);
        Ok(())
    }

    #[test]
    fn generated_nodes_keep_the_scripts_namespace() -> Result<()> {
        // With `<as:>` names and no default namespace, generated elements must carry the prefix or
        // they land in no namespace and a local round trip misses the change.
        let script = load(
            "<as:ObjectDefinition><as:MdxScript><as:Name>MdxScript</as:Name><as:Commands><as:Command><as:Text>CALCULATE;</as:Text></as:Command></as:Commands><as:CalculationProperties/></as:MdxScript></as:ObjectDefinition>",
        );
        let container = synthetic_container(&script)?;
        let measure = ModelMeasure {
            table: "Sales".to_string(),
            name: "Net".to_string(),
            formula: "SUM(Sales[Amount])".to_string(),
            format: "0.00".to_string(),
        };
        let updated = write_measures(&container, std::slice::from_ref(&measure))?;
        let text = script_text(&updated)?;
        for generated in ["<as:Command>", "<as:CalculationProperty>", "<as:FormatString>", "<as:CalculationReference>"] {
            assert!(text.contains(generated), "{generated} must keep the script namespace: {text}");
        }
        assert!(!text.contains("<Command>"), "an unprefixed generated element: {text}");
        // The format payload stays in no namespace, as Excel writes it.
        assert!(text.contains("<Format "), "{text}");
        assert_eq!(read_measures(&updated)?, vec![measure]);
        Ok(())
    }

    #[test]
    fn retained_measures_keep_their_property_fields() -> Result<()> {
        let script = load(
            "<ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands>\
<Command><Text>CREATE MEASURE 'Sales'[Net]=1;\n</Text></Command></Commands>\
<CalculationProperties><CalculationProperty><CalculationReference>[Net]</CalculationReference>\
<Description>the net</Description><DisplayFolder>Reporting</DisplayFolder><FormatString>'0.0'</FormatString>\
<Annotations><Annotation><Name>Format</Name><Value><Format Format=\"NumberDecimal\" Accuracy=\"1\" xmlns=\"\"/></Value></Annotation></Annotations>\
</CalculationProperty></CalculationProperties></MdxScript></ObjectDefinition>",
        );
        let container = synthetic_container(&script)?;
        // The caller edits the formula: the fields it cannot express survive, and the empty format
        // means General, so it resets the stored string and annotation instead of leaving them.
        let generalized =
            ModelMeasure { table: "Sales".to_string(), name: "Net".to_string(), formula: "SUM(Sales[Amount])".to_string(), format: String::new() };
        let updated = write_measures(&container, std::slice::from_ref(&generalized))?;
        let text = script_text(&updated)?;
        assert!(text.contains("<DisplayFolder>Reporting</DisplayFolder>"), "{text}");
        assert!(text.contains("<Description>the net</Description>"), "{text}");
        assert!(text.contains("<FormatString>&apos;&apos;</FormatString>"), "an empty format resets the measure to General: {text}");
        assert!(text.contains("<Format Format=\"General\" xmlns=\"\"/>"), "the annotation follows the reset: {text}");
        assert!(!text.contains("Accuracy"), "the old number kind is gone: {text}");
        assert_eq!(read_measures(&updated)?, vec![generalized.clone()]);
        // A supplied format updates the string and the annotation together.
        let reformatted = ModelMeasure { format: "0.0000".to_string(), ..generalized };
        let updated = write_measures(&updated, std::slice::from_ref(&reformatted))?;
        let text = script_text(&updated)?;
        assert!(text.contains("<FormatString>&apos;0.0000&apos;</FormatString>"), "{text}");
        assert!(text.contains("Accuracy=\"4\""), "the annotation follows the format: {text}");
        assert!(text.contains("<DisplayFolder>Reporting</DisplayFolder>"), "{text}");
        assert_eq!(read_measures(&updated)?, vec![reformatted]);
        Ok(())
    }

    #[test]
    fn properties_of_kept_calculations_survive_a_measure_edit() -> Result<()> {
        // The property filter dropped everything that did not name a caller measure, including
        // the `__No measures defined` member the writer itself keeps from a `CREATE MEMBER`
        // command: the member stayed but its Visible/format/annotations were lost.
        let script = load(
            "<ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands>\
<Command><Text>CREATE MEASURE 'Sales'[Old]=1;\n</Text></Command>\
<Command><Text>CREATE MEMBER CURRENTCUBE.Measures.[__No measures defined] AS 1;\n</Text></Command></Commands>\
<CalculationProperties>\
<CalculationProperty><CalculationReference>[Old]</CalculationReference><FormatString>'0.0'</FormatString></CalculationProperty>\
<CalculationProperty><CalculationReference>Measures.[__No measures defined]</CalculationReference><FormatString>'0'</FormatString></CalculationProperty>\
</CalculationProperties></MdxScript></ObjectDefinition>",
        );
        let container = synthetic_container(&script)?;
        let measure =
            ModelMeasure { table: "Sales".to_string(), name: "Net".to_string(), formula: "SUM(Sales[Amount])".to_string(), format: String::new() };
        let updated = write_measures(&container, std::slice::from_ref(&measure))?;
        let text = script_text(&updated)?;
        assert!(text.contains("CREATE MEMBER"), "the non-measure command is kept: {text}");
        assert!(
            text.contains("<CalculationReference>Measures.[__No measures defined]</CalculationReference>"),
            "a kept calculation keeps its property: {text}"
        );
        assert!(!text.contains("<CalculationReference>[Old]</CalculationReference>"), "the removed measure's property is dropped: {text}");
        assert!(!text.contains("[Old]"), "the removed measure is gone: {text}");
        assert_eq!(read_measures(&updated)?, vec![measure]);
        Ok(())
    }

    #[test]
    fn a_removed_measure_drops_its_property_whatever_the_case() -> Result<()> {
        // Analysis Services matches member names case-insensitively, so `[NET]` is the property of
        // the declared `Net`: removing the measure must remove the property even though the script
        // spells them differently, while a property naming no removed measure survives.
        let script = load(
            "<ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands>\
<Command><Text>CREATE MEASURE 'Sales'[Net]=1;\n</Text></Command></Commands>\
<CalculationProperties>\
<CalculationProperty><CalculationReference>[NET]</CalculationReference><FormatString>'0.0'</FormatString></CalculationProperty>\
<CalculationProperty><CalculationReference>[Kept]</CalculationReference><FormatString>'0'</FormatString></CalculationProperty>\
</CalculationProperties></MdxScript></ObjectDefinition>",
        );
        let container = synthetic_container(&script)?;
        let updated = write_measures(&container, &[])?;
        let text = script_text(&updated)?;
        assert!(!text.contains("[NET]"), "the property of the removed measure is dropped whatever its case: {text}");
        assert!(text.contains("<CalculationReference>[Kept]</CalculationReference>"), "a property that matches no removed measure survives: {text}");
        Ok(())
    }

    #[test]
    fn a_case_only_rename_keeps_the_position_and_the_property() -> Result<()> {
        // Analysis Services resolves member names case-insensitively, so resubmitting `Net` as
        // `net` edits one measure, it does not remove and add one: the statement is replaced in
        // place, and the calculation property keeps the fields the caller cannot express.
        let script = load(
            "<ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands>\
<Command><Text>CREATE MEASURE 'Sales'[Net]=1;\nCREATE MEASURE 'Sales'[Later]=2;\n</Text></Command></Commands>\
<CalculationProperties>\
<CalculationProperty><CalculationReference>[NET]</CalculationReference><Description>the net</Description>\
<DisplayFolder>Reporting</DisplayFolder><FormatString>'0.0'</FormatString></CalculationProperty>\
</CalculationProperties></MdxScript></ObjectDefinition>",
        );
        let container = synthetic_container(&script)?;
        let measures = vec![
            ModelMeasure {
                table: "Sales".to_string(),
                name: "net".to_string(),
                formula: "SUM(Sales[Amount])".to_string(),
                format: "0.0".to_string(),
            },
            ModelMeasure { table: "Sales".to_string(), name: "Later".to_string(), formula: "3".to_string(), format: String::new() },
        ];
        let updated = write_measures(&container, &measures)?;
        let text = script_text(&updated)?;
        assert!(!text.contains("[Net]=1"), "the old spelling is replaced, not left behind: {text}");
        let renamed = text.find("[net]=SUM(Sales[Amount])").expect("the resubmitted measure");
        let later = text.find("[Later]=3").expect("the second measure");
        assert!(renamed < later, "the rename keeps the execution position: {text}");
        assert_eq!(text.matches("CREATE MEASURE").count(), 2, "one declaration per measure: {text}");
        assert!(text.contains("<CalculationReference>[NET]</CalculationReference>"), "the property keeps its reference: {text}");
        assert!(text.contains("<Description>the net</Description>"), "the property fields survive the rename: {text}");
        assert!(text.contains("<DisplayFolder>Reporting</DisplayFolder>"), "{text}");
        assert_eq!(read_measures(&updated)?, measures, "the format is read back through the case-mismatched reference");
        Ok(())
    }

    #[test]
    fn resubmitted_measures_keep_the_comment_above_them() -> Result<()> {
        // Excel writes the Power Pivot header above the first measure; a user comment between the
        // header and the statement must survive the rewrite, and so must the header — the measure
        // is replaced in place, so nothing writes a second copy of it.
        let script = load(
            "<ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands><Command><Text>\
----------------------------------------------------------
-- PowerPivot measures command (do not modify manually) --
----------------------------------------------------------

// quarterly rollup
CREATE MEASURE 'Sales'[Net]=1;\n</Text></Command></Commands><CalculationProperties/></MdxScript></ObjectDefinition>",
        );
        let container = synthetic_container(&script)?;
        let measure =
            ModelMeasure { table: "Sales".to_string(), name: "Net".to_string(), formula: "SUM(Sales[Amount])".to_string(), format: String::new() };
        let updated = write_measures(&container, std::slice::from_ref(&measure))?;
        let text = script_text(&updated)?;
        assert!(text.contains("// quarterly rollup"), "the user comment survives: {text}");
        let comment = text.find("// quarterly rollup").expect("comment");
        let statement = text.find("SUM(Sales[Amount])").expect("the replacement");
        assert!(comment < statement, "the comment stays above the measure: {text}");
        assert_eq!(text.matches("PowerPivot measures command").count(), 1, "the command keeps its header, once: {text}");
        let header = text.find("PowerPivot measures command").expect("header");
        assert!(header < comment, "the header stays above the measures: {text}");
        assert_eq!(read_measures(&updated)?, vec![measure.clone()]);
        // A second write is stable: the comment is not duplicated and the script bytes do not move.
        let twice = write_measures(&updated, std::slice::from_ref(&measure))?;
        assert_eq!(script_text(&twice)?, text);
        Ok(())
    }

    #[test]
    fn duplicate_measure_names_are_rejected() -> Result<()> {
        // Analysis Services compares member names case-insensitively, so two `Net` entries used to
        // append a second `CREATE MEASURE` the engine refuses to load.
        let script = "<Load xmlns=\"http://schemas.microsoft.com/analysisservices/2003/engine\"><ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands/><CalculationProperties/></MdxScript></ObjectDefinition></Load>";
        let container = synthetic_container(script)?;
        let measures = vec![
            ModelMeasure { table: "Sales".to_string(), name: "Net".to_string(), formula: "1".to_string(), format: String::new() },
            ModelMeasure { table: "Sales".to_string(), name: "net".to_string(), formula: "2".to_string(), format: String::new() },
        ];
        match write_measures(&container, &measures) {
            Err(ModelFileError::InvalidMeasure(message)) => assert!(message.contains("declared twice"), "{message}"),
            other => panic!("expected InvalidMeasure, got {other:?}"),
        }
        Ok(())
    }

    #[test]
    fn formulas_that_do_not_survive_the_statement_framing_are_rejected() -> Result<()> {
        // The stored statement is `CREATE MEASURE …=FORMULA\n;`. A top-level `;` in the formula
        // ended it early, leaving a stray statement, and an unclosed quote/bracket/comment
        // swallowed the terminator; both read back as a different formula than was written.
        let script = "<Load xmlns=\"http://schemas.microsoft.com/analysisservices/2003/engine\"><ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands/><CalculationProperties/></MdxScript></ObjectDefinition></Load>";
        let container = synthetic_container(script)?;
        for formula in ["1;2", "1 + \"abc", "1 + [Unclosed", "1 /* comment"] {
            let measure = ModelMeasure { table: "Sales".to_string(), name: "Net".to_string(), formula: formula.to_string(), format: String::new() };
            match write_measures(&container, std::slice::from_ref(&measure)) {
                Err(ModelFileError::InvalidMeasure(message)) => assert!(message.contains("framing"), "{formula:?}: {message}"),
                other => panic!("expected InvalidMeasure for {formula:?}, got {other:?}"),
            }
        }
        // A `;` inside a string is part of the formula and survives the framing.
        let measure = ModelMeasure { table: "Sales".to_string(), name: "Semi".to_string(), formula: "\"a;b\"".to_string(), format: String::new() };
        let updated = write_measures(&container, std::slice::from_ref(&measure))?;
        assert_eq!(read_measures(&updated)?, vec![measure]);
        Ok(())
    }

    #[test]
    fn bracketed_names_keep_their_spaces() -> Result<()> {
        // `[ Net ]` names the measure ` Net `: normalizing the reference must not trim inside the
        // brackets, or the format lookup misses and the measure reads back as General.
        let script = load("<ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands/><CalculationProperties/></MdxScript></ObjectDefinition>");
        let container = synthetic_container(&script)?;
        let measure = ModelMeasure { table: "Sales".to_string(), name: " Net ".to_string(), formula: "1".to_string(), format: "0.00".to_string() };
        let updated = write_measures(&container, std::slice::from_ref(&measure))?;
        assert_eq!(normalize_reference("[ Net ]"), " Net ");
        assert_eq!(read_measures(&updated)?, vec![measure]);
        Ok(())
    }

    #[test]
    fn formulas_ending_in_a_line_comment_round_trip() -> Result<()> {
        // The `;` terminator sits on its own line: written on the formula's line it would land
        // inside the trailing comment, so `read_measures` would read `// net;` as the formula and
        // every write/read cycle would corrupt it.
        let script = "<Load xmlns=\"http://schemas.microsoft.com/analysisservices/2003/engine\"><ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands><Command><Text>CALCULATE;</Text></Command></Commands><CalculationProperties/></MdxScript></ObjectDefinition></Load>";
        let container = synthetic_container(script)?;
        let measure = ModelMeasure {
            table: "Sales".to_string(),
            name: "Net".to_string(),
            formula: "SUM(Sales[Amount]) // net".to_string(),
            format: String::new(),
        };
        let updated = write_measures(&container, std::slice::from_ref(&measure))?;
        assert_eq!(read_measures(&updated)?, vec![measure.clone()]);
        // A second cycle must be a no-op, not another appended terminator.
        let twice = write_measures(&updated, std::slice::from_ref(&measure))?;
        assert_eq!(read_measures(&twice)?, vec![measure]);
        Ok(())
    }

    #[test]
    fn mixed_commands_keep_their_non_measure_statements() -> Result<()> {
        // `CALCULATE;` shares the Power Pivot command with the measures; rewriting must not drop
        // it along with the measure statements it replaces.
        let script = "<Load xmlns=\"http://schemas.microsoft.com/analysisservices/2003/engine\"><ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands><Command><Text>CALCULATE;\nCREATE MEASURE 'Sales'[Old]=1;\n</Text></Command></Commands><CalculationProperties/></MdxScript></ObjectDefinition></Load>";
        let container = synthetic_container(script)?;
        let measure =
            ModelMeasure { table: "Sales".to_string(), name: "Net".to_string(), formula: "SUM(Sales[Amount])".to_string(), format: String::new() };
        let updated = write_measures(&container, std::slice::from_ref(&measure))?;
        let reread = Container::parse(&updated)?;
        let index = reread.measure_script_index()?.ok_or_else(|| ModelFileError::Corrupt("script".into()))?;
        let entry = reread.entries.get(index).ok_or_else(|| ModelFileError::Corrupt("script".into()))?;
        let content = reread.decode_entry(entry)?;
        let text = content_text(&content);
        assert!(text.contains("CALCULATE;"), "{text}");
        assert!(!text.contains("[Old]"), "the replaced measure must be gone: {text}");
        assert_eq!(read_measures(&updated)?, vec![measure]);
        Ok(())
    }

    #[test]
    fn dash_line_comments_do_not_swallow_the_terminator() -> Result<()> {
        // `--` is a line comment in DAX, but only `//` and `/* */` were skipped. An apostrophe in
        // the comment opened a string literal, the `;` on the next line was swallowed, and every
        // write/read cycle appended another terminator to the stored formula.
        let text = "CREATE MEASURE 'Sales'[Net]=SUM(Sales[Amount]) -- don't\n;\n";
        let parsed = parse_measure_statements(text)?;
        assert_eq!(parsed.len(), 1);
        let parsed_measure = parsed.first().ok_or_else(|| ModelFileError::Corrupt("measure".into()))?;
        assert_eq!(parsed_measure.formula, "SUM(Sales[Amount]) -- don't");

        let script = "<Load xmlns=\"http://schemas.microsoft.com/analysisservices/2003/engine\"><ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands><Command><Text>CALCULATE;</Text></Command></Commands><CalculationProperties/></MdxScript></ObjectDefinition></Load>";
        let container = synthetic_container(script)?;
        let measure = ModelMeasure {
            table: "Sales".to_string(),
            name: "Net".to_string(),
            formula: "SUM(Sales[Amount]) -- don't".to_string(),
            format: String::new(),
        };
        let updated = write_measures(&container, std::slice::from_ref(&measure))?;
        assert_eq!(read_measures(&updated)?, vec![measure.clone()]);
        let twice = write_measures(&updated, std::slice::from_ref(&measure))?;
        assert_eq!(read_measures(&twice)?, vec![measure]);
        Ok(())
    }

    #[test]
    fn quoted_names_decode_as_utf8() {
        // Each UTF-8 byte used to become a separate Latin-1 character, which made every
        // non-ASCII table or measure name mojibake and broke the rewrite's old-name matching.
        let text = "CREATE MEASURE 'Ventes Été'[Marge brute €] = SUM('Ventes Été'[Montant])";
        let measures = parse_measure_statements(text).expect("parse");
        assert_eq!(measures.len(), 1);
        assert_eq!(measures[0].table, "Ventes Été");
        assert_eq!(measures[0].name, "Marge brute €");
        assert_eq!(measures[0].formula, "SUM('Ventes Été'[Montant])");

        // A doubled delimiter is still an escaped delimiter, not a terminator.
        assert_eq!(parse_quoted_table(b"'O''Brien'", 0), Some(("O'Brien".to_string(), 10)));
        assert_eq!(parse_quoted_table(b"[Amount]]]", 0), Some(("Amount]".to_string(), 10)));
        // Invalid UTF-8 is rejected instead of being lossily decoded.
        assert_eq!(parse_quoted_table(&[b'\'', 0xFF, b'\''], 0), None);
    }

    #[test]
    fn parser_survives_fuzzed_lengths() {
        for length in 0..128usize {
            let data = vec![0xAB; length];
            let _ = read_measures(&data);
        }
    }

    #[test]
    fn xml_text_preserves_quotes() -> Result<()> {
        let xml = "<a><b>CREATE MEASURE 'Sales'[X]=1;</b></a>";
        let root = parse_xml(xml)?;
        let serialized = serialize_xml(&root)?;
        let reparsed = parse_xml(&serialized)?;
        let text = reparsed.find_descendant("b").map(|node| node.text.clone()).ok_or_else(|| ModelFileError::Corrupt("missing b".into()))?;
        assert_eq!(text, "CREATE MEASURE 'Sales'[X]=1;");
        Ok(())
    }

    /// Opt-in local verification against a real workbook stream. Set
    /// `GRIDCRAFT_MODEL_FIXTURE` to an extracted `xl/model/item.data`; optionally set
    /// `GRIDCRAFT_MODEL_OUTPUT` to write a copy with an appended probe measure.
    #[test]
    fn fixture_round_trip_when_configured() -> Result<()> {
        let Ok(input_path) = std::env::var("GRIDCRAFT_MODEL_FIXTURE") else {
            return Ok(());
        };
        let data = std::fs::read(&input_path).map_err(|error| ModelFileError::Corrupt(format!("read fixture: {error}")))?;
        let measures = read_measures(&data)?;
        println!("fixture measures: {measures:?}");
        let Ok(output_path) = std::env::var("GRIDCRAFT_MODEL_OUTPUT") else {
            return Ok(());
        };
        let mut updated = measures.clone();
        updated.push(ModelMeasure {
            table: "Sales".to_string(),
            name: std::env::var("GRIDCRAFT_MODEL_PROBE_NAME").unwrap_or_else(|_| "Model File Probe".to_string()),
            formula: std::env::var("GRIDCRAFT_MODEL_PROBE_FORMULA").unwrap_or_else(|_| "SUM(Sales[Amount])".to_string()),
            format: std::env::var("GRIDCRAFT_MODEL_PROBE_FORMAT").unwrap_or_else(|_| "0.00".to_string()),
        });
        let bytes = write_measures(&data, &updated)?;
        std::fs::write(&output_path, &bytes).map_err(|error| ModelFileError::Corrupt(format!("write output: {error}")))?;
        let read_back = read_measures(&bytes)?;
        assert_eq!(read_back, updated);
        println!("wrote {} bytes to {output_path}", bytes.len());
        Ok(())
    }

    #[test]
    fn measure_parser_ignores_semicolons_in_strings() -> Result<()> {
        let text = "CREATE MEASURE 'Sales'[Semi]=\"a;b\" & SUM(Sales[Amount]);\n";
        let measures = parse_measure_statements(text)?;
        assert_eq!(measures.len(), 1);
        let measure = measures.first().ok_or_else(|| ModelFileError::Corrupt("measure".into()))?;
        assert_eq!(measure.name, "Semi");
        assert_eq!(measure.formula, "\"a;b\" & SUM(Sales[Amount])");
        Ok(())
    }

    #[test]
    fn encoded_storage_path_still_updates_the_log_size() -> Result<()> {
        // `script_from_log` matches via the XML-decoded `StoragePath` text, but
        // `update_log_content` used to compare the raw text — an entity-encoded path such as
        // `&#83;CRIPT` selects SCRIPT there and misses here, leaving a stale log Size.
        let content = [0xFF, 0xFE]
            .into_iter()
            .chain(encode_utf16("<BackupLog><BackupFile><Path>x</Path><StoragePath>&#83;CRIPT</StoragePath><Size>7</Size></BackupFile></BackupLog>"))
            .collect::<Vec<u8>>();
        let updated = update_log_content(&content, "SCRIPT", 42)?.ok_or_else(|| ModelFileError::Corrupt("the encoded path must match".into()))?;
        let text = decode_utf16(&updated[2..], true)?;
        assert!(text.contains("<StoragePath>&#83;CRIPT</StoragePath>"), "the stored bytes keep their encoding: {text}");
        assert!(text.contains("<Size>42</Size>"), "the size is updated for the decoded match: {text}");
        assert!(!text.contains("<Size>7</Size>"), "no stale size remains: {text}");
        Ok(())
    }

    #[test]
    fn a_prefixed_log_entry_is_updated_like_the_reader_matches_it() -> Result<()> {
        // `script_from_log` parses the log as XML and matches local names, so a prefixed entry is
        // the same entry; the text scan matched only the literal unprefixed spelling before.
        let content = [0xFF, 0xFE]
            .into_iter()
            .chain(encode_utf16(
                "<x:BackupLog xmlns:x=\"urn:x\"><x:BackupFile><x:Path>x</x:Path><x:StoragePath>SCRIPT</x:StoragePath><x:Size>7</x:Size></x:BackupFile></x:BackupLog>",
            ))
            .collect::<Vec<u8>>();
        let updated = update_log_content(&content, "SCRIPT", 42)?.ok_or_else(|| ModelFileError::Corrupt("the prefixed entry must match".into()))?;
        let text = decode_utf16(&updated[2..], true)?;
        assert!(text.contains("<x:Size>42</x:Size>"), "{text}");
        Ok(())
    }

    #[test]
    fn a_log_entry_without_a_size_is_an_error() {
        // Rebuilding with a stale size would corrupt the manifest, so the missing element is
        // reported instead of silently leaving the old size in place.
        let content = [0xFF, 0xFE]
            .into_iter()
            .chain(encode_utf16("<BackupLog><BackupFile><Path>x</Path><StoragePath>SCRIPT</StoragePath></BackupFile></BackupLog>"))
            .collect::<Vec<u8>>();
        assert!(matches!(update_log_content(&content, "SCRIPT", 42), Err(ModelFileError::Corrupt(_))));
    }

    #[test]
    fn a_measure_declaration_behind_a_comment_is_not_a_measure() -> Result<()> {
        // The script is scanned statement by statement: the comment mentions the keyword, and the
        // `CALCULATE` command after it must survive untouched.
        let script = "<Load xmlns=\"http://schemas.microsoft.com/analysisservices/2003/engine\"><ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands><Command><Text>-- CREATE MEASURE 'Sales'[Ghost]=1;\nCREATE MEASURE 'Sales'[Real]=SUM(Sales[Amount]);\nCALCULATE;\n/* CREATE MEASURE 'X'[Y]=2; */</Text></Command></Commands><CalculationProperties/></MdxScript></ObjectDefinition></Load>";
        let container = synthetic_container(script)?;
        let measures = read_measures(&container)?;
        assert_eq!(measures.len(), 1, "{measures:?}");
        assert_eq!(measures[0].name, "Real");
        Ok(())
    }

    #[test]
    fn a_retained_prefixed_property_is_not_prefixed_twice() -> Result<()> {
        // The property is read with its `as:` names; prefixing it again as if it were generated
        // wrote `<as:as:CalculationProperty>`, which no reader resolves.
        let script = load(
            "<as:ObjectDefinition><as:MdxScript><as:Name>MdxScript</as:Name><as:Commands><as:Command><as:Text>CREATE MEASURE 'Sales'[Net]=1;\n</as:Text></as:Command></as:Commands>\
<as:CalculationProperties><as:CalculationProperty><as:CalculationReference>[Net]</as:CalculationReference><as:DisplayFolder>Reporting</as:DisplayFolder>\
<as:Annotations><as:Annotation><as:Name>Format</as:Name><as:Value><Format Format=\"General\" xmlns=\"\"/></as:Value></as:Annotation></as:Annotations>\
</as:CalculationProperty></as:CalculationProperties></as:MdxScript></as:ObjectDefinition>",
        );
        let container = synthetic_container(&script)?;
        let measure = ModelMeasure { table: "Sales".to_string(), name: "Net".to_string(), formula: "2".to_string(), format: "0.00".to_string() };
        let updated = write_measures(&container, std::slice::from_ref(&measure))?;
        let text = script_text(&updated)?;
        assert!(!text.contains("as:as:"), "{text}");
        assert!(text.contains("<as:CalculationProperty>"), "{text}");
        assert!(text.contains("<as:DisplayFolder>Reporting</as:DisplayFolder>"), "the retained field keeps its one prefix: {text}");
        assert!(text.contains("<as:FormatString>"), "an element the update creates takes the property's prefix: {text}");
        assert_eq!(read_measures(&updated)?, vec![measure]);
        Ok(())
    }

    #[test]
    fn a_rewrite_keeps_the_scripts_declaration_comments_and_instructions() -> Result<()> {
        let script = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<!-- authored by hand -->\n{}",
            load(
                "<ObjectDefinition><MdxScript><Name>MdxScript</Name><!-- keep me --><Commands><Command><Text>CALCULATE;</Text></Command></Commands>\
<?app note?><CalculationProperties/></MdxScript></ObjectDefinition>"
            )
        );
        let container = synthetic_container(&script)?;
        let measure = ModelMeasure { table: "Sales".to_string(), name: "Net".to_string(), formula: "1".to_string(), format: String::new() };
        let updated = write_measures(&container, std::slice::from_ref(&measure))?;
        let text = script_text(&updated)?;
        assert!(text.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"), "{text}");
        for kept in ["<!-- authored by hand -->", "<!-- keep me -->", "<?app note?>"] {
            assert!(text.contains(kept), "{kept} must survive the rewrite: {text}");
        }
        assert_eq!(read_measures(&updated)?, vec![measure.clone()]);
        // A second rewrite is stable.
        let again = write_measures(&updated, std::slice::from_ref(&measure))?;
        assert_eq!(script_text(&again)?, text);
        Ok(())
    }

    #[test]
    fn a_malformed_measure_declaration_fails_the_write() -> Result<()> {
        // The reader refuses this statement; keeping it verbatim wrote a script that cannot be read
        // back while the write reported success.
        let script = load(
            "<ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands><Command><Text>CREATE MEASURE Sales[Net]=1;\n</Text></Command></Commands><CalculationProperties/></MdxScript></ObjectDefinition>",
        );
        let container = synthetic_container(&script)?;
        assert!(matches!(read_measures(&container), Err(ModelFileError::Corrupt(_))));
        let measure = ModelMeasure { table: "Sales".to_string(), name: "Other".to_string(), formula: "1".to_string(), format: String::new() };
        assert!(matches!(write_measures(&container, std::slice::from_ref(&measure)), Err(ModelFileError::Corrupt(_))));
        Ok(())
    }

    #[test]
    fn a_resubmitted_measure_updates_its_command_annotations() -> Result<()> {
        // The command's FullName/Table annotations describe its declaration: moving the measure to
        // another table or changing the case of its name must not leave them naming the old one.
        let script = load(
            "<ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands><Command><Text>CREATE MEASURE 'Sales'[Net]=1;\n</Text>\
<Annotations><Annotation><Name>FullName</Name><Value>Net</Value></Annotation><Annotation><Name>Table</Name><Value>Sales</Value></Annotation></Annotations>\
</Command></Commands><CalculationProperties/></MdxScript></ObjectDefinition>",
        );
        let container = synthetic_container(&script)?;
        let measure = ModelMeasure { table: "Orders".to_string(), name: "NET".to_string(), formula: "2".to_string(), format: String::new() };
        let updated = write_measures(&container, std::slice::from_ref(&measure))?;
        let text = script_text(&updated)?;
        assert!(text.contains("<Name>FullName</Name><Value>NET</Value>"), "{text}");
        assert!(text.contains("<Name>Table</Name><Value>Orders</Value>"), "{text}");
        assert_eq!(read_measures(&updated)?, vec![measure]);
        Ok(())
    }

    #[test]
    fn a_backup_log_that_cannot_be_decoded_fails_the_write() -> Result<()> {
        // An odd byte count is not UTF-16. Skipping the log left the script's old Size in it.
        let script = "<Load xmlns=\"http://schemas.microsoft.com/analysisservices/2003/engine\"><ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands/><CalculationProperties/></MdxScript></ObjectDefinition></Load>";
        let container = container_with(&[("LOG", "odd"), ("SCRIPT", script)])?;
        let measure = ModelMeasure { table: "Sales".to_string(), name: "Net".to_string(), formula: "1".to_string(), format: String::new() };
        assert!(matches!(write_measures(&container, std::slice::from_ref(&measure)), Err(ModelFileError::Corrupt(_))));
        Ok(())
    }

    /// `data` with the header's `m_cbOffsetData` set to `value`.
    fn with_data_offset(data: &[u8], value: usize) -> Result<Vec<u8>> {
        let mut data = data.to_vec();
        let raw = decode_utf16(&data[72..PAGE_SIZE], false)?;
        let end = raw.find("</BackupLog>").ok_or_else(|| ModelFileError::Corrupt("header".into()))? + "</BackupLog>".len();
        let start = raw.find("<m_cbOffsetData>").ok_or_else(|| ModelFileError::Corrupt("tag".into()))? + "<m_cbOffsetData>".len();
        let close = raw.find("</m_cbOffsetData>").ok_or_else(|| ModelFileError::Corrupt("tag".into()))?;
        let patched = format!("{}{value}{}", &raw[..start], &raw[close..end]);
        let bytes = encode_utf16(&patched);
        data[72..PAGE_SIZE].fill(0);
        data[72..72 + bytes.len()].copy_from_slice(&bytes);
        Ok(data)
    }

    #[test]
    fn a_files_section_inside_the_header_page_is_corrupt() -> Result<()> {
        let script = "<Load xmlns=\"http://schemas.microsoft.com/analysisservices/2003/engine\"><ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands/><CalculationProperties/></MdxScript></ObjectDefinition></Load>";
        let data = synthetic_container(script)?;
        for offset in [0, 72, PAGE_SIZE - 1] {
            assert!(matches!(read_measures(&with_data_offset(&data, offset)?), Err(ModelFileError::Corrupt(_))), "offset {offset}");
        }
        assert!(read_measures(&with_data_offset(&data, PAGE_SIZE)?).is_ok());
        Ok(())
    }

    #[test]
    fn a_files_section_past_the_first_page_survives_a_rewrite() -> Result<()> {
        // The files start one page later than usual: the reader accepted the container, and every
        // rebuild failed because it laid the files out from the first page regardless.
        let script = "<Load xmlns=\"http://schemas.microsoft.com/analysisservices/2003/engine\"><ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands/><CalculationProperties/></MdxScript></ObjectDefinition></Load>";
        let header_xml = "<BackupLog><ErrorCode>true</ErrorCode><ApplyCompression>true</ApplyCompression><m_cbOffsetHeader>0</m_cbOffsetHeader><DataSize>0</DataSize><Files>1</Files><m_cbOffsetData>8192</m_cbOffsetData></BackupLog>";
        let header = Header {
            xml: header_xml.to_string(),
            error_code: true,
            apply_compression: true,
            data_offset: 2 * PAGE_SIZE,
            vdir_offset: 0,
            vdir_size: 0,
            files: 1,
        };
        let entry = VdirEntry {
            path: "SCRIPT".to_string(),
            size: 0,
            offset: 0,
            delete: "false".to_string(),
            created: "0".to_string(),
            access: "0".to_string(),
            last_write: "0".to_string(),
        };
        let data = rebuild(&header, &[entry], &[encode_file(script.as_bytes(), true, true)?])?;
        let container = Container::parse(&data)?;
        assert_eq!(container.header.data_offset, 2 * PAGE_SIZE);
        assert_eq!(container.entries[0].offset, 2 * PAGE_SIZE, "the file sits where the header says the section starts");
        let measure = ModelMeasure { table: "Sales".to_string(), name: "Net".to_string(), formula: "1".to_string(), format: String::new() };
        let updated = write_measures(&data, std::slice::from_ref(&measure))?;
        assert_eq!(read_measures(&updated)?, vec![measure]);
        Ok(())
    }

    #[test]
    fn entry_ranges_must_stay_in_the_data_section_and_not_partially_overlap() {
        let entry = |path: &str, size: usize, offset: usize| VdirEntry {
            path: path.to_string(),
            size,
            offset,
            delete: "false".into(),
            created: "0".into(),
            access: "0".into(),
            last_write: "0".into(),
        };
        // Inside the section: a shared range is fine (the writer deduplicates identical files).
        assert!(validate_entry_ranges(&[entry("A", 16, 4096), entry("B", 16, 4096), entry("C", 16, 4112)], 4096, 8192).is_ok());
        // A file reaching into the virtual directory, starting at it, or before the data section.
        assert!(validate_entry_ranges(&[entry("A", 32, 8176)], 4096, 8192).is_err());
        assert!(validate_entry_ranges(&[entry("A", 32, 8192)], 4096, 8192).is_err());
        assert!(validate_entry_ranges(&[entry("A", 16, 0)], 4096, 8192).is_err());
        // A partial overlap hides one file's bytes inside another's.
        assert!(validate_entry_ranges(&[entry("A", 32, 4096), entry("B", 32, 4112)], 4096, 8192).is_err());
    }
}
