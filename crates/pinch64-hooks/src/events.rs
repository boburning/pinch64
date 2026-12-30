// SPDX-License-Identifier: GPL-3.0-or-later

use super::repo::Repo;
use super::{checkpoint, protection, verification};
use anyhow::{Context, Result};
use regex::Regex;
use serde_json::{Value, json};

/// The cheapest event path never consults Git or private state.
pub fn routine_read(payload: &Value) -> bool {
    if payload["tool_name"] != "Bash"
        || !matches!(
            payload["hook_event_name"].as_str(),
            Some("PreToolUse" | "PostToolUse")
        )
    {
        return false;
    }
    let Some(command) = payload["tool_input"]["command"].as_str() else {
        return false;
    };
    if command.contains([';', '&', '|', '<', '>', '\n', '\x60', '$', '\\']) {
        return false;
    }
    let mut words = command.split_whitespace();
    match words.next() {
        Some("git") => matches!(
            words.next(),
            Some("status" | "log" | "diff" | "show" | "rev-parse" | "ls-files" | "grep")
        ),
        Some("pwd" | "ls" | "cat" | "head" | "tail" | "wc" | "rg" | "grep") => true,
        _ => false,
    }
}

fn context(event: &str, message: &str) -> Value {
    json!({"hookSpecificOutput": {
        "hookEventName": event,
        "additionalContext": &message[..message.floor_char_boundary(2048)]
    }})
}

fn role(name: &str) -> &'static str {
    match name.trim().to_ascii_lowercase().replace('-', "_").as_str() {
        "review" | "reviewer" | "code_review" | "code_reviewer" | "independent_reviewer" => {
            "Stay non-writing. Assess the exact candidate against accepted policy. Report findings and limits."
        }
        "worker" => "Respect assigned paths and ownership. Report changes and checks.",
        "divergence" => "Locate the first failing observation and compare independent evidence.",
        "performance" => "Identify baseline, workload and comparable measurements.",
        "verification" => "Report requested checks, actual host and backend coverage and gaps.",
        _ => {
            "Respect assigned scope. If assigned to review, stay non-writing and assess the exact candidate independently."
        }
    }
}

pub fn handle(repo: &Repo, payload: &Value) -> Result<Option<Value>> {
    let event = payload["hook_event_name"]
        .as_str()
        .context("Unknown event")?;
    match event {
        "SessionStart" | "SessionEnd" | "Interrupt" | "PreCompact" | "PostCompact" => Ok(
            checkpoint::lifecycle(repo, event, payload)?.map(|message| context(event, &message)),
        ),
        "SubagentStart" => Ok(Some(context(
            event,
            role(payload["agent_type"].as_str().unwrap_or_default()),
        ))),
        "SubagentStop" => {
            // Do not store the report or infer approval from a heading.
            let report = payload["last_assistant_message"]
                .as_str()
                .unwrap_or_default();
            let headings = Regex::new(r"(?im)^\s*(?:#+\s*|[-*]\s*)?\**(checks|blockers)\b")?;
            let mut checks = false;
            let mut blockers = false;
            for heading in headings.captures_iter(report) {
                checks |= heading[1].eq_ignore_ascii_case("checks");
                blockers |= heading[1].eq_ignore_ascii_case("blockers");
            }
            Ok((!checks || !blockers).then(|| json!({
                "systemMessage":"Confirm delegated checks and blockers before relying on this report."
            })))
        }
        "PreToolUse" | "PostToolUse" => {
            verification::observe(repo, event, payload)?;
            if event == "PreToolUse" {
                return Ok(protection::inspect(repo, payload)?
                    .map(|warning| json!({"systemMessage":warning})));
            }
            Ok(None)
        }
        "Stop" => Ok(verification::completion(repo, payload)?
            .map(|message| json!({"systemMessage":message}))),
        _ => Ok(None),
    }
}
