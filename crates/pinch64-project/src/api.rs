// SPDX-License-Identifier: GPL-3.0-or-later

//! The Project and issue credentials have separate, narrow scopes.
//! Every page is a single attempt. A caller losing a write response must
//! inspect the current records before deciding whether anything is left to do.

use anyhow::{Context, Result, bail, ensure};
use pinch64_ci::capture;
use regex::Regex;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::env;
use std::process::Command;
use std::time::{Duration, Instant};

use crate::model::API;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Issues,
    Project,
    JobLog,
    Credential,
}

#[derive(Debug)]
pub struct Request<'a> {
    pub method: &'static str,
    pub path: &'a str,
    pub payload: Option<&'a Value>,
    pub scope: Scope,
}

impl Request<'_> {
    pub fn write(&self) -> bool {
        if self.scope == Scope::Project {
            return self
                .payload
                .and_then(|v| v["query"].as_str())
                .is_some_and(|text| text.trim_start().starts_with("mutation"));
        }
        self.method != "GET"
    }
}

#[derive(Default)]
pub struct Reply {
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

impl Reply {
    fn json(&self) -> Result<Value> {
        if self.body.trim().is_empty() {
            Ok(Value::Null)
        } else {
            serde_json::from_str(&self.body).context("GitHub returned unreadable JSON")
        }
    }
}

fn path_valid(path: &str) -> bool {
    let endpoint = path.split_once('?').map_or(path, |(path, _)| path);
    !endpoint.starts_with('-')
        && !endpoint.contains(':')
        && !endpoint
            .split('/')
            .any(|segment| matches!(segment, "" | "." | ".."))
        && !path.contains(['#', '\\', '{', '}'])
        && !path.chars().any(char::is_whitespace)
}

pub trait Api {
    fn send(&mut self, request: Request<'_>) -> Result<Reply>;

    fn get(&mut self, path: &str) -> Result<Value> {
        self.send(Request {
            method: "GET",
            path,
            payload: None,
            scope: Scope::Issues,
        })?
        .json()
    }

    fn write(
        &mut self,
        method: &'static str,
        path: &str,
        payload: Option<&Value>,
    ) -> Result<Value> {
        ensure!(
            matches!(method, "POST" | "PATCH" | "DELETE" | "PUT"),
            "Invalid GitHub method"
        );
        self.send(Request {
            method,
            path,
            payload,
            scope: Scope::Issues,
        })?
        .json()
    }

    fn job_log(&mut self, id: u64) -> Result<String> {
        ensure!(id > 0, "Expected a positive job number");
        Ok(self
            .send(Request {
                method: "GET",
                path: &format!("{API}/actions/jobs/{id}/logs"),
                payload: None,
                scope: Scope::JobLog,
            })?
            .body)
    }

    fn graphql(&mut self, query: &str, variables: Value) -> Result<Value> {
        let payload = json!({"query":query,"variables":variables});
        let response = self
            .send(Request {
                method: "POST",
                path: "graphql",
                payload: Some(&payload),
                scope: Scope::Project,
            })?
            .json()?;
        ensure!(
            response["data"].is_object()
                && (response["errors"].is_null() || response["errors"] == json!([])),
            "Incomplete or failed GraphQL response"
        );
        Ok(response["data"].clone())
    }

    fn pages(&mut self, path: &str) -> Result<Vec<Value>> {
        self.paginate(path, 100)
    }

    fn paginate(&mut self, path: &str, max_pages: usize) -> Result<Vec<Value>> {
        ensure!(
            max_pages > 0 && path_valid(path),
            "Expected a GitHub REST path and positive page limit"
        );
        let mut path = path.to_owned();
        if !path
            .split_once('?')
            .is_some_and(|(_, query)| query.split('&').any(|s| s.starts_with("per_page=")))
        {
            path.push(if path.contains('?') { '&' } else { '?' });
            path.push_str("per_page=100");
        }
        let mut visited = HashSet::new();
        let mut rows = Vec::new();
        let next = Regex::new(r#"<([^>]+)>;\s*rel="next""#)?;
        for _ in 0..max_pages {
            ensure!(
                visited.insert(path.clone()),
                "GitHub pagination repeated a page"
            );
            let reply = self.send(Request {
                method: "GET",
                path: &path,
                payload: None,
                scope: Scope::Issues,
            })?;
            let mut data = reply.json()?;
            let page = data
                .as_array_mut()
                .context("GitHub list response is missing or incomplete")?;
            let header = reply.headers.get("link").map_or("", String::as_str);
            let mut links = next.captures_iter(header);
            let Some(link) = links.next() else {
                ensure!(
                    !header.contains("\"next\""),
                    "Unrecognized GitHub pagination"
                );
                rows.append(page);
                return Ok(rows);
            };
            ensure!(
                links.next().is_none() && !page.is_empty(),
                "Invalid GitHub pagination"
            );
            let following = link[1]
                .strip_prefix("https://api.github.com/")
                .filter(|s| path_valid(s))
                .context("Refusing pagination outside api.github.com")?;
            rows.append(page);
            path = following.to_owned();
        }
        bail!("GitHub pagination exceeded {max_pages} pages, results are incomplete")
    }

    fn wait(&mut self, time: Duration) {
        std::thread::sleep(time);
    }
}

pub struct Client {
    pub reads: u64,
    pub writes: u64,
    pub public: bool,
    pub deadline: Option<Instant>,
}

impl Client {
    pub fn new(public: bool, deadline: Option<Instant>) -> Self {
        Self {
            reads: 0,
            writes: 0,
            public,
            deadline,
        }
    }

    fn command(&self, request: &Request<'_>) -> Result<Command> {
        ensure!(path_valid(request.path), "Expected a GitHub API path");
        if self.public {
            ensure!(
                request.method == "GET" && matches!(request.scope, Scope::Issues | Scope::JobLog),
                "Public-read mode cannot mutate GitHub or access Projects"
            );
            let mut cmd = Command::new("curl");
            for name in ["GH_TOKEN", "GITHUB_TOKEN", "PROJECT_TOKEN", "ISSUES_TOKEN"] {
                cmd.env_remove(name);
            }
            cmd.args([
                "-q",
                "--silent",
                "--show-error",
                "--include",
                "--suppress-connect-headers",
            ])
            .arg(format!("https://api.github.com/{}", request.path));
            return Ok(cmd);
        }
        let mut cmd = Command::new("gh");
        cmd.args([
            "api",
            "--hostname",
            "github.com",
            "--include",
            "--method",
            request.method,
            request.path,
        ])
        .env_remove("ISSUES_TOKEN")
        .env_remove("PROJECT_TOKEN")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1");
        if matches!(request.scope, Scope::Project | Scope::Credential) {
            let token = env::var_os("PROJECT_TOKEN")
                .filter(|s| !s.is_empty())
                .context(
                    "PROJECT_TOKEN is required for Projects. Issue credentials are not reused.",
                )?;
            cmd.env_remove("GITHUB_TOKEN").env("GH_TOKEN", token);
        } else if let Some(token) = env::var_os("ISSUES_TOKEN").filter(|s| !s.is_empty()) {
            cmd.env_remove("GITHUB_TOKEN").env("GH_TOKEN", token);
        }
        if request.scope == Scope::JobLog {
            // Some gh versions reject ANSI in a pipe unless explicitly allowed.
            // Probe local CLI help before making the single log request.
            let (ok, help) = capture(
                Command::new("gh")
                    .args(["api", "--help"])
                    .env_remove("PROJECT_TOKEN")
                    .env_remove("ISSUES_TOKEN")
                    .env("GH_NO_UPDATE_NOTIFIER", "1"),
                self.deadline,
                Duration::from_secs(10),
            )?;
            if ok && help.contains("--allow-escape-sequences") {
                cmd.arg("--allow-escape-sequences");
            }
        }
        Ok(cmd)
    }
}

impl Api for Client {
    fn send(&mut self, request: Request<'_>) -> Result<Reply> {
        let mut cmd = self.command(&request)?;
        // Keep JSON out of the process list. The temporary file is private
        // and is removed on exit from this scope, including error paths.
        let _input = if let Some(payload) = request.payload {
            let mut file = tempfile::NamedTempFile::new()?;
            serde_json::to_writer(&mut file, payload)?;
            cmd.arg("--input").arg(file.path());
            Some(file)
        } else {
            None
        };
        ensure!(
            self.deadline.is_none_or(|end| Instant::now() < end),
            "GitHub request deadline exceeded, results are incomplete. Rerun with a longer --timeout."
        );
        if request.write() {
            self.writes += 1;
        } else {
            self.reads += 1;
        }
        let limit = Duration::from_secs(if self.public { 30 } else { 90 });
        let (success, output) = capture(&mut cmd, self.deadline, limit).with_context(|| {
            if request.write() {
                "GitHub write unconfirmed. Reread current state before retrying."
            } else {
                "GitHub read unavailable"
            }
        })?;
        parse_reply(success, &output, &request)
    }
}

fn parse_reply(ok: bool, raw: &str, request: &Request<'_>) -> Result<Reply> {
    // gh emits LF on Unix. Keep CRLF and escape sequences in the log itself.
    let (head, body) = ["\r\n\r\n", "\n\n"]
        .into_iter()
        .filter_map(|separator| raw.split_once(separator))
        .min_by_key(|(head, _)| head.len())
        .context("Missing GitHub response headers")?;
    let mut status = head
        .lines()
        .next()
        .unwrap_or_default()
        .split_ascii_whitespace();
    ensure!(
        status.next().is_some_and(|s| s.starts_with("HTTP/")),
        "Missing GitHub status"
    );
    let code = status
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .context("Invalid GitHub status")?;
    // Never replay diagnostic text, job output or response bodies in errors.
    ensure!(
        ok && (200..300).contains(&code),
        "GitHub {} {} failed (HTTP {code})",
        request.method,
        request.path
    );
    let mut headers = BTreeMap::new();
    for line in head.lines().skip(1) {
        if let Some((key, value)) = line.split_once(':') {
            let name = key.to_ascii_lowercase();
            if matches!(
                name.as_str(),
                "link" | "x-oauth-scopes" | "github-authentication-token-expiration"
            ) {
                ensure!(
                    headers.insert(name, value.trim().to_owned()).is_none(),
                    "Ambiguous GitHub response headers"
                );
            }
        }
    }
    Ok(Reply {
        headers,
        body: body.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    struct Pages(VecDeque<Reply>);
    impl Api for Pages {
        fn send(&mut self, r: Request<'_>) -> Result<Reply> {
            assert_eq!(r.method, "GET");
            assert!(r.path.starts_with("repos/"));
            self.0.pop_front().context("Unexpected request")
        }
    }
    fn page(link: &str) -> Reply {
        Reply {
            headers: BTreeMap::from([("link".into(), link.into())]),
            body: "[1]".into(),
        }
    }

    #[test]
    fn pagination_bounds_and_rejects_cycles_foreign_or_incomplete_pages() {
        let first =
            r#"<https://api.github.com/repos/owner/issues?per_page=100&page=2>; rel="next""#;
        let path = "repos/owner/issues";
        let mut pages = Pages([page(first), page("")].into());
        assert_eq!(pages.pages(path).unwrap(), vec![json!(1), json!(1)]);
        let mut pages = Pages([page(first), page("")].into());
        assert!(pages.paginate(path, 1).is_err());
        assert_eq!(pages.0.len(), 1);
        for link in [
            r#"<https://example.org/repos/owner/issues>; rel="next""#,
            r#"<https://api.github.com/repos/owner/issues?per_page=100>; rel="next""#,
            r#"bad; rel="next""#,
            r#"<https://api.github.com/repos/../issues>; rel="next""#,
        ] {
            let mut pages = Pages([page(link), page("")].into());
            assert!(pages.pages(path).is_err());
            assert_eq!(pages.0.len(), 1);
        }
        assert!(Pages([page(first)].into()).pages(path).is_err());
    }

    #[test]
    fn log_contents_are_opaque_and_never_replayed_in_errors() {
        let request = Request {
            method: "GET",
            path: "repos/owner/actions/jobs/1/logs",
            payload: None,
            scope: Scope::JobLog,
        };
        let log = "\x1b[31mSensitive\x1b[0m\r\n\r\ntext";
        for newline in ["\n", "\r\n"] {
            let raw =
                format!("HTTP/2 200 OK{newline}Content-Type: text/plain{newline}{newline}{log}");
            assert_eq!(parse_reply(true, &raw, &request).unwrap().body, log);
            for (success, code) in [(false, "200"), (true, "403"), (true, "302")] {
                let error = parse_reply(success, &raw.replace("200", code), &request)
                    .err()
                    .unwrap()
                    .to_string();
                assert!(error.contains(code));
                assert!(!error.contains("Sensitive"));
            }
        }
    }

    #[test]
    fn public_mode_and_deadline_reject_calls_before_starting_a_process() {
        let mut client = Client::new(true, Some(Instant::now()));
        assert!(client.get("user").is_err());
        assert!(client.write("PATCH", "issues/1", None).is_err());
        assert!(client.graphql("query{user}", json!({})).is_err());
        assert!(client.job_log(0).is_err());
        assert_eq!((client.reads, client.writes), (0, 0));
        for path in [
            "https://example.org/",
            "repos/../project",
            "/",
            "--bad",
            "repos/{owner}",
        ] {
            assert!(!path_valid(path));
        }
    }
}
