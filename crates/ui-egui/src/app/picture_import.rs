//! Data ▸ From Picture's front end: take a picture from disk or the clipboard, have the
//! session's vision model read it, and open the preview dialog. The image never leaves this
//! machine unless the person configured a remote recognizer themselves.

use std::io::Read;

use super::{Json, SheetApp, json};

/// Stop reading before the engine's 16 MiB limit is passed, so a huge file is neither fully
/// allocated nor base64-encoded on the UI thread before it is refused.
const MAX_PICTURE_BYTES: u64 = 16 * 1024 * 1024;

impl SheetApp {
    /// Read a table from a picture file (`clipboard` false) or the clipboard image.
    pub(crate) fn pick_picture(&mut self, clipboard: bool) -> Result<(), String> {
        let (bytes, media_type) = if clipboard {
            let Some(read) = self.services.paste_image.as_mut() else {
                return Err("This build cannot read a picture from the clipboard.".into());
            };
            let Some(image) = read() else {
                return Err("The clipboard holds no picture.".into());
            };
            (super::clipboard::encode_png(&image)?, "image/png")
        } else {
            let Some(pick) = self.services.pick_picture.as_ref() else {
                return Err("This build cannot open a picture file.".into());
            };
            let Some(path) = pick() else { return Err("No picture was chosen.".into()) };
            let file = std::fs::File::open(&path).map_err(|error| format!("The picture could not be read: {error}"))?;
            let mut bytes = Vec::new();
            file.take(MAX_PICTURE_BYTES + 1).read_to_end(&mut bytes).map_err(|error| format!("The picture could not be read: {error}"))?;
            if u64::try_from(bytes.len()).is_ok_and(|len| len > MAX_PICTURE_BYTES) {
                return Err("Choose a picture smaller than 16 MiB.".into());
            }
            let media_type = match image::guess_format(&bytes) {
                Ok(image::ImageFormat::Png) => "image/png",
                Ok(image::ImageFormat::Jpeg) => "image/jpeg",
                Ok(image::ImageFormat::WebP) => "image/webp",
                _ => return Err("Choose a PNG, JPEG or WebP picture.".into()),
            };
            (bytes, media_type)
        };
        let preview = self.run("data.fromPicture", json!({"base64": gridcraft_engine::io::base64_encode(&bytes), "mime": media_type}))?;
        self.show_picture_dialog(preview)
    }

    /// Show the preview, or ask for a picture when the command ran without one.
    pub(crate) fn show_picture_dialog(&mut self, params: Json) -> Result<(), String> {
        if params.get("rows").and_then(Json::as_array).is_some() {
            self.dialog = Some(crate::dialogs::Dialog::custom("fromPicture", "From Picture", params));
            Ok(())
        } else {
            self.pick_picture(false)
        }
    }
}
