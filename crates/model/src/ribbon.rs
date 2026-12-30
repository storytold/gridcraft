//! The workbook's own ribbon: tabs, groups and buttons that run the workbook's macros (Excel's
//! ribbon customisation part, `customUI/customUI14.xml`). Buttons the user adds from the
//! Developer tab live here and travel with the file; Excel shows them too.
//!
//! Only ribbons made of tabs, groups and macro buttons are modelled. Richer customisations
//! (pictures, menus, callbacks other than a button's `onAction`) stay in the file unchanged
//! ([`crate::Preserved`]); their buttons still show and run, read-only.

use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Most tabs, groups per tab and buttons per group a workbook ribbon may hold.
pub const MAX_RIBBON_ITEMS: usize = 256;

/// A workbook's ribbon: its tabs, groups and buttons.
///
/// The tabs are shared: a copy of a ribbon (every undo step copies the workbook) shares them
/// until one of the copies changes them, so a workbook with a big ribbon doesn't keep a copy of
/// it per undo step.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ribbon(Arc<RibbonTabs>);

/// The tabs of a [`Ribbon`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RibbonTabs {
    pub tabs: Vec<RibbonTab>,
}

impl Deref for Ribbon {
    type Target = RibbonTabs;

    fn deref(&self) -> &RibbonTabs {
        &self.0
    }
}

impl DerefMut for Ribbon {
    fn deref_mut(&mut self) -> &mut RibbonTabs {
        Arc::make_mut(&mut self.0)
    }
}

impl Serialize for Ribbon {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(s)
    }
}

impl<'de> Deserialize<'de> for Ribbon {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Ribbon, D::Error> {
        RibbonTabs::deserialize(d).map(|tabs| Ribbon(Arc::new(tabs)))
    }
}

/// A tab: one of the built-in tabs (`idMso`, `TabHome`) gaining groups, or a tab of its own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RibbonTab {
    /// The control id of a custom tab (`id`); empty for a built-in tab.
    #[serde(default)]
    pub id: String,
    /// The built-in tab (`idMso`, `TabHome`, `TabDeveloper`), when this is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builtin: Option<String>,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub groups: Vec<RibbonGroup>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RibbonGroup {
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub buttons: Vec<RibbonButton>,
}

/// A button that runs a macro: `on_action` is the macro's name (`Module1.Hello`), which Excel
/// calls with the button (`Sub Hello(control As IRibbonControl)`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RibbonButton {
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub on_action: String,
    /// A built-in picture by name (`imageMso`): GridCraft draws its own icon for the names it
    /// knows; the name is kept for Excel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default)]
    pub large: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screentip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supertip: Option<String>,
    /// Free text handed to the macro (`control.Tag`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// The macro add-in this button's macro belongs to, when it was picked from one. Excel's
    /// RibbonX has no field for it; GridCraft uses it to run the same add-in's macro.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
}

impl Ribbon {
    /// A ribbon with these tabs.
    pub fn from_tabs(tabs: Vec<RibbonTab>) -> Ribbon {
        Ribbon(Arc::new(RibbonTabs { tabs }))
    }

    /// Whether this ribbon and another share their tabs: a copy of a ribbon does, until one of
    /// the copies changes them.
    pub fn shares(&self, other: &Ribbon) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    /// A stored tab is a ribbon even when it has no buttons yet: persistence must keep its part.
    pub fn has_tabs(&self) -> bool {
        !self.tabs.is_empty()
    }

    /// Every control id in use (tabs, groups, buttons).
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.tabs.iter().flat_map(|t| {
            std::iter::once(t.id.as_str())
                .chain(t.groups.iter().flat_map(|g| std::iter::once(g.id.as_str()).chain(g.buttons.iter().map(|b| b.id.as_str()))))
        })
    }

    /// A control id not in use yet: `prefix1`, `prefix2`…
    pub fn fresh_id(&self, prefix: &str) -> String {
        let used: std::collections::HashSet<&str> = self.ids().collect();
        let mut n = 1usize;
        loop {
            let id = format!("{prefix}{n}");
            if !used.contains(id.as_str()) {
                return id;
            }
            n = n.saturating_add(1);
        }
    }

    pub fn button(&self, id: &str) -> Option<&RibbonButton> {
        self.tabs.iter().flat_map(|t| &t.groups).flat_map(|g| &g.buttons).find(|b| b.id == id)
    }

    /// Removes the button `id`, and its group and tab when they are left empty. Whether it was there.
    pub fn remove_button(&mut self, id: &str) -> bool {
        let mut found = false;
        let mut empty_tabs = Vec::new();
        for (ti, t) in self.tabs.iter_mut().enumerate() {
            let tab_had_groups = !t.groups.is_empty();
            let mut empty_groups = Vec::new();
            for (gi, g) in t.groups.iter_mut().enumerate() {
                let before = g.buttons.len();
                g.buttons.retain(|b| b.id != id);
                if g.buttons.len() != before {
                    found = true;
                    if g.buttons.is_empty() {
                        empty_groups.push(gi);
                    }
                }
            }
            for gi in empty_groups.into_iter().rev() {
                t.groups.remove(gi);
            }
            // Remove a tab only when this removal emptied it; an unrelated empty tab stays.
            if tab_had_groups && t.groups.is_empty() {
                empty_tabs.push(ti);
            }
        }
        for ti in empty_tabs.into_iter().rev() {
            self.tabs.remove(ti);
        }
        found
    }
}

/// The ribbon tab names GridCraft shows for Excel's built-in tab ids (`TabHome` → Home).
pub const BUILTIN_TABS: &[(&str, &str)] = &[
    ("TabHome", "Home"),
    ("TabInsert", "Insert"),
    ("TabPageLayoutExcel", "Page Layout"),
    ("TabFormulas", "Formulas"),
    ("TabData", "Data"),
    ("TabReview", "Review"),
    ("TabView", "View"),
    ("TabDeveloper", "Developer"),
];

/// The tab GridCraft shows a built-in tab id as (`TabData` → Data).
pub fn builtin_tab_name(id_mso: &str) -> Option<&'static str> {
    BUILTIN_TABS.iter().find(|(k, _)| k.eq_ignore_ascii_case(id_mso)).map(|(_, v)| *v)
}

/// The built-in tab id of a GridCraft tab name (Data → `TabData`).
pub fn builtin_tab_id(name: &str) -> Option<&'static str> {
    BUILTIN_TABS.iter().find(|(_, v)| v.eq_ignore_ascii_case(name)).map(|(k, _)| *k)
}
