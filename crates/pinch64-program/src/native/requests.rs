// SPDX-License-Identifier: GPL-3.0-or-later

//! Read the CPU partition for an interval of a hybrid cartridge run.

use super::{count, partition};
use crate::input::fields;
use anyhow::{Result, anyhow, ensure};
use serde_json::{Value, json};

const COUNTERS: [&str; 5] = [
    "compiled",
    "interpreted",
    "stepped_inside",
    "stepped_outside",
    "by_word",
];

/// Count from a power-on request number through the last stop. Check the
/// excluded prefix too. Each row must account for its own retirements and
/// together the rows must reproduce every whole-run counter.
pub fn share_from_request(run: &Value, stops: &[Value], from: u64) -> Result<Value> {
    let rows = run["share_by_request"]
        .as_array()
        .filter(|rows| !rows.is_empty() && rows.len() == stops.len())
        .ok_or_else(|| anyhow!("expected one CPU share per request"))?;
    let first = count(&rows[0]["request"])?;
    // The CLI stops at 600 requests without takeover. The first row
    // can be later than script index zero, even on a short run.
    ensure!(first < 600, "impossible first request");
    let mut total = [0u64; COUNTERS.len()];
    let mut previous = 0;
    let mut prefix = None;
    for (i, (row, stop)) in rows.iter().zip(stops).enumerate() {
        fields(row, &["request", "share"], "CPU request")?;
        let request = count(&row["request"])?;
        ensure!(request == first + i as u64, "CPU requests out of order");
        if request == from {
            prefix = Some((previous, total));
        }
        let at = count(&stop["at"]["retired"])?;
        let share = &row["share"];
        fields(share, &COUNTERS, "CPU share")?;
        ensure!(
            at >= previous && partition(share, at - previous)?,
            "inconsistent CPU share for a request"
        );
        // Each path, including the by-word subset, is bounded by 'at'.
        for (sum, key) in total.iter_mut().zip(COUNTERS) {
            *sum += count(&share[key])?;
        }
        previous = at;
    }
    let (start, before) = prefix.ok_or_else(|| anyhow!("no field stop for the requested start"))?;
    let retired = previous - start;
    fields(&run["share"], &COUNTERS, "whole CPU share")?;
    let mut share = json!({});
    for (i, key) in COUNTERS.iter().enumerate() {
        ensure!(
            total[i] == count(&run["share"][key])?,
            "CPU shares disagree with the whole run"
        );
        share[key] = json!(total[i] - before[i]);
    }
    let compiled = count(&share["compiled"])?;
    let percent = if retired == 0 {
        None
    } else {
        Some(100.0 * compiled as f64 / retired as f64)
    };
    Ok(json!({
        "first_request":from, "last_request":first + rows.len() as u64 - 1,
        "retired":retired, "share":share, "compiled_percent":percent,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn share(compiled: u64, interpreted: u64, inside: u64, outside: u64, by_word: u64) -> Value {
        json!({"compiled":compiled, "interpreted":interpreted,
               "stepped_inside":inside, "stepped_outside":outside, "by_word":by_word})
    }

    fn sample() -> (Value, [Value; 4]) {
        let run = json!({
            "share":share(6, 11, 10, 3, 3),
            "share_by_request":[
                {"request":4,"share":share(4, 8, 7, 1, 1)},
                {"request":5,"share":share(2, 0, 0, 0, 2)},
                {"request":6,"share":share(0, 3, 3, 2, 0)},
                {"request":7,"share":share(0, 0, 0, 0, 0)},
            ],
        });
        let stops = [20, 22, 30, 30].map(|retired| json!({"at":{"retired":retired}}));
        (run, stops)
    }

    #[test]
    fn count_instructions_from_the_script_index_even_after_a_long_boot() {
        let (run, stops) = sample();
        // Two compiled instructions followed by eight noncompiled ones
        // and a wait. Averaging the two nonempty rows would give 50%.
        assert_eq!(
            share_from_request(&run, &stops, 5).unwrap(),
            json!({
                "first_request":5,"last_request":7,"retired":10,
                "share":share(2, 3, 3, 2, 2),"compiled_percent":20.0,
            })
        );
        assert_eq!(
            share_from_request(&run, &stops, 4).unwrap()["share"],
            run["share"]
        );
        assert_eq!(
            share_from_request(&run, &stops, 6).unwrap()["compiled_percent"],
            0.0
        );
        assert_eq!(
            share_from_request(&run, &stops, 7).unwrap()["compiled_percent"],
            Value::Null
        );
        for from in [0, 3, 8] {
            assert!(share_from_request(&run, &stops, from).is_err());
        }
    }

    #[test]
    fn require_the_excluded_prefix_and_every_path_to_reconcile() {
        let (run, mut stops) = sample();
        for (path, wrong) in [
            ("/share_by_request/1/request", json!(4)),
            ("/share_by_request/2/request", json!(8)),
            ("/share_by_request/0/share", share(4, 9, 6, 1, 1)),
            ("/share_by_request/0/share/interpreted", json!(9)),
            ("/share/by_word", json!(2)),
        ] {
            let mut bad = run.clone();
            *bad.pointer_mut(path).unwrap() = wrong;
            assert!(share_from_request(&bad, &stops, 6).is_err(), "{path}");
        }
        let mut bad = run.clone();
        bad["share_by_request"][1]["share"]["by_word"] = json!(1);
        bad["share_by_request"][2]["share"]["by_word"] = json!(1);
        assert!(share_from_request(&bad, &stops, 6).is_err());
        assert!(share_from_request(&run, &stops[..3], 6).is_err());
        stops[1]["at"]["retired"] = json!(19);
        assert!(share_from_request(&run, &stops, 6).is_err());
    }
}
