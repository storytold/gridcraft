//! Office add-ins (Office.js) as plugins.
//!
//! An Office add-in is a web app described by an XML manifest (`OfficeApp`, the add-in manifest
//! schema published on learn.microsoft.com). Its task pane is a web page that calls the Office
//! JavaScript API (`Office.*`, `Excel.run`). GridCraft reads the manifest into a plugin
//! [`Manifest`](crate::Manifest), so the add-in's ribbon buttons and right-click items are
//! ordinary plugin ones, and its commands open its task pane instead of starting a process.
//! The task pane runs GridCraft's own implementation of the API (never Microsoft's `office.js`),
//! which sends batches of [`Action`]s to the engine (`office.sync`).
//!
//! Only the public manifest schema and API reference are used (clean room).

use std::collections::BTreeMap;

use quick_xml::Reader;
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use crate::{ButtonDecl, ButtonSize, CommandDecl, Manifest, MenuItemDecl, MenuKind, RibbonGroupDecl, RunSpec, UiDecl};

/// The manifest's file name in an add-in folder.
pub const MANIFEST_FILE: &str = "manifest.xml";
const MAX_NODES: usize = 50_000;
const MAX_DEPTH: usize = 64;
/// Longest URL kept from a manifest.
const MAX_URL: usize = 2048;

/// The requirement sets GridCraft's Office.js library (`crates/office-js`) supports, with the
/// highest version of each: an add-in whose `<Requirements>` ask for more is blocked. The
/// library's `isSetSupported` answers from the same table (a test there keeps them equal).
///
/// ExcelApi is reported as 1.4 so add-ins written for it load, but only a subset of its objects
/// exists (docs/officejs.md lists them; the rest answers `NotImplemented`). The common-API sets
/// are complete: AddinCommands 1.1 (ShowTaskpane and ExecuteFunction commands), DocumentEvents 1.1
/// (`DocumentSelectionChanged`), Settings, Selection, TextCoercion and MatrixCoercion.
pub const API_SETS: &[(&str, (u64, u64))] = &[
    ("ExcelApi", (1, 4)),
    ("AddinCommands", (1, 1)),
    ("DocumentEvents", (1, 1)),
    ("Settings", (1, 1)),
    ("Selection", (1, 1)),
    ("TextCoercion", (1, 1)),
    ("MatrixCoercion", (1, 1)),
];

/// The Common API methods the library implements (`<Requirements><Methods>`).
pub const API_METHODS: &[&str] = &[
    "Document.getSelectedDataAsync",
    "Document.setSelectedDataAsync",
    "Document.addHandlerAsync",
    "Document.removeHandlerAsync",
    "Settings.get",
    "Settings.set",
    "Settings.remove",
    "Settings.saveAsync",
];

/// Most requirement sets and methods kept from a manifest.
const MAX_REQUIREMENTS: usize = 200;

/// What an Office add-in may do with the document (`<Permissions>`), weakest first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Permission {
    /// Settings and the selection's type only.
    #[default]
    Restricted,
    ReadDocument,
    ReadAllDocument,
    WriteDocument,
    ReadWriteDocument,
}

impl Permission {
    /// The manifest's `<Permissions>` value; `None` for anything the schema doesn't define, so a
    /// typo is refused rather than silently loading with fewer rights.
    fn parse(s: &str) -> Option<Permission> {
        match s.trim() {
            "Restricted" => Some(Permission::Restricted),
            "ReadDocument" => Some(Permission::ReadDocument),
            "ReadAllDocument" => Some(Permission::ReadAllDocument),
            "WriteDocument" => Some(Permission::WriteDocument),
            "ReadWriteDocument" => Some(Permission::ReadWriteDocument),
            _ => None,
        }
    }
    /// May read cell values, formulas and formats.
    pub fn reads(self) -> bool {
        matches!(self, Permission::ReadDocument | Permission::ReadAllDocument | Permission::ReadWriteDocument)
    }
    /// May change the workbook.
    pub fn writes(self) -> bool {
        matches!(self, Permission::WriteDocument | Permission::ReadWriteDocument)
    }
}

/// What one of the add-in's commands does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum OfficeCommand {
    /// Opens a task pane on this page.
    ShowTaskpane {
        url: String,
        /// Buttons naming the same task pane share one pane.
        #[serde(default)]
        taskpane_id: Option<String>,
    },
    /// Calls a function of the add-in's function file (a page without a pane).
    ExecuteFunction {
        function: String,
        url: String,
        /// The control's id in the manifest (`<Control id="…">`): the function's `event.source.id`.
        #[serde(default)]
        control: String,
    },
}

/// What GridCraft keeps of an add-in manifest beyond the plugin manifest.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeInfo {
    /// The manifest's `<Id>` (a GUID).
    pub office_id: String,
    pub permissions: Permission,
    /// The default task pane (`<DefaultSettings><SourceLocation>`).
    pub source_location: String,
    /// The manifest's `<AppDomains>` (retained metadata; pane navigation stays on its own origin).
    pub app_domains: Vec<String>,
    /// Requirement sets it asks for: (name, minimum version; `DefaultMinVersion`, else 1.1, when
    /// the set has no `MinVersion`).
    pub requirements: Vec<(String, String)>,
    /// Common API methods it asks for (`<Methods><Method Name="Document.getSelectedDataAsync"/>`).
    #[serde(default)]
    pub methods: Vec<String>,
    pub icon_url: String,
    /// The plugin command id → what it does.
    pub commands: BTreeMap<String, OfficeCommand>,
}

// ---------------------------------------------------------------- a small XML tree

#[derive(Debug, Default)]
struct Node {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<Node>,
    text: String,
}

impl Node {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
    fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }
    fn children<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }
    /// `<X DefaultValue="…"/>` or `<X>…</X>`.
    fn value(&self) -> String {
        self.attr("DefaultValue").map(str::to_string).unwrap_or_else(|| self.text.trim().to_string())
    }
    fn child_value(&self, name: &str) -> String {
        self.child(name).map(Node::value).unwrap_or_default()
    }
    /// `xsi:type`, without a prefix.
    fn xsi_type(&self) -> &str {
        let t = self.attr("type").unwrap_or("");
        t.rsplit(':').next().unwrap_or(t)
    }
}

fn local(name: &str) -> String {
    name.rsplit(':').next().unwrap_or(name).to_string()
}

fn parse_xml(text: &str) -> Result<Node, String> {
    let mut reader = Reader::from_str(text);
    let mut stack: Vec<Node> = vec![Node::default()];
    let mut count = 0usize;
    loop {
        let event = reader.read_event().map_err(|e| format!("{MANIFEST_FILE}: {e}"))?;
        if matches!(event, Event::Start(_) | Event::Empty(_)) {
            count += 1;
            if count > MAX_NODES {
                return Err(format!("{MANIFEST_FILE}: too many elements"));
            }
        }
        match event {
            Event::Start(e) => {
                if stack.len() > MAX_DEPTH {
                    return Err(format!("{MANIFEST_FILE}: nested too deeply"));
                }
                stack.push(element(&e));
            }
            Event::Empty(e) => {
                let node = element(&e);
                if let Some(top) = stack.last_mut() {
                    top.children.push(node);
                }
            }
            Event::End(_) => {
                let Some(node) = stack.pop() else { break };
                match stack.last_mut() {
                    Some(parent) => parent.children.push(node),
                    None => return Err(format!("{MANIFEST_FILE}: unbalanced elements")),
                }
            }
            Event::Text(t) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(t.as_ref());
                }
            }
            Event::GeneralRef(r) => {
                // `&amp;` and friends inside text, plus numeric character references.
                if let Some(top) = stack.last_mut() {
                    let refname = r.as_ref();
                    let decoded: String = match refname {
                        "amp" => "&".into(),
                        "lt" => "<".into(),
                        "gt" => ">".into(),
                        "quot" => "\"".into(),
                        "apos" => "'".into(),
                        s if s.starts_with('#') => {
                            let body = &s[1..];
                            let code = if let Some(hex) = body.strip_prefix('x').or_else(|| body.strip_prefix('X')) {
                                u32::from_str_radix(hex, 16).ok()
                            } else {
                                body.parse::<u32>().ok()
                            };
                            match code.and_then(char::from_u32) {
                                Some(c) => c.to_string(),
                                None => return Err(format!("{MANIFEST_FILE}: invalid character reference &{refname};")),
                            }
                        }
                        s => return Err(format!("{MANIFEST_FILE}: unknown entity &{s};")),
                    };
                    top.text.push_str(&decoded);
                }
            }
            Event::CData(c) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(c.as_ref());
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let root = stack.pop().ok_or_else(|| format!("{MANIFEST_FILE}: empty"))?;
    if !stack.is_empty() {
        return Err(format!("{MANIFEST_FILE}: unclosed elements"));
    }
    if root.children.len() != 1 {
        return Err(format!("{MANIFEST_FILE}: expected one root element"));
    }
    root.children
        .into_iter()
        .find(|n| n.name == "OfficeApp")
        .ok_or_else(|| format!("{MANIFEST_FILE}: not an Office add-in manifest (no <OfficeApp>)"))
}

fn element(e: &quick_xml::events::BytesStart) -> Node {
    let attrs = e
        .attributes()
        .filter_map(|a| a.ok())
        .map(|a| (local(a.key.as_ref()), a.normalized_value(quick_xml::XmlVersion::Explicit1_0).map(|v| v.to_string()).unwrap_or_default()))
        .collect();
    Node { name: local(e.name().as_ref()), attrs, ..Default::default() }
}

// ---------------------------------------------------------------- the manifest

/// The app (plugin host id) an Office host name is: `Workbook` is Excel's, `Document` Word's.
fn app_of_host(host: &str) -> Option<&'static str> {
    match host {
        "Workbook" => Some("gridcraft"),
        "Document" => Some("wordcraft"),
        _ => None,
    }
}

/// GridCraft's tab for an Office tab id (`<OfficeTab id="TabData">`).
fn tab_of(office_tab: &str) -> String {
    match office_tab {
        "TabHome" => "Home",
        "TabInsert" => "Insert",
        "TabDraw" => "Draw",
        "TabPageLayoutExcel" => "Page Layout",
        "TabFormulas" => "Formulas",
        "TabData" => "Data",
        "TabReview" => "Review",
        "TabView" => "View",
        "TabDeveloper" | "TabAutomate" => "Automate",
        _ => "Add-ins",
    }
    .to_string()
}

fn https_url(s: &str) -> Option<String> {
    let s = s.trim();
    if s.len() > MAX_URL || s.contains(char::is_whitespace) {
        return None;
    }
    crate::office::https_origin(s).map(|_| s.to_string())
}

/// The manifest schema's `<Id>`: a GUID in 8-4-4-4-12 form (case-insensitive).
fn guid(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// The manifest schema's `<Version>`: two to four dot-separated numbers.
fn version(s: &str) -> bool {
    let parts: Vec<&str> = s.trim().split('.').collect();
    (2..=4).contains(&parts.len()) && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// A command id made from a control id: letters, digits, `.`, `-`, `_`.
fn command_id(control: &str, taken: &BTreeMap<String, OfficeCommand>) -> String {
    let mut id: String = control.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }).take(100).collect();
    if !id.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) {
        id.insert(0, 'c');
    }
    let base = id.clone();
    let mut n = 2;
    while taken.contains_key(&id) || id == "taskpane" {
        id = format!("{base}_{n}");
        n += 1;
    }
    id
}

/// Short labels are at most 64 characters (a plugin label's limit).
fn label(s: &str) -> String {
    let s = s.trim();
    let s: String = s.chars().take(64).collect();
    if s.is_empty() { "Add-in".into() } else { s }
}

/// The `resid` lookups of `<Resources>`: images, URLs, short and long strings.
struct Resources(BTreeMap<String, String>);

impl Resources {
    fn read(overrides: &Node) -> Resources {
        let mut map = BTreeMap::new();
        if let Some(res) = overrides.child("Resources") {
            for group in &res.children {
                for item in &group.children {
                    if let Some(id) = item.attr("id") {
                        map.insert(id.to_string(), item.value());
                    }
                }
            }
        }
        Resources(map)
    }
    fn get(&self, node: Option<&Node>) -> String {
        node.and_then(|n| n.attr("resid")).and_then(|id| self.0.get(id)).cloned().unwrap_or_default()
    }
    fn has(&self, id: &str) -> bool {
        self.0.contains_key(id)
    }
}

/// Reads an Office add-in manifest (XML) into a plugin manifest for `host` (`gridcraft`).
pub fn parse_manifest(text: &str, host: &str) -> Result<Manifest, String> {
    let app = parse_xml(text)?;
    let office_id = app.child_value("Id");
    if !guid(&office_id) {
        return Err(format!("{MANIFEST_FILE}: <Id> must be a GUID in 8-4-4-4-12 form"));
    }
    let version_text = app.child_value("Version");
    if !version(&version_text) {
        return Err(format!("{MANIFEST_FILE}: <Version> must be two to four dot-separated numbers"));
    }
    let name = label(&app.child_value("DisplayName"));
    let hosts: Vec<String> =
        app.child("Hosts").map(|h| h.children("Host").filter_map(|n| n.attr("Name")).map(str::to_string).collect()).unwrap_or_default();
    if hosts.is_empty() {
        return Err(format!("{MANIFEST_FILE}: {name} names no <Host> (an add-in is for Workbook or Document)"));
    }
    let apps: Vec<String> = hosts.iter().filter_map(|h| app_of_host(h)).map(str::to_string).collect();
    if !apps.iter().any(|a| a == host) {
        return Err(format!("{MANIFEST_FILE}: {name} is an add-in for {}, not this app", hosts.join(", ")));
    }
    let permissions_text = app.child_value("Permissions");
    let Some(permissions) = Permission::parse(&permissions_text) else {
        return Err(format!("{MANIFEST_FILE}: <Permissions> must be Restricted, ReadDocument, ReadAllDocument, WriteDocument or ReadWriteDocument"));
    };
    let raw_source = app.child("DefaultSettings").map(|d| d.child_value("SourceLocation")).unwrap_or_default();
    let source_location = if raw_source.trim().is_empty() {
        String::new()
    } else {
        https_url(&raw_source).ok_or_else(|| format!("{MANIFEST_FILE}: <SourceLocation> must be an https:// URL"))?
    };
    let mut app_domains = Vec::new();
    if let Some(domains) = app.child("AppDomains") {
        for node in domains.children("AppDomain").take(100) {
            let value = node.value();
            if value.trim().is_empty() {
                return Err(format!("{MANIFEST_FILE}: <AppDomain> must be an https:// URL"));
            }
            let url = https_url(&value).ok_or_else(|| format!("{MANIFEST_FILE}: <AppDomain> {value:?} must be an https:// URL"))?;
            app_domains.push(url);
        }
    }
    let mut office = OfficeInfo {
        office_id: office_id.to_ascii_lowercase(),
        permissions,
        source_location: source_location.clone(),
        app_domains,
        requirements: app
            .child("Requirements")
            .and_then(|r| r.child("Sets"))
            .map(|s| {
                if s.children("Set").count() > MAX_REQUIREMENTS {
                    return Err(format!("{MANIFEST_FILE}: at most {MAX_REQUIREMENTS} requirement sets"));
                }
                let default = s.attr("DefaultMinVersion").unwrap_or("1.1").to_string();
                s.children("Set")
                    .map(|n| {
                        let name = n.attr("Name").unwrap_or("").trim();
                        if name.is_empty() || name.len() > 128 {
                            return Err(format!("{MANIFEST_FILE}: a requirement set needs a Name of at most 128 characters"));
                        }
                        Ok((name.to_string(), n.attr("MinVersion").unwrap_or(&default).trim().to_string()))
                    })
                    .collect::<Result<Vec<_>, String>>()
            })
            .transpose()?
            .unwrap_or_default(),
        methods: app
            .child("Requirements")
            .and_then(|r| r.child("Methods"))
            .map(|m| {
                if m.children("Method").count() > MAX_REQUIREMENTS {
                    return Err(format!("{MANIFEST_FILE}: at most {MAX_REQUIREMENTS} requirement methods"));
                }
                m.children("Method")
                    .map(|n| {
                        let name = n.attr("Name").unwrap_or("").trim();
                        if name.is_empty() || name.len() > 128 {
                            return Err(format!("{MANIFEST_FILE}: a requirement method needs a Name of at most 128 characters"));
                        }
                        Ok(name.to_string())
                    })
                    .collect::<Result<Vec<_>, String>>()
            })
            .transpose()?
            .unwrap_or_default(),
        icon_url: https_url(&app.child_value("IconUrl")).unwrap_or_default(),
        commands: BTreeMap::new(),
    };
    let mut commands = Vec::new();
    if !source_location.is_empty() {
        office.commands.insert("taskpane".into(), OfficeCommand::ShowTaskpane { url: source_location.clone(), taskpane_id: None });
        commands.push(CommandDecl {
            id: "taskpane".into(),
            label: format!("Show {name}"),
            description: app.child_value("Description"),
            params: String::new(),
        });
    }
    let mut ui = UiDecl::default();
    // Add-in commands: <VersionOverrides><Hosts><Host xsi:type="Workbook"><DesktopFormFactor>.
    if let Some(vo) = app.child("VersionOverrides") {
        if !matches!(vo.xsi_type(), "VersionOverridesV1_0" | "VersionOverridesV1_1") {
            return Err(format!("{MANIFEST_FILE}: <VersionOverrides> must be xsi:type=\"VersionOverridesV1_0\" or \"VersionOverridesV1_1\""));
        }
    }
    if let Some(vo) = app.child("VersionOverrides").filter(|vo| override_requirements_supported(vo)) {
        if !matches!(vo.xsi_type(), "VersionOverridesV1_0" | "VersionOverridesV1_1") {
            return Err(format!("{MANIFEST_FILE}: <VersionOverrides> must be xsi:type=\"VersionOverridesV1_0\" or \"VersionOverridesV1_1\""));
        }
        let res = Resources::read(vo);
        let form = vo
            .child("Hosts")
            .into_iter()
            .flat_map(|h| h.children("Host"))
            .find(|h| app_of_host(h.xsi_type()) == Some(host))
            .and_then(|h| h.child("DesktopFormFactor"));
        if let Some(form) = form {
            let function_file = https_url(&res.get(form.child("FunctionFile"))).unwrap_or_default();
            for point in form.children("ExtensionPoint") {
                let kind = point.xsi_type();
                for container in point.children.iter().filter(|c| matches!(c.name.as_str(), "OfficeTab" | "CustomTab" | "OfficeMenu")) {
                    let tab = match container.name.as_str() {
                        "OfficeTab" => tab_of(container.attr("id").unwrap_or("")),
                        _ => label(&res.get(container.child("Label"))),
                    };
                    for group in container.children("Group") {
                        let group_label = label(&res.get(group.child("Label")));
                        let buttons = controls(group, &res, &function_file, &mut office.commands, &mut commands)?;
                        if !buttons.is_empty() && kind == "PrimaryCommandSurface" {
                            ui.ribbon.push(RibbonGroupDecl { tab: tab.clone(), group: group_label, buttons });
                        }
                    }
                    if kind == "ContextMenu" && container.name == "OfficeMenu" {
                        let menu = match container.attr("id") {
                            Some("ContextMenuCell") => Some(MenuKind::Cell),
                            _ => None,
                        };
                        for b in controls(container, &res, &function_file, &mut office.commands, &mut commands)? {
                            if let Some(menu) = menu {
                                ui.menus.push(MenuItemDecl { menu, command: b.command, label: b.label, params: Json::Null });
                            }
                        }
                    }
                }
            }
        }
    }
    if office.commands.is_empty() {
        return Err(format!("{MANIFEST_FILE}: {name} has no task pane (no <SourceLocation> or add-in commands with an https:// page)"));
    }
    let manifest = json!({
        "id": format!("office.{}", office.office_id),
        "name": name,
        "version": app.child_value("Version"),
        "description": app.child_value("Description").chars().take(2000).collect::<String>(),
        "author": app.child_value("ProviderName").chars().take(200).collect::<String>(),
        "homepage": https_url(&app.child_value("SupportUrl")).unwrap_or_default(),
        "apps": apps,
        "run": RunSpec::default(),
        "commands": commands,
        "ui": ui,
    });
    let mut m = Manifest::parse_with(&manifest.to_string(), true)?;
    m.office = Some(office);
    Ok(m)
}

/// The buttons in a group or menu (`<Control xsi:type="Button">`, and the items of a
/// `<Control xsi:type="Menu">`), registering their commands.
fn override_requirements_supported(vo: &Node) -> bool {
    let Some(sets) = vo.child("Requirements").and_then(|r| r.child("Sets")) else { return true };
    let default = sets.attr("DefaultMinVersion").unwrap_or("1.1");
    sets.children("Set").all(|s| {
        let name = s.attr("Name").unwrap_or("").trim();
        let min = s.attr("MinVersion").unwrap_or(default).trim();
        let supported = |major: u64, minor: u64| {
            let mut parts = min.split('.');
            let a = parts.next().and_then(|p| p.parse::<u64>().ok()).unwrap_or(1);
            let b = parts.next().and_then(|p| p.parse::<u64>().ok()).unwrap_or(0);
            (a, b) <= (major, minor)
        };
        match name {
            "ExcelApi" => supported(1, 4),
            "AddinCommands" => supported(1, 1),
            "DocumentEvents" => supported(1, 1),
            "Settings" | "Selection" | "TextCoercion" | "MatrixCoercion" => supported(1, 1),
            _ => false,
        }
    })
}

fn controls(
    parent: &Node,
    res: &Resources,
    function_file: &str,
    office: &mut BTreeMap<String, OfficeCommand>,
    commands: &mut Vec<CommandDecl>,
) -> Result<Vec<ButtonDecl>, String> {
    let mut out = Vec::new();
    let mut items: Vec<&Node> = Vec::new();
    for c in parent.children("Control") {
        if c.xsi_type() == "Menu" {
            items.extend(c.child("Items").into_iter().flat_map(|i| i.children("Item")));
        } else {
            items.push(c);
        }
    }
    for c in items.into_iter().take(200) {
        let Some(action) = c.child("Action") else { continue };
        let what = match action.xsi_type() {
            "ShowTaskpane" => {
                let location = action.child("SourceLocation");
                let resid = location.and_then(|n| n.attr("resid")).unwrap_or("");
                if resid.is_empty() {
                    return Err(format!("{MANIFEST_FILE}: a ShowTaskpane action needs <SourceLocation resid>"));
                }
                if !res.has(resid) {
                    return Err(format!("{MANIFEST_FILE}: SourceLocation resid {resid:?} is not defined in <Resources>"));
                }
                match https_url(&res.get(location)) {
                    Some(url) => {
                        OfficeCommand::ShowTaskpane { url, taskpane_id: action.child("TaskpaneId").map(Node::value).filter(|v| !v.is_empty()) }
                    }
                    // A page that isn't https can't be loaded by the pane; the control is dropped
                    // (the manifest is otherwise usable).
                    None => continue,
                }
            }
            "ExecuteFunction" => {
                if function_file.is_empty() {
                    return Err(format!("{MANIFEST_FILE}: an ExecuteFunction action needs a <FunctionFile resid> with an https:// URL"));
                }
                let function = action.child_value("FunctionName");
                if function.is_empty() {
                    return Err(format!("{MANIFEST_FILE}: an ExecuteFunction action needs <FunctionName>"));
                }
                let control = c.attr("id").unwrap_or_default().chars().take(200).collect();
                OfficeCommand::ExecuteFunction { function, url: function_file.to_string(), control }
            }
            _ => continue,
        };
        let id = command_id(c.attr("id").unwrap_or("command"), office);
        let text = label(&res.get(c.child("Label")));
        let tip = c.child("Supertip").map(|s| res.get(s.child("Description"))).unwrap_or_default();
        office.insert(id.clone(), what);
        commands.push(CommandDecl { id: id.clone(), label: text.clone(), description: tip.clone(), params: String::new() });
        out.push(ButtonDecl {
            command: id,
            label: Some(text),
            tooltip: (!tip.is_empty()).then_some(tip),
            icon: Some("script".into()),
            size: ButtonSize::Large,
            params: Json::Null,
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------- the bridge's messages

/// One step from the root object (the workbook, or `Office.context.document`) to another
/// object: a property (`{"p": "worksheets"}`) or a method returning an object
/// (`{"m": "getItem", "a": ["Sheet1"]}`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Step {
    Prop {
        p: String,
    },
    Method {
        m: String,
        #[serde(default)]
        a: Vec<Json>,
    },
}

/// What the task pane asks of the workbook in one `context.sync()`, in order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "op")]
pub enum Action {
    /// Read properties of an object (`range.load("values,address")`).
    Load {
        path: Vec<Step>,
        #[serde(default)]
        props: Vec<String>,
    },
    /// Set a property (`range.values = …`, `range.format.font.bold = true`).
    Set { path: Vec<Step>, prop: String, value: Json },
    /// Call a method for its effect (`range.clear()`, `worksheet.activate()`), or one whose
    /// result comes back (`range.getCell(0, 0)` is a step instead).
    Call {
        path: Vec<Step>,
        method: String,
        #[serde(default)]
        args: Vec<Json>,
    },
}

/// Most actions one sync may carry.
pub const MAX_ACTIONS: usize = 10_000;

/// The origin (`https://host[:port]`) of an `https://` URL, or `None` when it has none.
pub fn https_origin(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.is_empty()
        || authority.starts_with(':')
        || authority.contains(char::is_whitespace)
        || authority.contains('@')
    {
        return None;
    }
    let mut authority = authority.to_string();
    if let Some(bracketed) = authority.strip_prefix('[') {
        let (inside, after) = bracketed.split_once(']')?;
        if inside.parse::<std::net::Ipv6Addr>().is_err() {
            return None;
        }
        if let Some(port) = after.strip_prefix(':') {
            if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) || port.parse::<u16>().is_err() {
                return None;
            }
            if port == "443" {
                authority = format!("[{inside}]");
            }
        } else if !after.is_empty() {
            return None;
        }
    } else {
        let (host, port) = if let Some((host, port)) = authority.rsplit_once(':') {
            if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) || port.parse::<u16>().is_err() {
                return None;
            }
            (host, if port == "443" { None } else { Some(port) })
        } else {
            (authority.as_str(), None)
        };
        if host.is_empty()
            || host.split('.').any(|label| label.is_empty())
            || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
        {
            return None;
        }
        let norm = match port {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        };
        authority = norm;
    }
    Some(format!("https://{}", authority.to_ascii_lowercase()))
}

#[cfg(test)]
mod origin_tests {
    #[test]
    fn https_origin_accepts_bracketed_ipv6_and_rejects_bad_ports() {
        assert_eq!(super::https_origin("https://[::1]/pane.html").as_deref(), Some("https://[::1]"));
        assert_eq!(super::https_origin("https://[::1]:443/pane.html").as_deref(), Some("https://[::1]"));
        assert_eq!(super::https_origin("https://[::1]:8443/pane.html").as_deref(), Some("https://[::1]:8443"));
        assert!(super::https_origin("https://[::1]:bad/").is_none());
        assert!(super::https_origin("https://[::1/").is_none());
        assert!(super::https_origin("https://[not-ipv6]/").is_none());
    }

    #[test]
    fn https_origin_requires_a_valid_host() {
        assert_eq!(super::https_origin("https://Example.COM:443/a").as_deref(), Some("https://example.com"));
        assert_eq!(super::https_origin("https://example.com:8443/a").as_deref(), Some("https://example.com:8443"));
        assert!(super::https_origin("https://@/pane.html").is_none(), "an authority without a host is rejected");
        assert!(super::https_origin("https://user@example.com/").is_none());
        assert!(super::https_origin("https://./").is_none());
        assert!(super::https_origin("https://a..b/").is_none());
        assert!(super::https_origin("https://a b/").is_none());
        assert!(super::https_origin("https://:443/").is_none());
    }
}
