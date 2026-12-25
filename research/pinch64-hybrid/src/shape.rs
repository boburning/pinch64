// SPDX-License-Identifier: GPL-3.0-or-later

//! Keep scores and text in shape when the view is widened. A widened scene is
//! squeezed into the game's 4:3 picture and shown at 16:9, but what a game
//! draws flat on top of it is not squeezed, so it would come out a third too
//! wide. Before the renderer takes a list of drawing commands, squeeze that
//! flat layer to three quarters about the middle of the picture. The guest's
//! own lists and timing stay as they are.
//!
//! The flat layer is made of rectangles and of triangles without depth and
//! perspective that come after the scene, which is what is drawn with the
//! depth buffer or in perspective. A piece that spans the picture stays, since squeezing it
//! would bare the sides, and so does what lies on a textured one. Research
//! for #4, off unless `PINCH64_WIDE_SHAPE` is set.

use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use pinch64_core::RdpCapture;

unsafe extern "C" {
    /// How many times a view was widened.
    static hybrid_widened: AtomicU64;
}

static LAYER: Mutex<Option<Layer>> = Mutex::new(None);

/// Squeeze the flat layer of every list from now on, if asked to.
pub fn start() {
    if let Some(mode @ 1..) = crate::setting("PINCH64_WIDE_SHAPE") {
        if mode == 2 {
            // Do not wait for a view to be widened, since a run that starts
            // from a state can have a view from before it.
            // SAFETY: as below.
            unsafe { hybrid_widened.fetch_add(1, Ordering::Relaxed) };
        }
        // A second call finds it set.
        let _ = pinch64_core::flat::RESHAPE.set(|capture| {
            // SAFETY: the engine defines this counter and only adds to it
            // atomically.
            let widened = unsafe { hybrid_widened.load(Ordering::Relaxed) } != 0;
            let mut layer = LAYER.lock().expect("one machine");
            layer.get_or_insert_default().reshape(capture, widened);
        });
    }
}

const TRIANGLES: std::ops::RangeInclusive<u32> = 0x08..=0x0f;
const RECTANGLE: u32 = 0x24;
const FLIPPED: u32 = 0x25;
const SYNC_PIPE: u32 = 0x27;
const SYNC_FULL: u32 = 0x29;
const SCISSOR: u32 = 0x2d;
const MODES: u32 = 0x2f;
const FILL: u32 = 0x36;
const BLEND_COLOR: u32 = 0x39;
const COMBINE: u32 = 0x3c;
const DEPTH_IMAGE: u32 = 0x3e;
const COLOR_IMAGE: u32 = 0x3f;

const COPY_CYCLE: u32 = 2;
const FILL_CYCLE: u32 = 3;
/// Depth compare or update.
const DEPTH_MODES: u32 = 0x30;
/// A scene has at least this many triangles.
const SCENE: usize = 20;

fn opcode(command: &[u32]) -> u32 {
    command[0] >> 24 & 0x3f
}

/// A box in quarter pixels. The right and bottom edges are outside.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Area {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Area {
    fn width(self) -> i32 {
        self.right - self.left
    }

    fn touches(self, other: Self) -> bool {
        self.left <= other.right
            && other.left <= self.right
            && self.top <= other.bottom
            && other.top <= self.bottom
    }

    /// Whether at least half of `self` lies in `other`.
    fn mostly_in(self, other: Self) -> bool {
        let width = self.right.min(other.right) - self.left.max(other.left);
        let height = self.bottom.min(other.bottom) - self.top.max(other.top);
        2 * i64::from(width.max(0)) * i64::from(height.max(0))
            >= i64::from(self.width()) * i64::from(self.bottom - self.top)
    }
}

/// The RDP state that a squeeze needs or must put back.
#[derive(Clone, Copy, Default)]
struct State {
    color: [u32; 2],
    depth: u32,
    scissor: Option<[u32; 2]>,
    modes: [u32; 2],
    combine: [u32; 2],
    blend_color: [u32; 2],
}

impl State {
    fn observe(&mut self, command: &[u32]) {
        let words = [command[0], command.get(1).copied().unwrap_or(0)];
        match opcode(command) {
            COLOR_IMAGE => self.color = words,
            DEPTH_IMAGE => self.depth = words[1] & 0xff_ffff,
            SCISSOR => self.scissor = Some(words),
            MODES => self.modes = words,
            COMBINE => self.combine = words,
            BLEND_COLOR => self.blend_color = words,
            _ => {}
        }
    }

    fn target(&self) -> u32 {
        self.color[1] & 0xff_ffff
    }

    /// The color image's width in pixels.
    fn width(&self) -> i32 {
        (self.color[0] & 0x3ff) as i32 + 1
    }

    fn cycle(&self) -> u32 {
        self.modes[0] >> 20 & 3
    }

    fn has_depth(&self) -> bool {
        self.modes[1] & DEPTH_MODES != 0
    }

    /// The scissor's sides, cut to the color image's width.
    fn window(&self) -> (i32, i32) {
        let (left, right) = self.scissor.map_or((0, i32::MAX), |[high, low]| {
            ((high >> 12 & 0xfff) as i32, (low >> 12 & 0xfff) as i32)
        });
        (left, right.min(4 * self.width()))
    }
}

/// Whether a filled rectangle covers most of the picture.
fn clears(command: &[u32], state: &State) -> bool {
    let area = rectangle(command, state.cycle());
    state.cycle() == FILL_CYCLE
        && 10 * area.width() >= 9 * 4 * state.width()
        && 2 * (area.bottom - area.top) >= 4 * state.width() / 2
}

/// What a rectangle covers.
fn rectangle(command: &[u32], cycle: u32) -> Area {
    let edge = |word: u32, shift: u32| (word >> shift & 0xfff) as i32;
    let mut area = Area {
        left: edge(command[1], 12),
        top: edge(command[1], 0),
        right: edge(command[0], 12),
        bottom: edge(command[0], 0),
    };
    if cycle >= COPY_CYCLE {
        // Whole pixels, with the last one inside.
        area.left &= !3;
        area.right = (area.right & !3) + 4;
        area.top &= !3;
        area.bottom = (area.bottom & !3) + 4;
    }
    area
}

/// Where a triangle's texture coefficients start.
fn texture_at(command: &[u32]) -> Option<usize> {
    let op = opcode(command);
    (op & 2 != 0).then_some(8 + if op & 4 != 0 { 16 } else { 0 })
}

/// Whether a triangle was drawn without a view: W is the same everywhere. A
/// view gives that only to what faces the camera squarely.
fn is_flat(command: &[u32]) -> bool {
    let Some(at) = texture_at(command) else {
        return false;
    };
    let w =
        |whole: usize, part: usize| command[at + whole] & 0xffff_0000 | command[at + part] >> 16;

    let still = |slope: u32| (slope.cast_signed()).unsigned_abs() < 256;
    still(w(3, 7)) && still(w(9, 13))
}

/// Whether a triangle was surely drawn with a view.
fn has_view(command: &[u32]) -> bool {
    texture_at(command).is_some() && !is_flat(command)
}

/// The box around a triangle.
fn triangle(command: &[u32]) -> Area {
    let line = |word: u32| ((word & 0x3fff) as i32) << 18 >> 18;
    let (yl, ym, yh) = (line(command[0]), line(command[1] >> 16), line(command[1]));
    let at = |x: u32, slope: u32, lines: i32| {
        let x = i64::from(x.cast_signed()) + i64::from(slope.cast_signed()) * i64::from(lines) / 4;
        (x >> 14) as i32
    };
    let top = yh & !3;
    let points = [
        at(command[4], command[5], yh - top),
        at(command[4], command[5], yl - top),
        at(command[6], command[7], yh - top),
        at(command[6], command[7], ym - top),
        at(command[2], command[3], 0),
        at(command[2], command[3], yl - ym),
    ];
    Area {
        left: *points.iter().min().expect("six points"),
        right: *points.iter().max().expect("six points"),
        top: yh,
        bottom: yl,
    }
}

/// `x` in quarter pixels, squeezed about the middle of a picture between two
/// sides.
fn squeeze(x: i32, (left, right): (i32, i32)) -> i32 {
    // Twice the middle is the sum of the sides, and a quarter of it is added.
    (6 * x + left + right + 4).div_euclid(8)
}

/// The same for a rectangle's edge. One between two pixels stays between two,
/// so that the texture still starts at the first pixel and neighbors still
/// meet.
fn squeeze_edge(x: i32, picture: (i32, i32)) -> i32 {
    if x & 3 == 0 {
        (squeeze(x, picture) + 2) & !3
    } else {
        squeeze(x, picture)
    }
}

/// One drawing command of the flat layer.
struct Piece {
    /// Its place in the list.
    at: usize,
    area: Area,
    textured: bool,
    /// Nothing tells whether it was drawn with a view.
    unsure: bool,
    /// The part of the picture that it may draw on.
    window: (i32, i32),
    /// Whether it must not be squeezed.
    stays: bool,
}

/// What must carry over from one list to the next, since a list can end
/// anywhere in a picture.
#[derive(Default)]
struct Layer {
    state: State,
    /// Color image of the current scene, and its triangles so far.
    scene: u32,
    width: i32,
    triangles: usize,
    /// The scene before.
    before: usize,
    ended: bool,
    /// Sides of what the scene may draw on.
    window: (i32, i32),
    window_before: (i32, i32),
    /// Textured areas across the previous picture and this one.
    held: Vec<Area>,
    holding: Vec<Area>,
}

impl Layer {
    /// Squeeze the flat layer of a list if the view is `widened`. Follow the
    /// state either way.
    fn reshape(&mut self, capture: &mut RdpCapture, widened: bool) {
        let chosen: HashSet<usize> = self
            .flat_layer(&capture.commands)
            .iter()
            .filter(|piece| widened && !piece.stays)
            .map(|piece| piece.at)
            .collect();
        let mut boundaries = capture.submission_boundaries.iter_mut().peekable();
        let mut out = Vec::with_capacity(capture.commands.len());
        for (at, command) in std::mem::take(&mut capture.commands)
            .into_iter()
            .enumerate()
        {
            while let Some(boundary) = boundaries.next_if(|boundary| **boundary == at) {
                *boundary = out.len();
            }
            self.state.observe(&command);
            if chosen.contains(&at) {
                let picture = self.picture(self.state.width());
                draw_squeezed(&command, &self.state, picture, &mut out);
            } else {
                out.push(command);
            }
        }
        for boundary in boundaries {
            *boundary = out.len();
        }
        capture.commands = out;
    }

    /// The sides of the picture inside a color image. Some games draw on a
    /// part of a wider image, which the scene's scissor shows.
    fn picture(&self, width: i32) -> (i32, i32) {
        // The picture before this one shows what a list cut early does not.
        let left = self.window.0.min(self.window_before.0);
        let right = self.window.1.max(self.window_before.1);
        if 10 * (right - left) < 9 * 4 * width && right - left >= 4 * 200 {
            (left, right)
        } else {
            (0, 4 * width)
        }
    }

    /// Find the pieces of the flat layer in `commands`, which follow what
    /// `self` has seen. Leaves `self.state` alone.
    fn flat_layer(&mut self, commands: &[Box<[u32]>]) -> Vec<Piece> {
        let mut state = self.state;
        let mut pieces = Vec::new();
        // Pieces drawn on the current scene, each with its triangles so far.
        let mut open: Vec<(usize, Piece)> = Vec::new();
        for (at, command) in commands.iter().enumerate() {
            state.observe(command);
            let op = opcode(command);
            let on_scene = state.target().abs_diff(self.scene) < 0x1000;
            let is_triangle = TRIANGLES.contains(&op);
            // After a finished picture, drawing elsewhere or clearing the same
            // image starts the next one, with or without a scene.
            if self.ended
                && state.target() != state.depth
                && 10 * state.width() >= 9 * self.width
                && (!on_scene && (is_triangle || matches!(op, RECTANGLE | FLIPPED | FILL))
                    || op == FILL && clears(command, &state))
            {
                self.close(&mut open, &mut pieces, true);
                self.next_picture(&state);
            }
            let on_scene = state.target().abs_diff(self.scene) < 0x1000;
            if op == SYNC_FULL {
                self.ended = true;
            } else if is_triangle
                && (state.has_depth() || has_view(command))
                && state.target() != state.depth
            {
                if !on_scene || self.ended {
                    self.close(&mut open, &mut pieces, true);
                    self.next_picture(&state);
                }
                self.triangles += 1;
                let (left, right) = state.window();
                self.window = (self.window.0.min(left), self.window.1.max(right));
            } else if on_scene
                && self.scene != 0
                && (matches!(op, RECTANGLE | FLIPPED | FILL)
                    || is_triangle && (is_flat(command) || texture_at(command).is_none()))
            {
                let unsure = is_triangle && texture_at(command).is_none();
                let area = if is_triangle {
                    triangle(command)
                } else {
                    rectangle(command, state.cycle())
                };
                let (left, right) = state.window();
                let seen = area.right > left && area.left < right;
                if seen && area.width() > 0 && area.bottom > area.top {
                    let piece = Piece {
                        at,
                        area,
                        textured: op != FILL && !unsure,
                        unsure,
                        window: state.window(),
                        stays: false,
                    };
                    open.push((self.triangles, piece));
                }
            }
        }
        let ended = self.ended;
        self.close(&mut open, &mut pieces, ended);
        pieces
    }

    fn next_picture(&mut self, state: &State) {
        self.before = self.triangles;
        self.triangles = 0;
        self.scene = state.target();
        self.width = state.width();
        self.ended = false;
        self.window_before = self.window;
        self.window = state.window();
        self.held = std::mem::take(&mut self.holding);
    }

    /// Move to `pieces` those of the current scene that come after it. Its
    /// last few triangles may be models in the flat layer.
    fn close(&mut self, open: &mut Vec<(usize, Piece)>, pieces: &mut Vec<Piece>, whole: bool) {
        let scene = self.triangles;
        let before = self.before;
        let mut flat: Vec<Piece> = open
            .drain(..)
            .filter(|&(seen, _)| {
                seen >= SCENE && 10 * (scene - seen) <= scene && (whole || 10 * seen >= 9 * before)
            })
            .map(|(_, piece)| piece)
            .collect();
        // A plain triangle belongs to the flat layer if it touches it, or
        // another that does.
        let mut sure: Vec<Area> = Vec::new();
        let mut unsure: Vec<Area> = Vec::new();
        for piece in &flat {
            if piece.unsure { &mut unsure } else { &mut sure }.push(piece.area);
        }
        let mut next = 0;
        while let Some(&area) = sure.get(next) {
            let (touching, rest) = unsure.into_iter().partition(|other| area.touches(*other));
            sure.extend::<Vec<Area>>(touching);
            unsure = rest;
            next += 1;
        }
        flat.retain(|piece| !piece.unsure || !unsure.contains(&piece.area));
        self.holding.extend(mark_spanning(&mut flat));
        // Until the whole picture is here, go by the one before.
        let before = if whole { &[][..] } else { &self.held };
        for piece in &mut flat {
            let mut painted = self.holding.iter().chain(before);
            piece.stays |= painted.any(|area| piece.area.mostly_in(*area));
        }
        pieces.append(&mut flat);
    }
}

/// Mark the pieces that span their part of the picture, alone or as a row of
/// touching pieces of the same height. Returns the textured areas.
fn mark_spanning(pieces: &mut [Piece]) -> Vec<Area> {
    let mut order: Vec<usize> = (0..pieces.len()).collect();
    order.sort_by_key(|&index| {
        let Piece {
            area,
            textured,
            window,
            ..
        } = pieces[index];
        (textured, window, area.top, area.bottom, area.left)
    });
    let mut areas = Vec::new();
    let mut rest = &order[..];
    while let Some(&first) = rest.first() {
        let Piece {
            mut area,
            textured,
            window,
            ..
        } = pieces[first];
        let row = rest
            .iter()
            .take_while(|&&index| {
                let next = &pieces[index];
                let fits = next.textured == textured
                    && next.window == window
                    && next.area.top == area.top
                    && next.area.bottom == area.bottom
                    && next.area.left <= area.right + 4;
                if fits {
                    area.right = area.right.max(next.area.right);
                }
                fits
            })
            .count();
        let (left, right) = window;
        let covered = area.right.min(right) - area.left.max(left);
        // A narrow window belongs to one element of the layer.
        if 20 * covered >= 19 * (right - left) && right - left >= 4 * 100 {
            for &index in &rest[..row] {
                pieces[index].stays = true;
            }
            if textured {
                // Rows that meet make one area. They come from top to bottom.
                let above = areas.iter_mut().find(|other: &&mut Area| {
                    (other.left, other.right) == (area.left, area.right)
                        && (other.top..=other.bottom + 4).contains(&area.top)
                });
                match above {
                    Some(above) => above.bottom = above.bottom.max(area.bottom),
                    None => areas.push(area),
                }
            }
        }
        rest = &rest[row..];
    }
    areas
}

/// Add `command` squeezed, with what it needs around it.
fn draw_squeezed(command: &[u32], state: &State, picture: (i32, i32), out: &mut Vec<Box<[u32]>>) {
    let copies = opcode(command) == RECTANGLE && state.cycle() == COPY_CYCLE;
    let (Some(squeezed), Some(scissor)) = (squeezed(command, state, picture), state.scissor) else {
        out.push(command.into());
        return;
    };
    let pair = |high: u32, low: u32| -> Box<[u32]> { Box::new([high, low]) };
    let edges = |[high, low]: [u32; 2]| {
        let edge = |word: u32| {
            let x = squeeze((word >> 12 & 0xfff) as i32, picture) as u32;
            word & !0xff_f000 | x << 12
        };
        pair(edge(high), edge(low))
    };
    let (left, right) = state.window();
    // Parts outside the picture must stay hidden.
    let area = if TRIANGLES.contains(&opcode(command)) {
        triangle(command)
    } else {
        rectangle(command, state.cycle())
    };
    let narrow = 20 * (right - left) < 19 * (picture.1 - picture.0)
        || area.left < left
        || area.right > right;
    if narrow {
        out.push(edges(scissor));
    }
    if copies {
        // Copying cannot scale. Draw the texel as it is, and keep the test
        // of its one-bit alpha.
        let [high, low] = state.modes;
        out.push(pair(SYNC_PIPE << 24, 0));
        out.push(pair(MODES << 24 | high & 0xc000 | 0x0cf0, 0x0200 | low & 1));
        out.push(pair(0xfcff_ffff, 0xfffc_f279));
        out.push(pair(BLEND_COLOR << 24, 0x80));
        out.push(squeezed);
        out.push(pair(SYNC_PIPE << 24, 0));
        out.push(pair(high, low));
        out.push(pair(COMBINE << 24 | state.combine[0], state.combine[1]));
        out.push(pair(
            BLEND_COLOR << 24 | state.blend_color[0],
            state.blend_color[1],
        ));
    } else {
        out.push(squeezed);
    }
    if narrow {
        out.push(pair(scissor[0], scissor[1]));
    }
}

/// `command` squeezed about the middle of the picture, if it can be.
fn squeezed(command: &[u32], state: &State, picture: (i32, i32)) -> Option<Box<[u32]>> {
    let mut new: Box<[u32]> = command.into();
    let op = opcode(command);
    if TRIANGLES.contains(&op) {
        for x in [2, 4, 6] {
            let moved = (3 * i64::from(command[x].cast_signed())
                + (i64::from(picture.0 + picture.1) << 13))
                / 4;
            new[x] = moved as u32;
            new[x + 1] = (3 * i64::from(command[x + 1].cast_signed()) / 4) as u32;
        }
        let steeper = |slope: u32| {
            let slope = i64::from(slope.cast_signed()) * 4 / 3;
            slope.clamp(i32::MIN.into(), i32::MAX.into()) as u32
        };
        let mut at = 8;
        for has in [op & 4, op & 2] {
            if has == 0 {
                continue;
            }
            for (whole, part) in [(at + 2, at + 6), (at + 3, at + 7)] {
                let high = steeper(command[whole] & 0xffff_0000 | command[part] >> 16);
                let low = steeper(command[whole] << 16 | command[part] & 0xffff);
                new[whole] = high & 0xffff_0000 | low >> 16;
                new[part] = high << 16 | low & 0xffff;
            }
            at += 16;
        }
        if op & 1 != 0 {
            new[at + 1] = steeper(command[at + 1]);
        }
        return Some(new);
    }
    let cycle = state.cycle();
    let area = rectangle(command, cycle);
    let left = squeeze_edge(area.left, picture);
    let mut right = squeeze_edge(area.right, picture);
    if area.right - area.left >= 4 {
        right = right.max(left + 4);
    }
    if right <= left {
        return None;
    }
    let end = if op == FILL && cycle >= COPY_CYCLE {
        right - 4
    } else {
        right
    };
    new[0] = command[0] & !0xff_f000 | (end as u32) << 12;
    new[1] = command[1] & !0xff_f000 | (left as u32) << 12;
    if op == FILL {
        return Some(new);
    }
    // Texels per pixel grow as pixels go. The first pixel's center moves too.
    let halves = |word: u32| (i32::from((word >> 16) as i16), i32::from(word as i16));
    let (s, t) = halves(command[2]);
    let (down_s, down_t) = halves(command[3]);
    let grow = |step: i32| {
        let step = if cycle == COPY_CYCLE { step / 4 } else { step };
        let grown = (step * area.width() + (right - left) / 2) / (right - left);
        // Steps have ten fraction bits and positions five.
        (grown.clamp(-0x8000, 0x7fff), (grown - step) / 64)
    };
    let word = |high: i32, low: i32| (high as u32) << 16 | low as u32 & 0xffff;
    if op == RECTANGLE {
        let (step, shift) = grow(down_s);
        new[2] = word(s + shift, t);
        new[3] = word(step, down_t);
        if cycle == COPY_CYCLE {
            // The last line is inside when copying, and lines are whole.
            new[0] = new[0] & !0xfff | area.bottom.min(0xfff) as u32;
            new[1] = new[1] & !0xfff | area.top as u32;
        }
    } else {
        if cycle == COPY_CYCLE {
            return None;
        }
        let (step, shift) = grow(down_t);
        new[2] = word(s, t + shift);
        new[3] = word(down_s, step);
    }
    Some(new)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(high: u32, low: u32) -> Box<[u32]> {
        Box::new([high, low])
    }

    fn image(address: u32) -> Box<[u32]> {
        pair(0xff10_013f, address)
    }

    /// A rectangle between pixels, one texel to a pixel.
    fn texture(left: u32, top: u32, right: u32, bottom: u32) -> Box<[u32]> {
        let corner = |x: u32, y: u32| x << 14 | y << 2;
        Box::new([
            0xe400_0000 | corner(right, bottom),
            corner(left, top),
            0,
            0x0400_0400,
        ])
    }

    const FULL: [u32; 2] = [0xe900_0000, 0];
    const ONE_CYCLE: [u32; 2] = [0xef00_0000, 0];
    const WITH_DEPTH: [u32; 2] = [0xef08_0000, 0x30];

    /// The start of a picture and a scene of 100 triangles.
    fn scene() -> Vec<Box<[u32]>> {
        let mut list = vec![
            pair(0xfe00_0000, 0x10_0000),
            image(0x20_0000),
            pair(0xed00_0000, 320 << 14 | 240 << 2),
            WITH_DEPTH.into(),
        ];
        list.extend((0..100).map(|_| vec![0x0800_0000; 8].into()));
        list
    }

    fn reshape(layer: &mut Layer, commands: Vec<Box<[u32]>>) -> Vec<Box<[u32]>> {
        let mut capture = RdpCapture {
            commands,
            ..RdpCapture::default()
        };
        layer.reshape(&mut capture, true);
        capture.commands
    }

    /// Left and right edges, in pixels, of the rectangles in a list.
    fn rectangles(commands: &[Box<[u32]>]) -> Vec<(u32, u32)> {
        commands
            .iter()
            .filter(|command| matches!(opcode(command), RECTANGLE | FILL))
            .map(|command| (command[1] >> 14 & 0x3ff, command[0] >> 14 & 0x3ff))
            .collect()
    }

    #[test]
    fn only_what_follows_the_scene_is_squeezed() {
        let mut list = vec![image(0x20_0000), ONE_CYCLE.into(), texture(16, 8, 48, 24)];
        list.extend(scene());
        list.extend([ONE_CYCLE.into(), texture(16, 8, 48, 24), FULL.into()]);
        let list = reshape(&mut Layer::default(), list);
        // 16 is 144 left of the middle, and three quarters of that is 108.
        assert_eq!(rectangles(&list), [(16, 48), (52, 76)]);
        let last = &list[list.len() - 2];
        // 32 texels now fill 24 pixels, from a sixth of a texel in.
        assert_eq!(last[2..], [0x0005_0000, 0x0555_0400]);
    }

    #[test]
    fn what_spans_the_picture_stays_with_what_lies_on_it() {
        let mut list = scene();
        list.extend([
            ONE_CYCLE.into(),
            texture(0, 200, 160, 220),
            texture(160, 200, 320, 220),
            texture(0, 220, 320, 240),
            texture(40, 209, 80, 231),
            pair(0xf600_0000 | 320 << 14 | 30 << 2, 0),
            texture(40, 10, 80, 20),
            FULL.into(),
        ]);
        let list = reshape(&mut Layer::default(), list);
        // Text on a painted bar must fit the bar. A plain one says nothing.
        assert_eq!(
            rectangles(&list),
            [
                (0, 160),
                (160, 320),
                (0, 320),
                (40, 80),
                (0, 320),
                (70, 100)
            ]
        );
    }

    #[test]
    fn a_picture_may_end_in_a_later_list() {
        let mut layer = Layer::default();
        let mut list = scene();
        list.extend([ONE_CYCLE.into(), texture(16, 8, 48, 24), FULL.into()]);
        reshape(&mut layer, list);
        let mut list = scene();
        list[1] = image(0x24_0000);
        let after = list.split_off(60);
        reshape(&mut layer, list);
        let mut list = after;
        list.push(ONE_CYCLE.into());
        list.push(texture(16, 8, 48, 24));
        assert_eq!(rectangles(&reshape(&mut layer, list)), [(52, 76)]);
        let list = vec![texture(16, 8, 48, 24), FULL.into()];
        assert_eq!(rectangles(&reshape(&mut layer, list)), [(52, 76)]);
    }

    #[test]
    fn a_copy_becomes_an_ordinary_rectangle_and_the_state_returns() {
        let copy = [0xef20_8000, 1];
        let mut list = scene();
        let mut rectangle = texture(16, 8, 47, 23);
        rectangle[3] = 0x1000_0400;
        list.extend([
            pair(0xfc12_3456, 0x789a_bcde),
            copy.into(),
            rectangle,
            FULL.into(),
        ]);
        let mut capture = RdpCapture {
            submission_boundaries: vec![2, list.len() - 1],
            commands: list,
            incomplete: false,
        };
        Layer::default().reshape(&mut capture, true);
        let list = capture.commands;
        let at = list.iter().position(|command| opcode(command) == RECTANGLE);
        let at = at.expect("the rectangle");
        assert_eq!(list[at - 3][0] >> 20 & 3, 0);
        // The last pixel and line were inside, and are outside now.
        assert_eq!(
            list[at][..2],
            [0xe400_0000 | 76 << 14 | 24 << 2, 52 << 14 | 8 << 2]
        );
        assert_eq!(list[at][3], 0x0555_0400);
        assert_eq!(
            list[at + 1..],
            [
                pair(0x2700_0000, 0),
                copy.into(),
                pair(0xfc12_3456, 0x789a_bcde),
                pair(0x3900_0000, 0),
                FULL.into(),
            ]
        );
        assert_eq!(capture.submission_boundaries, [2, list.len() - 1]);
    }

    #[test]
    fn a_screen_without_a_scene_stays() {
        let mut layer = Layer::default();
        for address in [0x20_0000, 0x24_0000] {
            let mut list = scene();
            list[1] = image(address);
            list.extend([ONE_CYCLE.into(), texture(16, 8, 48, 24), FULL.into()]);
            assert_eq!(rectangles(&reshape(&mut layer, list)), [(52, 76)]);
        }
        for address in [0x20_0000, 0x24_0000, 0x20_0000, 0x20_0000] {
            let clear = [
                pair(0xef30_0000, 0),
                pair(0xf600_0000 | 319 << 14 | 239 << 2, 0),
            ];
            let mut list = vec![image(address)];
            list.extend(clear);
            list.extend([ONE_CYCLE.into(), texture(16, 8, 48, 24), FULL.into()]);
            assert_eq!(rectangles(&reshape(&mut layer, list)), [(0, 319), (16, 48)]);
        }
    }

    #[test]
    fn what_was_hidden_beside_the_picture_stays_hidden() {
        let mut list = scene();
        list.extend([
            ONE_CYCLE.into(),
            texture(325, 8, 365, 24),
            texture(300, 8, 340, 24),
            FULL.into(),
        ]);
        let list = reshape(&mut Layer::default(), list);
        assert_eq!(rectangles(&list), [(325, 365), (265, 295)]);
        let scissors: Vec<_> = list
            .iter()
            .filter(|command| opcode(command) == SCISSOR)
            .map(|command| (command[0] >> 14 & 0x3ff, command[1] >> 14 & 0x3ff))
            .collect();
        assert_eq!(scissors, [(0, 320), (40, 280), (0, 320)]);
    }

    #[test]
    fn plain_triangles_join_through_each_other() {
        // The left one touches the text only through the right one.
        let plain = |left: u32, right: u32| -> Box<[u32]> {
            let (lines, x) = (24 << 2, |x: u32| x << 16);
            Box::new([
                0x0880_0000 | lines,
                lines << 16 | 8 << 2,
                x(right),
                0,
                x(left),
                0,
                x(right),
                0,
            ])
        };
        let mut list = scene();
        list.extend([
            ONE_CYCLE.into(),
            plain(16, 36),
            plain(36, 56),
            plain(200, 220),
            texture(50, 8, 90, 24),
            FULL.into(),
        ]);
        let list = reshape(&mut Layer::default(), list);
        let lefts: Vec<_> = list[list.len() - 5..list.len() - 2]
            .iter()
            .map(|command| command[4] >> 16)
            .collect();
        assert_eq!(lefts, [52, 67, 200]);
    }

    #[test]
    fn a_flat_triangle_moves_with_its_colors() {
        let mut triangle = vec![0; 24];
        triangle[0] = 0x0c80_0000 | 40 << 2;
        triangle[1] = 40 << 18;
        triangle[2] = 48 << 16;
        triangle[4] = 16 << 16;
        triangle[5] = 0x0001_0000;
        triangle[6] = 48 << 16;
        // Red grows by 3 a pixel, and falls by 1.5 along the edge.
        triangle[10] = 3 << 16;
        triangle[16] = 0xfffe_0000;
        triangle[20] = 0x8000_0000;
        let state = State {
            color: [0xff10_013f, 0],
            ..State::default()
        };
        let new = squeezed(&triangle, &state, (0, 4 * 320)).expect("a triangle");
        assert_eq!([new[2], new[4], new[5]], [76 << 16, 52 << 16, 0xc000]);
        assert_eq!(new[10], 4 << 16);
        assert_eq!(new[16..], triangle[16..]);
    }
}
