// SPDX-License-Identifier: GPL-3.0-or-later

//! Greedy RDRAM selection from completed exploration manifests. Never
//! trust a dump left behind by an earlier command.

use super::{
    Explorer, FORMAT,
    driver::{Output, Runner, resolve},
    node_folder, read_record,
    state::State,
};
use crate::{LIMIT, derive_image, digest, input::is_sha, parse_json, read_input, record::Pair};
use anyhow::{Result, anyhow, ensure};
use serde_json::{Value, json};
use std::{collections::HashSet, fs, path::PathBuf};

fn physical(pc: u32, size: usize) -> Option<usize> {
    let at = (pc & 0x1fff_ffff) as usize;
    (matches!(pc >> 29, 4 | 5) && at + 4 <= size).then_some(at)
}

/// At each step prefer the largest gain, then the earliest node.
/// Concatenate selected dumps in node order, independent of gain order.
fn choose(held: &[HashSet<Pair>], total: usize, least: u64, most: usize) -> (Vec<usize>, usize) {
    let mut picked = vec![];
    let mut covered = HashSet::new();
    for _ in 0..most {
        let winner = held
            .iter()
            .enumerate()
            .map(|(i, pairs)| (pairs.difference(&covered).count(), std::cmp::Reverse(i)))
            .max();
        let Some((gain, std::cmp::Reverse(index))) = winner else {
            break;
        };
        if (gain as u64) < least.max(1) {
            break;
        }
        picked.push(index);
        covered.extend(&held[index]);
    }
    picked.sort_unstable();
    (picked, total - covered.len())
}

fn load(request: &Explorer<'_>, image: &[u8]) -> Result<Value> {
    let path = request.work.join("manifest.json");
    let error = || anyhow!("the work directory holds no manifest of a completed run");
    ensure!(path.is_file() && !path.is_symlink(), error());
    let manifest = parse_json(&fs::read(path)?).map_err(|_| error())?;
    ensure!(manifest["format"] == FORMAT, error());
    ensure!(
        matches!(manifest["version"].as_u64(), Some(1 | 2)),
        "the completed manifest has an unsupported version"
    );
    let launch = &manifest["options"]["launch"];
    if manifest["version"] == 2 {
        let state = &manifest["start_state"];
        let render = launch
            .as_array()
            .is_some_and(|flags| flags.iter().any(|flag| flag == "--render"));
        ensure!(
            state
                .as_object()
                .is_some_and(|m| m.len() == 3 && m.contains_key("render_scale"))
                && is_sha(&state["sha256"])
                && state["request"]
                    .as_u64()
                    .is_some_and(|n| u32::try_from(n).is_ok())
                && state["render_scale"] == json!(render.then_some(1))
                && state["request"] == manifest["nodes"][0]["start"],
            "the deep-start manifest has no valid start state identity"
        );
    }
    ensure!(
        manifest["image_sha256"] == digest(image),
        "the work directory is of another image"
    );
    ensure!(
        launch == &json!(request.launch()),
        "the run had other launch options"
    );
    Ok(manifest)
}

struct Snapshot {
    folder: PathBuf,
    fields: u32,
    dump: PathBuf,
}

pub(super) fn derive(
    request: &Explorer<'_>,
    min_gain: u64,
    max_dumps: usize,
) -> Result<(Vec<u8>, Value)> {
    ensure!(
        min_gain <= 1 << 32 && (1..=64).contains(&max_dumps),
        "invalid dump options"
    );
    let data = read_input(request.image, LIMIT).map_err(|e| anyhow!("image: {e}"))?;
    let binary = resolve(request.binary)?;
    ensure!(
        !request.work.is_symlink() && request.work.is_dir(),
        "the work directory holds no manifest of a completed run"
    );
    let runner = Runner::lock(request, binary)?;
    let manifest = load(request, &data)?;
    let deep = manifest["version"] == 2;
    let size = if request.expansion_pak {
        0x80_0000
    } else {
        0x40_0000
    };
    let invalid = || anyhow!("the completed manifest has an invalid node");
    let nodes = manifest["nodes"]
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or_else(invalid)?;
    let mut pairs = HashSet::new();
    let mut snapshots = Vec::new();

    // Check every script and record first. Deep snapshots must match
    // both the exact bytes and the absolute request before any dump.
    ensure!(!request.work.join("nodes").is_symlink(), invalid());
    for (index, node) in nodes.iter().enumerate() {
        runner.check()?;
        let folder = node_folder(request.work, index);
        ensure!(
            node["id"] == index && !folder.is_symlink() && folder.is_dir(),
            invalid()
        );
        let field = |key: &str| {
            node[key]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(invalid)
        };
        let start = field("start")?;
        let end = field("end")?;
        let fields = end.checked_add(1).ok_or_else(invalid)?;
        ensure!(start < fields, invalid());
        for name in ["input.script", "retire.json", "state"] {
            let path = folder.join(name);
            ensure!(
                !path.is_symlink() && path.is_file(),
                "a kept file is missing or incomplete"
            );
        }
        let (hash, found) = read_record(&folder, deep.then_some((start, fields)))?;
        ensure!(
            node["record_sha256"] == hash,
            "a kept retire record is not the one the manifest names"
        );
        pairs.extend(
            found
                .into_iter()
                .filter(|pair| physical(pair.0, size).is_some()),
        );
        let script = read_input(&folder.join("input.script"), LIMIT)?;
        ensure!(
            node["script_sha256"] == digest(&script),
            "a kept script is not the one the manifest names"
        );
        if deep {
            ensure!(
                is_sha(&node["state_sha256"]),
                "the deep-start manifest has no kept state identity"
            );
            let hash = State::snapshot(&folder.join("state"), request.render, end)?;
            ensure!(
                node["state_sha256"] == hash,
                "a kept state is not the one the manifest names"
            );
        }
        let dump = folder.join(format!("memory-{size:x}.bin"));
        snapshots.push(Snapshot {
            folder,
            fields,
            dump,
        });
    }

    let mut held = vec![];
    let mut hashes = vec![];
    for Snapshot {
        folder,
        fields,
        dump,
    } in &snapshots
    {
        if dump.is_symlink() || dump.try_exists()? {
            fs::remove_file(dump)?;
        }
        runner.invoke(
            *fields,
            folder,
            Some(&folder.join("state")),
            Output::Dump { size, path: dump },
        )?;
        ensure!(!dump.is_symlink(), "an invalid memory dump was produced");
        let memory = read_input(dump, size)?;
        ensure!(
            memory.len() == size,
            "a memory dump in the work directory is not whole"
        );
        hashes.push(digest(&memory));
        let present = pairs
            .iter()
            .copied()
            .filter(|&(pc, word)| {
                let at = physical(pc, size).unwrap();
                memory[at..at + 4] == word.to_be_bytes()
            })
            .collect();
        held.push(present);
    }
    let (picked, lacking) = choose(&held, pairs.len(), min_gain, max_dumps);
    ensure!(!picked.is_empty(), "no dump holds retired code");
    ensure!(
        data.len() + size * picked.len() <= LIMIT,
        "the derived image is larger than the readers accept"
    );

    // Read only the selected dumps back, checking their identities.
    // A long run can produce many more dumps than fit in one image.
    let mut dumps = vec![];
    for &index in &picked {
        let memory = read_input(&snapshots[index].dump, size)?;
        ensure!(
            digest(&memory) == hashes[index],
            "a memory dump changed during selection"
        );
        dumps.push(memory);
    }
    let (whole, mut layout) = derive_image(&data, &dumps)?;
    for (part, index) in layout["parts"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip(picked)
    {
        part["node"] = index.into();
        part["fields"] = snapshots[index].fields.into();
        part["script_sha256"] = nodes[index]["script_sha256"].clone();
        part["holds_pairs"] = held[index].len().into();
    }
    layout["memory_pairs"] = pairs.len().into();
    layout["memory_pairs_in_no_part"] = lacking.into();
    if deep {
        layout["start_state"] = manifest["start_state"].clone();
    }
    Ok((whole, layout))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_counts_marginal_pairs_and_breaks_ties_by_earlier_node() {
        let set = |values: &[u32]| values.iter().map(|&v| (0x80001000, v)).collect();
        let held = [set(&[1, 2]), set(&[2, 3, 4]), set(&[4, 5]), set(&[2, 3, 4])];
        assert_eq!(choose(&held, 6, 1, 2), (vec![0, 1], 2));
        assert_eq!(choose(&held, 6, 0, 10), (vec![0, 1, 2], 1));
        assert_eq!(choose(&held, 6, 2, 4), (vec![1], 3));
        assert_eq!(choose(&held, 6, 4, 1), (vec![], 6));
    }

    #[test]
    fn only_whole_words_inside_the_two_direct_rdram_segments_count() {
        for base in [0x80000000u32, 0xa0000000] {
            assert_eq!(physical(base, 0x400000), Some(0));
            assert_eq!(physical(base + 0x3ffffc, 0x400000), Some(0x3ffffc));
            assert_eq!(physical(base + 0x3ffffd, 0x400000), None);
            assert_eq!(physical(base + 0x400000, 0x800000), Some(0x400000));
        }
        for pc in [0, 0x70000000, 0xb0000000, 0xc0001000, 0xffffffff] {
            assert_eq!(physical(pc, 0x800000), None);
        }
    }
}
