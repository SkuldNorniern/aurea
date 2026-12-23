//! Choosing where the gridlines and labels go.

use super::scale::{Range, Scale};

/// One gridline, with the text that goes beside it.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Tick {
    /// Where the tick sits, in data values.
    pub value: f64,
    /// What to write next to it.
    pub label: String,
    /// Whether this one gets a label and a heavier line.
    pub major: bool,
}

/// How ticks are chosen for an axis.
///
/// ```
/// use aurea::ui::widget::graph::{Range, Scale, TickPlan};
/// let plan = TickPlan::default().target(5).suffix(" V");
/// let ticks = plan.ticks(Range::new(0.0, 10.0), Scale::Linear);
/// assert!(ticks.iter().any(|t| t.major && t.value == 0.0));
/// assert!(ticks.iter().any(|t| t.major && t.value == 10.0));
/// ```
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct TickPlan {
    /// Roughly how many major ticks to aim for.
    pub target: usize,
    /// Minor ticks between each pair of major ones.
    pub minor_per_major: usize,
    /// Fixed decimal places for labels.
    pub decimals: Option<usize>,
    /// Appended to every label, e.g. a unit.
    pub suffix: String,
    /// Divide the range into exactly this many even parts instead of picking round numbers.
    pub even_divisions: Option<usize>,
    /// Write labels with an engineering prefix, so 0.0005 s reads as 500 µs rather than a row of
    /// zeroes.
    pub engineering: bool,
}

impl Default for TickPlan {
    fn default() -> Self {
        Self {
            target: 6,
            minor_per_major: 0,
            decimals: None,
            suffix: String::new(),
            even_divisions: None,
            engineering: false,
        }
    }
}

impl TickPlan {
    /// Aims for `target` major ticks.
    pub fn target(mut self, target: usize) -> Self {
        self.target = target;
        self
    }

    /// Old name of [`target`](Self::target).
    #[deprecated(since = "0.2.0", note = "use `target`")]
    pub fn with_target(self, target: usize) -> Self {
        self.target(target)
    }

    /// Puts `count` minor ticks between major ones.
    pub fn minor(mut self, count: usize) -> Self {
        self.minor_per_major = count;
        self
    }

    /// Old name of [`minor`](Self::minor).
    #[deprecated(since = "0.2.0", note = "use `minor`")]
    pub fn with_minor(self, count: usize) -> Self {
        self.minor(count)
    }

    /// Fixes how many decimals every label carries.
    pub fn decimals(mut self, decimals: usize) -> Self {
        self.decimals = Some(decimals);
        self
    }

    /// Old name of [`decimals`](Self::decimals).
    #[deprecated(since = "0.2.0", note = "use `decimals`")]
    pub fn with_decimals(self, decimals: usize) -> Self {
        self.decimals(decimals)
    }

    /// Appends `suffix` to every label.
    pub fn suffix(mut self, suffix: impl Into<String>) -> Self {
        self.suffix = suffix.into();
        self
    }

    /// Old name of [`suffix`](Self::suffix).
    #[deprecated(since = "0.2.0", note = "use `suffix`")]
    pub fn with_suffix(self, suffix: impl Into<String>) -> Self {
        self.suffix(suffix)
    }

    /// Divides the range into `count` even parts, the way a graticule is ruled.
    pub fn even_divisions(mut self, count: usize) -> Self {
        self.even_divisions = Some(count);
        self
    }

    /// Old name of [`even_divisions`](Self::even_divisions).
    #[deprecated(since = "0.2.0", note = "use `even_divisions`")]
    pub fn with_even_divisions(self, count: usize) -> Self {
        self.even_divisions(count)
    }

    /// Writes labels with an engineering prefix (n, µ, m, k, M, G).
    pub fn engineering(mut self, engineering: bool) -> Self {
        self.engineering = engineering;
        self
    }

    /// Old name of [`engineering`](Self::engineering).
    #[deprecated(since = "0.2.0", note = "use `engineering`")]
    pub fn with_engineering(self, engineering: bool) -> Self {
        self.engineering(engineering)
    }

    /// Works out the ticks for `range` under `scale`.
    pub fn ticks(&self, range: Range, scale: Scale) -> Vec<Tick> {
        match scale {
            Scale::Linear => self.linear_ticks(range),
            Scale::Log10 => self.log_ticks(range),
        }
    }

    fn linear_ticks(&self, range: Range) -> Vec<Tick> {
        if range.is_degenerate() {
            return Vec::new();
        }
        if let Some(count) = self.even_divisions {
            return self.even_ticks(range, count);
        }
        if self.target == 0 {
            return Vec::new();
        }
        let (lo, hi) = ordered(range);
        let step = nice_step((hi - lo) / super::numeric::count_to_f64(self.target));
        if step <= 0.0 || !step.is_finite() {
            return Vec::new();
        }

        let decimals = self.decimals.unwrap_or_else(|| decimals_for(step));
        let minor_step = self.minor_step(step);

        let mut ticks = Vec::new();
        let first = (lo / step).ceil();
        let count = ((hi - lo) / step).ceil();
        if !count.is_finite() || count > MAX_TICKS {
            return Vec::new();
        }

        let mut i = 0.0;
        loop {
            let value = (first + i) * step;
            if value > hi + step * 1e-9 {
                break;
            }
            if value >= lo - step * 1e-9 {
                ticks.push(Tick {
                    value,
                    label: self.format(value, decimals, step),
                    major: true,
                });
                self.push_minor(&mut ticks, value, minor_step, lo, hi);
            }
            i += 1.0;
        }
        ticks
    }

    fn even_ticks(&self, range: Range, count: usize) -> Vec<Tick> {
        if count == 0 || super::numeric::count_to_f64(count) > MAX_TICKS {
            return Vec::new();
        }
        let (lo, hi) = ordered(range);
        let step = (hi - lo) / super::numeric::count_to_f64(count);
        let decimals = self.decimals.unwrap_or_else(|| decimals_for(step));

        let mut ticks = Vec::with_capacity(count + 1);
        for i in 0..=count {
            let value = step.mul_add(super::numeric::count_to_f64(i), lo);
            ticks.push(Tick {
                value,
                label: self.format(value, decimals, step),
                major: true,
            });
            if i < count {
                self.push_minor(&mut ticks, value, self.minor_step(step), lo, hi);
            }
        }
        ticks
    }

    fn push_minor(&self, ticks: &mut Vec<Tick>, major: f64, minor_step: f64, lo: f64, hi: f64) {
        if minor_step <= 0.0 {
            return;
        }
        for m in 1..=self.minor_per_major {
            let value = minor_step.mul_add(super::numeric::count_to_f64(m), major);
            if value > hi || value < lo {
                continue;
            }
            ticks.push(Tick {
                value,
                label: String::new(),
                major: false,
            });
        }
    }

    fn minor_step(&self, step: f64) -> f64 {
        if self.minor_per_major == 0 {
            return 0.0;
        }
        step / super::numeric::count_to_f64(self.minor_per_major + 1)
    }

    fn log_ticks(&self, range: Range) -> Vec<Tick> {
        if range.min <= 0.0 || range.max <= 0.0 || range.is_degenerate() {
            return Vec::new();
        }
        let (lo, hi) = ordered(range);
        let first = lo.log10().floor();
        let last = hi.log10().ceil();
        if !first.is_finite() || !last.is_finite() || last - first > MAX_TICKS {
            return Vec::new();
        }

        let decimals = self.decimals;
        let mut ticks = Vec::new();
        let mut decade = first;
        while decade <= last {
            let base = 10f64.powf(decade);
            if base >= lo && base <= hi {
                ticks.push(Tick {
                    value: base,
                    label: self.format(base, decimals.unwrap_or_else(|| decimals_for(base)), base),
                    major: true,
                });
            }
            if self.minor_per_major > 0 {
                for m in 2..=9 {
                    let value = base * f64::from(m);
                    if value >= lo && value <= hi {
                        ticks.push(Tick {
                            value,
                            label: String::new(),
                            major: false,
                        });
                    }
                }
            }
            decade += 1.0;
        }
        ticks
    }

    fn format(&self, value: f64, decimals: usize, step: f64) -> String {
        self.write(value, decimals, step, self.decimals)
    }

    /// `value` as the readout writes it: `decimals` places, or `fixed`, with the labels' prefix
    /// and suffix.
    pub(crate) fn readout(&self, value: f64, decimals: usize, fixed: Option<usize>) -> String {
        let step = 10f64.powi(-i32::try_from(decimals).unwrap_or(i32::MAX));
        self.write(value, fixed.unwrap_or(decimals), step, fixed)
    }

    fn write(&self, value: f64, decimals: usize, step: f64, fixed: Option<usize>) -> String {
        let value = if value == 0.0 { 0.0 } else { value };
        if self.engineering {
            let (scaled, prefix) = engineering(value);
            let factor = if scaled == 0.0 { 1.0 } else { value / scaled };
            let decimals = fixed.unwrap_or_else(|| decimals_for(step / factor));
            let mut text = format!("{scaled:.decimals$}");
            if text.contains('.') {
                text.truncate(text.trim_end_matches('0').trim_end_matches('.').len());
            }
            text.push_str(prefix);
            text.push_str(&self.suffix);
            return text;
        }
        format!("{value:.decimals$}{}", self.suffix)
    }
}

pub(crate) fn engineering(value: f64) -> (f64, &'static str) {
    const STEPS: [(f64, &str); 7] = [
        (1e9, "G"),
        (1e6, "M"),
        (1e3, "k"),
        (1.0, ""),
        (1e-3, "m"),
        (1e-6, "µ"),
        (1e-9, "n"),
    ];
    let magnitude = value.abs();
    if magnitude == 0.0 || !magnitude.is_finite() {
        return (0.0, "");
    }
    for (factor, prefix) in STEPS {
        if magnitude >= factor {
            return (value / factor, prefix);
        }
    }
    (value / 1e-9, "n")
}

const MAX_TICKS: f64 = 10_000.0;

fn ordered(range: Range) -> (f64, f64) {
    if range.min <= range.max {
        (range.min, range.max)
    } else {
        (range.max, range.min)
    }
}

fn nice_step(raw: f64) -> f64 {
    if raw <= 0.0 || !raw.is_finite() {
        return 0.0;
    }
    let magnitude = decade_below(raw);
    let normalised = raw / magnitude;
    let stepped = if normalised <= 1.0 {
        1.0
    } else if normalised <= 2.0 {
        2.0
    } else if normalised <= 5.0 {
        5.0
    } else {
        10.0
    };
    stepped * magnitude
}

/// `10^e`, built by repeated multiply so it is exact up to `1e22`. Libm `pow` can be an ulp off.
fn exact_pow10(e: i32) -> f64 {
    let mut p = 1.0_f64;
    for _ in 0..e.unsigned_abs().min(400) {
        p *= 10.0;
    }
    if e < 0 { 1.0 / p } else { p }
}

/// The largest power of ten at or below `raw`, which must be positive and finite.
fn decade_below(raw: f64) -> f64 {
    #[allow(clippy::cast_possible_truncation)]
    let mut e = raw.log10().floor().clamp(-400.0, 400.0) as i32;
    while exact_pow10(e) > raw {
        e -= 1;
    }
    while exact_pow10(e + 1) <= raw {
        e += 1;
    }
    exact_pow10(e)
}

fn decimals_for(step: f64) -> usize {
    if step <= 0.0 || !step.is_finite() {
        return 0;
    }
    let exponent = step.log10().floor();
    if exponent >= 0.0 {
        0
    } else {
        super::numeric::f64_to_count((-exponent).clamp(0.0, 9.0).round())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(ticks: &[Tick]) -> Vec<f64> {
        ticks.iter().filter(|t| t.major).map(|t| t.value).collect()
    }

    #[test]
    fn steps_round_to_one_two_or_five() {
        assert_eq!(nice_step(1.0), 1.0);
        assert_eq!(nice_step(1.5), 2.0);
        assert_eq!(nice_step(3.0), 5.0);
        assert_eq!(nice_step(7.0), 10.0);
        assert!((nice_step(0.03) - 0.05).abs() < 1e-12);
        assert!((nice_step(230.0) - 500.0).abs() < 1e-9);
    }

    #[test]
    fn exact_powers_of_ten_are_bitwise_exact() {
        assert_eq!(exact_pow10(-1).to_bits(), 0.1f64.to_bits());
        assert_eq!(exact_pow10(-7).to_bits(), 1e-7f64.to_bits());
        assert_eq!(exact_pow10(22).to_bits(), 1e22f64.to_bits());
        assert_eq!(exact_pow10(0), 1.0);
    }

    #[test]
    fn exact_powers_normalise_to_one_two_or_five() {
        for (raw, expected) in [(0.2, 2.0), (2.0, 2.0), (0.05, 5.0), (1e-7, 1.0)] {
            assert_eq!(raw / decade_below(raw), expected, "raw {raw}");
            assert_eq!(nice_step(raw).to_bits(), raw.to_bits(), "raw {raw}");
        }
    }

    #[test]
    fn a_zero_or_bad_step_is_rejected() {
        assert_eq!(nice_step(0.0), 0.0);
        assert_eq!(nice_step(-1.0), 0.0);
        assert_eq!(nice_step(f64::NAN), 0.0);
    }

    #[test]
    fn ticks_land_on_round_numbers() {
        let plan = TickPlan::default().target(5);
        let ticks = plan.ticks(Range::new(0.0, 10.0), Scale::Linear);

        assert_eq!(values(&ticks), vec![0.0, 2.0, 4.0, 6.0, 8.0, 10.0]);
        assert_eq!(ticks[0].label, "0");
    }

    #[test]
    fn ticks_stay_inside_an_awkward_range() {
        let plan = TickPlan::default().target(4);
        let ticks = plan.ticks(Range::new(-3.3, 7.1), Scale::Linear);

        for tick in &ticks {
            assert!(
                tick.value >= -3.3 - 1e-9 && tick.value <= 7.1 + 1e-9,
                "{} escaped the range",
                tick.value
            );
        }
        assert!(!ticks.is_empty());
    }

    #[test]
    fn a_flat_range_has_no_ticks() {
        let plan = TickPlan::default();
        assert!(plan.ticks(Range::new(5.0, 5.0), Scale::Linear).is_empty());
        assert!(
            plan.ticks(Range::new(f64::NAN, 1.0), Scale::Linear)
                .is_empty()
        );
    }

    #[test]
    fn a_target_of_zero_has_no_ticks() {
        let plan = TickPlan::default().target(0);
        assert!(plan.ticks(Range::new(0.0, 10.0), Scale::Linear).is_empty());
    }

    #[test]
    fn minor_ticks_sit_between_the_major_ones_and_carry_no_label() {
        let plan = TickPlan::default().target(5).minor(1);
        let ticks = plan.ticks(Range::new(0.0, 10.0), Scale::Linear);

        let minors: Vec<f64> = ticks.iter().filter(|t| !t.major).map(|t| t.value).collect();
        assert!(minors.contains(&1.0), "got {minors:?}");
        assert!(
            ticks
                .iter()
                .filter(|t| !t.major)
                .all(|t| t.label.is_empty())
        );
    }

    #[test]
    fn labels_get_enough_decimals_to_stay_apart() {
        let plan = TickPlan::default().target(5);
        let ticks = plan.ticks(Range::new(0.0, 1.0), Scale::Linear);

        let labels: Vec<&str> = ticks.iter().map(|t| t.label.as_str()).collect();
        assert!(labels.contains(&"0.2"), "got {labels:?}");
    }

    #[test]
    fn negative_zero_is_written_as_zero() {
        let plan = TickPlan::default().target(4);
        let ticks = plan.ticks(Range::new(-1.0, 1.0), Scale::Linear);
        assert!(!ticks.iter().any(|t| t.label.starts_with("-0.0")));
        assert!(!ticks.iter().any(|t| t.label == "-0"));
    }

    #[test]
    fn even_divisions_cut_the_range_into_equal_parts() {
        let plan = TickPlan::default().even_divisions(4);
        let ticks = plan.ticks(Range::new(0.0, 10.0), Scale::Linear);

        assert_eq!(values(&ticks), vec![0.0, 2.5, 5.0, 7.5, 10.0]);
    }

    #[test]
    fn zero_even_divisions_gives_no_ticks() {
        let plan = TickPlan::default().even_divisions(0);
        assert!(plan.ticks(Range::new(0.0, 10.0), Scale::Linear).is_empty());
    }

    #[test]
    fn engineering_picks_the_right_range() {
        assert_eq!(engineering(0.0), (0.0, ""));
        assert_eq!(engineering(1500.0), (1.5, "k"));
        assert_eq!(engineering(0.5), (500.0, "m"));
        assert_eq!(engineering(2.0), (2.0, ""));
    }

    #[test]
    fn engineering_keeps_the_sign() {
        let (value, prefix) = engineering(-0.002);
        assert!(value < 0.0, "got {value}{prefix}");
        assert_eq!(prefix, "m");
    }

    #[test]
    fn something_smaller_than_a_nanosecond_still_gets_a_label() {
        let (_, prefix) = engineering(1e-12);
        assert_eq!(prefix, "n");
    }

    #[test]
    fn log_ticks_sit_on_the_decades() {
        let plan = TickPlan::default();
        let ticks = plan.ticks(Range::new(1.0, 1000.0), Scale::Log10);
        assert_eq!(values(&ticks), vec![1.0, 10.0, 100.0, 1000.0]);
    }

    #[test]
    fn log_minor_ticks_fill_the_decade() {
        let plan = TickPlan::default().minor(8);
        let ticks = plan.ticks(Range::new(1.0, 10.0), Scale::Log10);

        let minors: Vec<f64> = ticks.iter().filter(|t| !t.major).map(|t| t.value).collect();
        assert!(
            minors.contains(&2.0) && minors.contains(&9.0),
            "got {minors:?}"
        );
    }

    #[test]
    fn a_log_axis_through_zero_has_no_ticks() {
        let plan = TickPlan::default();
        assert!(plan.ticks(Range::new(0.0, 100.0), Scale::Log10).is_empty());
        assert!(plan.ticks(Range::new(-5.0, 100.0), Scale::Log10).is_empty());
    }

    #[test]
    fn an_absurd_tick_count_is_refused() {
        let plan = TickPlan::default().target(100_000_000);
        assert!(plan.ticks(Range::new(0.0, 1e9), Scale::Linear).is_empty());
    }

    #[test]
    fn engineering_labels_keep_ticks_apart() {
        let plan = TickPlan::default()
            .even_divisions(8)
            .engineering(true)
            .suffix("V");
        let labels: Vec<String> = plan
            .ticks(Range::new(-2.0, 2.0), Scale::Linear)
            .into_iter()
            .map(|t| t.label)
            .collect();
        let mut seen = labels.clone();
        seen.dedup();
        assert_eq!(seen, labels, "two ticks share a label: {labels:?}");
        assert!(labels.contains(&"1.5V".to_owned()), "{labels:?}");
        assert!(labels.contains(&"500mV".to_owned()), "{labels:?}");
    }
}
