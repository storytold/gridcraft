use super::{Json, SheetApp, json};

impl SheetApp {
    /// Copy or cut the selection to the system clipboard: the selected objects when any are
    /// selected, else the selected cells. Engine-only commands keep their existing internal
    /// clipboard behavior and do not write to the host clipboard.
    pub fn copy_to_clipboard(&mut self, ctx: &egui::Context, command: &str) {
        // With objects selected, Copy and Cut copy the objects, as in Excel.
        if command != "edit.copyMarkdown" && !self.selected_objects.is_empty() {
            return self.copy_selected_objects(command == "edit.cut", Some(ctx));
        }
        let markdown = command == "edit.copyMarkdown";
        // Only ask the engine for HTML when the host can publish it and the command needs it.
        let result = match self.run_command(command, json!({"html": !markdown && self.services.copy_html.is_some()})) {
            Ok(result) => result,
            Err(e) => return self.alert(e),
        };
        let Some(text) = result.get("text").and_then(Json::as_str) else { return };
        // The system clipboard gets this copy, so its text decides what Paste pastes.
        self.clipboard_text_at_copy = None;
        self.spent_object_cut_text = None;
        self.spent_object_cut_id = None;
        self.forget_object_copy();
        self.cut_text = (command == "edit.cut").then(|| text.replace("\r\n", "\n"));
        if markdown {
            // Plain Markdown replaces the prior host copy, including a pending or
            // suspended GridCraft cut: a later Redo must not revive the cut over it.
            self.session.clipboard = None;
            self.session.note_clipboard_replaced();
            self.toast = Some(("Copied as Markdown".into(), crate::now_ms()));
        }
        if let Some(html) = result.get("html").and_then(Json::as_str)
            && let Some(copy_html) = &mut self.services.copy_html
        {
            match copy_html(html, text) {
                Ok(()) => return,
                Err(error) => log::warn!("HTML clipboard unavailable; copying plain text: {error}"),
            }
        }
        ctx.copy_text(text.to_string());
    }

    /// Copies (or cuts) the selected objects to the internal object clipboard. Their names go
    /// to the system clipboard as text, so Cmd/Ctrl+V reaches Paste even when it held no text
    /// and other apps get the names; Paste tells from that text whether the clipboard has
    /// moved on since. Without a context (a script's `object.copy`) the clipboard is left
    /// alone and what it held is noted instead.
    pub fn copy_selected_objects(&mut self, cut: bool, ctx: Option<&egui::Context>) {
        if self.selected_objects.is_empty() {
            return;
        }
        let names = self.selected_object_names();
        match self.run("object.copy", json!({"objects": self.selected_objects_json(), "cut": cut})) {
            Ok(_) => {
                if let Some(ctx) = ctx {
                    ctx.copy_text(names.clone());
                    self.object_clipboard_text = Some(Some(names));
                    self.object_clipboard_published = true;
                    self.object_clipboard_image = Some(None);
                    self.object_clipboard_id = self.session.object_clipboard.as_ref().map(|c| c.copy_id());
                    self.spent_object_cut_text = None;
                    self.spent_object_cut_id = None;
                }
                if cut {
                    self.selected_objects.clear();
                }
            }
            Err(e) => self.alert(e),
        }
    }

    /// The selected objects' names, one per line, as the selection pane lists them.
    fn selected_object_names(&mut self) -> String {
        let list = self.session.run("arrange.selectionPane", json!({})).unwrap_or(Json::Null);
        let mut names = Vec::new();
        if let Some(items) = list.as_array() {
            for o in &self.selected_objects {
                if let Some(name) = items
                    .iter()
                    .find(|it| it["kind"].as_str() == Some(o.kind.name()) && it["id"].as_u64() == Some(u64::from(o.id)))
                    .and_then(|it| it["name"].as_str())
                {
                    names.push(name.to_string());
                }
            }
        }
        if names.is_empty() { "Object".to_string() } else { names.join("\n") }
    }

    /// Pastes the copied objects and selects the pasted set.
    pub fn paste_objects(&mut self) {
        match self.run("object.paste", json!({})) {
            Ok(reply) => {
                self.select_reply_objects(&reply);
                if self.session.object_clipboard.is_none() {
                    // A cut pastes once; the copy is spent.
                    self.forget_object_copy();
                } else if let Some(clip) = &self.session.object_clipboard {
                    // Another returned cut took the clipboard behind the one
                    // just pasted: it is the current copy now, under the
                    // same published names text.
                    self.object_clipboard_id = Some(clip.copy_id());
                }
            }
            Err(e) => self.alert(e),
        }
    }

    /// Notes what the system clipboard holds now that objects were copied without publishing
    /// to it, so Paste can tell whether it has moved on since.
    pub(crate) fn note_object_copy(&mut self) {
        self.object_clipboard_text = Some(self.system_clipboard_text());
        self.object_clipboard_published = false;
        self.object_clipboard_image = Some(self.services.paste_image.as_mut().and_then(|read| read()).map(|image| picture_fingerprint(&image)));
        self.object_clipboard_id = self.session.object_clipboard.as_ref().map(|c| c.copy_id());
        self.spent_object_cut_text = None;
        self.spent_object_cut_id = None;
        self.clipboard_text_at_copy = None;
        self.cut_text = None;
    }

    /// The object copy is no longer the current copy (cells were copied, or text or a picture
    /// copied elsewhere replaced it).
    pub(crate) fn forget_object_copy(&mut self) {
        self.object_clipboard_text = None;
        self.object_clipboard_published = false;
        self.object_clipboard_image = None;
        self.object_clipboard_id = None;
        // The suspended cut goes too: whatever replaced this copy replaced it as
        // well, so a later Redo cannot revive it over the newer clipboard.
        self.session.clear_object_clipboard();
    }

    /// Whether Paste should paste the copied objects rather than the system clipboard's
    /// `text`: the object copy is current and the clipboard still holds what it held then.
    fn object_copy_is_current(&self, text: Option<&str>) -> bool {
        let Some(clip) = &self.session.object_clipboard else {
            return false;
        };
        // A note taken for a different copy (one made since, by a macro step or a
        // script this window did not note) does not vouch for this one.
        if self.object_clipboard_text.is_some() && self.object_clipboard_id != Some(clip.copy_id()) {
            return false;
        }
        match (&self.object_clipboard_text, text) {
            (Some(at_copy), Some(text)) => Self::same_clipboard_text(Some(text), at_copy.as_deref()),
            (Some(None), None) => true,
            // No note of the clipboard (the copy came from a script before this window saw
            // it): with no text to paste, the objects are what Paste has.
            (None, None) => true,
            _ => false,
        }
    }

    /// Paste text that came from the system clipboard (Cmd/Ctrl+V, or the ribbon and menu Paste),
    /// with the clipboard's HTML flavour when the host can read it.
    ///
    /// Excel pastes a cut once: after GridCraft's cut has been pasted, the system clipboard text
    /// that came with it is not pasted again over the moved block; GridCraft's own (empty)
    /// clipboard is pasted instead, which reports "Nothing to paste.". Other text means the
    /// clipboard has moved on, so the cut's text is forgotten and pastes normally later.
    pub fn paste_external(&mut self, text: String) {
        // The text that was on the clipboard when objects were copied: the object copy is
        // the newer one. Other text was copied elsewhere since and pastes into the cells.
        if self.object_copy_is_current(Some(&text)) {
            return self.paste_objects();
        }
        if self.session.object_clipboard.is_some() {
            self.forget_object_copy();
        }
        // The names a spent object cut published are not cell text to paste.
        if Self::same_clipboard_text(Some(&text), self.spent_object_cut_text.as_deref()) {
            return self.run_or_alert("edit.paste", json!({}));
        }
        if Self::same_clipboard_text(Some(&text), self.cut_text.as_deref()) {
            if self.session.clipboard.is_none() {
                return self.run_or_alert("edit.paste", json!({}));
            }
        } else {
            self.cut_text = None;
        }
        let html = self.services.paste_html.as_mut().and_then(|read| read());
        let params = match html {
            Some(html) => json!({"text": text, "html": html}),
            None => json!({"text": text}),
        };
        self.run_or_alert("edit.paste", params);
    }

    /// Ribbon and menu Paste: paste the text on the system clipboard, as Cmd/Ctrl+V does. With no
    /// text there but a picture, the picture is pasted. With neither, no host clipboard (web), or
    /// the text that was there when GridCraft last copied without publishing, GridCraft's own
    /// clipboard is pasted.
    pub fn paste_from_clipboard(&mut self) {
        // A host that cannot read the clipboard at all (the web) cannot say the copy moved
        // on, so the internal object clipboard is what Paste has.
        if self.services.paste_text.is_none() && self.services.paste_image.is_none() && self.session.object_clipboard.is_some() {
            return self.paste_objects();
        }
        match self.system_clipboard_text() {
            Some(text) if self.object_copy_is_current(Some(&text)) => self.paste_objects(),
            Some(text) if Self::same_clipboard_text(Some(&text), self.spent_object_cut_text.as_deref()) => self.run_or_alert("edit.paste", json!({})),
            Some(text) if self.session.clipboard.is_none() || self.clipboard_text_at_copy.as_ref() != Some(&text) => self.paste_external(text),
            Some(_) => self.run_or_alert("edit.paste", json!({})),
            None => match self.services.paste_image.as_mut().and_then(|read| read()) {
                // A picture that was not there when the objects were copied was copied
                // elsewhere since; otherwise the object copy is the newer one.
                Some(image)
                    if self
                        .object_clipboard_image
                        .as_ref()
                        .is_some_and(|at_copy| !at_copy.as_ref().is_some_and(|f| f.matches(&picture_fingerprint(&image)))) =>
                {
                    self.forget_object_copy();
                    self.paste_picture(image);
                }
                Some(_) if self.object_copy_is_current(None) => self.paste_objects(),
                Some(image) => self.paste_picture(image),
                None if self.object_copy_is_current(None) => self.paste_objects(),
                None => self.run_or_alert("edit.paste", json!({})),
            },
        }
    }

    /// `data.fromClipboard {delimiter?, at?}`: the text on the system clipboard, imported as
    /// `data.fromTextCsv` imports text: into a new sheet as a table, or at the cell `at`. Without
    /// a `delimiter` the engine picks comma, semicolon or tab by the text.
    pub(super) fn import_clipboard_text(&mut self, p: &Json) -> Result<Json, String> {
        let text = self.clipboard_text_to_import()?;
        self.run_command("data.fromTextCsv", json!({"text": text, "delimiter": p.get("delimiter"), "at": p.get("at")}))
    }

    /// The text From Clipboard imports, or why there is none.
    pub(crate) fn clipboard_text_to_import(&mut self) -> Result<String, String> {
        if self.services.paste_text.is_none() {
            return Err("GridCraft can't read the clipboard here. Paste the text into a cell, then use Text to Columns.".into());
        }
        self.system_clipboard_text().filter(|t| !t.trim().is_empty()).ok_or_else(|| "There's no text on the clipboard to import.".into())
    }

    /// Paste a picture from the system clipboard (a screenshot, an image copied in a browser) as
    /// a floating picture whose top-left corner is the active cell, as Excel does.
    pub fn paste_picture(&mut self, image: image::RgbaImage) {
        match encode_png(&image) {
            Ok(png) => self.run_or_alert("insert.picture", json!({"base64": gridcraft_engine::io::base64_encode(&png), "mime": "image/png"})),
            Err(e) => self.alert(e),
        }
    }

    /// Cmd/Ctrl+V with a picture and no text on the clipboard (egui's `Event::PasteImage`).
    pub fn paste_color_image(&mut self, image: &egui::ColorImage) {
        // A picture with no text, when the clipboard held text or no picture at the object
        // copy, was copied elsewhere since and wins; otherwise the objects paste.
        if self.session.object_clipboard.is_some() {
            let picture_is_newer = self
                .object_clipboard_image
                .as_ref()
                .is_some_and(|at_copy| !at_copy.as_ref().is_some_and(|f| f.matches(&color_picture_fingerprint(image))));
            if picture_is_newer {
                self.forget_object_copy();
            } else {
                return self.paste_objects();
            }
        }
        let [w, h] = image.size;
        // A side too large for u32 is too large to paste; check before copying the pixels.
        let (w, h) = (u32::try_from(w).unwrap_or(u32::MAX), u32::try_from(h).unwrap_or(u32::MAX));
        if let Err(e) = check_picture_size(w, h) {
            return self.alert(e);
        }
        let rgba = image.pixels.iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
        match image::RgbaImage::from_raw(w, h, rgba) {
            Some(image) => self.paste_picture(image),
            None => self.alert("The picture on the clipboard can't be read.".into()),
        }
    }

    /// The system clipboard's plain text, with the line endings of egui's `Event::Paste` text.
    /// `None` when it holds no text or the host can't read it.
    pub(super) fn system_clipboard_text(&mut self) -> Option<String> {
        self.services.paste_text.as_mut().and_then(|read| read()).filter(|t| !t.is_empty()).map(|t| t.replace("\r\n", "\n"))
    }

    /// Whether two clipboard texts are the same copy: trailing line breaks don't count, as in the
    /// engine's `edit.paste`, and CRLF matches LF (egui's `Event::Paste` text may keep the host's).
    fn same_clipboard_text(a: Option<&str>, b: Option<&str>) -> bool {
        fn chars(t: &str) -> impl Iterator<Item = char> + '_ {
            t.trim_end_matches(['\r', '\n']).chars().filter(|c| *c != '\r')
        }
        match (a, b) {
            (Some(a), Some(b)) => chars(a).eq(chars(b)),
            _ => false,
        }
    }
}

/// Largest clipboard picture pasted, per side and in total (an 8K screenshot fits).
const MAX_PICTURE_SIDE: u32 = 16_384;
const MAX_PICTURE_PIXELS: u64 = 64 * 1024 * 1024;

/// Refuse empty clipboard pictures and sizes that would exhaust memory.
fn check_picture_size(w: u32, h: u32) -> Result<(), String> {
    if w == 0 || h == 0 {
        return Err("The picture on the clipboard is empty.".into());
    }
    if w > MAX_PICTURE_SIDE || h > MAX_PICTURE_SIDE || u64::from(w) * u64::from(h) > MAX_PICTURE_PIXELS {
        return Err("The picture on the clipboard is too large to paste.".into());
    }
    Ok(())
}

/// PNG bytes of a clipboard picture, refusing sizes that would exhaust memory.
fn encode_png(image: &image::RgbaImage) -> Result<Vec<u8>, String> {
    let (w, h) = image.dimensions();
    check_picture_size(w, h)?;
    let mut png = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| format!("The picture on the clipboard can't be pasted: {e}"))?;
    Ok(png)
}

/// A fingerprint of a clipboard picture, to tell whether the picture there now is the
/// one that was there when objects were copied. Dimensions, alpha and opaque pixels
/// hash exactly, so a near-identical opaque picture copied since is told apart.
/// Translucent colours cannot hash exactly: the same picture read through two host
/// paths (straight alpha, or premultiplied and rounded back) differs by a step or
/// two per channel, and any quantisation bucket has a boundary such a step crosses.
/// Their premultiplied colours are summed by row and by column instead, each sum
/// compared within a step per translucent pixel in that row or column: the sums
/// keep where the colours are (reversing two pixels moves them between columns),
/// while a rearrangement that preserves every row and column sum, or a translucent
/// picture differing only within that tolerance, is taken for the same one — the
/// objects paste instead of it, as with a newly copied identical picture.
#[derive(Clone, Debug)]
pub(crate) struct PictureFingerprint {
    hash: u64,
    translucent: u64,
    rows: Vec<([u32; 3], u32)>,
    cols: Vec<([u32; 3], u32)>,
}

impl PictureFingerprint {
    pub(crate) fn matches(&self, other: &PictureFingerprint) -> bool {
        fn sums_match(a: &[([u32; 3], u32)], b: &[([u32; 3], u32)]) -> bool {
            a.len() == b.len()
                && a.iter().zip(b).all(|((sums, count), (other_sums, other_count))| {
                    count == other_count && sums.iter().zip(other_sums).all(|(x, y)| x.abs_diff(*y) <= *count)
                })
        }
        self.hash == other.hash && self.translucent == other.translucent && sums_match(&self.rows, &other.rows) && sums_match(&self.cols, &other.cols)
    }
}

fn fingerprint(w: u32, h: u32, rgba: impl Iterator<Item = [u8; 4]>) -> PictureFingerprint {
    let mut hash = 0xcbf2_9ce4_8422_2325u64 ^ (u64::from(w) << 32 | u64::from(h));
    let mut translucent = 0u64;
    let mut rows = vec![([0u32; 3], 0u32); h as usize];
    let mut cols = vec![([0u32; 3], 0u32); w as usize];
    for (i, px) in rgba.enumerate() {
        hash ^= u64::from(px[3]);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        if px[3] == 255 {
            for channel in &px[..3] {
                hash ^= u64::from(*channel);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        } else {
            translucent += 1;
            let (x, y) = if w == 0 { (0, 0) } else { (i % w as usize, i / w as usize) };
            for (sum, channel) in rows[y].0.iter_mut().zip(&px[..3]) {
                *sum += (u32::from(*channel) * u32::from(px[3]) + 127) / 255;
            }
            rows[y].1 += 1;
            for (sum, channel) in cols[x].0.iter_mut().zip(&px[..3]) {
                *sum += (u32::from(*channel) * u32::from(px[3]) + 127) / 255;
            }
            cols[x].1 += 1;
        }
    }
    PictureFingerprint { hash, translucent, rows, cols }
}

fn picture_fingerprint(image: &image::RgbaImage) -> PictureFingerprint {
    let (w, h) = image.dimensions();
    fingerprint(w, h, image.pixels().map(|p| p.0))
}

fn color_picture_fingerprint(image: &egui::ColorImage) -> PictureFingerprint {
    let [w, h] = image.size;
    fingerprint(w as u32, h as u32, image.pixels.iter().map(|c| c.to_srgba_unmultiplied()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_translucent_picture_matches_itself_read_premultiplied_or_not() {
        // The same translucent picture through the two host read paths: straight
        // alpha from the picture service, premultiplied (and rounded back) from
        // egui. The fingerprints must agree, or Paste would take the picture that
        // was already there when the objects were copied as a newer copy.
        let straight = image::RgbaImage::from_fn(8, 8, |x, y| image::Rgba([(x * 30) as u8, (y * 30) as u8, 200, 128]));
        let premultiplied = egui::ColorImage::from_rgba_unmultiplied([8, 8], &straight.pixels().flat_map(|p| p.0).collect::<Vec<u8>>());
        assert!(picture_fingerprint(&straight).matches(&color_picture_fingerprint(&premultiplied)));
        // A clearly different translucent picture is told apart.
        let other = image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 128]));
        assert!(!picture_fingerprint(&straight).matches(&picture_fingerprint(&other)));
        // Where the colours are counts: the same two translucent pixels reversed
        // are a different picture, not the one that was there at the copy.
        let a = image::RgbaImage::from_fn(2, 1, |x, _| if x == 0 { image::Rgba([255, 0, 0, 128]) } else { image::Rgba([0, 0, 255, 128]) });
        let b = image::RgbaImage::from_fn(2, 1, |x, _| if x == 0 { image::Rgba([0, 0, 255, 128]) } else { image::Rgba([255, 0, 0, 128]) });
        assert!(!picture_fingerprint(&a).matches(&picture_fingerprint(&b)), "reversed translucent pixels differ");
    }
}
