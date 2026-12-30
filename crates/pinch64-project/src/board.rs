// SPDX-License-Identifier: GPL-3.0-or-later

//! Read and verify live user Project #3 cards through the scoped GraphQL token.

use crate::api::Api;
use crate::model::{list, text, timestamp};
use crate::source::{Item, Source, known_status};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::time::Duration;
use time::OffsetDateTime;

const PROJECT: &str = r#"query($owner: String!, $number: Int!) {
  user(login: $owner) { projectV2(number: $number) {
    id
    field(name: "Status") { ... on ProjectV2SingleSelectField { id options { id name } } }
  } }
}"#;
const ITEMS: &str = r#"query($issue: ID!, $cursor: String) {
  node(id: $issue) { ... on Issue { projectItems(first: 100, after: $cursor, includeArchived: true) {
    pageInfo { hasNextPage endCursor }
    nodes { id isArchived createdAt project { id }
      fieldValueByName(name: "Status") { ... on ProjectV2ItemFieldSingleSelectValue { name } }
    }
  } } }
}"#;
const ITEM: &str = r#"query($item: ID!) { node(id: $item) { ... on ProjectV2Item {
  id isArchived createdAt project { id }
  fieldValueByName(name: "Status") { ... on ProjectV2ItemFieldSingleSelectValue { name } }
} } }"#;
const UNARCHIVE: &str = r#"mutation($project: ID!, $item: ID!) {
          unarchiveProjectV2Item(input: {projectId: $project, itemId: $item}) { item { id } }
        }"#;
const ADD: &str = r#"mutation($project: ID!, $content: ID!) {
          addProjectV2ItemById(input: {projectId: $project, contentId: $content}) { item { id } }
        }"#;
const UPDATE: &str = r#"mutation($project: ID!, $item: ID!, $field: ID!, $option: String!) {
              updateProjectV2ItemFieldValue(input: {projectId: $project, itemId: $item,
                fieldId: $field, value: {singleSelectOptionId: $option}}) { projectV2Item { id } }
            }"#;

pub struct Board {
    id: String,
    field: String,
    options: BTreeMap<String, String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Card {
    pub item: Item,
    created_at: OffsetDateTime,
}

impl Board {
    pub fn read(api: &mut dyn Api) -> Result<Self> {
        let data = api.graphql(PROJECT, json!({"owner":"boburning","number":3}))?;
        let project = &data["user"]["projectV2"];
        let field = &project["field"];
        let mut options = BTreeMap::new();
        for option in list(&field["options"])? {
            let name = text(&option["name"])?;
            let id = text(&option["id"])?;
            ensure!(
                options.insert(name.to_owned(), id.to_owned()).is_none(),
                "Ambiguous Project Status options"
            );
        }
        Ok(Self {
            id: text(&project["id"])?.to_owned(),
            field: text(&field["id"])?.to_owned(),
            options,
        })
    }

    fn card(&self, row: &Value) -> Result<Card> {
        ensure!(row["project"]["id"] == self.id, "Unexpected Project card");
        let status = match row
            .get("fieldValueByName")
            .context("Missing Project status observation")?
        {
            Value::Null => None,
            value => {
                let current = text(&value["name"])?;
                ensure!(known_status(current), "Unknown Project Status");
                Some(current.to_owned())
            }
        };
        let item = Item {
            id: text(&row["id"])?.to_owned(),
            archived: row["isArchived"]
                .as_bool()
                .context("Missing Project archive state")?,
            status,
        };
        Ok(Card {
            item,
            created_at: timestamp(&row["createdAt"])?,
        })
    }

    pub fn find(&self, api: &mut dyn Api, source: &Source) -> Result<Option<Card>> {
        let mut cursor = Value::Null;
        let mut seen = HashSet::new();
        let mut card = None;
        for _ in 0..100 {
            let data = api.graphql(
                ITEMS,
                json!({"issue":source.issue["node_id"],"cursor":cursor}),
            )?;
            let connection = &data["node"]["projectItems"];
            let nodes = list(&connection["nodes"])?;
            for row in nodes {
                if text(&row["project"]["id"])? == self.id {
                    ensure!(card.is_none(), "Issue has multiple cards in this Project");
                    card = Some(self.card(row)?);
                }
            }
            let info = &connection["pageInfo"];
            if info["hasNextPage"] == false {
                return Ok(card);
            }
            cursor = info["endCursor"].clone();
            ensure!(
                info["hasNextPage"] == true
                    && !nodes.is_empty()
                    && seen.insert(text(&cursor)?.to_owned()),
                "Incomplete Project membership pagination"
            );
        }
        anyhow::bail!("Project membership pagination exceeded its bound")
    }

    fn read_card(&self, api: &mut dyn Api, id: &str) -> Result<Card> {
        let data = api.graphql(ITEM, json!({"item":id}))?;
        let result = self.card(&data["node"])?;
        ensure!(
            result.item.id == id,
            "Project read-back returned a different card"
        );
        Ok(result)
    }

    pub fn confirm(&self, api: &mut dyn Api, card: &Card) -> Result<()> {
        ensure!(
            self.read_card(api, &card.item.id)? == *card,
            "Project card changed during this run. Inspect the pending receipt."
        );
        Ok(())
    }

    pub fn option(&self, desired: &str) -> Result<&str> {
        self.options
            .get(desired)
            .map(String::as_str)
            .context("Project has no option for the requested Status")
    }

    /// Only after recording pending intent may this change the card. A
    /// retry takes the read-only confirmation path in the controller.
    pub fn apply(
        &self,
        api: &mut dyn Api,
        source: &Source,
        previous: Option<Card>,
        restore: bool,
        desired: &str,
    ) -> Result<Card> {
        let mut card = match previous {
            Some(card) if card.item.archived && !restore => return Ok(card),
            Some(card) if card.item.archived => {
                source.refresh(api)?;
                api.graphql(UNARCHIVE, json!({"project":self.id,"item":card.item.id}))?;
                self.read_card(api, &card.item.id)?
            }
            Some(card) => card,
            None => {
                source.refresh(api)?;
                let added = api.graphql(
                    ADD,
                    json!({"project":self.id,"content":source.issue["node_id"]}),
                )?;
                let id = text(&added["addProjectV2ItemById"]["item"]["id"])?;
                ensure!(
                    id.starts_with("PVTI_"),
                    "Adding the issue returned no Project card"
                );
                self.read_card(api, id)?
            }
        };
        ensure!(
            !card.item.archived,
            "Project card restoration was not confirmed"
        );
        if card.item.status.is_none()
            && OffsetDateTime::now_utc() - card.created_at < time::Duration::minutes(5)
        {
            // A new item may still receive an asynchronous default Status.
            // Wait up to the existing one-minute budget before setting ours.
            for _ in 0..30 {
                api.wait(Duration::from_secs(2));
                card = self.read_card(api, &card.item.id)?;
                if card.item.status.is_some() {
                    break;
                }
            }
            ensure!(
                card.item.status.is_some(),
                "New card has no default Status after 60 seconds. Item-added automation may still overwrite a request."
            );
        }
        source.refresh(api)?;
        self.confirm(api, &card)?;
        ensure!(
            !card.item.archived,
            "Card was archived during reconciliation"
        );
        if card.item.status.as_deref() != Some(desired) {
            api.graphql(UPDATE,json!({"project":self.id,"item":card.item.id,"field":self.field,"option":self.option(desired)?}))?;
            card = self.read_card(api, &card.item.id)?;
        }
        ensure!(
            !card.item.archived && card.item.status.as_deref() == Some(desired),
            "The Project did not retain the requested Status. Inspect the card before retrying."
        );
        Ok(card)
    }
}
