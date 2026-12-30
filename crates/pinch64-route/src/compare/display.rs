// SPDX-License-Identifier: GPL-3.0-or-later

//! Keep the private table separate from the shareable one-line summary.

use super::{Comparison, Seen, Summary};
use std::fmt::{self, Display, Formatter};

impl Display for Summary<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let c = &self.counts;
        write!(f, "Route comparison {}", self.verdict)?;
        if !self.failures.is_empty() {
            write!(f, " ({})", self.failures.join(", "))?;
        }
        write!(
            f,
            ": reference {}, candidate {}, judged {}, within {}, ",
            self.reference_status, self.candidate_status, c.judged, c.within
        )?;
        if let Some(earlier) = c.earlier {
            write!(f, "earlier {earlier}, ")?;
        }
        let largest = self
            .largest_difference
            .map_or_else(|| "none".into(), |n| n.to_string());
        write!(
            f,
            "outside {}, not reached {}, reference missing {}, not judged {}, \
            largest difference {largest}, matched at arming {}, order inversions {}, \
            setup differences {}, window {}, timing {}",
            c.outside,
            c.not_reached,
            c.reference_missing,
            c.not_judged,
            c.at_arming,
            c.order_inversions,
            c.setup_differences,
            self.window,
            self.timing
        )?;
        if self.timing_requests_differ == Some(true) {
            f.write_str(", timing requests differ")?;
        }
        if self.route_files_differ {
            f.write_str(", route files differ")?;
        }
        Ok(())
    }
}

fn signed(value: Option<impl Display>) -> String {
    value.map_or_else(|| "-".to_owned(), |n| format!("{n:+}"))
}

fn seen(observation: &Seen) -> String {
    observation
        .request
        .map_or_else(|| observation.status.to_owned(), |n| n.to_string())
}

impl Display for Comparison<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        writeln!(f, "Route SHA-256 {} grid {}", self.route_sha256, self.grid)?;
        if let Some(hash) = self.candidate_route_sha256 {
            writeln!(
                f,
                "Candidate route SHA-256 {hash}: the route files differ and list the same actions"
            )?;
        }
        writeln!(f, "Program SHA-256 {}", self.program_sha256)?;
        let alignment = &self.alignment;
        let chosen = if alignment.selected == "named" {
            "named"
        } else {
            "earliest matched in both"
        };
        match (alignment.name, alignment.offset, alignment.tick_offset) {
            (Some(name), Some(offset), Some(ticks)) => writeln!(
                f,
                "Alignment {name} ({chosen}) offset {offset:+} ticks {ticks:+}"
            )?,
            (Some(name), _, _) => writeln!(f, "Alignment {name} ({chosen}) not matched in both")?,
            _ => writeln!(f, "Alignment none: no action matched in both")?,
        }
        for (side, timing) in [
            ("Reference", self.reference_timing),
            ("Candidate", self.candidate_timing),
        ] {
            if let Some(history) = timing {
                let profile = &history["requested"];
                writeln!(
                    f,
                    "{side} requested {} v{}",
                    profile["name"].as_str().unwrap(),
                    profile["version"]
                )?;
                for event in history["effective"].as_array().unwrap() {
                    let profile = &event["profile"];
                    writeln!(
                        f,
                        "  {} at request {} tick {}: {} v{}",
                        event["event"].as_str().unwrap(),
                        event["request"],
                        event["ticks"],
                        profile["name"].as_str().unwrap(),
                        profile["version"]
                    )?;
                }
            }
        }
        let heading = [
            "name",
            "kind",
            "reference",
            "candidate",
            "difference",
            "ticks",
            "verdict",
            "note",
        ];
        let mut widths = heading.map(str::len);
        let cells = || {
            self.actions.iter().map(|row| {
                [
                    row.name.to_owned(),
                    row.kind.to_owned(),
                    seen(&row.reference),
                    seen(&row.candidate),
                    signed(row.difference),
                    signed(row.tick_difference),
                    row.verdict.to_owned(),
                    row.at_arming
                        .map(|role| format!("at_arming {role}"))
                        .unwrap_or_default(),
                ]
            })
        };
        for row in cells() {
            for (width, cell) in widths.iter_mut().zip(row) {
                *width = (*width).max(cell.len());
            }
        }
        for row in std::iter::once(heading.map(str::to_owned)).chain(cells()) {
            let line = row
                .iter()
                .zip(widths)
                .map(|(cell, width)| format!("{cell:width$}"))
                .collect::<Vec<_>>()
                .join("  ");
            writeln!(f, "{}", line.trim_end())?;
        }
        if let Some(pair) = &self.order_pair {
            let judged = if self.summary.earlier_allowed {
                "judged"
            } else {
                "not judged"
            };
            writeln!(
                f,
                "Order, {judged}: first, reference has {} before {}, candidate has them the other way round",
                pair.reference_first, pair.candidate_first
            )?;
        }
        if !self.setup_differences.is_empty() {
            writeln!(
                f,
                "Setup differs, not judged: {}",
                self.setup_differences.join(", ")
            )?;
        }
        self.summary.fmt(f)
    }
}
