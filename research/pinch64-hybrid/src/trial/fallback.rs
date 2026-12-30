// SPDX-License-Identifier: GPL-3.0-or-later

//! Private input for map development. Report what retired, leaving the
//! map reader to check the recipe and decide what can extend a map.

use super::memory::EarlierCode;
use super::{Error, Fallback, compile, hex};
use pinch64_host::{check_output_paths, create_owned_state, sha256_hex};
use pinch64_hybrid_machine::{
    CartridgeCpu, CpuShare, FallbackCounts, FallbackRecord, MAX_FALLBACK_PAIRS, snapshot_schema,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

// The map reader accepts files up to 64 MiB. A row has two u32s and
// three u64s in decimal, four commas, brackets and a separator. Even
// at 87 bytes per pair, 262144 rows leave ample space for the header.
const INPUT_LIMIT: usize = 64 * 1024 * 1024;
const RECORD_LIMIT: usize = 32 * 1024 * 1024;

fn read(path: &Path) -> Result<Vec<u8>, Error> {
    let metadata = path.metadata()?;
    if !metadata.is_file() || metadata.len() > INPUT_LIMIT as u64 {
        return Err("expected a regular fallback input up to 64 MiB".into());
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    File::open(path)?
        .take(INPUT_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() > INPUT_LIMIT {
        return Err("empty or oversized fallback input".into());
    }
    Ok(bytes)
}

fn map_digest(path: &Path) -> Result<String, Error> {
    let bytes = read(path)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| "invalid fallback map text")?;
    if text.trim().is_empty() {
        return Err("empty fallback map".into());
    }
    Ok(sha256_hex(&bytes))
}

pub(super) struct Capture<'a> {
    path: &'a Path,
    memory: Option<(&'a Path, EarlierCode)>,
    inputs: Value,
    limit: usize,
}

#[derive(Serialize)]
struct Record<'a> {
    format: &'static str,
    version: u8,
    inputs: &'a Value,
    timing: &'a Value,
    drawing_percent: &'a Value,
    interval: Value,
    share: CpuShare,
    idle_ticks: u64,
    idle_budget: u64,
    limit: usize,
    observations_complete: bool,
    unrepresentable: [u64; 3],
    unknown: [u64; 3],
    dropped: [u64; 3],
    words: Vec<[u64; 5]>,
    // Crossing unobserved code does not establish a call.
    call_targets: [[u32; 2]; 0],
}

fn counts(c: FallbackCounts) -> [u64; 3] {
    [c.interpreted, c.stepped_inside, c.stepped_outside]
}

impl<'a> Capture<'a> {
    pub(super) fn start(
        cpu: &mut CartridgeCpu,
        path: &'a Path,
        options: &'a Fallback,
        plan: &Path,
        bus: Option<&Path>,
        rom: [u8; 32],
    ) -> Result<Self, Error> {
        let limit = options
            .fallback_limit
            .map_or(MAX_FALLBACK_PAIRS, |n| n.get() as usize);
        if limit > MAX_FALLBACK_PAIRS {
            return Err("fallback pair limit too large".into());
        }
        // Fail early on existing names, including dangling symlinks.
        // Publication still has to refuse a new file racing this check.
        let memory = options.fallback_memory.as_deref();
        let mut outputs = vec![("fallback", path)];
        outputs.extend(memory.map(|path| ("memory", path)));
        for &(_, path) in &outputs {
            if !matches!(fs::symlink_metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
                || path
                    .parent()
                    .is_none_or(|p| !p.as_os_str().is_empty() && !p.is_dir())
            {
                return Err("expected new fallback files in an existing directory".into());
            }
        }
        outputs.extend(bus.map(|dir| ("bus", dir)));
        check_output_paths(&[], &outputs)
            .map_err(|_| "expected separate bus, fallback and memory outputs")?;
        let map = map_digest(
            options
                .fallback_map
                .as_deref()
                .ok_or("missing fallback map")?,
        )?;
        let derived = match options.derived_image.as_deref() {
            Some(path) => Some(sha256_hex(&read(path)?)),
            None => None,
        };
        // Hash and compile the very same plan bytes. Neither the map nor
        // the derived image can direct execution or supply prepared code.
        let plan = read(plan)?;
        let inputs = json!({
            "rom_sha256": hex(rom),
            "runtime_sha256": hex(snapshot_schema()),
            "map_sha256": map,
            "plan_sha256": sha256_hex(&plan),
            "derived_image_sha256": derived,
        });
        let text = std::str::from_utf8(&plan).map_err(|_| "invalid fallback plan text")?;
        let code = compile::Prepared::compile(text).map_err(|_| "cannot prepare fallback plan")?;
        if !cpu.start_fallback_record(Arc::new(code), limit) {
            return Err("cannot arm the fallback record".into());
        }
        Ok(Self {
            path,
            memory: memory.map(|path| (path, EarlierCode::default())),
            inputs,
            limit,
        })
    }

    /// Call after each slice of a request, before new code can hide old code.
    pub(super) fn observe(&mut self, cpu: &mut CartridgeCpu) {
        if let Some((_, code)) = &mut self.memory {
            let new = cpu.take_new_fallback_pairs();
            if let (false, Some(rdram)) = (new.is_empty(), cpu.observe_rdram()) {
                code.observe(rdram, &new);
            }
        }
    }

    pub(super) fn write(
        self,
        record: FallbackRecord,
        rdram: Option<&[u8]>,
        report: &Value,
        share: CpuShare,
    ) -> Result<Value, Error> {
        let fields = report["fields"]
            .as_array()
            .ok_or("missing field requests")?;
        let last = fields.last().ok_or("empty fallback run")?;
        let complete = [record.dropped, record.unknown, record.unrepresentable]
            .iter()
            .all(|row| *row == FallbackCounts::default());
        let file = Record {
            format: "pinch64-native-fallback",
            version: 1,
            inputs: &self.inputs,
            timing: &report["timing"],
            drawing_percent: &report["drawing_percent"],
            interval: json!({
                "takeover_ticks": report["takeover_ticks"],
                "requests": fields.len(),
                "events": fields.iter().filter(|f| !f["event_tick"].is_null()).count(),
                "last": last,
                "state_digest": report["state_digest"],
            }),
            share,
            idle_ticks: record.idle_ticks,
            idle_budget: record.idle_budget,
            limit: self.limit,
            observations_complete: complete,
            unrepresentable: counts(record.unrepresentable),
            unknown: counts(record.unknown),
            dropped: counts(record.dropped),
            words: record
                .words
                .into_iter()
                .map(|((pc, word), c)| {
                    let [burst, inside, outside] = counts(c);
                    [u64::from(pc), u64::from(word), burst, inside, outside]
                })
                .collect(),
            call_targets: [],
        };
        let bytes = serde_json::to_vec(&file)?;
        if bytes.len() > RECORD_LIMIT {
            return Err("fallback record too large".into());
        }
        // Refuse before the first file appears.
        let memory = match self.memory {
            Some((path, code)) => {
                let rdram = rdram.ok_or("cannot read all of RDRAM")?;
                Some((path, code.finish(rdram)))
            }
            None => None,
        };
        create_owned_state(self.path, &bytes).map_err(|_| "cannot publish fallback file")?;
        // Keep the receipt with the separate trusted run. No instruction
        // bytes or addresses in this addition to the command's output.
        let mut receipt = json!({
            "sha256": sha256_hex(&bytes),
            "inputs": self.inputs,
            "pairs": file.words.len(),
            "observations_complete": complete,
        });
        if let Some((path, memory)) = memory {
            create_owned_state(path, &memory).map_err(|_| "cannot publish fallback memory")?;
            receipt["memory_sha256"] = json!(sha256_hex(&memory));
        }
        Ok(receipt)
    }
}
