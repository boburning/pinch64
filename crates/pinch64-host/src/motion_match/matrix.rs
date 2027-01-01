// SPDX-License-Identifier: GPL-3.0-or-later
//! Row-vector transforms. Translation is in the last row.
pub(super) type Elements = [f64; 16];
pub(super) type Point = [f64; 3];
type Basis = [f64; 9];

pub(super) struct Matrix {
    pub elements: Elements,
    pub camera: bool,
    scale: f64,
    size: f64,
    distance: f64,
}

fn basis(m: &Elements) -> Basis {
    std::array::from_fn(|i| m[i + i / 3])
}

fn length(x: &[f64]) -> f64 {
    x.iter().map(|v| v * v).sum::<f64>().sqrt()
}

fn delta(x: &[f64], y: &[f64]) -> f64 {
    x.iter()
        .zip(y)
        .map(|(a, b)| (a - b).powi(2))
        .sum::<f64>()
        .sqrt()
}

fn axes(m: &Elements) -> Point {
    std::array::from_fn(|i| length(&m[4 * i..4 * i + 3]))
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn row(m: &Elements, r: usize) -> &[f64] {
    &m[4 * r..4 * r + 3]
}

impl Matrix {
    pub fn decode(bytes: &[u8; 64]) -> Self {
        let mut elements: Elements = std::array::from_fn(|i| {
            let j = 2 * i;
            f64::from(i32::from_be_bytes([
                bytes[j],
                bytes[j + 1],
                bytes[j + 32],
                bytes[j + 33],
            ])) / 65536.0
        });
        let camera = [3, 7, 11].iter().any(|&i| elements[i].abs() > 1e-4);
        // Preserve the later homogeneous scale when writing a replacement.
        let scale = if camera || elements[15] == 0.0 {
            1.0
        } else {
            elements[15]
        };
        for x in &mut elements {
            *x /= scale;
        }
        Self {
            camera,
            scale,
            size: length(&basis(&elements)),
            distance: length(row(&elements, 3)),
            elements,
        }
    }

    pub fn encode(&self, m: &Elements) -> [u8; 64] {
        let mut bytes = [0; 64];
        for (i, x) in m.iter().enumerate() {
            // Rust saturates float-to-integer casts at the signed limits.
            let [a, b, c, d] = ((x * self.scale * 65536.0).round() as i32).to_be_bytes();
            bytes[2 * i] = a;
            bytes[2 * i + 1] = b;
            bytes[32 + 2 * i] = c;
            bytes[33 + 2 * i] = d;
        }
        bytes
    }

    pub fn displacement(&self, other: &Self) -> f64 {
        delta(row(&self.elements, 3), row(&other.elements, 3))
            / (self.distance + other.distance + 1e-3)
    }

    pub fn difference(&self, other: &Self) -> f64 {
        delta(&basis(&self.elements), &basis(&other.elements)) / (self.size + other.size + 1e-9)
            + self.displacement(other)
    }

    pub fn usable(&self) -> bool {
        let m = &self.elements;
        if [3, 7, 11].iter().all(|&i| m[i] == 0.0) && (m[15] - 1.0).abs() < 0.01 {
            return true;
        }
        let lengths = axes(m);
        lengths.iter().all(|&l| l > 1e-3)
            && [(0, 1), (0, 2), (1, 2)]
                .iter()
                .all(|&(a, b)| dot(row(m, a), row(m, b)).abs() < 0.1 * lengths[a] * lengths[b])
    }

    pub fn flat(&self) -> bool {
        let volume = axes(&self.elements).iter().product::<f64>();
        volume == 0.0 || determinant(&basis(&self.elements)).abs() < 0.02 * volume
    }
    // Trace of relative orientation, with a separate handedness check.
    pub fn turned(&self, other: &Self) -> bool {
        let (x, y) = (&self.elements, &other.elements);
        let trace: f64 = (0..3)
            .map(|i| {
                let (a, b) = (row(x, i), row(y, i));
                dot(a, b) / length(a).max(1e-9) / length(b).max(1e-9)
            })
            .sum();
        trace < 1.0 + 2.0 * 100f64.to_radians().cos()
            || determinant(&basis(x)) * determinant(&basis(y)) < 0.0
    }
}

pub(super) fn multiply(a: &Elements, b: &Elements) -> Elements {
    std::array::from_fn(|i| (0..4).map(|k| a[i / 4 * 4 + k] * b[4 * k + i % 4]).sum())
}

fn cofactor(m: &Basis, r: usize, c: usize) -> f64 {
    let (a, b) = ((r + 1) % 3, (r + 2) % 3);
    let (x, y) = ((c + 1) % 3, (c + 2) % 3);
    m[3 * a + x] * m[3 * b + y] - m[3 * a + y] * m[3 * b + x]
}

fn determinant(m: &Basis) -> f64 {
    (0..3).map(|c| m[c] * cofactor(m, 0, c)).sum()
}

pub(super) fn inverse(m: &Elements) -> Option<Elements> {
    let b = basis(m);
    let det = determinant(&b);
    let volume = axes(m).iter().product::<f64>();
    if volume == 0.0 || det.abs() < 0.05 * volume {
        return None;
    }
    let mut result = [0.0; 16];
    for c in 0..3 {
        for r in 0..3 {
            result[4 * r + c] = cofactor(&b, c, r) / det;
        }
        result[12 + c] = -(0..3).map(|i| m[12 + i] * result[4 * i + c]).sum::<f64>();
    }
    result[15] = 1.0;
    Some(result)
}

fn unit(m: &Elements) -> Option<(Basis, Point)> {
    let lengths = axes(m);
    if lengths.iter().any(|&v| v < 8.0) {
        return None;
    }
    let u: Basis = std::array::from_fn(|i| m[i + i / 3] / lengths[i / 3]);
    for (a, b) in [(0, 3), (0, 6), (3, 6)] {
        if dot(&u[a..a + 3], &u[b..b + 3]).abs() > 0.05 {
            return None;
        }
    }
    Some((u, lengths))
}

// For well separated, nearly orthogonal axes, use the orthogonal factor
// of the blended basis. Small turns keep the straight path of each point.
fn rotate(x: &Elements, y: &Elements, back: f64, linear: &Elements) -> Option<Basis> {
    let (u, a) = unit(x)?;
    let (v, b) = unit(y)?;
    if determinant(&u) * determinant(&v) < 0.0 {
        return None;
    }
    if dot(&u, &v) > 1.0 + 2.0 * 20f64.to_radians().cos() {
        return Some(basis(linear));
    }
    let mut m: Basis = std::array::from_fn(|i| u[i] * back + v[i] * (1.0 - back));
    if determinant(&m).abs() < 0.01 {
        return None;
    }
    // Newton polar iteration, averaging M with its inverse transpose.
    for _ in 0..30 {
        let det = determinant(&m);
        m = std::array::from_fn(|i| (m[i] + cofactor(&m, i / 3, i % 3) / det) / 2.0);
    }
    Some(std::array::from_fn(|i| {
        m[i] * (a[i / 3] * back + b[i / 3] * (1.0 - back))
    }))
}

pub(super) fn blend(old: &Matrix, new: &Matrix, back: f64) -> Elements {
    let (x, y) = (&old.elements, &new.elements);
    let mut out: Elements = std::array::from_fn(|i| x[i] * back + y[i] * (1.0 - back));
    if new.camera {
        return out;
    }
    if let Some(b) = rotate(x, y, back, &out) {
        for (i, value) in b.into_iter().enumerate() {
            out[i + i / 3] = value;
        }
    } else {
        // Restore individual lengths unless the blend nearly cancelled.
        for i in 0..3 {
            let (a, b) = (row(x, i), row(y, i));
            let (l, r) = (length(a), length(b));
            if dot(a, b) > l * r * 20f64.to_radians().cos() {
                continue;
            }
            let wanted = l * back + r * (1.0 - back);
            let actual = length(row(&out, i));
            if actual > 0.0 && actual > 0.3 * wanted {
                for v in &mut out[4 * i..4 * i + 3] {
                    *v *= wanted / actual;
                }
            }
        }
    }
    out
}

pub(super) fn centre(words: &[u64]) -> Point {
    // Prefer position words with a zero flag halfword. The input is sorted.
    let mut sum = [0.0; 3];
    let mut count = 0;
    for &word in words.iter().filter(|&&w| w & 0xffff == 0) {
        count += 1;
        for (i, v) in sum.iter_mut().enumerate() {
            *v += f64::from((word >> (48 - 16 * i)) as i16);
        }
    }
    if 2 * count < words.len() {
        return std::array::from_fn(|i| {
            words
                .iter()
                .map(|w| f64::from((w >> (48 - 16 * i)) as i16))
                .sum::<f64>()
                / words.len() as f64
        });
    }
    sum.map(|v| v / count.max(1) as f64)
}

pub(super) fn transform(p: &Point, m: &Elements) -> Point {
    std::array::from_fn(|i| (0..3).map(|r| p[r] * m[4 * r + i]).sum::<f64>() + m[12 + i])
}

// Choose the shorter displacement of the model origin and point centre.
pub(super) fn shift(p: &Point, from: &Elements, to: &Elements) -> Point {
    let (a, b) = (transform(p, from), transform(p, to));
    let points: Point = std::array::from_fn(|i| b[i] - a[i]);
    let origin: Point = std::array::from_fn(|i| to[12 + i] - from[12 + i]);
    if dot(&origin, &origin) < dot(&points, &points) {
        origin
    } else {
        points
    }
}

pub(super) fn median(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let i = values.len() / 2;
    *values.select_nth_unstable_by(i, f64::total_cmp).1
}
