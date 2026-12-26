#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use super::*;
fn read(bytes: &[u8]) -> Result<Workbook> {
    let (wb, report) = super::read(bytes)?;
    let (owned, owned_report) = super::read_owned(bytes.to_vec())?;
    assert_eq!(wb, owned);
    assert_eq!(report.warnings, owned_report.warnings);
    Ok(wb)
}
use parquet::{data_type::Int64Type, file::properties::WriterProperties, schema::parser::parse_message_type};

fn sheet() -> Sheet {
    let mut s = Sheet::new("Data");
    for (col, name) in ["Name", "Amount", "Active"].iter().enumerate() {
        s.set_value(CellRef::new(0, col as u32), Value::Text((*name).into()));
    }
    s
}
fn roundtrip(s: &Sheet) -> Workbook {
    read(&write(s).unwrap()).unwrap()
}

#[test]
fn typed_values_nulls_empty_strings_and_formula_like_text_roundtrip() {
    let mut s = sheet();
    s.set_value(CellRef::new(1, 0), Value::Text("=SUM(1,2)".into()));
    s.set_value(CellRef::new(2, 0), Value::Text("".into()));
    s.set_value(CellRef::new(3, 0), Value::Text("Unicode: café 日本語".into()));
    s.set_value(CellRef::new(1, 1), Value::Number(-12.5));
    s.set_value(CellRef::new(3, 1), Value::Number(0.0));
    s.set_value(CellRef::new(2, 2), Value::Bool(false));
    s.set_value(CellRef::new(3, 2), Value::Bool(true));
    let wb = roundtrip(&s);
    let got = wb.sheet(0).unwrap();
    for row in 0..4 {
        for col in 0..3 {
            assert_eq!(got.value(CellRef::new(row, col)), s.value(CellRef::new(row, col)));
        }
    }
    assert!(got.cell(CellRef::new(1, 0)).unwrap().formula.is_none());
}

#[test]
fn multiple_row_groups_and_header_only_table() {
    let mut s = sheet();
    assert_eq!(roundtrip(&s).sheet(0).unwrap().cells.len(), 3);
    for row in 1..=8200 {
        s.set_value(CellRef::new(row, 1), Value::Number(f64::from(row)));
    }
    let bytes = write(&s).unwrap();
    let reader = SerializedFileReader::new(Bytes::from(bytes.clone())).unwrap();
    assert_eq!(reader.num_row_groups(), 3);
    let wb = read(&bytes).unwrap();
    assert_eq!(wb.sheet(0).unwrap().value(CellRef::new(8200, 1)), Value::Number(8200.0));
}

fn integers(converted: ConvertedType, values: &[i64], compression: parquet::basic::Compression) -> Vec<u8> {
    let field =
        Type::primitive_type_builder("value", Physical::INT64).with_repetition(Repetition::REQUIRED).with_converted_type(converted).build().unwrap();
    let schema = Arc::new(Type::group_type_builder("test").with_fields(vec![Arc::new(field)]).build().unwrap());
    let properties = Arc::new(WriterProperties::builder().set_compression(compression).build());
    let mut writer = SerializedFileWriter::new(Vec::new(), schema, properties).unwrap();
    let mut group = writer.next_row_group().unwrap();
    let mut col = group.next_column().unwrap().unwrap();
    col.typed::<Int64Type>().write_batch(values, None, None).unwrap();
    col.close().unwrap();
    group.close().unwrap();
    writer.into_inner().unwrap()
}

#[test]
fn large_integers_are_exact_text_not_rounded() {
    let bytes = integers(ConvertedType::INT_64, &[9_007_199_254_740_992, 9_007_199_254_740_993, i64::MIN], parquet::basic::Compression::SNAPPY);
    let wb = read(&bytes).unwrap();
    let s = wb.sheet(0).unwrap();
    assert_eq!(s.value(CellRef::new(1, 0)), Value::Number(9_007_199_254_740_992.0));
    assert_eq!(s.value(CellRef::new(2, 0)), Value::Text("9007199254740993".into()));
    assert_eq!(s.value(CellRef::new(3, 0)), Value::Text(i64::MIN.to_string().into()));
}

#[test]
fn common_compression_codecs() {
    use parquet::basic::Compression as C;
    let codecs = [C::UNCOMPRESSED, C::SNAPPY, C::GZIP(Default::default()), C::BROTLI(Default::default()), C::LZ4_RAW];
    for codec in codecs {
        let bytes = integers(ConvertedType::INT_64, &[5, 10], codec);
        assert!(read(&bytes).is_ok(), "{codec:?}");
    }
    #[cfg(not(target_arch = "wasm32"))]
    assert!(read(&integers(ConvertedType::INT_64, &[5], C::ZSTD(Default::default()))).is_ok());
}

#[test]
fn timestamp_and_date_values_get_number_formats() {
    let wb = read(&integers(ConvertedType::TIMESTAMP_MICROS, &[0, 1_000_000], parquet::basic::Compression::SNAPPY)).unwrap();
    let s = wb.sheet(0).unwrap();
    assert_eq!(s.value(CellRef::new(1, 0)), Value::Number(25569.0));
    assert!(wb.styles.get(s.style_id(CellRef::new(1, 0))).num_fmt.as_str().contains("yyyy"));
    assert_eq!(value(Field::Date(0)).unwrap(), Value::Number(25569.0));
    assert_eq!(value(Field::TimeMillis(43_200_000)).unwrap(), Value::Number(0.5));
}

#[test]
fn export_refuses_mixed_types_bad_headers_and_errors() {
    let mut s = sheet();
    s.set_value(CellRef::new(1, 1), Value::Number(1.0));
    s.set_value(CellRef::new(2, 1), Value::Text("2".into()));
    assert!(write(&s).unwrap_err().to_string().contains("consistent type"));
    s.remove_cell(CellRef::new(2, 1));
    s.set_value(CellRef::new(0, 1), Value::Text("Name".into()));
    assert!(write(&s).unwrap_err().to_string().contains("unique"));
    s.set_value(CellRef::new(0, 1), Value::Number(5.0));
    assert!(write(&s).unwrap_err().to_string().contains("text header"));
    s.set_value(CellRef::new(0, 1), Value::Text("Amount".into()));
    s.set_value(CellRef::new(1, 1), Value::Error(gridcraft_core::CellError::Value));
    assert!(write(&s).unwrap_err().to_string().contains("cell errors"));
}

#[test]
fn empty_and_sparse_huge_sheets_fail_without_expansion() {
    assert!(write(&Sheet::new("Empty")).is_err());
    let mut s = sheet();
    s.set_value(CellRef::new(MAX_ROWS - 1, MAX_COLS - 1), Value::Bool(true));
    assert!(write(&s).unwrap_err().to_string().contains("budget"));
}

#[test]
fn truncated_and_random_bytes_never_panic() {
    let bytes = integers(ConvertedType::INT_64, &[1, 2], parquet::basic::Compression::SNAPPY);
    for end in 0..bytes.len() {
        assert!(read(&bytes[..end]).is_err());
        assert!(super::read_owned(bytes[..end].to_vec()).is_err());
    }
    let mut seed = 1u64;
    for len in 0..256 {
        let mut bytes = vec![0; len];
        for b in &mut bytes {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            *b = (seed >> 32) as u8;
        }
        assert!(read(&bytes).is_err());
    }
}

#[test]
fn nested_schema_is_rejected_before_decoder() {
    let schema = Arc::new(parse_message_type("message test { OPTIONAL group nested { REQUIRED INT64 n; } }").unwrap());
    let bytes = SerializedFileWriter::new(Vec::new(), schema, Default::default()).unwrap().into_inner().unwrap();
    assert!(read(&bytes).unwrap_err().to_string().contains("Nested"));
}

#[test]
fn text_and_nonfinite_limits_are_explicit() {
    assert!(value(Field::Double(f64::NAN)).is_err());
    assert!(value(Field::Str("x".repeat(MAX_TEXT_BYTES + 1))).is_err());
    let mut s = sheet();
    s.set_value(CellRef::new(1, 0), Value::Text("x".repeat(MAX_TEXT_BYTES + 1).into()));
    assert!(write(&s).is_err());
}

#[test]
fn mutated_real_envelopes_do_not_panic() {
    let original = integers(ConvertedType::INT_64, &[1, 2, 3], parquet::basic::Compression::SNAPPY);
    for at in 0..original.len() {
        let mut bytes = original.clone();
        bytes[at] ^= 0x80;
        let result = std::panic::catch_unwind(|| read(&bytes));
        assert!(result.is_ok(), "panic at mutated byte {at}");
        let owned = std::panic::catch_unwind(|| super::read_owned(bytes));
        assert!(owned.is_ok(), "owned panic at mutated byte {at}");
    }
}

#[test]
fn null_only_rows_have_an_explicit_import_notice() {
    let schema = Arc::new(parse_message_type("message test { OPTIONAL INT64 value; }").unwrap());
    let mut writer = SerializedFileWriter::new(Vec::new(), schema, Default::default()).unwrap();
    let mut group = writer.next_row_group().unwrap();
    let mut col = group.next_column().unwrap().unwrap();
    col.typed::<Int64Type>().write_batch(&[], Some(&[0, 0]), None).unwrap();
    col.close().unwrap();
    group.close().unwrap();
    let bytes = writer.into_inner().unwrap();
    let (wb, report) = super::read(&bytes).unwrap();
    assert_eq!(wb.sheet(0).unwrap().used_range().unwrap().a1(), "A1");
    assert_eq!(report.warnings.len(), 1);
    assert!(report.warnings[0].contains("2 trailing"));
}

#[test]
fn invalid_model_coordinates_are_refused_before_arithmetic() {
    let mut s = Sheet::new("Invalid");
    s.set_value(CellRef::new(0, 0), Value::Text("Header".into()));
    s.set_value(CellRef::new(u32::MAX, u32::MAX), Value::Text("Header".into()));
    assert!(write(&s).unwrap_err().to_string().contains("worksheet dimensions"));
}

#[test]
fn damaged_nullable_pages_do_not_unwind() {
    let mut table = sheet();
    for row in 1..=16 {
        if row % 3 != 0 {
            table.set_value(CellRef::new(row, 0), Value::Text(format!("Row {row}").into()));
            table.set_value(CellRef::new(row, 1), Value::Number(f64::from(row)));
            table.set_value(CellRef::new(row, 2), Value::Bool(row % 2 == 0));
        }
    }
    let original = write(&table).unwrap();
    for offset in 4..limits::footer(&original).unwrap() {
        for bit in 0..8 {
            let mut damaged = original.clone();
            damaged[offset] ^= 1 << bit;
            let _ = super::read_owned(damaged);
        }
    }
}

#[test]
fn repeated_dictionary_values_charge_each_cell_to_the_text_budget() {
    let mut s = sheet();
    for row in 1..=3 {
        s.set_value(CellRef::new(row, 0), Value::Text("repeat".into()));
    }
    let data = Bytes::from(write(&s).unwrap());
    let footer = limits::footer(&data).unwrap();
    assert!(read_buffer(data.clone(), footer, 18, None).is_ok());
    assert!(read_buffer(data, footer, 17, None).unwrap_err().to_string().contains("expanded text"));
}

#[test]
fn projection_preserves_requested_order_nulls_and_types_across_row_groups() {
    let mut s = sheet();
    s.set_value(CellRef::new(1, 0), Value::text("omitted"));
    s.set_value(CellRef::new(1, 1), Value::Number(7.0));
    s.set_value(CellRef::new(4097, 2), Value::Bool(false));
    let data = write(&s).unwrap();
    let columns = ["Active".to_owned(), "Amount".to_owned()];
    let (wb, _) = read_columns(&data, &columns).unwrap();
    assert_eq!(read_owned_columns(data, &columns).unwrap().0, wb);
    let sh = wb.active().unwrap();
    let at = |r, c| sh.value(CellRef::new(r, c));
    assert_eq!(at(0, 0), Value::text("Active"));
    assert_eq!(at(0, 1), Value::text("Amount"));
    assert_eq!(at(0, 2), Value::Empty);
    assert_eq!(at(1, 0), Value::Empty);
    assert_eq!(at(1, 1), Value::Number(7.0));
    assert_eq!(at(4097, 0), Value::Bool(false));
}

#[test]
fn projection_rejects_missing_or_duplicate_fields_and_empty_selections() {
    let data = write(&sheet()).unwrap();
    for names in [vec![], vec!["name".into()], vec!["Name".into(), "Name".into()]] {
        assert!(read_columns(&data, &names).is_err());
    }
}

#[test]
fn projection_does_not_parse_unrequested_pages() {
    let mut s = sheet();
    s.set_value(CellRef::new(1, 0), Value::text("skip"));
    s.set_value(CellRef::new(1, 1), Value::Number(5.0));
    let mut data = write(&s).unwrap();
    let reader = SerializedFileReader::new(Bytes::from(data.clone())).unwrap();
    let chunk = reader.metadata().row_group(0).column(0);
    let first_page = chunk.dictionary_page_offset().unwrap_or(chunk.data_page_offset()) as usize;
    data[first_page] = 0;
    assert!(read(&data).is_err());
    assert!(read_columns(&data, &["Name".into()]).is_err());
    let (wb, _) = read_columns(&data, &["Amount".into()]).unwrap();
    assert_eq!(wb.active().unwrap().value(CellRef::new(1, 0)), Value::Number(5.0));
}

fn texts(values: &[&str], properties: WriterProperties) -> Vec<u8> {
    let schema = Arc::new(parse_message_type("message test { OPTIONAL BYTE_ARRAY value (UTF8); }").unwrap());
    let mut writer = SerializedFileWriter::new(Vec::new(), schema, Arc::new(properties)).unwrap();
    let mut group = writer.next_row_group().unwrap();
    let mut col = group.next_column().unwrap().unwrap();
    // A null leads, so the page has levels before its values.
    let mut levels = vec![1; values.len() + 1];
    levels[0] = 0;
    let data: Vec<ByteArray> = values.iter().map(|v| ByteArray::from(*v)).collect();
    col.typed::<ByteArrayType>().write_batch(&data, Some(&levels), None).unwrap();
    col.close().unwrap();
    group.close().unwrap();
    writer.into_inner().unwrap()
}

#[test]
fn delta_text_reads_in_every_codec_and_page_version() {
    use parquet::{
        basic::{Compression as C, Encoding},
        file::properties::WriterVersion,
    };
    // Enough values of varying length and shared prefixes for several blocks of deltas.
    let owned: Vec<String> = (0..700usize).map(|i| format!("row {}{}", i / 7, "é".repeat(i * 37 % 90))).collect();
    let values: Vec<&str> = owned.iter().map(String::as_str).collect();
    for version in [WriterVersion::PARQUET_1_0, WriterVersion::PARQUET_2_0] {
        for encoding in [Encoding::DELTA_LENGTH_BYTE_ARRAY, Encoding::DELTA_BYTE_ARRAY] {
            for codec in [
                C::UNCOMPRESSED,
                C::SNAPPY,
                C::GZIP(Default::default()),
                C::BROTLI(Default::default()),
                C::LZ4,
                C::LZ4_RAW,
                C::ZSTD(Default::default()),
            ] {
                let properties = WriterProperties::builder()
                    .set_writer_version(version)
                    .set_dictionary_enabled(false)
                    .set_encoding(encoding)
                    .set_compression(codec)
                    .build();
                let wb = read(&texts(&values, properties)).unwrap_or_else(|e| panic!("{version:?} {encoding} {codec:?}: {e}"));
                let sheet = wb.sheet(0).unwrap();
                for (row, text) in (2..).zip(&values) {
                    assert_eq!(sheet.value(CellRef::new(row, 0)), Value::Text((*text).into()));
                }
            }
        }
    }
}

#[test]
fn a_page_that_expands_past_its_declared_size_is_refused_while_decompressing() {
    use parquet::basic::Compression as C;
    use std::io::Write as _;
    let zeros = vec![0u8; 8 << 20];
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gzip.write_all(&zeros).unwrap();
    let mut brotli = brotli::CompressorWriter::new(Vec::new(), 4096, 5, 22);
    brotli.write_all(&zeros).unwrap();
    let mut lz4 = lz4_flex::frame::FrameEncoder::new(Vec::new());
    lz4.write_all(&zeros).unwrap();
    for (codec, page) in
        [(C::GZIP(Default::default()), gzip.finish().unwrap()), (C::BROTLI(Default::default()), brotli.into_inner()), (C::LZ4, lz4.finish().unwrap())]
    {
        assert!(payload::decompressed_size(codec, &page, zeros.len()).is_ok(), "{codec:?}");
        assert!(payload::decompressed_size(codec, &page, 1).unwrap_err().to_string().contains("size it declares"), "{codec:?}");
    }
}

#[test]
fn delta_pages_cannot_claim_more_values_or_text_than_they_hold() {
    use parquet::basic::Encoding;
    let properties = |encoding| {
        WriterProperties::builder()
            .set_dictionary_enabled(false)
            .set_statistics_enabled(parquet::file::properties::EnabledStatistics::None)
            .set_encoding(encoding)
            .build()
    };
    // The list of lengths starts with its block size (128), miniblocks (4) and value count.
    let header = [0x80, 0x01, 4, 100];
    let bytes = texts(&["ab"; 100], properties(Encoding::DELTA_LENGTH_BYTE_ARRAY));
    let at = bytes.windows(4).position(|w| w == header).unwrap();
    // A longer count takes the bytes of the first length after it: about 2^27 values.
    let mut counts = bytes;
    counts[at + 3..at + 7].copy_from_slice(&[0xff, 0xff, 0xff, 0x3f]);
    assert!(read(&counts).unwrap_err().to_string().contains("more values"));

    // One long value that every later one repeats: a small page, expanded past the budget.
    let long = "x".repeat(1 << 20);
    let bomb = texts(&vec![long.as_str(); 600], properties(Encoding::DELTA_BYTE_ARRAY));
    assert!(bomb.len() < 4 << 20);
    let bytes = Bytes::from(bomb);
    let reader = SerializedFileReader::new(bytes.clone()).unwrap();
    let delta = limits::pages(&bytes, reader.metadata(), limits::footer(&bytes).unwrap(), None).unwrap();
    assert!(payload::delta_pages(&reader, &delta).unwrap_err().to_string().contains("decoded-data budget"));
}

#[test]
fn export_refuses_column_names_its_own_reader_could_not_open() {
    let mut s = Sheet::new("Wide");
    for col in 0..20 {
        s.set_value(CellRef::new(0, col), Value::Text(format!("{col:02}{}", "n".repeat(MAX_TEXT_BYTES - 2)).into()));
    }
    assert!(write(&s).unwrap_err().to_string().contains("column names"));
}

#[test]
fn delta_pages_cannot_hold_more_values_than_their_column() {
    let properties =
        WriterProperties::builder().set_dictionary_enabled(false).set_encoding(parquet::basic::Encoding::DELTA_LENGTH_BYTE_ARRAY).build();
    let mut bytes = texts(&["ab"; 100], properties);
    // The page header's value count, 101 with the leading null, as a compact-Thrift field.
    let at = bytes.windows(3).position(|w| w == [0x15, 0xca, 0x01]).unwrap();
    bytes[at + 1] = 0xcc;
    assert!(read(&bytes).unwrap_err().to_string().contains("more values than their column"));
}
