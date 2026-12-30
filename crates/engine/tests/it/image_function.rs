//! IMAGE: the picture it fetches shows in its cell and keeps its formula through XLSX. It is
//! `#BLOCKED!` when no fetcher is installed or the host refuses the URL, `#CONNECT!` when the request
//! fails, and `#VALUE!` when the URL is not https or the response is not a picture.

use std::sync::Arc;

use gridcraft_core::{CellError, CellRef, Value};
use gridcraft_engine::Session;
use gridcraft_engine::calc::{FetchError, ImageFetcher};
use serde_json::json;

/// A valid 1x1 PNG, so the XLSX writer accepts it as a picture.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01,
    0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0x64, 0x60, 0xf8, 0x5f,
    0x0f, 0x00, 0x02, 0x87, 0x01, 0x80, 0xeb, 0x47, 0xba, 0x92, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

/// Serves one picture and one non-picture by exact URL, refuses one host, and fails any other URL
/// like an unreachable host.
#[derive(Debug)]
struct CannedImages;

impl ImageFetcher for CannedImages {
    fn get(&self, url: &str) -> Result<Vec<u8>, FetchError> {
        match url {
            "https://img.test/logo.png" | "https://img.test/other.png" => Ok(PNG.to_vec()),
            "https://img.test/vector.svg" => Ok(b"<svg/>".to_vec()),
            "https://img.test/anim.gif" => Ok(b"GIF89a\x01\x00\x01\x00\x00\x00\x00;".to_vec()),
            "https://intranet.test/logo.png" => Err(FetchError::Blocked),
            _ => Err(FetchError::Connect),
        }
    }
}

fn set(s: &mut Session, cell: &str, input: &str) {
    s.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
}

fn value(s: &Session, cell: &str) -> Value {
    s.doc().unwrap().wb.sheet(0).unwrap().value(CellRef::parse(cell).unwrap())
}

fn has_picture(s: &Session, cell: &str) -> bool {
    s.doc().unwrap().wb.sheet(0).unwrap().cell_pictures.contains_key(&CellRef::parse(cell).unwrap())
}

#[test]
fn image_shows_the_fetched_picture_with_its_alt_text() {
    let mut s = Session::new();
    s.new_workbook();
    s.set_image_fetcher(Some(Arc::new(CannedImages)));
    set(&mut s, "A1", "=IMAGE(\"https://img.test/logo.png\",\"Company logo\")");
    assert_eq!(value(&s, "A1"), Value::from("Company logo"));
    let sheet = s.doc().unwrap().wb.sheet(0).unwrap();
    let picture = sheet.cell_pictures.get(&CellRef::parse("A1").unwrap()).unwrap();
    assert_eq!(picture.data.as_slice(), PNG);
    assert_eq!(picture.mime, "image/png");
    assert_eq!(picture.alt, "Company logo");
}

#[test]
fn image_without_a_fetcher_is_blocked_and_no_picture() {
    let mut s = Session::new();
    s.new_workbook();
    set(&mut s, "A1", "=IMAGE(\"https://img.test/logo.png\")");
    assert_eq!(value(&s, "A1"), Value::Error(CellError::Blocked));
    assert!(!has_picture(&s, "A1"));
}

#[test]
fn image_errors_say_why_there_is_no_picture() {
    let mut s = Session::new();
    s.new_workbook();
    s.set_image_fetcher(Some(Arc::new(CannedImages)));
    for (cell, formula, error) in [
        ("A1", "=IMAGE(\"http://img.test/logo.png\")", CellError::Value),
        ("A2", "=IMAGE(\"https://img.test/vector.svg\")", CellError::Value),
        ("A3", "=IMAGE(\"https://img.test/missing.png\")", CellError::Connect),
        ("A4", "=IMAGE(\"https://intranet.test/logo.png\")", CellError::Blocked),
        ("A5", "=IMAGE(\"https://img.test/logo.png\",\"x\",3,40)", CellError::Value),
    ] {
        set(&mut s, cell, formula);
        assert_eq!(value(&s, cell), Value::Error(error), "{formula}");
        assert!(!has_picture(&s, cell), "{formula}");
    }
    // The new errors work like any other: ISERROR sees them and ERROR.TYPE numbers them.
    set(&mut s, "B3", "=ISERROR(A3)");
    set(&mut s, "B4", "=ERROR.TYPE(A3)&\",\"&ERROR.TYPE(A4)");
    assert_eq!(value(&s, "B3"), Value::Bool(true));
    assert_eq!(value(&s, "B4"), Value::from("10,11"));
}

#[test]
fn changing_the_formula_removes_the_picture() {
    let mut s = Session::new();
    s.new_workbook();
    s.set_image_fetcher(Some(Arc::new(CannedImages)));
    set(&mut s, "A1", "=IMAGE(\"https://img.test/logo.png\",\"Logo\")");
    assert!(has_picture(&s, "A1"));
    set(&mut s, "A1", "=1+1");
    assert_eq!(value(&s, "A1"), Value::Number(2.0));
    assert!(!has_picture(&s, "A1"));
}

#[test]
fn image_formula_and_picture_survive_xlsx_round_trip() {
    let mut s = Session::new();
    s.new_workbook();
    s.set_image_fetcher(Some(Arc::new(CannedImages)));
    set(&mut s, "A1", "=IMAGE(\"https://img.test/logo.png\",\"Logo\")");
    let bytes = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
    let (wb, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    let sheet = wb.sheet(0).unwrap();
    let a1 = CellRef::parse("A1").unwrap();
    assert!(sheet.cell_pictures.contains_key(&a1));
    assert!(sheet.cell(a1).and_then(|c| c.formula.as_ref()).is_some());
    // The value under the picture is IMAGE's result, the alt text, before any recalculation.
    assert_eq!(sheet.value(a1), Value::from("Logo"));
}

#[test]
fn image_sizing_is_stored_and_survives_xlsx_round_trip() {
    use gridcraft_engine::core::PictureSizing;
    let mut s = Session::new();
    s.new_workbook();
    s.set_image_fetcher(Some(Arc::new(CannedImages)));
    set(&mut s, "A1", "=IMAGE(\"https://img.test/logo.png\",\"Logo\",3,40,60)");
    set(&mut s, "A2", "=IMAGE(\"https://img.test/logo.png\",\"Logo\",1)");
    let a1 = CellRef::parse("A1").unwrap();
    let a2 = CellRef::parse("A2").unwrap();
    let sheet = s.doc().unwrap().wb.sheet(0).unwrap();
    assert_eq!(sheet.cell_pictures[&a1].sizing, PictureSizing::Custom { width: 60, height: 40 });
    assert_eq!(sheet.cell_pictures[&a2].sizing, PictureSizing::Fill);

    let bytes = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
    let (wb, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    let sheet = wb.sheet(0).unwrap();
    assert_eq!(sheet.cell_pictures[&a1].sizing, PictureSizing::Custom { width: 60, height: 40 });
    assert_eq!(sheet.cell_pictures[&a2].sizing, PictureSizing::Fill);
}

/// A file's pictures survive opening it when the session has a fetcher: the open-time calculation
/// must already see it, or the IMAGE cells would turn into `#VALUE!` and lose their pictures.
#[test]
fn pictures_survive_opening_a_file_with_a_fetcher() {
    let mut s = Session::new();
    s.new_workbook();
    s.set_image_fetcher(Some(Arc::new(CannedImages)));
    set(&mut s, "A1", "=IMAGE(\"https://img.test/logo.png\",\"Logo\")");
    let bytes = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
    let (wb, _) = gridcraft_engine::io::open_bytes("logo.xlsx", &bytes).unwrap();
    let doc = gridcraft_engine::DocState::new_with_images(wb, None, "logo".into(), gridcraft_engine::Trust::Local, Some(Arc::new(CannedImages)));
    let a1 = CellRef::parse("A1").unwrap();
    assert!(doc.wb.sheet(0).unwrap().cell_pictures.contains_key(&a1));
    assert_eq!(doc.wb.sheet(0).unwrap().value(a1), Value::from("Logo"));
}

/// IMAGE takes only pictures the app can draw and files can hold: a GIF is `#VALUE!` and puts no
/// picture in the cell, rather than a picture that only ever shows as a placeholder.
#[test]
fn picture_the_app_cannot_draw_is_value_error() {
    let mut s = Session::new();
    s.new_workbook();
    s.set_image_fetcher(Some(Arc::new(CannedImages)));
    set(&mut s, "A1", "=IMAGE(\"https://img.test/anim.gif\",\"Anim\")");
    assert_eq!(value(&s, "A1"), Value::Error(CellError::Value));
    assert!(!has_picture(&s, "A1"));
}

/// After a load, an IMAGE call in parentheses gets IMAGE's value (the alt text), and an IMAGE call
/// inside another function still gets its sizing back.
#[test]
fn wrapped_image_formulas_keep_value_and_sizing_after_load() {
    use gridcraft_engine::core::PictureSizing;
    let mut s = Session::new();
    s.new_workbook();
    s.set_image_fetcher(Some(Arc::new(CannedImages)));
    set(&mut s, "A1", "=(IMAGE(\"https://img.test/logo.png\",\"Logo\",1))");
    set(&mut s, "A2", "=IF(TRUE,IMAGE(\"https://img.test/logo.png\",\"Logo\",3,30,40),\"\")");
    let bytes = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
    let (wb, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    let sheet = wb.sheet(0).unwrap();
    let (a1, a2) = (CellRef::parse("A1").unwrap(), CellRef::parse("A2").unwrap());
    assert_eq!(sheet.value(a1), Value::from("Logo"));
    assert_eq!(sheet.cell_pictures[&a1].sizing, PictureSizing::Fill);
    assert_eq!(sheet.cell_pictures[&a2].sizing, PictureSizing::Custom { width: 40, height: 30 });
}

/// Opening a file without a fetcher keeps the pictures it holds: IMAGE cannot fetch, but the cell
/// still shows the picture that came with its formula, and its alt text.
#[test]
fn pictures_survive_opening_a_file_without_a_fetcher() {
    let mut s = Session::new();
    s.new_workbook();
    s.set_image_fetcher(Some(Arc::new(CannedImages)));
    set(&mut s, "A1", "=IMAGE(\"https://img.test/logo.png\",\"Logo\")");
    let bytes = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
    let (wb, _) = gridcraft_engine::io::open_bytes("logo.xlsx", &bytes).unwrap();
    let doc = gridcraft_engine::DocState::new_with_images(wb, None, "logo".into(), gridcraft_engine::Trust::Local, None);
    let a1 = CellRef::parse("A1").unwrap();
    assert!(doc.wb.sheet(0).unwrap().cell_pictures.contains_key(&a1));
    assert_eq!(doc.wb.sheet(0).unwrap().value(a1), Value::from("Logo"));
}

/// Counts the requests it answers, serving the logo for every URL.
#[derive(Debug, Default)]
struct Counting(std::sync::atomic::AtomicUsize);

impl ImageFetcher for Counting {
    fn get(&self, _url: &str) -> Result<Vec<u8>, FetchError> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(PNG.to_vec())
    }
}

/// Many cells showing one URL, recalculated again, fetch it once.
#[test]
fn one_url_in_many_cells_is_fetched_once() {
    let fetcher = Arc::new(Counting::default());
    let mut s = Session::new();
    s.new_workbook();
    s.set_image_fetcher(Some(fetcher.clone()));
    for row in 1..=5 {
        set(&mut s, &format!("A{row}"), "=IMAGE(\"https://img.test/logo.png\",\"Logo\")");
    }
    s.execute("formulas.calculateNow", json!({})).ok();
    assert!((1..=5).all(|row| has_picture(&s, &format!("A{row}"))));
    assert_eq!(fetcher.0.load(std::sync::atomic::Ordering::Relaxed), 1);
}

/// A cell shows IMAGE's picture only when its result is the picture: passed through IF it is, but
/// compared or summed it is not.
#[test]
fn picture_shows_only_when_the_result_is_the_image() {
    let mut s = Session::new();
    s.new_workbook();
    s.set_image_fetcher(Some(Arc::new(CannedImages)));
    set(&mut s, "A1", "=IF(TRUE,IMAGE(\"https://img.test/logo.png\",\"Logo\"),\"\")");
    set(&mut s, "A2", "=IMAGE(\"https://img.test/logo.png\",\"Logo\")=\"Logo\"");
    set(&mut s, "A3", "=LET(x,IMAGE(\"https://img.test/logo.png\",\"Logo\"),\"y\")");
    // Two pictures made, one returned: which one is not known, so neither shows.
    set(&mut s, "A4", "=LET(a,IMAGE(\"https://img.test/logo.png\"),b,IMAGE(\"https://img.test/other.png\"),a)");
    // Arrays give several results; the anchor cell shows none of their pictures.
    set(&mut s, "A5", "=IMAGE({\"https://img.test/logo.png\";\"https://img.test/other.png\"},{\"A\";\"B\"})");
    assert!(has_picture(&s, "A1"));
    assert_eq!(value(&s, "A2"), Value::Bool(true));
    assert!(!has_picture(&s, "A2"));
    assert!(!has_picture(&s, "A3"));
    assert!(!has_picture(&s, "A4"));
    assert!(!has_picture(&s, "A5"));
}

/// Counts the requests it answers, failing every one.
#[derive(Debug, Default)]
struct Failing(std::sync::atomic::AtomicUsize);

impl ImageFetcher for Failing {
    fn get(&self, _url: &str) -> Result<Vec<u8>, FetchError> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Err(FetchError::Connect)
    }
}

/// A URL that fails is asked once per recalculation, not once per cell showing it.
#[test]
fn failing_url_is_asked_once_per_recalculation() {
    let fetcher = Arc::new(Failing::default());
    let mut s = Session::new();
    s.new_workbook();
    for row in 1..=5 {
        set(&mut s, &format!("A{row}"), "=IMAGE(\"https://img.test/down.png\")");
    }
    s.set_image_fetcher(Some(fetcher.clone()));
    assert_eq!(value(&s, "A5"), Value::Error(CellError::Connect));
    assert_eq!(fetcher.0.load(std::sync::atomic::Ordering::Relaxed), 1);
}

/// A picture IMAGE produces inside a defined name belongs to the cell that uses the name, even
/// when the name is scoped to another sheet.
#[test]
fn picture_through_a_name_of_another_sheet_shows_in_the_using_cell() {
    let mut s = Session::new();
    s.new_workbook();
    s.set_image_fetcher(Some(Arc::new(CannedImages)));
    s.execute("home.insertSheet", json!({"name": "Sheet2"})).unwrap();
    s.execute("formulas.defineName", json!({"name": "Logo", "refersTo": "=IMAGE(\"https://img.test/logo.png\",\"Logo\")", "scope": "Sheet2"}))
        .unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    set(&mut s, "A1", "=LET(x,Sheet2!Logo,x)");
    assert_eq!(value(&s, "A1"), Value::from("Logo"));
    assert!(has_picture(&s, "A1"));
}

/// Installing a fetcher calculates cells that reach IMAGE only through a defined name.
#[test]
fn installing_a_fetcher_refreshes_image_behind_a_name() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("formulas.defineName", json!({"name": "RemoteLogo", "refersTo": "=IMAGE(\"https://img.test/logo.png\",\"Logo\")"})).unwrap();
    set(&mut s, "A1", "=IFERROR(RemoteLogo,\"pending\")");
    assert_eq!(value(&s, "A1"), Value::from("pending"));
    s.set_image_fetcher(Some(Arc::new(CannedImages)));
    assert_eq!(value(&s, "A1"), Value::from("Logo"));
    assert!(has_picture(&s, "A1"));
}

/// Opening a file that fetches pictures leaves it unchanged: no save is asked for on close.
#[test]
fn opening_a_file_with_pictures_leaves_it_clean() {
    let mut s = Session::new();
    s.new_workbook();
    s.set_image_fetcher(Some(Arc::new(CannedImages)));
    set(&mut s, "A1", "=IMAGE(\"https://img.test/logo.png\",\"Logo\")");
    let bytes = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
    let (wb, _) = gridcraft_engine::io::open_bytes("logo.xlsx", &bytes).unwrap();
    // Opened before the session had a fetcher, then given one: the refresh is not an edit.
    let mut s = Session::new();
    s.add_document(gridcraft_engine::DocState::new(wb, None, "logo".into(), gridcraft_engine::Trust::Local));
    assert!(!s.doc().unwrap().is_dirty());
    s.set_image_fetcher(Some(Arc::new(CannedImages)));
    assert!(has_picture(&s, "A1"));
    assert!(!s.doc().unwrap().is_dirty());
}

/// Undo brings back a picture with the URL it came from, so without a fetcher the cell still keeps
/// it, as it keeps a picture fetched from the URL its formula names.
#[test]
fn undone_picture_keeps_its_source() {
    let mut s = Session::new();
    s.new_workbook();
    s.set_image_fetcher(Some(Arc::new(CannedImages)));
    set(&mut s, "D1", "https://img.test/logo.png");
    set(&mut s, "A1", "=IMAGE(D1,\"Logo\")");
    set(&mut s, "D1", "https://img.test/other.png");
    s.execute("edit.undo", json!({})).unwrap();
    s.set_image_fetcher(None);
    assert_eq!(value(&s, "A1"), Value::from("Logo"));
    assert!(has_picture(&s, "A1"));
}

/// A picture formula is saved and loaded with the dynamic-array mark the same formula gets without
/// a picture, and its sizing is read with IMAGE's own number rules (1.9 is 1, fill).
#[test]
fn picture_formula_keeps_dynamic_mark_and_sizing_rules_through_xlsx() {
    use gridcraft_engine::core::PictureSizing;
    let mut s = Session::new();
    s.new_workbook();
    s.set_image_fetcher(Some(Arc::new(CannedImages)));
    set(&mut s, "A1", "=IF(TRUE,IMAGE(\"https://img.test/logo.png\",\"Logo\",1.9),SEQUENCE(2))");
    set(&mut s, "B1", "=IF(TRUE,\"Logo\",SEQUENCE(2))");
    let (a1, b1) = (CellRef::parse("A1").unwrap(), CellRef::parse("B1").unwrap());
    let bytes = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
    let (wb, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    let sheet = wb.sheet(0).unwrap();
    let dynamic = |at| sheet.cell(at).unwrap().formula.as_ref().unwrap().dynamic;
    assert_eq!(dynamic(a1), dynamic(b1));
    assert_eq!(sheet.cell_pictures[&a1].sizing, PictureSizing::Fill);
}

/// Opening a file offline, the cells showing one stored picture share one copy of its bytes.
#[test]
fn cells_keeping_one_stored_picture_share_its_bytes() {
    let mut s = Session::new();
    s.new_workbook();
    s.set_image_fetcher(Some(Arc::new(CannedImages)));
    for row in 1..=4 {
        set(&mut s, &format!("A{row}"), "=IMAGE(\"https://img.test/logo.png\",\"Logo\")");
    }
    let bytes = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
    let (wb, _) = gridcraft_engine::io::open_bytes("logo.xlsx", &bytes).unwrap();
    let doc = gridcraft_engine::DocState::new(wb, None, "logo".into(), gridcraft_engine::Trust::Local);
    let sheet = doc.wb.sheet(0).unwrap();
    let data: Vec<_> = (1..=4).map(|row| Arc::clone(&sheet.cell_pictures[&CellRef::parse(&format!("A{row}")).unwrap()].data)).collect();
    assert!(data.iter().all(|d| Arc::ptr_eq(d, &data[0])));
}

/// A stored picture larger than a fetch may return stays when the file opens offline: the limit
/// is for responses, not for what the cell already holds.
#[test]
fn large_stored_picture_stays_without_a_fetcher() {
    let mut s = Session::new();
    s.new_workbook();
    set(&mut s, "A1", "=IMAGE(\"https://img.test/big.png\",\"Big\")");
    let big = [PNG, &vec![0u8; gridcraft_engine::calc::MAX_IMAGE_BYTES + 1]].concat();
    let picture =
        gridcraft_engine::model::CellPicture { data: Arc::new(big), mime: "image/png".into(), alt: "Big".into(), sizing: Default::default() };
    Arc::make_mut(&mut s.active_mut().unwrap().wb).sheet_mut(0).unwrap().cell_pictures.insert(CellRef::parse("A1").unwrap(), Arc::new(picture));
    s.execute("formulas.calculateNow", json!({})).unwrap();
    assert_eq!(value(&s, "A1"), Value::from("Big"));
    assert!(has_picture(&s, "A1"));
}

/// Refuses every URL.
#[derive(Debug)]
struct Refusing;

impl ImageFetcher for Refusing {
    fn get(&self, _url: &str) -> Result<Vec<u8>, FetchError> {
        Err(FetchError::Blocked)
    }
}

/// A fetcher's refusal shows as `#BLOCKED!`, even in a cell that showed a picture from the URL.
#[test]
fn refusal_replaces_the_picture_with_blocked() {
    let mut s = Session::new();
    s.new_workbook();
    s.set_image_fetcher(Some(Arc::new(CannedImages)));
    set(&mut s, "A1", "=IMAGE(\"https://img.test/logo.png\",\"Logo\")");
    s.set_image_fetcher(Some(Arc::new(Refusing)));
    assert_eq!(value(&s, "A1"), Value::Error(CellError::Blocked));
    assert!(!has_picture(&s, "A1"));
}

/// A rejected IMAGE call does not take over the source of the picture the formula kept.
#[test]
fn rejected_image_call_leaves_the_kept_picture_its_source() {
    let mut s = Session::new();
    s.new_workbook();
    s.set_image_fetcher(Some(Arc::new(CannedImages)));
    set(&mut s, "A1", "=LET(p,IMAGE(\"https://img.test/logo.png\",\"a\"),IFERROR(IMAGE(\"https://img.test/vector.svg\",\"b\"),p))");
    assert_eq!(value(&s, "A1"), Value::from("a"));
    s.set_image_fetcher(None);
    assert_eq!(value(&s, "A1"), Value::from("a"));
    assert!(has_picture(&s, "A1"));
}
