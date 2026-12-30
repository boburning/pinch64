// SPDX-License-Identifier: GPL-3.0-or-later

use super::FORMAT;
use crate::digest;
use anyhow::{Result, anyhow, ensure};
use serde_json::{Value, json};
use std::fmt::Write as _;

#[derive(Clone, Copy, Debug)]
pub(super) struct Line {
    pub field: u32,
    pub buttons: u16,
    pub x: i8,
    pub y: i8,
}

pub(super) fn text(lines: &[Line]) -> String {
    let mut script = String::new();
    for Line {
        field,
        buttons,
        x,
        y,
    } in lines
    {
        writeln!(script, "{field} 0x{buttons:04X} {x} {y}").unwrap();
    }
    script
}

fn buttons(word: &str) -> Option<u16> {
    let digits = word
        .strip_prefix("0x")
        .or_else(|| word.strip_prefix("0X"))
        .unwrap_or(word);
    u16::from_str_radix(digits, 16).ok()
}

pub(super) fn read(source: &[u8], first: u32, end: u32) -> Result<Vec<Line>> {
    ensure!(source.is_ascii(), "start script: could not read it as text");
    let mut lines = vec![];
    let mut minimum = first;
    for row in std::str::from_utf8(source).unwrap().lines() {
        let mut words = row.split_ascii_whitespace();
        let error = || anyhow!("a start script line is not FIELD 0xBUTTONS X Y");
        let field = words
            .next()
            .and_then(|v| v.parse().ok())
            .ok_or_else(error)?;
        let buttons = words.next().and_then(buttons).ok_or_else(error)?;
        let x = words
            .next()
            .and_then(|v| v.parse().ok())
            .ok_or_else(error)?;
        let y = words
            .next()
            .and_then(|v| v.parse().ok())
            .ok_or_else(error)?;
        ensure!(
            words.next().is_none() && (minimum..end).contains(&field),
            "a start script line is out of order or out of range"
        );
        lines.push(Line {
            field,
            buttons,
            x,
            y,
        });
        minimum = field + 1;
    }
    Ok(lines)
}

/// Form an absolute input script and the path-free report for the script
/// command. Every release must precede the next press and the segment end.
pub fn presses(
    fields: u32,
    hold: u32,
    specs: &[String],
    check: impl Fn() -> Result<()>,
) -> Result<(String, Value)> {
    ensure!(
        (2..=10_000_000).contains(&fields) && (1..=fields).contains(&hold),
        "invalid script duration"
    );
    ensure!(!specs.is_empty(), "expected one or more presses");
    let mut lines = Vec::new();
    for spec in specs {
        let error = || anyhow!("a press is not FIRST:EVERY:COUNT:BUTTONS");
        let mut parts = spec.split(':');
        let count = |text: &str, least| -> Result<u32> {
            ensure!(text.bytes().all(|c| c.is_ascii_digit()), error());
            text.parse()
                .ok()
                .filter(|v| (least..=fields).contains(v))
                .ok_or_else(error)
        };
        let first = count(parts.next().ok_or_else(error)?, 0)?;
        let every = count(parts.next().ok_or_else(error)?, 1)?;
        let times = count(parts.next().ok_or_else(error)?, 1)?;
        let buttons = parts.next().and_then(buttons).ok_or_else(error)?;
        ensure!(parts.next().is_none(), error());
        ensure!(buttons != 0, "a press names no button");
        let last = u64::from(first) + u64::from(times - 1) * u64::from(every) + u64::from(hold);
        ensure!(
            last < u64::from(fields),
            "a press does not end before the last field"
        );
        ensure!(
            (times == 1 || hold < every) && lines.len() + 2 * times as usize <= fields as usize,
            "two presses overlap"
        );
        for n in 0..times {
            if n.is_multiple_of(4096) {
                check()?;
            }
            let field = first + n * every;
            lines.push(Line {
                field,
                buttons,
                x: 0,
                y: 0,
            });
            lines.push(Line {
                field: field + hold,
                buttons: 0,
                x: 0,
                y: 0,
            });
        }
    }
    check()?;
    lines.sort_unstable_by_key(|line| line.field);
    ensure!(
        lines.windows(2).all(|pair| pair[0].field < pair[1].field
            && (pair[0].buttons == 0) != (pair[1].buttons == 0)),
        "two presses overlap"
    );
    let mut script = String::new();
    for chunk in lines.chunks(4096) {
        check()?;
        script.push_str(&text(chunk));
    }
    check()?;
    let report = json!({"format":FORMAT,"version":1,"lines":lines.len(),"script_sha256":digest(script.as_bytes())});
    Ok((script, report))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_presses_merge_in_order_and_never_overlap() {
        let (result, report) = presses(
            60,
            3,
            &["18:36:2:8000".into(), "0:36:2:0x1000".into()],
            || Ok(()),
        )
        .unwrap();
        assert_eq!(
            result,
            concat!(
                "0 0x1000 0 0\n3 0x0000 0 0\n18 0x8000 0 0\n21 0x0000 0 0\n",
                "36 0x1000 0 0\n39 0x0000 0 0\n54 0x8000 0 0\n57 0x0000 0 0\n"
            )
        );
        assert_eq!(report["script_sha256"], digest(result.as_bytes()));
        assert_eq!(report["lines"], 8);
        for invalid in [
            "1:4:1:1",
            "3:4:1:1",
            "57:36:1:1",
            "0:1:2:0",
            "0:1:2:1",
            "0:3:2:1",
            "0:36:2",
            "0:0:2:1",
            "0:60:60:xyz",
            "0:60:60:1",
        ] {
            assert!(
                presses(60, 3, &["0:4:1:1".into(), invalid.into()], || Ok(())).is_err(),
                "{invalid}"
            );
        }
        assert!(presses(10_000_000, 3, &["0:10000000:10000000:1".into()], || Ok(())).is_err());
    }

    #[test]
    fn stop_during_a_long_script_aborts_generation() {
        let calls = std::cell::Cell::new(0);
        let stop = || {
            calls.set(calls.get() + 1);
            ensure!(calls.get() < 2, "stop");
            Ok(())
        };
        let error = presses(20_000, 1, &["0:2:10000:8000".into()], stop).unwrap_err();
        assert_eq!(error.to_string(), "stop");
    }

    #[test]
    fn read_only_rising_absolute_changes_inside_the_start_segment() {
        let valid = b"0 0x9000 0 0\n3 0x0000 -80 57\n";
        assert_eq!(text(&read(valid, 0, 4).unwrap()).as_bytes(), valid);
        assert!(read(valid, 1, 4).is_err());
        for invalid in [
            "3 0x0 0 0\n3 0x0 0 0",
            "4 0 0 0",
            "0 0x10000 0 0",
            "0 0 128 0",
            "0 f 0 -129",
            "0 0 0",
            "0 0 0 0 0",
            "x 0 0 0",
            "-1 0 0 0",
            "not ascii —",
        ] {
            assert!(read(invalid.as_bytes(), 0, 4).is_err(), "{invalid}");
        }
    }
}
