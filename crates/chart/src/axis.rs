//! Value-axis scaling ("nice numbers") and label formatting.

use gridcraft_core::{DateSystem, Value, number_to_text};
use gridcraft_model::ChartAxis;
use gridcraft_numfmt::{NumberFormat, format_value};

/// Largest magnitude we plot; bigger values are clamped so ranges stay finite.
pub(crate) const MAX_ABS: f64 = 1e300;

/// A linear axis scale: `min..=max` with gridlines every `step`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    pub min: f64,
    pub max: f64,
    pub step: f64,
}

impl Scale {
    /// Tick values from `min` to `max` (at most 51).
    pub fn ticks(&self) -> Vec<f64> {
        let span = self.max - self.min;
        if !(span.is_finite() && self.step.is_finite() && self.step > 0.0 && span > 0.0) {
            return vec![self.min];
        }
        let scale_mag = self.min.abs().max(self.max.abs());
        let step_tol = |step: f64| (8.0 * f64::EPSILON * scale_mag / step).clamp(1e-9, 1e-3);
        let raw_count = (span / self.step + step_tol(self.step)).floor();
        if raw_count < 1.0 {
            return vec![self.min];
        }
        if !raw_count.is_finite() {
            return vec![self.min, self.max];
        }
        let (step, n) = if raw_count > 50.0 {
            let stride = (raw_count / 50.0).ceil().max(1.0);
            let step = self.step * stride;
            if !(step.is_finite() && step > 0.0) {
                return vec![self.min, self.max];
            }
            let n = ((span / step + step_tol(step)).floor() as i64).clamp(1, 50);
            (step, n)
        } else {
            (self.step, raw_count as i64)
        };
        let v_tol = (step * 1e-9).max(8.0 * f64::EPSILON * scale_mag).min(step * 1e-3);
        (0..=n)
            .map(|i| {
                let raw = self.min + i as f64 * step;
                let v = if i == n && (raw - self.max).abs() <= v_tol { self.max } else { raw.min(self.max) };
                // Snap away accumulated float error, but never onto a value outside `[min, max]`.
                let snapped = (v / step).round() * step;
                let v = if (snapped - v).abs() <= v_tol && snapped >= self.min && snapped <= self.max { snapped } else { v };
                if v.abs() < step * 1e-9 && self.min <= 0.0 && self.max >= 0.0 { 0.0 } else { v }
            })
            .collect()
    }
    /// Position of `v` along the axis, 0 at `min`, 1 at `max` (clamped to a sane band).
    pub fn frac(&self, v: f64) -> f32 {
        let span = self.max - self.min;
        if !(span.is_finite() && span > 0.0 && v.is_finite()) {
            return 0.0;
        }
        (((v - self.min) / span).clamp(-0.5, 1.5)) as f32
    }
    /// Exact unclamped position of `v` along the axis in `f64` (`0.0` at `min`, `1.0` at `max`),
    /// returning `None` for non-finite inputs or degenerate scales so callers can clip in full
    /// `f64` precision before projecting to `f32` pixels.
    pub(crate) fn frac_f64(&self, v: f64) -> Option<f64> {
        let span = self.max - self.min;
        if !(span.is_finite() && span > 0.0 && v.is_finite()) {
            return None;
        }
        let f = (v - self.min) / span;
        f.is_finite().then_some(f)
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
        return Scale { min: 0.0, max: 1.0, step: 0.2 };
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
        return Scale { min: 0.0, max: 1.0, step: 0.2 };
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
        return Scale { min: lo, max: hi, step: range };
    }
    Scale { min, max, step }
}

/// Picks a nice tick step (1, 2 or 5 × 10ⁿ) for `span` with at most 8 intervals.
pub(crate) fn nice_step_for_span(span: f64) -> f64 {
    if !(span.is_finite() && span > 0.0) {
        return 1.0;
    }
    let e = (span / 8.0).log10().floor();
    for k in [e - 1.0, e, e + 1.0, e + 2.0] {
        let p = 10f64.powf(k);
        for m in [1.0, 2.0, 5.0] {
            let s = m * p;
            if s.is_finite() && s > 0.0 && (span / s - 1e-9).ceil() <= 8.0 {
                return s;
            }
        }
    }
    span
}

/// A positive finite delta guaranteed to move `anchor` in `f64` (even at huge magnitudes like
/// `1e20` where `anchor + 1.0 == anchor`).
pub(crate) fn fallback_delta(anchor: f64, fix_step: Option<f64>) -> f64 {
    let base = fix_step.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(1.0);
    let min_rel = (anchor.abs() * 1e-6).max(1e-12);
    let d = base.max(min_rel);
    if d.is_finite() && d > 0.0 { d } else { 1.0 }
}

/// Picks a linear axis scale covering `lo..=hi`, honouring any explicit limits (`min`, `max`)
/// and `major_unit` set on `axis`. When all three are `None`, behaves identically to [`nice_scale`].
pub fn nice_scale_with(lo: f64, hi: f64, force_zero: bool, axis: &ChartAxis) -> Scale {
    let fix_min = axis.min.filter(|v| v.is_finite()).map(clean);
    let fix_max = axis.max.filter(|v| v.is_finite()).map(clean);
    let fix_step = axis.major_unit.filter(|v| v.is_finite() && *v > 0.0).map(clean);
    if fix_min.is_none() && fix_max.is_none() && fix_step.is_none() {
        return nice_scale(lo, hi, force_zero);
    }
    // Degenerate fixed bounds (`min >= max`) fall back to automatic bounds (keeping any valid step).
    let (fix_min, fix_max) = match (fix_min, fix_max) {
        (Some(a), Some(b)) if a >= b => (None, None),
        pair => pair,
    };
    let (mut dlo, mut dhi) = (clean(lo), clean(hi));
    if dlo > dhi {
        std::mem::swap(&mut dlo, &mut dhi);
    }
    let snap_zero = |v: f64, step: f64| if v.abs() < step * 1e-9 { 0.0 } else { v };
    match (fix_min, fix_max) {
        (Some(min), Some(max)) => {
            let span = max - min;
            let step = fix_step.unwrap_or_else(|| nice_step_for_span(span));
            Scale { min, max, step }
        }
        (Some(min), None) => {
            let include_zero = min < 0.0 && (force_zero || (dhi < 0.0 && dhi > dlo.max(min) * 5.0 / 6.0));
            let base_hi = if include_zero { dhi.max(0.0) } else { dhi };
            let raw_hi = if base_hi > min {
                if base_hi == 0.0 && include_zero { 0.0 } else { base_hi + (base_hi - min) * 0.05 }
            } else {
                min + fallback_delta(min, fix_step)
            };
            let raw_hi = if min < 0.0 && base_hi <= 0.0 { raw_hi.min(0.0) } else { raw_hi };
            let raw_hi = if raw_hi.is_finite() && raw_hi > min { raw_hi } else { min + fallback_delta(min, None) };
            let span = (raw_hi - min).max(1e-12);
            let step = fix_step.unwrap_or_else(|| nice_step_for_span(span));
            let intervals = ((raw_hi - min) / step - 1e-9).ceil().max(1.0);
            let mut max = snap_zero(min + intervals * step, step);
            if min < 0.0 && base_hi <= 0.0 {
                max = max.min(0.0);
            }
            if max.is_finite() && max > min {
                Scale { min, max, step }
            } else {
                let step = if step.is_finite() && step > 0.0 { step } else { nice_step_for_span(raw_hi - min) };
                Scale { min, max: raw_hi, step }
            }
        }
        (None, Some(max)) => {
            let include_zero = max > 0.0 && (force_zero || (dlo > 0.0 && dlo < dhi.min(max) * 5.0 / 6.0));
            let base_lo = if include_zero { dlo.min(0.0) } else { dlo };
            let raw_lo = if base_lo < max {
                if base_lo == 0.0 && include_zero { 0.0 } else { base_lo - (max - base_lo) * 0.05 }
            } else {
                max - fallback_delta(max, fix_step)
            };
            let raw_lo = if max > 0.0 && base_lo >= 0.0 { raw_lo.max(0.0) } else { raw_lo };
            let raw_lo = if raw_lo.is_finite() && raw_lo < max { raw_lo } else { max - fallback_delta(max, None) };
            let span = (max - raw_lo).max(1e-12);
            let step = fix_step.unwrap_or_else(|| nice_step_for_span(span));
            let mut min = if fix_step.is_none() {
                let aligned = snap_zero((raw_lo / step + 1e-9).floor() * step, step);
                if aligned.is_finite() && aligned < max {
                    aligned
                } else {
                    let intervals = ((max - raw_lo) / step - 1e-9).ceil().max(1.0);
                    snap_zero(max - intervals * step, step)
                }
            } else {
                let intervals = ((max - raw_lo) / step - 1e-9).ceil().max(1.0);
                snap_zero(max - intervals * step, step)
            };
            if max > 0.0 && base_lo >= 0.0 {
                min = min.max(0.0);
            }
            if min.is_finite() && max > min {
                Scale { min, max, step }
            } else {
                let step = if step.is_finite() && step > 0.0 { step } else { nice_step_for_span(max - raw_lo) };
                Scale { min: raw_lo, max, step }
            }
        }
        (None, None) => {
            let auto = nice_scale(dlo, dhi, force_zero);
            let Some(step) = fix_step else { return auto };
            let base_lo = if force_zero || auto.min == 0.0 { dlo.min(0.0) } else { dlo };
            let base_hi = if force_zero || auto.max == 0.0 { dhi.max(0.0) } else { dhi };
            let mut min = snap_zero((base_lo / step + 1e-9).floor() * step, step);
            let mut max = snap_zero((base_hi / step - 1e-9).ceil() * step, step);
            if !(min.is_finite() && max.is_finite()) {
                return auto;
            }
            if max <= min {
                max = min + fallback_delta(min, Some(step));
            }
            if min == base_lo && base_lo < 0.0 {
                let shifted = snap_zero(min - step, step);
                if shifted.is_finite() && shifted < min {
                    min = shifted;
                }
            }
            if !(min.is_finite() && max.is_finite() && max > min) {
                return auto;
            }
            Scale { min, max, step }
        }
    }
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
        Fmt { general, fmt: NumberFormat::parse_cached(if general { "General" } else { code }) }
    }
    /// Formats `v`; `step` fixes the decimals for General (e.g. histogram bin edges).
    pub fn format(&self, v: f64, step: Option<f64>) -> String {
        self.format_inner(v, step, false)
    }

    /// Formats an axis tick value `v` with tick interval `step`: keeps full General precision for
    /// off-grid fixed axis ticks (e.g. `min = 0.25` with `step = 0.1`) while rounding on-grid
    /// floating-point noise cleanly.
    pub fn format_tick(&self, v: f64, step: f64) -> String {
        self.format_inner(v, Some(step), true)
    }

    fn format_inner(&self, v: f64, step: Option<f64>, preserve_off_grid: bool) -> String {
        let mut v = clean(v);
        if let Some(s) = step
            && s > 0.0
            && (v / s).abs() < 1e-9
        {
            v = 0.0;
        }
        if self.general {
            return general_text(v, step, preserve_off_grid);
        }
        let mut t = format_value(&Value::Number(v), &self.fmt, DateSystem::D1900).text;
        if t.chars().count() > 40 {
            t = t.chars().take(40).collect();
        }
        t
    }
}

fn general_text(v: f64, step: Option<f64>, preserve_off_grid: bool) -> String {
    if v == 0.0 {
        return "0".into();
    }
    match step {
        Some(s) if s.is_finite() && s > 0.0 && v.abs() < 1e11 && v.abs() >= 1e-9 => {
            let d = (-s.log10().floor()).clamp(0.0, 10.0) as usize;
            let scale = 10f64.powi(d as i32);
            let rounded = (v * scale).round() / scale;
            let tol = (s * 1e-9).max(8.0 * f64::EPSILON * v.abs()).min(s * 1e-3);
            if !preserve_off_grid || (v - rounded).abs() <= tol {
                let t = format!("{:.*}", d, if preserve_off_grid { rounded } else { v });
                if t.trim_start_matches('-').chars().all(|c| c == '0' || c == '.') { "0".into() } else { t }
            } else {
                number_to_text(v)
            }
        }
        _ => number_to_text(v),
    }
}

/// Formats a number with a format code (General shows up to the precision implied by `step`).
pub fn format_number(v: f64, code: &str, step: Option<f64>) -> String {
    Fmt::new(code).format(v, step)
}
