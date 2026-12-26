// SPDX-License-Identifier: GPL-3.0-or-later

//! How much of a run was inside functions compiled ahead of time.
//!
//! The file is one JSON object. `retired` counts every instruction that the
//! coarse runtime retired, from where it took over. The parts are
//! counted apart from it and must add up to it, or there is no report:
//! * `compiled` ran in the code of a compiled function. Of these,
//!   `one_at_a_time` ran in the form that checks the time at each instruction.
//!   A likely branch that is not taken can count twice in that one number;
//! * `stepped_inside` took the core's reference step at an address that a
//!   compiled function holds. `stepped_inside_by_cause` splits it by what the
//!   instruction is: a load or store, which is a device access in all but rare
//!   cases, a COP0 instruction, a floating-point operation or anything else;
//! * `stepped_outside` took it elsewhere;
//! * `interpreted` is the rest. It includes what ran at the address of a
//!   function that did not match RDRAM or was entered other than by a transfer.
//!   Compare with `map_share.py` on a retire record for how much that is.
//!
//! `inexact_dropped` counts floating-point reference steps whose Inexact this
//! contract keeps out of FCSR. `inexact_reads` counts the guest's reads of
//! FCSR that would have shown one, saves for a thread switch among them.
//! `plan` is a digest of the plan that was compiled.
//!
//! Laps of a branch to itself do not retire, so they are in none of these.
//! `functions` has a row for each function that ran: its address, its size in
//! bytes, a digest of its words in the plan, and its `compiled` and
//! `stepped_inside`. Two overlays at one address are two rows.

use crate::{Hybrid, cache::digest};
use pinch64_core::flat::{FlatStats, Position};
use std::fmt::Write;

pub(crate) const CAUSES: [&str; 4] = ["load_or_store", "cop0", "floating_point", "other"];

/// The index in [`CAUSES`] of an instruction that took a reference step.
pub(crate) fn cause(word: u32) -> usize {
    match word >> 26 {
        0x1a | 0x1b | 0x20..=0x2e | 0x30..=0x3f => 0,
        0x10 => 1,
        0x11 => 2,
        _ => 3,
    }
}

/// The report for `PINCH64_HYBRID_SHARE=FILE`. Fails if the engine did not see
/// all of the run, as after a restore of an earlier state.
pub fn report(engine: &Hybrid, stats: &FlatStats, at: Position) -> Result<String, String> {
    let (mut functions, mut inside) = (String::new(), 0);
    let mut compiled = 0;
    let mut causes = [0; CAUSES.len()];
    if let Some(code) = &engine.code {
        for ((prepared, &ran), by_cause) in code.regions.iter().zip(&code.ran).zip(&code.steps) {
            let steps: u64 = by_cause.iter().sum();
            for (sum, count) in causes.iter_mut().zip(by_cause) {
                *sum += count;
            }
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
    let parts = [compiled, inside, engine.steps_outside, counters.interpreted];
    if parts.iter().sum::<u64>() != at.retired {
        return Err(format!(
            "{parts:?} instructions counted, but {} retired",
            at.retired
        ));
    }
    let plan = engine.code.as_ref().map_or("", |code| &code.plan);
    Ok(format!(
        concat!(
            "{{\"format\":\"pinch64-native-share\",\"version\":1,\"plan\":\"{}\",",
            "\"retired\":{},\"faults\":{},\"compiled\":{},\"one_at_a_time\":{},",
            "\"stepped_inside\":{},\"stepped_outside\":{},\"interpreted\":{},",
            "\"stepped_inside_by_cause\":{{{}}},\"inexact_dropped\":{},\"inexact_reads\":{},",
            "\"functions\":[\n{}\n]}}\n"
        ),
        plan,
        at.retired,
        at.faults,
        compiled,
        counters.stepped,
        inside,
        engine.steps_outside,
        counters.interpreted,
        CAUSES
            .iter()
            .zip(causes)
            .map(|(name, count)| format!("\"{name}\":{count}"))
            .collect::<Vec<_>>()
            .join(","),
        stats.inexact_dropped,
        stats.inexact_reads,
        functions,
    ))
}
