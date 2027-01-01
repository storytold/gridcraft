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
            if first > last {
                return vec![self.min, self.max];
            }
            let count = (i64::from(last) - i64::from(first) + 1).max(1);
            let stride = ((count + 50) / 51).max(1) as i32;
            let ticks: Vec<_> = (0..count).step_by(stride as usize).map(|i| 10f64.powf((i64::from(first) + i) as f64)).collect();
            return if ticks.is_empty() { vec![self.min, self.max] } else { ticks };
        }
        let span = self.max - self.min;
        if !(span.is_finite() && self.step.is_finite() && self.step > 0.0 && span > 0.0) {
            return vec![self.min];
        }
        // Thin in floating point before casting: a huge manual range would otherwise saturate
        // the interval count at `u64::MAX` and leave the upper range without ticks.
        let mut intervals = (span / self.step + 1e-9).floor().max(0.0);
        // Subtraction can put span / step just below an exact integer; keep the next tick when
        // it still lies at or below max.
        if intervals.is_finite() {
            let next = intervals + 1.0;
            if next.is_finite() && self.min + next * self.step <= self.max {
                intervals = next;
            }
        }
        if !intervals.is_finite() {
            // A finite span with a tiny step can overflow the interval count; sample the range
            // directly instead of dropping every interior tick, then drop repeated positions.
            let mut ticks: Vec<f64> = (0..=50).map(|i| self.min + span * (i as f64 / 50.0)).collect();
            ticks.dedup();
            return ticks;
        }
        let stride = (intervals / 50.0).ceil().max(1.0);
        // At most 50 intervals: rounding can otherwise produce a 51st tick that clamps onto max.
        let n = (intervals / stride).ceil().clamp(0.0, 50.0) as u64;
        let mut ticks: Vec<f64> = (0..=n)
            .map(|i| {
                let tick = (i as f64 * stride).min(intervals);
                let v = self.min + tick * self.step;
                // Snap away accumulated float error, but only onto a multiple of the step that is
                // really that close: a `min` off the step grid must keep its own ticks.
                let snapped = (v / self.step).round() * self.step;
                let v = if (snapped - v).abs() < self.step * 1e-9 { snapped } else { v };
                if v.abs() < self.step * 1e-9 { 0.0 } else { v }
            })
            .collect();
        // Samples closer together than one representable step at `min` round to the same value;
        // drop the repeats so gridlines and labels are not painted on top of each other.
        ticks.dedup();
        ticks
    }
    /// Position of `v` along the axis, 0 at `min`, 1 at `max` (clamped to a sane band).
    pub fn frac(&self, v: f64) -> f32 {
        if self.logarithmic {
            if v <= 0.0 {
                return f32::NAN;
            }
            let span = self.max.log10() - self.min.log10();
            if !(span.is_finite() && span > 0.0) {
                return 0.0;
            }
            let f = ((v.log10() - self.min.log10()) / span).clamp(-0.5, 1.5) as f32;
            return if self.reversed { 1.0 - f } else { f };
        }
        let span = self.max - self.min;
        if !(span.is_finite() && span > 0.0 && v.is_finite()) {
            return 0.0;
        }
        let f = (((v - self.min) / span).clamp(-0.5, 1.5)) as f32;
        if self.reversed { 1.0 - f } else { f }
    }

    /// Unclamped position of `v` on the axis. Use before geometric clipping so lines crossing
    /// manually bounded axes are clipped at the actual axis boundary, not at an arbitrary band.
    /// Like [`Self::frac_raw`] but keeps the fraction in f64, for clipping extreme values before
    /// they are narrowed to the renderer's f32 coordinates.
    pub fn frac_raw_f64(&self, v: f64) -> f64 {
        if self.logarithmic {
            if !(v > 0.0 && self.min > 0.0 && self.max > self.min && v.is_finite()) {
                return f64::NAN;
            }
            let f = (v.log10() - self.min.log10()) / (self.max.log10() - self.min.log10());
            return if self.reversed { 1.0 - f } else { f };
        }
        let span = self.max - self.min;
        if !(span.is_finite() && span > 0.0 && v.is_finite()) {
            return f64::NAN;
        }
        let f = (v - self.min) / span;
        if self.reversed { 1.0 - f } else { f }
    }

    pub fn frac_raw(&self, v: f64) -> f32 {
        if self.logarithmic {
            if !(v > 0.0 && self.min > 0.0 && self.max > self.min && v.is_finite()) {
                return f32::NAN;
            }
            let f = ((v.log10() - self.min.log10()) / (self.max.log10() - self.min.log10())) as f32;
            return if self.reversed { 1.0 - f } else { f };
        }
        let span = self.max - self.min;
        if !(span.is_finite() && span > 0.0 && v.is_finite()) {
            return f32::NAN;
        }
        let f = ((v - self.min) / span) as f32;
        if self.reversed { 1.0 - f } else { f }
    }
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
    // A logarithmic scale must stay positive after repairing a degenerate input range.
    if options.logarithmic {
        if !(scale.min.is_finite() && scale.min > 0.0) {
            scale.min = f64::MIN_POSITIVE;
        }
        if scale.max <= scale.min {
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
    fn a_huge_manual_range_still_reaches_its_upper_ticks() {
        let options = ChartAxis { minimum: Some(0.0), maximum: Some(1e25), major_unit: Some(1.0), ..Default::default() };
        let scale = configured_scale(0.0, 1.0, false, &options);
        let ticks = scale.ticks();
        assert!(ticks.len() <= 51, "tick thinning keeps the cap: {}", ticks.len());
        assert_eq!(ticks.last().copied(), Some(1e25), "the final tick reaches the configured maximum");
    }

    #[test]
    fn thinned_ticks_do_not_repeat_below_the_minimums_precision() {
        let options = ChartAxis { minimum: Some(1e16), maximum: Some(1e16 + 8.0), major_unit: Some(0.1), ..Default::default() };
        let scale = configured_scale(1.0, 2.0, false, &options);
        let ticks = scale.ticks();
        assert!(ticks.len() <= 51, "tick thinning keeps the cap: {ticks:?}");
        assert!(ticks.windows(2).all(|pair| pair[1] > pair[0]), "repeated or reversed ticks: {ticks:?}");
        assert_eq!(ticks.first().copied(), Some(1e16));
        assert_eq!(ticks.last().copied(), Some(1e16 + 8.0));
    }

    #[test]
    fn a_ratio_just_over_the_cap_does_not_emit_a_duplicate_maximum() {
        let options = ChartAxis { minimum: Some(0.0), maximum: Some(8.1e22), major_unit: Some(1.0), ..Default::default() };
        let scale = configured_scale(0.0, 1.0, false, &options);
        let ticks = scale.ticks();
        assert!(ticks.len() <= 51, "the interval cap holds: {}", ticks.len());
        assert_eq!(ticks.last().copied(), Some(8.1e22), "the clamped final tick reaches the maximum");
    }

    #[test]
    fn subnormal_positive_log_bounds_are_preserved() {
        let options = ChartAxis { minimum: Some(1e-310), maximum: Some(2e-310), major_unit: Some(5e-311), logarithmic: true, ..Default::default() };
        let scale = configured_scale(1.0, 10.0, true, &options);
        assert_eq!(scale.min, 1e-310, "a positive subnormal minimum survives");
        assert_eq!(scale.max, 2e-310);
    }

    #[test]
    fn raw_logarithmic_fraction_extrapolates_and_rejects_invalid_values() {
        let scale = Scale { min: 1.0, max: 100.0, step: 10.0, logarithmic: true, reversed: false };
        assert_eq!(scale.frac_raw(1000.0), 1.5);
        assert!(scale.frac_raw(0.0).is_nan());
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
    fn logarithmic_ticks_thin_across_the_full_exponent_range() {
        let scale = Scale { min: 1e-30, max: 1e30, step: 1.0, logarithmic: true, reversed: false };
        let ticks = scale.ticks();
        assert!(ticks.len() <= 51, "at most 51 ticks: {}", ticks.len());
        assert!(ticks.iter().any(|tick| *tick > 1e20), "the upper decades are not truncated: {:?}", ticks);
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
    fn upper_automatic_tick_survives_precision_loss() {
        let scale = nice_scale(1e10, 1e10 + 0.0001, false);
        let ticks = scale.ticks();
        assert!(ticks.len() <= 51, "at most 51 ticks: {ticks:?}");
        assert!(ticks.last().is_some_and(|tick| (tick - scale.max).abs() <= scale.step * 1e-6), "the upper tick at max is kept: {ticks:?}");
    }

    #[test]
    fn logarithmic_scale_preserves_small_positive_data_maxima() {
        let options = ChartAxis { logarithmic: true, ..Default::default() };
        let scale = configured_scale(1e-200, 2e-200, false, &options);
        assert!(scale.min > 0.0 && scale.min <= 1e-200, "minimum: {}", scale.min);
        assert!(scale.max >= 2e-200 && scale.max < 1e-100, "maximum: {}", scale.max);
        assert!(scale.ticks().iter().all(|tick| *tick > 0.0));
    }

    #[test]
    fn overflow_ticks_stay_finite_for_extreme_public_scales() {
        for (min, max) in [(0.0, 1e308), (-1e308, 0.0), (1e16, 1e16 + 8.0)] {
            let scale = Scale { min, max, step: 5e-324, logarithmic: false, reversed: false };
            let ticks = scale.ticks();
            assert!(ticks.len() <= 51, "bounded tick count: {ticks:?}");
            assert!(ticks.iter().all(|tick| tick.is_finite()), "no infinite tick escapes the overflow recovery: {ticks:?}");
            assert!(ticks.iter().all(|tick| *tick >= min && *tick <= max), "ticks stay inside the range: {ticks:?}");
            assert_eq!(ticks.last().copied(), Some(max), "the upper endpoint is kept: {ticks:?}");
        }
    }

    #[test]
    fn overflow_ticks_are_deduplicated() {
        let scale = Scale { min: 1e16, max: 1e16 + 8.0, step: 5e-324, logarithmic: false, reversed: false };
        let ticks = scale.ticks();
        assert!(ticks.len() <= 51, "bounded tick count: {ticks:?}");
        assert!(ticks.windows(2).all(|pair| pair[0] != pair[1]), "no repeated tick positions: {ticks:?}");
    }
}
