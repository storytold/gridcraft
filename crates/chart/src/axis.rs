//! Value-axis scaling ("nice numbers") and label formatting.

use gridcraft_core::{DateSystem, Value, number_to_text};
use gridcraft_numfmt::{NumberFormat, format_value};

/// Largest magnitude we plot; bigger values are clamped so ranges stay finite.
pub(crate) const MAX_ABS: f64 = 1e300;

/// A linear axis scale: `min..=max` with gridlines every `step`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub logarithmic: bool,
    pub reversed: bool,
}

impl Scale {
    /// Linear tick spacing controls decimal rounding. Logarithmic decades have
    /// no fixed additive step, so their labels keep General's value precision.
    pub(crate) fn label_step(&self) -> Option<f64> {
        if self.logarithmic { None } else { Some(self.step) }
    }

    /// Tick values from `min` to `max` (at most 51).
    pub fn ticks(&self) -> Vec<f64> {
        if self.logarithmic {
            let first = self.min.log10().ceil() as i32;
            let last = self.max.log10().floor() as i32;
            if last < first {
                return vec![self.min, self.max];
            }
            let stride = (last.saturating_sub(first).max(0) as usize).div_ceil(50).max(1);
            let mut ticks: Vec<_> = (first..=last).step_by(stride).map(|e| 10f64.powf(e as f64)).collect();
            let upper = 10f64.powf(last as f64);
            if ticks.last().is_none_or(|t| *t < upper) {
                ticks.push(upper);
            }
            return if ticks.is_empty() { vec![self.min, self.max] } else { ticks };
        }
        let span = self.max - self.min;
        if !(span.is_finite() && self.step.is_finite() && self.step > 0.0 && span > 0.0) {
            return vec![self.min];
        }
        let count = (span / self.step + 1e-9).floor();
        if !(count.is_finite() && count > 0.0) {
            // Overflowed interval count: keep a bounded endpoint fallback instead of a single tick.
            return vec![self.min, self.max];
        }
        let stride = (count / 50.0).ceil().max(1.0);
        let n = (count / stride).ceil().min(50.0) as u64;
        (0..=n)
            .map(|i| {
                let tick = (i as f64 * stride).min(count);
                let v = self.min + tick * self.step;
                // Snap away accumulated float error, but only onto a multiple of the step that is
                // really that close: a `min` off the step grid must keep its own ticks.
                let snapped = (v / self.step).round() * self.step;
                let v = if (snapped - v).abs() < self.step * 1e-9 { snapped } else { v };
                if v.abs() < self.step * 1e-9 { 0.0 } else { v }
            })
            .collect()
    }
    /// Position of `v` along the axis, 0 at `min`, 1 at `max` (clamped to a sane band).
    pub fn frac(&self, v: f64) -> f32 {
        if self.logarithmic {
            if v <= 0.0 {
                return f32::NAN;
            }
            // Ratio logs keep precision for close large bounds whose separate log10 values round
            // to the same number.
            let f = (log_frac(v, self.min, self.max)).clamp(-0.5, 1.5) as f32;
            return if self.reversed { 1.0 - f } else { f };
        }
        let span = self.max - self.min;
        if !(span.is_finite() && span > 0.0 && v.is_finite()) {
            return 0.0;
        }
        let f = (((v - self.min) / span).clamp(-0.5, 1.5)) as f32;
        if self.reversed { 1.0 - f } else { f }
    }

    /// Unclamped position of `v` on the axis, in `f64`. Use before geometric clipping so lines
    /// crossing manually bounded axes are clipped at the actual axis boundary, not at an
    /// arbitrary band. The fraction stays `f64` until after clipping: a value far outside a
    /// tiny manual span (say `1` on `[0, 1e-100]`) overflows `f32` to infinity, and a non-finite
    /// endpoint would discard the whole visible segment instead of being clipped to the axis.
    pub fn frac_raw(&self, v: f64) -> f64 {
        if self.logarithmic {
            if !(v > 0.0 && self.min > 0.0 && self.max > self.min && v.is_finite()) {
                return f64::NAN;
            }
            let f = log_frac(v, self.min, self.max);
            return if self.reversed { 1.0 - f } else { f };
        }
        let span = self.max - self.min;
        if !(span.is_finite() && span > 0.0 && v.is_finite()) {
            return f64::NAN;
        }
        let f = (v - self.min) / span;
        if self.reversed { 1.0 - f } else { f }
    }
}

/// Position of `v` on the logarithmic axis from `min` to `max`, computed from the ratio logs so
/// bounds whose individual `log10` values round together (1e20 and 1.0000000000000002e20) still
/// give finite, distinct fractions. When `v / min` itself overflows or underflows, the
/// difference-of-logs numerator keeps the result finite for valid extreme bounds.
fn log_frac(v: f64, min: f64, max: f64) -> f64 {
    let span = (max / min).log10();
    if span.is_finite() && span > 0.0 {
        let ratio = v / min;
        if ratio.is_finite() && ratio > 0.0 {
            return ratio.log10() / span;
        }
    }
    (v.log10() - min.log10()) / (max.log10() - min.log10())
}

pub(crate) fn clean(v: f64) -> f64 {
    if v.is_finite() { v.clamp(-MAX_ABS, MAX_ABS) } else { 0.0 }
}

/// Picks a "nice" scale (steps of 1, 2 or 5 × 10ⁿ, 4–9 gridlines) covering `lo..=hi`.
///
/// `force_zero` always includes 0 (columns, bars, areas). Otherwise 0 is still included when the
/// data sits reasonably close to it (min below 5/6 of max), like common spreadsheet behaviour.
/// A little headroom is added past the data so the extreme value doesn't touch the frame.
pub fn nice_scale(lo: f64, hi: f64, force_zero: bool) -> Scale {
    let (mut lo, mut hi) = (clean(lo), clean(hi));
    if lo > hi {
        std::mem::swap(&mut lo, &mut hi);
    }
    if force_zero || (lo > 0.0 && lo < hi * 5.0 / 6.0) || lo == hi {
        lo = lo.min(0.0);
    }
    if force_zero || (hi < 0.0 && hi > lo * 5.0 / 6.0) || lo == hi {
        hi = hi.max(0.0);
    }
    if lo == hi {
        // Both zero.
        return Scale { min: 0.0, max: 1.0, step: 0.2, logarithmic: false, reversed: false };
    }
    let range = hi - lo;
    if hi > 0.0 {
        hi += range * 0.05;
    }
    if lo < 0.0 {
        lo -= range * 0.05;
    }
    let range = hi - lo;
    if !range.is_finite() || range <= 0.0 {
        return Scale { min: 0.0, max: 1.0, step: 0.2, logarithmic: false, reversed: false };
    }
    let e = (range / 8.0).log10().floor();
    let mut chosen = None;
    'outer: for k in [e - 1.0, e, e + 1.0, e + 2.0] {
        let p = 10f64.powf(k);
        for m in [1.0, 2.0, 5.0] {
            let s = m * p;
            if !(s.is_finite() && s > 0.0) {
                continue;
            }
            let intervals = (hi / s - 1e-9).ceil() - (lo / s + 1e-9).floor();
            if intervals <= 8.0 {
                chosen = Some(s);
                break 'outer;
            }
        }
    }
    let step = chosen.unwrap_or(range);
    let mut min = (lo / step + 1e-9).floor() * step;
    let mut max = (hi / step - 1e-9).ceil() * step;
    if min.abs() < step * 1e-9 {
        min = 0.0;
    }
    if max.abs() < step * 1e-9 {
        max = 0.0;
    }
    if !(min.is_finite() && max.is_finite()) || max <= min {
        return Scale { min: lo, max: hi, step: range, logarithmic: false, reversed: false };
    }
    Scale { min, max, step, logarithmic: false, reversed: false }
}

/// Exact fixed scale (100% stacked axes).
pub(crate) fn fixed_scale(min: f64, max: f64, step: f64) -> Scale {
    Scale { min, max, step, logarithmic: false, reversed: false }
}

/// Applies valid manual bounds and units to the automatic scale; malformed ranges are repaired
/// to a finite non-zero span so render coordinates remain usable.
pub(crate) fn configured_scale(lo: f64, hi: f64, zero: bool, options: &gridcraft_model::ChartAxis) -> Scale {
    let mut scale = nice_scale(lo, hi, zero);
    if options.logarithmic {
        let hi = if hi > 0.0 { hi } else { 1e-100 };
        let lo = if lo > 0.0 { lo } else { (hi / 1000.0).max(f64::from_bits(1)) };
        scale.min = 10f64.powf(lo.log10().floor()).max(f64::from_bits(1));
        scale.max = 10f64.powf(hi.log10().ceil());
        if scale.max <= scale.min {
            scale.max = scale.min * 10.0;
        }
    }
    if let Some(min) = options.minimum.filter(|v| v.is_finite() && (!options.logarithmic || *v > 0.0)) {
        scale.min = min;
    }
    if let Some(max) = options.maximum.filter(|v| v.is_finite() && (!options.logarithmic || *v > 0.0)) {
        scale.max = max;
    }
    if scale.max <= scale.min {
        if options.maximum.is_some() && options.minimum.is_none() {
            scale.min = if options.logarithmic { scale.max / 10.0 } else { scale.max - scale.max.abs().max(1.0) };
        } else {
            scale.max = if options.logarithmic { scale.min * 10.0 } else { scale.min + scale.min.abs().max(1.0) };
        }
    }
    if options.logarithmic && !(scale.min > 0.0 && scale.max > scale.min && scale.max.is_finite()) {
        // A maximum-only bound at the smallest subnormal (`5e-324`) cannot be halved into a
        // positive lower bound: widen to a valid positive logarithmic interval instead.
        let hi = if scale.max.is_finite() && scale.max > 0.0 { scale.max } else { 1.0 };
        let lo = hi / 10.0;
        if lo > 0.0 && lo < hi {
            scale.min = lo;
        } else {
            scale.min = f64::from_bits(1);
            scale.max = scale.min * 10.0;
        }
    }
    scale.step = options.major_unit.filter(|v| v.is_finite() && *v > 0.0).unwrap_or_else(|| {
        if options.minimum.is_some() || options.maximum.is_some() { nice_scale(scale.min, scale.max, false).step } else { scale.step }
    });
    scale.logarithmic = options.logarithmic;
    scale.reversed = options.reversed;
    scale
}

/// A number format prepared once and reused for many labels.
pub(crate) struct Fmt {
    general: bool,
    fmt: NumberFormat,
}

impl Fmt {
    pub fn new(code: &str) -> Fmt {
        let t = code.trim();
        let general = t.is_empty() || t.eq_ignore_ascii_case("general");
        Fmt { general, fmt: NumberFormat::parse_cached(if general { "General" } else { t }) }
    }
    /// Formats `v`; `step` (axis labels) fixes the decimals for General.
    pub fn format(&self, v: f64, step: Option<f64>) -> String {
        let mut v = clean(v);
        if let Some(s) = step
            && s > 0.0
            && (v / s).abs() < 1e-9
        {
            v = 0.0;
        }
        if self.general {
            return general_text(v, step);
        }
        let mut t = format_value(&Value::Number(v), &self.fmt, DateSystem::D1900).text;
        if t.chars().count() > 40 {
            t = t.chars().take(40).collect();
        }
        t
    }
}

fn general_text(v: f64, step: Option<f64>) -> String {
    if v == 0.0 {
        return "0".into();
    }
    match step {
        Some(s) if s.is_finite() && s > 0.0 && v.abs() < 1e11 && v.abs() >= 1e-9 => {
            let d = (-s.log10().floor()).clamp(0.0, 10.0) as usize;
            let t = format!("{:.*}", d, v);
            if t.trim_start_matches('-').chars().all(|c| c == '0' || c == '.') { "0".into() } else { t }
        }
        _ => number_to_text(v),
    }
}

/// Formats a number with a format code (General shows up to the precision implied by `step`).
pub fn format_number(v: f64, code: &str, step: Option<f64>) -> String {
    Fmt::new(code).format(v, step)
}

#[cfg(test)]
mod override_tests {
    use super::*;
    use gridcraft_model::ChartAxis;

    #[test]
    fn manual_limits_units_and_reverse_use_the_same_coordinate_system() {
        let options = ChartAxis { minimum: Some(3.0), maximum: Some(23.0), major_unit: Some(5.0), reversed: true, ..Default::default() };
        let scale = configured_scale(-100.0, 100.0, false, &options);
        assert_eq!(scale.ticks(), vec![3.0, 8.0, 13.0, 18.0, 23.0]);
        assert_eq!(scale.frac(3.0), 1.0);
        assert_eq!(scale.frac(23.0), 0.0);
        assert_eq!(scale.frac_raw(43.0), -1.0);
        assert_eq!(scale.frac_raw(-17.0), 2.0);
    }

    #[test]
    fn raw_logarithmic_fraction_extrapolates_and_rejects_invalid_values() {
        let scale = Scale { min: 1.0, max: 100.0, step: 10.0, logarithmic: true, reversed: false };
        assert_eq!(scale.frac_raw(1000.0), 1.5);
        assert!(scale.frac_raw(0.0).is_nan());
    }

    #[test]
    fn extreme_log_bounds_keep_finite_fractions() {
        // v / min overflows to infinity for these valid bounds; the difference-of-logs numerator
        // keeps the fraction finite (1 is 31 decades above 1e-310).
        let scale = Scale { min: 1e-310, max: 1e-300, step: 10.0, logarithmic: true, reversed: false };
        let f = scale.frac_raw(1.0);
        assert!(f.is_finite(), "fraction must stay finite: {f}");
        assert!((f - 31.0).abs() < 1e-6, "expected 31 decades of headroom: {f}");
        assert!(scale.frac_raw(1e-305).is_finite());
    }

    #[test]
    fn logarithmic_positions_ticks_and_nonpositive_values() {
        let options = ChartAxis { minimum: Some(1.0), maximum: Some(1000.0), logarithmic: true, ..Default::default() };
        let scale = configured_scale(1.0, 1000.0, false, &options);
        assert_eq!(scale.ticks(), vec![1.0, 10.0, 100.0, 1000.0]);
        assert!((scale.frac(10.0) - 1.0 / 3.0).abs() < 1e-6);
        assert!(scale.frac(0.0).is_nan());
        assert!(scale.frac(-1.0).is_nan());
    }

    #[test]
    fn manual_major_units_thin_ticks_across_the_full_axis() {
        let scale = Scale { min: 0.0, max: 1000.0, step: 1.0, logarithmic: false, reversed: false };
        let ticks = scale.ticks();
        assert_eq!(ticks.len(), 51);
        assert_eq!(ticks.first(), Some(&0.0));
        assert_eq!(ticks.last(), Some(&1000.0));
        assert!(ticks.windows(2).all(|pair| (pair[1] - pair[0] - 20.0).abs() < 1e-9));

        let non_divisible = Scale { max: 101.0, ..scale };
        assert_eq!(non_divisible.ticks().last(), Some(&101.0));
    }

    #[test]
    fn logarithmic_scale_preserves_small_positive_data_maxima() {
        let options = ChartAxis { logarithmic: true, ..Default::default() };
        let scale = configured_scale(1e-200, 2e-200, false, &options);
        assert!(scale.min > 0.0 && scale.min <= 1e-200, "minimum: {}", scale.min);
        assert!(scale.max >= 2e-200 && scale.max < 1e-100, "maximum: {}", scale.max);
        assert!(scale.ticks().iter().all(|tick| *tick > 0.0));
    }
}
