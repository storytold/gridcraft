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
use quick_xml::events::{BytesEnd, BytesStart, BytesText, Event};
use quick_xml::{Reader, Writer, XmlVersion};
use serde::{Deserialize, Serialize};

mod model_data;
mod model_io;
mod vertipaq;
pub mod xpress8;

pub use model_data::{ModelColumnData, ModelData, ModelRelationship, ModelTableData, RelationshipMultiplicity};
pub use model_io::{ModelColumnMetrics, column_metrics, file_contents, file_stored_contents, read_model, write_model};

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
/// and `format` the Excel number-format string (`""` for General).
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
}

impl XmlNode {
    fn local_name(&self) -> &str {
        local_name(&self.name)
    }

    fn child(&self, name: &str) -> Option<&XmlNode> {
        self.children.iter().find(|child| child.local_name() == name)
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

fn utf8(text: &str) -> Result<String> {
    Ok(text.to_string())
}

fn xml_error(error: impl std::fmt::Display) -> ModelFileError {
    ModelFileError::Corrupt(format!("XML parse error: {error}"))
}

fn parse_xml(xml: &str) -> Result<XmlNode> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut root: Option<XmlNode> = None;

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
            Ok(Event::Text(event)) => {
                let decoded = event.into_inner();
                let text = unescape(&decoded).map_err(xml_error)?;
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
            Ok(_) => {}
            Err(error) => return Err(xml_error(error)),
        }
    }

    if !stack.is_empty() {
        return Err(ModelFileError::Corrupt("unclosed XML element".into()));
    }
    root.ok_or_else(|| ModelFileError::Corrupt("empty XML document".into()))
}

fn start_node(event: &BytesStart<'_>) -> Result<XmlNode> {
    let name = utf8(event.name().as_ref())?;
    let mut attrs = Vec::new();
    for attribute in event.attributes().with_checks(false) {
        let attribute = attribute.map_err(xml_error)?;
        let key = utf8(attribute.key.as_ref())?;
        let value = attribute.normalized_value(XmlVersion::Implicit1_0).map_err(xml_error)?.into_owned();
        attrs.push((key, value));
    }
    Ok(XmlNode { name, attrs, text: String::new(), children: Vec::new() })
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

fn push_text_element(name: &str, text: &str) -> XmlNode {
    XmlNode { name: name.to_string(), attrs: Vec::new(), text: text.to_string(), children: Vec::new() }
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
        for entry in &entries {
            let end = entry.offset.checked_add(entry.size).ok_or_else(|| ModelFileError::Corrupt("file offset overflow".into()))?;
            // The data section ends where the virtual directory starts: a range that runs into the
            // directory (or past it) would read directory bytes as file content.
            if end > header.vdir_offset || entry.offset < header.data_offset {
                return Err(ModelFileError::Corrupt(format!("file {} lies outside the data section", entry.path)));
            }
        }
        // The files are stored serially inside the data section, so their ranges must be
        // disjoint. Two entries pointing at the same bytes would both pass the bounds and CRC
        // checks, and a repeated range can make the CRC work far larger than the input. The
        // check is on sorted ranges: a valid directory may list its entries out of offset order.
        let mut ranges: Vec<(usize, usize, usize)> =
            entries.iter().enumerate().map(|(index, entry)| (entry.offset, entry.offset.saturating_add(entry.size), index)).collect();
        ranges.sort_unstable();
        for pair in ranges.windows(2) {
            if pair[1].0 < pair[0].1 {
                return Err(ModelFileError::Corrupt(format!("files {} and {} overlap", entries[pair[0].2].path, entries[pair[1].2].path)));
            }
        }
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
            return raw_file_content(body, MAX_FILE_CONTENT);
        }
        // The partitions document and the backup log are stored as UTF-16 XML with a BOM rather
        // than in xpress8 chunks; the size limit still applies.
        if body.starts_with(&[0xFF, 0xFE]) {
            return raw_file_content(body, MAX_FILE_CONTENT);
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
        let mapped_error = match self.script_from_log_entries() {
            Ok(Some(index)) => return Ok(Some(index)),
            Ok(None) => None,
            Err(error) => Some(error),
        };
        for (index, entry) in self.entries.iter().enumerate() {
            if let Ok(content) = self.decode_entry(entry) {
                // The scan must match an actual `MdxScript` element, not the name prefix: an
                // earlier `<MdxScriptID>` would otherwise win, `read_measures` would return an
                // empty list and `write_measures` would refuse the rewrite. Parsing also lets
                // namespace-prefixed elements match, like the script reader does.
                let text = content_text(&content);
                if let Ok(root) = parse_xml(&text)
                    && root.find_descendant("MdxScript").is_some()
                {
                    return Ok(Some(index));
                }
            }
        }
        if let Some(error) = mapped_error {
            return Err(error);
        }
        Ok(None)
    }

    /// The script entry the backup log maps to, when the log is readable.
    ///
    /// Separate from [`Self::measure_script_index`] so the writer can tell a script the log
    /// selected (whose `Size` it must update) from one found by scanning the entries.
    fn script_from_log_entries(&self) -> Result<Option<usize>> {
        let Some(log_index) = self.entries.iter().position(|entry| entry.path.eq_ignore_ascii_case("LOG")) else { return Ok(None) };
        let Some(log_entry) = self.entries.get(log_index) else { return Ok(None) };
        let Ok(log_content) = self.decode_entry(log_entry) else { return Ok(None) };
        let Some(text) = log_text(&log_content).ok() else { return Ok(None) };
        let Some(root) = parse_xml(&text).ok() else { return Ok(None) };
        self.script_from_log(&root)
    }

    fn script_from_log(&self, root: &XmlNode) -> Result<Option<usize>> {
        let mut first_error: Option<ModelFileError> = None;
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if node.local_name() == "BackupFile" {
                let path = node.child("Path").map(|child| child.text.trim()).unwrap_or("");
                let storage = node.child("StoragePath").map(|child| child.text.trim()).unwrap_or("");
                let lower = path.to_ascii_lowercase();
                if (lower.contains("mdxscript") || lower.ends_with(".scr.xml"))
                    && let Some(index) = self.entries.iter().position(|entry| entry.path == storage)
                {
                    // The name alone is not enough: a later `MdxScript-notes.xml` entry would
                    // otherwise win, report no measures, and prevent the real script (and the
                    // exact-element scan below) from being used. A decoding or XML error on a
                    // mapped script is retained when no valid script wins the scan.
                    let Some(entry) = self.entries.get(index) else { continue };
                    match self.decode_entry(entry) {
                        Ok(content) => match parse_xml(&content_text(&content)) {
                            Ok(root) if root.find_descendant("MdxScript").is_some() => return Ok(Some(index)),
                            Ok(_) => {}
                            Err(error) => {
                                if first_error.is_none() {
                                    first_error = Some(error);
                                }
                            }
                        },
                        Err(error) => {
                            if first_error.is_none() {
                                first_error = Some(error);
                            }
                        }
                    }
                }
            }
            stack.extend(node.children.iter());
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(None),
        }
    }
}

fn check_file_content_size(len: usize) -> Result<()> {
    if len > MAX_FILE_CONTENT {
        return Err(ModelFileError::TooLarge);
    }
    Ok(())
}

fn raw_file_content(body: &[u8], limit: usize) -> Result<Vec<u8>> {
    if body.len() > limit {
        return Err(ModelFileError::TooLarge);
    }
    Ok(body.to_vec())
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

/// Whether an MDX command still contains executable text after its measure statements were
/// removed. Comment banners (`-- ...`, `----`) and semicolons alone are not executable.
fn has_executable_mdx(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'-' if bytes.get(index + 1) == Some(&b'-') => {
                index += 2;
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index += 2;
                while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/') {
                    index += 1;
                }
                index = index.saturating_add(2).min(bytes.len());
            }
            byte if byte.is_ascii_whitespace() || byte == b';' => index += 1,
            _ => return true,
        }
    }
    false
}

fn normalize_reference(reference: &str) -> String {
    let mut value = reference.trim();
    if let Some(rest) = value.strip_prefix("Measures.") {
        value = rest.trim();
    }
    if value.starts_with('[') && value.ends_with(']') && value.len() >= 2 {
        value = &value[1..value.len() - 1];
    }
    value.replace("]]", "]").trim().to_string()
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
    Ok(measure_statements(text)?.into_iter().map(|(measure, _)| measure).collect())
}

const MEASURE_KEYWORD: &[u8] = b"CREATE MEASURE";

/// The next `CREATE MEASURE` keyword outside a comment or a quoted string.
fn find_measure_keyword(bytes: &[u8], from: usize) -> Option<usize> {
    let mut index = from;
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
        if in_double || in_single || in_bracket {
            let (quote, doubled) = if in_double {
                (b'"', b'"')
            } else if in_single {
                (b'\'', b'\'')
            } else {
                (b']', b']')
            };
            if byte == quote {
                if next == Some(doubled) {
                    index += 2;
                } else {
                    in_double = false;
                    in_single = false;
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
                line_comment = true;
                index += 2;
            }
            b'/' if next == Some(b'*') => {
                block_comment = true;
                index += 2;
            }
            _ => {
                if bytes.get(index..index + MEASURE_KEYWORD.len()).is_some_and(|slice| slice.eq_ignore_ascii_case(MEASURE_KEYWORD)) {
                    return Some(index);
                }
                index += 1;
            }
        }
    }
    None
}

/// Every `CREATE MEASURE` statement in a command, with the byte span it occupies (keyword through
/// its terminating `;`). A mention inside a comment or a quoted string is not a statement.
fn measure_statements(text: &str) -> Result<Vec<(ModelMeasure, std::ops::Range<usize>)>> {
    let bytes = text.as_bytes();
    let mut measures = Vec::new();
    let mut cursor = 0usize;
    while let Some(position) = find_measure_keyword(bytes, cursor) {
        let mut index = position + MEASURE_KEYWORD.len();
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
        let statement_end = if end < bytes.len() { end + 1 } else { end };
        measures.push((ModelMeasure { table, name, formula, format: String::new() }, position..statement_end));
        cursor = statement_end;
    }
    Ok(measures)
}

/// Finds the `;` terminating a measure formula, skipping quoted strings, bracketed identifiers
/// and comments.
fn find_statement_end(bytes: &[u8], start: usize) -> usize {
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
                line_comment = true;
                index += 2;
            }
            b'/' if next == Some(b'*') => {
                block_comment = true;
                index += 2;
            }
            b';' => return index,
            _ => index += 1,
        }
    }
    index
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
            // A malformed `CREATE MEASURE` is an error, not a command without measures: skipping
            // the command reported a partial list and let the writer append duplicates beside the
            // broken definition.
            let mut parsed = parse_measure_statements(text)?;
            if parsed.is_empty() {
                continue;
            }
            for measure in &mut parsed {
                if let Some((_, format)) = properties.iter().find(|(reference, _)| reference == &measure.name) {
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

fn measure_command(measure: &ModelMeasure) -> XmlNode {
    let text = format!(
        "----------------------------------------------------------\n-- PowerPivot measures command (do not modify manually) --\n----------------------------------------------------------\n\n\nCREATE MEASURE {}{}={}\n;\n",
        mdx_table(&measure.table),
        mdx_name(&measure.name),
        measure.formula
    );
    let mut annotations = XmlNode { name: "Annotations".to_string(), attrs: Vec::new(), text: String::new(), children: Vec::new() };
    for (name, value) in [("FullName", measure.name.as_str()), ("Table", measure.table.as_str())] {
        let mut annotation = XmlNode { name: "Annotation".to_string(), attrs: Vec::new(), text: String::new(), children: Vec::new() };
        annotation.children.push(push_text_element("Name", name));
        annotation.children.push(push_text_element("Value", value));
        annotations.children.push(annotation);
    }
    let mut command = XmlNode { name: "Command".to_string(), attrs: Vec::new(), text: String::new(), children: Vec::new() };
    command.children.push(push_text_element("Text", &text));
    command.children.push(annotations);
    command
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
    let mut property = XmlNode { name: "CalculationProperty".to_string(), attrs: Vec::new(), text: String::new(), children: Vec::new() };
    property.children.push(push_text_element("CalculationReference", &mdx_name(&measure.name)));
    property.children.push(push_text_element("CalculationType", "Member"));
    property.children.push(push_text_element("Description", ""));
    property.children.push(push_text_element("FormatString", &format_string_expression(&measure.format)));
    for empty in
        ["ForeColor", "BackColor", "FontName", "FontSize", "FontFlags", "NonEmptyBehavior", "AssociatedMeasureGroupID", "DisplayFolder", "Language"]
    {
        property.children.push(push_text_element(empty, ""));
    }

    let mut annotations = XmlNode { name: "Annotations".to_string(), attrs: Vec::new(), text: String::new(), children: Vec::new() };
    for (name, value) in [("Type", "User"), ("IsPrivate", "False")] {
        let mut annotation = XmlNode { name: "Annotation".to_string(), attrs: Vec::new(), text: String::new(), children: Vec::new() };
        annotation.children.push(push_text_element("Name", name));
        annotation.children.push(push_text_element("Value", value));
        annotations.children.push(annotation);
    }
    let mut format_annotation = XmlNode { name: "Annotation".to_string(), attrs: Vec::new(), text: String::new(), children: Vec::new() };
    format_annotation.children.push(push_text_element("Name", "Format"));
    let mut value = XmlNode { name: "Value".to_string(), attrs: Vec::new(), text: String::new(), children: Vec::new() };
    let mut format_element = XmlNode {
        name: "Format".to_string(),
        attrs: format_attributes(&measure.format).into_iter().map(|(key, value)| (key.to_string(), value)).collect(),
        text: String::new(),
        children: Vec::new(),
    };
    // The annotation's payload is in no namespace even though the outer document has a default
    // namespace; Excel writes `xmlns=""` here.
    format_element.attrs.push(("xmlns".to_string(), String::new()));
    value.children.push(format_element);
    format_annotation.children.push(value);
    annotations.children.push(format_annotation);
    property.children.push(annotations);
    property.children.push(push_text_element("Translations", ""));
    property
}

fn command_text(node: &XmlNode) -> &str {
    node.child("Text").map(|text| text.text.as_str()).unwrap_or("")
}

fn ensure_child<'a>(parent: &'a mut XmlNode, name: &str) -> &'a mut XmlNode {
    if let Some(index) = parent.children.iter().position(|child| child.local_name() == name) {
        &mut parent.children[index]
    } else {
        parent.children.push(XmlNode { name: name.to_string(), attrs: Vec::new(), text: String::new(), children: Vec::new() });
        let index = parent.children.len().saturating_sub(1);
        &mut parent.children[index]
    }
}

fn rewrite_script(xml: &str, measures: &[ModelMeasure]) -> Result<String> {
    let mut root = parse_xml(xml)?;
    let mut old_names: Vec<String> = Vec::new();
    {
        let script = root.find_descendant_mut("MdxScript").ok_or(ModelFileError::NoMeasureScript)?;
        if let Some(commands) = script.child("Commands") {
            for command in commands.children.iter().filter(|child| child.local_name() == "Command") {
                // The parse error propagates: the rewrite cannot replace measures it cannot read,
                // and reporting success would leave the old definition in place.
                for measure in parse_measure_statements(command_text(command))? {
                    old_names.push(measure.name);
                }
            }
        }
    }
    apply_script_edits(&mut root, &old_names, measures)?;
    serialize_xml(&root)
}

/// Applies measure edits to a parsed `<Load>` document. Kept separate so the root wrapper is
/// never discarded.
fn apply_script_edits(root: &mut XmlNode, old_names: &[String], measures: &[ModelMeasure]) -> Result<()> {
    let script = root.find_descendant_mut("MdxScript").ok_or(ModelFileError::NoMeasureScript)?;
    {
        let commands = ensure_child(&mut *script, "Commands");
        let mut kept = Vec::new();
        for mut child in commands.children.drain(..) {
            // A command may hold measure statements and other MDX (`CALCULATE;`) side by side:
            // remove only the measures and keep the rest instead of dropping the whole command.
            // A command that fails to parse fails the rewrite: appending the requested measures
            // beside a definition that could not be removed reported a replacement that did not
            // happen.
            if child.local_name() == "Command" {
                let statements = measure_statements(command_text(&child))?;
                if !statements.is_empty() {
                    let text = command_text(&child).to_string();
                    let mut remaining = String::new();
                    let mut cursor = 0usize;
                    for (_, span) in &statements {
                        remaining.push_str(&text[cursor..span.start]);
                        cursor = span.end;
                    }
                    remaining.push_str(&text[cursor..]);
                    if !has_executable_mdx(&remaining) {
                        continue;
                    }
                    for node in &mut child.children {
                        if node.local_name() == "Text" {
                            node.text = remaining.clone();
                        }
                    }
                }
            }
            kept.push(child);
        }
        commands.children = kept;
        for measure in measures {
            commands.children.push(measure_command(measure));
        }
    }
    {
        if script.child("CalculationProperties").is_none() {
            script.children.push(XmlNode { name: "CalculationProperties".to_string(), attrs: Vec::new(), text: String::new(), children: Vec::new() });
        }
        let properties = ensure_child(&mut *script, "CalculationProperties");
        properties.children.retain(|child| {
            if child.local_name() != "CalculationProperty" {
                return true;
            }
            let reference = child.child("CalculationReference").map(|node| normalize_reference(&node.text)).unwrap_or_default();
            !old_names.iter().any(|name| name == &reference)
        });
        for measure in measures {
            properties.children.push(calculation_property(measure));
        }
    }
    Ok(())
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
    let mut position = header.data_offset.max(PAGE_SIZE);
    if !position.is_multiple_of(PAGE_SIZE) {
        position = align_up(position, PAGE_SIZE)?;
    }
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

/// One element's byte span in serialized XML: the start tag, its text content and the end tag.
struct ElementSpan {
    start: usize,
    content_start: usize,
    content_end: usize,
    end: usize,
}

/// Whether an XML name's local part matches `name`, so a namespace-prefixed tag names the same
/// element.
fn local_matches(qname: &str, name: &str) -> bool {
    qname.rsplit(':').next().unwrap_or(qname) == name
}

/// The first `<name>` element at or after byte offset `from`, matched by local name. The event
/// stream decides where tags begin and end, so a `</Size>` or `<Size>` inside a comment or CDATA
/// is never mistaken for markup. An XML error is an error, not the end of the input.
fn element_span(text: &str, name: &str, from: usize) -> Result<Option<ElementSpan>, ModelFileError> {
    let rest = text.get(from..).ok_or_else(|| ModelFileError::Corrupt("backup log offset".into()))?;
    let mut reader = Reader::from_str(rest);
    reader.config_mut().trim_text(false);
    let mut position = 0usize;
    // (start, content_start) of the matched element once opened, relative to `rest`.
    let mut open: Option<(usize, usize)> = None;
    let mut depth = 0usize;
    loop {
        let event = reader.read_event().map_err(|error| ModelFileError::Corrupt(format!("backup log: {error}")))?;
        let end = usize::try_from(reader.buffer_position()).map_err(|_| ModelFileError::Corrupt("backup log offset".into()))?;
        let start = position;
        position = end;
        match event {
            Event::Eof => return Ok(None),
            Event::Start(tag) if local_matches(tag.name().as_ref(), name) => {
                if open.is_none() {
                    open = Some((start, end));
                    depth = 1;
                } else {
                    depth = depth.saturating_add(1);
                }
            }
            Event::Empty(tag) if open.is_none() && local_matches(tag.name().as_ref(), name) => {
                // A self-closing tag has no content and no end tag.
                let after = from.checked_add(end).ok_or_else(|| ModelFileError::Corrupt("backup log offset".into()))?;
                let start = from.checked_add(start).ok_or_else(|| ModelFileError::Corrupt("backup log offset".into()))?;
                return Ok(Some(ElementSpan { start, content_start: after, content_end: after, end: after }));
            }
            Event::End(tag) if open.is_some() && local_matches(tag.name().as_ref(), name) => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    let (element_start, content_start) = open.ok_or_else(|| ModelFileError::Corrupt("backup log offset".into()))?;
                    return Ok(Some(ElementSpan {
                        start: from.checked_add(element_start).ok_or_else(|| ModelFileError::Corrupt("backup log offset".into()))?,
                        content_start: from.checked_add(content_start).ok_or_else(|| ModelFileError::Corrupt("backup log offset".into()))?,
                        content_end: from.checked_add(start).ok_or_else(|| ModelFileError::Corrupt("backup log offset".into()))?,
                        end: from.checked_add(end).ok_or_else(|| ModelFileError::Corrupt("backup log offset".into()))?,
                    }));
                }
            }
            _ => {}
        }
    }
}

/// Spans of every `<BackupFile>` element in `text`, from one linear event pass. Restarting a
/// reader after each element would meet the enclosing `</FileGroup>` as an unmatched end tag and
/// stop before later groups; XML errors are propagated instead of reading as end-of-input.
fn backup_file_spans(text: &str) -> Result<Vec<ElementSpan>, ModelFileError> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(false);
    let mut spans = Vec::new();
    let mut position = 0usize;
    let mut open: Option<(usize, usize)> = None;
    let mut depth = 0usize;
    let mut document_depth = 0usize;
    loop {
        let event = reader.read_event().map_err(|error| ModelFileError::Corrupt(format!("backup log: {error}")))?;
        let end = usize::try_from(reader.buffer_position()).map_err(|_| ModelFileError::Corrupt("backup log offset".into()))?;
        let start = position;
        position = end;
        match event {
            Event::Eof => {
                if document_depth != 0 || open.is_some() {
                    return Err(ModelFileError::Corrupt("backup log: unclosed XML element".into()));
                }
                break;
            }
            Event::Start(tag) => {
                document_depth = document_depth.saturating_add(1);
                if local_matches(tag.name().as_ref(), "BackupFile") {
                    if open.is_none() {
                        open = Some((start, end));
                        depth = 1;
                    } else {
                        depth = depth.saturating_add(1);
                    }
                }
            }
            Event::Empty(tag) if open.is_none() && local_matches(tag.name().as_ref(), "BackupFile") => {
                spans.push(ElementSpan { start, content_start: end, content_end: end, end });
            }
            Event::End(tag) => {
                document_depth = document_depth.checked_sub(1).ok_or_else(|| ModelFileError::Corrupt("backup log: unbalanced XML end tag".into()))?;
                if open.is_some() && local_matches(tag.name().as_ref(), "BackupFile") {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        let (element_start, content_start) = open.take().ok_or_else(|| ModelFileError::Corrupt("backup log offset".into()))?;
                        spans.push(ElementSpan { start: element_start, content_start, content_end: start, end });
                    }
                }
            }
            _ => {}
        }
    }
    Ok(spans)
}

/// The decoded, trimmed text of `text`'s first `name` element.
fn element_text(text: &str, name: &str) -> Result<Option<String>, ModelFileError> {
    let Some(span) = element_span(text, name, 0)? else { return Ok(None) };
    let element = text.get(span.start..span.end).ok_or_else(|| ModelFileError::Corrupt("backup log offset".into()))?;
    // Parse the element with the same tree reader the script lookup uses so CDATA, comments
    // splitting the text and escaped entities decode identically on read and rewrite.
    let node = parse_xml(element)?;
    Ok(Some(node.text.trim().to_string()))
}

fn update_log_content(content: &[u8], storage_path: &str, new_size: usize) -> Result<Option<Vec<u8>>> {
    let text = decode_utf16(content.strip_prefix(&[0xFF, 0xFE]).unwrap_or(content), true)
        .map_err(|error| ModelFileError::Corrupt(format!("backup log: {error}")))?;
    let mut changed = false;
    let mut output = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for block in backup_file_spans(&text)? {
        let entry = text.get(block.start..block.end).ok_or_else(|| ModelFileError::Corrupt("backup log block is out of range".into()))?;
        output.push_str(text.get(cursor..block.start).ok_or_else(|| ModelFileError::Corrupt("backup log offset".into()))?);
        // Match the same decoded `StoragePath` the script lookup used: a raw `<StoragePath>`
        // search misses an escaped value (`A&amp;B`) and a namespace-prefixed tag, and would keep
        // the old size while reporting the rewrite as done.
        if element_text(entry, "StoragePath")?.is_some_and(|value| value == storage_path.trim()) {
            // A mapped entry must get its new size: silently keeping the stale size makes
            // read_measures disagree with the script the same stream contains.
            let size =
                element_span(entry, "Size", 0)?.ok_or_else(|| ModelFileError::Corrupt(format!("the backup log has no <Size> for {storage_path}")))?;
            // A self-closing `<Size/>` has no content span to replace: writing after its `/>`
            // would leave the metadata empty, so reject it instead of reporting a rewrite.
            if size.content_start == size.end {
                return Err(ModelFileError::Corrupt(format!("the backup log has an empty <Size/> for {storage_path}")));
            }
            output.push_str(entry.get(..size.content_start).ok_or_else(|| ModelFileError::Corrupt("backup log offset".into()))?);
            output.push_str(&new_size.to_string());
            output.push_str(entry.get(size.content_end..).ok_or_else(|| ModelFileError::Corrupt("backup log offset".into()))?);
            changed = true;
        } else {
            output.push_str(entry);
        }
        cursor = block.end;
    }
    output.push_str(text.get(cursor..).ok_or_else(|| ModelFileError::Corrupt("backup log offset".into()))?);
    if !changed {
        return Ok(None);
    }
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend_from_slice(&encode_utf16(&output));
    Ok(Some(bytes))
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

/// Rewrites the model's measure definitions and returns a complete replacement stream.
///
/// All files other than the cube's MDX script keep their original stored bytes (including their
/// CRC trailers). The script is re-encoded as verbatim xpress8 chunks, the backup log's size for
/// the script is updated, and the virtual directory and header offsets are recomputed. The
/// result remains page aligned.
pub fn write_measures(data: &[u8], measures: &[ModelMeasure]) -> Result<Vec<u8>> {
    for measure in measures {
        if measure.name.trim().is_empty() || measure.table.trim().is_empty() {
            return Err(ModelFileError::InvalidMeasure("table and name must not be empty".into()));
        }
        if measure.formula.trim().is_empty() {
            return Err(ModelFileError::InvalidMeasure(format!("measure {} has an empty formula", measure.name)));
        }
    }
    let container = Container::parse(data)?;
    let script_index = container.measure_script_index()?.ok_or(ModelFileError::NoMeasureScript)?;
    let script_entry = container.entries.get(script_index).ok_or_else(|| ModelFileError::Corrupt("script index".into()))?;
    let script_content = container.decode_entry(script_entry)?;
    let script_text = content_text(&script_content);
    let new_xml = rewrite_script(&script_text, measures)?;
    // The decoded size limit is enforced when reading; enforce it before encoding too, or a
    // stream can be written that the reader then refuses as TooLarge.
    check_file_content_size(new_xml.len())?;
    let new_script_blob = encode_file(new_xml.as_bytes(), container.header.apply_compression, container.header.error_code)?;

    let mut blobs: Vec<Vec<u8>> = Vec::with_capacity(container.entries.len());
    for (index, entry) in container.entries.iter().enumerate() {
        if index == script_index {
            blobs.push(new_script_blob.clone());
        } else {
            blobs.push(container.entry_bytes(entry)?.to_vec());
        }
    }

    // Keep the backup log's per-file Size in sync with the rewritten script.
    if let Some(log_index) = container.entries.iter().position(|entry| entry.path.eq_ignore_ascii_case("LOG")) {
        let log_content = container.decode_entry(&container.entries[log_index])?;
        match update_log_content(&log_content, &script_entry.path, new_xml.len())? {
            Some(updated) => {
                check_file_content_size(updated.len())?;
                let blob = encode_file(&updated, false, container.header.error_code)?;
                if let Some(slot) = blobs.get_mut(log_index) {
                    *slot = blob;
                }
            }
            // The log selected this script, so its entry must have been updated: a stream whose
            // log still holds the old size makes `read_measures` disagree with the script it
            // contains.
            None if matches!(container.script_from_log_entries(), Ok(Some(index)) if index == script_index) => {
                return Err(ModelFileError::Corrupt("the backup log's script entry was not updated".into()));
            }
            None => {}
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
    fn raw_file_content_applies_the_file_limit() {
        assert_eq!(raw_file_content(b"abcd", 4).expect("at limit"), b"abcd");
        assert!(matches!(raw_file_content(b"abcde", 4), Err(ModelFileError::TooLarge)));
        check_file_content_size(MAX_FILE_CONTENT).expect("at file content limit");
        assert!(matches!(check_file_content_size(MAX_FILE_CONTENT + 1), Err(ModelFileError::TooLarge)));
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

    fn synthetic_container(script: &str) -> Result<Vec<u8>> {
        let header_xml = "<BackupLog><BackupRestoreSyncVersion>150</BackupRestoreSyncVersion><Fault>false</Fault><faultcode>43981</faultcode><ErrorCode>true</ErrorCode><EncryptionFlag>false</EncryptionFlag><EncryptionKey>6</EncryptionKey><ApplyCompression>true</ApplyCompression><m_cbOffsetHeader>4096</m_cbOffsetHeader><DataSize>0</DataSize><Files>1</Files><ObjectID>00000000-0000-0000-0000-000000000000</ObjectID><m_cbOffsetData>4096</m_cbOffsetData></BackupLog>".to_string();
        let header = Header {
            xml: header_xml,
            error_code: true,
            apply_compression: true,
            data_offset: PAGE_SIZE,
            vdir_offset: PAGE_SIZE,
            vdir_size: 0,
            files: 1,
        };
        let entry = VdirEntry {
            path: "SCRIPT".to_string(),
            size: 0,
            offset: PAGE_SIZE,
            delete: "false".to_string(),
            created: "0".to_string(),
            access: "0".to_string(),
            last_write: "0".to_string(),
        };
        let blob = encode_file(script.as_bytes(), true, true)?;
        rebuild(&header, &[entry], &[blob])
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

    #[test]
    fn a_dash_comment_mention_of_create_measure_is_not_a_statement() -> Result<()> {
        // DAX also comments a line with `--`: a mention there is not a statement, and a `;` inside
        // the comment does not end the formula before it.
        let text = "CALCULATE;\n-- CREATE MEASURE notes\n-- CREATE MEASURE 'Sales'[Dash] = 4;\n";
        assert!(parse_measure_statements(text)?.is_empty());
        let inline = "CREATE MEASURE 'Sales'[M] = 1 -- ;\n + 2;";
        let parsed = parse_measure_statements(inline)?;
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].formula, "1 -- ;\n + 2");
        Ok(())
    }

    #[test]
    fn a_self_closing_size_is_rejected_instead_of_spliced() {
        let log = "<BackupLog><BackupFile><Path>MdxScript.1.scr.xml</Path><StoragePath>SCRIPT</StoragePath><Size/></BackupFile></BackupLog>";
        let mut content = vec![0xFF, 0xFE];
        content.extend_from_slice(&encode_utf16(log));
        assert!(update_log_content(&content, "SCRIPT", 42).is_err(), "a self-closing <Size/> has no content to replace");
    }

    #[test]
    fn backup_log_end_tag_ignores_comments_and_cdata() -> Result<()> {
        // A `</Size>` inside an XML comment or CDATA is not the element's closing tag: splicing at
        // the false tag kept it and the real closing tag, leaving invalid XML in the log.
        let commented = "<BackupLog><BackupFile><Path>MdxScript.1.scr.xml</Path><StoragePath>SCRIPT</StoragePath>\
                         <Size><!-- old </Size> -->10</Size></BackupFile></BackupLog>";
        let cdata = "<BackupLog><BackupFile><Path>MdxScript.1.scr.xml</Path><StoragePath>SCRIPT</StoragePath>\
                     <Size><![CDATA[</Size>]]>10</Size></BackupFile></BackupLog>";
        for log in [commented, cdata] {
            let mut content = vec![0xFF, 0xFE];
            content.extend_from_slice(&encode_utf16(log));
            let updated = update_log_content(&content, "SCRIPT", 42)?.ok_or_else(|| ModelFileError::Corrupt("no update".into()))?;
            let text = decode_utf16(updated.strip_prefix(&[0xFF, 0xFE]).unwrap_or(&updated), true)?;
            assert!(text.contains("<Size>42</Size>"), "the size replaces the whole element content once: {text}");
            assert_eq!(text.matches("</Size>").count(), 1, "no stray closing tag survives: {text}");
            let parsed = parse_xml(&text)?;
            assert!(parsed.find_descendant("BackupFile").is_some(), "{text}");
        }
        Ok(())
    }

    #[test]
    fn backup_log_scan_continues_into_later_file_groups() -> Result<()> {
        // Script selection walks the whole log, so the updater must too: a new reader after the
        // first `BackupFile` met the enclosing `</FileGroup>` as an unmatched end tag and stopped
        // before the script in the second group.
        let log_xml = "<BackupLog><FileGroups>\
            <FileGroup><BackupFile><Path>Notes.xml</Path><StoragePath>OTHER</StoragePath><Size>7</Size></BackupFile></FileGroup>\
            <FileGroup><BackupFile><Path>MdxScript.1.scr.xml</Path><StoragePath>SCRIPT</StoragePath><Size>10</Size></BackupFile></FileGroup>\
            </FileGroups></BackupLog>";
        let mut log = vec![0xFF, 0xFE];
        log.extend_from_slice(&encode_utf16(log_xml));
        let crc = crc32(&log);
        log.extend_from_slice(&crc.to_le_bytes());
        let script = "<Load xmlns=\"http://schemas.microsoft.com/analysisservices/2003/engine\"><ObjectDefinition><MdxScript><Commands><Command><Text>CREATE MEASURE 'Sales'[Net]=SUM(Sales[Amount]);</Text></Command></Commands></MdxScript></ObjectDefinition></Load>";
        let script_blob = encode_file(script.as_bytes(), true, true)?;
        let entries = vec![entry("LOG"), entry("SCRIPT")];
        let blobs = vec![log, script_blob];
        let mut offsets = Vec::with_capacity(blobs.len());
        let mut cursor = PAGE_SIZE;
        for blob in &blobs {
            offsets.push(cursor);
            cursor += blob.len();
        }
        let container = assembled_container(&synthetic_header(2), &entries, &blobs, &offsets)?;
        assert_eq!(read_measures(&container)?.len(), 1, "the script in the second group is selected");
        let measure = ModelMeasure { table: "Sales".into(), name: "Net".into(), formula: "SUM(Sales[Amount]) * 2".into(), format: String::new() };
        let updated = write_measures(&container, std::slice::from_ref(&measure))?;
        assert_eq!(read_measures(&updated)?, vec![measure]);
        let parsed = Container::parse(&updated)?;
        let log_index =
            parsed.entries.iter().position(|entry| entry.path.eq_ignore_ascii_case("LOG")).ok_or_else(|| ModelFileError::Corrupt("no log".into()))?;
        let log_content = parsed.decode_entry(&parsed.entries[log_index])?;
        let log_text = decode_utf16(log_content.strip_prefix(&[0xFF, 0xFE]).unwrap_or(&log_content), true)?;
        assert!(log_text.contains("<StoragePath>OTHER</StoragePath><Size>7</Size>"), "the other entry keeps its size: {log_text}");
        assert!(!log_text.contains("<StoragePath>SCRIPT</StoragePath><Size>10</Size>"), "the script's size is updated: {log_text}");
        Ok(())
    }

    #[test]
    fn malformed_backup_log_xml_is_reported() {
        let log = "<BackupLog><BackupFile><Path>MdxScript.1.scr.xml</Path><StoragePath>OTHER</StoragePath><Size>1</Size></BackupFile></FileGroup></BackupLog>";
        let mut content = vec![0xFF, 0xFE];
        content.extend_from_slice(&encode_utf16(log));
        assert!(update_log_content(&content, "SCRIPT", 42).is_err(), "an XML error must not read as end-of-input");

        let unclosed = "<BackupLog><BackupFile><Path>MdxScript.1.scr.xml</Path><StoragePath>SCRIPT</StoragePath><Size>10</Size></BackupFile>";
        let mut content = vec![0xFF, 0xFE];
        content.extend_from_slice(&encode_utf16(unclosed));
        assert!(update_log_content(&content, "SCRIPT", 42).is_err(), "an unclosed backup log must be rejected before rewriting");
    }

    #[test]
    fn create_measure_in_a_comment_or_string_is_not_a_statement() -> Result<()> {
        let text = "CALCULATE;\n// CREATE MEASURE 'Sales'[Comment] = 1;\n/* CREATE MEASURE 'Sales'[Block] = 2; */\nSELECT \"CREATE MEASURE 'Sales'[Text] = 3;\";\n";
        assert!(parse_measure_statements(text)?.is_empty());
        let mixed = "CALCULATE;\nCREATE MEASURE 'Sales'[Net] = SUM(Sales[Amount]);\nFOO;";
        let parsed = parse_measure_statements(mixed)?;
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].name, "Net");
        Ok(())
    }

    #[test]
    fn read_measures_skips_commands_that_mention_create_measure_in_a_comment() -> Result<()> {
        let script = "<Load xmlns=\"http://schemas.microsoft.com/analysisservices/2003/engine\"><ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands><Command><Text>CALCULATE;\n// CREATE MEASURE 'Sales'[Comment] = 1;\n</Text></Command></Commands><CalculationProperties/></MdxScript></ObjectDefinition></Load>";
        let container = synthetic_container(script)?;
        assert!(read_measures(&container)?.is_empty());
        Ok(())
    }

    #[test]
    fn rewriting_a_mixed_command_keeps_its_other_statements() -> Result<()> {
        let script = "<Load xmlns=\"http://schemas.microsoft.com/analysisservices/2003/engine\"><ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands><Command><Text>CALCULATE;\nCREATE MEASURE 'Sales'[Old] = 1;\nFOO;</Text></Command></Commands><CalculationProperties/></MdxScript></ObjectDefinition></Load>";
        let measure = ModelMeasure { table: "Sales".into(), name: "New".into(), formula: "2".into(), format: String::new() };
        let updated = rewrite_script(script, std::slice::from_ref(&measure))?;
        assert!(updated.contains("CALCULATE;"), "non-measure statements survive: {updated}");
        assert!(updated.contains("FOO;"), "non-measure statements survive: {updated}");
        assert!(!updated.contains("[Old]"), "the old measure statement is removed: {updated}");
        assert!(updated.contains("[New]"), "the new measure is written: {updated}");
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
    fn rewriting_the_same_measure_does_not_accumulate_commands() -> Result<()> {
        let script = "<Load xmlns=\"http://schemas.microsoft.com/analysisservices/2003/engine\"><ObjectDefinition><MdxScript><Name>MdxScript</Name><Commands><Command><Text>CALCULATE;</Text></Command></Commands><CalculationProperties/></MdxScript></ObjectDefinition></Load>";
        let container = synthetic_container(script)?;
        let measure =
            ModelMeasure { table: "Sales".to_string(), name: "Net".to_string(), formula: "SUM(Sales[Amount])".to_string(), format: String::new() };
        let count_commands = |data: &[u8]| -> Result<usize> {
            let parsed = Container::parse(data)?;
            let index = parsed.measure_script_index()?.ok_or(ModelFileError::NoMeasureScript)?;
            let entry = parsed.entries.get(index).ok_or_else(|| ModelFileError::Corrupt("script index".into()))?;
            Ok(content_text(&parsed.decode_entry(entry)?).matches("<Command>").count())
        };
        let first = write_measures(&container, std::slice::from_ref(&measure))?;
        let second = write_measures(&first, std::slice::from_ref(&measure))?;
        // One CALCULATE command plus the rewritten measure; the obsolete banner-only command from
        // the first write must not survive as a third one.
        assert_eq!(count_commands(&first)?, 2);
        assert_eq!(count_commands(&second)?, 2);
        assert_eq!(read_measures(&second)?, vec![measure]);
        Ok(())
    }

    #[test]
    fn a_logged_script_name_needs_the_mdxscript_element() -> Result<()> {
        let log_xml = "<BackupLog><BackupFile><Path>MdxScript.1.scr.xml</Path><StoragePath>DECOY</StoragePath></BackupFile>\
             <BackupFile><Path>MdxScript-notes.xml</Path><StoragePath>NOTES</StoragePath></BackupFile></BackupLog>";
        let mut log = vec![0xFF, 0xFE];
        log.extend_from_slice(&encode_utf16(log_xml));
        let crc = crc32(&log);
        log.extend_from_slice(&crc.to_le_bytes());
        let decoy = encode_file("<Load><MdxScriptID>1</MdxScriptID></Load>".as_bytes(), true, true)?;
        let notes = encode_file("<Load><MdxScriptID>2</MdxScriptID></Load>".as_bytes(), true, true)?;
        let script = encode_file(
            "<Load><MdxScript><Commands><Command><Text>CREATE MEASURE 'Sales'[Net]=SUM(Sales[Amount]);</Text></Command></Commands></MdxScript></Load>"
                .as_bytes(),
            true,
            true,
        )?;
        let entries = vec![entry("LOG"), entry("DECOY"), entry("NOTES"), entry("SCRIPT")];
        let blobs = vec![log, decoy, notes, script];
        let mut offsets = Vec::with_capacity(blobs.len());
        let mut cursor = PAGE_SIZE;
        for blob in &blobs {
            offsets.push(cursor);
            cursor += blob.len();
        }
        let container = assembled_container(&synthetic_header(4), &entries, &blobs, &offsets)?;
        // The log's names point at documents without `<MdxScript>`; the exact-element scan must
        // still find the real script instead of returning an empty measure list.
        assert_eq!(read_measures(&container)?.len(), 1);
        Ok(())
    }

    #[test]
    fn a_corrupt_mapped_script_reports_its_error_instead_of_reading_empty() -> Result<()> {
        let log_xml = "<BackupLog><BackupFile><Path>MdxScript.1.scr.xml</Path><StoragePath>SCRIPT</StoragePath></BackupFile></BackupLog>";
        let mut log = vec![0xFF, 0xFE];
        log.extend_from_slice(&encode_utf16(log_xml));
        let crc = crc32(&log);
        log.extend_from_slice(&crc.to_le_bytes());
        let script = encode_file(b"<Load><MdxScript>", true, true)?;
        let entries = vec![entry("LOG"), entry("SCRIPT")];
        let blobs = vec![log, script];
        let mut offsets = Vec::with_capacity(blobs.len());
        let mut cursor = PAGE_SIZE;
        for blob in &blobs {
            offsets.push(cursor);
            cursor += blob.len();
        }
        let container = assembled_container(&synthetic_header(2), &entries, &blobs, &offsets)?;
        assert!(read_measures(&container).is_err(), "a mapped script that fails XML parsing must not read as an empty measure list");
        Ok(())
    }

    #[test]
    fn log_size_update_trims_the_storage_path_and_rejects_a_missing_size() -> Result<()> {
        let log =
            "<BackupLog><BackupFile><Path>MdxScript.1.scr.xml</Path><StoragePath> SCRIPT </StoragePath><Size>10</Size></BackupFile></BackupLog>";
        let mut content = vec![0xFF, 0xFE];
        content.extend_from_slice(&encode_utf16(log));
        let updated = update_log_content(&content, "SCRIPT", 42)?.ok_or_else(|| ModelFileError::Corrupt("no update".into()))?;
        let text = decode_utf16(updated.strip_prefix(&[0xFF, 0xFE]).unwrap_or(&updated), true)?;
        assert!(text.contains("<StoragePath> SCRIPT </StoragePath><Size>42</Size>"), "{text}");

        let missing = "<BackupLog><BackupFile><Path>MdxScript.1.scr.xml</Path><StoragePath> SCRIPT </StoragePath></BackupFile></BackupLog>";
        let mut content = vec![0xFF, 0xFE];
        content.extend_from_slice(&encode_utf16(missing));
        assert!(update_log_content(&content, "SCRIPT", 42).is_err(), "a mapped entry without <Size> must fail");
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

    /// Assembles a container whose data section places `blobs` at `offsets`, whatever the
    /// directory claims: the tests for malformed directories need raw control over the layout.
    fn assembled_container(header_xml: &str, entries: &[VdirEntry], blobs: &[Vec<u8>], offsets: &[usize]) -> Result<Vec<u8>> {
        let vdir_xml = build_vdir(entries, blobs, offsets)?;
        let vdir_bytes = encode_utf16(&vdir_xml);
        let vdir_offset = align_up(offsets.iter().zip(blobs).map(|(offset, blob)| offset + blob.len()).max().unwrap_or(PAGE_SIZE), PAGE_SIZE)?;
        let header_xml = replace_tag_text(header_xml, "Files", &entries.len().to_string())?;
        let header_xml = replace_tag_text(&header_xml, "m_cbOffsetHeader", &vdir_offset.to_string())?;
        let header_xml = replace_tag_text(&header_xml, "DataSize", &vdir_bytes.len().to_string())?;
        let header_bytes = encode_utf16(&header_xml);
        let mut output = Vec::new();
        output.extend_from_slice(&[0xFF, 0xFE]);
        output.extend_from_slice(&encode_utf16(SIGNATURE));
        output.extend_from_slice(&header_bytes);
        output.resize(PAGE_SIZE, 0);
        for (offset, blob) in offsets.iter().zip(blobs) {
            let end = offset.checked_add(blob.len()).ok_or_else(|| ModelFileError::Corrupt("offset overflow".into()))?;
            if output.len() < end {
                output.resize(end, 0);
            }
            output.get_mut(*offset..end).ok_or_else(|| ModelFileError::Corrupt("blob bounds".into()))?.copy_from_slice(blob);
        }
        output.resize(vdir_offset, 0);
        output.extend_from_slice(&vdir_bytes);
        output.resize(align_up(output.len(), PAGE_SIZE)?, 0);
        Ok(output)
    }

    fn two_entry_header() -> String {
        synthetic_header(2)
    }

    /// The `<BackupLog>` header `synthetic_container` builds, with a chosen file count.
    fn synthetic_header(files: usize) -> String {
        format!(
            "<BackupLog><BackupRestoreSyncVersion>150</BackupRestoreSyncVersion><Fault>false</Fault><faultcode>43981</faultcode>\
             <ErrorCode>true</ErrorCode><EncryptionFlag>false</EncryptionFlag><EncryptionKey>6</EncryptionKey>\
             <ApplyCompression>true</ApplyCompression><m_cbOffsetHeader>4096</m_cbOffsetHeader><DataSize>0</DataSize>\
             <Files>{files}</Files><ObjectID>00000000-0000-0000-0000-000000000000</ObjectID><m_cbOffsetData>4096</m_cbOffsetData></BackupLog>"
        )
    }

    fn entry(path: &str) -> VdirEntry {
        VdirEntry {
            path: path.to_string(),
            size: 0,
            offset: PAGE_SIZE,
            delete: "false".to_string(),
            created: "0".to_string(),
            access: "0".to_string(),
            last_write: "0".to_string(),
        }
    }

    #[test]
    fn overlapping_file_ranges_are_rejected_before_the_crc_scan() -> Result<()> {
        let blob = encode_file(b"payload", true, true)?;
        let entries = vec![entry("A"), entry("B")];
        let blobs = vec![blob.clone(), blob.clone()];
        let container = assembled_container(&two_entry_header(), &entries, &blobs, &[PAGE_SIZE, PAGE_SIZE])?;
        let error = match Container::parse(&container) {
            Ok(_) => panic!("two files cannot share one range"),
            Err(error) => error,
        };
        assert!(matches!(&error, ModelFileError::Corrupt(message) if message.contains("overlap")), "{error:?}");
        Ok(())
    }

    /// Replaces `from` with `to` in the assembled container's UTF-16 text. Both must encode to the
    /// same length, so the directory's declared size still matches.
    fn patch_utf16(container: &mut [u8], from: &str, to: &str) {
        let needle = encode_utf16(from);
        let replacement = encode_utf16(to);
        assert_eq!(needle.len(), replacement.len(), "a same-length patch keeps the directory size");
        let at = container.windows(needle.len()).position(|window| window == needle.as_slice()).expect("the patched text is present");
        container[at..at + needle.len()].copy_from_slice(&replacement);
    }

    #[test]
    fn a_file_range_that_reaches_into_the_directory_is_rejected() -> Result<()> {
        let first = encode_file(b"first", true, true)?;
        let second = encode_file(b"second-payload", true, true)?;
        let entries = vec![entry("A"), entry("B")];
        let blobs = vec![first.clone(), second.clone()];
        let second_offset = PAGE_SIZE + first.len();
        let mut container = assembled_container(&two_entry_header(), &entries, &blobs, &[PAGE_SIZE, second_offset])?;
        // Point B at the page the virtual directory starts on: its range then runs into the
        // directory, which the reader must reject instead of reading directory bytes as a file.
        let vdir_offset = align_up(second_offset + second.len(), PAGE_SIZE)?;
        patch_utf16(
            &mut container,
            &format!("<m_cbOffsetHeader>{second_offset}</m_cbOffsetHeader>"),
            &format!("<m_cbOffsetHeader>{vdir_offset}</m_cbOffsetHeader>"),
        );
        let error = match Container::parse(&container) {
            Ok(_) => panic!("a file cannot start inside the virtual directory"),
            Err(error) => error,
        };
        assert!(matches!(&error, ModelFileError::Corrupt(message) if message.contains("lies outside the data section")), "{error:?}");
        Ok(())
    }

    #[test]
    fn a_directory_listed_out_of_offset_order_is_accepted() -> Result<()> {
        let first = encode_file(b"first", true, true)?;
        let second = encode_file(b"second-payload", true, true)?;
        let entries = vec![entry("B"), entry("A")];
        let blobs = vec![second.clone(), first.clone()];
        let offsets = [PAGE_SIZE + first.len(), PAGE_SIZE];
        let container = assembled_container(&two_entry_header(), &entries, &blobs, &offsets)?;
        let parsed = Container::parse(&container)?;
        assert_eq!(parsed.decode_entry(&parsed.entries[0])?, b"second-payload");
        assert_eq!(parsed.decode_entry(&parsed.entries[1])?, b"first");
        Ok(())
    }

    #[test]
    fn the_fallback_scan_matches_the_mdxscript_element_not_its_prefix() -> Result<()> {
        let decoy = encode_file("<Load><MdxScriptID>1</MdxScriptID></Load>".as_bytes(), true, true)?;
        let script = encode_file(
            "<Load><MdxScript><Commands><Command><Text>CALCULATE;</Text></Command></Commands></MdxScript></Load>".as_bytes(),
            true,
            true,
        )?;
        let entries = vec![entry("DECOY"), entry("SCRIPT")];
        let blobs = vec![decoy, script];
        let second = PAGE_SIZE + blobs[0].len();
        let container = assembled_container(&two_entry_header(), &entries, &blobs, &[PAGE_SIZE, second])?;
        // The decoy holds only an `MdxScriptID`; the real script must win the fallback scan.
        assert!(read_measures(&container)?.is_empty());
        let measure =
            ModelMeasure { table: "Sales".to_string(), name: "Net".to_string(), formula: "SUM(Sales[Amount])".to_string(), format: String::new() };
        let updated = write_measures(&container, std::slice::from_ref(&measure))?;
        assert_eq!(read_measures(&updated)?, vec![measure], "the rewrite landed on the real script");
        Ok(())
    }

    #[test]
    fn the_fallback_scan_accepts_a_namespace_prefixed_script() -> Result<()> {
        let script = encode_file(
            "<Load xmlns:a=\"urn:example\"><a:MdxScript><Commands><Command><Text>CALCULATE;</Text></Command></Commands></a:MdxScript></Load>"
                .as_bytes(),
            true,
            true,
        )?;
        let entries = vec![entry("SCRIPT")];
        let blobs = vec![script];
        let container = assembled_container(&synthetic_header(1), &entries, &blobs, &[PAGE_SIZE])?;
        let measure =
            ModelMeasure { table: "Sales".to_string(), name: "Net".to_string(), formula: "SUM(Sales[Amount])".to_string(), format: String::new() };
        let updated = write_measures(&container, std::slice::from_ref(&measure))?;
        assert_eq!(read_measures(&updated)?, vec![measure], "a namespaced MdxScript element is found");
        Ok(())
    }

    #[test]
    fn a_non_measure_command_survives_a_rewrite() -> Result<()> {
        // The `// CREATE MEASURE` comment used to make the substring check delete this whole
        // `CALCULATE;` command; only real measure statements may go.
        let script = "<Load><MdxScript><Commands><Command><Text>// CREATE MEASURE notes\nCALCULATE;</Text></Command>\
                      <Command><Text>CREATE MEASURE 'Sales'[Old] = 1;</Text></Command></Commands><CalculationProperties/></MdxScript></Load>";
        let container = synthetic_container(script)?;
        let measure =
            ModelMeasure { table: "Sales".to_string(), name: "New".to_string(), formula: "SUM(Sales[Amount])".to_string(), format: String::new() };
        let updated = write_measures(&container, std::slice::from_ref(&measure))?;
        let text = script_text_of(&updated)?;
        assert!(text.contains("// CREATE MEASURE notes"), "the commented CALCULATE command survives: {text}");
        assert!(text.contains("CALCULATE;"), "{text}");
        assert!(text.contains("[New]"), "the genuine measure command is replaced: {text}");
        assert!(!text.contains("[Old]"), "the old measure command is gone: {text}");
        Ok(())
    }

    #[test]
    fn a_malformed_measure_statement_fails_the_read_and_the_rewrite() -> Result<()> {
        // A valid statement followed by one without `=` used to look like a command with no
        // measures: the read returned a partial list and the rewrite appended the requested
        // measures beside the broken definition it could not remove.
        let script = "<Load><MdxScript><Commands><Command><Text>CREATE MEASURE 'Sales'[Good] = 1;\n\
                      CREATE MEASURE 'Sales'[Bad]</Text></Command></Commands><CalculationProperties/></MdxScript></Load>";
        let container = synthetic_container(script)?;
        let error = read_measures(&container).expect_err("the malformed statement is reported");
        assert!(error.to_string().contains("CREATE MEASURE"), "{error}");
        let measure = ModelMeasure { table: "Sales".to_string(), name: "New".to_string(), formula: "2".to_string(), format: String::new() };
        assert!(write_measures(&container, std::slice::from_ref(&measure)).is_err(), "the rewrite refuses");
        Ok(())
    }

    #[test]
    fn log_size_update_matches_the_decoded_storage_path() -> Result<()> {
        // The script lookup decodes the XML text, so the size update must too: a raw
        // `<StoragePath>` scan found no entry for an escaped name and kept the old size.
        let log = "<BackupLog><BackupFile><Path>MdxScript.1.scr.xml</Path><StoragePath>A&amp;B</StoragePath><Size>10</Size></BackupFile></BackupLog>";
        let mut content = vec![0xFF, 0xFE];
        content.extend_from_slice(&encode_utf16(log));
        let updated = update_log_content(&content, "A&B", 42)?.ok_or_else(|| ModelFileError::Corrupt("no update".into()))?;
        let text = decode_utf16(updated.strip_prefix(&[0xFF, 0xFE]).unwrap_or(&updated), true)?;
        assert!(text.contains("<StoragePath>A&amp;B</StoragePath><Size>42</Size>"), "{text}");

        // A namespace-prefixed element names the same entry.
        let log = "<x:BackupLog><x:BackupFile><x:Path>MdxScript.1.scr.xml</x:Path><x:StoragePath>A&amp;B</x:StoragePath>\
                   <x:Size>10</x:Size></x:BackupFile></x:BackupLog>";
        let mut content = vec![0xFF, 0xFE];
        content.extend_from_slice(&encode_utf16(log));
        let updated = update_log_content(&content, "A&B", 42)?.ok_or_else(|| ModelFileError::Corrupt("no update".into()))?;
        let text = decode_utf16(updated.strip_prefix(&[0xFF, 0xFE]).unwrap_or(&updated), true)?;
        assert!(text.contains("<x:StoragePath>A&amp;B</x:StoragePath><x:Size>42</x:Size>"), "{text}");

        // A CDATA section or a comment inside the path text decodes like the tree reader does.
        for path in ["<![CDATA[SCRIPT]]>", "SCR<!-- split -->IPT"] {
            let log = format!(
                "<BackupLog><BackupFile><Path>MdxScript.1.scr.xml</Path><StoragePath>{path}</StoragePath><Size>10</Size></BackupFile></BackupLog>"
            );
            let mut content = vec![0xFF, 0xFE];
            content.extend_from_slice(&encode_utf16(&log));
            let updated = update_log_content(&content, "SCRIPT", 42)?.ok_or_else(|| ModelFileError::Corrupt("no update".into()))?;
            let text = decode_utf16(updated.strip_prefix(&[0xFF, 0xFE]).unwrap_or(&updated), true)?;
            assert!(text.contains("<Size>42</Size>"), "the CDATA/comment path still updates its size: {text}");
        }
        Ok(())
    }

    /// Decodes the container's MDX script back to text.
    fn script_text_of(data: &[u8]) -> Result<String> {
        let container = Container::parse(data)?;
        let index = container.measure_script_index()?.ok_or(ModelFileError::NoMeasureScript)?;
        let content = container.decode_entry(&container.entries[index])?;
        Ok(content_text(&content).into_owned())
    }
}
