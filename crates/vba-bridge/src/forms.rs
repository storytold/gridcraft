//! Bounded text designers and validation of the native MS-OFORMS wire model.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const MAX_SOURCE: usize = 1 << 20;
pub const MAX_CONTROLS: usize = 256;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Control {
    #[serde(default)]
    pub parent: Option<String>,
    pub name: String,
    pub kind: String,
    pub caption: String,
    pub value: Value,
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
    pub enabled: bool,
    pub visible: bool,
    pub list: crate::lists::List,
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub tip: String,
    #[serde(default)]
    pub group_name: String,
    #[serde(default)]
    pub multi_line: bool,
    #[serde(default)]
    pub password: bool,
    #[serde(default)]
    pub max_length: usize,
    #[serde(default)]
    pub row_source: String,
    #[serde(default)]
    pub control_source: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Form {
    pub name: String,
    pub caption: String,
    pub width: f32,
    pub height: f32,
    pub source: String,
    pub controls: Vec<Control>,
}

pub fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 31
        && s.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

fn text(s: &str) -> Result<String, String> {
    s.strip_prefix('"').and_then(|s| s.strip_suffix('"')).map(|s| s.replace("\"\"", "\"")).ok_or_else(|| "expected a quoted form property".into())
}

fn dimension(s: &str) -> Result<f32, String> {
    let v: f32 = s.parse().map_err(|_| "invalid form coordinate")?;
    if !v.is_finite() || !(0.0..=30_000.0).contains(&v) {
        return Err("form coordinate out of bounds".into());
    }
    // Text designers use twips. egui uses points (20 twips per point).
    Ok(v / 20.0)
}

fn host_text(v: &Value, key: &str) -> Result<String, String> {
    v.get(key)
        .and_then(Value::as_str)
        .filter(|s| s.len() <= 65536 && !s.contains('\0'))
        .map(str::to_owned)
        .ok_or_else(|| format!("invalid binary form text: {key}"))
}
fn host_dimension(v: &Value, key: &str) -> Result<f32, String> {
    v.get(key)
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite() && (0.0..=1500.0).contains(n))
        .map(|n| n as f32)
        .ok_or_else(|| format!("invalid binary form dimension: {key}"))
}

fn initial_value(kind: &str) -> Value {
    match kind {
        "CheckBox" | "OptionButton" | "ToggleButton" => json!(false),
        "MultiPage" => json!(0),
        _ => json!(""),
    }
}
impl Form {
    pub fn children(&self, parent: Option<&str>) -> impl Iterator<Item = (usize, &Control)> {
        self.controls.iter().enumerate().filter(move |(_, c)| c.parent.as_deref() == parent)
    }
    fn container_parent(&self, stack: &[usize], kind: &str) -> Result<Option<String>, String> {
        if stack.len() >= 16 {
            return Err("UserForm nesting exceeds 16 containers".into());
        }
        let parent = stack.last().and_then(|i| self.controls.get(*i));
        let valid = match parent.map(|p| p.kind.as_str()) {
            Some("MultiPage") => kind == "Page",
            Some("Frame" | "Page") | None => kind != "Page",
            _ => false,
        };
        if !valid {
            return Err("Invalid UserForm container hierarchy".into());
        }
        Ok(parent.map(|p| p.name.clone()))
    }
    fn validate_tree(&self) -> Result<(), String> {
        for (i, c) in self.controls.iter().enumerate() {
            let parent_kind =
                c.parent.as_deref().and_then(|n| self.controls.get(..i).and_then(|rows| rows.iter().find(|p| p.name == n))).map(|p| p.kind.as_str());
            if !match parent_kind {
                Some("MultiPage") => c.kind == "Page",
                Some("Frame" | "Page") | None => c.kind != "Page",
                _ => false,
            } {
                return Err("Invalid UserForm container hierarchy".into());
            }
            let mut parent = c.parent.as_deref();
            for depth in 0..=16 {
                let Some(name) = parent else { break };
                if depth == 16 {
                    return Err("UserForm nesting exceeds 16 containers".into());
                }
                let p = self.controls.get(..i).and_then(|rows| rows.iter().find(|p| p.name == name)).ok_or("Invalid container parent")?;
                parent = p.parent.as_deref();
            }
            if c.kind == "MultiPage" {
                let count = self.children(Some(&c.name)).count();
                let n = c.value.as_i64().ok_or("Invalid page selection")?;
                if n < -1 || n >= count as i64 {
                    return Err("Page selection out of bounds".into());
                }
            }
        }
        Ok(())
    }
    /// Designer navigation on a clone never rewrites the initial Value in the source.
    pub fn reveal(&mut self, index: usize) {
        let mut parent = self.controls.get(index).map(|c| c.name.clone());
        for _ in 0..17 {
            let Some(name) = parent.take() else { break };
            let Some(c) = self.controls.iter().find(|c| c.name == name) else { break };
            let next = c.parent.clone();
            if c.kind == "Page" {
                let selection = self.children(next.as_deref()).position(|(_, c)| c.name == name);
                if let Some(p) = self.controls.iter_mut().find(|c| Some(&c.name) == next.as_ref()) {
                    p.value = json!(selection);
                }
            }
            parent = next;
        }
    }
    /// Absolute point coordinates, ancestor clip and inherited interaction state.
    pub fn placement(&self, index: usize) -> Option<([f32; 4], [f32; 4], bool, bool)> {
        let c = self.controls.get(index)?;
        let mut chain = vec![c];
        let mut parent = c.parent.as_deref();
        while let Some(name) = parent {
            if chain.len() > 17 {
                return None;
            }
            let p = self.controls.iter().find(|p| p.name == name)?;
            chain.push(p);
            parent = p.parent.as_deref();
        }
        let (mut x, mut y) = (0.0f32, 0.0f32);
        let mut clip = [0.0, 0.0, self.width, self.height];
        let (mut visible, mut enabled) = (true, true);
        for node in chain.into_iter().rev() {
            visible &= node.visible;
            enabled &= node.enabled;
            if node.kind == "Page" {
                let p = self.controls.iter().find(|p| Some(p.name.as_str()) == node.parent.as_deref())?;
                let selected = self.children(Some(&p.name)).nth(p.value.as_u64().unwrap_or(u64::MAX) as usize).map(|(_, c)| c.name.as_str());
                visible &= selected == Some(node.name.as_str());
                y += 26.0;
                if node.name != c.name {
                    clip[1] = clip[1].max(y);
                }
            } else {
                x += node.left;
                y += node.top;
            }
            if node.name != c.name && node.kind != "Page" {
                clip = [clip[0].max(x), clip[1].max(y), clip[2].min(x + node.width), clip[3].min(y + node.height)];
            }
        }
        let size = if c.kind == "Page" {
            let p = self.controls.iter().find(|p| Some(p.name.as_str()) == c.parent.as_deref())?;
            [p.width, (p.height - 26.0).max(0.0)]
        } else {
            [c.width, c.height]
        };
        Some(([x, y, size[0], size[1]], clip, enabled, visible))
    }
    pub fn interactive(&self, name: &str) -> bool {
        self.controls.iter().position(|c| c.name.eq_ignore_ascii_case(name)).and_then(|i| self.placement(i)).is_some_and(|(_, _, e, v)| e && v)
    }
}

impl Form {
    /// Validates the native decoder's wire model without trusting file-derived JSON.
    /// Binary defaults stay in the original VBA project, not in the text-designer stash.
    pub fn from_binary(v: &Value) -> Result<Self, String> {
        let name = host_text(v, "name")?;
        if !identifier(&name) {
            return Err("invalid binary UserForm name".into());
        }
        let rows = v.get("controls").and_then(Value::as_array).filter(|v| v.len() <= MAX_CONTROLS).ok_or("too many or invalid binary controls")?;
        let mut form = Self {
            name,
            caption: host_text(v, "caption")?,
            width: host_dimension(v, "width")?,
            height: host_dimension(v, "height")?,
            source: String::new(),
            controls: Vec::new(),
        };
        let mut bytes = form.caption.len();
        for row in rows {
            let name = host_text(row, "name")?;
            let kind = host_text(row, "kind")?;
            if !identifier(&name)
                || !matches!(
                    kind.as_str(),
                    "Label" | "TextBox" | "CommandButton" | "CheckBox" | "ComboBox" | "ListBox" | "Frame" | "MultiPage" | "Page"
                )
                || form.controls.iter().any(|c| c.name.eq_ignore_ascii_case(&name))
            {
                return Err("invalid, unsupported or duplicate binary control".into());
            }
            let value = row.get("value").cloned().unwrap_or(Value::Null);
            if value.is_array()
                || value.is_object()
                || value.as_str().is_some_and(|s| s.len() > 65536 || s.contains('\0'))
                || (kind == "CheckBox" && !value.is_boolean())
            {
                return Err("invalid binary control value".into());
            }
            let parent = match row.get("parent") {
                None | Some(Value::Null) => None,
                Some(Value::String(n)) if identifier(n) => Some(n.clone()),
                _ => return Err("invalid binary parent".into()),
            };
            let mut c = Control {
                parent,
                name,
                kind,
                caption: host_text(row, "caption")?,
                value,
                left: host_dimension(row, "left")?,
                top: host_dimension(row, "top")?,
                width: host_dimension(row, "width")?,
                height: host_dimension(row, "height")?,
                enabled: row.get("enabled").and_then(Value::as_bool).ok_or("invalid Enabled")?,
                visible: row.get("visible").and_then(Value::as_bool).ok_or("invalid Visible")?,
                list: crate::lists::List::default(),
                tag: String::new(),
                tip: String::new(),
                group_name: String::new(),
                multi_line: false,
                password: false,
                max_length: 0,
                row_source: String::new(),
                control_source: String::new(),
            };
            if matches!(c.kind.as_str(), "ListBox" | "ComboBox") {
                for (key, member) in [
                    ("column_count", "columncount"),
                    ("bound_column", "boundcolumn"),
                    ("text_column", "textcolumn"),
                    ("column_widths", "columnwidths"),
                ] {
                    if let Some(value) = row.get(key) {
                        c.list.access(c.kind == "ComboBox", "set", member, &[], value, crate::lists::MAX_BYTES)?;
                    }
                }
                if c.kind == "ListBox" {
                    if let Some(value) = row.get("multi_select") {
                        c.list.access(false, "set", "multiselect", &[], value, crate::lists::MAX_BYTES)?;
                    }
                    if c.value.as_str().is_some_and(|s| !s.is_empty()) {
                        return Err("persisted ListBox selection needs a supported list data source".into());
                    }
                } else {
                    c.list.edit = c.value.clone();
                }
            }
            bytes = bytes.saturating_add(
                c.parent.as_ref().map(String::len).unwrap_or(0) + c.caption.len() + c.value.as_str().map(str::len).unwrap_or(32) + c.list.bytes(),
            );
            if bytes > crate::lists::MAX_BYTES {
                return Err("binary form state exceeds 4 MiB".into());
            }
            form.controls.push(c);
        }
        form.validate_tree()?;
        Ok(form)
    }

    pub fn parse(source: &str) -> Result<Self, String> {
        if source.len() > MAX_SOURCE {
            return Err("form source exceeds 1 MiB".into());
        }
        let mut form = Form { name: String::new(), caption: String::new(), width: 320.0, height: 220.0, source: String::new(), controls: Vec::new() };
        let mut stack: Vec<usize> = Vec::new();
        let mut started = false;
        let mut ended = false;
        for (line_no, line) in source.lines().enumerate() {
            let line = line.trim();
            if ended {
                form.source.push_str(line);
                form.source.push('\n');
                continue;
            }
            if line.is_empty() || line.starts_with("VERSION ") || line.starts_with('\'') {
                continue;
            }
            if let Some(begin) = line.strip_prefix("Begin ") {
                let mut parts = begin.split_whitespace();
                let kind = parts.next().ok_or("missing control type")?;
                let name = parts.next().filter(|n| identifier(n)).ok_or("invalid form/control name")?;
                if parts.next().is_some() {
                    return Err("invalid Begin statement".into());
                }
                if !started {
                    if !matches!(kind, "VB.UserForm" | "MSForms.UserForm" | "{C62A69F0-16DC-11CE-9E98-00AA00574A4F}") {
                        return Err("expected a UserForm designer".into());
                    }
                    form.name = name.into();
                    form.caption = name.into();
                    started = true;
                } else {
                    let kind = kind.rsplit('.').next().unwrap_or(kind);
                    if !matches!(
                        kind,
                        "Label"
                            | "TextBox"
                            | "CommandButton"
                            | "CheckBox"
                            | "ComboBox"
                            | "ListBox"
                            | "OptionButton"
                            | "ToggleButton"
                            | "Frame"
                            | "MultiPage"
                            | "Page"
                    ) {
                        return Err(format!("unsupported UserForm control: {kind}"));
                    }
                    if form.controls.len() >= MAX_CONTROLS || form.controls.iter().any(|c| c.name.eq_ignore_ascii_case(name)) {
                        return Err("too many controls or duplicate control name".into());
                    }
                    let parent = form.container_parent(&stack, kind)?;
                    let index = form.controls.len();
                    form.controls.push(Control {
                        parent,
                        name: name.into(),
                        kind: kind.into(),
                        caption: name.into(),
                        value: initial_value(kind),
                        left: 0.0,
                        top: 0.0,
                        width: 100.0,
                        height: 24.0,
                        enabled: true,
                        visible: true,
                        list: crate::lists::List::default(),
                        tag: String::new(),
                        tip: String::new(),
                        group_name: String::new(),
                        multi_line: false,
                        password: false,
                        max_length: 0,
                        row_source: String::new(),
                        control_source: String::new(),
                    });
                    stack.push(index);
                }
            } else if line == "End" {
                if stack.pop().is_some() {
                } else if started {
                    ended = true;
                } else {
                    return Err("unexpected End".into());
                }
            } else if let Some((key, raw)) = line.split_once('=') {
                let (key, raw) = (key.trim(), raw.trim());
                if !started {
                    return Err("property before form designer".into());
                }
                if let Some(c) = stack.last().and_then(|i| form.controls.get_mut(*i)) {
                    match key {
                        "Caption" => c.caption = text(raw)?,
                        "RowSource" if matches!(c.kind.as_str(), "ListBox" | "ComboBox") => c.row_source = text(raw)?,
                        "ControlSource"
                            if matches!(c.kind.as_str(), "TextBox" | "CheckBox" | "OptionButton" | "ToggleButton" | "ListBox" | "ComboBox") =>
                        {
                            c.control_source = text(raw)?
                        }
                        "ColumnHeads" if matches!(c.kind.as_str(), "ListBox" | "ComboBox") => c.list.column_heads = raw == "-1" || raw == "True",
                        "Style" if c.kind == "ComboBox" => {
                            let value = json!(raw.parse::<i32>().map_err(|_| "invalid Style")?);
                            c.list.access(true, "set", "style", &[], &value, crate::lists::MAX_BYTES)?;
                        }
                        "Tag" => c.tag = text(raw)?,
                        "ControlTipText" => c.tip = text(raw)?,
                        "GroupName" if c.kind == "OptionButton" => c.group_name = text(raw)?,
                        "MultiLine" if c.kind == "TextBox" => c.multi_line = raw == "-1" || raw == "True",
                        "PasswordChar" if c.kind == "TextBox" => {
                            let value = text(raw)?;
                            if value.chars().count() > 1 {
                                return Err("PasswordChar must be one character".into());
                            }
                            c.password = !value.is_empty();
                        }
                        "MaxLength" if c.kind == "TextBox" => {
                            c.max_length = raw.parse::<usize>().ok().filter(|n| *n <= 65536).ok_or("invalid MaxLength")?
                        }
                        "Text" => {
                            c.value = json!(text(raw)?);
                            if c.kind == "ComboBox" {
                                c.list.edit = c.value.clone();
                            }
                        }
                        "Value" if c.kind == "MultiPage" => {
                            c.value = json!(raw.parse::<i64>().ok().filter(|n| *n >= -1 && *n < MAX_CONTROLS as i64).ok_or("Invalid page index")?)
                        }
                        "Value" => {
                            c.value = if matches!(c.kind.as_str(), "CheckBox" | "OptionButton" | "ToggleButton") {
                                json!(raw == "-1" || raw == "1")
                            } else {
                                json!(text(raw)?)
                            }
                        }
                        "Left" => c.left = dimension(raw)?,
                        "Top" => c.top = dimension(raw)?,
                        "Width" => c.width = dimension(raw)?,
                        "Height" => c.height = dimension(raw)?,
                        "Enabled" => c.enabled = raw != "0",
                        "Visible" => c.visible = raw != "0",
                        "ColumnCount" | "BoundColumn" | "TextColumn" | "MultiSelect" | "ListIndex" | "ColumnWidths"
                            if matches!(c.kind.as_str(), "ListBox" | "ComboBox") =>
                        {
                            let value = if key == "ColumnWidths" {
                                json!(text(raw)?)
                            } else {
                                json!(raw.parse::<i32>().map_err(|_| "invalid list property")?)
                            };
                            c.list.access(c.kind == "ComboBox", "set", &key.to_ascii_lowercase(), &[], &value, crate::lists::MAX_BYTES)?;
                        }
                        _ => return Err(format!("unsupported control property at line {}: {key}", line_no + 1)),
                    }
                } else {
                    match key {
                        "Caption" => form.caption = text(raw)?,
                        "ClientWidth" | "Width" => form.width = dimension(raw)?,
                        "ClientHeight" | "Height" => form.height = dimension(raw)?,
                        "OleObjectBlob" => return Err("binary MS-OFORMS/.frx designers are not supported; the original project is preserved".into()),
                        "ClientLeft" | "ClientTop" | "StartUpPosition" => {}
                        _ => return Err(format!("unsupported form property: {key}")),
                    }
                }
            } else {
                return Err(format!("invalid designer line {}", line_no + 1));
            }
        }
        if !ended || !stack.is_empty() {
            return Err("incomplete UserForm designer".into());
        }
        form.validate_tree()?;
        Ok(form)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn containers_keep_preorder_parents_page_visibility_and_local_coordinates() {
        let source = include_str!("../../../examples/vba/ContainerDemo.frm");
        let mut f = Form::parse(source).unwrap();
        let index = |f: &Form, n: &str| f.controls.iter().position(|c| c.name == n).unwrap();
        assert_eq!(f.controls[index(&f, "Retail")].parent.as_deref(), Some("Customers"));
        let confirm = index(&f, "Confirm");
        assert!(!f.interactive("Confirm"));
        assert!(f.interactive("AddProduct"));
        f.reveal(confirm);
        assert!(f.interactive("Confirm"));
        assert!(!f.interactive("AddProduct"));
        assert_eq!(&f.placement(confirm).unwrap().0[..2], &[40.0, 216.0]);
        let tabs = index(&f, "Tabs");
        f.controls[tabs].enabled = false;
        assert!(!f.interactive("Confirm"));
        for broken in [
            source.replace("MSForms.Frame Customers", "MSForms.Label Customers"),
            source.replace("MSForms.Page Products", "MSForms.Frame Products"),
            source.replace("Value = 0", "Value = 999"),
        ] {
            assert!(Form::parse(&broken).is_err());
        }
        let deep =
            format!("Begin VB.UserForm Bad\n{}{}End", (0..17).map(|n| format!("Begin MSForms.Frame F{n}\n")).collect::<String>(), "End\n".repeat(17));
        assert!(Form::parse(&deep).is_err());
    }
    #[test]
    fn designer_and_code_are_separated_and_bounded() {
        let f = Form::parse("VERSION 5.00\nBegin VB.UserForm Entry\n Caption = \"Entry\"\n Begin MSForms.TextBox Amount\n Left = 400\n Text = \"42\"\n End\nEnd\nPrivate Sub Save_Click()\nEnd Sub").unwrap();
        assert_eq!(f.controls[0].left, 20.0);
        assert_eq!(f.controls[0].value, "42");
        assert!(f.source.starts_with("Private Sub"));
        assert!(Form::parse("Begin VB.UserForm Entry\n OleObjectBlob = \"Entry.frx\":0000\nEnd").unwrap_err().contains("MS-OFORMS"));
        assert!(Form::parse("Begin VB.UserForm Entry\n Begin MSForms.TextBox A\n Width = NaN\n End\nEnd").is_err());
        assert!(Form::parse(&"x".repeat(MAX_SOURCE + 1)).is_err());
    }
}

#[cfg(test)]
mod binary_tests {
    use super::*;
    fn sample() -> Value {
        json!({"name":"Entry","caption":"Native","width":300,"height":240,"controls":[{"name":"Category","kind":"ComboBox","caption":"","value":"Retail","left":10,"top":20,"width":140,"height":24,"enabled":true,"visible":true,"column_count":2,"bound_column":1,"text_column":2,"column_widths":"0;100"}]})
    }
    #[test]
    fn binary_tree_rejects_noncontainers_cycles_forward_links_and_invalid_pages() {
        let text = "Begin VB.UserForm Entry\n Begin MSForms.Frame Group\n  Begin MSForms.TextBox Amount\n  End\n End\n Begin MSForms.MultiPage Tabs\n  Begin MSForms.Page First\n  End\n End\nEnd";
        let form = Form::parse(text).unwrap();
        let valid = serde_json::to_value(form).unwrap();
        assert!(Form::from_binary(&valid).is_ok());
        for (index, key, value) in [
            (1, "parent", json!("Amount")),
            (0, "parent", json!("Group")),
            (0, "parent", json!("Tabs")),
            (3, "parent", Value::Null),
            (3, "kind", json!("TextBox")),
            (2, "value", json!(8)),
            (1, "parent", json!(7)),
            (0, "kind", json!("Label")),
        ] {
            let mut bad = valid.clone();
            bad["controls"][index][key] = value;
            assert!(Form::from_binary(&bad).is_err(), "{index} {key}");
        }
    }
    #[test]
    fn decoder_wire_data_is_validated_before_creating_host_state() {
        let valid = sample();
        let form = Form::from_binary(&valid).unwrap();
        assert_eq!(form.controls[0].list.text(), "Retail");
        assert_eq!(form.controls[0].list.column_count, 2);
        assert!(form.source.is_empty());
        for (key, value) in [("name", json!("bad-name")), ("width", json!(-1)), ("height", json!(1e20))] {
            let mut bad = valid.clone();
            bad[key] = value;
            assert!(Form::from_binary(&bad).is_err());
        }
        let mut bad = valid.clone();
        bad["controls"][0]["kind"] = json!("UnknownActiveX");
        assert!(Form::from_binary(&bad).is_err());
        let mut bad = valid.clone();
        bad["controls"][0]["bound_column"] = json!(999);
        assert!(Form::from_binary(&bad).is_err());
        let mut bad = valid.clone();
        bad["controls"] = json!([valid["controls"][0], valid["controls"][0]]);
        assert!(Form::from_binary(&bad).is_err());
    }
}
