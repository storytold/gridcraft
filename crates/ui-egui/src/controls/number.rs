use craft_behavior::{NumberCodec, Reader};
use craft_ui::{
    contract::{Bind, Props, Show, Sizing},
    text::{NumberField, NumberFit},
};
use std::any::TypeId;
use std::ops::RangeInclusive;

use egui::emath::Numeric;
pub struct Number<'a, T> {
    value: &'a mut T,
    step: f64,
    range: Option<RangeInclusive<f64>>,
    unit: &'a str,
    decimal: char,
}
impl<'a, T: Numeric> Number<'a, T> {
    pub fn new(value: &'a mut T) -> Self {
        Self { value, step: 1., range: None, unit: "", decimal: '.' }
    }
    pub fn speed(mut self, step: impl Into<f64>) -> Self {
        self.step = step.into();
        self
    }
    pub fn range<V: Numeric>(mut self, bounds: RangeInclusive<V>) -> Self {
        self.range = Some(bounds.start().to_f64()..=bounds.end().to_f64());
        self
    }
    /// The decimal separator shown and read; a point is read as well. A field inside a menu keeps the point.
    pub fn decimal(mut self, decimal: char) -> Self {
        self.decimal = decimal;
        self
    }
    pub fn suffix(mut self, suffix: &'a str) -> Self {
        self.unit = suffix.trim();
        self
    }
}
/// Default maximum decimal places (and significant digits for small nonzero floats) shown by
/// floating-point number fields while pinned `craft-libs` `NumberCodec` has no exponent display
/// form yet.
const MAX_FLOAT_DECIMALS: usize = 12;
/// Upper bound on a content-sized number field's width so very large or tiny numbers scroll
/// inside the box instead of stretching their row or dialog.
const MAX_NUMBER_WIDTH: f32 = 160.0;

fn parse_scientific(text: &str) -> Option<f64> {
    text.trim().parse::<f64>().ok().filter(|n| n.is_finite())
}

pub(crate) fn float_decimals(current: f64) -> usize {
    let mag = current.abs();
    if mag > 0.0 && mag < 1.0 {
        let leading = (-mag.log10().floor()).max(0.0) as usize;
        leading + MAX_FLOAT_DECIMALS - 1
    } else {
        MAX_FLOAT_DECIMALS
    }
}

#[cfg(test)]
fn number_codec(integral: bool, current: f64) -> NumberCodec {
    decimal_codec(integral, current, '.')
}

fn decimal_codec(integral: bool, current: f64, decimal: char) -> NumberCodec {
    let digits = if integral { 0 } else { float_decimals(current) };
    NumberCodec::new(Reader::new().decimal(decimal), digits).at_least(0).or_parse(parse_scientific)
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
            return ui.add(drag);
        }
        let is_f32 = TypeId::of::<T>() == TypeId::of::<f32>();
        let current = self.value.to_f64();
        let mut shown = Some(current);
        let mut field = NumberField::new(self.unit.to_owned(), Bind::bound(&mut shown))
            .codec(decimal_codec(T::INTEGRAL, current, self.decimal))
            .sizing(Sizing::Content)
            .fit(NumberFit::Value)
            .step(self.step)
            .scrub_step(self.step)
            .whole_only(T::INTEGRAL)
            .round_trip_f32(is_f32)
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
        let measured = craft_ui::runtime::measure::run(ui.ctx(), || field.measure_in(ui, craft_behavior::Proposal::Ideal));
        let min = ui.spacing().interact_size;
        let size = egui::vec2(measured.x.clamp(min.x, MAX_NUMBER_WIDTH.max(min.x)), measured.y.max(min.y));
        let (id, rect) = ui.allocate_space(size);
        let mut response = field.id(id).show_at(ui, rect).edit.response;
        if super::in_close_on_escape_scope(ui.ctx()) {
            super::pass_escape_to_window(ui.ctx(), response.id);
        }
        super::record_dialog_stop(ui, response.id);
        if let Some(n) = shown
            && n.is_finite()
            && n != current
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
        if super::in_confirm_enter_scope(ui.ctx()) {
            super::pass_enter_to_dialog(ui.ctx(), track.response.id);
        }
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
    use super::{float_decimals, number_codec};
    use craft_behavior::Codec as _;

    #[test]
    fn number_codec_reads_scientific_notation() {
        let float_codec = number_codec(false, 0.0);
        assert_eq!(float_codec.parse("1e-6", &Some(0.0)), Ok(Some(1e-6)));
        assert_eq!(float_codec.parse("1.2e2", &Some(0.0)), Ok(Some(120.0)));
        assert_eq!(float_codec.parse("-3.5E+4", &Some(0.0)), Ok(Some(-35_000.0)));
        assert!(float_codec.parse("NaN", &Some(0.0)).is_err());
        assert!(float_codec.parse("inf", &Some(0.0)).is_err());
        assert_eq!(float_codec.format(&Some(1e-6)), "0.000001");
        assert_eq!(float_codec.format(&Some(120.0)), "120");
    }

    #[test]
    fn f32_codec_uses_shortest_round_trip_spelling() {
        let codec = number_codec(false, 11.1).round_trip_f32(true);
        assert_eq!(codec.format(&Some(f64::from(11.1_f32))), "11.1");
        assert_eq!(codec.format(&Some(f64::from(10.5_f32))), "10.5");
        assert_eq!(codec.format(&Some(f64::from(11.0_f32))), "11");
    }

    #[test]
    fn number_codec_preserves_tiny_and_large_values() {
        assert!(float_decimals(1e-17) > float_decimals(1e-13));
        assert_eq!(number_codec(false, 0.1 + 0.2).format(&Some(0.1 + 0.2)), "0.3");
        assert_eq!(number_codec(false, 1.1).format(&Some(1.1)), "1.1");
        assert_eq!(number_codec(false, 1.2345e-11).format(&Some(1.2345e-11)), "0.000000000012345");
        assert_eq!(number_codec(false, 1.9e-12).format(&Some(1.9e-12)), "0.0000000000019");
        assert_eq!(number_codec(false, 1.9e-13).format(&Some(1.9e-13)), "0.00000000000019");
        assert_eq!(number_codec(false, 1e-13).format(&Some(1e-13)), "0.0000000000001");
        assert_eq!(number_codec(false, -2.5e-14).format(&Some(-2.5e-14)), "-0.000000000000025");
        assert_eq!(number_codec(false, 1e-17).format(&Some(1e-17)), "0.00000000000000001");
        assert_eq!(number_codec(false, 2_000_000_000_000.0).format(&Some(2_000_000_000_000.0)), "2000000000000");
        assert_eq!(number_codec(false, 15_000_000_000_000.0).format(&Some(15_000_000_000_000.0)), "15000000000000");
        assert_eq!(number_codec(false, 1e-17).parse("1e-17", &Some(0.0)), Ok(Some(1e-17)));
        let tiny = number_codec(false, f64::MIN_POSITIVE).format(&Some(f64::MIN_POSITIVE));
        assert_ne!(tiny, "0");
    }
}
