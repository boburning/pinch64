// SPDX-License-Identifier: GPL-3.0-or-later

use super::{Finding, Report};
use anyhow::{Context, Result, ensure};
use pinch64_ci::{GitHub, REPO, WEB, valid_sha};
use serde_json::{Value, json};
use std::{env, fs::File, io::ErrorKind, path::Path};

const MARKER: &str = "<!-- pinch64:advisory-alert:v1 -->";
const OPEN: &str = "<!-- pinch64:advisory-findings -->";
const CLOSE: &str = "<!-- /pinch64:advisory-findings -->";

fn plain(text: &str, limit: usize) -> String {
    let safe = text
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ".,:;()+/_=<>^~'*-".contains(ch) {
                ch
            } else {
                ' '
            }
        })
        .collect::<String>();
    let collapsed = safe.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return "unknown".into();
    }
    collapsed.chars().take(limit).collect()
}

fn span(text: &str) -> String {
    format!("\x60{}\x60", plain(text, 300))
}

fn rustsec(id: &str) -> bool {
    let mut fields = id.split('-');
    fields.next() == Some("RUSTSEC")
        && (0..2).all(|_| {
            fields
                .next()
                .is_some_and(|num| num.len() == 4 && num.bytes().all(|b| b.is_ascii_digit()))
        })
        && fields.next().is_none()
}

fn listed(found: &[Finding]) -> String {
    let mut rows = Vec::new();
    for f in found {
        let name = match f.id.as_deref() {
            Some(id) if rustsec(id) => format!("[{id}](https://rustsec.org/advisories/{id})"),
            _ => span(&f.kind),
        };
        rows.push(format!(
            "- {name} ({}) in {} — {}",
            span(&f.kind),
            span(&f.package),
            span(&f.title)
        ));
        if !f.used_by.is_empty() {
            rows.push(format!(
                "  - Used by \x60{}\x60",
                plain(&f.used_by.join(", "), 600)
            ));
        }
        if let Some(fix) = &f.fix {
            rows.push(format!("  - {}", span(fix)));
        }
    }
    rows.join("\n")
}

fn title(found: &[Finding]) -> String {
    let mut names = Vec::new();
    for f in found {
        let label = plain(f.id.as_deref().unwrap_or(&f.package), 60);
        if !names.contains(&label) {
            names.push(label);
        }
    }
    let more = if names.len() > 3 {
        format!(" and {} more", names.len() - 3)
    } else {
        String::new()
    };
    names.truncate(3);
    format!(
        "Advisory lookup fails on main for {}{more}",
        names.join(", ")
    )
}

fn recorded(body: &str) -> Option<&str> {
    Some(body.split_once(OPEN)?.1.split_once(CLOSE)?.0.trim())
}

fn body(report: &Report, run: &str, rows: &str) -> String {
    format!("{MARKER}

The [advisory lookup]({run}) fails for \x60main\x60 at \x60{}\x60.

{OPEN}
{rows}
{CLOSE}

Read the comments and open pull requests before [claiming a repair]({WEB}/blob/main/docs/DEPENDENCIES.md#triage-and-ownership). An exception needs a reviewed entry in \x60deny.toml\x60.

The release gate checks both the open \x60release-blocker\x60 label and current findings. Required runs this lookup on pull requests that change dependency inputs.

The Advisories workflow updates this description on each failing run and closes the issue after a clean lookup on main. It runs daily and when dependency inputs change. To check a repair sooner, run \x60gh workflow run advisories.yml --ref main\x60.", report.commit)
}

pub(super) fn from_file(path: &Path) -> Result<()> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            println!("The lookup wrote no report. Leaving any alert as it is.");
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    };
    let report: Report = serde_json::from_reader(file)?;
    ensure!(
        env::var("GITHUB_REPOSITORY")? == REPO
            && env::var("GITHUB_SERVER_URL")? == "https://github.com"
            && env::var("GITHUB_REF")? == "refs/heads/main",
        "Only the main workflow may update this issue"
    );
    let run = env::var("GITHUB_RUN_ID")?.parse::<u64>()?;
    let mut api = GitHub::default();
    apply(&report, run, |method, path, data| {
        if method == "GET" {
            api.get(path)
        } else {
            api.write(method, path, &data)
        }
    })
}

fn apply(
    report: &Report,
    run: u64,
    mut request: impl FnMut(&str, &str, Value) -> Result<Value>,
) -> Result<()> {
    ensure!(
        valid_sha(&report.commit) && run > 0,
        "Invalid report commit or workflow run"
    );
    let link = format!("{WEB}/actions/runs/{run}");
    let mut alerts = std::collections::BTreeMap::new();
    let mut numbers = std::collections::HashSet::new();
    for page in 1.. {
        let path =
            format!("issues?state=open&creator=github-actions%5Bbot%5D&per_page=100&page={page}");
        let response = request("GET", &path, Value::Null)?;
        let rows = response.as_array().context("Missing issue list")?;
        for row in rows {
            let number = row["number"]
                .as_u64()
                .filter(|n| *n > 0)
                .context("Invalid issue number")?;
            ensure!(
                numbers.insert(number),
                "Inconsistent or repeated issue page"
            );
            if row.get("pull_request").is_none()
                && row["user"]["login"] == "github-actions[bot]"
                && let Some(text) = row["body"].as_str().filter(|s| s.contains(MARKER))
            {
                alerts.insert(number, text.to_owned());
            }
        }
        if rows.len() < 100 {
            break;
        }
    }
    if report.findings.is_empty() {
        for number in alerts.keys() {
            let comment = format!(
                "The [advisory lookup]({link}) passes for main at \x60{}\x60.",
                report.commit
            );
            request(
                "POST",
                &format!("issues/{number}/comments"),
                json!({"body":comment}),
            )?;
            request(
                "PATCH",
                &format!("issues/{number}"),
                json!({"state":"closed","state_reason":"completed"}),
            )?;
            println!("closed #{number}");
        }
        return Ok(());
    }
    let rows = listed(&report.findings);
    let mut payload = json!({"title":title(&report.findings),"body":body(report,&link,&rows)});
    if let Some((number, prior)) = alerts.pop_first() {
        request("PATCH", &format!("issues/{number}"), payload)?;
        println!("updated #{number}");
        if recorded(&prior) != Some(rows.as_str()) {
            request(
                "POST",
                &format!("issues/{number}/comments"),
                json!({"body":format!("The findings changed in the [latest lookup]({link}).\n\n{rows}")}),
            )?;
        }
        for other in alerts.keys() {
            println!("left the additional alert #{other} open");
        }
    } else {
        // Never change an existing issue's labels or set owner priority.
        payload["labels"] = json!(["dependencies", "release-blocker"]);
        let created = request("POST", "issues", payload)?;
        println!(
            "opened #{}",
            created["number"]
                .as_u64()
                .context("No issue number returned")?
        );
    }
    Ok(())
}

#[test]
fn alert_owns_only_its_issue_and_sets_labels_only_on_creation() -> Result<()> {
    let mut report = Report {
        commit: "a".repeat(40),
        findings: vec![],
    };
    let mut issues = vec![
        json!({"number":1,"user":{"login":"someone"},"body":MARKER}),
        json!({"number":2,"user":{"login":"github-actions[bot]"},"body":null}),
        json!({"number":3,"user":{"login":"github-actions[bot]"},"body":MARKER,"pull_request":{}}),
    ];
    let mut writes = Vec::new();
    let mut run = |report: &Report| -> Result<Vec<(String, String, Value)>> {
        apply(report, 7, |method, path, data| {
            if method == "GET" {
                assert!(path.contains("state=open&creator=github-actions%5Bbot%5D"));
                return Ok(json!(issues));
            }
            writes.push((method.into(), path.into(), data.clone()));
            match (method, path) {
                ("POST", "issues") => {
                    let mut created = data;
                    created["number"] = json!(4);
                    created["user"] = json!({"login":"github-actions[bot]"});
                    issues.push(created.clone());
                    return Ok(created);
                }
                ("PATCH", "issues/4") if data["state"] == "closed" => {
                    issues.pop();
                }
                ("PATCH", "issues/4") => issues[3]["body"] = data["body"].clone(),
                ("POST", "issues/4/comments") => {}
                _ => panic!("unexpected mutation {path}"),
            }
            Ok(Value::Null)
        })?;
        Ok(std::mem::take(&mut writes))
    };
    assert!(run(&report)?.is_empty());
    report.findings.push(Finding {
        kind: "notice".into(),
        id: Some("RUSTSEC-2026-0740".into()),
        title: "a\x60b @user #12 <!-- --> [l](other)".into(),
        package: "zbus 5.19.1".into(),
        used_by: vec![],
        fix: None,
    });
    let writes = run(&report)?;
    assert_eq!(writes.len(), 1);
    assert_eq!(
        writes[0].2["labels"],
        json!(["dependencies", "release-blocker"])
    );
    let rows = recorded(writes[0].2["body"].as_str().unwrap()).unwrap();
    assert!(!rows.contains(['@', '#', '!']));
    assert!(rows.contains("[RUSTSEC-2026-0740]"));
    let writes = run(&report)?;
    assert_eq!(writes.len(), 1);
    assert!(writes[0].2.get("labels").is_none());
    report.findings[0].id = Some("RUSTSEC-2026-0741".into());
    assert_eq!(run(&report)?.len(), 2);
    report.findings.clear();
    assert_eq!(run(&report)?.len(), 2);
    assert!(run(&report)?.is_empty());
    report.commit.clear();
    assert!(run(&report).is_err());
    Ok(())
}
