// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

fn summary(ratios: &[f64]) -> Interval {
    let logs: Vec<_> = ratios.iter().map(|r| r.ln()).collect();
    Interval::summarize(&logs).unwrap()
}

#[test]
fn critical_values_have_five_percent_in_the_tails() {
    // Independent Simpson integration of Student's t. Advance the
    // density normalizer by two degrees using the gamma recurrence.
    for freedom in (1..=40).chain([60, 120, 500]) {
        let n = freedom as f64;
        let mut scale = if freedom % 2 == 1 {
            1.0 / std::f64::consts::PI
        } else {
            1.0 / 8.0_f64.sqrt()
        };
        for f in (1 + usize::from(freedom % 2 == 0)..freedom).step_by(2) {
            let k = f as f64;
            scale *= (k + 1.0) / (k * (k + 2.0)).sqrt();
        }
        let density = |x: f64| scale * (1.0 + x * x / n).powf(-(n + 1.0) / 2.0);
        let width = critical(freedom) / 4000.0;
        let mut integral = density(0.0) + density(critical(freedom));
        for i in 1..4000 {
            integral += if i % 2 == 1 { 4.0 } else { 2.0 } * density(f64::from(i) * width);
        }
        let inside = 2.0 * integral * width / 3.0;
        assert!((inside - 0.95).abs() < 2e-5, "df {freedom}: {inside}");
        assert!(critical(freedom + 1) < critical(freedom));
    }
    assert!((critical(120) - 1.979930).abs() < 0.00005);
}

#[test]
fn symmetric_log_ratios_and_published_seven_round_intervals() {
    let d = 1.1_f64.ln();
    let centered = Interval::summarize(&[-d, 0.0, d]).unwrap();
    assert_eq!(centered.ratio, 1.0);
    assert!((centered.high - (4.302653 * d / 3.0_f64.sqrt()).exp()).abs() < 1e-12);
    // Independent published intervals from #2128.
    for (ratios, expected) in [
        (
            [1.135, 1.088, 1.207, 1.146, 1.188, 1.168, 1.145],
            [1.153, 1.118, 1.190],
        ),
        (
            [0.830, 0.899, 0.847, 0.815, 0.781, 0.790, 0.821],
            [0.825, 0.791, 0.862],
        ),
    ] {
        let result = summary(&ratios);
        for (actual, want) in [result.ratio, result.low, result.high]
            .into_iter()
            .zip(expected)
        {
            assert!((actual - want).abs() < 0.0011);
        }
        let inverse = summary(&ratios.map(|r| 1.0 / r));
        assert!((result.high * inverse.low - 1.0).abs() < 1e-12);
        assert!((result.high / result.ratio - result.half_width).abs() < 1e-12);
    }
}

#[test]
fn readings_use_exact_bounds_before_display_rounding() {
    let series = summary(&[1.10, 1.11, 1.10, 1.12, 1.11]);
    let read = |value| series.reading(value).unwrap()["reading"].clone();
    assert_eq!(read(series.low), "reached");
    assert_eq!(read(series.low + 1e-9), "undecided");
    assert_eq!(read(series.high), "undecided");
    assert_eq!(read(series.high + 1e-9), "not_reached");
    assert_eq!(rounded(series.low), rounded(series.low + 1e-9));
    assert_eq!(series.report()["round_min"], 1.10);
    assert_eq!(series.report()["round_max"], 1.12);
    assert!(series.reading(f64::MAX).is_err());
    let noisy = summary(&[0.93, 1.09, 0.95, 0.98]);
    assert!(noisy.ratio < 1.02);
    assert_eq!(noisy.reading(1.02).unwrap()["reading"], "undecided");
}

#[test]
fn resolution_uses_the_t_value_for_each_candidate_count() {
    let series = summary(&[0.97, 1.03, 1.00, 0.98, 1.02]);
    let n = series.resolve(1.03).unwrap()["rounds_at_this_spread"]
        .as_u64()
        .unwrap() as usize;
    let fits = |count| critical(count - 1) * series.spread / (count as f64).sqrt() <= 1.03_f64.ln();
    assert!(fits(n) && !fits(n - 1));
    assert!(series.resolve(1.000000001).unwrap()["rounds_at_this_spread"].is_null());
}

#[test]
fn the_interval_leaves_out_one_only_past_the_stated_smallest_difference() {
    let ratios = [0.97, 1.03, 1.00, 0.98, 1.02];
    let series = summary(&ratios);
    // Scaling every round moves the estimate and keeps the spread.
    let apart = |estimate: f64| {
        let moved = summary(&ratios.map(|r| r * estimate / series.ratio));
        assert!((moved.half_width - series.half_width).abs() < 1e-12);
        moved.low > 1.0 || moved.high < 1.0
    };
    let (above, below) = (series.half_width, series.half_width.recip());
    assert!(apart(above * 1.000001) && !apart(above / 1.000001));
    assert!(apart(below / 1.000001) && !apart(below * 1.000001));
    assert_eq!(
        series.smallest_difference(),
        json!({"above":rounded(above),"below":rounded(below)})
    );
    // Three rounds a tenth apart: exp(4.302653 * ln(1.1) / sqrt(3)).
    let wide = summary(&[1.0 / 1.1, 1.0, 1.1]).smallest_difference();
    assert_eq!(wide, json!({"above":1.2671,"below":0.7892}));
}
