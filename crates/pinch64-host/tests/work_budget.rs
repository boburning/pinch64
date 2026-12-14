// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_host::WorkBudget;
use std::time::Duration;

const SECOND: Duration = Duration::from_secs(1);
const OVER_THRESHOLD: Duration = Duration::from_nanos(1_100_000_001);

fn check(budget: &mut WorkBudget, guest: Duration, work: Duration, over_budget: bool) {
    assert_eq!(
        budget.observe(guest, work),
        over_budget,
        "{guest:?} guest and {work:?} work"
    );
    assert_eq!(budget.over_budget(), over_budget);
}

#[test]
fn work_budget_requires_consecutive_windows_to_latch_and_recover() {
    let mut budget = WorkBudget::default();
    assert!(!budget.over_budget());

    check(&mut budget, SECOND, OVER_THRESHOLD, false);
    check(&mut budget, SECOND, OVER_THRESHOLD, false);
    // Exactly 110% is neutral and breaks the streak.
    check(&mut budget, SECOND, Duration::from_millis(1100), false);
    check(&mut budget, SECOND, OVER_THRESHOLD, false);
    check(&mut budget, SECOND, OVER_THRESHOLD, false);
    check(&mut budget, SECOND, OVER_THRESHOLD, true);

    for _ in 0..4 {
        check(&mut budget, SECOND, SECOND, true);
    }
    // One nanosecond over 100% breaks recovery and leaves the latch set.
    check(&mut budget, SECOND, SECOND + Duration::from_nanos(1), true);
    for _ in 0..4 {
        check(&mut budget, SECOND, SECOND, true);
    }
    check(&mut budget, SECOND, SECOND, false);
}

#[test]
fn work_budget_averages_spikes_over_uneven_guest_periods() {
    let mut budget = WorkBudget::default();
    let ms = Duration::from_millis;
    let pal = ms(20);
    let ntsc = SECOND / 60;
    let completed = Some((Duration::from_nanos(1_019_999_984), ms(880)));

    for previous in [None, completed, completed] {
        check(&mut budget, pal, ms(80), false);
        for _ in 0..29 {
            check(&mut budget, pal, ms(15), false);
        }
        for _ in 0..24 {
            check(&mut budget, ntsc, ms(15), false);
        }
        // The 30 PAL and 24 NTSC periods total 999,999,984 ns.
        assert_eq!(budget.last_window(), previous);
        check(&mut budget, pal, ms(5), false);
        assert_eq!(budget.last_window(), completed);
    }
}

#[test]
fn work_budget_counts_each_request_in_one_window() {
    let mut budget = WorkBudget::default();
    let ms = Duration::from_millis;

    // Four seconds of guest time still contributes one over-budget window.
    check(&mut budget, ms(4000), ms(5000), false);
    assert_eq!(budget.last_window(), Some((ms(4000), ms(5000))));

    check(&mut budget, ms(900), ms(900), false);
    check(&mut budget, ms(200), ms(311), false);
    // Including all 200 ms of the last request makes this window 1 ms over 110%.
    assert_eq!(budget.last_window(), Some((ms(1100), ms(1211))));

    // The earlier window's 100 ms of excess guest time is already accounted for.
    check(&mut budget, ms(900), ms(1111), false);
    assert_eq!(budget.last_window(), Some((ms(1100), ms(1211))));
    check(&mut budget, ms(100), Duration::ZERO, true);
    assert_eq!(budget.last_window(), Some((SECOND, ms(1111))));
}

#[test]
fn work_budget_zero_guest_resets_totals_streaks_and_latch() {
    let mut budget = WorkBudget::default();
    let ms = Duration::from_millis;

    check(&mut budget, SECOND, OVER_THRESHOLD, false);
    check(&mut budget, SECOND, OVER_THRESHOLD, false);
    check(&mut budget, ms(900), ms(1000), false);
    check(&mut budget, Duration::ZERO, ms(5000), false);
    assert_eq!(budget.last_window(), None);

    check(&mut budget, ms(100), ms(200), false);
    assert_eq!(budget.last_window(), None);
    check(&mut budget, ms(900), ms(1000), false);
    assert_eq!(budget.last_window(), Some((SECOND, ms(1200))));
    check(&mut budget, SECOND, OVER_THRESHOLD, false);
    check(&mut budget, SECOND, OVER_THRESHOLD, true);

    check(&mut budget, Duration::ZERO, Duration::ZERO, false);
    assert_eq!(budget.last_window(), None);
}
