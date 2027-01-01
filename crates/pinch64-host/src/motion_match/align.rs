// SPDX-License-Identifier: GPL-3.0-or-later
//! Score possible partners, align in load order, then allow local exchanges.
use super::Entry;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Default)]
struct Candidate {
    common: u32,
    score: f32,
    strong: bool,
}

// Rows are later loads so searches over earlier candidates are contiguous.
struct Scores<'a> {
    old: &'a [Entry],
    new: &'a [Entry],
    cells: Vec<Candidate>,
}

impl Scores<'_> {
    fn at(&self, a: usize, b: usize) -> Candidate {
        self.cells[b * self.old.len() + a]
    }

    fn count_words(&mut self) {
        let mut owners = HashMap::<u64, Vec<usize>>::new();
        for (a, e) in self.old.iter().enumerate() {
            for &word in &e.words {
                owners.entry(word).or_default().push(a);
            }
        }
        for (b, e) in self.new.iter().enumerate() {
            for word in &e.words {
                if let Some(indices) = owners.get(word) {
                    for &a in indices {
                        self.cells[b * self.old.len() + a].common += 1;
                    }
                }
            }
        }
    }

    fn share(&self, a: usize, b: usize) -> f64 {
        let count = self.old[a].words.len().min(self.new[b].words.len());
        if count == 0 {
            -1.0
        } else {
            f64::from(self.at(a, b).common) / count as f64
        }
    }

    // A later load votes once per distinct plausible buffer offset. Ambiguous
    // loads have less weight. Break ties by the larger wrapping offset.
    fn buffer_offset(&self) -> (Option<u32>, f64) {
        let mut weights = HashMap::<u32, f64>::new();
        let mut votes = 0.0;
        let mut offsets = HashSet::new();
        for (b, y) in self.new.iter().enumerate() {
            offsets.clear();
            for (a, x) in self.old.iter().enumerate() {
                if x.matrix.camera == y.matrix.camera && self.share(a, b) >= 0.5 {
                    offsets.insert(y.key.0.wrapping_sub(x.key.0));
                }
            }
            if !offsets.is_empty() {
                let weight = 1.0 / offsets.len() as f64;
                votes += weight;
                for &offset in &offsets {
                    *weights.entry(offset).or_default() += weight;
                }
            }
        }
        let best = weights
            .into_iter()
            .max_by(|x, y| x.1.total_cmp(&y.1).then(x.0.cmp(&y.0)));
        let bonus = if best.is_some_and(|(_, w)| w >= 2.0 && w >= 0.6 * votes) {
            0.3
        } else {
            0.1
        };
        (best.map(|(d, _)| d), bonus)
    }

    fn neighbours(&self, b: usize, offset: u32, addresses: &HashMap<u32, usize>) -> f32 {
        let (mut total, mut fit) = (0.0, 0.0);
        for i in b.saturating_sub(3)..(b + 4).min(self.new.len()) {
            let e = &self.new[i];
            if i == b || e.matrix.camera || e.words.is_empty() {
                continue;
            }
            total += 1.0;
            if let Some(&j) = addresses.get(&e.key.0.wrapping_sub(offset))
                && self.share(j, i) >= 0.5
            {
                fit += 1.0 - self.old[j].matrix.difference(&e.matrix).min(1.0);
            }
        }
        if total > 0.0 {
            (fit / total) as f32
        } else {
            0.0
        }
    }

    fn score(&mut self) {
        let (step, bonus) = self.buffer_offset();
        let addresses = self
            .old
            .iter()
            .enumerate()
            .map(|(i, e)| (e.key.0, i))
            .collect();
        for (b, y) in self.new.iter().enumerate() {
            for (a, x) in self.old.iter().enumerate() {
                let index = b * self.old.len() + a;
                if x.matrix.camera != y.matrix.camera {
                    self.cells[index].score = -1.0;
                    continue;
                }
                let share = self.share(a, b);
                let evidence = if share < 0.0 {
                    0.2
                } else if share < 0.3 {
                    0.05
                } else {
                    0.5 + 0.5 * share
                };
                let difference = x.matrix.difference(&y.matrix);
                let offset = y.key.0.wrapping_sub(x.key.0);
                let address = if step != Some(offset) {
                    0.0
                } else if y.matrix.camera {
                    bonus * (1.0 - 2.0 * difference).max(0.0)
                } else {
                    bonus
                };
                let identical = if x.key.1 == y.key.1 { 0.65 } else { 0.0 };
                // The order alignment uses single precision, including the
                // neighbourhood bonus. Keep this rounding boundary for ties.
                let mut score =
                    (evidence + 0.4 * (1.0 - difference.min(1.0)) + address + identical) as f32;
                if score >= 0.5 {
                    let factor = if y.matrix.camera {
                        (1.0 - 2.0 * difference as f32).max(0.0)
                    } else {
                        1.0
                    };
                    score += 0.4 * self.neighbours(b, offset, &addresses) * factor;
                }
                self.cells[index].score = score;
                self.cells[index].strong = share >= 0.3;
            }
        }
    }

    // Maximum-score monotone matching of each pair of suffixes. On ties
    // prefer a match, then skipping the earlier load, then the later one.
    fn ordered(&self) -> Vec<Option<usize>> {
        let (n, m) = (self.old.len(), self.new.len());
        let width = n + 1;
        let mut best = vec![0f32; width * (m + 1)];
        for b in (0..m).rev() {
            for a in (0..n).rev() {
                let i = b * width + a;
                best[i] = best[i + 1]
                    .max(best[i + width])
                    .max(self.at(a, b).score + best[i + width + 1]);
            }
        }
        let mut to = vec![None; m];
        let (mut a, mut b) = (0, 0);
        while a < n && b < m {
            let i = b * width + a;
            let score = self.at(a, b).score;
            if score > 0.0 && best[i] == score + best[i + width + 1] {
                to[b] = Some(a);
                a += 1;
                b += 1;
            } else if best[i] == best[i + 1] {
                a += 1;
            } else {
                b += 1;
            }
        }
        to
    }

    fn exchange(&self, to: &mut [Option<usize>]) {
        let mut owner = vec![None; self.old.len()];
        for (b, &a) in to.iter().enumerate() {
            if let Some(i) = a {
                owner[i] = Some(b);
            }
        }
        for _ in 0..4 {
            let mut changed = false;
            for b in 0..to.len() {
                let previous = to[b];
                let current = previous.map_or(0.0, |a| self.at(a, b).score);
                let mut threshold = 0.1;
                let mut winner = None;
                for (a, &other) in owner.iter().enumerate() {
                    let candidate = self.at(a, b);
                    if previous == Some(a) || !candidate.strong {
                        continue;
                    }
                    let gain = if let Some(c) = other {
                        let swap = previous
                            .filter(|&x| self.at(x, c).strong)
                            .map_or(0.0, |x| self.at(x, c).score);
                        candidate.score + swap - current - self.at(a, c).score
                    } else {
                        candidate.score - current
                    };
                    if gain > threshold {
                        threshold = gain;
                        winner = Some(a);
                    }
                }
                if let Some(a) = winner {
                    changed = true;
                    if let Some(x) = previous {
                        owner[x] = None;
                    }
                    if let Some(c) = owner[a] {
                        to[c] = previous.filter(|&x| self.at(x, c).strong);
                        if let Some(x) = to[c] {
                            owner[x] = Some(c);
                        }
                    }
                    to[b] = Some(a);
                    owner[a] = Some(b);
                }
            }
            if !changed {
                break;
            }
        }
    }

    // Weak pairs must preserve the index offset of both strong neighbours.
    // The start and end of the lists are implicit anchors.
    fn filter_gaps(&self, to: &mut [Option<usize>]) {
        let mut offset = 0;
        let mut left = Vec::with_capacity(to.len());
        for (b, &partner) in to.iter().enumerate() {
            if let Some(a) = partner
                && self.at(a, b).strong
            {
                offset = a as isize - b as isize;
            }
            left.push(offset);
        }
        offset = self.old.len() as isize - to.len() as isize;
        for (b, partner) in to.iter_mut().enumerate().rev() {
            let Some(a) = *partner else { continue };
            let gap = a as isize - b as isize;
            let (x, y) = (&self.old[a].matrix, &self.new[b].matrix);
            if self.at(a, b).strong {
                offset = gap;
            } else if gap != offset
                || gap != left[b]
                || (y.camera && x.difference(y) >= 0.3)
                || x.displacement(y) >= 0.5
            {
                *partner = None;
            }
        }
    }

    // Static duplicates may reuse an earlier transform. These overrides
    // deliberately run after the one-to-one exchange pass.
    fn refine(&self, b: usize, mut partner: Option<usize>) -> Option<usize> {
        let e = &self.new[b];
        let identical = |a: usize| self.old[a].key.1 == e.key.1;
        if !partner.is_some_and(identical)
            && let Some(a) = (0..self.old.len())
                .find(|&a| identical(a) && (self.at(a, b).strong || e.words.is_empty()))
        {
            partner = Some(a);
        }
        let mut a = partner?;
        let current = self.old[a].matrix.difference(&e.matrix);
        if current >= 0.005
            && let Some((d, i)) = self
                .old
                .iter()
                .enumerate()
                .filter(|(i, x)| self.at(*i, b).strong && x.matrix.camera == e.matrix.camera)
                .map(|(i, x)| (x.matrix.difference(&e.matrix), i))
                .min_by(|x, y| x.0.total_cmp(&y.0))
            && d < 0.002
            && current > 5.0 * d
        {
            a = i;
        }
        let x = &self.old[a].matrix;
        let supported = self.at(a, b).strong && e.words.len() >= 3 && x.difference(&e.matrix) < 0.3;
        (e.matrix.camera || (x.usable() && e.matrix.usable()) || supported).then_some(a)
    }
}

pub(super) fn partners(old: &[Entry], new: &[Entry]) -> Vec<Option<usize>> {
    let mut scores = Scores {
        old,
        new,
        cells: vec![Candidate::default(); old.len() * new.len()],
    };
    scores.count_words();
    scores.score();
    let mut to = scores.ordered();
    scores.exchange(&mut to);
    scores.filter_gaps(&mut to);
    for (b, p) in to.iter_mut().enumerate() {
        *p = scores.refine(b, *p);
    }
    to
}
