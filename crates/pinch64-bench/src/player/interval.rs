// SPDX-License-Identifier: GPL-3.0-or-later

//! Independent bounds for a single resumed worker run. Compare integer
//! clock ticks before displaying ratios. See Pacer::advance_at and the
//! worker timing contract in crates/pinch64-player/README.md.

use super::*;
use num_rational::Ratio;
use num_traits::ToPrimitive;
use observation::{Counts, EEPROM, consistent_demand};

const RATE: u128 = 93_750_000;
const NS: u128 = 1_000_000_000;
const MAX_CATCH_UP_NS: u64 = 267_000_000;

pub(crate) struct Clock {
    frequency: u128,
    inner: u128,
    outer: u128,
}

impl Clock {
    pub(crate) fn parse(qpc: &[String]) -> Result<Self> {
        let mut markers = [0; 5];
        ensure!(qpc.len() == markers.len(), "invalid performance counter");
        for (part, marker) in qpc.iter().zip(&mut markers) {
            ensure!(
                (1..=19).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit()),
                "invalid performance counter"
            );
            *marker = part
                .parse::<i64>()
                .context("invalid performance counter bounds")?;
        }
        Self::new(markers)
    }

    pub(crate) fn new([hz, resume, playing, pause, paused]: [i64; 5]) -> Result<Self> {
        ensure!(
            hz > 0
                && 0 <= resume
                && resume <= playing
                && playing < pause
                && pause <= paused
                && pause - playing > 2,
            "invalid performance counter bounds"
        );
        // A tick of uncertainty at each endpoint. The active period lies
        // between requesting an action and observing the opposite control.
        Ok(Self {
            frequency: hz as u128,
            inner: (pause - playing) as u128 - 2,
            outer: (paused - resume) as u128 + 2,
        })
    }
}

fn changes(start: &Counts, end: &Counts) -> Result<Counts> {
    ensure!(start.keys().eq(end.keys()), "counter availability changed");
    end.iter()
        .map(|(&key, value)| {
            Ok((
                key,
                value
                    .checked_sub(start[key])
                    .context("session counter went backwards")?,
            ))
        })
        .collect()
}

fn run_timing(session: &Value) -> Result<Counts> {
    const KEYS: &str = "guest_ticks rebased_late_ns remaining_late_ns";
    let run = &session["worker_run"];
    if KEYS.split(' ').any(|key| run.get(key).is_some()) {
        counters(run, KEYS)
    } else {
        Ok(Counts::new())
    }
}

fn worker_interval(start: &Counts, end: &Counts, run: &Value) -> Result<Counts> {
    let run = counters(
        run,
        "requests late_requests late_bursts longest_late_burst consecutive_late
        max_late_ns max_late_request work_over_period work_over_two_periods work_over_four_periods
        max_work_ns max_work_request",
    )?;
    let mut worker = changes(start, end)?;
    let requests = worker["requests"];
    let late = worker["late_requests"];
    let range = start["requests"] + 1..=end["requests"];
    ensure!(
        requests > 0
            && requests == run["requests"]
            && late == run["late_requests"]
            && late <= requests
            && worker["rebases"] <= late,
        "missing or interrupted worker run"
    );
    ensure!(
        range.contains(&run["max_work_request"])
            && run["max_work_ns"] > 0
            && run["max_work_ns"] <= worker["work_ns"]
            && worker["work_ns"] <= requests.saturating_mul(run["max_work_ns"])
            && run["work_over_four_periods"] <= run["work_over_two_periods"]
            && run["work_over_two_periods"] <= run["work_over_period"]
            && run["work_over_period"] <= requests,
        "inconsistent worker costs"
    );
    let (bursts, longest, tail) = (
        run["late_bursts"],
        run["longest_late_burst"],
        run["consecutive_late"],
    );
    let peak = run["max_late_request"];
    ensure!(
        end["max_late_ns"] == start["max_late_ns"].max(run["max_late_ns"])
            && (late > 0) == (run["max_late_ns"] > 0)
            && if late > 0 {
                range.contains(&peak)
            } else {
                peak == 0
            },
        "inconsistent lateness peak"
    );
    if late == 0 {
        ensure!(
            bursts == 0 && longest == 0 && tail == 0,
            "unexpected late bursts"
        );
    } else {
        // Every closed burst needs a separator. Unless the open tail is
        // the longest, at least one closed burst reached that length.
        ensure!(
            (1..=late).contains(&bursts) && tail <= late && tail <= longest,
            "inconsistent late bursts"
        );
        let closed = bursts - u64::from(tail > 0);
        let remaining = late - tail;
        ensure!(
            closed <= requests - late
                && closed <= remaining
                && remaining <= closed.saturating_mul(longest)
                && (tail == longest || remaining + 1 >= longest + closed),
            "inconsistent late bursts"
        );
        let separator = end["requests"] - tail;
        ensure!(
            peak > separator || (closed > 0 && peak < separator),
            "lateness peak outside a burst"
        );
    }
    // Session maxima cannot be subtracted. Use this run's peak instead.
    worker.extend(run);
    Ok(worker)
}

fn catch_up_limit(ticks: u64) -> u64 {
    let period = (u128::from(ticks) * NS + RATE / 2) / RATE;
    (16 * period).min(u128::from(MAX_CATCH_UP_NS)) as u64
}

fn schedule_extension(worker: &Counts, ticks: u64, last: u64) -> Result<u128> {
    let (resets, late, peak) = (
        worker["rebases"],
        worker["late_requests"],
        worker["max_late_ns"],
    );
    let tail = worker["consecutive_late"];
    let ends_late = tail > 0;
    if !worker.contains_key("guest_ticks") {
        // Earlier reports only bound the lag at each reset and the end.
        return Ok(u128::from((resets + u64::from(ends_late)).min(late)) * u128::from(peak));
    }
    ensure!(
        worker["guest_ticks"] == ticks,
        "run guest ticks differ from clock progress"
    );
    let (rebased, remaining) = (worker["rebased_late_ns"], worker["remaining_late_ns"]);
    let requests = worker["requests"];
    // One tick per request minimum. A lone request spans the entire run.
    let min_reset = catch_up_limit(if requests == 1 { ticks } else { 1 }) + 1;
    let max_kept = catch_up_limit(ticks - requests + 1);
    ensure!(remaining <= peak.min(max_kept), "invalid remaining lag");
    let final_reset = ends_late && remaining == 0;
    if remaining > 0 {
        ensure!(ends_late && resets < late, "unexpected remaining lag");
    } else if final_reset {
        ensure!(resets > 0, "missing final rebase lag");
    }

    let peak_request = worker["max_late_request"];
    let final_peak = peak_request == last;
    let mut minimum = u128::from(resets) * u128::from(min_reset);
    if final_peak && remaining > 0 {
        ensure!(remaining == peak, "missing final peak lag");
    } else if late > 0
        && (final_peak || peak > max_kept || late == resets + u64::from(remaining > 0))
    {
        // A peak before the final reset needs its own reset.
        ensure!(
            resets > u64::from(final_reset && !final_peak) && peak >= min_reset,
            "missing rebased peak lag"
        );
        minimum += u128::from(peak - min_reset);
    }
    if resets == requests && peak <= MAX_CATCH_UP_NS {
        // Every reset exceeded sixteen periods. A tick is 32/3 ns and
        // rounding a period can lose at most a third of one nanosecond.
        let periods = (32 * u128::from(ticks) - u128::from(requests)).div_ceil(3);
        minimum = minimum.max(16 * periods + u128::from(requests));
    }
    // Resets before the first peak are strictly smaller. Exclude the
    // on-time separator and any final unpaid lag from possible peak slots.
    let slots =
        last - peak_request + 1 - u64::from(peak_request < last - tail) - u64::from(remaining > 0);
    let maximum = u128::from(resets) * u128::from(peak) - u128::from(resets.saturating_sub(slots));
    ensure!(
        (minimum..=maximum).contains(&u128::from(rebased)),
        "invalid rebased lag"
    );
    Ok(u128::from(rebased) + u128::from(remaining))
}

fn check_schedule(worker: &Counts, ticks: u64, last: u64, clock: &Clock) -> Result<()> {
    let requests = worker["requests"];
    ensure!(
        ticks >= requests,
        "insufficient guest ticks for worker requests"
    );
    let total = worker["work_ns"] + worker["elapsed_wait_ns"];
    let active = total
        .max(worker["max_late_ns"])
        .max(*worker.get("rebased_late_ns").unwrap_or(&0));
    ensure!(
        u128::from(active) * clock.frequency <= clock.outer * NS,
        "worker time exceeds active wall bound"
    );
    let extension = schedule_extension(worker, ticks, last)?;
    let mut finish = worker["work_ns"];
    let guest = u128::from(ticks) * NS;
    if worker["consecutive_late"] > 0 {
        // Only an on-time final request can wait after its last deadline.
        finish = total;
        if worker.contains_key("guest_ticks") {
            let bound = guest + extension * RATE - u128::from(requests) * RATE;
            // When the product overflows it is necessarily beyond the
            // largest possible outer wall bound, which fits in 120 bits.
            ensure!(
                bound
                    .checked_mul(clock.frequency)
                    .is_some_and(|v| v <= clock.outer * NS * RATE),
                "late completion exceeds active wall bound"
            );
        }
    }
    let allowance = extension + u128::from(requests);
    ensure!(
        u128::from(finish).saturating_sub(allowance) * RATE <= guest,
        "worker time exceeds the resumed schedule"
    );
    Ok(())
}

fn check_session(a: &Value, b: &Value, identity: &Value) -> Result<()> {
    if identity["save_board"]["device"] == "eeprom" {
        let (old, new) = (&a["eeprom_activity"], &b["eeprom_activity"]);
        ensure!(
            old.get("buffered") == new.get("buffered")
                && old.get("buffered").is_none_or(|v| v == true),
            "inconsistent EEPROM mode"
        );
        changes(&counters(old, EEPROM)?, &counters(new, EEPROM)?)?;
    }
    if identity["scope"] == SLINT {
        for (name, fail) in [
            ("timeline", "changed or missing guest timeline"),
            ("uncapped_requests", "fast-forward inside the interval"),
            ("slow_requests", "slow motion inside the interval"),
        ] {
            let value = |session: &Value| {
                let pacing = &session["worker_pacing"];
                pacing.get(name).map(|_| counter(pacing, name)).transpose()
            };
            ensure!(value(a)? == value(b)?, "{fail}");
        }
    }
    Ok(())
}

pub(crate) fn measure(before: &Value, after: &Value, clock: Clock) -> Result<Value> {
    let a = Observation::read(before)?;
    let b = Observation::read(after)?;
    let slint = a.identity["scope"] == SLINT;
    ensure!(
        a.identity["timing"] == b.identity["timing"],
        "timing differs between paused reports"
    );
    ensure!(
        a.identity == b.identity
            && a.identity["phase"] == "Paused"
            && before["build"] == after["build"],
        "expected paused reports from the same build, backend and setup"
    );
    let (start, end) = (&before["session"], &after["session"]);
    check_session(start, end, &a.identity)?;
    let time = |session: &Value| counter(&session["worker_pacing"], "guest_ticks");
    let ticks = time(end)?
        .checked_sub(time(start)?)
        .filter(|t| *t > 0)
        .context("no forward guest progress")?;
    let mut worker = worker_interval(&a.pacing, &b.pacing, required(end, "worker_run")?)?;
    if slint {
        let values = run_timing(end)?;
        if start.get("worker_run").is_some() {
            ensure!(
                run_timing(start)?.is_empty() == values.is_empty(),
                "inconsistent run timing"
            );
        }
        worker.extend(values);
    }
    check_schedule(&worker, ticks, b.pacing["requests"], &clock)?;

    let mut audio = changes(&a.audio, &b.audio)?;
    audio.remove("peak_queued_frames");
    ensure!(
        audio.contains_key("trimmed_frames"),
        "missing backlog trim counter"
    );
    ensure!(
        audio["batches"] > 0 && audio["callback_requests"] > 0,
        "no active audio demand"
    );
    ensure!(
        consistent_demand(&audio, b.audio["peak_queued_frames"])
            && audio["dry_restarts"] <= audio["batches"]
            && audio["low_at_step_start"] <= worker["requests"]
            && audio["failed_writes"] <= audio["failed_write_frames"]
            && (audio["failed_writes"] > 0) == (audio["failed_write_frames"] > 0),
        "inconsistent audio interval"
    );

    let Clock {
        frequency,
        inner,
        outer,
    } = clock;
    let scaled = u128::from(ticks) * frequency;
    let pace = if scaled < inner * RATE {
        "below"
    } else if scaled > outer * RATE {
        "above"
    } else {
        "unresolved"
    };
    // Convert once, after division. Rounding large QPC operands to f64
    // separately can move a displayed bound by a unit in the last place.
    let ratio = |n: u128, d: u128| {
        Ratio::new_raw(n, d)
            .to_f64()
            .context("invalid timing ratio")
    };
    let mut result = json!({
        "scope":"Single interval only. Verify route, playback device and audible continuity separately.",
        "guest_ticks":ticks, "guest_seconds":ratio(u128::from(ticks), RATE)?,
        "elapsed_seconds":[ratio(inner,frequency)?,ratio(outer,frequency)?],
        "pace":[ratio(scaled,outer*RATE)?, ratio(scaled,inner*RATE)?],
        "relative_to_1x":pace,"worker":worker,"audio":audio,
    });
    if slint {
        result["timing"] = a.identity["timing"].clone();
    }
    Ok(result)
}
