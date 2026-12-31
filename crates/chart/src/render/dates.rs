//! A date axis (`c:dateAx`, ECMA-376 Part 1 §21.2.2.39) has one slot for each base time unit
//! (§21.2.2.18) from the earliest date on, and each category stands at its date.

use std::borrow::Cow;

use gridcraft_core::DateSystem;
use gridcraft_core::date::{datetime_from_serial, days_in_month_in, serial_from_ymd};
use gridcraft_model::TimeUnit;

use super::legend::cat_label;
use super::{Chart, ChartData, Fmt};

/// The date system of the dates in `SeriesData::x`.
const SYSTEM: DateSystem = DateSystem::D1900;

pub(super) struct Dates {
    base: TimeUnit,
    /// The earliest date.
    first: f64,
    /// Slot of each category, in ascending order.
    pub(super) at: Vec<usize>,
    /// Slots up to the latest date.
    pub(super) slots: usize,
    /// Distance between labels: the major unit (§21.2.2.103), else one base unit.
    step: (i64, TimeUnit),
    fmt: Fmt,
}

impl Dates {
    /// `None` for a text axis, and for a date axis whose categories `resolve` found no dates in.
    pub(super) fn new(chart: &Chart, data: &ChartData) -> Option<Self> {
        let axis = chart.date_axis?;
        let series = data.series.first()?;
        let (x, format) = (series.x.as_ref()?, series.date_format.as_ref()?);
        let base = axis.base.unwrap_or_default();
        let first = (*x.first()?)?.floor();
        let start = units(base, first)?;
        let at = x.iter().map(|d| usize::try_from(units(base, (*d)?)? - start).ok()).collect::<Option<Vec<usize>>>()?;
        let slots = at.iter().max()? + 1;
        let unit = axis.major_unit.unwrap_or(base);
        // A major unit shorter than the base unit has no slots of its own.
        let step = if unit < base { (1, base) } else { ((axis.major.unwrap_or(1.0).round() as i64).clamp(1, 1_000_000), unit) };
        Some(Dates { base, first, at, slots, step, fmt: Fmt::new(format) })
    }

    /// The date `n` units after the first one, on the last day of a month that is too short for it.
    fn date(&self, n: i64, unit: TimeUnit) -> Option<f64> {
        let months = match unit {
            TimeUnit::Days => return Some(self.first + n as f64),
            TimeUnit::Months => n,
            TimeUnit::Years => n.checked_mul(12)?,
        };
        let months = units(TimeUnit::Months, self.first)?.checked_add(months)?;
        let (year, month) = (months.div_euclid(12), months.rem_euclid(12) + 1);
        let last = days_in_month_in(SYSTEM, i32::try_from(year).ok()?, u32::try_from(month).ok()?);
        let day = datetime_from_serial(SYSTEM, self.first)?.day.min(last);
        serial_from_ymd(SYSTEM, year, month, i64::from(day))
    }

    /// The label of `slot`: its first category's, or the date of a slot without one.
    pub(super) fn label<'a>(&self, data: &'a ChartData, slot: usize) -> Cow<'a, str> {
        let j = self.at.partition_point(|s| *s < slot);
        if self.at.get(j) == Some(&slot) {
            return cat_label(data, j);
        }
        let date = i64::try_from(slot).ok().and_then(|n| self.date(n, self.base));
        Cow::Owned(date.map(|d| self.fmt.format(d, None)).unwrap_or_default())
    }

    /// Which of `slots` slots get a label, when a label takes the width of `need` slots: whole
    /// steps from the first date on, as many as the width asks for.
    pub(super) fn labelled(&self, slots: usize, need: f32) -> Vec<usize> {
        let (n, unit) = self.step;
        // Slots in the shortest step.
        let len = n * match (self.base, unit) {
            (TimeUnit::Days, TimeUnit::Months) => 28,
            (TimeUnit::Days, TimeUnit::Years) => 365,
            (TimeUnit::Months, TimeUnit::Years) => 12,
            _ => 1,
        };
        let n = n * ((need / len as f32).ceil() as i64).clamp(1, slots.max(1) as i64);
        let start = units(self.base, self.first);
        let slot = |i: i64| usize::try_from(units(self.base, self.date(i * n, unit)?)? - start?).ok();
        (0..).map_while(slot).take_while(|s| *s < slots).collect()
    }
}

/// `unit`s from the year 0 to the date `serial`; `None` outside the calendar.
fn units(unit: TimeUnit, serial: f64) -> Option<i64> {
    let d = datetime_from_serial(SYSTEM, serial)?;
    Some(match unit {
        TimeUnit::Days => serial.floor() as i64,
        TimeUnit::Months => i64::from(d.year) * 12 + i64::from(d.month) - 1,
        TimeUnit::Years => i64::from(d.year),
    })
}
