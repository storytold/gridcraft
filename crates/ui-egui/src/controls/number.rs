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
/// Maximum decimal places shown by floating-point number fields without truncating scientific input.
const MAX_FLOAT_DECIMALS: usize = 12;

fn parse_scientific(text: &str) -> Option<f64> {
    text.trim().parse::<f64>().ok().filter(|n| n.is_finite())
}

pub(crate) fn number_codec(integral: bool) -> NumberCodec {
    let digits = if integral { 0 } else { MAX_FLOAT_DECIMALS };
    NumberCodec::new(Reader::new(), digits).at_least(0).or_parse(parse_scientific)
}

impl<T: Numeric> egui::Widget for Number<'_, T> {
    fn ui(self, ui: &mut egui::Ui) -> egui::Response {
        if super::in_egui_popup(ui) {
            let mut drag = egui::DragValue::new(self.value).speed(self.step);
            if let Some(bounds) = self.range {
                drag = drag.range(T::from_f64(*bounds.start())..=T::from_f64(*bounds.end()));
            }
            if !self.unit.is_empty() {
                drag = drag.suffix(self.unit);
            }
            let resp = ui.add(drag);
            super::record_popup_control(ui, resp.id, resp.has_focus());
            return resp;
        }
        let mut shown = Some(self.value.to_f64());
        let mut field = NumberField::new(self.unit.to_owned(), Bind::bound(&mut shown))
            .codec(number_codec(T::INTEGRAL))
            .sizing(Sizing::Content)
            .fit(NumberFit::Value)
            .step(self.step)
            .scrub_step(self.step)
            .whole_only(T::INTEGRAL)
            .select_on_focus();
        if T::INTEGRAL {
            field = field.max_decimals(0);
        }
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
        if super::in_close_on_escape_scope(ui.ctx()) {
            super::pass_escape_to_window(ui.ctx(), response.id);
        }
        super::record_dialog_stop(ui, response.id);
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
        super::record_dialog_stop(ui, track.response.id);
        if track.events.landed().is_some() {
            *value = T::from_f64(thumb);
        }
        let number = ui.add(Number::new(value).range(range).speed(step));
        number.labelled_by(ui.caption(label).id);
    });
}

#[cfg(test)]
mod tests {
    use super::number_codec;
    use craft_behavior::Codec as _;

    #[test]
    fn number_codec_reads_scientific_notation() {
        let float_codec = number_codec(false);
        assert_eq!(float_codec.parse("1e-6", &Some(0.0)), Ok(Some(1e-6)));
        assert_eq!(float_codec.parse("1.2e2", &Some(0.0)), Ok(Some(120.0)));
        assert_eq!(float_codec.parse("-3.5E+4", &Some(0.0)), Ok(Some(-35_000.0)));
        assert!(float_codec.parse("NaN", &Some(0.0)).is_err());
        assert!(float_codec.parse("inf", &Some(0.0)).is_err());
        assert_eq!(float_codec.format(&Some(1e-6)), "0.000001");
        assert_eq!(float_codec.format(&Some(120.0)), "120");
    }
}
