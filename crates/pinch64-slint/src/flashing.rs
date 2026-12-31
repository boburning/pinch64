// SPDX-License-Identifier: GPL-3.0-or-later

//! Soften fast flashing in the shown picture. While a large part of it flashes,
//! the whole picture is dimmed until those changes are too small to count. A flash
//! to or from saturated red also loses half of its color. Changes are measured
//! for small cells, so finer lines or dots can stay somewhat above the limit.
//! The definition follows [WCAG 2.2](https://www.w3.org/WAI/WCAG22/Understanding/three-flashes-or-below-threshold.html).
//! This can't promise that a picture is safe for anyone.

use slint::{Rgba8Pixel, SharedPixelBuffer};

const COLUMNS: usize = 48;
const ROWS: usize = 36;
/// The area that WCAG looks at is a third of a picture that fills a screen.
const AREA: [usize; 2] = [COLUMNS / 3, ROWS / 3];
/// A third of that area has to change together, and hardly any of it the other
/// way. A moving picture gets brighter in some places and darker in others.
/// WCAG asks for a quarter, but cells at the edge of a flash count too.
const TOGETHER: u32 = (AREA[0] * AREA[1] / 3) as u32;
const AREAS: [usize; 2] = [COLUMNS - AREA[0] + 1, ROWS - AREA[1] + 1];
/// Changes as close as this many seconds happen together.
const MOMENT: f64 = 0.05;
/// Changes within a second that make three flashes.
const CHANGES: usize = 6;
/// After this many seconds without a change, a flash has ended. Three
/// flashes a second change at least this often, even if they are lopsided.
const QUIET: f64 = 0.35;
/// Seconds to get back to the full picture.
const RETURN: f32 = 1.;
/// A change of relative luminance this large counts.
const LIGHT: f32 = 0.1;
/// Steps of linear light that lead back to a stored value.
const STEPS: usize = 4096;

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Low,
    High,
}

/// One quantity of a cell that can flash, from 0 to 1.
#[derive(Clone, Copy)]
struct Signal {
    /// A change this large counts.
    step: f32,
    /// Where the quantity went last, and its extreme since.
    side: Side,
    extreme: f32,
    /// How far the latest change has gone.
    from: f32,
    changed: f64,
    started: bool,
}

impl Signal {
    const fn new(step: f32) -> Self {
        Self {
            step,
            side: Side::Low,
            extreme: 0.,
            from: 0.,
            changed: f64::NEG_INFINITY,
            started: false,
        }
    }

    /// Take the value at a time in seconds. `counts` says whether a change
    /// between two values can be part of a flash.
    fn observe(&mut self, value: f32, now: f64, counts: impl Fn(f32, f32) -> bool) {
        if !self.started {
            self.started = true;
            self.extreme = value;
            return;
        }
        let (out, back) = match self.side {
            Side::Low => (value < self.extreme, value - self.extreme),
            Side::High => (value > self.extreme, self.extreme - value),
        };
        if out {
            self.extreme = value;
        } else if back >= self.step && counts(self.extreme, value) {
            self.from = self.extreme;
            self.side = match self.side {
                Side::Low => Side::High,
                Side::High => Side::Low,
            };
            self.extreme = value;
            self.changed = now;
        }
    }

    fn swing(&self) -> f32 {
        (self.extreme - self.from).abs()
    }
}

/// The changes that one area made as a whole.
#[derive(Clone, Copy)]
struct Area {
    side: Side,
    /// When the latest happened, newest first.
    changes: [f64; CHANGES],
    flashes: bool,
}

/// The state that follows one game's shown pictures.
pub struct Limiter {
    linear: [f32; 256],
    stored: Vec<u8>,
    /// Relative luminance and saturated red of each cell.
    cells: [Vec<Signal>; 2],
    /// Every place that an area can have, for each signal.
    areas: [Vec<Area>; 2],
    /// How much of the picture's light and color to show, from 0 to 1.
    light: f32,
    color: f32,
    last: f64,
    /// Whether the previous assignment was limited, for light and color.
    limited: [bool; 2],
    recover_after: [f64; 2],
}

impl Default for Limiter {
    fn default() -> Self {
        let area = Area {
            side: Side::Low,
            changes: [f64::NEG_INFINITY; CHANGES],
            flashes: false,
        };
        Self {
            linear: std::array::from_fn(|value| {
                let value = value as f32 / 255.;
                if value <= 0.04045 {
                    value / 12.92
                } else {
                    ((value + 0.055) / 1.055).powf(2.4)
                }
            }),
            stored: (0..=STEPS)
                .map(|step| {
                    let value = step as f32 / STEPS as f32;
                    let value = if value <= 0.0031308 {
                        value * 12.92
                    } else {
                        1.055 * value.powf(1. / 2.4) - 0.055
                    };
                    (value * 255.).round() as u8
                })
                .collect(),
            cells: [LIGHT, 0.0625].map(|step| vec![Signal::new(step); COLUMNS * ROWS]),
            areas: std::array::from_fn(|_| vec![area; AREAS[0] * AREAS[1]]),
            light: 1.,
            color: 1.,
            last: 0.,
            limited: [false; 2],
            recover_after: [0.; 2],
        }
    }
}

impl Limiter {
    /// The picture to show at a time in seconds instead of `picture`.
    pub fn show(
        &mut self,
        picture: SharedPixelBuffer<Rgba8Pixel>,
        now: f64,
    ) -> SharedPixelBuffer<Rgba8Pixel> {
        self.observe(&picture, now);
        let back = ((now - self.last).max(0.) as f32 / RETURN).min(1.);
        // A change may already be nearly QUIET old when delivery
        // stalls. If the gap spans a whole observation window, wait
        // for quiet after delivery resumes before recovering.
        if now - self.last >= MOMENT {
            for (limited, until) in self.limited.into_iter().zip(&mut self.recover_after) {
                if limited {
                    *until = now + QUIET;
                }
            }
        }
        let [light_back, color_back] = self
            .recover_after
            .map(|until| if now < until { 0. } else { back });
        let light = self.flashing(0, now);
        let color = self.flashing(1, now);
        self.last = now;
        self.limited = [light.is_some(), color.is_some()];
        // Brighten only between flashes. A small change inside one would
        // otherwise let the next large change through.
        self.light = match light {
            // Keep a little room, because one cell can hide larger changes.
            Some(swing) => self.light.min(0.8 * LIGHT / swing),
            // Equal steps of the square root look about equal.
            None => (self.light.sqrt() + light_back).min(1.).powi(2),
        };
        self.color = match color {
            Some(_) => self.color.min(0.5),
            None => (self.color + color_back).min(1.),
        };
        self.soften(picture)
    }

    /// Nothing is shown at a time in seconds, which looks black.
    pub fn blank(&mut self, now: f64) {
        self.show(SharedPixelBuffer::new(COLUMNS as u32, ROWS as u32), now);
    }

    fn observe(&mut self, picture: &SharedPixelBuffer<Rgba8Pixel>, now: f64) {
        let (width, height) = (picture.width() as usize, picture.height() as usize);
        let pixels = picture.as_slice();
        // A sample for each pixel of an ordinary picture is enough.
        let (across, down) = ((width / 320).max(1), (height / 240).max(1));
        let [luminance, saturated] = &mut self.cells;
        for (at, (luminance, saturated)) in luminance.iter_mut().zip(saturated).enumerate() {
            let (left, right) = span(at % COLUMNS, COLUMNS, width);
            let (top, bottom) = span(at / COLUMNS, ROWS, height);
            let (mut rgb, mut count) = ([0f32; 3], 0f32);
            for y in (top..bottom).step_by(down) {
                for pixel in pixels[y * width + left..y * width + right]
                    .iter()
                    .step_by(across)
                {
                    let [r, g, b] = [pixel.r, pixel.g, pixel.b].map(|v| self.linear[v as usize]);
                    rgb = [rgb[0] + r, rgb[1] + g, rgb[2] + b];
                    count += 1.;
                }
            }
            if count == 0. {
                continue;
            }
            let [r, g, b] = rgb.map(|sum| sum / count);
            let red = if r >= 0.8 * (r + g + b) {
                (r - g - b).max(0.)
            } else {
                0.
            };
            luminance.observe(luminance_of([r, g, b]), now, |a, b| a.min(b) < 0.8);
            saturated.observe(red, now, |_, _| true);
        }
    }

    /// The largest change in any area that flashes.
    fn flashing(&mut self, kind: usize, now: f64) -> Option<f32> {
        let cells = &self.cells[kind];
        // How many cells above and left of each corner just went each way.
        let mut sums = [[[0u32; 2]; COLUMNS + 1]; ROWS + 1];
        for (at, cell) in cells.iter().enumerate() {
            let (x, y) = (at % COLUMNS, at / COLUMNS);
            let changed = now - cell.changed < MOMENT;
            sums[y + 1][x + 1] = std::array::from_fn(|side| {
                u32::from(changed && cell.side as usize == side)
                    + sums[y][x + 1][side]
                    + sums[y + 1][x][side]
                    - sums[y][x][side]
            });
        }
        let mut flashing = [false; COLUMNS * ROWS];
        for (at, area) in self.areas[kind].iter_mut().enumerate() {
            let (left, top) = (at % AREAS[0], at / AREAS[0]);
            let (right, bottom) = (left + AREA[0], top + AREA[1]);
            let count = |side: Side| {
                let side = side as usize;
                sums[bottom][right][side] + sums[top][left][side]
                    - sums[top][right][side]
                    - sums[bottom][left][side]
            };
            let (low, high) = (count(Side::Low), count(Side::High));
            let side = if low > high { Side::Low } else { Side::High };
            if low.max(high) >= TOGETHER && low.min(high) * 4 <= low.max(high) && area.side != side
            {
                // Even a slowing burst can fit a fourth pair in the
                // second. Limit its rise, whether seventh or eighth.
                let fourth = side == Side::High && now - area.changes[CHANGES - 1] < 1.;
                area.side = side;
                area.changes.rotate_right(1);
                area.changes[0] = now;
                // After a gap, changes in different parts of a moving
                // image can arrive together while catching up. Start one
                // change earlier if this burst already had a rapid pair
                // of opposing changes and a return. Keep slow blinks out.
                let burst = &area.changes[..CHANGES - 1];
                let catching_up = now - self.last >= MOMENT
                    && now - burst[burst.len() - 1] < 1.
                    && burst.windows(3).any(|w| w[0] - w[2] < QUIET);
                // A short catch-up can put six changes in the window
                // after a slow blink has already returned to its usual
                // pace. Check for a rapid step in the latest cycle.
                let rapid = area.changes[..3]
                    .windows(2)
                    .any(|w| w[0] - w[1] < 1. / CHANGES as f64);
                area.flashes |=
                    fourth || catching_up || (rapid && now - area.changes[CHANGES - 1] < 1.);
            }
            area.flashes &= now - area.changes[0] < QUIET;
            if area.flashes {
                for y in top..bottom {
                    flashing[y * COLUMNS + left..y * COLUMNS + right].fill(true);
                }
            }
        }
        let changing = cells.iter().zip(flashing);
        changing
            .filter(|(cell, flashing)| *flashing && now - cell.changed < QUIET)
            .map(|(cell, _)| cell.swing())
            .reduce(f32::max)
    }

    fn soften(&self, picture: SharedPixelBuffer<Rgba8Pixel>) -> SharedPixelBuffer<Rgba8Pixel> {
        if self.light == 1. && self.color == 1. {
            return picture;
        }
        let stored = |value: f32| self.stored[(value * STEPS as f32 + 0.5) as usize];
        let mut softer = SharedPixelBuffer::new(picture.width(), picture.height());
        let pixels = softer.make_mut_slice().iter_mut().zip(picture.as_slice());
        if self.color == 1. {
            let table = self.linear.map(|value| stored(value * self.light));
            for (to, from) in pixels {
                let [r, g, b] = [from.r, from.g, from.b].map(|value| table[value as usize]);
                *to = Rgba8Pixel::new(r, g, b, 255);
            }
        } else {
            for (to, from) in pixels {
                let rgb = [from.r, from.g, from.b].map(|value| self.linear[value as usize]);
                let gray = luminance_of(rgb) * (1. - self.color);
                let [r, g, b] = rgb.map(|value| stored(self.light * (gray + value * self.color)));
                *to = Rgba8Pixel::new(r, g, b, 255);
            }
        }
        softer
    }
}

fn luminance_of([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Where part `at` of `parts` lies in `size` pixels.
fn span(at: usize, parts: usize, size: usize) -> (usize, usize) {
    (at * size / parts, (at + 1) * size / parts)
}

#[cfg(test)]
pub(crate) mod tests;
