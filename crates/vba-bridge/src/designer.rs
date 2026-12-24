//! Lossless edits of the supported hierarchical text designer. VBA and untouched properties stay byte-for-byte.
use crate::forms::{Form, MAX_CONTROLS, MAX_SOURCE, identifier};
use serde_json::Value;
use std::ops::Range;

pub const KINDS: [&str; 11] =
    ["Label", "TextBox", "CommandButton", "CheckBox", "ComboBox", "ListBox", "OptionButton", "ToggleButton", "Frame", "MultiPage", "Page"];

#[derive(Clone)]
pub struct Document {
    source: String,
    form: Form,
}
#[derive(Clone)]
struct Block {
    span: Range<usize>,
    body: Range<usize>,
}
impl Document {
    pub fn parse(source: String) -> Result<Self, String> {
        let form = Form::parse(&source)?;
        Ok(Self { source, form })
    }
    pub fn new(name: &str) -> Result<Self, String> {
        if !identifier(name) {
            return Err("Invalid UserForm name".into());
        }
        Self::parse(format!("VERSION 5.00\nBegin VB.UserForm {name}\n Caption = \"{name}\"\n ClientWidth = 6400\n ClientHeight = 4400\nEnd\n"))
    }
    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn form(&self) -> &Form {
        &self.form
    }
    fn blocks(&self) -> Result<(Block, Vec<Block>), String> {
        let mut offset = 0;
        let mut stack = Vec::new();
        let mut controls: Vec<Option<Block>> = Vec::new();
        for line in self.source.split_inclusive('\n') {
            let start = offset;
            offset += line.len();
            let text = line.trim();
            if text.starts_with("Begin ") {
                let index = if stack.is_empty() {
                    None
                } else {
                    controls.push(None);
                    Some(controls.len() - 1)
                };
                stack.push((start, offset, index));
            } else if text == "End" {
                let (begin, body, index) = stack.pop().ok_or("Unbalanced designer")?;
                let block = Block { span: begin..offset, body: body..start };
                if let Some(index) = index {
                    *controls.get_mut(index).ok_or("Invalid designer index")? = Some(block);
                } else {
                    return Ok((block, controls.into_iter().collect::<Option<Vec<_>>>().ok_or("Incomplete control")?));
                }
            }
        }
        Err("Incomplete designer".into())
    }
    fn replace(&mut self, range: Range<usize>, text: &str) -> Result<(), String> {
        if self.source.len().saturating_sub(range.len()).saturating_add(text.len()) > MAX_SOURCE {
            return Err("Designer exceeds 1 MiB".into());
        }
        let mut source = self.source.clone();
        source.replace_range(range, text);
        let form = Form::parse(&source)?;
        self.source = source;
        self.form = form;
        Ok(())
    }
    /// Coordinates are points, converted to the text designer's twips. None selects the form.
    pub fn set(&mut self, control: Option<usize>, key: &str, value: Value) -> Result<(), String> {
        let raw = match key {
            "Caption" | "Text" | "Tag" | "ControlTipText" | "RowSource" | "ControlSource" => {
                let text = value.as_str().filter(|s| s.len() <= 65536 && !s.contains(['\r', '\n', '\0'])).ok_or("Invalid property text")?;
                format!("\"{}\"", text.replace('"', "\"\""))
            }
            "Left" | "Top" | "Width" | "Height" | "ClientWidth" | "ClientHeight" => {
                let n =
                    value.as_f64().filter(|n| n.is_finite() && (0.0..=1500.0).contains(n)).ok_or("Coordinate must be between 0 and 1500 points")?;
                (n * 20.0).to_string()
            }
            "Enabled" | "Visible" | "MultiLine" | "ColumnHeads" => if value.as_bool().ok_or("Expected a boolean")? { "-1" } else { "0" }.into(),
            "Value" | "MaxLength" | "ColumnCount" | "BoundColumn" | "TextColumn" | "MultiSelect" | "Style" => {
                value.as_i64().ok_or("Expected an integer")?.to_string()
            }
            _ => return Err("This designer property is not editable".into()),
        };
        if control.is_none() && !matches!(key, "Caption" | "ClientWidth" | "ClientHeight") {
            return Err("Unsupported form property".into());
        }
        let (form, controls) = self.blocks()?;
        let block = if let Some(index) = control { controls.get(index).ok_or("Unknown control")? } else { &form };
        // The form body includes nested control blocks. Only direct form properties are eligible.
        let mut offset = block.body.start;
        let mut found = None;
        let mut nested = 0usize;
        for line in self.source.get(block.body.clone()).ok_or("Invalid designer span")?.split_inclusive('\n') {
            let start = offset;
            offset += line.len();
            let text = line.trim();
            if text.starts_with("Begin ") {
                nested += 1;
            }
            if nested == 0
                && let Some((property, _)) = text.split_once('=')
            {
                let property = property.trim();
                if property == key || (key == "ClientWidth" && property == "Width") || (key == "ClientHeight" && property == "Height") {
                    found = Some(start..offset);
                }
            }
            if text == "End" {
                nested = nested.saturating_sub(1);
            }
        }
        let endline = if self.source.contains("\r\n") { "\r\n" } else { "\n" };
        let replacement = format!(" {}{key} = {raw}{endline}", if control.is_some() { " " } else { "" });
        let at = found.unwrap_or(block.body.end..block.body.end);
        self.replace(at, &replacement)
    }
    pub fn geometry(&mut self, index: usize, rect: [f32; 4]) -> Result<(), String> {
        let mut next = self.clone();
        for (key, n) in ["Left", "Top", "Width", "Height"].into_iter().zip(rect) {
            next.set(Some(index), key, serde_json::json!(n))?;
        }
        *self = next;
        Ok(())
    }
    pub fn insert(&mut self, kind: &str) -> Result<usize, String> {
        self.insert_into(None, kind)
    }
    pub fn insert_into(&mut self, parent: Option<usize>, kind: &str) -> Result<usize, String> {
        let extra = if kind == "MultiPage" { 3 } else { 1 };
        if !KINDS.contains(&kind) || self.form.controls.len() + extra > MAX_CONTROLS {
            return Err("Unsupported type or 256-control limit".into());
        }
        let name = (1..=1024)
            .map(|i| format!("{kind}{i}"))
            .find(|name| !self.form.controls.iter().any(|c| c.name.eq_ignore_ascii_case(name)))
            .ok_or("No free control name")?;
        let (form, blocks) = self.blocks()?;
        let block = if let Some(i) = parent { blocks.get(i).ok_or("Unknown parent")? } else { &form };
        let at = block.body.end;
        let line = if self.source.contains("\r\n") { "\r\n" } else { "\n" };
        let mut text = format!(
            " Begin MSForms.{kind} {name}\n  Caption = \"{name}\"\n  Left = 320\n  Top = 320\n  Width = {}\n  Height = {}\n",
            if matches!(kind, "Frame" | "MultiPage" | "Page") { 4400 } else { 2000 },
            if matches!(kind, "Frame" | "MultiPage" | "Page" | "ListBox") { 2600 } else { 480 }
        );
        if kind == "MultiPage" {
            let names: Vec<_> = (1..=1024)
                .map(|n| format!("Page{n}"))
                .filter(|n| !self.form.controls.iter().any(|c| c.name.eq_ignore_ascii_case(n)))
                .take(2)
                .collect();
            for page in names {
                text.push_str(&format!(" Begin MSForms.Page {page}\n Caption = \"{page}\"\n End\n"));
            }
        }
        text.push_str(" End\n");
        self.replace(at..at, &text.replace('\n', line))?;
        self.form.controls.iter().position(|c| c.name == name).ok_or_else(|| "Inserted control not found".into())
    }
    pub fn remove(&mut self, index: usize) -> Result<(), String> {
        if let Some(c) = self.form.controls.get(index).filter(|c| c.kind == "Page") {
            let parent = self.form.controls.iter().position(|p| Some(&p.name) == c.parent.as_ref()).ok_or("Unknown page parent")?;
            let count = self.form.children(c.parent.as_deref()).count();
            let removed = self.form.children(c.parent.as_deref()).position(|(i, _)| i == index).ok_or("Unknown page")? as i64;
            let old = self.form.controls.get(parent).and_then(|c| c.value.as_i64()).unwrap_or(0);
            let value = (old - i64::from(old > removed)).min(count as i64 - 2);
            let mut next = self.clone();
            next.set(Some(parent), "Value", serde_json::json!(value))?;
            let (_, controls) = next.blocks()?;
            next.replace(controls.get(index).ok_or("Unknown control")?.span.clone(), "")?;
            *self = next;
            return Ok(());
        }
        let (_, controls) = self.blocks()?;
        self.replace(controls.get(index).ok_or("Unknown control")?.span.clone(), "")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn nested_edits_target_only_direct_properties_and_remove_subtrees_losslessly() {
        let raw = include_str!("../../../examples/vba/ContainerDemo.frm").replace('\n', "\r\n");
        let mut d = Document::parse(raw.clone()).unwrap();
        let find = |d: &Document, n: &str| d.form.controls.iter().position(|c| c.name == n).unwrap();
        let frame = find(&d, "Customers");
        d.set(Some(frame), "Caption", json!("Cadastro")).unwrap();
        assert_eq!(d.form.controls[find(&d, "Retail")].caption, "Varejo");
        let pages = find(&d, "Tabs");
        let page = d.insert_into(Some(pages), "Page").unwrap();
        let child = d.insert_into(Some(page), "TextBox").unwrap();
        assert_eq!(d.form.controls[child].parent, Some(d.form.controls[page].name.clone()));
        let old = d.source().to_string();
        assert!(d.insert_into(Some(child), "Label").is_err());
        assert_eq!(d.source(), old);
        d.remove(page).unwrap();
        assert!(!d.form.controls.iter().any(|c| c.name == "TextBox1"));
        assert!(d.source().ends_with(raw.split_once("End\r\nPrivate hits").unwrap().1));
        assert!(!d.source().replace("\r\n", "").contains('\n'));
    }
    #[test]
    fn edits_preserve_code_comments_line_endings_and_other_properties() {
        let original = "VERSION 5.00\r\nBegin VB.UserForm Entry\r\n Width = 6400\r\n 'keep\r\n Begin MSForms.TextBox Amount\r\n  Tag = \"tag\"\r\n  Left = 20\r\n End\r\n Caption = \"Outer\"\r\nEnd\r\nPrivate Sub Amount_Change()\r\n  Range(\"A1\").Value = 9 'untouched\r\nEnd Sub\r\n";
        let mut d = Document::parse(original.into()).unwrap();
        d.set(None, "Caption", json!("New \"title\"")).unwrap();
        d.geometry(0, [30.0, 40.0, 120.0, 28.0]).unwrap();
        assert_eq!(d.form.controls[0].left, 30.0);
        assert_eq!(d.form.controls[0].tag, "tag");
        assert!(d.source().contains(" 'keep\r\n"));
        assert!(d.source().ends_with("Private Sub Amount_Change()\r\n  Range(\"A1\").Value = 9 'untouched\r\nEnd Sub\r\n"));
        assert!(!d.source().replace("\r\n", "").contains('\n'));
        d.remove(0).unwrap();
        assert!(d.source().contains("Private Sub Amount_Change()"));
    }
    #[test]
    fn failed_edits_are_atomic_and_names_are_unique() {
        let mut d = Document::new("Entry").unwrap();
        d.insert("TextBox").unwrap();
        d.insert("TextBox").unwrap();
        assert_eq!(d.form.controls[1].name, "TextBox2");
        let old = d.source().to_string();
        assert!(d.set(Some(0), "Caption", json!("bad\nEnd")).is_err());
        assert!(d.geometry(0, [2.0, 3.0, f32::NAN, 10.0]).is_err());
        assert_eq!(d.source(), old);
        assert!(d.insert("Image").is_err());
        assert!(d.set(None, "Name", json!("Other")).is_err());
    }
}
