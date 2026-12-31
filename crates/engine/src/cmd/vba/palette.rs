//! Workbook palette references remain indexed in styles and in XLSX.
use super::{Json, Result, Session, bad, json};
pub(super) fn call(s: &mut Session, args: &Json) -> Result<Json> {
    let a = args.as_array().filter(|a| a.len() == 1).and_then(|a| a.first()).ok_or_else(|| bad("host/sync", "invalid palette arguments"))?;
    let index = a
        .get("index")
        .map(|v| v.as_u64().filter(|v| (1..=56).contains(v)).ok_or_else(|| bad("host/sync", "palette index must be 1..56")))
        .transpose()?;
    if a.get("reset") == Some(&json!(true)) || a.get("value").is_some() {
        let mut next: Vec<u32> = (0..64).map(|i| s.doc().ok().and_then(|d| d.wb.theme.indexed_color(i)).unwrap_or(0)).collect();
        if a.get("reset") == Some(&json!(true)) {
            next = gridcraft_core::color::INDEXED.to_vec();
        } else if let Some(value) = a.get("value") {
            let rgb = |v: &Json| -> Result<u32> {
                let n = v.as_u64().filter(|n| *n <= 0xffffff).ok_or_else(|| bad("host/sync", "palette colors must be RGB values"))? as u32;
                Ok((n & 0xff) << 16 | n & 0xff00 | (n >> 16) & 0xff)
            };
            if let Some(i) = index {
                next[i as usize + 7] = rgb(value)?;
            } else {
                let values = value.as_array().filter(|v| v.len() == 56).ok_or_else(|| bad("host/sync", "palette requires 56 colors"))?;
                for (i, v) in values.iter().enumerate() {
                    next[i + 8] = rgb(v)?;
                }
            }
        }
        super::super::edit(s, |cx| {
            cx.wb.theme.indexed = next;
            Ok(())
        })?;
    }
    let colors: Vec<_> = (1..=56)
        .map(|i| {
            let n = s.doc().ok().and_then(|d| d.wb.theme.indexed_color(i + 7)).unwrap_or(0);
            (n & 0xff) << 16 | n & 0xff00 | (n >> 16) & 0xff
        })
        .collect();
    Ok(index.map(|i| json!(colors[i as usize - 1])).unwrap_or_else(|| json!(colors)))
}
