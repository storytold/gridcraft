//! Explicit local OS font access via the browser's `window.queryLocalFonts()` API.
//!
//! Never invoked on startup so permission prompts only appear on an explicit user click.

use std::collections::HashSet;

use gridcraft_ui_egui::StatusInbox;
use gridcraft_ui_egui::fonts::{FontInstallError, MAX_RUNTIME_FONT_BYTES, install_font};
use wasm_bindgen::JsCast as _;
use wasm_bindgen::JsValue;

const MAX_LOCAL_FONTS: usize = 500;
const MAX_LOCAL_BYTES: usize = 256 << 20;
const MAX_LOCAL_TRIED: u32 = 4000;

fn push_status(inbox: &StatusInbox, ctx: &egui::Context, msg: String) {
    inbox.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(msg);
    ctx.request_repaint();
}

async fn query_local_fonts() -> Result<js_sys::Array, &'static str> {
    let window = web_sys::window().ok_or("no browser window")?;
    let Ok(val) = js_sys::Reflect::get(&window, &JsValue::from_str("queryLocalFonts")) else {
        return Err("Local font access is not supported in this browser.");
    };
    if !val.is_function() {
        return Err("Local font access is not supported in this browser.");
    }
    let promise = js_sys::Function::from(val).call0(&window).map(js_sys::Promise::from).map_err(|e| {
        log::warn!("queryLocalFonts call failed: {e:?}");
        "Local font access permission was denied."
    })?;
    let fonts_val = wasm_bindgen_futures::JsFuture::from(promise).await.map_err(|e| {
        log::warn!("queryLocalFonts promise rejected: {e:?}");
        "Local font access permission was denied."
    })?;
    Ok(js_sys::Array::from(&fonts_val))
}

fn str_prop(obj: &JsValue, key: &str) -> String {
    js_sys::Reflect::get(obj, &JsValue::from_str(key)).ok().and_then(|v| v.as_string()).unwrap_or_default()
}

async fn read_local_font(font_data: JsValue, fallback_idx: u32, total_bytes: usize) -> Option<(String, Vec<u8>)> {
    let blob_fn = js_sys::Reflect::get(&font_data, &JsValue::from_str("blob")).ok()?;
    if !blob_fn.is_function() {
        return None;
    }
    let blob_val = js_sys::Function::from(blob_fn).call0(&font_data).ok()?;
    let blob_js = wasm_bindgen_futures::JsFuture::from(js_sys::Promise::from(blob_val)).await.ok()?;
    let blob = blob_js.dyn_into::<web_sys::Blob>().ok()?;
    let size = blob.size().clamp(0.0, usize::MAX as f64) as usize;
    if size > MAX_RUNTIME_FONT_BYTES || total_bytes.saturating_add(size) > MAX_LOCAL_BYTES {
        return None;
    }
    let buf = wasm_bindgen_futures::JsFuture::from(blob.array_buffer()).await.ok()?;
    let bytes = js_sys::Uint8Array::new(&buf).to_vec();
    if bytes.len() > MAX_RUNTIME_FONT_BYTES {
        return None;
    }
    let ps_name = str_prop(&font_data, "postscriptName");
    let stem = if ps_name.trim().is_empty() { format!("local-font-{fallback_idx}") } else { ps_name };
    Some((format!("{stem}.ttf"), bytes))
}

/// Spawn a background task querying OS-installed local fonts and installing them into GridCraft.
pub fn spawn_load(ctx: egui::Context, status_inbox: StatusInbox) {
    wasm_bindgen_futures::spawn_local(async move {
        let font_list = match query_local_fonts().await {
            Ok(list) => list,
            Err(msg) => {
                push_status(&status_inbox, &ctx, msg.to_string());
                return;
            }
        };
        let mut seen: HashSet<(String, String)> = HashSet::new();
        let mut loaded = 0usize;
        let mut total_bytes = 0usize;
        for i in 0..font_list.length().min(MAX_LOCAL_TRIED) {
            if loaded >= MAX_LOCAL_FONTS || total_bytes >= MAX_LOCAL_BYTES {
                log::warn!("local fonts: stopped after {loaded} fonts ({total_bytes} bytes)");
                break;
            }
            let entry = font_list.get(i);
            let family = str_prop(&entry, "family").trim().to_ascii_lowercase();
            let style = str_prop(&entry, "style").trim().to_ascii_lowercase();
            if !family.is_empty() && !seen.insert((family, style)) {
                continue;
            }
            let Some((name, bytes)) = read_local_font(entry, i, total_bytes).await else {
                continue;
            };
            let byte_len = bytes.len();
            match install_font(&name, bytes) {
                Ok(_) => {
                    loaded += 1;
                    total_bytes = total_bytes.saturating_add(byte_len);
                }
                Err(FontInstallError::AlreadyAvailable) => {}
                Err(e) => log::warn!("local font {name} skipped: {e}"),
            }
        }
        let summary = if loaded > 0 {
            format!("Loaded {loaded} system fonts.")
        } else {
            "All system fonts are already available.".to_string()
        };
        push_status(&status_inbox, &ctx, summary);
    });
}
