use gridcraft_core::{CellRef, DateSystem, MAX_COLS, Value};
use gridcraft_model::{CsvEncoding, Sheet, Workbook};

use crate::csv::{decode_text, decode_text_as, sniff_delimiter};
use crate::{
    CsvOptions, Format, IoError, read_csv, read_csv_with_report, sniff, write_csv, write_csv_encoded, write_csv_encoded_report, write_csv_limited,
};
use craft_csv::parse_records;

fn v(wb: &Workbook, r: u32, c: u32) -> Value {
    wb.sheet(0).unwrap().value(CellRef::new(r, c))
}

#[test]
fn quoting_and_newlines() {
    let src = "a,\"b,c\",\"say \"\"hi\"\"\"\r\n\"multi\nline\",,3\n\nlast";
    let wb = read_csv(src.as_bytes(), &CsvOptions::default()).unwrap();
    assert_eq!(wb.sheets[0].name, "Sheet1");
    assert_eq!(v(&wb, 0, 0), Value::text("a"));
    assert_eq!(v(&wb, 0, 1), Value::text("b,c"));
    assert_eq!(v(&wb, 0, 2), Value::text("say \"hi\""));
    assert_eq!(v(&wb, 1, 0), Value::text("multi\nline"));
    assert_eq!(v(&wb, 1, 1), Value::Empty);
    assert_eq!(v(&wb, 1, 2), Value::Number(3.0));
    assert_eq!(v(&wb, 2, 0), Value::Empty);
    assert_eq!(v(&wb, 3, 0), Value::text("last"));
}

fn date(y: i64, m: i64, d: i64) -> Value {
    Value::Number(gridcraft_core::date::serial_from_ymd(DateSystem::D1900, y, m, d).unwrap())
}

#[test]
fn day_first_columns_read_ambiguous_dates_day_first() {
    let src = "CustomerID,Name,City,SignupDate,RenewalDate,CardNumber,Balance\n\
        00123,Zoë Ångström,Malmö,03/04/2026,25/12/2026,4111111111111111,1234.50\n\
        00456,José Núñez,São Paulo,12/01/2026,01/02/2027,5500005555555559,99.90\n\
        00789,Françoise Lefèvre,Besançon,31/05/2026,30/11/2026,4012888888881881,0.00\n\
        01000,Jürgen Weiß,Köln,07/08/2026,13/09/2026,3530111333300000,-15.25\n";
    let (wb, report) = read_csv_with_report(src.as_bytes(), &CsvOptions::default()).unwrap();
    // A value that reads only day first (31/05, 25/12) makes the whole column day first.
    assert_eq!(v(&wb, 1, 3), date(2026, 4, 3));
    assert_eq!(v(&wb, 2, 3), date(2026, 1, 12));
    assert_eq!(v(&wb, 3, 3), date(2026, 5, 31));
    assert_eq!(v(&wb, 4, 3), date(2026, 8, 7));
    assert_eq!(v(&wb, 1, 4), date(2026, 12, 25));
    assert_eq!(v(&wb, 2, 4), date(2027, 2, 1));
    assert_eq!(v(&wb, 3, 4), date(2026, 11, 30));
    assert_eq!(v(&wb, 4, 4), date(2026, 9, 13));
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn month_first_columns_keep_month_first_without_a_warning() {
    let (wb, report) = read_csv_with_report(b"When\n12/31/2026\n01/02/2027\n", &CsvOptions::default()).unwrap();
    assert_eq!(v(&wb, 1, 0), date(2026, 12, 31));
    assert_eq!(v(&wb, 2, 0), date(2027, 1, 2));
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn an_all_ambiguous_date_column_keeps_month_first_and_warns() {
    let (wb, report) = read_csv_with_report(b"When\n03/04/2026\n12/01/2026\n", &CsvOptions::default()).unwrap();
    assert_eq!(v(&wb, 1, 0), date(2026, 3, 4));
    assert_eq!(v(&wb, 2, 0), date(2026, 12, 1));
    assert!(report.warnings.iter().any(|w| w.contains("column A") && w.contains("ambiguous")), "{:?}", report.warnings);
    // Keeping every field as text reads no dates, so there is no order to guess.
    let (_, report) = read_csv_with_report(b"When\n03/04/2026\n12/01/2026\n", &CsvOptions { parse_values: false, ..Default::default() }).unwrap();
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn a_column_with_both_orders_keeps_its_dates_as_text_and_warns() {
    let (wb, report) = read_csv_with_report(b"When\n31/05/2026\n12/31/2026\n", &CsvOptions::default()).unwrap();
    assert_eq!(v(&wb, 1, 0), Value::text("31/05/2026"));
    assert_eq!(v(&wb, 2, 0), Value::text("12/31/2026"));
    assert!(report.warnings.iter().any(|w| w.contains("column A") && w.contains("both day-first and month-first")), "{:?}", report.warnings);
}

#[test]
fn dashes_and_two_digit_years_follow_the_column_order() {
    let (wb, report) = read_csv_with_report(b"When\n31-05-26\n03-04-26\n", &CsvOptions::default()).unwrap();
    assert_eq!(v(&wb, 1, 0), date(2026, 5, 31));
    assert_eq!(v(&wb, 2, 0), date(2026, 4, 3));
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);

    let (wb, report) = read_csv_with_report(b"When\n12-31-26\n01-02-27\n", &CsvOptions::default()).unwrap();
    assert_eq!(v(&wb, 1, 0), date(2026, 12, 31));
    assert_eq!(v(&wb, 2, 0), date(2027, 1, 2));
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn a_day_first_date_and_time_is_read_day_first() {
    let (wb, report) = read_csv_with_report(b"When\n31/05/2026 10:30\n03/04/2026 10:30\n", &CsvOptions::default()).unwrap();
    let at = |y, m, d| Value::Number(gridcraft_core::date::serial_from_ymd(DateSystem::D1900, y, m, d).unwrap() + 10.5 / 24.0);
    assert_eq!(v(&wb, 1, 0), at(2026, 5, 31));
    assert_eq!(v(&wb, 2, 0), at(2026, 4, 3));
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn iso_dates_are_not_reordered_by_their_column() {
    let wb = read_csv(b"When\n31/05/2026\n2026-03-04\n", &CsvOptions::default()).unwrap();
    assert_eq!(v(&wb, 1, 0), date(2026, 5, 31));
    assert_eq!(v(&wb, 2, 0), date(2026, 3, 4));
}

#[test]
fn values_and_formats() {
    let src = "1,2.5,\"1,234\",50%,TRUE,#N/A,2026-03-04,$5.00,'007,text";
    let wb = read_csv(src.as_bytes(), &CsvOptions::default()).unwrap();
    assert_eq!(v(&wb, 0, 0), Value::Number(1.0));
    assert_eq!(v(&wb, 0, 1), Value::Number(2.5));
    assert_eq!(v(&wb, 0, 2), Value::Number(1234.0));
    assert_eq!(v(&wb, 0, 3), Value::Number(0.5));
    assert_eq!(v(&wb, 0, 4), Value::Bool(true));
    assert!(v(&wb, 0, 5).is_error());
    assert!(v(&wb, 0, 6).is_number());
    let s = wb.sheet(0).unwrap();
    let st = wb.styles.get(s.cell(CellRef::new(0, 6)).unwrap().style);
    assert_ne!(st.num_fmt.as_str(), "General");
    assert_eq!(v(&wb, 0, 8), Value::text("007"));
    // 1904 dates differ from 1900 dates.
    let wb2 = read_csv(b"2026-03-04", &CsvOptions { date_system: DateSystem::D1904, ..Default::default() }).unwrap();
    assert_eq!(wb2.date_system, DateSystem::D1904);
    assert_eq!(v(&wb, 0, 6).as_f64().unwrap() - v(&wb2, 0, 0).as_f64().unwrap(), 1462.0);
    // parse_values off keeps text.
    let wb3 = read_csv(b"1,TRUE", &CsvOptions { parse_values: false, ..Default::default() }).unwrap();
    assert_eq!(v(&wb3, 0, 0), Value::text("1"));
}

#[test]
fn encodings() {
    let mut b = vec![0xEF, 0xBB, 0xBF];
    b.extend_from_slice("é,x".as_bytes());
    assert_eq!(decode_text(&b), "é,x");
    let mut le = vec![0xFF, 0xFE];
    for u in "ü;1".encode_utf16() {
        le.extend_from_slice(&u.to_le_bytes());
    }
    assert_eq!(decode_text(&le), "ü;1");
    let mut be = vec![0xFE, 0xFF];
    for u in "ß".encode_utf16() {
        be.extend_from_slice(&u.to_be_bytes());
    }
    assert_eq!(decode_text(&be), "ß");
    assert_eq!(decode_text(&[0x80, b'a', 0xE9]), "€aé");
    let wb = read_csv(&le, &CsvOptions { delimiter: 0, ..Default::default() }).unwrap();
    assert_eq!(v(&wb, 0, 0), Value::text("ü"));
    assert_eq!(v(&wb, 0, 1), Value::Number(1.0));
}

/// A CP932 (Shift-JIS) CSV built in code — `日本語,かな,ｶﾅ,"a,b"` — never a binary fixture.
fn japanese_cp932() -> Vec<u8> {
    let mut b = vec![0x93, 0xFA, 0x96, 0x7B, 0x8C, 0xEA]; // 日本語
    b.push(b',');
    b.extend_from_slice(&[0x82, 0xA9, 0x82, 0xC8]); // かな (hiragana: `auto`'s signal)
    b.push(b',');
    b.extend_from_slice(&[0xB6, 0xC5]); // ｶﾅ (halfwidth katakana)
    b.push(b',');
    b.extend_from_slice(b"\"a,b\"\r\n");
    b
}

/// A sheet holding `日本語,かな,ｶﾅ,"a,b"` in row 1.
fn japanese_sheet() -> Workbook {
    let mut wb = Workbook::new();
    let mut s = Sheet::new("S");
    for (col, text) in ["日本語", "かな", "ｶﾅ", "a,b"].into_iter().enumerate() {
        s.set_value(CellRef::new(0, col as u32), Value::text(text));
    }
    wb.sheets = vec![std::sync::Arc::new(s)];
    wb
}

/// The Shift-JIS reading of a CSV: `Auto` picks it up from the kana in the text (the fixture also
/// holds kanji and half-width katakana, neither of which the detection counts), an explicit
/// `ShiftJis` (or its `cp932` spelling) forces it, and `Windows1252` stays the Latin-1 reading of
/// the same bytes.
#[test]
fn shift_jis_import_under_auto_and_explicit() {
    let bytes = japanese_cp932();
    for (label, encoding) in [("auto", CsvEncoding::Auto), ("shift_jis", CsvEncoding::ShiftJis)] {
        let wb = read_csv(&bytes, &CsvOptions { encoding, ..Default::default() }).unwrap();
        for (col, text) in ["日本語", "かな", "ｶﾅ", "a,b"].into_iter().enumerate() {
            assert_eq!(v(&wb, 0, col as u32), Value::text(text), "{label} column {col}");
        }
        assert_eq!(wb.csv_encoding, Some(CsvEncoding::ShiftJis), "{label}");
    }
    assert_eq!("cp932".parse::<CsvEncoding>(), Ok(CsvEncoding::ShiftJis));
    // The same bytes forced through Windows-1252 stay exactly that reading:
    // 0x93 0xFA 0x96 0x7B 0x8C 0xEA is “ú–{Œê, and 0xB6 0xC5 is ¶Å.
    let latin = read_csv(&bytes, &CsvOptions { encoding: CsvEncoding::Windows1252, ..Default::default() }).unwrap();
    assert_eq!(v(&latin, 0, 0), Value::text("\u{201C}\u{FA}\u{2013}{\u{152}\u{EA}"));
    assert_eq!(v(&latin, 0, 2), Value::text("\u{B6}\u{C5}"));
    assert_eq!(latin.csv_encoding, Some(CsvEncoding::Windows1252));
}

/// `Auto` must not steal a Western file: a CP932 reading needs evidence that Windows-1252 cannot
/// produce (the existing `encodings` assertions are the reference). Every single CP932 byte from
/// `0xA1` to `0xDF` is a half-width katakana and that same range is `À`–`ß` and `¡`–`¿` in
/// Windows-1252, so counting half-width katakana would read German and French files as Japanese —
/// the maintainer's `Straße,Änderung` repro.
#[test]
fn auto_does_not_steal_windows_1252() {
    assert_eq!(decode_text(&[0x80, b'a', 0xE9]), "€aé");
    let wb = read_csv(&[b'c', b'a', b'f', 0xE9, b',', 0x80], &CsvOptions::default()).unwrap();
    assert_eq!(v(&wb, 0, 0), Value::text("café"));
    assert_eq!(v(&wb, 0, 1), Value::text("€"));
    assert_eq!(wb.csv_encoding, Some(CsvEncoding::Windows1252));
    // The exact repro from the review: 0xDF (ß) and 0xC4 (Ä) are half-width katakana in CP932.
    let strasse = [0x53, 0x74, 0x72, 0x61, 0xDF, 0x65, 0x2C, 0xC4, 0x6E, 0x64, 0x65, 0x72, 0x75, 0x6E, 0x67];
    let wb = read_csv(&strasse, &CsvOptions::default()).unwrap();
    assert_eq!(v(&wb, 0, 0), Value::text("Straße"));
    assert_eq!(v(&wb, 0, 1), Value::text("Änderung"));
    assert_eq!(wb.csv_encoding, Some(CsvEncoding::Windows1252));
    // `Ärger`, `Größe` and `Ça va` have the same shape: high bytes that CP932 calls half-width kana.
    for (bytes, text) in [
        (&[0xC4u8, b'r', b'g', b'e', b'r'][..], "Ärger"),
        (&[b'G', b'r', 0xF6, 0xDF, b'e'], "Größe"),
        (&[0xC7, b'a', b' ', b'v', b'a'], "Ça va"),
        (&[b'a', 0xB6], "a¶"),
    ] {
        let wb = read_csv(bytes, &CsvOptions::default()).unwrap();
        assert_eq!(v(&wb, 0, 0), Value::text(text), "{bytes:02X?}");
        assert_eq!(wb.csv_encoding, Some(CsvEncoding::Windows1252), "{bytes:02X?}");
    }
    // An accented letter followed by an ASCII letter forms one valid CP932 pair (`é` is `0xE9` and
    // `n` is a valid trail byte), so a clean CP932 read can hold lone ideographs: one pair in a row
    // is not evidence of Japanese. `Prénom,März` and `Größe,Länge` are the reviewer's cases.
    for (bytes, first, second) in [
        (&[b'P', b'r', 0xE9, b'n', b'o', b'm', b',', b'M', 0xE4, b'r', b'z'][..], "Prénom", "März"),
        (&[b'G', b'r', 0xF6, 0xDF, b'e', b',', b'L', 0xE4, b'n', b'g', b'e'], "Größe", "Länge"),
    ] {
        let wb = read_csv(bytes, &CsvOptions::default()).unwrap();
        assert_eq!(v(&wb, 0, 0), Value::text(first), "{bytes:02X?}");
        assert_eq!(v(&wb, 0, 1), Value::text(second), "{bytes:02X?}");
        assert_eq!(wb.csv_encoding, Some(CsvEncoding::Windows1252), "{bytes:02X?}");
    }
    // Kana is the only automatic signal, so accented words whose bytes also decode cleanly as
    // CP932 (`préférée`, `élèves`, `évènement`, `Hämäläinen` — the reviewer's cases) stay
    // Windows-1252.
    for (bytes, text) in [
        (&[b'p', b'r', 0xE9, b'f', 0xE9, b'r', 0xE9, b'e'][..], "préférée"),
        (&[0xE9, b'l', 0xE8, b'v', b'e', b's'], "élèves"),
        (&[0xE9, b'v', 0xE8, b'n', b'e', b'm', b'e', b'n', b't'], "évènement"),
        (&[b'H', 0xE4, b'm', 0xE4, b'l', 0xE4, b'i', b'n', b'e', b'n'], "Hämäläinen"),
    ] {
        let wb = read_csv(bytes, &CsvOptions::default()).unwrap();
        assert_eq!(v(&wb, 0, 0), Value::text(text), "{bytes:02X?}");
        assert_eq!(wb.csv_encoding, Some(CsvEncoding::Windows1252), "{bytes:02X?}");
    }
}

/// A kanji-only CSV (no kana at all) still detects as Shift-JIS when its double-byte pairs are
/// dense, which is what a Japanese address column looks like: `東京都千代田区` is seven pairs and
/// only two Windows-1252 "character + letter" readings.
#[test]
fn a_kanji_only_csv_still_detects_when_its_pairs_are_dense() {
    // 東京都千代田区 in CP932.
    let chiyoda = [0x93u8, 0x8C, 0x8B, 0x9E, 0x93, 0x73, 0x90, 0xE7, 0x91, 0xE3, 0x93, 0x63, 0x8B, 0xE6];
    let wb = read_csv(&chiyoda, &CsvOptions::default()).unwrap();
    assert_eq!(v(&wb, 0, 0), Value::text("東京都千代田区"));
    assert_eq!(wb.csv_encoding, Some(CsvEncoding::ShiftJis));
    // 日本語,漢字 in CP932 (five pairs, no Windows-1252 reading to speak of).
    let bytes = [0x93u8, 0xFA, 0x96, 0x7B, 0x8C, 0xEA, b',', 0x8A, 0xBF, 0x8E, 0x9A];
    let wb = read_csv(&bytes, &CsvOptions::default()).unwrap();
    assert_eq!(v(&wb, 0, 0), Value::text("日本語"));
    assert_eq!(v(&wb, 0, 1), Value::text("漢字"));
    assert_eq!(wb.csv_encoding, Some(CsvEncoding::ShiftJis));
    // One lone pair is not dense enough: it is also one Windows-1252 character, so it stays
    // Windows-1252.
    let lone = [0x93u8, 0xFA];
    assert_eq!(read_csv(&lone, &CsvOptions::default()).unwrap().csv_encoding, Some(CsvEncoding::Windows1252));
}

/// Windows-1252 smart quotes around letters are valid CP932 too: `‘a’b` is `0x91 0x61 0x92 0x62`,
/// which decodes cleanly as `疎鍛`. It holds no kana, and its two pairs are matched by the two
/// "quote + letter" readings a Windows-1252 reader sees, so `auto` keeps the Windows-1252 text
/// (and a plain save never re-encodes the mis-read text as CP932).
#[test]
fn windows_1252_smart_quotes_are_not_shift_jis() {
    let bytes = [0x91u8, b'a', 0x92, b'b'];
    let wb = read_csv(&bytes, &CsvOptions::default()).unwrap();
    assert_eq!(v(&wb, 0, 0), Value::text("\u{2018}a\u{2019}b"));
    assert_eq!(wb.csv_encoding, Some(CsvEncoding::Windows1252));
}

/// Private-use characters come from CP932's user-defined area, so they are evidence the bytes are
/// not Japanese after all: `auto` keeps the Windows-1252 reading even when the decode holds kana.
#[test]
fn private_use_characters_reject_the_shift_jis_reading() {
    let mut bytes = vec![0x82, 0xA9, 0x82, 0xC8]; // かな
    bytes.extend_from_slice(&[0xF0, 0x40]); // CP932 user-defined area: U+E000
    let auto = read_csv(&bytes, &CsvOptions::default()).unwrap();
    assert_eq!(auto.csv_encoding, Some(CsvEncoding::Windows1252));
    let named = read_csv(&bytes, &CsvOptions { encoding: CsvEncoding::ShiftJis, ..Default::default() }).unwrap();
    assert_eq!(v(&named, 0, 0), Value::text("かな\u{E000}"));
}

/// Half-width katakana alone is ambiguous with Windows-1252, so `Auto` reads such a file as
/// Windows-1252 (the safer default the review suggested); naming `shift_jis` reads it correctly.
#[test]
fn halfwidth_katakana_alone_stays_windows_1252_but_an_explicit_shift_jis_reads_it() {
    let bytes = [0xB6u8, 0xC5, b',', 0xB1, 0xB2]; // ｶﾅ,ｱｲ in CP932 / ¶Å,±² in Windows-1252
    let auto = read_csv(&bytes, &CsvOptions::default()).unwrap();
    assert_eq!(auto.csv_encoding, Some(CsvEncoding::Windows1252));
    assert_eq!(v(&auto, 0, 0), Value::text("\u{B6}\u{C5}"));
    let sjis = read_csv(&bytes, &CsvOptions { encoding: CsvEncoding::ShiftJis, ..Default::default() }).unwrap();
    assert_eq!(v(&sjis, 0, 0), Value::text("ｶﾅ"));
    assert_eq!(v(&sjis, 0, 1), Value::text("ｱｲ"));
    assert_eq!(sjis.csv_encoding, Some(CsvEncoding::ShiftJis));
}

/// The detection wants a clean CP932 decode: one invalid byte in an otherwise Japanese file keeps
/// it on the Windows-1252 path (name `shift_jis` to read it). Documented trade-off of the review's
/// "no errors" rule.
#[test]
fn a_damaged_shift_jis_file_is_not_detected_as_japanese() {
    let mut bytes = vec![0x93, 0xFA, 0x96, 0x7B, 0x8C, 0xEA]; // 日本語
    bytes.push(0x81); // a lone lead byte: not a clean CP932 decode
    let auto = read_csv(&bytes, &CsvOptions::default()).unwrap();
    assert_eq!(auto.csv_encoding, Some(CsvEncoding::Windows1252));
    let named = read_csv(&bytes, &CsvOptions { encoding: CsvEncoding::ShiftJis, ..Default::default() }).unwrap();
    assert_eq!(v(&named, 0, 0), Value::text("日本語\u{FFFD}"));
}

/// Forcing UTF-8 on Shift-JIS bytes never falls back to another code page: the invalid sequences
/// become `U+FFFD` (a deliberate, documented lossy read), not silently some other text.
#[test]
fn explicit_utf8_on_shift_jis_bytes_is_deliberately_lossy() {
    let bytes = japanese_cp932();
    let (text, encoding) = decode_text_as(&bytes, CsvEncoding::Utf8);
    assert_eq!(text, String::from_utf8_lossy(&bytes));
    assert!(text.contains('\u{FFFD}') && !text.contains('日'));
    assert_eq!(encoding, Some(CsvEncoding::Utf8));
    let wb = read_csv(&bytes, &CsvOptions { encoding: CsvEncoding::Utf8, ..Default::default() }).unwrap();
    assert_ne!(v(&wb, 0, 0), Value::text("日本語"));
    assert!(v(&wb, 0, 0).display().contains('\u{FFFD}'), "{}", v(&wb, 0, 0).display());
    // A UTF-8 BOM is dropped under both UTF-8 spellings.
    let mut bom = vec![0xEF, 0xBB, 0xBF];
    bom.extend_from_slice("日本語".as_bytes());
    for encoding in [CsvEncoding::Utf8, CsvEncoding::Utf8Bom] {
        let wb = read_csv(&bom, &CsvOptions { encoding, ..Default::default() }).unwrap();
        assert_eq!(v(&wb, 0, 0), Value::text("日本語"), "{encoding:?}");
    }
}

/// Export: the default stays BOM-less UTF-8 byte for byte, `Utf8Bom` puts the BOM first, and a
/// Shift-JIS export is exactly the CP932 a Japanese Excel writes — reading it back is lossless.
#[test]
fn csv_export_encodings_round_trip() {
    let wb = japanese_sheet();
    let sh = wb.sheet(0).unwrap();
    let expected = "日本語,かな,ｶﾅ,\"a,b\"\r\n";
    let utf8 = write_csv(sh, b',', text_of(sh)).unwrap();
    assert_eq!(utf8, expected.as_bytes(), "the default export is still BOM-less UTF-8");
    assert_eq!(write_csv_encoded(sh, b',', 0, CsvEncoding::Utf8, text_of(sh)).unwrap(), utf8);
    // `Auto` is import-only: writing it is UTF-8 without a BOM.
    assert_eq!(write_csv_encoded(sh, b',', 0, CsvEncoding::Auto, text_of(sh)).unwrap(), utf8);
    let bom = write_csv_encoded(sh, b',', 0, CsvEncoding::Utf8Bom, text_of(sh)).unwrap();
    assert!(bom.starts_with(&[0xEF, 0xBB, 0xBF]), "{bom:?}");
    assert_eq!(bom.get(3..), Some(utf8.as_slice()), "the bytes after the BOM are UTF-8");
    let shift_jis = write_csv_encoded(sh, b',', 0, CsvEncoding::ShiftJis, text_of(sh)).unwrap();
    assert_eq!(shift_jis, japanese_cp932());
    let back = read_csv(&shift_jis, &CsvOptions::default()).unwrap();
    for (col, text) in ["日本語", "かな", "ｶﾅ", "a,b"].into_iter().enumerate() {
        assert_eq!(v(&back, 0, col as u32), Value::text(text), "column {col}");
    }
    assert_eq!(back.csv_encoding, Some(CsvEncoding::ShiftJis));
    assert_eq!(write_csv_encoded(sh, b',', 0, CsvEncoding::Windows1252, text_of(sh)).unwrap(), b"???,??,??,\"a,b\"\r\n");
}

/// Microsoft CP932 has a byte for the wave dash and the double vertical line that WHATWG
/// `shift_jis` only maps when decoding: Excel writes `1〜5` as `1 0x81 0x60 5`, so they are encoded
/// through their CP932 equivalents instead of becoming `?`.
#[test]
fn cp932_symbols_whatwg_only_maps_when_decoding_still_export() {
    let mut s = Sheet::new("S");
    s.set_value(CellRef::new(0, 0), Value::text("1〜5"));
    s.set_value(CellRef::new(0, 1), Value::text("a‖b"));
    let bytes = write_csv_encoded(&s, b',', 0, CsvEncoding::ShiftJis, text_of(&s)).unwrap();
    assert_eq!(bytes, b"1\x81\x60\x35,a\x81\x61\x62\r\n", "{bytes:?}");
    // The bytes are the ones Excel writes; CP932-decoding them gives the equivalents the code page
    // maps those bytes to (`～` U+FF5E, `∥` U+2225), exactly as Excel and encoding_rs do.
    let back = read_csv(&bytes, &CsvOptions { encoding: CsvEncoding::ShiftJis, ..Default::default() }).unwrap();
    assert_eq!(v(&back, 0, 0), Value::text("1～5"));
    assert_eq!(v(&back, 0, 1), Value::text("a∥b"));
}

/// An Excel-compatible Shift-JIS export changes five characters: the wave dash and the double
/// vertical line (translated to their CP932 equivalents) and the yen/overline/minus aliases
/// (written as the bytes that read back as `\`, `~` and `－`). The report counts them, so a save
/// that only remembered Shift-JIS can give the code page up for UTF-8 instead of changing text;
/// the code points they read back as are not changes.
#[test]
fn cp932_aliases_are_reported_as_normalized() {
    let mut s = Sheet::new("S");
    s.set_value(CellRef::new(0, 0), Value::text("1〜5a‖b¥‾−"));
    let written = write_csv_encoded_report(&s, b',', 0, CsvEncoding::ShiftJis, text_of(&s)).unwrap();
    assert_eq!(written.replaced, 0, "all five have a CP932 byte");
    assert_eq!(written.normalized, 5);
    assert_eq!(written.bytes, b"1\x81\x605a\x81\x61b\\~\x81\x7c\r\n", "{:?}", written.bytes);
    // Reading the explicit export back gives the aliases, exactly as Excel does.
    let back = read_csv(&written.bytes, &CsvOptions { encoding: CsvEncoding::ShiftJis, ..Default::default() }).unwrap();
    assert_eq!(v(&back, 0, 0), Value::text("1～5a∥b\\~－"));

    // The same symbols as the code points CP932 reads those bytes as are written unchanged.
    let mut safe = Sheet::new("S");
    safe.set_value(CellRef::new(0, 0), Value::text("～∥\\~－"));
    let written = write_csv_encoded_report(&safe, b',', 0, CsvEncoding::ShiftJis, text_of(&safe)).unwrap();
    assert_eq!(written.normalized, 0);
    assert_eq!(written.replaced, 0);
    assert_eq!(written.bytes, b"\x81\x60\x81\x61\\~\x81\x7c\r\n");
}

/// A character the code page cannot map becomes `?`, as Word and Excel write it — never encoding_rs'
/// default HTML numeric character reference, which would corrupt the field — and the row stays put.
#[test]
fn unmappable_characters_become_question_marks_not_entities() {
    let mut s = Sheet::new("S");
    s.set_value(CellRef::new(0, 0), Value::text("Ǎ😀x"));
    s.set_value(CellRef::new(0, 1), Value::text("ok"));
    let bytes = write_csv_encoded(&s, b',', 0, CsvEncoding::ShiftJis, text_of(&s)).unwrap();
    assert_eq!(bytes, b"??x,ok\r\n");
    assert!(!bytes.windows(2).any(|w| w == b"&#"), "never an HTML character reference: {bytes:?}");
    let back = read_csv(&bytes, &CsvOptions { encoding: CsvEncoding::ShiftJis, ..Default::default() }).unwrap();
    assert_eq!(v(&back, 0, 0), Value::text("??x"));
    assert_eq!(v(&back, 0, 1), Value::text("ok"));
    // More than one encode chunk, in ASCII and in multi-byte text: the chunked encoder keeps
    // every character and every position.
    let long = "a".repeat(20_000);
    let mut wide = Sheet::new("W");
    wide.set_value(CellRef::new(0, 0), Value::text(long.as_str()));
    assert_eq!(write_csv_encoded(&wide, b',', 0, CsvEncoding::ShiftJis, text_of(&wide)).unwrap(), format!("{long}\r\n").as_bytes());
    let repeated = "日本語".repeat(4000);
    let mut jp = Sheet::new("J");
    jp.set_value(CellRef::new(0, 0), Value::text(repeated.as_str()));
    let cp932: Vec<u8> = std::iter::repeat_n([0x93u8, 0xFA, 0x96, 0x7B, 0x8C, 0xEA], 4000).flatten().chain(*b"\r\n").collect();
    assert_eq!(write_csv_encoded(&jp, b',', 0, CsvEncoding::ShiftJis, text_of(&jp)).unwrap(), cp932);
}

#[test]
fn arabic_csv_in_windows_1256_reads_as_arabic() {
    let bytes = [
        0xC7, 0xE1, 0xC7, 0xD3, 0xE3, b',', 0xC7, 0xE1, 0xDE, 0xED, 0xE3, 0xC9, b'\n', 0xE3, 0xD1, 0xCD, 0xC8, 0xC7, b' ', b'1', b'2', b'3', 0xA1,
        b' ', b'4', b'2', 0xBF, b',', 0xC8, 0xED, 0xC7, 0xE4, 0xC7, 0xCA, b' ', b'7', b'\n',
    ];
    let wb = read_csv(&bytes, &CsvOptions::default()).unwrap();
    assert_eq!(v(&wb, 0, 0), Value::text("الاسم"));
    assert_eq!(v(&wb, 0, 1), Value::text("القيمة"));
    assert_eq!(v(&wb, 1, 0), Value::text("مرحبا 123، 42؟"));
    assert_eq!(v(&wb, 1, 1), Value::text("بيانات 7"));
}

fn reads_as_arabic(bytes: &[u8]) -> bool {
    decode_text(bytes).chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c))
}

#[test]
fn western_1252_text_stays_latin() {
    let french = [
        b'C', b'r', 0xE8, b'm', b'e', b' ', b'b', b'r', 0xFB, b'l', 0xE9, b'e', b',', b' ', 0xE0, b' ', b'c', 0xF4, b't', 0xE9, b',', b' ', 0xE9,
        b't', 0xE9,
    ];
    let german = [
        b'G', b'r', 0xF6, 0xDF, b'e', b',', b' ', 0xDC, b'b', b'e', b'r', b'm', b'a', 0xDF, b',', b' ', b'F', b'u', 0xDF, b'g', 0xE4, b'n', b'g',
        b'e', b'r',
    ];
    assert_eq!(decode_text(&french), "Crème brûlée, à côté, été");
    assert_eq!(decode_text(&german), "Größe, Übermaß, Fußgänger");
    let portuguese = [
        b'A', 0xC7, 0xC3, b'O', b',', b' ', b'i', b'n', b'f', b'o', b'r', b'm', b'a', 0xE7, 0xE3, b'o', b',', b' ', b's', b'i', b't', b'u', b'a',
        0xE7, 0xE3, b'o', b',', b' ', b'P', 0xE3, b'o',
    ];
    assert_eq!(decode_text(&portuguese), "AÇÃO, informação, situação, Pão");
    let nordic = [
        0xC6, b'r', 0xF8, b',', 0xD8, b's', b't', b',', 0xC5, b's', b'e', b',', 0xDE, 0xF3, b'r', 0xF0, b'u', b'r', b',', b'G', b'u', 0xF0, b'r',
        0xFA, b'n', b',', 0xC4, 0xD6, 0xDC,
    ];
    assert_eq!(decode_text(&nordic), "Ærø,Øst,Åse,Þórður,Guðrún,ÄÖÜ");
    let ordinals = [b'1', 0xBA, b',', b'2', 0xBA, b',', b'3', 0xBA, b'\n', b'1', 0xAA, b',', b'2', 0xAA];
    assert_eq!(decode_text(&ordinals), "1º,2º,3º\n1ª,2ª");
    let inside_words = [b'K', 0xE4, b's', b'e', b',', b'B', 0xE4, b'c', b'k', b'e', b'r'];
    assert_eq!(decode_text(&inside_words), "Käse,Bäcker");
}

#[test]
fn short_arabic_words_read_as_arabic() {
    assert_eq!(decode_text(&[0xDD, 0xED, b',', 0xE3, 0xE4, b',', 0xDA, 0xE4, b'\n']), "في,من,عن\n");
    assert_eq!(decode_text(&[0xE4, 0xDA, 0xE3, b',', 0xE1, 0xC7, b'\n', 0xE1, 0xC7, b',', 0xE4, 0xDA, 0xE3, b'\n']), "نعم,لا\nلا,نعم\n");
    assert_eq!(decode_text(&[0x98, 0xCA, 0xC7, 0xC8, b' ', 0x81, 0xC7, 0xD1, 0xD3, 0xED]), "کتاب پارسي");
    let with_marks = [
        0xDF, 0xCA, 0xC7, 0xC8, 0x9D, 0xE5, 0xC7, b',', 0xCE, 0xC7, 0xE4, 0xE5, 0x9D, 0xE5, 0xC7, b',', 0xE3, 0xCD, 0xE3, 0xCF, 0xFE, b',', 0xDA,
        0xE1, 0xED, 0xFE,
    ];
    assert_eq!(decode_text(&with_marks), "كتاب\u{200C}ها,خانه\u{200C}ها,محمد\u{200F},علي\u{200F}");
}

#[test]
fn hebrew_1255_bytes_are_not_read_as_arabic() {
    let plain = [0xF9, 0xEC, 0xE5, 0xED, b',', 0xF2, 0xE5, 0xEC, 0xED];
    let pointed = [0xF9, 0xC8, 0xD1, 0xEC, 0xE5, 0xC9, 0xED, b' ', 0xF2, 0xE5, 0xC9, 0xEC, 0xC8, 0xED];
    let maqaf = [0xFA, 0xEC, 0xCE, 0xE0, 0xE1, 0xE9, 0xE1, b',', 0xE1, 0xEF, 0xCE, 0xE2, 0xE5, 0xF8, 0xE9, 0xE5, 0xEF];
    let gershayim = [0xF6, 0xE4, 0xD8, 0xEC, b',', 0xE3, 0xD8, 0xF8];
    for bytes in [&plain[..], &pointed, &maqaf, &gershayim] {
        assert!(!reads_as_arabic(bytes), "{:?}", decode_text(bytes));
    }
}

#[test]
fn delimiter_sniffing() {
    assert_eq!(sniff_delimiter("a;b;c\n1;2;3\n", '"'), b';');
    assert_eq!(sniff_delimiter("a\tb\n1\t2\n", '"'), b'\t');
    assert_eq!(sniff_delimiter("a,b\n\"x;y;z\",2\n", '"'), b',');
    assert_eq!(sniff_delimiter("single", '"'), b',');
    // A delimiter missing from some lines is text, not a separator (single-column export round trip).
    assert_eq!(sniff_delimiter("alpha;beta\r\ngamma\r\n", '"'), b',');
    assert_eq!(sniff_delimiter("alpha\tbeta\r\ngamma\r\n", '"'), b',');
    assert_eq!(sniff_delimiter("a;b\r\n\r\nc;d\r\n", '"'), b';');
    let wb = read_csv(b"x;y\n1,5;2", &CsvOptions { delimiter: 0, ..Default::default() }).unwrap();
    assert_eq!(v(&wb, 1, 1), Value::Number(2.0));
    // The workbook remembers the separator it was read with, sniffed or given.
    assert_eq!(wb.csv_delimiter, Some(b';'));
    assert_eq!(read_csv(b"a\tb", &CsvOptions { delimiter: 0, ..Default::default() }).unwrap().csv_delimiter, Some(b'\t'));
    assert_eq!(read_csv(b"a;b", &CsvOptions::default()).unwrap().csv_delimiter, Some(b','));
    assert_eq!(Workbook::new().csv_delimiter, None);
    assert!(read_csv(b"a", &CsvOptions { delimiter: b'"', ..Default::default() }).is_err());
}

#[test]
fn a_tie_between_tab_and_comma_reads_as_tab_separated() {
    // Every line holds one tab and one comma, so both split each line into the same number of fields.
    let text = "name\tnote,extra\n1\tx,y\n2\tz,w\n";
    assert_eq!(sniff_delimiter(text, '"'), b'\t');
    let wb = read_csv(text.as_bytes(), &CsvOptions { delimiter: 0, ..Default::default() }).unwrap();
    assert_eq!(wb.csv_delimiter, Some(b'\t'));
    assert_eq!(v(&wb, 0, 1), Value::text("note,extra"));
    assert_eq!(v(&wb, 1, 0), Value::Number(1.0));
    assert_eq!(v(&wb, 2, 1), Value::text("z,w"));
}

#[test]
fn a_first_record_wider_than_the_sniff_sample_keeps_its_delimiter() {
    // A header row of about 105 KiB: longer than the sample delimiter detection reads.
    let header: Vec<String> = (0..12_000).map(|i| format!("col{i:05}")).collect();
    let text = format!("{}\n1;2;3\n", header.join(";"));
    assert!(text.len() > 96 << 10);
    assert_eq!(sniff_delimiter(&text, '"'), b';');
    let wb = read_csv(text.as_bytes(), &CsvOptions { delimiter: 0, ..Default::default() }).unwrap();
    assert_eq!(wb.csv_delimiter, Some(b';'));
    assert_eq!(v(&wb, 1, 1), Value::Number(2.0));
}

#[test]
fn a_multi_byte_first_field_longer_than_64_kib_keeps_its_delimiter() {
    // 23,000 three-byte characters (69,000 bytes) come before the first `;`: past 64 KiB of bytes,
    // inside the 65,536 characters delimiter detection reads.
    let first = "\u{4e00}".repeat(23_000);
    let text = format!("{first};title\n1;2\n3;4\n");
    assert!(first.len() > 64 << 10);
    assert_eq!(sniff_delimiter(&text, '"'), b';');
    let wb = read_csv(text.as_bytes(), &CsvOptions { delimiter: 0, ..Default::default() }).unwrap();
    assert_eq!(wb.csv_delimiter, Some(b';'));
    assert_eq!(v(&wb, 0, 0), Value::text(first.as_str()));
    assert_eq!(v(&wb, 0, 1), Value::text("title"));
    assert_eq!(v(&wb, 2, 0), Value::Number(3.0));
    assert_eq!(v(&wb, 2, 1), Value::Number(4.0));
}

#[test]
fn a_sparse_semicolon_export_reopens_with_its_cells() {
    // Only B40001 holds a value: the 40,000 rows above it are written as bare separators, more
    // than the sample delimiter detection reads.
    let mut s = Sheet::new("S");
    s.set_value(CellRef::new(40_000, 1), Value::Number(7.0));
    let raw = |c: CellRef| match s.value(c) {
        Value::Number(n) => gridcraft_core::number_to_text(n),
        _ => String::new(),
    };
    let out = write_csv(&s, b';', raw).unwrap();
    assert!(out.len() > 64 << 10);
    let back = read_csv(&out, &CsvOptions { delimiter: 0, ..Default::default() }).unwrap();
    assert_eq!(back.csv_delimiter, Some(b';'));
    assert_eq!(v(&back, 40_000, 1), Value::Number(7.0));
}

#[test]
fn writing() {
    let mut wb = Workbook::new();
    let mut s = Sheet::new("S");
    s.set_value(CellRef::new(1, 1), Value::text("a,b"));
    s.set_value(CellRef::new(1, 2), Value::text("q\"t"));
    s.set_value(CellRef::new(2, 1), Value::Number(0.1));
    s.set_value(CellRef::new(2, 2), Value::Bool(false));
    s.set_value(CellRef::new(3, 3), Value::text("x\ny"));
    s.set_value(CellRef::new(3, 1), Value::Error(gridcraft_core::CellError::Div0));
    wb.sheets = vec![std::sync::Arc::new(s)];
    // The caller supplies each field's text; quoting and line ends are the writer's.
    let sh = wb.sheet(0).unwrap();
    let raw = |c: CellRef| match sh.value(c) {
        Value::Empty => String::new(),
        Value::Number(n) => gridcraft_core::number_to_text(n),
        Value::Text(t) => t.to_string(),
        Value::Bool(b) => if b { "TRUE" } else { "FALSE" }.into(),
        Value::Error(e) => e.as_str().into(),
        Value::Array(_) => String::new(),
    };
    let out = String::from_utf8(write_csv(sh, b',', raw).unwrap()).unwrap();
    // The first cell is B2: the file starts at A1, so the leading empty row and column stay.
    assert_eq!(out, ",,,\r\n,\"a,b\",\"q\"\"t\",\r\n,0.1,FALSE,\r\n,#DIV/0!,,\"x\ny\"\r\n");
    let semi = String::from_utf8(write_csv(sh, b';', raw).unwrap()).unwrap();
    assert!(semi.starts_with(";;;\r\n;a,b;"));
    assert!(write_csv(&Sheet::new("E"), b',', raw).unwrap().is_empty());
    // Round trip.
    let back = read_csv(out.as_bytes(), &CsvOptions::default()).unwrap();
    assert_eq!(v(&back, 1, 1), Value::text("a,b"));
    assert_eq!(v(&back, 3, 3), Value::text("x\ny"));
}

#[test]
fn sniffing_formats() {
    assert_eq!(sniff(b"PK\x03\x04rest"), Format::Xlsx);
    assert_eq!(sniff(b"a,b\n1,2"), Format::Csv);
    // An Excel password-protected file is a CFB/OLE2 compound file with an EncryptedPackage
    // stream; any other compound file is a legacy binary (.xls), not an encrypted workbook.
    let compound = crate::testing::compound_file;
    assert_eq!(sniff(&compound(&[("EncryptionInfo", b"x"), ("EncryptedPackage", b"x")])), Format::Encrypted);
    assert_eq!(sniff(&compound(&[("WordDocument", b"x")])), Format::LegacyBinary);
    assert_eq!(sniff(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0, 0]), Format::LegacyBinary);
    assert_eq!(sniff(&[0xD0, 0xCF, 0x11, 0xE0, 0, 0, 1, 2]), Format::Unknown);
    assert_eq!(sniff(b""), Format::Unknown);
    assert_eq!(sniff(&[0xFF, 0xFE, b'a', 0]), Format::Csv);
}

#[test]
fn hostile_csv() {
    let _ = read_csv(&[0xFF; 1000], &CsvOptions::default()).unwrap();
    let _ = read_csv(b"\"unterminated,quote\n1,2", &CsvOptions::default()).unwrap();
    let wide = ",".repeat(20_000);
    let wb = read_csv(format!("{wide}x").as_bytes(), &CsvOptions::default()).unwrap();
    assert!(wb.sheet(0).unwrap().cells.is_empty(), "fields past column XFD are dropped");
}

/// A sheet with `a` in A1 and `b` in `corner`.
fn two_cells(corner: (u32, u32)) -> Sheet {
    let mut s = Sheet::new("S");
    s.set_value(CellRef::new(0, 0), Value::text("a"));
    s.set_value(CellRef::new(corner.0, corner.1), Value::text("b"));
    s
}

fn text_of(sh: &Sheet) -> impl FnMut(CellRef) -> String + '_ {
    |c| match sh.value(c) {
        Value::Text(t) => t.to_string(),
        _ => String::new(),
    }
}

#[test]
fn two_far_apart_cells_are_refused_before_anything_is_allocated() {
    // A1 and XFD1048576 span the whole grid: 16 GiB of commas. Refused at once, with the numbers.
    let s = two_cells((gridcraft_core::MAX_ROWS - 1, gridcraft_core::MAX_COLS - 1));
    let err = write_csv(&s, b',', text_of(&s)).unwrap_err();
    assert!(matches!(err, IoError::TooLarge(_)), "{err}");
    let msg = err.to_string();
    assert!(msg.contains("1048576 rows by 16384 columns") && msg.contains("512 MiB"), "{msg}");
    // A single row or column across the grid is refused too when it is over the cap.
    let wide = two_cells((gridcraft_core::MAX_ROWS - 1, 0));
    assert!(write_csv_limited(&wide, b',', 1 << 20, text_of(&wide)).is_err());
}

#[test]
fn the_cap_counts_the_bytes_the_cells_hold_and_accepted_exports_keep_every_position() {
    // 3 rows x 3 columns, 14 bytes: accepted at the cap, refused one byte under.
    let s = two_cells((2, 2));
    let ok = write_csv_limited(&s, b',', 14, text_of(&s)).unwrap();
    assert_eq!(String::from_utf8(ok).unwrap(), "a,,\r\n,,\r\n,,b\r\n");
    assert!(write_csv_limited(&s, b',', 13, text_of(&s)).is_err());
    // Rows that pass the lower bound but hold long text stop as soon as the cap is passed.
    let mut long = Sheet::new("L");
    for r in 0..50u32 {
        long.set_value(CellRef::new(r, 0), Value::text("x".repeat(100)));
    }
    let err = write_csv_limited(&long, b',', 1000, text_of(&long)).unwrap_err();
    assert!(err.to_string().contains("stopped at row"), "{err}");
    assert!(write_csv_limited(&long, b',', 50 * 102, text_of(&long)).is_ok());
    // Within one row the cap is checked before each field is written: a wide row of long and
    // quote-heavy fields is refused at the field that crosses it, without asking for the rest.
    let mut wide = Sheet::new("W");
    for c in 0..10u32 {
        wide.set_value(CellRef::new(0, c), Value::text("\"".repeat(100)));
    }
    let mut asked = 0;
    let err = write_csv_limited(&wide, b',', 500, |c| {
        asked += 1;
        text_of(&wide)(c)
    })
    .unwrap_err();
    assert!(err.to_string().contains("stopped at row 1"), "{err}");
    assert_eq!(asked, 3, "each field is 202 bytes; the third passes 500");
    // Exact boundary: a quoted field of 202 bytes plus CRLF fits in 204 and not in 203.
    let mut one = Sheet::new("O");
    one.set_value(CellRef::new(0, 0), Value::text("\"".repeat(100)));
    assert_eq!(write_csv_limited(&one, b',', 204, text_of(&one)).unwrap().len(), 204);
    assert!(write_csv_limited(&one, b',', 203, text_of(&one)).is_err());
    // A tab is one byte, like a comma.
    let tabs = write_csv_limited(&s, b'\t', 14, text_of(&s)).unwrap();
    assert_eq!(tabs.len(), 14);
}

/// #2159: a record keeps at most one field per sheet column while it is read, not after; the rest
/// of the line is still read through, so the next line starts the next record.
#[test]
fn fields_past_the_last_column_are_not_collected() {
    let src = format!("{}last\nnext,row\n", "x,".repeat(100_000));
    let mut records = vec![];
    parse_records(&src, ',', '"', MAX_COLS as usize, |rec| {
        records.push(rec);
        true
    });
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].len(), 16_384);
    assert_eq!(records[1], vec!["next".to_string(), "row".to_string()]);
    // The same through the reader, and a quoted delimiter past the cap doesn't split the line.
    let src = format!("{}\"a,\nb\",z\nnext\n", "x,".repeat(20_000));
    let wb = read_csv(src.as_bytes(), &CsvOptions { delimiter: b',', ..CsvOptions::default() }).unwrap();
    assert_eq!(v(&wb, 0, 16_383), Value::text("x"));
    assert_eq!(v(&wb, 1, 0), Value::text("next"));
    assert_eq!(wb.sheet(0).unwrap().cells.len(), 16_385);
}

/// #2159: a long field past the last column is skipped character by character, not collected
/// and then thrown away; a quote inside it is a plain character, as in a kept field.
#[test]
fn a_long_field_past_the_last_column_is_not_stored() {
    let src = format!("{}{}a\"b,{}\nnext,row\n", "x,".repeat(16_384), "y".repeat(1_000_000), "z".repeat(1_000));
    let mut records = vec![];
    parse_records(&src, ',', '"', MAX_COLS as usize, |rec| {
        records.push(rec);
        true
    });
    assert_eq!(records.len(), 2, "the quote didn't open a quoted field across the line end");
    assert_eq!(records[0].len(), 16_384);
    assert!(records[0].iter().all(|f| f == "x"));
    assert_eq!(records[1], vec!["next".to_string(), "row".to_string()]);
}

#[test]
fn parser_stops_collecting_fields_at_max_cols() {
    let extra = 50;
    // MAX_COLS + extra fields on the first row (the last one filled), then a short second row.
    let mut text = ",".repeat((MAX_COLS + extra) as usize - 1);
    text.push_str("end\nx,y\n");
    let mut lens = vec![];
    parse_records(&text, ',', '"', MAX_COLS as usize, |rec| {
        lens.push(rec.len());
        true
    });
    assert_eq!(lens, vec![MAX_COLS as usize, 2]);
    // An unterminated last row is capped the same way.
    let mut lens = vec![];
    parse_records(&",".repeat(MAX_COLS as usize + extra as usize), ',', '"', MAX_COLS as usize, |rec| {
        lens.push(rec.len());
        true
    });
    assert_eq!(lens, vec![MAX_COLS as usize]);
}

/// #1446: a first line `sep=` plus one character names the delimiter and isn't data, as Excel 16.0
/// reads it when it opens a CSV file. Each case: file → first two rows.
#[test]
fn sep_line_names_the_delimiter() {
    let read = |src: &str| -> Vec<String> {
        let wb = read_csv(src.as_bytes(), &CsvOptions { delimiter: 0, parse_values: false, ..Default::default() }).unwrap();
        let sh = wb.sheet(0).unwrap();
        let cell = |r, c| sh.value(CellRef::new(r, c)).as_text().map(|t| t.to_string()).unwrap_or_default();
        (0..2).map(|r| (0..3).map(|c| cell(r, c)).collect::<Vec<_>>().join("|").trim_end_matches('|').to_string()).collect()
    };
    // Named delimiters, whatever the text would suggest.
    assert_eq!(read("sep=|\r\nA|B\r\n1|2\r\n"), ["A|B", "1|2"]);
    assert_eq!(read("sep=;\nA;B,C\n"), ["A|B,C", ""]);
    assert_eq!(read("sep=,\r\n1,5;2\r\n"), ["1|5;2", ""]);
    assert_eq!(read("sep=\t\r\nA\tB\r\n"), ["A|B", ""]);
    assert_eq!(read("sep=x\r\nAxB\r\n"), ["A|B", ""]);
    // Spaces anywhere, upper case, the line quoted as a field, a BOM before it.
    for src in ["sep= |\r\nA|B", "sep =|\r\nA|B", " sep=|  \r\nA|B", "SEP=|\r\nA|B", "\"sep=|\"\r\nA|B", "\u{feff}sep=|\r\nA|B"] {
        assert_eq!(read(src), ["A|B", ""], "{src:?}");
    }
    // `sep=` naming nothing (or a space) is dropped and splits nothing.
    assert_eq!(read("sep=\r\nA;B\tC,D\r\n"), ["A;B\tC,D", ""]);
    assert_eq!(read("sep= \r\nA,B\r\n"), ["A,B", ""]);
    assert_eq!(read("sep=|"), ["", ""], "only the line: an empty sheet");
    // `sep="`: split at the quotes.
    assert_eq!(read("sep=\"\r\nA\"B\r\n"), ["A|B", ""]);
    // Data: two characters after `=` (a tab counts), the line anywhere but first, an unclosed quote.
    assert_eq!(read("sep=ab\r\nAaB\r\n"), ["sep=ab", "AaB"]);
    assert_eq!(read("sep=|\t\r\nA|B\r\n"), ["sep=|\t", "A|B"]);
    assert!(read("sep=;,\r\nA;B,C\r\n")[0].starts_with("sep=;"), "data, split as the text suggests");
    assert_eq!(read("A,B\r\nsep=,\r\n"), ["A|B", "sep="], "a data row, split at its comma");
    // A delimiter that was given wins, and the line stays data.
    let wb = read_csv(b"sep=|\r\nA|B\r\n", &CsvOptions { delimiter: b',', ..Default::default() }).unwrap();
    assert_eq!(wb.sheet(0).unwrap().value(CellRef::new(0, 0)), Value::text("sep=|"));
    // Saved again with the named delimiter only when it would be detected without the line.
    let delim = |src: &str| read_csv(src.as_bytes(), &CsvOptions { delimiter: 0, ..Default::default() }).unwrap().csv_delimiter;
    assert_eq!(delim("sep=;\r\nA;B"), Some(b';'));
    assert_eq!(delim("sep=\t\r\nA\tB"), Some(b'\t'));
    assert_eq!(delim("sep=|\r\nA|B"), None, "| isn't detected: saved with commas so it reopens in columns");
}

/// Review of #2270: the delimiter a `sep=` line names is kept for saving only if the text would be
/// read with it again.
#[test]
fn a_named_delimiter_is_kept_only_if_it_would_be_detected_again() {
    let opts = CsvOptions { delimiter: 0, parse_values: false, ..Default::default() };
    let texts = |wb: &Workbook| -> Vec<String> {
        let sh = wb.sheet(0).unwrap();
        (0..2).flat_map(|r| (0..2).map(move |c| CellRef::new(r, c))).map(|c| sh.value(c).as_text().unwrap_or("").to_string()).collect()
    };
    let save = |wb: &Workbook| {
        let sh = wb.sheet(0).unwrap();
        write_csv(sh, wb.csv_delimiter.unwrap_or(b','), |c| sh.value(c).as_text().unwrap_or("").to_string()).unwrap()
    };
    // `;` named, but `a;b,c` would be detected as commas: saved with commas, it reopens the same.
    let wb = read_csv(b"sep=;\na;b,c\n1;2,3\n", &opts).unwrap();
    assert_eq!(texts(&wb), ["a", "b,c", "1", "2,3"]);
    assert_eq!(wb.csv_delimiter, None);
    let saved = save(&wb);
    assert_eq!(saved, b"a,\"b,c\"\r\n1,\"2,3\"\r\n");
    assert_eq!(texts(&read_csv(&saved, &opts).unwrap()), ["a", "b,c", "1", "2,3"]);
    // `;` named and detected again: kept.
    assert_eq!(read_csv(b"sep=;\na;b\n1;2\n", &opts).unwrap().csv_delimiter, Some(b';'));
}

#[test]
fn sep_line_counts_against_the_output_limit() {
    let mut sheet = Sheet::new("Sheet1");
    sheet.set_value(CellRef::new(0, 0), Value::text("sep=;"));
    let text = |c: CellRef| sheet.value(c).as_text().unwrap_or("").to_string();
    // The row is 7 bytes and fits; with the `sep=,` line it needs 14.
    assert!(matches!(write_csv_limited(&sheet, b',', 7, text), Err(IoError::TooLarge(_))));
    assert_eq!(write_csv_limited(&sheet, b',', 14, text).unwrap(), b"sep=,\r\nsep=;\r\n");
}

/// Review of #2270: a first row that looks like a `sep=` line (a lone `sep=;` in A1) is data. Saved
/// behind a `sep=,` line it opens as it was; Excel writes it bare and reads it back garbled.
#[test]
fn a_first_row_like_a_sep_line_survives_a_save() {
    let opts = CsvOptions { delimiter: 0, parse_values: false, ..Default::default() };
    let texts = |wb: &Workbook| -> Vec<String> {
        let sh = wb.sheet(0).unwrap();
        (0..2).flat_map(|r| (0..2).map(move |c| CellRef::new(r, c))).map(|c| sh.value(c).as_text().unwrap_or("").to_string()).collect()
    };
    let mut sheet = Sheet::new("Sheet1");
    sheet.set_value(CellRef::new(0, 0), Value::text("sep=;"));
    sheet.set_value(CellRef::new(1, 0), Value::text("value"));
    let saved = write_csv(&sheet, b',', |c| sheet.value(c).as_text().unwrap_or("").to_string()).unwrap();
    assert_eq!(saved, b"sep=,\r\nsep=;\r\nvalue\r\n");
    assert_eq!(texts(&read_csv(&saved, &opts).unwrap()), ["sep=;", "", "value", ""]);
    // Other first rows are written as before.
    let mut plain = Sheet::new("Sheet1");
    plain.set_value(CellRef::new(0, 0), Value::text("separator"));
    assert_eq!(write_csv(&plain, b',', |c| plain.value(c).as_text().unwrap_or("").to_string()).unwrap(), b"separator\r\n");
}

#[test]
fn a_field_over_32767_characters_is_cut() {
    let src = format!("{},{},'{}", "x".repeat(40_000), "y".repeat(32_768), "z".repeat(40_000));
    for parse_values in [true, false] {
        let wb = read_csv(src.as_bytes(), &CsvOptions { parse_values, ..Default::default() }).unwrap();
        assert_eq!(v(&wb, 0, 0), Value::text("x".repeat(32_767)));
        assert_eq!(v(&wb, 0, 1), Value::text("y".repeat(32_767)));
    }
    // The apostrophe is dropped before the cut when values are parsed.
    let wb = read_csv(src.as_bytes(), &CsvOptions::default()).unwrap();
    assert_eq!(v(&wb, 0, 2), Value::text("z".repeat(32_767)));
}

#[test]
fn csv_used_range_limit_is_enforced_while_reading() {
    let opts = |max| CsvOptions { max_used_cells: Some(max), ..Default::default() };
    // 3 rows x 3 columns: exactly at the limit reads, one cell over is refused.
    let dense = b"1,2,3\n4,5,6\n7,8,9\n";
    assert!(read_csv(dense, &opts(9)).is_ok());
    assert!(matches!(read_csv(dense, &opts(8)), Err(IoError::TooLarge(_))));
    // The limit is on the used range: empty leading rows, columns and trailing lines are free.
    assert!(read_csv(b"\n\n,,x,y\n,,z,w\n\n\n", &opts(4)).is_ok());
    // A wide sparse row against a tall one: refused once the box passes the limit.
    assert!(matches!(read_csv(b"a\nb\nc\n,,,,d\n", &opts(10)), Err(IoError::TooLarge(_))));
    // No limit by default.
    assert!(read_csv(dense, &CsvOptions::default()).is_ok());
}

/// A write in a code page reports how many characters it replaced with `?`, so a caller can tell
/// the user instead of losing them silently; a write that fits reports none.
#[test]
fn csv_encoding_reports_the_characters_it_replaced() {
    let mut s = Sheet::new("S");
    s.set_value(CellRef::new(0, 0), Value::text("Ǎ😀x"));
    s.set_value(CellRef::new(0, 1), Value::text("ok"));
    let written = crate::write_csv_encoded_report(&s, b',', 0, CsvEncoding::ShiftJis, text_of(&s)).unwrap();
    assert_eq!(written.bytes, b"??x,ok\r\n");
    assert_eq!(written.replaced, 2);
    // Windows-1252 has no byte for either character.
    let cp1252 = crate::write_csv_encoded_report(&s, b',', 0, CsvEncoding::Windows1252, text_of(&s)).unwrap();
    assert_eq!(cp1252.bytes, b"??x,ok\r\n");
    assert_eq!(cp1252.replaced, 2);
    // UTF-8 (with or without a BOM) never replaces anything.
    for encoding in [CsvEncoding::Utf8, CsvEncoding::Utf8Bom, CsvEncoding::Auto] {
        let written = crate::write_csv_encoded_report(&s, b',', 0, encoding, text_of(&s)).unwrap();
        assert_eq!(written.replaced, 0, "{encoding:?}");
        assert!(String::from_utf8(written.bytes).unwrap().contains("Ǎ😀x"), "{encoding:?}");
    }
    // The CP932 equivalents `〜` and `‖` are written as their bytes, so they are not losses.
    let mut wave = Sheet::new("W");
    wave.set_value(CellRef::new(0, 0), Value::text("1〜5,a‖b"));
    let written = crate::write_csv_encoded_report(&wave, b',', 0, CsvEncoding::ShiftJis, text_of(&wave)).unwrap();
    assert_eq!(written.replaced, 0);
    // The comma quotes the field; the CP932 bytes themselves are Excel's.
    assert_eq!(written.bytes, b"\"1\x81\x60\x35,a\x81\x61\x62\"\r\n");
}

/// `sep=` naming nothing reads through craft-csv with a stand-in delimiter the text doesn't hold
/// (`sep_line_names_the_delimiter` has the usual cases). A text holding every noncharacter still
/// opens whole: another character stands in. Review of #2270: it was split at U+FDD0.
#[test]
fn sep_line_stand_in_survives_a_text_holding_every_stand_in() {
    let all: String = (0xFDD0..=0xFDEF).filter_map(char::from_u32).collect();
    let text = format!("sep=\r\nx{all}y\r\n\0z\r\n");
    let wb = read_csv(text.as_bytes(), &CsvOptions { delimiter: 0, parse_values: false, ..Default::default() }).unwrap();
    let sh = wb.sheet(0).unwrap();
    assert_eq!(sh.value(CellRef::new(0, 0)), Value::text(format!("x{all}y")), "the whole line is one field");
    assert_eq!(sh.value(CellRef::new(0, 1)), Value::Empty);
    assert_eq!(sh.value(CellRef::new(1, 0)), Value::text("\0z"));
}

/// A text that holds every character leaves nothing to stand in for the missing delimiter: it's
/// refused, not split at one of its own characters.
#[test]
fn sep_line_without_a_free_stand_in_is_refused() {
    let all: String = (0..=0x10_FFFF).filter_map(char::from_u32).filter(|c| !matches!(c, '\r' | '\n')).collect();
    let text = format!("sep=\r\n{all}\r\n");
    let opts = CsvOptions { delimiter: 0, parse_values: false, ..Default::default() };
    assert!(matches!(read_csv(text.as_bytes(), &opts), Err(IoError::Format(_))));
}
