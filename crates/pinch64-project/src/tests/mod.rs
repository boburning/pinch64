// SPDX-License-Identifier: GPL-3.0-or-later

//! In-memory GitHub fixtures. Production request construction, pagination,
//! source checks and write sequencing all run through the same API trait.

use crate::api::{Api, Reply, Request, Scope};
use crate::model::{API, issue_path, now};
use crate::source::Saved;
use crate::sync::{self, Trigger};
use anyhow::{Context, Result, bail};
use pinch64_ci::{REPO, WEB};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

mod observations;
mod selection;
mod status;
mod work;

const WHEN: &str = "2026-12-24T12:00:00Z";
const BODY: &str = "## Acceptance\nAnswer the bounded question and retain its evidence.\n";

fn issue(n: u64) -> Value {
    json!({"number":n,"id":n+40,"node_id":format!("I_{n}"),"title":"Test issue","body":BODY,
        "state":"open","state_reason":null,"comments":0,"labels":[],
        "url":format!("https://api.github.com/{API}/issues/{n}"),
        "html_url":format!("{WEB}/issues/{n}"),"updated_at":WHEN,
        "sub_issues_summary":{"total":0,"completed":0,"percent_completed":0},
        "issue_dependencies_summary":{"blocked_by":0,"total_blocked_by":0,"blocking":0,"total_blocking":0}})
}

fn comment(id: u64, body: &str) -> Value {
    json!({"id":id,"body":body,"author_association":"OWNER","updated_at":WHEN,
        "user":{"login":"owner","type":"User"},"html_url":format!("{WEB}/issues/1#issuecomment-{id}"),
        "issue_url":format!("https://api.github.com/{API}/issues/1")})
}

fn reply(value: Value) -> Reply {
    Reply {
        body: value.to_string(),
        ..Reply::default()
    }
}

struct Repo {
    issue: Value,
    events: Vec<Value>,
    comments: Vec<Value>,
    card: Value,
    paths: BTreeMap<String, Value>,
    requests: Vec<String>,
    writes: Vec<&'static str>,
    waits: usize,
    defaults: VecDeque<Value>,
    after: fn(&mut Repo, &str) -> Result<()>,
}

impl Repo {
    fn new() -> Self {
        Self {
            issue: issue(1),
            events: vec![],
            comments: vec![],
            card: json!({"id":"PVTI_1","isArchived":false,"project":{"id":"PVT_3"},
                "createdAt":"2026-01-01T00:00:00Z","fieldValueByName":{"name":"Ready"}}),
            paths: BTreeMap::new(),
            requests: vec![],
            writes: vec![],
            waits: 0,
            defaults: VecDeque::new(),
            after: |_, _| Ok(()),
        }
    }

    fn push(&mut self, action: &str, label: &str) {
        let mut event = json!({"id":self.events.len()+1,"event":action,"created_at":WHEN,"actor":{"login":"owner"}});
        let labels = self.issue["labels"].as_array_mut().unwrap();
        match action {
            "labeled" | "unlabeled" => {
                event["label"] = json!({"name":label});
                if action == "labeled" {
                    labels.push(event["label"].clone())
                } else {
                    labels.retain(|v| v["name"] != label)
                }
            }
            "closed" => {
                self.issue["state"] = json!("closed");
                self.issue["state_reason"] = json!("completed");
            }
            "reopened" => {
                self.issue["state"] = json!("open");
                self.issue["state_reason"] = json!("reopened");
            }
            _ => {}
        }
        self.events.push(event);
    }

    fn label(&mut self, name: &str) {
        self.push("labeled", name)
    }
    fn sync(&mut self) -> Result<Value> {
        let last = self.events.last().cloned().unwrap_or_default();
        let trigger = Trigger::Event(
            json!({"action":last["event"],"label":last["label"],"sender":last["actor"],"issue":self.issue}),
        );
        sync::reconcile(
            self,
            1,
            &trigger,
            "https://github.com/boburning/pinch64/actions/runs/3",
        )
    }

    fn saved(&self) -> Saved {
        self.comments
            .iter()
            .find_map(|c| Saved::parse(c, 1).unwrap())
            .unwrap()
    }

    fn graph(&mut self, payload: &Value) -> Value {
        let query = payload["query"].as_str().unwrap();
        let vars = &payload["variables"];
        if query.contains("user(login:") {
            assert_eq!(vars, &json!({"owner":"boburning","number":3}));
            let options = [
                "Backlog",
                "Ready",
                "In progress",
                "Review",
                "Verification",
                "Done",
            ]
            .map(|name| json!({"name":name,"id":name}));
            json!({"user":{"projectV2":{"id":"PVT_3","field":{"id":"Status","options":options}}}})
        } else if query.contains("projectItems(") {
            assert_eq!(vars["issue"], "I_1");
            let cards = if self.card.is_null() {
                vec![]
            } else {
                vec![self.card.clone()]
            };
            json!({"node":{"projectItems":{"nodes":cards,"pageInfo":{"hasNextPage":false}}}})
        } else if query.contains("node(id: $item)") {
            if let Some(status) = self.defaults.pop_front() {
                self.card["fieldValueByName"] = status;
            }
            json!({"node":self.card})
        } else {
            assert_eq!(vars["project"], "PVT_3");
            assert_eq!(self.saved().receipt.state, "pending");
            if query.contains("addProjectV2ItemById") {
                self.writes.push("add");
                assert!(self.card.is_null());
                assert_eq!(vars["content"], "I_1");
                self.card = Self::new().card;
                json!({"addProjectV2ItemById":{"item":{"id":"PVTI_1"}}})
            } else if query.contains("unarchiveProjectV2Item") {
                self.writes.push("unarchive");
                self.card["isArchived"] = json!(false);
                json!({"unarchiveProjectV2Item":{"item":{"id":"PVTI_1"}}})
            } else {
                assert!(query.contains("updateProjectV2ItemFieldValue"));
                assert_eq!(vars["item"], "PVTI_1");
                assert_eq!(vars["field"], "Status");
                self.writes.push("set");
                self.card["fieldValueByName"] = json!({"name":vars["option"]});
                json!({"updateProjectV2ItemFieldValue":{"projectV2Item":{"id":"PVTI_1"}}})
            }
        }
    }

    fn rest(&mut self, r: &Request<'_>) -> Result<Value> {
        let path = r.path;
        let payload = r.payload.unwrap_or(&Value::Null);
        if r.method == "GET"
            && let Some(value) = self.paths.get(path)
        {
            return Ok(value.clone());
        }
        let issue = issue_path(1);
        if path == issue {
            if r.method == "PATCH" {
                assert_eq!(payload["state"], "closed");
                self.writes.push("close");
                self.push("closed", "");
                self.issue["state_reason"] = payload["state_reason"].clone();
            }
            self.issue["comments"] = json!(self.comments.len());
            return Ok(self.issue.clone());
        }
        if path == format!("{issue}/events?per_page=100") {
            return Ok(json!(self.events));
        }
        if path == format!("{issue}/comments?per_page=100") {
            return Ok(json!(self.comments));
        }
        if let Some(page) = path.strip_prefix(&format!("{issue}/comments?per_page=100&page=")) {
            return Ok(json!(
                self.comments
                    .iter()
                    .skip((page.parse::<usize>()? - 1) * 100)
                    .take(100)
                    .collect::<Vec<_>>()
            ));
        }
        if path == format!("{issue}/comments") && r.method == "POST" {
            self.writes.push("post");
            let body = payload["body"].as_str().unwrap();
            let mut created = comment(100 + self.comments.len() as u64, body);
            if body.starts_with("<!-- pinch64:project-status-receipt:") {
                created["user"] = json!({"login":"github-actions[bot]","type":"Bot"});
            }
            self.comments.push(created.clone());
            return Ok(created);
        }
        if let Some(id) = path.strip_prefix(&format!("{API}/issues/comments/")) {
            let id = id.parse::<u64>()?;
            let row = self
                .comments
                .iter_mut()
                .find(|row| row["id"] == id)
                .context("Unknown comment")?;
            if r.method == "PATCH" {
                self.writes.push("edit");
                row["body"] = payload["body"].clone();
            }
            return Ok(row.clone());
        }
        if let Some(name) = path.strip_prefix(&format!("{issue}/labels/")) {
            assert_eq!(r.method, "DELETE");
            self.writes.push("delete");
            self.push("unlabeled", &name.replace("%3A", ":"));
            return Ok(Value::Null);
        }
        if path == format!("{issue}/labels") {
            assert_eq!(r.method, "POST");
            self.writes.push("label");
            self.label(payload["labels"][0].as_str().unwrap());
            return Ok(self.issue["labels"].clone());
        }
        bail!("Unknown fixture path {path}")
    }
}

impl Api for Repo {
    fn send(&mut self, r: Request<'_>) -> Result<Reply> {
        self.requests.push(r.path.to_owned());
        let before = self.writes.len();
        let result = if r.scope == Scope::Project {
            json!({"data":self.graph(r.payload.unwrap())})
        } else {
            self.rest(&r)?
        };
        assert_eq!(self.writes.len(), before + usize::from(r.write()));
        (self.after)(self, self.writes.get(before).copied().unwrap_or(r.path))?;
        if r.scope == Scope::JobLog {
            Ok(Reply {
                body: result.as_str().unwrap().into(),
                ..Default::default()
            })
        } else {
            Ok(reply(result))
        }
    }
    fn wait(&mut self, _: Duration) {
        self.waits += 1;
    }
}
