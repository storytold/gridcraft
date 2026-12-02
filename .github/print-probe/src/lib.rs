use wasm_bindgen::prelude::*;

/// Exercise the same shared entry point as the GridCraft web print service.
#[wasm_bindgen]
pub fn print_document(bytes: &[u8]) -> Result<(), JsValue> {
    craft_print::browser::print_pdf(bytes).map_err(|error| JsValue::from_str(&error))
}
