use craft_behavior::{NumberCodec, Reader};
use craft_ui::{
    contract::{Bind, Props, Show, Sizing},
    text::{NumberField, NumberFit},
};
use std::ops::RangeInclusive;

use egui::emath::Numeric;
pub struct Number<'a, T> {
    value: &'a mut T,
    step: f64,
    range: Option<RangeInclusive<f64>>,
    unit: &'a str,
}
impl<'a, T: Numeric> Number<'a, T> {
    pub fn new(value: &'a mut T) -> Self {
        Self { value, step: 1., range: None, unit: "" }
    }
    pub fn speed(mut self, step: impl Into<f64>) -> Self {
        self.step = step.into();
        self
    }
    pub fn range<V: Numeric>(mut self, bounds: RangeInclusive<V>) -> Self {
        self.range = Some(bounds.start().to_f64()..=bounds.end().to_f64());
        self
    }
    pub fn suffix(mut self, suffix: &'a str) -> Self {
        self.unit = suffix.trim();
        self
    }
}
impl<T: Numeric> egui::Widget for Number<'_, T> {
    fn ui(self, ui: &mut egui::Ui) -> egui::Response {
        let mut shown = Some(self.value.to_f64());
        let digits = if T::INTEGRAL { 0 } else { craft_behavior::decimals_for_step(self.step) + 2 };
        let mut field = NumberField::new(self.unit.to_owned(), Bind::bound(&mut shown))
            .codec(NumberCodec::new(Reader::new(), digits))
            .sizing(Sizing::Content)
            .fit(NumberFit::Value)
            .step(self.step)
            .scrub_step(self.step)
            .max_decimals(digits)
            .whole_only(T::INTEGRAL)
            .select_on_focus();
        if let Some(bounds) = self.range {
            field = field.range(bounds);
        }
        if !self.unit.is_empty() {
            field = field.unit(self.unit.to_owned());
        }
        let size =
            craft_ui::runtime::measure::run(ui.ctx(), || field.measure_in(ui, craft_behavior::Proposal::Ideal)).max(ui.spacing().interact_size);
        let (id, rect) = ui.allocate_space(size);
        let mut response = field.id(id).show_at(ui, rect).edit.response;
        if let Some(n) = shown
            && n.is_finite()
            && n != self.value.to_f64()
        {
            *self.value = T::from_f64(n);
            response.mark_changed();
        }
        response
    }
}

pub fn slider<T: Numeric>(ui: &mut egui::Ui, value: &mut T, range: RangeInclusive<f64>, step: f64, label: &str) {
    use super::EditorUi;
    let mut thumb = value.to_f64().clamp(*range.start(), *range.end());
    let size = egui::vec2(ui.spacing().slider_width, ui.spacing().interact_size.y);
    ui.horizontal(|ui| {
        let (id, rect) = ui.allocate_space(size);
        let track = craft_ui::value_drag::Slider::new(Bind::bound(&mut thumb), range.clone())
            .step(step)
            .track_press(craft_ui::value_drag::TrackPress::OnPress)
            .label(label.to_owned())
            .id(id)
            .show_at(ui, rect);
        if track.events.landed().is_some() {
            *value = T::from_f64(thumb);
        }
        let number = ui.add(Number::new(value).range(range).speed(step));
        number.labelled_by(ui.caption(label).id);
    });
}
