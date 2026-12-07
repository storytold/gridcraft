//! Data ▸ From Picture's front end: take a picture from disk or the clipboard, have the
//! session's vision model read it, and open the preview dialog. The image never leaves this
//! machine unless the person configured a remote recognizer themselves.

use super::{Json, SheetApp, json};

impl SheetApp {
    /// Read a table from a picture file (`clipboard` false) or the clipboard image.
    pub(crate) fn from_picture(&mut self, clipboard: bool) {
        let picture = if clipboard {
            let Some(read) = self.services.paste_image.as_mut() else {
                self.message = Some(("From Picture".into(), "This build cannot read a picture from the clipboard.".into()));
                return;
            };
            let Some(image) = read() else {
                self.message = Some(("From Picture".into(), "The clipboard holds no picture.".into()));
                return;
            };
            match super::clipboard::encode_png(&image) {
                Ok(bytes) => Some((bytes, "image/png")),
                Err(error) => {
                    self.message = Some(("From Picture".into(), error));
                    return;
                }
            }
        } else {
            let Some(pick) = self.services.pick_picture.as_ref() else {
                self.message = Some(("From Picture".into(), "This build cannot open a picture file.".into()));
                return;
            };
            let Some(path) = pick() else { return };
            match std::fs::read(&path) {
                Ok(bytes) => {
                    let media_type = match image::guess_format(&bytes) {
                        Ok(image::ImageFormat::Png) => "image/png",
                        Ok(image::ImageFormat::Jpeg) => "image/jpeg",
                        Ok(image::ImageFormat::WebP) => "image/webp",
                        _ => {
                            self.message = Some(("From Picture".into(), "Choose a PNG, JPEG or WebP picture.".into()));
                            return;
                        }
                    };
                    Some((bytes, media_type))
                }
                Err(error) => {
                    self.message = Some(("From Picture".into(), format!("The picture could not be read: {error}")));
                    return;
                }
            }
        };
        let Some((bytes, media_type)) = picture else { return };
        let params = json!({"base64": gridcraft_engine::io::base64_encode(&bytes), "mime": media_type});
        match self.run("data.fromPicture", params) {
            Ok(preview) => self.open_dialog("fromPicture", preview),
            Err(error) => self.alert(error),
        }
    }

    /// Show the preview, or ask for a picture when the command ran without one.
    pub(crate) fn from_picture_dialog(&mut self, params: Json) {
        if params.get("rows").and_then(Json::as_array).is_some() {
            self.dialog = Some(crate::dialogs::Dialog::custom("fromPicture", "From Picture", params));
        } else {
            self.from_picture(false);
        }
    }
}
