// SPDX-License-Identifier: GPL-3.0-or-later

//! How much of a run was inside functions compiled ahead of time.
//!
//! The file is one JSON object. `retired` counts every instruction that the
//! coarse runtime retired, from where it took over. These parts add up to it:
//! * `compiled` ran in the code of a compiled function. Of these,
//!   `one_at_a_time` ran in the form that checks the time at each instruction.
//!   A likely branch that is not taken can count twice in that one number;
//! * `stepped_inside` took the core's reference step at an address that a
//!   compiled function holds: a device access, a COP0 instruction or a refused
//!   floating-point case;
//! * `stepped_outside` took it elsewhere;
//! * `interpreted` is the rest.
//!
//! Laps of a branch to itself do not retire, so they are in none of these.
//! `functions` has a row for each function that ran: its address, its size in
//! bytes, a digest of its words in the plan, and its `compiled` and
//! `stepped_inside`. Two overlays at one address are two rows.

use crate::{Hybrid, cache::digest};
use pinch64_core::flat::{FlatStats, Position};
use std::fmt::Write;

/// The report for `PINCH64_HYBRID_SHARE=FILE`.
pub fn report(engine: &Hybrid, stats: &FlatStats, at: Position) -> String {
    let (mut functions, mut inside) = (String::new(), 0);
    let mut compiled = 0;
    if let Some(code) = &engine.code {
        for ((prepared, &ran), &steps) in code.regions.iter().zip(&code.ran).zip(&code.steps) {
            if ran + steps == 0 {
                continue;
            }
            compiled += ran;
            inside += steps;
            let region = &prepared.region;
            let _ = write!(
                functions,
                "{}[{},{},\"{:016x}\",{ran},{steps}]",
                if functions.is_empty() { "" } else { ",\n" },
                region.entry,
                4 * region.words(),
                digest(region.to_line().as_bytes()),
            );
        }
    }
    let counters = engine.counters();
    format!(
        concat!(
            "{{\"format\":\"pinch64-native-share\",\"version\":1,",
            "\"retired\":{},\"faults\":{},\"compiled\":{},\"one_at_a_time\":{},",
            "\"stepped_inside\":{},\"stepped_outside\":{},\"interpreted\":{},",
            "\"functions\":[\n{}\n]}}\n"
        ),
        at.retired,
        at.faults,
        compiled,
        counters.stepped,
        inside,
        at.retired - stats.burst_instructions - inside,
        counters.interpreted,
        functions,
    )
}
