// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

fn mark(mono: u64, raw: u64) -> Mark {
    Mark {
        monotonic_before_ns: mono,
        monotonic_after_ns: mono + 10,
        raw_ns: raw,
    }
}

fn samples(mono_end: u64, work_end: u64, margin: u64) -> (Reading, Work, Reading) {
    let (m, r) = (50 * NANO, 80 * NANO);
    let first = Reading {
        before: mark(m, r),
        after: mark(m + margin, r + margin),
        qpc_hz: 10_000_000,
        qpc_ticks: 123_000_000,
    };
    let work = Work {
        before: mark(m + NANO, r + NANO),
        after: mark(m + work_end, r + 9 * NANO),
    };
    let last = Reading {
        before: mark(m + mono_end - margin, r + 10 * NANO - margin),
        after: mark(m + mono_end, r + 10 * NANO),
        qpc_hz: 10_000_000,
        qpc_ticks: 223_000_000,
    };
    (first, work, last)
}

#[test]
fn exact_crossed_bounds_with_distinct_epochs_and_a_ten_second_native_interval() {
    let (first, work, last) = samples(10 * NANO, 9 * NANO, 1_000_000);
    let result = analyse(first, work, last, &tolerance("0.1").unwrap()).unwrap();
    assert_eq!(result.verdict, Verdict::Agree);
    assert_eq!(
        result.elapsed,
        json!({
            "qpc_ticks":[99_999_998,100_000_002],
            "monotonic_ns":[9_998_000_008u64,9_999_999_992u64],
            "raw_ns":[9_997_999_998u64,10_000_000_002u64],
            "work_monotonic_ns":[7_999_999_988u64,8_000_000_012u64],
            "work_raw_ns":[7_999_999_998u64,8_000_000_002u64],
        })
    );
    // At 10 MHz the numerical percentage is elapsed ns / QPC ticks.
    for (name, lower, upper) in [
        (
            "monotonic_to_qpc",
            "4999000004/50000001",
            "4999999996/49999999",
        ),
        ("raw_to_qpc", "1666333333/16666667", "5000000001/49999999"),
        (
            "work_monotonic_to_raw",
            "399999999400/4000000001",
            "400000000600/3999999999",
        ),
    ] {
        assert_eq!(result.ratios[name]["lower_percent"], lower);
        assert_eq!(result.ratios[name]["upper_percent"], upper);
    }
}

#[test]
fn compensation_in_the_outer_margins_cannot_hide_a_slow_work_clock() {
    for (outer, verdict) in [(9 * NANO, "disagree"), (10 * NANO, "agree")] {
        let (first, work, last) = samples(outer, 8_200_000_000, 1_000_000);
        let result = analyse(first, work, last, &tolerance("1").unwrap()).unwrap();
        assert_eq!(result.verdict, Verdict::Disagree);
        assert_eq!(result.ratios["monotonic_to_qpc"]["verdict"], verdict);
        assert_eq!(result.ratios["raw_to_qpc"]["verdict"], "agree");
        assert_eq!(
            result.ratios["work_monotonic_to_raw"]["verdict"],
            "disagree"
        );
    }
}

#[test]
fn broad_brackets_or_straddling_a_boundary_are_uncertain_without_rounding() {
    let (first, work, last) = samples(10 * NANO, 9 * NANO, 800_000_000);
    let result = analyse(first, work, last, &tolerance("1").unwrap()).unwrap();
    assert_eq!(result.verdict, Verdict::Uncertain);
    assert_eq!(result.ratios["raw_to_qpc"]["verdict"], "uncertain");
    for (num, limit, expected) in [
        ([99, 101], "1", Verdict::Agree),
        ([99, 101], "0.999999", Verdict::Uncertain),
        ([102, 103], "1", Verdict::Disagree),
        ([98, 99], "1", Verdict::Uncertain),
        ([100, 100], "0", Verdict::Agree),
    ] {
        assert_eq!(
            ratio(num, [100, 100], &tolerance(limit).unwrap(), NANO).verdict,
            expected
        );
    }
    assert_eq!(
        ratio(
            [u64::MAX; 2],
            [3, 3],
            &tolerance("99.999999").unwrap(),
            i64::MAX as u64
        )
        .verdict,
        Verdict::Disagree
    );
}

#[test]
fn backward_changed_and_unresolvable_clocks_are_not_scored() {
    let (first, work, last) = samples(10 * NANO, 9 * NANO, 1_000_000);
    let percent = tolerance("1").unwrap();
    for changed in [
        Reading {
            qpc_hz: first.qpc_hz + 1,
            ..last
        },
        Reading { qpc_hz: 0, ..last },
        Reading {
            qpc_ticks: first.qpc_ticks,
            ..last
        },
        Reading {
            qpc_ticks: first.qpc_ticks - 1,
            ..last
        },
        Reading {
            qpc_ticks: first.qpc_ticks + 1,
            ..last
        },
        Reading {
            qpc_ticks: 1 << 63,
            ..last
        },
        Reading {
            before: Mark {
                monotonic_after_ns: last.before.monotonic_before_ns - 1,
                ..last.before
            },
            ..last
        },
    ] {
        assert!(analyse(first, work, changed, &percent).is_err());
    }
    for raw_ns in [
        work.before.raw_ns - 1,
        work.before.raw_ns,
        work.before.raw_ns + 2,
    ] {
        let bad = Work {
            after: Mark {
                raw_ns,
                ..work.after
            },
            ..work
        };
        assert!(analyse(first, bad, last, &percent).is_err());
    }
    for bad in [
        "",
        "-1",
        "100",
        "nan",
        "1e-2",
        "1.0000001",
        "00",
        "0.",
        "+2",
        ".5",
        "9.9.9",
    ] {
        assert!(tolerance(bad).is_err(), "{bad}");
    }
}
