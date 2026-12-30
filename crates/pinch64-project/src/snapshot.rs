// SPDX-License-Identifier: GPL-3.0-or-later

//! Export only the public fields of active Pinch64 issue cards.

use crate::api::Api;
use crate::model::{API, PROJECT, id, list, now, text, timestamp};
use crate::source::Source;
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use pinch64_ci::REPO;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

const QUERY: &str = r#"
query($endCursor: String) {
  user(login: "boburning") {
    projectV2(number: 3) {
      public
      field(name: "Status") { __typename }
      items(first: 100, after: $endCursor) {
        totalCount
        pageInfo { hasNextPage endCursor }
        nodes {
          isArchived
          content {
            ... on Issue {
              number
              repository { nameWithOwner isPrivate }
            }
          }
          status: fieldValueByName(name: "Status") {
            ... on ProjectV2ItemFieldSingleSelectValue { name }
          }
          priority: fieldValueByName(name: "Priority") {
            ... on ProjectV2ItemFieldSingleSelectValue { name }
          }
          size: fieldValueByName(name: "Size") {
            ... on ProjectV2ItemFieldSingleSelectValue { name }
          }
        }
      }
    }
  }
}
"#;

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct PublicCard {
    status: Option<String>,
    priority: Option<String>,
    size: Option<String>,
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Export {
    schema: u8,
    project: String,
    read_started_at: String,
    issues: BTreeMap<u64, PublicCard>,
}

pub fn validate_export(bytes: &[u8]) -> Result<()> {
    let snapshot: Export = serde_json::from_slice(bytes).context("Invalid Project export")?;
    ensure!(
        snapshot.schema == 1
            && snapshot.project == PROJECT
            && !snapshot.issues.is_empty()
            && !snapshot.issues.contains_key(&0),
        "Incomplete Project export"
    );
    timestamp(&json!(snapshot.read_started_at))?;
    Ok(())
}

fn field(card: &Value, name: &str) -> Result<Option<String>> {
    match card.get(name).context("Missing Project card field")? {
        Value::Null => Ok(None),
        item => Ok(Some(text(&item["name"])?.to_string())),
    }
}

pub fn export(api: &mut dyn Api) -> Result<String> {
    let mut result = Export {
        schema: 1,
        project: PROJECT.into(),
        read_started_at: now(),
        issues: BTreeMap::new(),
    };
    let mut total = None;
    let mut seen = 0;
    let mut cursor = Value::Null;
    let mut cursors = HashSet::new();
    loop {
        let data = api.graphql(QUERY, json!({"endCursor":cursor}))?;
        let project = &data["user"]["projectV2"];
        ensure!(
            project["public"] == true,
            "Refusing to export a private or unavailable project"
        );
        ensure!(
            project["field"]["__typename"] == "ProjectV2SingleSelectField",
            "Missing single-select Status"
        );
        let page = &project["items"];
        let count = page["totalCount"]
            .as_u64()
            .context("Missing Project count")?;
        ensure!(
            *total.get_or_insert(count) == count,
            "Project changed during export"
        );
        let nodes = list(&page["nodes"])?;
        for card in nodes {
            seen += 1;
            let archived = card["isArchived"]
                .as_bool()
                .context("Missing archive state")?;
            let content = card
                .get("content")
                .context("Missing Project card content")?;
            // The Issue-only GraphQL fragment yields {} for other content
            // types. Missing fields on an issue would silently drop a card.
            if content.is_null() || content.as_object().is_some_and(|o| o.is_empty()) {
                continue;
            }
            let number = id(&content["number"])?;
            let repository = &content["repository"];
            let name = text(&repository["nameWithOwner"])?;
            let private = repository["isPrivate"]
                .as_bool()
                .context("Missing repository visibility")?;
            if archived || private || name != REPO {
                continue;
            }
            let record = PublicCard {
                status: field(card, "status")?,
                priority: field(card, "priority")?,
                size: field(card, "size")?,
            };
            ensure!(
                result.issues.insert(number, record).is_none(),
                "Duplicate issue across Project pages"
            );
        }
        let info = &page["pageInfo"];
        if info["hasNextPage"] == false {
            break;
        }
        cursor = info["endCursor"].clone();
        ensure!(
            info["hasNextPage"] == true
                && !nodes.is_empty()
                && seen < count
                && cursors.insert(text(&cursor)?.to_owned()),
            "Invalid Project pagination"
        );
    }
    ensure!(
        total == Some(seen) && !result.issues.is_empty(),
        "Incomplete or empty Project snapshot"
    );
    Ok(serde_json::to_string_pretty(&result)?)
}

pub fn read(api: &mut dyn Api) -> Result<Value> {
    let data = api.get(&format!("{API}/contents/project.json?ref=project-snapshot"))?;
    ensure!(
        data["encoding"] == "base64",
        "Unrecognized Project snapshot encoding"
    );
    let encoded = text(&data["content"])?
        .split_ascii_whitespace()
        .collect::<String>();
    let mut snapshot: Value = serde_json::from_slice(&STANDARD.decode(encoded)?)?;
    ensure!(
        snapshot["schema"] == 1 && snapshot["issues"].is_object() && snapshot["project"] == PROJECT,
        "Unrecognized Project snapshot"
    );
    timestamp(&snapshot["read_started_at"])?;
    snapshot["source_sha"] = json!(text(&data["sha"])?);
    Ok(snapshot)
}

pub fn observation(snapshot: &Value, source: &Source) -> Result<Value> {
    let card = &snapshot["issues"][source.number().to_string()];
    let at = timestamp(&snapshot["read_started_at"])?;
    let predates = source
        .events
        .last()
        .is_some_and(|e| timestamp(&json!(e.created_at)).is_ok_and(|event| event > at));
    Ok(json!({
        "status":card["status"],"read_started_at":snapshot["read_started_at"],"source_sha":snapshot["source_sha"],
        "predates_known_change":predates,"missing":card.is_null(),
        "limits":"Snapshot observation only. Direct board changes may be newer.",
    }))
}
