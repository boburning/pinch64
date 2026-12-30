// SPDX-License-Identifier: GPL-3.0-or-later

use super::{difference, rsp::VECTORS};
use anyhow::{Result, ensure};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Common {
    availability: BTreeMap<String, (bool, [bool; 6])>,
    total: Option<u64>,
    optional: BTreeMap<&'static str, BTreeMap<String, Option<Value>>>,
}

impl Common {
    pub(super) fn check(
        &mut self,
        digest: &str,
        report: &mut Value,
        evidence: &Value,
        ticks: u64,
    ) -> Result<()> {
        let issued = evidence["rsp_total_issued"].as_u64();
        let stats = &evidence["rsp_blocks"];
        let vectors = VECTORS.map(|key| stats.get(key).is_some());
        let previous = self
            .availability
            .entry(digest.into())
            .or_insert((issued.is_some(), vectors));
        ensure!(
            previous.0 == issued.is_some(),
            "rsp_blocks.issued availability changed between runs"
        );
        ensure!(
            previous.1 == vectors,
            "RSP vector counter availability changed between runs"
        );
        if let Some(issues) = issued {
            let baseline = *self.total.get_or_insert(issues);
            ensure!(
                baseline == issues,
                "total RSP issues differ between samples: baseline {baseline}; current {issues}"
            );
        }

        // Older builds can omit an observation. Compare it everywhere it
        // exists and keep explicit JSON null distinct from a missing member.
        self.optional(
            "rsp_blocks.issue_pairs",
            digest,
            stats.get("issue_pairs").cloned(),
        )?;
        if let Some(save) = report.get_mut("save").and_then(Value::as_object_mut) {
            let busy = save.remove("busy");
            ensure!(
                busy.as_ref().is_none_or(Value::is_boolean),
                "expected a boolean save.busy"
            );
            self.optional("save.busy", digest, busy)?;
        }
        let activity = report.as_object_mut().unwrap().remove("eeprom_activity");
        self.optional("eeprom_activity", digest, activity)?;
        if let Some(issues) = issued {
            // Starting cold, each group of three guest ticks clocks RSP
            // on the second and third. Paired words consume one such clock.
            let pairs = stats["issue_pairs"].as_u64().unwrap_or(0);
            ensure!(
                u128::from(issues) <= u128::from(ticks) * 2 / 3 + u128::from(pairs),
                "total RSP issues exceed the available guest clocks"
            );
        }
        Ok(())
    }

    fn optional(&mut self, name: &'static str, digest: &str, value: Option<Value>) -> Result<()> {
        let builds = self.optional.entry(name).or_default();
        if let Some(previous) = builds.get(digest) {
            let same = match (previous, &value) {
                (Some(before), Some(after)) => difference::describe(before, after).is_none(),
                _ => previous == &value,
            };
            ensure!(same, "{name} changed between runs");
        } else {
            if let Some(after) = &value
                && let Some(before) = builds.values().flatten().next()
            {
                ensure!(
                    difference::describe(before, after).is_none(),
                    "{name} differs between builds"
                );
            }
            builds.insert(digest.into(), value);
        }
        Ok(())
    }

    pub(super) fn mixed(&self) -> Vec<&'static str> {
        self.optional
            .iter()
            .filter_map(|(&name, builds)| {
                (builds.values().any(Option::is_some) && builds.values().any(Option::is_none))
                    .then_some(name)
            })
            .collect()
    }
}
