// SPDX-License-Identifier: GPL-3.0-or-later

//! An independent reader for Fast v8 evidence. In particular do not source
//! the expected contract from the engine under test. Checkpoint replay is
//! untimed. The separate unrecorded control only supplies host timing.

use crate::input::is_sha;
use anyhow::{Result, anyhow, ensure};
use serde_json::{Value, json};

mod requests;
pub use requests::share_from_request;

const THRESHOLD: u64 = 95;

pub fn contract() -> Value {
    json!({"drawing_percent":100,"timing":{"name":"fast","version":8,"costs":{
        "burst_instruction_ticks":1,"line_fill_ticks":44,"rsp_half_ticks":3,"slice_ticks":3072,
        "idle_slice_ticks":24576
    }}})
}

pub(crate) fn count(value: &Value) -> Result<u64> {
    value
        .as_u64()
        .ok_or_else(|| anyhow!("expected an unsigned counter"))
}

pub(crate) fn check_contract(value: &Value) -> Result<()> {
    let expected = contract();
    ensure!(
        value["timing"] == expected["timing"]
            && value["drawing_percent"] == expected["drawing_percent"],
        "unexpected timing contract"
    );
    Ok(())
}

pub fn check_live(run: &Value, fields: u32) -> Result<&[Value]> {
    let report = &run["report"];
    check_contract(report)?;
    let stops = report["fields"]
        .as_array()
        .filter(|r| fields > 0 && r.len() == fields as usize)
        .ok_or_else(|| anyhow!("unexpected number of field requests"))?;
    for stop in stops {
        count(&stop["at"]["retired"])?;
        count(&stop["at"]["faults"])?;
    }
    ensure!(
        is_sha(&report["rom_sha256"])
            && report["cpu"]["gpr"]
                .as_array()
                .is_some_and(|r| r.len() == 32),
        "incomplete cartridge report"
    );
    for key in ["compiled", "interpreted"] {
        count(&report["rsp"][key])?;
    }
    Ok(stops)
}

pub fn check_receipt(identity: &Value) -> Result<()> {
    ensure!(
        identity["contract"] == contract(),
        "unexpected bus recording timing"
    );
    ensure!(
        identity["sha256"].as_array().is_some_and(
            |r| r.len() == 32 && r.iter().all(|v| v.as_u64().is_some_and(|n| n <= 255))
        ),
        "invalid recording identity"
    );
    Ok(())
}

pub fn check_replay(replay: &Value, identity: &Value) -> Result<()> {
    ensure!(
        replay["execution"] == "untimed" && replay["recording"] == *identity,
        "expected untimed replay of the same bus recording"
    );
    Ok(())
}

/// Whether the parts of a run's CPU share add up to its instructions.
pub fn partition(share: &Value, retired: u64) -> Result<bool> {
    let mut total = 0u128;
    for key in [
        "compiled",
        "stepped_inside",
        "stepped_outside",
        "interpreted",
    ] {
        total += u128::from(count(&share[key])?);
    }
    Ok(total == u128::from(retired) && count(&share["by_word"])? <= count(&share["compiled"])?)
}

fn equal_state(a: &Value, b: &Value) -> bool {
    is_sha(&a["state_digest"]) && a["state_digest"] == b["state_digest"]
}

#[derive(Debug)]
pub struct Run {
    pub status: i32,
    pub data: Value,
}

impl Run {
    fn position(&self, fields: u32) -> Result<&Value> {
        Ok(&check_live(&self.data, fields)?.last().unwrap()["at"])
    }
    fn report(&self) -> &Value {
        &self.data["report"]
    }
    fn share(&self) -> &Value {
        &self.data["share"]
    }
    fn thread_ns(&self) -> Option<u64> {
        self.data["thread_cpu_ns"].as_u64().filter(|n| *n > 0)
    }
    fn parts_add_up(&self, at: &Value) -> Result<bool> {
        let retired = count(&at["retired"])?;
        Ok(partition(self.share(), retired)? && retired > 0)
    }
}

pub struct Trial {
    pub fields: u32,
    pub plan: Value,
    pub logged: Run,
    pub compiled: Run,
    pub identity: Value,
    pub replay: Run,
}

impl Trial {
    /// Evaluate the nine conditions independently, without rounding the
    /// threshold or accepting a replay of another recording. Never consult
    /// diagnostic text as evidence of a checkpoint.
    fn conditions(&self) -> Result<Value> {
        let plain = self.logged.position(self.fields)?;
        let at = self.compiled.position(self.fields)?;
        let retired = count(&at["retired"])?;
        let compiled = count(&self.compiled.share()["compiled"])?;
        check_receipt(&self.identity)?;
        ensure!(
            self.identity.get("at").is_some(),
            "missing recording position"
        );
        let replay = &self.replay.data;
        let (matched, ran_compiled) = if self.replay.status == 0 {
            check_replay(replay, &self.identity)?;
            let built = count(&replay["compiled"])?;
            let interpreted = count(&replay["interpreted"])?;
            let executed = u128::from(built)
                + u128::from(interpreted)
                + u128::from(count(&replay["stepped"])?);
            let matched = executed == u128::from(retired)
                && count(&replay["faults"])? == count(&at["faults"])?
                && count(&self.identity["checkpoints"])? == u64::from(self.fields)
                && count(&replay["checkpoints"])? == u64::from(self.fields);
            (matched, built > interpreted)
        } else {
            (false, false)
        };
        let reference = self.logged.parts_add_up(plain)? && self.logged.share()["compiled"] == 0;
        let built = self.compiled.parts_add_up(at)?;
        Ok(json!({
            "runs_succeeded":self.logged.status==0 && self.compiled.status==0,
            "final_state_equal":equal_state(self.logged.report(),self.compiled.report()),
            "report_equal":self.logged.report()==self.compiled.report(),
            "same_instructions":self.identity["at"]==*at && plain==at,
            "every_checkpoint_matches":matched,"replay_ran_compiled":ran_compiled,
            "one_start":count(&self.identity["starts"])? == 1,
            "parts_add_up":reference && built,
            "share_reached":retired>0 && 100*u128::from(compiled)>=u128::from(THRESHOLD)*u128::from(retired),
        }))
    }

    fn comparison(&self, run: &Run) -> Result<(Value, Option<u64>, Option<f64>)> {
        let at = run.position(self.fields)?;
        let same = equal_state(run.report(), self.logged.report());
        let equal = run.report() == self.logged.report();
        let matched = run.status == 0
            && same
            && equal
            && self.logged.status == 0
            && self.compiled.status == 0
            && run.report() == self.compiled.report()
            && run.share()["compiled"] == 0
            && run.parts_add_up(at)?;
        let ratio = run
            .thread_ns()
            .zip(self.compiled.thread_ns())
            .filter(|_| matched)
            .map(|(a, b)| a as f64 / b as f64);
        Ok((
            json!({"succeeded":run.status==0,"final_state_equal":same,"report_equal":equal}),
            run.thread_ns(),
            ratio,
        ))
    }

    /// The optional control may fail, time out or return a malformed report.
    /// Keep the verdict, omit the ratio, and don't substitute logged timings.
    pub fn report(&self, control: Result<&Run, &'static str>) -> Result<Value> {
        let conditions = self.conditions()?;
        let passed = conditions.as_object().unwrap().values().all(|v| v == true);
        let (facts, ns, ratio) = control
            .and_then(|r| self.comparison(r).map_err(|_| "ValueError"))
            .unwrap_or_else(|problem| {
                (
                    json!({"succeeded":false,"final_state_equal":false,
                "report_equal":false,"problem":problem}),
                    None,
                    None,
                )
            });
        let mut share = self.compiled.share().clone();
        let at = self.compiled.position(self.fields)?;
        share
            .as_object_mut()
            .unwrap()
            .extend(at.as_object().unwrap().clone());
        let percent =
            100.0 * count(&share["compiled"])? as f64 / count(&share["retired"])?.max(1) as f64;
        Ok(json!({
            "format":"pinch64-native-trial","version":2,"passed":passed,"conditions":conditions,
            "contract":contract(),"fields":self.fields,"plan":self.plan,
            "share":share,"threshold_percent":THRESHOLD,"compiled_percent":percent,
            "recording":self.identity,"replay_status":self.replay.status,"replay_ran":self.replay.data,
            "control":facts,"interpreted_over_compiled":ratio,"thread_cpu_ns":{
                "interpreted":ns,"compiled":self.compiled.thread_ns(),"interpreted_with_log":self.logged.thread_ns()
            }
        }))
    }
}
