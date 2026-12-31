// SPDX-License-Identifier: GPL-3.0-or-later

//! Private, partial evidence from a prepared Fast v6 cartridge run.
//! Reproduce the exact map and plan before trusting a separately supplied
//! live report. A fallback subset never serves as a complete retire record.

#[path = "native_span.rs"]
mod native_span;

use crate::{
    BuildOptions, CodeMap, Relocation, RetireRecord, build, derive_image, digest,
    input::{fields, is_sha},
    map::{Coverage, Match, Span},
    native::{check_contract, check_live, contract, count, partition},
    parse_json,
    record::{Pair, Row, pairs},
    share::{Credit, score},
};
use anyhow::{Result, anyhow, ensure};
use serde_json::{Value, json};
use std::borrow::Cow;

pub const FALLBACK_LIMIT: usize = 32 * 1024 * 1024;
const PATHS: [&str; 3] = ["interpreted", "stepped_inside", "stepped_outside"];
const OMISSIONS: [&str; 3] = ["unrepresentable", "unknown", "dropped"];

/// The raw fallback file and the independent stdout of the trusted live run.
pub struct Fallback {
    pub words: Vec<u8>,
    pub run: Value,
    /// RDRAM at the end of that run and earlier code that it lost, if its receipt names one.
    pub memory: Option<Vec<u8>>,
}

struct Artifacts {
    map: CodeMap,
    inputs: Value,
}

impl Artifacts {
    fn reproduce(text: &str, image: &[u8], derived: bool, cartridge: &str) -> Result<Self> {
        let map = CodeMap::parse(text.as_bytes())?;
        let (plan, stats) = map.plan(image)?;
        ensure!(
            !plan.is_empty() && stats["outside_image"] == 0,
            "cannot reproduce a bounded native plan"
        );
        let inputs = json!({"rom_sha256":cartridge,"derived_image_sha256":derived.then(||digest(image)),
            "map_sha256":digest(text.as_bytes()),"plan_sha256":digest(plan.as_bytes())});
        Ok(Self { map, inputs })
    }
}

/// Identify a guest interval using the whole sequence of field stops.
fn interval(run: &Value, cartridge: &Value) -> Result<Value> {
    let report = &run["report"];
    let requests: u32 = report["fields"]
        .as_array()
        .and_then(|stops| stops.len().try_into().ok())
        .ok_or_else(|| anyhow!("missing field requests"))?;
    let stops = check_live(run, requests)?;
    ensure!(
        report["rom_sha256"] == *cartridge && is_sha(&report["state_digest"]),
        "wrong cartridge or missing final state"
    );
    let takeover = count(&report["takeover_ticks"])?;
    let (mut ticks, mut retired, mut faults, mut events) = (takeover, 0, 0, 0u32);
    for stop in stops {
        fields(stop, &["ticks", "event_tick", "at"], "field stop")?;
        let at = &stop["at"];
        fields(at, &["retired", "faults"], "field position")?;
        let next = (
            count(&stop["ticks"])?,
            count(&at["retired"])?,
            count(&at["faults"])?,
        );
        ensure!(
            next.0 >= ticks && next.1 >= retired && next.2 >= faults,
            "field stops out of order"
        );
        (ticks, retired, faults) = next;
        if !stop["event_tick"].is_null() {
            ensure!(
                count(&stop["event_tick"])? <= ticks,
                "event after field stop"
            );
            events += 1;
        }
    }
    ensure!(report["cpu"]["time"] == ticks, "wrong final time");
    let share = &run["share"];
    fields(
        share,
        &[
            "compiled",
            "by_word",
            "interpreted",
            "stepped_inside",
            "stepped_outside",
        ],
        "CPU share",
    )?;
    ensure!(partition(share, retired)?, "inconsistent CPU share");
    Ok(
        json!({"takeover_ticks":takeover,"requests":requests,"events":events,"last":stops.last(),
        "state_digest":report["state_digest"]}),
    )
}

type Counts = [u64; 3];

fn counts(row: &[Value]) -> Result<Counts> {
    let [a, b, c] = row else {
        anyhow::bail!("expected three fallback counts");
    };
    Ok([count(a)?, count(b)?, count(c)?])
}

fn paths([a, b, c]: Counts) -> Value {
    json!({"interpreted":a,"stepped_inside":b,"stepped_outside":c})
}

struct Observation {
    runtime: String,
    words: Vec<(u32, u32, Counts)>,
    omissions: [Counts; 3],
    complete: bool,
    requests: u32,
    faults: u64,
    idle_ticks: u64,
    idle_budget: u64,
}

impl Fallback {
    /// Main memory can hold code that the cartridge only has compressed.
    /// The run's receipt alone decides whether a dump belongs to it.
    fn check_memory(&self) -> Result<()> {
        let named = self.run["fallback"].get("memory_sha256");
        ensure!(
            named.is_some() == self.memory.is_some(),
            "expected exactly the memory file that the run receipt names"
        );
        if let (Some(named), Some(memory)) = (named, &self.memory) {
            ensure!(
                *named == digest(memory),
                "memory file differs from the run receipt"
            );
        }
        Ok(())
    }

    /// Bind raw bytes to the receipt and reconcile every retirement with
    /// the independently emitted CPU share, including every omission path.
    fn observe(&self, expected: &Value) -> Result<Observation> {
        let run = &self.run;
        let receipt = &run["fallback"];
        self.check_memory()?;
        let mut keys = vec!["sha256", "inputs", "pairs", "observations_complete"];
        if self.memory.is_some() {
            keys.push("memory_sha256");
        }
        fields(receipt, &keys, "fallback receipt")?;
        ensure!(
            self.words.len() <= FALLBACK_LIMIT,
            "fallback record larger than {FALLBACK_LIMIT} bytes"
        );
        ensure!(
            receipt["sha256"] == digest(&self.words),
            "fallback file differs from the run receipt"
        );
        let data = parse_json(&self.words)?;
        let runtime = &receipt["inputs"]["runtime_sha256"];
        ensure!(is_sha(runtime), "missing runtime identity");
        let mut inputs = expected.clone();
        inputs["runtime_sha256"] = runtime.clone();
        ensure!(
            receipt["inputs"] == inputs && data["inputs"] == inputs,
            "cannot reproduce the fallback inputs"
        );
        fields(
            &data,
            &[
                "format",
                "version",
                "timing",
                "drawing_percent",
                "interval",
                "share",
                "call_targets",
                "inputs",
                "limit",
                "observations_complete",
                "words",
                "idle_ticks",
                "idle_budget",
                "unrepresentable",
                "unknown",
                "dropped",
            ],
            "fallback record",
        )?;
        let interval = interval(run, &expected["rom_sha256"])?;
        check_contract(&data)?;
        ensure!(
            data["format"] == "pinch64-native-fallback"
                && data["version"] == 1
                && data["interval"] == interval
                && data["share"] == run["share"]
                && data["call_targets"] == json!([]),
            "wrong fallback format, timing, interval, share or calls"
        );
        let duration = count(&interval["last"]["ticks"])? - count(&interval["takeover_ticks"])?;
        let idle_budget = count(&data["idle_budget"])?;
        let idle_ticks = count(&data["idle_ticks"])?;
        ensure!(
            idle_budget <= idle_ticks && idle_ticks <= duration,
            "inconsistent idle time"
        );
        let limit = count(&data["limit"])?;
        ensure!(
            (1..=262_144).contains(&limit)
                && data["words"]
                    .as_array()
                    .is_some_and(|v| v.len() <= limit as usize),
            "inconsistent fallback pair limit"
        );
        let mut totals = [0u128; 3];
        let words = pairs(&data["words"], 5, "fallback words", |pc, word, row| {
            let c = counts(row)?;
            ensure!(c != [0; 3], "a fallback word has no retirements");
            for i in 0..3 {
                totals[i] += u128::from(c[i]);
            }
            Ok((pc, word, c))
        })?;
        let mut omissions = [[0; 3]; 3];
        for (slot, name) in omissions.iter_mut().zip(OMISSIONS) {
            let row = data[name]
                .as_array()
                .ok_or_else(|| anyhow!("expected three fallback counts"))?;
            *slot = counts(row)?;
            for i in 0..3 {
                totals[i] += u128::from(slot[i]);
            }
        }
        ensure!(
            omissions[2] == [0; 3] || words.len() == limit as usize,
            "dropped retirements below the pair limit"
        );
        let complete = omissions == [[0; 3]; 3];
        for (total, name) in totals.into_iter().zip(PATHS) {
            ensure!(
                total == u128::from(count(&run["share"][name])?),
                "fallback counts do not reconcile with the run"
            );
        }
        ensure!(
            receipt["pairs"] == words.len()
                && receipt["observations_complete"] == complete
                && data["observations_complete"] == complete,
            "fallback counts do not reconcile with the run"
        );
        Ok(Observation {
            runtime: runtime.as_str().unwrap().to_owned(),
            words,
            omissions,
            complete,
            idle_ticks,
            idle_budget,
            requests: count(&interval["requests"])? as u32,
            faults: count(&interval["last"]["at"]["faults"])?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Group {
    Mapped,
    Unbuilt(&'static str),
    Unresolved,
    Unmapped,
    Variant,
}

/// Check membership across all overlays. An unbuildable function might
/// still match the bytes. A fully masked data word proves no new variant.
fn membership(pc: u32, word: u32, active: &[Span], map: &CodeMap, image: &[u8]) -> Group {
    use Group::*;
    let mut result = if active.is_empty() { Unmapped } else { Variant };
    for span in active {
        let section = &map.sections()[span.section];
        if section.delta().is_none_or(|delta| {
            i64::from(span.start) + delta < 0 || span.end as i64 + delta > image.len() as i64
        }) || section.relocations.get(&pc) == Some(&Relocation::Data)
        {
            if !matches!(result, Unbuilt(_)) {
                result = Unresolved;
            }
        } else if matches!(
            section.holds(pc, word, image),
            Some(Match::Exact | Match::Masked)
        ) {
            match native_span::fetch(span.start, span.end) {
                Ok(_) => return Mapped,
                Err(reason) => result = Unbuilt(reason),
            }
        }
    }
    result
}

impl Observation {
    fn select(
        &self,
        map: &CodeMap,
        image: &[u8],
        cartridge: &str,
    ) -> Result<(Option<RetireRecord>, Value)> {
        fn add(counts: &mut Counts, row: Counts) {
            for (total, n) in counts.iter_mut().zip(row) {
                *total += n;
            }
        }
        let [
            mut mapped,
            mut unbuilt,
            mut unresolved,
            mut unmapped,
            mut variant,
        ] = [[0; 3]; 5];
        let mut reasons = std::collections::BTreeMap::new();
        let mut coverage = Coverage::new(map);
        let mut selected = Vec::new();
        for &(pc, word, row) in &self.words {
            let group = membership(pc, word, coverage.at(pc), map, image);
            let totals = match group {
                Group::Mapped => &mut mapped,
                Group::Unbuilt(reason) => {
                    add(reasons.entry(reason).or_default(), row);
                    &mut unbuilt
                }
                Group::Unresolved => &mut unresolved,
                Group::Unmapped => &mut unmapped,
                Group::Variant => &mut variant,
            };
            add(totals, row);
            if matches!(group, Group::Unmapped | Group::Variant) {
                // The reconciled total retirement count bounds all subtotals.
                selected.push((pc, word, row.iter().sum::<u64>()));
            }
        }
        let partial = !self.complete || unresolved != [0; 3];
        ensure!(
            !partial || !selected.is_empty(),
            "incomplete fallback with no eligible observations"
        );
        let mut grouped = json!({"mapped_built":paths(mapped),
            "mapped_unbuilt":paths(unbuilt),
            "unresolved":paths(unresolved),
            "unmapped":paths(unmapped),"new_variant":paths(variant)});
        for (name, row) in OMISSIONS.into_iter().zip(self.omissions) {
            grouped[name] = paths(row);
        }
        let reasons: std::collections::BTreeMap<_, _> = reasons
            .into_iter()
            .map(|(reason, counts)| (reason, paths(counts)))
            .collect();
        let report = json!({"mapped_unbuilt_by_reason":reasons,"partial":partial,"pairs":self.words.len(),"selected_pairs":selected.len(),
            "paths":grouped,"idle_ticks":self.idle_ticks,"idle_budget":self.idle_budget,"faults":self.faults});
        // Only the builder sees this subset. No proof of a call or idle work.
        let subset = (!selected.is_empty()).then(|| RetireRecord {
            cartridge: cartridge.to_owned(),
            from_request: 0,
            requests: self.requests,
            idle_skipped: 0,
            retired: selected.iter().map(|r| r.2).sum(),
            instructions: selected,
            targets: vec![],
            idle: Some(vec![]),
        });
        Ok((subset, report))
    }
}

#[derive(Default, serde::Serialize)]
struct Credited {
    exact: u64,
    masked: u64,
}

impl Credited {
    fn add(&mut self, credit: Credit, n: u64) {
        match credit {
            Credit::Exact => self.exact += n,
            Credit::Masked => self.masked += n,
            _ => {}
        }
    }
}

fn change(
    rows: &[Row],
    targets: &[Pair],
    before: &CodeMap,
    after: &CodeMap,
    image: &[u8],
) -> Value {
    let old = score(rows, targets, before, image).reasons;
    let new = score(rows, targets, after, image).reasons;
    let [mut before, mut after, mut gained, mut lost] =
        std::array::from_fn(|_| Credited::default());
    for ((&(_, _, n), a), b) in rows.iter().zip(old).zip(new) {
        before.add(a, n);
        after.add(b, n);
        if a != b {
            lost.add(a, n);
            gained.add(b, n);
        }
    }
    json!({"retired":rows.iter().map(|r|r.2).sum::<u64>(),"before":before,"after":after,
        "gained":gained,"lost":lost})
}

/// Replay an ordered sequence one file at a time. A fixed whole-route
/// holdout contributes only to the final comparison, never to placement.
/// A run's memory file joins the end of the image for its own step and all
/// later ones, so every offset in the earlier maps stays valid.
pub fn rebuild(
    mut records: Vec<RetireRecord>,
    image: &[u8],
    mut options: BuildOptions,
    inputs: impl IntoIterator<Item = Result<Fallback>>,
    holdout: Option<&RetireRecord>,
) -> Result<(String, Value)> {
    // Every input is scored individually in the before/after comparison,
    // unlike a plain build where only the combined record is scored.
    for record in records.iter().chain(holdout) {
        record.require_retirements()?;
    }
    let original = records.len();
    let mut image = Cow::Borrowed(image);
    let (mut text, mut summary) = build(&records, &image, options)?;
    let cartridge = records[0].cartridge.clone();
    ensure!(
        holdout.is_none_or(|r| r.cartridge == cartridge),
        "the holdout names another cartridge"
    );
    let initial = Artifacts::reproduce(&text, &image, options.derived_image, &cartridge)?;
    let mut latest = None;
    let mut steps = Vec::new();
    let mut runtime = None;
    for input in inputs {
        let before = latest.as_ref().unwrap_or(&initial);
        let input = input?;
        let observation = input.observe(&before.inputs)?;
        ensure!(
            runtime.as_ref().is_none_or(|r| r == &observation.runtime),
            "fallback records from different runtimes"
        );
        runtime = Some(observation.runtime.clone());
        let (selected, mut step) = observation.select(&before.map, &image, &cartridge)?;
        let grown = input.memory.is_some();
        if let Some(memory) = input.memory {
            image = Cow::Owned(derive_image(&image, &[memory])?.0);
            options.derived_image = true;
        }
        let next = if grown || selected.is_some() {
            records.extend(selected);
            (text, summary) = build(&records, &image, options)?;
            Some(Artifacts::reproduce(
                &text,
                &image,
                options.derived_image,
                &cartridge,
            )?)
        } else {
            None
        };
        let observed: Vec<_> = observation
            .words
            .iter()
            .map(|&(pc, w, c)| (pc, w, c.iter().sum()))
            .collect();
        step["observed"] = change(
            &observed,
            &[],
            &before.map,
            &next.as_ref().unwrap_or(before).map,
            &image,
        );
        steps.push(step);
        if next.is_some() {
            latest = next;
        }
    }
    ensure!(!steps.is_empty(), "no fallback observations");
    let after = &latest.as_ref().unwrap_or(&initial).map;
    let compare =
        |r: &RetireRecord| change(&r.instructions, &r.targets, &initial.map, after, &image);
    summary["fallback"] = json!({"contract":contract(),"steps":steps,"retire_record_timing":"unspecified",
        "original":records[..original].iter().map(compare).collect::<Vec<_>>(),"holdout":holdout.map(compare)});
    Ok((text, summary))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: u32 = 0x8000_1000;

    fn section(pc: u32, rom: u32, size: u32, kind: Option<Relocation>) -> String {
        let reloc = kind
            .map(|kind| {
                format!(
                    "relocs = [{{type='{}',vram={pc},target_vram=0}}]",
                    kind.name()
                )
            })
            .unwrap_or_default();
        format!(
            "[[section]]\nname='s'\nvram={pc}\nrom={rom}\nsize={size}\n{reloc}\nfunctions=[{{name='f',vram={pc},size={size}}}]\n"
        )
    }

    #[test]
    fn overlays_and_native_build_boundaries() {
        use Group::*;
        let hi = 0x3c08_1234u32;
        let other = 0x3c09_1234u32;
        let image = [hi.to_be_bytes(), other.to_be_bytes()].concat();
        let check = |pc, size, word, kind, overlay| {
            let mut text = section(pc, 0, size, kind);
            if overlay {
                text += &section(pc, 4, 4, None);
            }
            let map = CodeMap::parse(text.as_bytes()).unwrap();
            membership(pc, word, Coverage::new(&map).at(pc), &map, &image)
        };
        for (word, kind, overlay, want) in [
            (other, None, false, Variant),
            (other, None, true, Mapped),
            (hi + 1, Some(Relocation::Hi16), false, Mapped),
            (other, Some(Relocation::Hi16), false, Variant),
            (hi + 1, Some(Relocation::Jump), false, Variant),
            (hi, Some(Relocation::Data), false, Unresolved),
            (other, Some(Relocation::Data), true, Mapped),
        ] {
            assert_eq!(check(BASE, 4, word, kind, overlay), want);
        }
        for (pc, size, want) in [
            (BASE, 12, Unresolved),
            (0x9fff_fffc, 4, Mapped),
            (0x9fff_fffc, 8, Unbuilt("segment_crossing")),
            (0xa000_0000, 4, Mapped),
            (0xa400_0040, 4, Unbuilt("kseg1_outside_rdram")),
            (0xbfff_fffc, 8, Unbuilt("segment_crossing")),
            (0x1000, 4, Mapped),
            (0xc000_0000, 4, Mapped),
            (0x7fff_fff8, 4, Mapped),
            (0x7fff_fffc, 4, Unbuilt("kuseg_end")),
        ] {
            assert_eq!(check(pc, size, hi, None, false), want);
        }
        let map = CodeMap::parse(section(BASE, 0, 4, Some(Relocation::Data)).as_bytes()).unwrap();
        let mut observed = Observation {
            runtime: "f".repeat(64),
            words: vec![(BASE, hi, [2, 5, 0])],
            omissions: [[2, 0, 0], [1, 0, 0], [0, 0, 0]],
            complete: false,
            requests: 2,
            faults: 1,
            idle_ticks: 302,
            idle_budget: 10,
        };
        assert!(observed.select(&map, &image, "").is_err());
        observed.words.push((BASE + 4, other, [2, 0, 0]));
        let (_, step) = observed.select(&map, &image, "").unwrap();
        assert_eq!(step["partial"], true);
        assert_eq!(step["paths"]["unknown"]["interpreted"], 1);
        assert_eq!(step["paths"]["unrepresentable"]["interpreted"], 2);
        assert_eq!(step["paths"]["unresolved"]["stepped_inside"], 5);
    }

    #[test]
    fn gains_and_losses_compare_the_same_pair_and_respect_interior_calls() {
        let (a, b) = (0x3c08_1234u32, 0x3c08_5678u32);
        let image = [a, 8, b, 8]
            .into_iter()
            .flat_map(u32::to_be_bytes)
            .collect::<Vec<_>>();
        let rows = [(BASE, a, 7), (BASE, b, 7), (BASE + 4, 8, 9)];
        let first = CodeMap::parse(section(BASE, 0, 8, None).as_bytes()).unwrap();
        let second =
            CodeMap::parse(section(BASE, 8, 8, Some(Relocation::Hi16)).as_bytes()).unwrap();
        let score = change(&rows, &[], &first, &second, &image);
        assert_eq!(score["before"], json!({"exact":16,"masked":0}));
        assert_eq!(score["after"], json!({"exact":16,"masked":7}));
        assert_eq!(score["lost"], json!({"exact":7,"masked":0}));
        assert_eq!(score["gained"], json!({"exact":7,"masked":7}));
        assert_eq!(
            change(&rows, &[(BASE + 4, 8)], &first, &second, &image)["after"],
            json!({"exact":0,"masked":0})
        );
    }
}
