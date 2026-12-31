// SPDX-License-Identifier: GPL-3.0-or-later
//! Parse the pinned guest's three kinds of failure and its ordered category
//! totals. A parameterized test can contribute several failures per entry.

use super::Skips;
use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde::Serialize;
use std::collections::BTreeMap;

pub const MARKER: &str = "Finished in";

#[derive(Serialize)]
struct Failure {
    input: Option<String>,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
}

#[derive(Serialize)]
pub struct Test<'a> {
    name: &'a str,
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    occurrence: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stop: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    failures: Vec<Failure>,
}

/// Match str::lines for LF and CRLF, but exclude partial writes.
fn complete_line(line: &str) -> Option<&str> {
    let line = line.strip_suffix('\n')?;
    Some(line.strip_suffix('\r').unwrap_or(line))
}

fn progress<'a>(line: &'a str, skips: &Skips) -> Result<Option<(bool, &'a str)>> {
    let Some(text) = line.strip_suffix("...") else {
        return Ok(None);
    };
    let (running, name) = if let Some(name) = text.strip_prefix("Running ") {
        (true, name)
    } else if let Some(name) = text.strip_prefix("Skipping ") {
        (false, name)
    } else {
        return Ok(None);
    };
    ensure!(
        !name.is_empty() && !name.contains(['\r', '\0']),
        "invalid test name"
    );
    if running {
        ensure!(
            !skips.contains_key(name),
            "no progress: the ROM ran an already skipped test: {name}"
        );
    } else {
        ensure!(skips.contains_key(name), "unexpected skip: {name}");
    }
    Ok(Some((running, name)))
}

/// Check all complete progress records before acting on the last one. Text
/// still in flight can end partway through the next test name.
pub fn started<'a>(output: &'a str, skips: &Skips) -> Result<(usize, Option<&'a str>)> {
    let mut last = None;
    let mut count = 0;
    for line in output.split_inclusive('\n').filter_map(complete_line) {
        let Some((running, name)) = progress(line, skips)? else {
            continue;
        };
        last = running.then_some(name);
        count += 1;
    }
    Ok((count, last.filter(|_| output.ends_with('\n'))))
}

fn statistics(text: &str, failed: u64, level: Option<super::Level>) -> Result<()> {
    let categories = [
        "Base",
        "Timing",
        "Cycle",
        "CP0-hazards",
        "Poorly-understood-quirk",
    ];
    let statistic =
        Regex::new(r"^([^:]+): Failed ([0-9]+) of ([0-9]+) tests \(([0-9]+)% success rate\)$")?;
    let mut previous = None;
    let mut reported = 0u64;
    let mut lines = text.split_inclusive('\n');
    for line in lines.by_ref() {
        let line = complete_line(line).context("incomplete statistic")?;
        if line.is_empty() {
            break;
        }
        let stat = statistic
            .captures(line)
            .context("incomplete or malformed statistic")?;
        let index = categories
            .iter()
            .position(|name| **name == stat[1])
            .context("unknown category")?;
        if let Some(level) = level {
            ensure!(
                categories[index] == level.category(),
                "unexpected ROM test level"
            );
        }
        let bad = stat[2].parse::<u64>()?;
        let total = stat[3].parse::<u64>()?;
        let percent = stat[4].parse::<u128>()?;
        ensure!(
            previous.is_none_or(|prev| index > prev)
                && total != 0
                && bad <= total
                && percent == u128::from(total - bad) * 100 / u128::from(total),
            "inconsistent categories or counts"
        );
        reported = reported
            .checked_add(bad)
            .context("failure count overflow")?;
        previous = Some(index);
    }
    // The guest can print a slowest-test report after a blank line.
    // It cannot resume execution, report failures or add statistics there.
    for line in lines {
        let line = line.trim_start();
        if line.starts_with("Slowest tests:") {
            // This list contains free-form test names, even "Failed ...".
            continue;
        }
        ensure!(
            !["Running ", "Skipping ", "Test '", MARKER]
                .iter()
                .any(|prefix| line.starts_with(prefix))
                && !line.contains(": Failed "),
            "unexpected test record after statistics"
        );
    }
    ensure!(previous.is_some(), "no statistics");
    ensure!(
        failed == reported,
        "parsed {failed} failure reports, but the ROM's summary disagrees"
    );
    Ok(())
}

pub fn parse<'a>(
    output: &'a str,
    skips: &'a Skips,
    level: Option<super::Level>,
) -> Result<(&'a str, Vec<Test<'a>>)> {
    let summary = Regex::new(r"(?m)^Finished in [0-9]+\.[0-9]{2}s\. ")?;
    let mut markers = summary.find_iter(output);
    let first = markers
        .next()
        .context("the ROM's summary is missing or malformed")?;
    ensure!(markers.next().is_none(), "duplicate ROM summary");
    let failure = Regex::new(concat!(
        r"^(?: with '(.*)'| with unknown arguments)?",
        r" failed(?: with ((?:unknown )?exception))?: (.*)$"
    ))?;
    let mut tests: Vec<Test<'_>> = Vec::new();
    let mut seen = BTreeMap::<&str, usize>::new();
    let mut failed = 0;
    let mut continuing = false;
    for line in output[..first.start()].lines() {
        if let Some((running, name)) = progress(line, skips)? {
            let number = seen.entry(name).or_default();
            *number += 1;
            tests.push(Test {
                name,
                occurrence: (*number > 1).then_some(*number),
                status: if running { "pass" } else { "blocked" },
                stop: if running {
                    None
                } else {
                    Some(skips.get(name).context("unexpected skip")?)
                },
                failures: Vec::new(),
            });
            continuing = false;
        } else if continuing && !line.is_empty() {
            let message = &mut tests
                .last_mut()
                .unwrap()
                .failures
                .last_mut()
                .unwrap()
                .message;
            message.push('\n');
            message.push_str(line);
        } else if line.starts_with("Test '") {
            let test = tests
                .last_mut()
                .filter(|test| test.status != "blocked")
                .context("failure without a running test")?;
            let record = line
                .strip_prefix(&format!("Test '{}'", test.name))
                .and_then(|rest| failure.captures(rest))
                .context("a failure report does not belong to the running test")?;
            test.status = "fail";
            test.failures.push(Failure {
                input: record.get(1).map(|v| v.as_str().to_owned()),
                kind: record.get(2).map(|v| v.as_str().to_owned()),
                message: record[3].to_owned(),
            });
            continuing = true;
            failed += 1;
        } else {
            continuing = false;
        }
    }
    statistics(&output[first.end()..], failed, level).context("invalid ROM summary")?;
    ensure!(!tests.is_empty(), "summary without any tests");
    Ok((output[first.start()..].lines().next().unwrap(), tests))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn results<'a>(output: &'a str, skips: &'a Skips) -> Result<(&'a str, Vec<Test<'a>>)> {
        parse(output, skips, None)
    }

    #[test]
    fn all_categories_and_failure_forms_are_counted_in_order() -> Result<()> {
        let text = concat!(
            "Running CPU...\nRunning Clock...\nRunning Pipeline...\n",
            "Test 'Pipeline' failed with exception: AddressError\n\n",
            "Running Hazard...\nRunning Quirk...\n",
            "Test 'Quirk' with unknown arguments failed: incorrect result\n\n",
            "Test 'Quirk' with '7' failed with unknown exception: wrong value\nexpected 8, got 7\n\n",
            "Skipping Blocked...\nRunning Quirk...\n",
            "Finished in 1.00s. Base: Failed 0 of 2 tests (100% success rate)\n",
            "Timing: Failed 0 of 3 tests (100% success rate)\n",
            "Cycle: Failed 1 of 4 tests (75% success rate)\n",
            "CP0-hazards: Failed 0 of 5 tests (100% success rate)\n",
            "Poorly-understood-quirk: Failed 2 of 6 tests (66% success rate)\n",
            "\nSlowest tests: CPU (0.5s)\n"
        );
        let skips = Skips::from([("Blocked".into(), "unsupported operation".into())]);
        let (summary, tests) = results(text, &skips)?;
        assert_eq!(
            summary,
            "Finished in 1.00s. Base: Failed 0 of 2 tests (100% success rate)"
        );
        assert_eq!(
            json!(tests),
            json!([
                {"name":"CPU","status":"pass"},{"name":"Clock","status":"pass"},
                {"name":"Pipeline","status":"fail","failures":[{"input":null,"kind":"exception","message":"AddressError"}]},
                {"name":"Hazard","status":"pass"},
                {"name":"Quirk","status":"fail","failures":[
                    {"input":null,"message":"incorrect result"},
                    {"input":"7","message":"wrong value\nexpected 8, got 7","kind":"unknown exception"}]},
                {"name":"Blocked","status":"blocked","stop":"unsupported operation"},
                {"name":"Quirk","status":"pass","occurrence":2}
            ])
        );
        Ok(())
    }

    #[test]
    fn require_complete_statistics_even_if_base_is_absent() {
        let prefix = "Running Example...\nFinished in 1.00s. ";
        let valid = "Base: Failed 0 of 1 tests (100% success rate)\n";
        let parse = |suffix: &str| results(&format!("{prefix}{suffix}"), &Skips::new()).is_ok();
        assert!(parse(&valid.replace("Base", "Timing")));
        for suffix in [
            String::new(),
            "\n".into(),
            valid.trim_end().into(),
            valid.replace("of 1", "of 0"),
            valid.replace("0 of 1", "2 of 1"),
            valid.replace("100%", "99%"),
            valid.replace("Base", "Unknown"),
            format!("{valid}Timing: Failed 0 of"),
            format!("{valid}{valid}"),
            format!("{}{valid}", valid.replace("Base", "Cycle")),
            "Base: Failed 1 of 1 tests (0% success rate)\n".into(),
        ] {
            assert!(!parse(&suffix), "{suffix:?}");
        }
        for bad in [
            "",
            "Finished in",
            "Finished in 1.00s.\n",
            "Test 'Example' failed: wrong\n\n",
            "Test 'Wrong' failed: wrong\n\n",
        ] {
            let text = if bad.starts_with("Test") {
                format!("Running Example...\n{bad}Finished in 1.00s. {valid}")
            } else {
                format!("Running Example...\n{bad}")
            };
            assert!(results(&text, &Skips::new()).is_err());
        }
    }

    #[test]
    fn no_progress_or_failure_records_after_statistics() -> Result<()> {
        let skips = Skips::from([("Blocked".into(), "stop".into())]);
        let complete = concat!(
            "Running Good...\n",
            "Finished in 0.12s. Base: Failed 0 of 1 tests (100% success rate)\n\n"
        );
        let slowest = "Slowest tests: Good (0.12s)\n";
        results(&format!("{complete}{slowest}"), &skips)?;
        results(
            &format!("{complete}{slowest}").replace("Good", "Failed load"),
            &skips,
        )?;
        for invalid in [
            "Test 'Good' failed: late error\n\n",
            "Running More...\n",
            "Skipping Blocked...\n",
            "Timing: Failed 1 of 1 tests (0% success rate)\n",
            "Finished in 1.00s.",
            "Running Truncated",
        ] {
            for tail in ["", slowest] {
                let text = format!("{complete}{tail}{invalid}");
                assert!(results(&text, &skips).is_err(), "{text:?}");
            }
        }
        Ok(())
    }

    #[test]
    fn completed_results_independently_reject_running_a_skipped_test() {
        let skips = Skips::from([("Blocked".into(), "stop".into())]);
        let text = "Running Blocked...\nFinished in 0.12s. Base: Failed 0 of 1 tests (100% success rate)\n";
        assert!(results(text, &skips).is_err());
    }

    #[test]
    fn progress_and_results_agree_on_skips_and_line_endings() -> Result<()> {
        let skips = Skips::from([("Blocked".into(), "stop".into())]);
        let summary = "Finished in 0.12s. Base: Failed 0 of 1 tests (100% success rate)\n";
        for invalid in [
            "Running Blocked...\r\n",
            "Running Blocked...\n",
            "Skipping Unexpected...\r\n",
            "Running ...\r\n",
        ] {
            let text = format!("Running Good...\n{invalid}{summary}");
            assert!(started(&text, &skips).is_err(), "{text:?}");
            assert!(results(&text, &skips).is_err(), "{text:?}");
        }
        let valid =
            format!("Skipping Blocked...\nRunning Good...\n{summary}\nSlowest tests: Good\n");
        let crlf = valid.replace('\n', "\r\n");
        assert_eq!(started(&crlf, &skips)?, (2, Some("Good")));
        assert_eq!(
            json!(results(&crlf, &skips)?),
            json!(results(&valid, &skips)?)
        );
        assert_eq!(started("Running Good...\r", &skips)?, (0, None));
        Ok(())
    }

    #[test]
    fn progress_requires_a_complete_name_and_matching_skip() -> Result<()> {
        let skips = Skips::from([("Blocked".into(), "stop".into())]);
        for tail in [
            "Running ",
            "Running Second",
            "Running Second...",
            "Skipping ",
            "Skipping Blocked...\n",
        ] {
            assert_eq!(
                started(&format!("Running First...\n{tail}"), &skips)?.1,
                None
            );
        }
        for bad in [
            "Running Blocked...\n",
            "Skipping Unexpected...\n",
            "Running ...\n",
        ] {
            assert!(started(bad, &skips).is_err());
        }
        Ok(())
    }
}
