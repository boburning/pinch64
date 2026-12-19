// SPDX-License-Identifier: GPL-3.0-or-later

//! Movies: one text file that holds a cartridge run's controller input and
//! what the run produced, so that the run can be shared and verified.
//!
//! ```text
//! pinch64-movie 1
//! core SHA256
//! render off|1|2
//! program SHA256
//! start boot ...
//! ...controller changes...
//! end N
//! trace
//! 0 DIGEST VIDEO AUDIO
//! ...
//! ```
//!
//! - `core` is the recording core's [snapshot schema](pinch64_core::snapshot_schema),
//!   which identifies its sources and features. The state digests in the
//!   trace come from that build.
//! - `render` says whether the run rendered RDP work (`off`) or at which
//!   launch scale. Rendering writes guest memory, so it changes the run.
//! - The lines from `program` to `end` are a [controller script](crate::script)
//!   in the recording format. It must name the program, declare a cartridge
//!   `start boot` and end at the run's request count `N`, which is at
//!   least 1. The start line binds the memory choices, the save, the
//!   cartridge clock and the controller accessories at boot by content.
//! - `trace` is followed by exactly `N` rows in the
//!   [trace format](crate::trace_line), for requests `0` to `N - 1`.
//!
//! The file holds no image, save or accessory bytes. A replay supplies
//! them, and the start line refuses others.

use crate::script::{Script, Start};

/// The first line of a version 1 movie.
pub const HEADER: &str = "pinch64-movie 1";
/// The line between the controller script and the trace rows.
const TRACE: &str = "trace";

/// Whether and at which launch scale a run rendered RDP work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Render {
    Off,
    /// paraLLEl-RDP at this launch scale, 1 or 2.
    Scale(u32),
}

impl std::fmt::Display for Render {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Off => write!(f, "off"),
            Self::Scale(scale) => write!(f, "{scale}"),
        }
    }
}

/// A parsed movie. The script and every row have been checked.
#[derive(Debug)]
pub struct Movie {
    core: String,
    render: Render,
    script_text: String,
    script: Script,
    trace: Vec<String>,
}

impl Movie {
    /// Assemble a movie from a recorded script and its trace rows, checking
    /// them as [`Movie::parse`] would.
    pub fn new(
        core: &[u8; 32],
        render: Render,
        script_text: String,
        trace: Vec<String>,
    ) -> Result<Self, String> {
        let core = core.iter().map(|byte| format!("{byte:02x}")).collect();
        let script = check_script(&script_text, trace.len())?;
        check_rows(&trace)?;
        Ok(Self {
            core,
            render,
            script_text,
            script,
            trace,
        })
    }

    /// Parse a movie, or say which line is wrong.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut lines = text.lines();
        if lines.next() != Some(HEADER) {
            return Err(format!("the first line is not `{HEADER}`"));
        }
        let core = lines
            .next()
            .and_then(|line| line.strip_prefix("core "))
            .filter(|hex| is_sha256(hex))
            .ok_or("line 2 is not `core` and 64 lowercase hexadecimal digits")?
            .to_owned();
        let render = match lines.next().and_then(|line| line.strip_prefix("render ")) {
            Some("off") => Render::Off,
            Some("1") => Render::Scale(1),
            Some("2") => Render::Scale(2),
            _ => return Err("line 3 is not `render off`, `render 1` or `render 2`".to_owned()),
        };
        let mut script_text = String::new();
        let mut found_trace = false;
        for line in lines.by_ref() {
            if line == TRACE {
                found_trace = true;
                break;
            }
            script_text.push_str(line);
            script_text.push('\n');
        }
        if !found_trace {
            return Err(format!("no `{TRACE}` line follows the controller script"));
        }
        let trace: Vec<String> = lines.map(str::to_owned).collect();
        let script = check_script(&script_text, trace.len())?;
        check_rows(&trace)?;
        Ok(Self {
            core,
            render,
            script_text,
            script,
            trace,
        })
    }

    /// The movie as text, which [`Movie::parse`] reads back unchanged.
    pub fn to_text(&self) -> String {
        let mut text = format!(
            "{HEADER}\ncore {}\nrender {}\n{}{TRACE}\n",
            self.core, self.render, self.script_text
        );
        for row in &self.trace {
            text.push_str(row);
            text.push('\n');
        }
        text
    }

    /// The recording core's snapshot schema, as lowercase hexadecimal.
    pub fn core(&self) -> &str {
        &self.core
    }

    pub fn render(&self) -> Render {
        self.render
    }

    /// The controller script's text, from `program` to `end`.
    pub fn script_text(&self) -> &str {
        &self.script_text
    }

    pub fn script(&self) -> &Script {
        &self.script
    }

    /// The recorded trace row of each request, in order.
    pub fn trace(&self) -> &[String] {
        &self.trace
    }

    /// The number of field requests the movie covers.
    pub fn requests(&self) -> u32 {
        u32::try_from(self.trace.len()).expect("checked against the script's end")
    }
}

fn check_script(text: &str, rows: usize) -> Result<Script, String> {
    let script = Script::parse(text).map_err(|error| format!("controller script: {error}"))?;
    if script.program().is_none() {
        return Err("the controller script names no program".to_owned());
    }
    if !matches!(script.start(), Some(Start::Boot { .. })) {
        return Err("the controller script does not declare `start boot`".to_owned());
    }
    let end = script
        .end()
        .ok_or("the controller script has no `end` line")?;
    if end == 0 || end > u64::from(u32::MAX) {
        return Err(format!(
            "the controller script ends at {end}; a movie covers 1 to {} requests",
            u32::MAX
        ));
    }
    if end != rows as u64 {
        return Err(format!(
            "the controller script ends at {end}, but {rows} trace rows follow"
        ));
    }
    Ok(script)
}

fn check_rows(trace: &[String]) -> Result<(), String> {
    for (index, row) in trace.iter().enumerate() {
        crate::check_trace_line(index as u64, row)
            .map_err(|problem| format!("trace row {index}: {problem}"))?;
    }
    Ok(())
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIGEST: &str = "87dbc3d1060a5c16d8dfaf64ff2043d93ecdc05b828d05b96052b4cf96daad99";

    fn script(end: u32) -> String {
        format!(
            "program {DIGEST}\nstart boot expansion-pak save {DIGEST}\n0 0x1000 0 0\n1 port 2 0x8000 5 -7\nend {end}\n"
        )
    }

    fn rows(count: u32) -> Vec<String> {
        (0..count)
            .map(|index| format!("{index} {DIGEST} 320x240:{DIGEST} -"))
            .collect()
    }

    #[test]
    fn a_movie_reads_back_what_it_writes() {
        let movie = Movie::new(&[0xab; 32], Render::Scale(1), script(2), rows(2)).unwrap();
        let text = movie.to_text();
        assert!(text.starts_with("pinch64-movie 1\ncore abab"), "{text}");
        assert!(text.contains("\nrender 1\nprogram "), "{text}");
        assert!(text.contains("\nend 2\ntrace\n0 "), "{text}");
        let read = Movie::parse(&text).unwrap();
        assert_eq!(read.to_text(), text);
        assert_eq!(read.core(), "ab".repeat(32));
        assert_eq!(read.render(), Render::Scale(1));
        assert_eq!(read.requests(), 2);
        assert_eq!(read.trace(), rows(2).as_slice());
        assert_eq!(read.script(), &Script::parse(&script(2)).unwrap());
        assert!(matches!(
            read.script().start(),
            Some(Start::Boot {
                expansion_pak: true,
                ..
            })
        ));
        let off = Movie::new(&[0; 32], Render::Off, script(2), rows(2)).unwrap();
        assert!(off.to_text().contains("\nrender off\n"));
    }

    #[test]
    fn incomplete_or_inconsistent_movies_are_refused() {
        let good = Movie::new(&[1; 32], Render::Off, script(2), rows(2))
            .unwrap()
            .to_text();
        let row_1 = &rows(2)[1];
        for (bad, reason) in [
            (
                good.replacen("pinch64-movie 1", "pinch64-movie 2", 1),
                "first line",
            ),
            (good.replacen("core 0101", "core 0x01", 1), "line 2"),
            (good.replacen("core ", "kore ", 1), "line 2"),
            (good.replacen("render off", "render 3", 1), "line 3"),
            (good.replacen("trace\n", "", 1), "no `trace`"),
            (
                good.replacen(&format!("{row_1}\n"), "", 1),
                "but 1 trace rows",
            ),
            (format!("{good}2 {DIGEST} - -\n"), "but 3 trace rows"),
            (good.replacen("end 2\n", "", 1), "no `end`"),
            (
                good.replacen(&format!("program {DIGEST}\n"), "", 1),
                "no program",
            ),
            (
                good.replacen("start boot", "start fresh #", 1),
                "start boot",
            ),
            (good.replacen(" 320x240:", " 320x240-", 1), "trace row 0"),
            (
                good.replacen(row_1, &row_1.replacen('1', "2", 1), 1),
                "trace row 1",
            ),
            (
                good.replacen("0 0x1000 0 0", "0 0x1000 0", 1),
                "controller script",
            ),
        ] {
            let error = Movie::parse(&bad).unwrap_err();
            assert!(error.contains(reason), "{error} for:\n{bad}");
        }
        let empty = format!(
            "{HEADER}\ncore {DIGEST}\nrender off\nprogram {DIGEST}\nstart boot\nend 0\ntrace\n"
        );
        assert!(Movie::parse(&empty).unwrap_err().contains("1 to"));
        assert!(Movie::new(&[0; 32], Render::Off, script(3), rows(2)).is_err());
    }
}
