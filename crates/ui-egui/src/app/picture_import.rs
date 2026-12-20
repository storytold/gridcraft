//! Data ▸ From Picture's front end: take a picture from disk or the clipboard, have the
//! session's vision model read it, and open the preview dialog. The image never leaves this
//! machine unless the person configured a remote recognizer themselves.

use super::{Json, SheetApp, json};

/// The engine's picture limit: clipboard and browser-picked bytes are refused before they are
/// base64-encoded on the UI thread. A native file path goes straight to the engine, whose
/// bounded reader enforces the same limit inside the caller's file-access scope.
const MAX_PICTURE_BYTES: u64 = 16 * 1024 * 1024;

impl SheetApp {
    /// Read a table from a picture file (`clipboard` false) or the clipboard image.
    pub(crate) fn pick_picture(&mut self, clipboard: bool) -> Result<(), String> {
        let automated = self.control_request || self.control_input;
        #[cfg(not(target_arch = "wasm32"))]
        let automated = automated || self.agent_input.is_some();
        if clipboard && automated {
            // The clipboard belongs to the person at the machine; a controller that already holds
            // image bytes can send `base64` instead.
            return Err("From Picture reads the clipboard only when the person asks; a controller can send `base64` instead.".into());
        }
        let (bytes, media_type) = if clipboard {
            let Some(read) = self.services.paste_image.as_mut() else {
                return Err("This build cannot read a picture from the clipboard.".into());
            };
            let Some(image) = read() else {
                return Err("The clipboard holds no picture.".into());
            };
            (super::clipboard::encode_png(&image)?, "image/png")
        } else if let Some(pick) = self.services.pick_picture_webp.as_ref().or(self.services.pick_picture.as_ref()) {
            let Some(path) = pick() else { return Err("No picture was chosen.".into()) };
            // Hand the path to the engine rather than opening it here: the engine reads it
            // through the caller's file-access scope (the automation read root when confined)
            // and applies the size, media and sandbox checks on the same retained handle.
            let preview = self.run("data.fromPicture", json!({"path": path}))?;
            return self.show_picture_dialog(preview);
        } else if let Some(start) = self.services.pick_picture_async.as_ref() {
            // An async picker is the web host's only file path, and the web build has no vision
            // recognizer: refuse before opening the picker rather than after the person chooses.
            if self.session.vision.is_none() {
                let where_to = self.session.vision_model_dir.clone().unwrap_or_else(|| "the model folder".into());
                return Err(format!("From Picture needs a vision model. Install Qwen3-VL 2B in '{where_to}' from the model panel, then try again."));
            }
            // The web host can only pick through a frame-driven inbox. Start it here and let
            // `poll_picture_picker` finish the import when the bytes arrive.
            let inbox = crate::Inbox::default();
            start(inbox.clone());
            self.pending_picture = Some(inbox);
            return Ok(());
        } else {
            return Err("This build cannot open a picture file.".into());
        };
        self.recognize_picture(bytes, media_type)
    }

    /// Finish a picker whose bytes arrived on a later frame (the web host's async picker).
    pub(super) fn poll_picture_picker(&mut self) {
        let Some(inbox) = self.pending_picture.as_ref() else { return };
        // Keep the picker result in its inbox until controller input is done: the preview cannot
        // open over a batch still being applied, and consuming the bytes now would lose them.
        if self.control_input || !self.synthetic.is_empty() {
            return;
        }
        let arrived: Vec<(String, Vec<u8>)> = std::mem::take(&mut *inbox.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        if arrived.is_empty() {
            return;
        }
        // A macro editor keeps its window until it closes itself: a picture arriving later must
        // not replace it and discard the unsaved draft.
        if self.dialog.as_ref().is_some_and(|d| d.name == "macroEditor") {
            self.pending_picture = None;
            self.message = Some((
                "Macro".into(),
                "Close the macro step editor first: it keeps its window until it closes itself, so its steps and debug run are not lost.".into(),
            ));
            return;
        }
        // An edited From Picture preview is the person's work: a late pick must not replace it.
        if self.dialog.as_ref().is_some_and(|d| d.name == "fromPicture") {
            self.pending_picture = None;
            self.message =
                Some(("From Picture".into(), "Close the open From Picture preview before choosing another picture: its edits would be lost.".into()));
            return;
        }
        // A dialog picking a reference may have another sheet and selection showing: put the
        // person's own sheet and selection back before recognition captures the destination.
        if let Some(mut dialog) = self.dialog.take() {
            if let Err(error) = dialog.end_pick(self) {
                self.dialog = Some(dialog);
                self.pending_picture = None;
                self.alert(error);
                return;
            }
            self.dialog = Some(dialog);
        }
        self.pending_picture = None;
        let Some((_, bytes)) = arrived.into_iter().next() else { return };
        match picture_media_type(&bytes).and_then(|media| self.recognize_picture(bytes, media)) {
            Ok(()) => {}
            Err(error) => self.alert(error),
        }
    }

    fn recognize_picture(&mut self, bytes: Vec<u8>, media_type: &'static str) -> Result<(), String> {
        if u64::try_from(bytes.len()).is_ok_and(|len| len > MAX_PICTURE_BYTES) {
            return Err("Choose a picture smaller than 16 MiB.".into());
        }
        let preview = self.run("data.fromPicture", json!({"base64": gridcraft_engine::io::base64_encode(&bytes), "mime": media_type}))?;
        self.show_picture_dialog(preview)
    }

    /// Show the preview, or ask for a picture when the command ran without one.
    pub(crate) fn show_picture_dialog(&mut self, params: Json) -> Result<(), String> {
        if params.get("rows").and_then(Json::as_array).is_some() {
            // Do not open the preview over controller input already in flight: its release could
            // otherwise be consumed as a click after the queue is cleared.
            if self.control_input || !self.synthetic.is_empty() {
                return Err("Wait for the pending controller input to finish before opening From Picture's preview.".into());
            }
            // A control request can switch the engine's target without loading that window's
            // interface: a preview then belongs to a window this app is not showing, and must
            // not replace its dialog from here.
            if self.ui_window() != self.session.active_window() {
                return Err("From Picture's preview can only open in the window that is showing it.".into());
            }
            // The dialog that will be displaced may be another window's macro editor after a
            // target switch: check it here as the outer source command does.
            if self.dialog.as_ref().is_some_and(|d| d.name == "macroEditor") {
                return Err(
                    "Close the macro step editor first: it keeps its window until it closes itself, so its steps and debug run are not lost.".into(),
                );
            }
            // A late picker may finish while another dialog is picking a reference: end that
            // pick before the preview replaces the dialog, as closing it does. If the pick
            // cannot be put back, keep the dialog and report why.
            if let Some(mut previous) = self.dialog.take()
                && let Err(error) = previous.end_pick(self)
            {
                self.dialog = Some(previous);
                return Err(error);
            }
            // No queued controller input or capture admitted before the preview may reach it.
            self.synthetic.clear();
            self.synthetic_pending = false;
            self.control_input = false;
            self.shots.reject_all("screenshot failed: the From Picture preview holds uncommitted cells");
            self.picture_confirm_blocked = true;
            self.dialog = Some(crate::dialogs::Dialog::custom("fromPicture", "From Picture", params));
            Ok(())
        } else {
            self.pick_picture(false)
        }
    }
}

fn picture_media_type(bytes: &[u8]) -> Result<&'static str, String> {
    match image::guess_format(bytes) {
        Ok(image::ImageFormat::Png) => Ok("image/png"),
        Ok(image::ImageFormat::Jpeg) => Ok("image/jpeg"),
        Ok(image::ImageFormat::WebP) => Ok("image/webp"),
        _ => Err("Choose a PNG, JPEG or WebP picture.".into()),
    }
}
