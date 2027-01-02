// SPDX-License-Identifier: GPL-3.0-or-later
//! Resolve unstable turns and missing partners within each camera span.
use super::matrix::{Elements, blend, inverse, median, multiply, shift, transform};
use super::{HashSet, Pair, Point};

type Pose = Option<(Elements, bool)>;
type Motion = (Elements, Elements);

fn squared(v: &Point) -> f64 {
    v.iter().map(|x| x * x).sum()
}

fn distance(a: &Point, b: &Point) -> f64 {
    squared(&std::array::from_fn(|i| a[i] - b[i])).sqrt()
}

fn translate(mut m: Elements, offset: Point, back: f64) -> Elements {
    for i in 0..3 {
        m[12 + i] += offset[i] * back;
    }
    m
}

struct Parts {
    positions: Vec<Point>,
    flat: Vec<bool>,
    turned: Vec<bool>,
}

impl Parts {
    fn distance(&self, i: usize, j: usize) -> f64 {
        distance(&self.positions[i], &self.positions[j])
    }

    fn counts(&self, group: &[usize]) -> (usize, usize) {
        let turned = group.iter().filter(|&&i| self.turned[i]).count();
        let solid = group.iter().filter(|&&i| !self.flat[i]).count();
        (turned, solid)
    }

    // Connected components with a radius derived from the nearest distinct
    // neighbour. Preserve traversal order for subsequent equal-distance ties.
    fn groups(&self, mut left: Vec<usize>) -> Vec<Vec<usize>> {
        let mut distances: Vec<_> = left
            .iter()
            .filter_map(|&i| {
                left.iter()
                    .map(|&j| self.distance(i, j))
                    .filter(|&d| d > 0.0)
                    .min_by(f64::total_cmp)
            })
            .collect();
        let reach = 3.0 * median(&mut distances);
        let mut groups = Vec::new();
        while let Some(seed) = left.pop() {
            let mut group = vec![seed];
            let mut cursor = 0;
            while cursor < group.len() {
                let mut i = 0;
                while i < left.len() {
                    if self.distance(group[cursor], left[i]) <= reach {
                        group.push(left.swap_remove(i));
                    } else {
                        i += 1;
                    }
                }
                cursor += 1;
            }
            if let Some((a, b)) = self.split(&group) {
                groups.push(a);
                groups.push(b);
            } else {
                groups.push(group);
            }
        }
        groups
    }

    // Two nearby figures can share a component. Smooth the turn labels
    // over seven neighbours, then check the proposed split against the
    // original labels so a few isolated turns cannot move an entire figure.
    fn split(&self, group: &[usize]) -> Option<(Vec<usize>, Vec<usize>)> {
        let (turned, solid) = self.counts(group);
        if turned < 6 || 2 * turned >= solid {
            return None;
        }
        let neighbours: Vec<_> = group
            .iter()
            .map(|&i| {
                let mut indices = group.to_vec();
                indices.sort_by(|&a, &b| self.distance(i, a).total_cmp(&self.distance(i, b)));
                indices.truncate(7);
                indices
            })
            .collect();
        let mut labels = self.turned.clone();
        for _ in 0..4 {
            let mut next = labels.clone();
            for (&i, near) in group.iter().zip(&neighbours) {
                next[i] = 2 * near.iter().filter(|&&j| labels[j]).count() > near.len();
            }
            labels = next;
        }
        let (a, b): (Vec<_>, Vec<_>) = group.iter().copied().partition(|&i| labels[i]);
        let (turned, solid) = self.counts(&a);
        (a.len() >= 8 && 4 * turned >= 3 * solid).then_some((a, b))
    }
}

impl Pair<'_> {
    pub(super) fn figures(&self, chain: bool, known: &HashSet<[u8; 64]>) -> Vec<Pose> {
        let mut poses: Vec<_> = self
            .new
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let old = &self.old[self.partners[i]?].matrix;
                if chain && !e.matrix.camera && old.turned(&e.matrix) {
                    let shift =
                        std::array::from_fn(|j| old.elements[12 + j] - e.matrix.elements[12 + j]);
                    Some((translate(e.matrix.elements, shift, self.back), true))
                } else {
                    Some((blend(old, &e.matrix, self.back), false))
                }
            })
            .collect();
        if chain {
            return poses;
        }
        let flat: Vec<_> = self.new.iter().map(|e| e.matrix.flat()).collect();
        let parts = Parts {
            positions: self
                .new
                .iter()
                .map(|e| transform(&e.centre, &e.matrix.elements))
                .collect(),
            turned: self
                .new
                .iter()
                .enumerate()
                .map(|(i, e)| {
                    !flat[i]
                        && self.partners[i].is_some_and(|a| self.old[a].matrix.turned(&e.matrix))
                })
                .collect(),
            flat,
        };
        let mut start = 0;
        while start < self.new.len() {
            let end = (start + 1..self.new.len())
                .find(|&i| self.new[i].matrix.camera)
                .unwrap_or(self.new.len());
            let span = start..end;
            let changed = span
                .clone()
                .filter(|&i| !self.new[i].matrix.camera && !known.contains(&self.new[i].key.1))
                .collect();
            let camera = std::cell::OnceCell::new();
            for group in parts.groups(changed) {
                self.resolve(&parts, &group, &mut poses, || {
                    *camera.get_or_init(|| self.view(span.clone()))
                });
            }
            start = end;
        }
        poses
    }

    fn resolve(
        &self,
        parts: &Parts,
        group: &[usize],
        poses: &mut [Pose],
        camera: impl Fn() -> Option<Motion>,
    ) {
        let (turned, solid) = parts.counts(group);
        if solid > 0 && 2 * turned >= solid {
            let motion = self.carry(group, camera());
            for &i in group {
                let m = &self.new[i].matrix;
                if m.usable() {
                    poses[i] = Some((multiply(&m.elements, &motion), true));
                }
            }
            return;
        }
        let good: Vec<_> = group
            .iter()
            .copied()
            .filter(|&i| self.partners[i].is_some() && !parts.turned[i])
            .collect();
        if good.len() == group.len() {
            return;
        }
        let settled = self.attach(parts, group, &good, poses);
        let fallback = std::cell::OnceCell::new();
        for &i in group {
            let e = &self.new[i];
            let m = &e.matrix.elements;
            if settled[i] || !e.matrix.usable() {
                continue;
            }
            let own = self.partners[i].map(|a| shift(&e.centre, m, &self.old[a].matrix.elements));
            // Adjacent partners corroborate the position even if the pose
            // changed too far to blend safely.
            if let (Some(a), Some(offset)) = (self.partners[i], own)
                && ((i > 0 && a > 0 && self.partners[i - 1] == Some(a - 1))
                    || self.partners.get(i + 1) == Some(&Some(a + 1)))
            {
                poses[i] = Some((translate(*m, offset, self.back), true));
                continue;
            }
            let nearest = good
                .iter()
                .copied()
                .filter(|&j| parts.flat[j] == parts.flat[i])
                .min_by(|&a, &b| parts.distance(i, a).total_cmp(&parts.distance(i, b)));
            let motion = nearest
                .and_then(|j| self.motion(j, poses))
                .unwrap_or_else(|| *fallback.get_or_init(|| self.carry(&good, camera())));
            let led = multiply(m, &motion);
            let held = if let Some(offset) = own
                && squared(&offset.map(|x| x * self.back)) <= squared(&shift(&e.centre, m, &led))
            {
                translate(*m, offset, self.back)
            } else {
                led
            };
            poses[i] = Some((held, true));
        }
    }

    fn motion(&self, i: usize, poses: &[Pose]) -> Option<Elements> {
        Some(multiply(
            &inverse(&self.new[i].matrix.elements)?,
            &poses[i]?.0,
        ))
    }

    // Advance one joint layer at a time. A child keeps its origin in its
    // parent's local coordinates. Use load order to break distance ties.
    fn attach(
        &self,
        parts: &Parts,
        group: &[usize],
        good: &[usize],
        poses: &mut [Pose],
    ) -> Vec<bool> {
        let mut settled = vec![false; self.new.len()];
        for &i in good {
            settled[i] = true;
        }
        loop {
            let mut layer = Vec::new();
            for &i in group {
                let Some(a) = self.partners[i] else { continue };
                if settled[i] || parts.flat[i] {
                    continue;
                }
                let parent = group
                    .iter()
                    .copied()
                    .filter(|&j| settled[j] && !parts.flat[j] && self.joint_fits(i, a, j))
                    .min_by(|&x, &y| {
                        parts
                            .distance(i, x)
                            .total_cmp(&parts.distance(i, y))
                            .then(x.cmp(&y))
                    });
                if let Some(j) = parent {
                    layer.push((i, j));
                }
            }
            if layer.is_empty() {
                return settled;
            }
            for (i, j) in layer {
                let motion = self
                    .motion(j, poses)
                    .expect("joint parent is invertible and settled");
                poses[i] = Some((multiply(&self.new[i].matrix.elements, &motion), true));
                settled[i] = true;
            }
        }
    }

    fn joint_fits(&self, i: usize, a: usize, j: usize) -> bool {
        let Some(b) = self.partners[j] else {
            return false;
        };
        let (Some(now), Some(old)) = (
            inverse(&self.new[j].matrix.elements),
            inverse(&self.old[b].matrix.elements),
        ) else {
            return false;
        };
        let origin = |m: &Elements| [m[12], m[13], m[14]];
        let x = origin(&multiply(&self.new[i].matrix.elements, &now));
        let y = origin(&multiply(&self.old[a].matrix.elements, &old));
        distance(&x, &y) <= 0.05 * squared(&x).sqrt() + 1e-3
    }

    // Each of the sixteen largest models proposes a camera motion. Weight
    // agreement by unique words and retain the first equally supported fit.
    fn view(&self, span: std::ops::Range<usize>) -> Option<Motion> {
        let mut models: Vec<_> = span
            .filter_map(|i| {
                let e = &self.new[i];
                if e.matrix.camera || e.words.is_empty() {
                    return None;
                }
                Some((
                    &self.old[self.partners[i]?].matrix,
                    &e.matrix,
                    e.words.len(),
                ))
            })
            .collect();
        let total: usize = models.iter().map(|m| m.2).sum();
        models.sort_by_key(|m| std::cmp::Reverse(m.2));
        let mut best = None;
        for &(old, new, _) in models.iter().take(16) {
            let Some(inv) = inverse(&new.elements) else {
                continue;
            };
            let full = multiply(&inv, &old.elements);
            let support: usize = models
                .iter()
                .filter(|(x, y, _)| agrees(&multiply(&y.elements, &full), &x.elements))
                .map(|m| m.2)
                .sum();
            if best.as_ref().is_none_or(|&(score, _)| support > score) {
                let partial = multiply(&inv, &blend(old, new, self.back));
                best = Some((support, (full, partial)));
            }
        }
        best.filter(|(n, _)| 4 * n >= total)
            .map(|(_, motion)| motion)
    }

    // Try with and without the estimated camera motion. Keep the smaller
    // residual translation, using the upper median along each axis.
    fn carry(&self, group: &[usize], camera: Option<Motion>) -> Elements {
        let identity = std::array::from_fn(|i| if i % 5 == 0 { 1.0 } else { 0.0 });
        let mut best = (f64::INFINITY, identity);
        for (full, partial) in std::iter::once((identity, identity)).chain(camera) {
            let offsets: Vec<_> = group
                .iter()
                .filter_map(|&i| {
                    let e = &self.new[i];
                    Some(shift(
                        &e.centre,
                        &multiply(&e.matrix.elements, &full),
                        &self.old[self.partners[i]?].matrix.elements,
                    ))
                })
                .collect();
            let offset = std::array::from_fn(|i| {
                let mut axis: Vec<_> = offsets.iter().map(|p| p[i]).collect();
                median(&mut axis)
            });
            let cost = squared(&offset).sqrt();
            if cost < best.0 {
                best = (cost, translate(partial, offset, self.back));
            }
        }
        best.1
    }
}

fn agrees(actual: &Elements, expected: &Elements) -> bool {
    (0..4).all(|r| {
        let row = 4 * r..4 * r + 3;
        let len = expected[row.clone()]
            .iter()
            .map(|x| x * x)
            .sum::<f64>()
            .sqrt();
        let tolerance = if r == 3 {
            0.01 * len + 0.5
        } else {
            0.02 * len + 1e-3
        };
        row.into_iter()
            .all(|i| (actual[i] - expected[i]).abs() <= tolerance)
    })
}
