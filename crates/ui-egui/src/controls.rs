//! Craft controls for GridCraft's dense inspector rows, menus and floating panels.
//! GridCraft supplies the bounds, theme and session actions. Craft renders each
//! control and handles keyboard, pointer and accessibility input.
pub(crate) mod palette;
use craft_ui::buttons::{ActiveLook, Button, ToggleButton};

use craft_ui::choice::{Checkbox, Radio, RadioGroup};
use craft_ui::contract::{Bind, Props, Show, ShowContainer};
use craft_ui::display::{Divider, Elide, Text};
use craft_ui::fonts::FontRef;

use craft_ui::primitives::DocRun;
use egui::{Color32, Response, TextStyle, TextWrapMode, Ui, Vec2, Widget, WidgetText};
pub trait EditorUi {
    fn check(&mut self, on: &mut bool, text: impl Into<WidgetText>) -> Response {
        self.check_enabled(true, on, text)
    }
    fn check_enabled(&mut self, enabled: bool, on: &mut bool, text: impl Into<WidgetText>) -> Response;
    /// Each set is one tab stop. The framework owns movement between its members.
    fn options<V: craft_behavior::Value, const N: usize>(&mut self, label: &str, current: &mut V, entries: [(V, &str); N]) -> bool {
        let before = current.clone();
        self.options_activated(label, current, entries);
        before != *current
    }
    /// Reports a committed choice even when the current option was chosen again.
    fn options_activated<V: craft_behavior::Value, const N: usize>(&mut self, label: &str, current: &mut V, entries: [(V, &str); N]) -> bool;
    fn link_action(&mut self, text: impl Into<WidgetText>) -> Response;
    fn caption(&mut self, text: impl Into<WidgetText>) -> Response;
    fn action(&mut self, text: impl Into<WidgetText>) -> Response;
    fn compact_action(&mut self, text: impl Into<WidgetText>) -> Response;
    fn choice(&mut self, selected: bool, text: impl Into<WidgetText>) -> Response;
    fn choose<V: PartialEq>(&mut self, current: &mut V, value: V, text: impl Into<WidgetText>) -> Response;
    fn rule(&mut self) -> Response;
    fn web_link(&mut self, text: impl Into<WidgetText>, url: impl Into<String>) -> Response;
}
impl EditorUi for Ui {
    fn check_enabled(&mut self, enabled: bool, on: &mut bool, text: impl Into<WidgetText>) -> Response {
        let was = *on;
        let label = text.into().text().to_owned();
        let height = self.spacing().interact_size.y;
        let side = self.spacing().icon_width;
        let check = Checkbox::new(Bind::bound(on)).enabled(enabled);
        let mut response = if label.is_empty() {
            let (id, rect) = self.allocate_space(egui::vec2(side, height));
            check.id(id).show_at(self, rect).response
        } else {
            // A Craft label has its own layout. Bound it to the text instead of
            // letting it consume the rest of the inspector or the footer.
            let text = self.painter().layout_no_wrap(label.clone(), TextStyle::Body.resolve(self.style()), self.visuals().text_color());
            // The square and the label are separate components. Leave their
            // inter-item gap even if the host icon gap is smaller. Otherwise the
            // last letter wraps and the footer grows a scroll bar.
            let width = side + self.spacing().icon_spacing.max(self.spacing().item_spacing.x).max(6.0) + text.size().x.ceil();
            let outer = self.allocate_ui_with_layout(egui::vec2(width, height), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_min_height(height);
                check.label(label).show(ui).response
            });
            let mut response = outer.inner;
            response.rect = outer.response.rect;
            response.interact_rect = response.rect.intersect(self.clip_rect());
            use craft_ui::runtime::memory::sub;
            let caption = sub(sub(response.id, "field"), "label");
            self.ctx().accesskit_node_builder(caption, |node| node.clear_label());
            response
        };
        if was != *on {
            response.mark_changed();
        }
        response
    }
    fn options_activated<V: craft_behavior::Value, const N: usize>(&mut self, label: &str, current: &mut V, entries: [(V, &str); N]) -> bool {
        // A radio group starts a vertical body by default. Retain the host's
        // row direction and wrapping so a labelled field can sit beside it.
        let layout = *self.layout();
        let group = RadioGroup::new(label.to_owned(), Bind::bound(current)).show(self, |ui, _| {
            ui.with_layout(layout, |ui| {
                for (value, name) in &entries {
                    Radio::new(value.clone()).label((*name).to_owned()).show(ui);
                }
            });
        });
        group.output.events.committed().is_some()
    }
    fn link_action(&mut self, text: impl Into<WidgetText>) -> Response {
        craft_ui::buttons::Link::new(text.into().text().to_owned()).show(self).response
    }

    fn caption(&mut self, text: impl Into<WidgetText>) -> Response {
        caption(self, text.into(), self.wrap_mode())
    }

    fn action(&mut self, text: impl Into<WidgetText>) -> Response {
        self.add(Action::new(text))
    }

    fn compact_action(&mut self, text: impl Into<WidgetText>) -> Response {
        self.add(Action::new(text).small())
    }

    fn choice(&mut self, selected: bool, text: impl Into<WidgetText>) -> Response {
        self.add(Action::choice(selected, text))
    }

    fn choose<V: PartialEq>(&mut self, current: &mut V, value: V, text: impl Into<WidgetText>) -> Response {
        let mut response = self.choice(*current == value, text);
        if response.clicked() && *current != value {
            *current = value;
            response.mark_changed();
        }
        response
    }

    fn web_link(&mut self, text: impl Into<WidgetText>, url: impl Into<String>) -> Response {
        // The host dispatches Craft's request at the next input boundary.
        craft_ui::buttons::Link::new(text.into().text().to_owned()).url(url.into()).show(self).response
    }
    fn rule(&mut self) -> Response {
        let horizontal = self.layout().is_horizontal();
        let room = if self.is_sizing_pass() { Vec2::ZERO } else { self.available_size_before_wrap() };
        let (divider, size) =
            if horizontal { (Divider::vertical(), egui::vec2(6., room.y)) } else { (Divider::horizontal(), egui::vec2(room.x, 6.)) };
        let (id, rect) = self.allocate_space(size);
        divider.id(id).show_at(self, rect)
    }
}

/// Resolve existing typography roles, including font overrides and coloured
/// document runs, without flattening data and prose to the same face.
pub struct Caption(WidgetText, Option<TextWrapMode>);
impl Caption {
    pub fn new(text: impl Into<WidgetText>) -> Self {
        Self(text.into(), None)
    }
    pub fn truncate(self) -> Self {
        Self(self.0, Some(TextWrapMode::Truncate))
    }
    pub fn wrap(self) -> Self {
        Self(self.0, Some(TextWrapMode::Wrap))
    }
}
impl Widget for Caption {
    fn ui(self, ui: &mut Ui) -> Response {
        caption(ui, self.0, self.1.unwrap_or_else(|| ui.wrap_mode()))
    }
}

fn caption(ui: &mut Ui, text: WidgetText, mode: TextWrapMode) -> Response {
    let galley = text.into_galley(ui, Some(mode), ui.available_width(), TextStyle::Body);
    let runs: Vec<_> = galley
        .job
        .sections
        .iter()
        .map(|section| {
            let f = &section.format;
            let face = match &f.font_id.family {
                egui::FontFamily::Monospace => FontRef::monospace(),
                egui::FontFamily::Proportional => FontRef::proportional(),
                egui::FontFamily::Name(name) => FontRef::named(name),
            };
            let ink = if f.color == Color32::PLACEHOLDER { ui.visuals().text_color() } else { f.color };
            let mut span = DocRun::new(&galley.job.text[section.byte_range.start.0..section.byte_range.end.0], face, f.font_id.size, ink.into());
            span.italic = f.italics;
            span.underline = !f.underline.is_empty();
            span.strikethrough = !f.strikethrough.is_empty();
            span
        })
        .collect();
    let (id, rect) = ui.allocate_space(galley.size());
    let rect = ui.layout().align_size_within_rect(galley.size(), rect);
    let how = if mode == TextWrapMode::Truncate { Elide::End } else { Elide::Off };
    let response = Text::spans(&runs).id(id).elide(how).show_at(ui, rect);
    ui.ctx().accesskit_node_builder(response.id, |node| node.clear_label());
    response
}

/// The ribbon’s font and number-format pickers share the existing editable popup.
pub fn ribbon_picker(ui: &mut Ui, value: &str, align: craft_ui::primitives::HAlign) -> Response {
    let (id, rect) = ui.allocate_space(egui::vec2(150., 24.));
    Button::new(value.to_owned())
        .id(id)
        .frame(craft_ui::buttons::ButtonFrame::Dropdown)
        .tight()
        .align(align)
        .popup(craft_ui::contract::PopupKind::Listbox)
        .show_at(ui, rect)
        .response
}

pub struct Action {
    label: WidgetText,
    selected: Option<bool>,
    fill: Option<Color32>,
    truncate: bool,
    minimum: Vec2,
    small: bool,

    frame: bool,
}

impl Action {
    pub fn new(label: impl Into<WidgetText>) -> Self {
        Self { label: label.into(), selected: None, fill: None, truncate: false, minimum: Vec2::ZERO, small: false, frame: true }
    }
    pub fn choice(selected: bool, label: impl Into<WidgetText>) -> Self {
        Self { selected: Some(selected), ..Self::new(label) }
    }
    pub fn truncate(mut self) -> Self {
        self.truncate = true;
        self
    }
    pub fn frame(mut self, frame: bool) -> Self {
        self.frame = frame;
        self
    }
    pub fn min_size(mut self, size: Vec2) -> Self {
        self.minimum = size;
        self
    }
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }
    pub fn fill(mut self, ink: Color32) -> Self {
        self.fill = Some(ink);
        self
    }
}

impl Widget for Action {
    fn ui(self, ui: &mut Ui) -> Response {
        let in_menu = egui::containers::menu::is_in_menu(ui);
        let menu = in_menu && !ui.layout().is_horizontal();
        let mut pad = ui.spacing().button_padding;
        if self.small {
            pad.y = 0.;
        }
        let label = self.label.text().to_owned();
        let face = if self.small { TextStyle::Small } else { TextStyle::Button };
        let text = self.label.into_galley(ui, Some(TextWrapMode::Extend), f32::INFINITY, face);
        let mut size = text.size() + 2. * pad;
        if !self.small {
            size.y = size.y.max(ui.spacing().interact_size.y);
        }
        if menu {
            size.x += 2. * ui.spacing().item_spacing.x;
        }
        if self.truncate || ui.wrap_mode() == TextWrapMode::Truncate {
            size.x = size.x.min(ui.available_width());
        }
        let (id, rect) = ui.allocate_space(size.max(self.minimum));
        // Keep the exact hover wash of the sheet's unframed context actions.
        if !self.frame && ui.is_enabled() && ui.rect_contains_pointer(rect) {
            ui.painter().rect_filled(rect, 2.0, ui.visuals().widgets.hovered.weak_bg_fill);
        }
        if menu {
            // Host menus provide their own keyboard navigation and dismissal.
            // Keep their button role, compact spacing and leading alignment.
            let mut button = Button::new(label).id(id).tight().align(craft_ui::primitives::HAlign::Start).variant(craft_theme::Variant::GHOST);
            if let Some(selected) = self.selected {
                button = button.selected(selected);
                if selected {
                    let ink = crate::theme::Tokens::get(ui.ctx()).accent_soft;
                    button = button.tint(craft_theme::Rgba(ink.to_srgba_unmultiplied()));
                }
            }
            let mut response = button.show_at(ui, rect).response;
            response.rect = rect;
            response
        } else if let Some(selected) = self.selected {
            // Full-width results share a leading edge, including the highlighted row.
            if self.minimum.x > 0. || rect.width() > size.x + pad.x {
                let mut row = Button::new(label)
                    .id(id)
                    .tight()
                    .selected(selected)
                    .align(craft_ui::primitives::HAlign::Start)
                    .variant(craft_theme::Variant::GHOST);
                if selected {
                    let ink = crate::theme::Tokens::get(ui.ctx()).accent_soft;
                    row = row.tint(craft_theme::Rgba(ink.to_srgba_unmultiplied()));
                }
                return row.show_at(ui, rect).response;
            }
            ToggleButton::new(label, Bind::given(selected)).active_look(ActiveLook::Pressed).id(id).show_at(ui, rect).edit.response
        } else {
            let mut button = Button::new(label).tight().id(id);
            if !self.frame {
                button = button.variant(craft_theme::Variant::GHOST).align(craft_ui::primitives::HAlign::Start);
            }
            if let Some(fill) = self.fill {
                button = button.tint(craft_theme::Rgba(fill.to_srgba_unmultiplied()));
            }
            if self.small {
                button = button.size(craft_theme::ControlSize::Sm);
            }
            button.show_at(ui, rect).response
        }
    }
}
/// The picker face belongs to Craft. The popup shares the host's menu stack so
/// Escape closes the list before the underlying dialog.
pub struct Picker {
    label: Option<WidgetText>,
    widget_key: egui::IdSalt,
    value: WidgetText,
    width: Option<f32>,
}

impl Picker {
    pub fn new(widget_key: impl egui::AsIdSalt) -> Self {
        Self { label: None, widget_key: egui::IdSalt::new(widget_key), value: WidgetText::default(), width: None }
    }
    pub fn labelled(key: impl egui::AsIdSalt, label: impl Into<WidgetText>) -> Self {
        Self { label: Some(label.into()), ..Self::new(key) }
    }
    pub fn from_label(label: impl Into<WidgetText>) -> Self {
        let label = label.into();
        Self::labelled(label.text().to_owned(), label)
    }
    pub fn selected_text(mut self, value: impl Into<WidgetText>) -> Self {
        self.value = value.into();
        self
    }
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }
    pub fn show_ui<R>(mut self, ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<Option<R>> {
        if let Some(label) = self.label.take() {
            return ui
                .horizontal(|ui| {
                    let result = self.show_ui(ui, contents);
                    let name = ui.caption(label);
                    egui::InnerResponse { response: result.response.labelled_by(name.id), inner: result.inner }
                })
                .inner;
        }
        let id = ui.make_persistent_id(self.widget_key);
        let list = id.with("popup");
        let value = self.value.text().to_owned();
        let mut width = self.width.unwrap_or(ui.spacing().combo_width);
        {
            let text = self.value.into_galley(ui, Some(TextWrapMode::Extend), f32::INFINITY, TextStyle::Button);
            width = width.max(text.size().x + ui.spacing().icon_width + ui.spacing().icon_spacing + 2. * ui.spacing().button_padding.x);
        }
        let size = egui::vec2(width, ui.spacing().interact_size.y);
        if craft_ui::runtime::measure::active(ui.ctx()) || !ui.is_visible() {
            return egui::InnerResponse { inner: None, response: ui.allocate_response(size, egui::Sense::hover()) };
        }
        let (_, rect) = ui.allocate_space(size);
        let button = Button::new(value.clone())
            .id(id)
            .frame(craft_ui::buttons::ButtonFrame::Dropdown)
            .tight()
            .align(craft_ui::primitives::HAlign::Start)
            .trailing_icon(craft_ui::controls::disclosure::DisclosureGlyph::dropdown_of(craft_ui::controls::disclosure::DropdownArrow::Triangle))
            .popup(craft_ui::contract::PopupKind::Listbox)
            .expanded(egui::Popup::is_id_open(ui.ctx(), list))
            .show_at(ui, rect);
        let activated = button.clicked() || button.response.clicked();
        let response = button.response;
        let height = ui.spacing().combo_height;
        let inner = egui::Popup::menu(&response)
            .open_memory(activated.then_some(egui::SetOpenCommand::Toggle))
            .id(list)
            .width(rect.width())
            .max_height_from_constrain(true)
            .style(egui::style::StyleModifier::default())
            .show(|ui| {
                ui.set_min_width(ui.available_width());
                egui::ScrollArea::vertical()
                    .max_height(height)
                    .show(ui, |ui| {
                        ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
                        contents(ui)
                    })
                    .inner
            })
            .map(|outer| outer.inner);
        if inner.is_some() {
            ui.ctx().accesskit_node_builder(list, |node| node.set_role(egui::accesskit::Role::ListBox));
        }
        ui.ctx().accesskit_node_builder(id, |node| {
            node.set_role(egui::accesskit::Role::ComboBox);
            node.set_value(value);
            node.set_expanded(inner.is_some());
        });
        egui::InnerResponse { response, inner }
    }
}

pub struct Input<'a> {
    field: craft_ui::text::TextField<'a>,
    width: Option<f32>,
    multiline: bool,
    salt: Option<egui::IdSalt>,
}
impl<'a> Input<'a> {
    pub fn new(value: &'a mut String) -> Self {
        Self {
            field: craft_ui::text::TextField::new("", Bind::bound(value)).limit(None).keeps_on_escape(),
            width: None,
            multiline: false,
            salt: None,
        }
    }
    pub fn desired_width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    pub fn id_salt(mut self, key: impl egui::AsIdSalt) -> Self {
        self.salt = Some(egui::IdSalt::new(key));
        self
    }
    pub fn char_limit(mut self, count: usize) -> Self {
        self.field = self.field.limit(count);
        self
    }
    pub fn multiline(mut self, rows: usize) -> Self {
        self.multiline = true;
        self.field = self.field.lines(rows).wraps();
        self
    }
    pub fn code(mut self) -> Self {
        self.field = self.field.mono().tab_inserts(true);
        self
    }
    pub fn hint_text(mut self, hint: impl Into<WidgetText>) -> Self {
        let text = hint.into().text().to_owned();
        self.field = self.field.label(text.clone()).placeholder(text);
        self
    }
}
impl Widget for Input<'_> {
    fn ui(mut self, ui: &mut Ui) -> Response {
        let width = self.width.unwrap_or(ui.spacing().text_edit_width).min(ui.available_width()).max(ui.spacing().interact_size.x);
        let height = if self.multiline { self.field.measure_in(ui, craft_behavior::Proposal::Width(width)).y } else { ui.spacing().interact_size.y };
        let (auto, rect) = ui.allocate_space(egui::vec2(width, height));
        let id = self.salt.map_or(auto, |salt| ui.make_persistent_id(salt));
        let edit = self.field.id(id).show_at(ui, rect);
        let mut response = edit.response;
        if edit.events.landed().is_some() {
            response.mark_changed();
        }
        response
    }
}

pub mod number;
