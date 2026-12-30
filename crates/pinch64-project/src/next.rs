// SPDX-License-Identifier: GPL-3.0-or-later

//! Reconstruct owner priorities from the current issue graph, without
//! writing a queue or inferring anything about reservations or acceptance.

use crate::api::Api;
use crate::model::{API, id, issue_path, list, now, text, timestamp};
use crate::source::phase;
use anyhow::{Context, Result, ensure};
use clap::Args;
use pinch64_ci::{REPO, WEB};
use regex::Regex;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;

const NAMES: [&str; 3] = ["now", "next", "later"];
const MAX_DEPTH: usize = 32;
// No page ceiling. The paginator refuses a repeated, empty or foreign page,
// and the `--timeout` deadline ends a read that keeps growing. An earlier
// 20-page ceiling had no recorded reason (#2552).
const ALL_PAGES: usize = usize::MAX;
const RECONCILE: &str =
    "Reconcile unknown selection inputs and rerun next before choosing or starting work.";

#[derive(Args)]
pub struct Options {
    /// Bound each displayed list, preserving totals and unknown inputs.
    #[arg(long, default_value_t = 5)]
    pub limit: usize,
    /// Bypass an unavailable candidate for this selection only.
    #[arg(long = "skip", value_name = "ISSUE:REASON")]
    pub skips: Vec<String>,
    /// Read budget in seconds. Past it the ranking is reported incomplete.
    #[arg(long, default_value_t = 180, value_parser = clap::value_parser!(u64).range(1..))]
    pub timeout: u64,
}

fn exclusions(options: &Options) -> Result<BTreeMap<u64, String>> {
    ensure!(
        (1..=50).contains(&options.limit),
        "--limit must be between 1 and 50"
    );
    let mut out = BTreeMap::new();
    for entry in &options.skips {
        let (number, reason) = entry.split_once(':').context("--skip needs ISSUE:REASON")?;
        let n = number
            .parse::<u64>()
            .context("Expected a positive --skip issue")?;
        ensure!(
            n != 0 && number.bytes().all(|b| b.is_ascii_digit()) && !reason.trim().is_empty(),
            "--skip needs ISSUE:REASON"
        );
        ensure!(
            out.insert(n, reason.trim().to_owned()).is_none(),
            "Each --skip issue needs one explicit reason"
        );
    }
    Ok(out)
}

fn checked(item: &Value, local: bool) -> Result<u64> {
    let n = id(&item["number"])?;
    ensure!(
        item.get("pull_request").is_none()
            && matches!(item["state"].as_str(), Some("open" | "closed"))
            && item["labels"].is_array(),
        "Incomplete issue identity or metadata"
    );
    text(&item["title"])?;
    timestamp(&item["updated_at"])?;
    if local {
        ensure!(
            item["url"] == format!("https://api.github.com/{}", issue_path(n))
                && item["html_url"] == format!("{WEB}/issues/{n}"),
            "Issue identity does not belong to Pinch64"
        );
    }
    Ok(n)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Metadata {
    priority: Option<usize>,
    paused: bool,
    urgent: bool,
    parent: Option<u64>,
    children: u64,
    total_blocked_by: u64,
    open_blocked_by: u64,
    requested_status: Option<&'static str>,
}

fn parent(url: &str) -> Result<u64> {
    let value = url
        .strip_prefix(&format!("https://api.github.com/{API}/issues/"))
        .context("Missing or non-Pinch64 native parent. Inspect its scope.")?;
    let n = value.parse::<u64>()?;
    ensure!(n > 0 && n.to_string() == value, "Invalid native parent");
    Ok(n)
}

fn counts(summary: &Value, total: &str, partial: &str) -> Result<(u64, u64)> {
    let count = |key: &str| {
        summary[key]
            .as_u64()
            .context("Native relationship summary missing or incomplete")
    };
    let (all, subset) = (count(total)?, count(partial)?);
    ensure!(subset <= all, "Contradictory native relationship summary");
    Ok((all, subset))
}

fn metadata(item: &Value) -> Result<Metadata> {
    let labels: BTreeSet<_> = list(&item["labels"])?
        .iter()
        .map(|v| text(&v["name"]))
        .collect::<Result<_>>()?;
    let mut priority = None;
    let mut requested_status = None;
    for &label in &labels {
        if let Some(name) = label.strip_prefix("priority:") {
            let value = NAMES
                .iter()
                .position(|&v| v == name)
                .context("Unknown owner priority")?;
            ensure!(
                priority.replace(value).is_none(),
                "Conflicting priority labels"
            );
        }
        if let Some(status) = phase(label) {
            ensure!(
                requested_status.replace(status).is_none(),
                "Conflicting status requests. Inspect reconciliation."
            );
        }
    }
    let (children, _) = counts(&item["sub_issues_summary"], "total", "completed")?;
    let dependencies = &item["issue_dependencies_summary"];
    let (total_blocked_by, open_blocked_by) =
        counts(dependencies, "total_blocked_by", "blocked_by")?;
    counts(dependencies, "total_blocking", "blocking")?;
    let parent = match &item["parent_issue_url"] {
        Value::Null => None,
        url => Some(parent(text(url)?)?),
    };
    Ok(Metadata {
        priority,
        paused: labels.contains("work:paused"),
        urgent: labels.contains("work:urgent"),
        parent,
        children,
        total_blocked_by,
        open_blocked_by,
        requested_status,
    })
}

#[derive(Clone)]
struct Resolved {
    meta: Metadata,
    priority: Option<usize>,
    priority_source: Option<u64>,
    paused_by: Option<u64>,
    ancestors: Vec<u64>,
    unblocks: BTreeSet<u64>,
}

#[derive(Serialize)]
struct Blocker {
    issue: u64,
    url: String,
    local: bool,
    state: String,
    state_reason: Value,
    reason: &'static str,
}

#[derive(Default)]
struct Graph {
    open: BTreeSet<u64>,
    items: BTreeMap<u64, Value>,
    metadata: BTreeMap<u64, Metadata>,
    resolved: BTreeMap<u64, Resolved>,
    errors: BTreeMap<u64, BTreeSet<String>>,
    blockers: BTreeMap<u64, Vec<Blocker>>,
    sources: BTreeMap<u64, BTreeSet<u64>>,
    states: HashMap<String, (Value, Value)>,
    consumers: HashMap<String, BTreeSet<u64>>,
    inconsistent: HashSet<String>,
}

impl Graph {
    fn read(api: &mut dyn Api) -> Result<Self> {
        let path = format!("{API}/issues?state=open&sort=created&direction=asc&per_page=100");
        let mut graph = Self::default();
        for item in api.paginate(&path, ALL_PAGES)? {
            if item.get("pull_request").is_some() {
                continue;
            }
            let n = checked(&item, true)?;
            ensure!(
                item["state"] == "open" && graph.open.insert(n),
                "Open issue membership changed or repeated during pagination. Reread the issues."
            );
            graph.items.insert(n, item);
        }
        Ok(graph)
    }

    fn fail(&mut self, n: u64, error: impl ToString) {
        self.errors.entry(n).or_default().insert(error.to_string());
    }

    fn inherit(&mut self, api: &mut dyn Api, n: u64, trail: &mut Vec<u64>) -> Result<Resolved> {
        if let Some(value) = self.resolved.get(&n) {
            return Ok(value.clone());
        }
        ensure!(
            !trail.contains(&n) && trail.len() < MAX_DEPTH,
            "Native parent cycle or excessive depth. Inspect hierarchy."
        );
        if let std::collections::btree_map::Entry::Vacant(entry) = self.items.entry(n) {
            let item = api.get(&issue_path(n))?;
            ensure!(
                checked(&item, true)? == n,
                "Native relationship returned another issue"
            );
            entry.insert(item);
        }
        let meta = metadata(&self.items[&n])?;
        self.metadata.insert(n, meta.clone());
        let mut value = Resolved {
            priority: meta.priority,
            priority_source: meta.priority.map(|_| n),
            paused_by: meta.paused.then_some(n),
            ancestors: Vec::new(),
            unblocks: BTreeSet::new(),
            meta,
        };
        if let Some(parent) = value.meta.parent {
            trail.push(n);
            let inherited = self.inherit(api, parent, trail)?;
            value.ancestors.push(parent);
            value.ancestors.extend(inherited.ancestors);
            ensure!(
                value.ancestors.len() < MAX_DEPTH,
                "Excessive native parent depth"
            );
            if value.priority.is_none() {
                value.priority = inherited.priority;
                value.priority_source = inherited.priority_source;
            }
            value.paused_by = inherited.paused_by.or(value.paused_by);
        }
        self.resolved.insert(n, value.clone());
        Ok(value)
    }

    /// Even a completed prerequisite is a source of truth for every consumer.
    /// A later conflicting record must invalidate the earlier observation.
    fn observe(&mut self, row: &Value, consumer: u64) -> Result<Option<u64>> {
        static URL: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^https://api\.github\.com/repos/([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+)/issues/([1-9][0-9]*)$").unwrap()
        });
        let url = text(&row["url"])?;
        let matched = URL.captures(url).context("Incomplete blocker identity")?;
        let n = matched[2].parse::<u64>()?;
        let local = (&matched[1] == REPO).then_some(n);
        self.consumers
            .entry(url.into())
            .or_default()
            .insert(consumer);
        let observed = (row["state"].clone(), row["state_reason"].clone());
        let validate = (|| -> Result<()> {
            ensure!(
                checked(row, local.is_some())? == n
                    && row["html_url"] == format!("https://github.com/{}/issues/{n}", &matched[1]),
                "Incomplete blocker identity"
            );
            ensure!(
                !self.inconsistent.contains(url)
                    && self.states.get(url).is_none_or(|s| s == &observed),
                "Blocker state or disposition changed during task selection"
            );
            if local.is_some() {
                let meta = metadata(row)?;
                ensure!(self.items.get(&n).is_none_or(|s|s["state"]==observed.0 && s["state_reason"]==observed.1),
                    "Blocker state or disposition changed during task selection");
                ensure!(
                    self.metadata.get(&n).is_none_or(|m| m == &meta),
                    "Blocker metadata changed during task selection"
                );
                self.items.entry(n).or_insert_with(|| row.clone());
                self.metadata.entry(n).or_insert(meta);
            }
            Ok(())
        })();
        if let Err(error) = validate {
            self.inconsistent.insert(url.into());
            if let Some(id) = local {
                self.fail(
                    id,
                    format!("Later dependency observation is unconfirmed. {error}"),
                );
            }
            for id in self.consumers[url].clone() {
                self.fail(
                    id,
                    format!("Unconfirmed prerequisite observation at {url}. {error}"),
                );
            }
            return Err(error);
        }
        self.states.insert(url.into(), observed);
        Ok(local)
    }

    fn dependencies(&mut self, api: &mut dyn Api, n: u64) -> Result<()> {
        let meta = self.resolved[&n].meta.clone();
        if meta.total_blocked_by == 0 {
            return Ok(());
        }
        let path = format!("{}/dependencies/blocked_by", issue_path(n));
        let rows = api.paginate(&path, ALL_PAGES)?;
        ensure!(
            rows.len() as u64 == meta.total_blocked_by,
            "Blocker list differs from its summary. Refresh task selection."
        );
        let mut seen = HashSet::new();
        let mut active = 0;
        for row in &rows {
            let known = self.observe(row, n)?;
            if let Some(id) = known {
                self.sources.entry(n).or_default().insert(id);
            }
            ensure!(seen.insert(text(&row["url"])?), "Duplicate native blocker");
            let dep = id(&row["number"])?;
            let open = row["state"] == "open";
            if open {
                active += 1;
                ensure!(
                    known.is_none() || self.open.contains(&dep),
                    "Open blocker missing from open issues. Refresh task selection."
                );
            }
            if open || row["state_reason"] != "completed" {
                self.blockers.entry(n).or_default().push(Blocker {
                    issue: dep,
                    url: text(&row["html_url"])?.to_owned(),
                    local: known.is_some(),
                    state: text(&row["state"])?.to_owned(),
                    state_reason: row["state_reason"].clone(),
                    reason: if open {
                        "open prerequisite"
                    } else {
                        "closed without completed disposition. Reconcile the required outcome."
                    },
                });
            }
        }
        ensure!(
            active == meta.open_blocked_by,
            "Open blocker count changed. Refresh task selection."
        );
        Ok(())
    }

    fn edges(&self, n: u64) -> impl Iterator<Item = u64> + '_ {
        self.blockers
            .get(&n)
            .into_iter()
            .flatten()
            .filter(|d| d.local && d.state == "open")
            .map(|d| d.issue)
    }

    fn visit(&mut self, n: u64, trail: &mut Vec<u64>, seen: &mut HashSet<u64>) {
        if let Some(index) = trail.iter().position(|&x| x == n) {
            for &member in &trail[index..] {
                self.fail(
                    member,
                    "Native dependency cycle. Inspect required outcomes.",
                );
            }
            return;
        }
        if trail.len() >= MAX_DEPTH {
            self.fail(n, "Dependency depth exceeds bounded selection");
            return;
        }
        if !seen.insert(n) {
            return;
        }
        trail.push(n);
        for dep in self.edges(n).collect::<Vec<_>>() {
            self.visit(dep, trail, seen);
        }
        trail.pop();
    }

    fn reconcile(&mut self, api: &mut dyn Api) {
        let open = self.open.clone();
        for &n in &open {
            if let Err(error) = self.inherit(api, n, &mut Vec::new()) {
                self.fail(n, error);
            }
        }
        for &n in &open {
            if !self.errors.contains_key(&n)
                && let Err(error) = self.dependencies(api, n)
            {
                self.fail(n, error);
            }
        }
        for &n in &open {
            self.visit(n, &mut Vec::new(), &mut HashSet::new());
        }

        // Invalidate dependents before any promotion, including children
        // with explicit priorities whose ancestors might now be paused.
        loop {
            let before = self.errors.len();
            for &n in &open {
                if self.errors.contains_key(&n) {
                    continue;
                }
                let uncertain: BTreeSet<_> = self.resolved[&n]
                    .ancestors
                    .iter()
                    .chain(self.sources.get(&n).into_iter().flatten())
                    .copied()
                    .filter(|x| self.errors.contains_key(x))
                    .collect();
                if !uncertain.is_empty() {
                    self.fail(
                        n,
                        format!(
                            "Selection depends on unconfirmed issue metadata for {}",
                            numbers(&uncertain)
                        ),
                    );
                }
            }
            if self.errors.len() == before {
                break;
            }
        }
    }

    fn rank(&self) -> Vec<(u64, Resolved)> {
        let mut effective: BTreeMap<_, _> = self
            .open
            .iter()
            .filter(|n| !self.errors.contains_key(*n))
            .map(|&n| (n, self.resolved[&n].clone()))
            .collect();
        for &origin in &self.open {
            let Some(value) = effective.get(&origin) else {
                continue;
            };
            if value.paused_by.is_some() {
                continue;
            }
            let Some(priority) = self.resolved[&origin].priority else {
                continue;
            };
            let mut pending = vec![origin];
            let mut seen = HashSet::from([origin]);
            while let Some(current) = pending.pop() {
                for n in self.edges(current) {
                    let Some(target) = effective.get_mut(&n) else {
                        continue;
                    };
                    if !seen.insert(n) || target.paused_by.is_some() {
                        continue;
                    }
                    // Preserve explicit owner demotions, even on prerequisites.
                    if target.meta.priority.is_some_and(|rank| rank > priority) {
                        continue;
                    }
                    if target.meta.priority.is_none()
                        && target.priority.is_none_or(|rank| rank > priority)
                    {
                        target.priority = Some(priority);
                        target.priority_source = self.resolved[&origin].priority_source;
                    }
                    if target.priority == Some(priority) {
                        target.unblocks.insert(origin);
                    }
                    pending.push(n);
                }
            }
        }
        let mut ordered: Vec<_> = effective.into_iter().collect();
        ordered.sort_by_key(|(n, value)| {
            (
                !value.meta.urgent,
                value.priority.unwrap_or(NAMES.len()),
                value.unblocks.is_empty(),
                *n,
            )
        });
        ordered
    }
}

fn numbers(values: &BTreeSet<u64>) -> String {
    values
        .iter()
        .map(|n| format!("#{n}"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[derive(Default)]
struct Group {
    total: usize,
    rows: Vec<Value>,
}
impl Group {
    fn add(&mut self, mut row: Value, reasons: Vec<String>, limit: usize) {
        self.total += 1;
        if self.rows.len() < limit {
            row["reasons"] = json!(reasons);
            self.rows.push(row);
        }
    }
}

pub fn candidates(api: &mut dyn Api, args: &Options) -> Result<Value> {
    let skipped = exclusions(args)?;
    let limit = args.limit;
    let mut output = json!({
        "schema":1,"read_started_at":now(),"authority":"Live issue labels and native relationships",
        "candidates":[],"bypassed":[],"initiatives":[],"unknown":[],"next_action":RECONCILE,
        "limits":[
            "Candidate ordering only. Read context, authorization, readiness, capabilities, claims and open PRs before work.",
            "Confirm Project state separately from status label requests. Check capability and claims directly.",
            "This is not an atomic snapshot. Recheck live priority, pause and ownership before and after claiming.",
            "An overdue claim never grants takeover. A closed completed blocker still needs the required acceptance evidence.",
        ]
    });
    let mut graph = match Graph::read(api) {
        Ok(graph) => graph,
        Err(error) => {
            output["result"] = json!("unconfirmed");
            output["complete"] = json!(false);
            output["observed_at"] = json!(now());
            output["unknown"] = json!([{"field":"open_issues","reason":error.to_string()}]);
            return Ok(output);
        }
    };
    graph.reconcile(api);
    let (mut candidates, mut bypassed, mut initiatives) =
        (Group::default(), Group::default(), Group::default());
    let mut unranked = 0;
    for (n, value) in graph.rank() {
        let item = &graph.items[&n];
        let priority_source=value.priority_source.map(|s|
            json!({"issue":s,"url":graph.items[&s]["html_url"],"updated_at":graph.items[&s]["updated_at"]}));
        let mut row = json!({
            "issue":n,"title":item["title"],"url":item["html_url"],
            "priority":value.priority.map(|p|NAMES[p]),"priority_source":priority_source,
            "urgent":value.meta.urgent,"updated_at":item["updated_at"],
            "requested_status":value.meta.requested_status,"ancestors":value.ancestors,"unblocks":value.unblocks,
            "next_context":format!("cargo xtask project context {n} --defer-closed-ci"),
        });
        let mut reasons = Vec::new();
        if let Some(paused) = value.paused_by {
            reasons.push(format!(
                "Paused by #{paused}. Urgency and child priority do not override pause."
            ));
        }
        if let Some(reason) = skipped.get(&n) {
            reasons.push(format!("Runner bypass for {reason}"));
        }
        if let Some(blockers) = graph.blockers.get(&n) {
            row["blockers"] = json!(blockers);
            reasons.push(
                "Required outcomes remain open or unconfirmed. Inspect blockers first.".into(),
            );
        }
        if !reasons.is_empty() {
            bypassed.add(row, reasons, limit);
        } else if value.priority.is_none() && !value.meta.urgent {
            unranked += 1;
        } else if value.meta.children > 0 {
            initiatives.add(
                row,
                vec![
                    "Inspect this parent's Current work for a bounded slice before claiming."
                        .into(),
                ],
                limit,
            );
        } else {
            let priority = if value.meta.urgent {
                "Explicit emergency label. Verify incident scope and authorized response."
            } else if value.meta.priority.is_some() {
                "Explicit issue priority"
            } else {
                "Inherited initiative or prerequisite priority"
            };
            let readiness = if value.unblocks.is_empty() {
                "No unresolved native prerequisite observed. Semantic readiness and ownership remain unchecked.".into()
            } else {
                format!("Unblocks {}", numbers(&value.unblocks))
            };
            candidates.add(row, vec![priority.into(), readiness], limit);
        }
    }
    let mut unknown: Vec<_> = graph
        .errors
        .iter()
        .map(|(n, reasons)| json!({"issue":n,"url":format!("{WEB}/issues/{n}"),"reasons":reasons}))
        .collect();
    for n in skipped.keys().filter(|n| !graph.open.contains(*n)) {
        unknown.push(
            json!({"issue":n,"reason":"--skip issue was absent from the observed open backlog"}),
        );
    }
    let complete = unknown.is_empty();
    output["counts"] = json!({
        "open_issues":graph.open.len(),"unranked":unranked,
        "ranked_candidates":candidates.total,"omitted_candidates":candidates.total-candidates.rows.len(),
        "bypassed":bypassed.total,"omitted_bypassed":bypassed.total-bypassed.rows.len(),
        "initiatives":initiatives.total,"omitted_initiatives":initiatives.total-initiatives.rows.len(),
    });
    output["result"] = json!(if !complete {
        "unconfirmed"
    } else if candidates.total > 0 {
        "candidates"
    } else {
        "no_candidates"
    });
    output["observed_at"] = json!(now());
    output["complete"] = json!(complete);
    output["unknown"] = Value::Array(unknown);
    output["candidates"] = Value::Array(candidates.rows);
    output["bypassed"] = Value::Array(bypassed.rows);
    output["initiatives"] = Value::Array(initiatives.rows);
    if complete {
        output["next_action"] = json!(
            "Read the leading candidate's context and verify its current scope, claims and capability needs. Otherwise reconcile a high-value blocker or pause when no authorized useful work remains."
        );
    }
    Ok(output)
}
