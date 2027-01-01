// SPDX-License-Identifier: GPL-3.0-or-later
//! Match two graphics tasks without touching machine or renderer state.
//!
//! Prepare each task once with [list]. Call [halfway_map] at each desired
//! fraction. The later task supplies the draw order and replacement keys.
#![cfg(feature = "rdp")]

mod align;
mod figures;
mod matrix;
#[cfg(test)]
mod tests;

use matrix::{Matrix, Point, centre, median, transform};
use std::collections::{HashMap, HashSet};

/// An ordered transfer. A point block contributes to both active matrices.
pub enum Load {
    /// Source address and split 16.16 matrix bytes, in memory order.
    Matrix(u32, [u8; 64]),
    /// Big-endian words, including both halves of each vertex.
    Points(Vec<u64>),
}

/// A repeated address can contain different transforms within one task.
pub type Key = (u32, [u8; 64]);

/// Why the whole task must use its original matrices.
#[derive(Debug, PartialEq, Eq)]
pub enum Cut {
    /// No model has point evidence.
    NoPoints,
    /// Partners account for less than half the model point words.
    LowCoverage,
    /// The median visible displacement exceeds 100/320 screen widths.
    LargeMotion,
}

/// Decision for one distinct matrix in the later task.
#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    /// No usable partner or group motion.
    Unmatched,
    /// The partner already has these bytes.
    Unchanged,
    /// Blend the two transforms directly.
    Blend([u8; 64]),
    /// Apply a fallback transform to the later pose (joint, group or translation).
    Hold([u8; 64]),
}

struct Entry {
    key: Key,
    matrix: Matrix,
    words: Vec<u64>,
    centre: Point,
}

/// First-load order with distinct point words per transform.
pub struct List(Vec<Entry>);

/// Repeated loads reactivate the original entry without changing its position.
pub fn list(loads: &[Load]) -> List {
    let mut entries = Vec::<Entry>::new();
    let mut index = HashMap::new();
    let mut active = [None::<usize>; 2];
    for load in loads {
        match load {
            Load::Matrix(address, bytes) => {
                let key = (*address, *bytes);
                let id = *index.entry(key).or_insert_with(|| {
                    entries.push(Entry {
                        key,
                        matrix: Matrix::decode(bytes),
                        words: Vec::new(),
                        centre: [0.0; 3],
                    });
                    entries.len() - 1
                });
                active[usize::from(entries[id].matrix.camera)] = Some(id);
            }
            Load::Points(words) => {
                for i in active.into_iter().flatten() {
                    entries[i].words.extend_from_slice(words);
                }
            }
        }
    }
    for entry in &mut entries {
        entry.words.sort_unstable();
        entry.words.dedup();
        entry.centre = centre(&entry.words);
    }
    List(entries)
}

struct Pair<'a> {
    old: &'a [Entry],
    new: &'a [Entry],
    partners: Vec<Option<usize>>,
    back: f64,
}

/// Return one decision per distinct later key in first-load order.
/// A cut applies to every key. Pass a fraction from zero (later) to one
/// (earlier). A held pose can follow a group even without a direct match.
///
/// The fraction specifies time. Basis normalization and pose holds can
/// change bytes even at an endpoint. Use the original task when exact
/// endpoint bytes are needed. Equally close joint parents are resolved
/// by first load order.
///
/// Alignment uses space proportional to the product of the two distinct
/// matrix counts. Callers processing untrusted tasks should bound that
/// product before matching.
pub fn halfway_map(earlier: &List, later: &List, back: f64) -> Result<Vec<(Key, Decision)>, Cut> {
    let (old, new) = (&earlier.0[..], &later.0[..]);
    // Both cases guarantee a cut. Avoid indexing all the earlier point
    // words and allocating the alignment tables for an empty draw.
    let has_model = |entry: &Entry| !entry.matrix.camera;
    if !new.iter().any(|e| has_model(e) && !e.words.is_empty()) {
        return Err(Cut::NoPoints);
    }
    if !old.iter().any(has_model) {
        return Err(Cut::LowCoverage);
    }
    let pair = Pair {
        old,
        new,
        partners: align::partners(old, new),
        back,
    };
    let chain = pair.check_scene()?;
    let known: HashSet<_> = old.iter().map(|e| e.key.1).collect();
    let poses = pair.figures(chain, &known);
    Ok(new
        .iter()
        .zip(poses)
        .enumerate()
        .map(|(i, (entry, pose))| {
            let decision = match pose {
                None => Decision::Unmatched,
                Some((_, false))
                    if pair.partners[i].is_some_and(|j| old[j].key.1 == entry.key.1) =>
                {
                    Decision::Unchanged
                }
                Some((matrix, held)) => {
                    let bytes = entry.matrix.encode(&matrix);
                    if held {
                        Decision::Hold(bytes)
                    } else {
                        Decision::Blend(bytes)
                    }
                }
            };
            (entry.key, decision)
        })
        .collect())
}

impl Pair<'_> {
    // A large share of models without their own points suggests a transform
    // chain. Applying a common displacement to each link would compound it.
    fn check_scene(&self) -> Result<bool, Cut> {
        let (mut total, mut matched, mut empty, mut models) = (0, 0, 0, 0);
        let mut distances = Vec::new();
        for (i, e) in self.new.iter().enumerate() {
            if e.matrix.camera {
                continue;
            }
            models += 1;
            if e.words.is_empty() {
                empty += 1;
                continue;
            }
            total += e.words.len();
            let Some(j) = self.partners[i] else { continue };
            matched += e.words.len();
            if let Some([x, y]) = project(self.new, i, &e.centre)
                && x.abs() < 1.2
                && y.abs() < 1.2
                && let Some([u, v]) = project(self.old, j, &e.centre)
            {
                distances.push(((x - u).powi(2) + (y - v).powi(2)).sqrt() / 2.0);
            }
        }
        debug_assert!(total > 0);
        if matched * 2 < total {
            return Err(Cut::LowCoverage);
        }
        if median(&mut distances) > 100.0 / 320.0 {
            return Err(Cut::LargeMotion);
        }
        Ok(10 * empty > 3 * models)
    }
}

fn project(entries: &[Entry], i: usize, point: &Point) -> Option<[f64; 2]> {
    let camera = &entries[..i]
        .iter()
        .rev()
        .find(|e| e.matrix.camera)?
        .matrix
        .elements;
    let p = transform(point, &entries[i].matrix.elements);
    let component =
        |c: usize| (0..3).map(|r| p[r] * camera[4 * r + c]).sum::<f64>() + camera[12 + c];
    let w = component(3);
    (w > 0.0).then(|| [component(0) / w, component(1) / w])
}
