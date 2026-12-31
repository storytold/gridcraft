//! Workbook file/lifetime effects commit only after a successful macro group.
use super::{EngineError, Json, Result, Session, bad, json};
use gridcraft_model::Workbook;
use std::{path::Path, sync::Arc};
#[derive(Default)]
pub(crate) struct Pending {
    save: Option<Save>,
    mark: Option<Option<Arc<Workbook>>>,
    close: bool,
    prints: Vec<(crate::VbaPrintJob, Option<Output>, u64)>,
}
struct Output {
    path: std::path::PathBuf,
    parent: cap_std::fs::Dir,
}
impl Output {
    fn check_directory(&self) -> Result<()> {
        let text = self.path.to_str().ok_or_else(|| bad("host/sync", "invalid destination"))?;
        let (current, _) = crate::file_access::write_parent(text, crate::file_access::current().as_deref()).map_err(EngineError::Other)?;
        let retained = self.parent.try_clone().map_err(|_| bad("host/sync", "cannot inspect retained directory"))?;
        let retained = same_file::Handle::from_file(retained.into_std_file()).map_err(|_| bad("host/sync", "cannot identify retained directory"))?;
        let current = same_file::Handle::from_file(current.into_std_file()).map_err(|_| bad("host/sync", "cannot identify current directory"))?;
        if retained != current {
            return Err(bad("host/sync", "output directory changed"));
        }
        Ok(())
    }
    fn pin(s: &Session, path: &str, authority: u64) -> Result<Self> {
        permit_for(s, path, authority)?;
        let path = Path::new(path).canonicalize().map_err(|_| bad("host/sync", "cannot resolve output"))?;
        let parent = if let Some(parent) = s.vba.files.output_parent(authority, &path) {
            parent.try_clone().map_err(|_| bad("host/sync", "cannot retain authorized directory"))?
        } else {
            let d = s.doc()?;
            if d.uid != authority || d.path.as_ref().and_then(|p| Path::new(p).canonicalize().ok()).as_ref() != Some(&path) {
                return Err(bad("host/sync", "output permission changed"));
            }
            let name = path.to_str().ok_or_else(|| bad("host/sync", "invalid output path"))?;
            crate::file_access::write_parent(name, crate::file_access::current().as_deref()).map_err(EngineError::Other)?.0
        };
        Ok(Self { path, parent })
    }
    fn write(&self, s: &mut Session, authority: u64, bytes: &[u8]) -> Result<()> {
        let text = self.path.to_str().ok_or_else(|| bad("host/sync", "invalid destination"))?;
        if self.path.canonicalize().ok().as_ref() != Some(&self.path) {
            return Err(bad("host/sync", "destination changed"));
        }
        permit_for(s, text, authority)?;
        crate::file_access::check_write(text).map_err(EngineError::Other)?;
        self.check_directory()?;
        let leaf = self.path.file_name().ok_or_else(|| bad("host/sync", "invalid filename"))?;
        let file = crate::io::write_file_capability(text, &self.parent, leaf, bytes)?;
        self.check_directory()?;
        s.vba.files.replace_written(authority, &self.path, file);
        Ok(())
    }
}
struct Save {
    output: Output,
    authority: u64,
    path: String,
    bytes: Vec<u8>,
    at: Arc<Workbook>,
    written: Arc<Workbook>,
}
fn authority(s: &Session) -> Result<u64> {
    Ok(s.vba.books.event_stack.last().copied().unwrap_or(super::books::root(s)?))
}
pub(super) fn permit(s: &Session, path: &str) -> Result<()> {
    permit_for(s, path, authority(s)?)
}
fn permit_for(s: &Session, path: &str, authority: u64) -> Result<()> {
    let d = s.doc()?;
    let canonical = Path::new(path).canonicalize().map_err(|_| bad("host/sync", "SaveAs requires an existing explicitly authorized file"))?;
    let own = d.path.as_ref().and_then(|p| Path::new(p).canonicalize().ok());
    if d.uid == authority && own.as_ref() == Some(&canonical) {
        return Ok(());
    }
    if s.vba.files.output_parent(authority, &canonical).is_some() {
        return Ok(());
    }
    Err(bad("host/sync", "workbook save path is not authorized for writing"))
}
pub(super) fn display_name(s: &Session, uid: u64) -> Option<String> {
    let doc = s.documents().iter().find(|d| d.uid == uid)?;
    Some(
        s.vba
            .workbook
            .get(&uid)
            .and_then(|p| p.save.as_ref())
            .and_then(|p| Path::new(&p.path).file_name())
            .and_then(|p| p.to_str())
            .map(str::to_owned)
            .unwrap_or_else(|| doc.display_title()),
    )
}
pub(super) fn load(s: &Session, p: &str) -> Result<Json> {
    let d = s.doc()?;
    let pending = s.vba.workbook.get(&d.uid);
    let saved = match pending.and_then(|p| p.mark.as_ref()) {
        Some(Some(at)) => Arc::ptr_eq(at, &d.wb),
        Some(None) => false,
        None => pending.and_then(|p| p.save.as_ref()).map(|s| Arc::ptr_eq(&s.at, &d.wb)).unwrap_or(!d.is_dirty()),
    };
    let path = pending.and_then(|p| p.save.as_ref()).map(|s| s.path.clone()).or_else(|| d.path.clone()).or_else(|| d.read_only_source.clone());
    let read_only =
        d.read_only || d.read_only_source.as_deref().is_some_and(|src| path.as_deref().is_none_or(|path| super::super::file::same_file(src, path)));
    Ok(match p {
        "saved" => json!(saved),
        "readonly" => json!(read_only && pending.and_then(|p| p.save.as_ref()).is_none()),
        "name" => json!(
            path.as_deref().and_then(|p| Path::new(p).file_name()).and_then(|p| p.to_str()).map(str::to_owned).unwrap_or_else(|| d.display_title())
        ),
        "fullname" => json!(path.unwrap_or_else(|| d.display_title())),
        "path" => json!(path.as_deref().and_then(|p| Path::new(p).parent()).and_then(Path::to_str).unwrap_or("")),
        _ => return Err(bad("host/sync", "unknown workbook property")),
    })
}
pub(super) fn mark(s: &mut Session, value: bool) -> Result<Json> {
    let d = s.doc()?;
    let (uid, wb) = (d.uid, d.wb.clone());
    s.vba.workbook.entry(uid).or_default().mark = Some(if value { Some(wb) } else { None });
    Ok(json!({}))
}
pub(super) fn call(s: &mut Session, method: &str, args: &Json) -> Result<Json> {
    let p = args
        .as_array()
        .and_then(|a| if a.len() == 1 { a.first() } else { None })
        .filter(|v| v.is_object())
        .ok_or_else(|| bad("host/sync", "invalid workbook arguments"))?;
    let uid = s.doc()?.uid;
    if s.vba.books.event_stack.contains(&uid) && s.vba.books.event_stack.last().copied() != Some(uid) {
        return Err(bad("host/sync", "save/close reentry into an executing project is unsupported"));
    }
    if super::books::root(s)? != uid && !s.vba.books.event_stack.contains(&uid) {
        let kind = if method == "close" { "BeforeClose" } else { "BeforeSave" };
        let mut e = super::events::descriptor(s, kind, None, None)?;
        e["saveAsUI"] = json!(method == "saveas");
        if super::books::deliver(s, vec![e])? {
            return Ok(json!({"cancelled":true}));
        }
    }
    if method == "close" {
        let dirty = load(s, "saved")? != json!(true);
        let save = match p.get("save").and_then(Json::as_bool) {
            Some(v) => v,
            None if !dirty => false,
            None => return Err(bad("host/sync", "Close requires explicit SaveChanges for a modified workbook")),
        };
        if save && dirty {
            queue_save(s, p)?;
        }
        s.vba.workbook.entry(uid).or_default().close = true;
        super::books::note_close(s, uid);
    } else {
        queue_save(s, p)?;
    }
    Ok(json!({}))
}
fn queue_save(s: &mut Session, p: &Json) -> Result<()> {
    let d = s.doc()?;
    let path = p
        .get("path")
        .and_then(Json::as_str)
        .map(str::to_owned)
        .or_else(|| s.vba.workbook.get(&d.uid).and_then(|p| p.save.as_ref()).map(|s| s.path.clone()))
        .or_else(|| d.path.clone())
        .ok_or_else(|| bad("host/sync", "an unsaved workbook requires SaveAs with an authorized filename"))?;
    if path.len() > 4096 || path.contains('\0') {
        return Err(bad("host/sync", "invalid save path"));
    }
    if d.read_only && d.path.as_deref().is_some_and(|current| super::super::file::same_file(current, &path))
        || d.read_only_source.as_deref().is_some_and(|source| super::super::file::same_file(source, &path))
    {
        return Err(bad("host/sync", "read-only workbook requires SaveAs to another authorized file"));
    }
    let filename = Path::new(&path).file_name().and_then(|n| n.to_str()).ok_or_else(|| bad("host/sync", "invalid workbook filename"))?;
    if s.documents().iter().any(|other| other.uid != d.uid && display_name(s, other.uid).is_some_and(|n| n.eq_ignore_ascii_case(filename))) {
        return Err(bad("host/sync", "another open workbook has the same filename"));
    }
    permit(s, &path)?;
    if s.vba.workbook.get(&d.uid).and_then(|p| p.save.as_ref()).is_some_and(|save| save.path != path) {
        return Err(bad("host/sync", "one macro transaction can save to only one filename"));
    }
    let ext = Path::new(&path).extension().and_then(|v| v.to_str()).unwrap_or("").to_ascii_lowercase();
    let format = p.get("format").and_then(Json::as_i64).unwrap_or(if ext == "xlsm" { 52 } else { 51 });
    if !matches!((ext.as_str(), format), ("xlsx", 51) | ("xlsm", 52)) || ext == "xlsx" && d.wb.vba_project.is_some() {
        return Err(bad("host/sync", "save format must preserve the workbook VBA project (.xlsm, format 52)"));
    }
    let at = d.wb.clone();
    let mut wb = crate::io::source_dir(&path).and_then(|f| gridcraft_xlsx::rebase_links(&at, &f)).unwrap_or_else(|| (*at).clone());
    wb.source_path = crate::io::source_path(&path);
    let written = Arc::new(wb);
    let bytes = crate::io::save_bytes(&written, &path)?;
    if bytes.len() > 64 << 20 {
        return Err(bad("host/sync", "workbook save exceeds 64 MiB"));
    }
    let uid = d.uid;
    let authority = authority(s)?;
    let output = Output::pin(s, &path, authority)?;
    let pending = s.vba.workbook.entry(uid).or_default();
    pending.save = Some(Save { output, authority, path, bytes, at, written });
    pending.mark = None;
    Ok(())
}
pub(super) fn queue_print(s: &mut Session, uid: u64, job: crate::VbaPrintJob, path: Option<String>) -> Result<()> {
    let authority = authority(s)?;
    let path = path.map(|p| Output::pin(s, &p, authority)).transpose()?;
    let pending = s.vba.workbook.entry(uid).or_default();
    if pending.prints.len() >= 8 || pending.prints.iter().map(|(p, _, _)| p.bytes.len()).sum::<usize>().saturating_add(job.bytes.len()) > 32 << 20 {
        return Err(bad("host/sync", "macro print queue exceeds its budget"));
    }
    pending.prints.push((job, path, authority));
    Ok(())
}
pub(crate) fn complete(s: &mut Session, uid: u64, success: bool) -> Result<()> {
    let (books, active) = super::books::finish(s, uid, success)?;
    let mut result = Ok(());
    for id in books.into_iter().chain(std::iter::once(uid)) {
        if let Some(i) = s.document_index(id) {
            s.set_active(i);
            s.vba.books.route_owner = Some(uid);
            let done = complete_one(s, id, success && result.is_ok());
            s.vba.books.route_owner = None;
            if result.is_ok() {
                result = done;
            }
        } else {
            s.vba.workbook.remove(&id);
        }
    }
    if let Some(i) = s.document_index(if result.is_ok() { active } else { uid }) {
        s.set_active(i);
    }
    result
}
fn complete_one(s: &mut Session, uid: u64, success: bool) -> Result<()> {
    let Some(p) = s.vba.workbook.remove(&uid) else { return Ok(()) };
    if !success {
        return Ok(());
    }
    if s.doc()?.uid != uid {
        return Err(EngineError::Other("VBA workbook changed before completion".into()));
    }
    let mut mark = p.mark;
    if let Some(save) = p.save {
        save.output.write(s, save.authority, &save.bytes)?;
        if let Some(Some(at)) = &mut mark
            && Arc::ptr_eq(at, &save.at)
        {
            *at = save.written.clone();
        }
        let d = s.doc_mut()?;
        if Arc::ptr_eq(&d.wb, &save.at) {
            d.wb = save.written.clone();
        } else {
            Arc::make_mut(&mut d.wb).source_path = save.written.source_path.clone();
        }
        d.saved = save.written;
        d.path = Some(save.path);
        d.read_only = false;
    }
    if let Some(mark) = mark {
        let d = s.doc_mut()?;
        match mark {
            Some(at) => d.saved = at,
            None => d.wb = Arc::new((*d.wb).clone()),
        }
    }
    for (job, path, authority) in p.prints {
        if let Some(path) = path {
            path.write(s, authority, &job.bytes)?;
        } else {
            s.ui_requests.push(crate::UiRequest::VbaPrint(Box::new(job)));
        }
    }
    if p.close {
        let i = s.documents().iter().position(|d| d.uid == uid).ok_or(EngineError::NoDocument)?;
        s.close_document(i);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_output_rechecks_write_permission() {
        let mut s = Session::new();
        s.new_workbook();
        let uid = s.doc().unwrap().uid;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("output.xlsm");
        std::fs::write(&path, b"unchanged").unwrap();
        s.vba.files.configure(uid, &json!({"path":path,"writable":true})).unwrap();
        let output = Output::pin(&s, path.to_str().unwrap(), uid).unwrap();
        s.vba.files.configure(uid, &json!({"path":null})).unwrap();
        assert!(output.write(&mut s, uid, b"cancelled").is_err());
        assert_eq!(std::fs::read(path).unwrap(), b"unchanged");
    }

    #[test]
    #[cfg(unix)]
    fn review_5892_queued_save_rejects_a_replaced_directory_without_marking_the_book_saved() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("cell.set", json!({"cell":"A1","input":"unsaved"})).unwrap();
        let uid = s.doc().unwrap().uid;
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("output");
        let moved = dir.path().join("retained");
        std::fs::create_dir(&parent).unwrap();
        let path = parent.join("review.xlsx");
        std::fs::write(&path, b"original").unwrap();
        s.vba.files.configure(uid, &json!({"path":path,"writable":true})).unwrap();
        queue_save(&mut s, &json!({"path":path})).unwrap();
        let saved = s.doc().unwrap().saved.clone();
        std::fs::rename(&parent, &moved).unwrap();
        std::fs::create_dir(&parent).unwrap();
        std::fs::write(&path, b"replacement").unwrap();
        assert!(complete_one(&mut s, uid, true).is_err());
        assert!(Arc::ptr_eq(&s.doc().unwrap().saved, &saved));
        assert!(s.doc().unwrap().path.is_none());
        assert!(s.doc().unwrap().is_dirty());
        assert_eq!(std::fs::read(&path).unwrap(), b"replacement");
        assert_eq!(std::fs::read(moved.join("review.xlsx")).unwrap(), b"original");
    }
}
