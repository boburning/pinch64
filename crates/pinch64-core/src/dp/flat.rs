// SPDX-License-Identifier: GPL-3.0-or-later
//! Adjust the renderer's copy only after the DPC has charged the original
//! commands. All positions below are in quarter pixels unless noted.

use super::{RdpCapture, RdpCommands};
use std::collections::VecDeque;

#[derive(Clone, Copy, PartialEq)]
struct Screen {
    origin: u32,
    width: u32,
    columns: u32,
    size: u32,
    rows: u32,
    changes: u8,
    idle: u16,
}

impl Screen {
    /// Other images have been shown for a while. Its memory may hold
    /// something else by now, or it may be a third buffer that the game
    /// only needs when a picture is late.
    fn stale(&self) -> bool {
        self.changes >= 8 || self.idle >= 300
    }
}

/// Normalize whole-row offsets into the origin. Two fields separated by
/// exactly one row cover consecutive pairs even for a fractional step.
#[derive(Clone, Copy)]
struct Field {
    screen: Screen,
    step: u32,
    fraction: u32,
    paired: bool,
}

#[derive(Default, Clone, Copy)]
struct State {
    color: [u32; 2],
    depth: u32,
    clip: [u32; 2],
    mode: [u32; 2],
    fill: u32,
    combine: [u32; 2],
    blend: [u32; 2],
    fog: u32,
    sizes: [Option<[u32; 2]>; 8],
}

fn op(c: &[u32]) -> u32 {
    (c[0] >> 24) & 63
}
fn x(word: u32) -> u32 {
    (word >> 12) & 4095
}
fn with_x(word: u32, x: u32) -> u32 {
    (word & !0xfff000) | (x.min(4095) << 12)
}
fn squeezed(x: u32, width: u32) -> u32 {
    (3 * x + width * 2 + 2) / 4
}
fn edge(x: u32, width: u32) -> u32 {
    let value = squeezed(x, width);
    if x.is_multiple_of(4) {
        (value + 2) & !3
    } else {
        value
    }
}

impl State {
    fn observe(&mut self, c: &[u32]) {
        let pair = [c[0], c[1]];
        match op(c) {
            0x3f => self.color = pair,
            0x3e => self.depth = c[1] & 0xffffff,
            0x2d => self.clip = pair,
            0x2f => self.mode = pair,
            0x37 => self.fill = pair[1],
            0x38 => self.fog = pair[1],
            0x39 => self.blend = pair,
            0x3c => self.combine = pair,
            0x30 | 0x32..=0x34 => {
                // The pinned renderer also sets these on empty loads.
                self.sizes[(c[1] >> 24 & 7) as usize] = Some([0x32000000 | c[0] & 0xffffff, c[1]]);
            }
            _ => {}
        }
    }
    fn width(self) -> u32 {
        (self.color[0] & 1023) + 1
    }
    // A letterboxed or inset picture may have a clear slightly narrower
    // than the framebuffer. Small HUD windows are not picture edges.
    fn spans(self, l: u32, r: u32) -> bool {
        let w = self.width();
        let [left, right] = self.clip.map(x);
        (l <= w / 5 && r >= 4 * w - w / 5)
            || (right.saturating_sub(left) * 4 >= 13 * w && l <= left && r >= right)
    }

    // An inset screen ends at its scissor. Do not add another five
    // percent to the inset: a menu model could then qualify as a scene.
    fn reaches(self, left: i64, right: i64) -> [bool; 2] {
        let w = i64::from(self.width());
        let [l, r] = self.clip.map(|v| i64::from(x(v)) / 4);
        [left <= l.max(w / 20), right >= r.min(w - w / 20)]
    }

    // A partial color fill can itself be the artwork. Depth clears
    // and screen-wide clears between two pictures carry no evidence.
    fn artwork(self, c: &[u32]) -> bool {
        matches!(op(c), 8..=15 | 0x24 | 0x25)
            || (op(c) == 0x36
                && self.color[1] & 0xffffff != self.depth
                && !self.spans(x(c[1]), x(c[0]) + if self.cycle() >= 2 { 4 } else { 0 }))
    }

    // Half as many lines as a low resolution row has pixels. Wider
    // pictures often keep the same 240 lines.
    fn tall(self) -> u32 {
        2 * self.width().min(320)
    }

    fn cycle(self) -> u32 {
        (self.mode[0] >> 20) & 3
    }
    // Preserve the scene for one-line letterbox borders and standard
    // pixel-alpha fades. FORCE_BL and IM_RD alone also allow replacement.
    fn frames_scene(self, c: &[u32]) -> bool {
        // Borders can be inside the picture. Fill mode includes the last row.
        if self.cycle() == 3 && (c[0] & 0xffc) == (c[1] & 0xffc) {
            return true;
        }
        let mode = self.mode[1];
        mode & 0x4040 == 0x4040
            && match self.cycle() {
                0 => mode & 0xcccc0000 == 0x00400000,
                1 => mode & 0x33330000 == 0x00100000,
                _ => false,
            }
    }

    /// A fade is often two blended, untextured triangles, each reaching
    /// all four edges. Moving them leaves the previous scene at the sides.
    /// A thin vertical mask over a scene must stay on its original edge too.
    fn screen_overlay(self, c: &[u32], scene: bool) -> bool {
        let top = self.clip[0] & 4095;
        let bottom = self.clip[1] & 4095;
        let w = self.width();
        // Require a screen-sized window, not just a clipped HUD element.
        if bottom - top < self.tall() || !self.spans(x(self.clip[0]), x(self.clip[1])) {
            return false;
        }
        // The frame can include a top and bottom border. Match the active
        // picture even when the fade stops at those borders.
        let margin = (bottom - top) / 10;
        let fade = match op(c) {
            8 | 9 | 12 | 13 => true,
            // A texture may be set up but unused, or so large that the
            // triangle alone hides everything. Parts of a textured wipe
            // must move together instead.
            10 | 11 | 14 | 15 => self.oversized(c) && (self.textureless() || self.hides_all(c)),
            _ => false,
        };
        if fade && self.mode[1] & 0x4000 != 0 {
            let y = |v: u32| (v as i32) << 18 >> 18;
            let (yh, yl) = (y(c[1]), y(c[0]));
            if yh > (top + margin) as i32 || yl < (bottom - margin) as i32 {
                return false;
            }
            let (left, right) = triangle_extent(c, i32::MIN, i32::MAX);
            return self.reaches(left, right) == [true, true];
        }
        scene
            && matches!(op(c), 0x24 | 0x25 | 0x36)
            && (c[1] & 4095) <= top + margin
            && (c[0] & 4095) >= bottom - margin
            && (x(c[0]) <= x(self.clip[0]) + w / 4 || x(c[1]) + w / 4 >= x(self.clip[1]))
    }

    fn triangle_rows(self, c: &[u32]) -> [u32; 2] {
        let y = |v: u32| ((v as i32) << 18 >> 18).max(0) as u32;
        [
            (y(c[1]).max(self.clip[0] & 4095) + 3) & !3,
            y(c[0]).min(self.clip[1] & 4095) & !3,
        ]
    }

    // An oversized translucent shade can be clipped into a fan and
    // published one triangle at a time. Recognize each broad corner
    // piece independently, even before the central triangle arrives.
    fn shade_corner(self, c: &[u32]) -> bool {
        if self.mode[1] & 0x4040 != 0x4040 || !matches!(op(c), 8 | 9 | 12 | 13) {
            return false;
        }
        let [l, r] = self.clip.map(|v| i64::from(x(v) / 4));
        let [top, bottom] = self.clip.map(|v| (v & 4095) as i32);
        if !self.spans(x(self.clip[0]), x(self.clip[1])) || bottom - top < self.tall() as i32 {
            return false;
        }
        let (left, right) = triangle_extent(c, i32::MIN, i32::MAX);
        let y = |word: u32| (word as i32) << 18 >> 18;
        let (first, last) = (y(c[1]), y(c[0]));
        // Clipping ends a shade at the screen. A wipe goes past it.
        if right <= left || left < l - 2 || right > r + 2 {
            return false;
        }
        let wide = right.min(r) - left.max(l);
        let tall = last.min(bottom) - first.max(top);
        wide > 0
            && tall > 0
            && (left <= l || right >= r)
            && (first <= top || last >= bottom)
            && (wide >= r - l
                || tall >= bottom - top
                || (2 * wide >= r - l && 2 * tall >= bottom - top))
    }

    // Outside two-cycle mode only the second set of inputs counts.
    // Inputs 1 and 2 are texels, the color multiplier has their alpha
    // as 8 and 9.
    fn textureless(self) -> bool {
        let [h, l] = self.combine;
        self.cycle() != 1
            && !matches!(h & 31, 1 | 2 | 8 | 9)
            && [(h >> 5) & 15, (l >> 24) & 15]
                .iter()
                .all(|v| !matches!(v, 1 | 2))
            && [21, 18, 6, 3, 0]
                .iter()
                .all(|at| !matches!((l >> at) & 7, 1 | 2))
    }

    // Triangles are convex: the first and the last row decide.
    fn hides_all(self, c: &[u32]) -> bool {
        let [l, r] = self.clip.map(|v| i64::from(x(v) / 4));
        let [top, bottom] = self.clip.map(|v| (v & 4095) as i32);
        [(top, top + 1), (bottom - 1, bottom)]
            .iter()
            .all(|&(a, b)| {
                let (left, right) = triangle_extent(c, a, b);
                left <= l && right >= r
            })
    }

    // A wipe reaches far past the screen, so it still covers both sides
    // once squeezed. Only a squeezed window would cut it off there.
    fn oversized(self, c: &[u32]) -> bool {
        if !self.spans(x(self.clip[0]), x(self.clip[1])) {
            return false;
        }
        let (left, right) = triangle_extent(c, i32::MIN, i32::MAX);
        let [l, r] = self.clip.map(|v| i64::from(x(v) / 4));
        let w = i64::from(self.width());
        // Small parts past the edge belong to a panel sliding in.
        right > left && right - left >= w / 3 && (left < l - w / 8 || right > r + w / 8)
    }

    /// A game may draw 240 lines but scan just the middle 237.
    /// Intersect with the observed rows before emitting *any* drawing.
    /// Never move a depth write or use width alone to identify a target.
    /// Only a camera's scene shows that a stale image is a screen again.
    fn visible(mut self, screens: &VecDeque<Screen>, scene: bool) -> Option<Self> {
        let base = self.color[1] & 0xffffff;
        let size = (self.color[0] >> 19) & 3;
        if base == self.depth
            || self.color[0] & 0xe00000 != 0
            || self.clip[0] == 0
            || x(self.clip[1]) > self.width() * 4
            || self.mode[0] == 0
            || self.mode[1] & 0x20 != 0
        {
            return None;
        }
        for s in screens.iter().filter(|s| scene || !s.stale()) {
            let stride = s.width * (1 << (s.size - 1));
            let Some(skip) = s.origin.checked_sub(base) else {
                continue;
            };
            if s.width != self.width()
                || s.size != size
                || !skip.is_multiple_of(stride)
                || skip > 4 * stride
            {
                continue;
            }
            let start = skip / stride;
            let top = (self.clip[0] & 4095).max(start * 4);
            let bottom = (self.clip[1] & 4095).min((start + s.rows) * 4);
            if bottom <= top {
                return None;
            }
            self.clip[0] = (self.clip[0] & !4095) | top;
            let right = x(self.clip[1]).min(4 * s.columns);
            if right <= x(self.clip[0]) {
                return None;
            }
            self.clip[1] = with_x(self.clip[1] & !4095, right) | bottom;
            return Some(self);
        }
        None
    }
}

#[derive(Clone, Default)]
pub(super) struct Layer {
    pub(super) edge: bool,
    pub(super) camera: Vec<bool>,
    screens: VecDeque<Screen>,
    previous: Option<Field>,
    pending: Runs,
    pages: Pages,
    backdrop: Backdrop,
    state: State,
    scene: bool,
    synced_scene: bool,
    // Only a camera renews the allowance for a dormant back buffer.
    // A slow picture can straddle a fence and scans of the front buffer.
    late_scans: u8,
    // A list has ended since the last scanout, and how many scanouts had one.
    pub(super) finished: bool,
    lists: u8,
    // Rows of a screen-wide opaque layer left in place on this image.
    background: Option<[u32; 2]>,
}

impl Layer {
    pub(super) fn from_state(rdp: &super::RdpState) -> Self {
        let mut layer = Self::default();
        for (slot, &word) in rdp.words.iter().enumerate() {
            if rdp.framed & (1 << slot) != 0 {
                layer.state.observe(&[(word >> 32) as u32, word as u32]);
            }
        }
        layer
    }

    /// True once, when what the guest had queued before this layer existed
    /// has surely been drawn. Games queue at most a few pictures, and the
    /// microcode loads the camera again for each. Some end several lists per
    /// picture, so count the scanouts that follow one, with a wide margin.
    pub(super) fn outlived_old_lists(&mut self) -> bool {
        const SCANOUTS: u8 = 8;
        if !std::mem::take(&mut self.finished) || self.lists == SCANOUTS {
            return false;
        }
        self.lists += 1;
        self.lists == SCANOUTS
    }

    pub(super) fn shown(&mut self, vi: [u32; 14], ram: usize) {
        self.late_scans = self.late_scans.saturating_sub(1);
        self.pending = Runs::default();
        let (size, origin, width) = (vi[0] & 3, vi[1], vi[2]);
        // Match VideoInterface::decode_vi_registers in the pinned
        // paraLLEl-RDP. Decline cropped starts and horizontal offsets.
        let (h_offset, v_offset, v_end) = if vi[6] & 1023 > 550 {
            (128, 44, 621)
        } else {
            (108, 34, 515)
        };
        let start = |v: u32| (v >> 16) & 1023;
        let h = start(vi[9]);
        let v = start(vi[10]);
        let horizontal = (vi[9] & 1023).min(h_offset + 640).saturating_sub(h);
        let vertical = (vi[10] & 1023).min(v_end).saturating_sub(v) / 2;
        let samples = |count: u32, scale: u32| {
            let step = scale & 4095;
            let bias = (scale >> 16) & 4095;
            if count == 0 || step == 0 || step > 1024 || bias >= 1024 {
                0
            } else {
                1 + (bias + (count - 1) * step) / 1024
            }
        };
        // VI fixed-point scaling can end a column before the stride.
        // Keep stride for address matching and cap even side fills at
        // the last pixel actually sampled.
        let columns = samples(horizontal, vi[12]).min(width);
        let step = vi[13] & 4095;
        let bias = (vi[13] >> 16) & 4095;
        self.backdrop.gauges.scan(width);
        let paired = step > 1024 && vi[0] & 0x40 != 0;
        // vi_scale.frag interpolates with bits 5..9 of the fraction,
        // except in replicate mode. At steps up to 2048 - 32, a jump
        // of two rows requires a fraction of at least 32 on the earlier
        // sample. Its second tap therefore covers the intervening row.
        // Never extend past the last primary tap.
        let filtered = !paired && (1025..=2016).contains(&step) && vi[0] & 0x300 != 0x300;
        let previous = self.previous.take().filter(|p| p.paired == paired);
        let rows = if (filtered || paired && step <= 2048) && vertical > 0 {
            1 + ((bias % 1024) + (vertical - 1) * step) / 1024
        } else {
            samples(vertical, vi[13])
        };
        if size < 2
            || origin == 0
            || !origin.is_multiple_of(1 << (size - 1))
            || !(200..=1023).contains(&width)
            || rows == 0
            || h < h_offset
            || v < v_offset
            || columns + 1 < width
            || origin + (rows + bias / 1024) * width * (1 << (size - 1)) > ram as u32
        {
            self.synced_scene = false;
            self.background = None;
            self.late_scans = 0;
            self.screens.clear();
            self.backdrop = Backdrop::default();
            self.pages = Pages::default();
            return;
        }
        let stride = width * (1 << (size - 1));
        let mut screen = Screen {
            size,
            origin: origin + bias / 1024 * stride,
            width,
            columns,
            rows,
            changes: 0,
            idle: 0,
        };
        let fraction = bias % 1024;
        self.previous = Some(Field {
            screen,
            step,
            fraction,
            paired,
        });
        // A loading screen may stay up while another image is being
        // drawn in pieces. Count changes of source, not repeated scans.
        // Dormant images also turn stale after a long stationary display.
        let changed = previous.is_none_or(|p| p.screen.origin != screen.origin);
        self.screens.retain_mut(|known| {
            if previous.is_none_or(|p| p.step != step) || known.width != width || known.size != size
            {
                return false;
            }
            // Some games switch to showing A's even field and B's odd
            // field every frame. Either parity can refresh a *proven*
            // pair, never create one or increase its extent.
            if paired
                && !known.stale()
                && (screen.origin == known.origin || screen.origin == known.origin + stride)
                && rows + 1 >= known.rows
                && columns >= known.columns
            {
                known.changes = 0;
                known.idle = 0;
            } else {
                known.changes = known.changes.saturating_add(u8::from(changed));
                known.idle = known.idle.saturating_add(1);
            }
            true
        });
        // A single parity can keep an older pair current. Prefer it
        // over a dormant overlapping pair, both for lookup and eviction.
        self.screens.make_contiguous().sort_by_key(Screen::stale);
        // A scan of the front buffer can fall between a scene's fence
        // and its panel in the back buffer. Keep these hints only while
        // that other image remains known. Allow the four rows accepted
        // by visible() and one more for the second interlaced field.
        let drawn = self.state.color[1] & 0xffffff;
        let close = |s: &Screen| s.origin.abs_diff(drawn) <= 4 * stride;
        let displayed = screen.origin.abs_diff(drawn) <= 5 * stride;
        if displayed || !self.screens.iter().any(close) {
            self.late_scans = 0;
        }
        if displayed || !self.screens.iter().any(|s| !s.stale() && close(s)) {
            if self.late_scans == 0 {
                self.synced_scene = false;
            }
            self.background = None;
        }
        if paired {
            let Some(other) = previous else { return };
            let first = other.screen;
            if other.step != step
                || other.fraction != bias % 1024
                || first.width != width
                || first.size != size
                || first.origin.abs_diff(screen.origin) != stride
            {
                return;
            }
            // Each source row in the shorter field has its neighbour
            // in the other field. Successive pairs advance at most two.
            screen.origin = screen.origin.min(first.origin);
            screen.rows = rows.min(first.rows) + 1;
            screen.columns = columns.min(first.columns);
        }
        self.screens.retain(|s| s.origin != screen.origin);
        self.screens.push_front(screen);
        self.screens.truncate(6);
    }
    pub(super) fn reshape(&mut self, capture: &mut RdpCapture, rdp: &super::RdpState) {
        let mut camera = std::mem::take(&mut self.camera);
        if capture.incomplete || camera.len() != capture.commands.len() {
            *self = Self::from_state(rdp);
            return;
        }
        let unchanged = backdrops(capture, &camera, self.state, &mut self.backdrop);
        let mut out = RdpCommands::default();
        // The host may drain each submission immediately or group them
        // in one capture. Keep the same tile evidence in either case.
        let mut menu = Menu {
            runs: std::mem::take(&mut self.pending),
            barred: None,
        };
        let mut boundaries = capture.submission_boundaries.iter_mut().peekable();
        for (index, c) in capture.commands.iter().enumerate() {
            while let Some(b) = boundaries.next_if(|b| **b == index) {
                // The last tile still supplies the entire row interval
                // to RdpFootprint::draw. Carry only the adjoining strip,
                // never earlier side fills or any commands across passes.
                menu.barred = None;
                *b = out.len();
            }
            let state = &mut self.state;
            if op(c) == super::SYNC_FULL || (op(c) == 0x3f && state.color != c[..2]) {
                self.pages.finish(state.width());
                if op(c) == 0x3f {
                    self.background = None;
                }
            }
            if op(c) == 0x3f && state.color != c[..2] {
                self.late_scans = 0;
            }
            // A game may filter its finished scene in place, through
            // another format of the same image.
            if op(c) == 0x3f && state.color[1] != c[1] {
                self.scene = false;
                self.synced_scene = false;
            }
            if matches!(op(c), super::SYNC_FULL | 0x3e)
                || (op(c) == 0x3f && state.color != c[..2])
                || (op(c) == 0x2d && state.clip != c[..2])
            {
                menu = Menu::default();
            }
            state.observe(c);
            let w = state.width();
            let tri = matches!(op(c), 8..=15);
            self.pages.drew |= state.artwork(c);
            if tri && camera[index] {
                menu = Menu::default();
                self.pages = Pages::default();
                self.scene = true;
                self.late_scans = 8;
            }
            if op(c) == super::SYNC_FULL {
                // Edge masks can be submitted after the camera's fence.
                // Never carry this hint past another fence, display of this image or clear.
                self.synced_scene = self.scene;
                self.scene = false;
            }
            if !(tri || matches!(op(c), 0x24 | 0x25 | 0x36)) || (tri && camera[index]) {
                out.push(c);
                continue;
            }
            // A late picture is a slow one. Its panels may follow the
            // scene's fence, and other buffers are shown in between.
            // A clear starts something else. A fade or the thin border
            // of a letterboxed scene does not.
            if op(c) == 0x36
                && !state.frames_scene(c)
                && state.spans(x(c[1]), x(c[0]) + if state.cycle() >= 2 { 4 } else { 0 })
            {
                self.late_scans = 0;
            }
            let current = state.visible(&self.screens, false);
            let late = self.late_scans > 0 && (self.scene || self.synced_scene);
            let Some(visible) = current.or_else(|| {
                if late {
                    state.visible(&self.screens, true)
                } else {
                    None
                }
            }) else {
                menu = Menu::default();
                out.push(c);
                continue;
            };
            if unchanged[index] {
                menu = Menu::default();
                out.push(c);
                continue;
            }
            let scene = self.scene || self.synced_scene;
            let oversized = scene && tri && visible.oversized(c);
            let overlay = visible.screen_overlay(c, scene)
                || (self.scene && !oversized && visible.shade_corner(c));
            if (overlay || op(c) == 0x36 && visible.spans(x(c[1]), x(c[0])))
                && state.mode[1] & 0x4000 != 0
                && state.cycle() < 2
                && menu.clip_fade(*state, c, &mut out)
            {
                continue;
            }
            if overlay {
                // A wide gradient already colors the sides. Later
                // panels should not erase it. A blended fade reading
                // the old image gives no such evidence.
                if tri && visible.mode[1] & 0x40 == 0 {
                    self.background = Some(visible.triangle_rows(c));
                }
                out.push(c);
                continue;
            }
            let mut piece = c.to_vec();
            if tri {
                menu.runs = Runs::default();
                if !self.scene && !self.synced_scene && op(c) & 1 == 0 && visible.cycle() < 2 {
                    let [top, bottom] = visible.triangle_rows(c);
                    let backed = self
                        .background
                        .is_some_and(|[a, b]| a <= top && bottom <= b);
                    if bottom > top && !backed {
                        let (l, r) = triangle_extent(c, top as i32, bottom as i32);
                        let strip = Strip {
                            rows: [top, bottom],
                            left: l.clamp(0, 1023) as u32 * 4,
                            right: r.clamp(0, 1023) as u32 * 4,
                        };
                        // Never join bounding boxes: only one spanning
                        // triangle can supply its own draw footprint.
                        if strip.spans(visible) {
                            menu.tile(visible, strip, &mut self.pages, &mut out);
                        }
                    }
                }
                triangle(&mut piece, w);
            } else {
                let inclusive = state.cycle() >= 2;
                let l = x(c[1]);
                let r = x(c[0]) + if inclusive { 4 } else { 0 };
                let spans = visible.spans(l, r);
                // Keep clears, fades and scenery reaching both sides.
                if r <= l
                    || (spans && (op(c) == 0x36 || self.scene))
                    || !rectangle(&mut piece, w, state.cycle())
                {
                    if op(c) == 0x36 && spans {
                        self.synced_scene = false;
                        self.background = None;
                        menu = Menu::default();
                    }
                    out.push(c);
                    continue;
                }
                // A dormant destination can receive its own HUD but
                // never infer new side fills from a post-fence copy.
                if op(c) != 0x36 && !self.scene && current.is_some() {
                    menu.tile(
                        visible,
                        Strip::new(visible, c, l, r),
                        &mut self.pages,
                        &mut out,
                    );
                } else {
                    menu.runs = Runs::default();
                }
            }
            if oversized {
                out.push(&visible.clip);
            } else {
                out.push(&visible.clip.map(|word| with_x(word, squeezed(x(word), w))));
            }
            if op(c) == 0x24 && state.cycle() == 2 {
                copy_scaled(*state, &piece, &mut out);
            } else if op(c) == 0x24
                && let Some(samples) = cutout(*state, c, &piece)
            {
                draw_cutout(*state, samples, &mut out);
            } else if op(c) == 0x24
                && state.cycle() == 0
                && state.mode[0] & 0x2c00 == 0x0c00
                && state.mode[1] & 1 == 0
                && ((piece[3] >> 16) as i16).unsigned_abs() > 1024
            {
                // Point samples skip whole columns when shrinking a bitmap.
                // Use the configured bilinear filter for this draw only.
                // Keep hard alpha tests and copy cycles on their own paths.
                out.push(&[0x27000000, 0]);
                out.push(&[state.mode[0] | 0x2000, state.mode[1]]);
                out.push(&piece);
                out.push(&[0x27000000, 0]);
                out.push(&state.mode);
            } else {
                out.push(&piece);
            }
            out.push(&state.clip);
        }
        for b in boundaries {
            *b = out.len();
        }
        self.pending = menu.runs;
        capture.commands = out;
        camera.clear();
        self.camera = camera;
    }
}

/// Active horizontal extent in whole pixels, over a quarter-line interval.
fn triangle_extent(c: &[u32], top: i32, bottom: i32) -> (i64, i64) {
    let y = |v: u32| (v as i32) << 18 >> 18;
    let (yh, ym, yl) = (y(c[1]), y(c[1] >> 16), y(c[0]));
    // Match the RDP's signed 28-bit edges and slopes per quarter
    // line. XL is unused for a flat bottom, XM for a flat top.
    let signed = |v: u32| i64::from(((v as i32) << 4 >> 4) >> 1);
    let (mut left, mut right) = (i64::MAX, i64::MIN);
    let mut edge = |i: usize, base: i32, start: i32, end: i32| {
        let start = start.max(top);
        let end = end.min(bottom);
        if start < end {
            for line in [start, end - 1] {
                let x = signed(c[i]) + i64::from(line - base) * signed(c[i + 1] >> 2);
                left = left.min(x >> 15);
                right = right.max(x >> 15);
            }
        }
    };
    edge(4, yh & !3, yh, yl);
    edge(6, yh & !3, yh, ym.min(yl));
    edge(2, ym, ym.max(yh), yl);

    (left, right)
}

// A dial can mix ordinary lettering with pieces we cannot move:
// depth writes and triangles from an inset camera. Keep the connected
// parts wide together. A later submission may contain the fixed part,
// so use only the last completed picture to decide, even when batched.
#[derive(Clone, Default)]
struct Gauges {
    fixed: Vec<Strip>,
    movable: Vec<Strip>,
    previous: Vec<Strip>,
    width: u32,
    overflow: bool,
    scans: u8,
}

impl Gauges {
    // Never carry a layout through a mode change or a long idle display.
    fn scan(&mut self, width: u32) {
        self.scans += 1;
        if self.scans >= 8 || self.width != width {
            *self = Self::default();
        }
    }

    fn observe(&mut self, state: State, c: &[u32], camera: bool) -> bool {
        let w = state.width();
        let code = op(c);
        let area = match code {
            8..=15 => {
                if camera && state.spans(x(state.clip[0]), x(state.clip[1])) {
                    // Only the overlay after the last scene contributes.
                    self.fixed.clear();
                    self.movable.clear();
                    self.overflow = false;
                    return false;
                }
                if camera && x(state.clip[1]).saturating_sub(x(state.clip[0])) > w * 2 {
                    return false;
                }
                // A sloping depth is evidence of geometry, not a flat dial.
                if code & 1 != 0
                    && state.mode[1] & 4 == 0
                    && (c[c.len() - 3] != 0 || c[c.len() - 1] != 0)
                {
                    return false;
                }
                Strip::triangle(state, c)
            }
            0x24 | 0x25 | 0x36 => {
                let right = x(c[0]) + if state.cycle() >= 2 { 4 } else { 0 };
                Strip::new(state, c, x(c[1]), right)
            }
            _ => return false,
        };
        let height = area.rows[1].saturating_sub(area.rows[0]);
        if area.width() == 0 || height == 0 || area.width() * 3 > 4 * w || height * 3 > 4 * w {
            return false;
        }
        // Depth writes alone also occur in ordinary menu lettering.
        // Only use a depth-tested write or an inset camera as evidence.
        let inset = camera && matches!(code, 8..=15);
        let fixed = inset || state.mode[1] & 0x20 != 0;
        if fixed && !inset && state.mode[1] & 0x10 == 0 {
            return false;
        }
        // A large depth-tested tile may be part of a scrolling sky.
        // Only a small detail (at most half the piece limit) can anchor
        // nearby lettering. Larger pieces still draw in their own place.
        if fixed && area.width().max(height) * 3 > 2 * w {
            return false;
        }
        if self.width == 0 {
            self.width = w;
        }
        if self.fixed.len() + self.movable.len() >= 256 {
            self.overflow = true;
        } else if fixed {
            self.fixed.push(area);
        } else {
            self.movable.push(area);
        }
        !fixed
            && self.width == w
            && (area.left >= 2 * w || area.right <= 2 * w)
            && self.previous.iter().any(|old| old.near(area, w / 16))
    }

    fn finish(&mut self, width: u32) -> Self {
        if self.overflow || self.fixed.is_empty() || self.movable.is_empty() {
            return Self::default();
        }
        // Walk from fixed parts through adjacent tiles, each at most
        // once. Leave room for thin gaps in lettering and partial rows (5 pixels at 320).
        let mut previous = Vec::new();
        let mut pending = Vec::new();
        while let Some(anchor) = self.fixed.pop() {
            let start = previous.len();
            let mut left = anchor.left;
            let mut right = anchor.right;
            pending.push((anchor, false));
            while let Some((area, moves)) = pending.pop() {
                left = left.min(area.left);
                right = right.max(area.right);
                for (pieces, movable) in [(&mut self.fixed, false), (&mut self.movable, true)] {
                    // Only movable artwork needs its neighbours. A chain
                    // of depth writes alone can extend into the scenery.
                    if !moves && !movable {
                        continue;
                    }
                    pieces.retain(|&piece| {
                        if !area.near(piece, width / 16) {
                            return true;
                        }
                        pending.push((piece, movable));
                        if movable {
                            previous.push(piece);
                        }
                        false
                    });
                }
            }
            // Small tiles can also form a menu banner. Test the whole
            // connected group before retaining any of its positions.
            // A side instrument lies entirely on one side of the
            // center and reaches into the outer eighth of the picture.
            let at_left = left <= width / 2 && right <= 2 * width;
            let at_right = right >= 7 * width / 2 && left >= 2 * width;
            // A line of glyphs can also touch a depth-tested decoration.
            // Look for a panel at least a twelfth of the picture wide
            // and half that tall, not just adjacent narrow letters.
            let panel = previous[start..]
                .iter()
                .any(|p| 3 * p.width() >= width && 6 * (p.rows[1] - p.rows[0]) >= width);
            if !panel || !(at_left || at_right) {
                previous.truncate(start);
            }
        }
        Self {
            previous,
            width,
            ..Self::default()
        }
    }
}

/// A later submission cannot change an already published strip. Retain
/// evidence for the next picture, never commands or destination addresses.
#[derive(Clone, Default)]
struct Backdrop {
    gauges: Gauges,
    previous_width: Option<u32>,
    // A scene can continue without redrawing its scenery. A game may redraw
    // its wall only when a text on it changes, and fence it off from the
    // camera. Only the rows of the last scene that had scenery count then,
    // since anything else can be a menu. Allow two further isolated redraws.
    rested: bool,
    matched_edges: std::collections::BTreeSet<[u32; 2]>,
    alone: u8,
    rows_width: Option<u32>,
    // Only repeat split rows with the same vertical extent and width.
    row: Option<Strip>,
    split: bool,
    split_rows: std::collections::BTreeSet<(bool, [u32; 2])>,
    previous_rows: std::collections::BTreeSet<(bool, [u32; 2])>,
    // Scenery may be laid column by column: shorter runs of this
    // picture, and the rows that pairs of them filled. Such a page
    // can scroll, so later pictures need not repeat the exact rows.
    flat_row: bool,
    // The sides of the last tile that widened the row.
    sides: [u32; 2],
    // The widest tile of the run, of this picture's proven rows and of
    // the last picture's, for rectangles and triangles. Artwork on top
    // is usually narrower.
    run_tile: u32,
    tile: [u32; 2],
    previous_tile: [u32; 2],
    columns: Vec<(Strip, u32)>,
    column_rows: Option<[u32; 2]>,
    previous_columns: Option<[u32; 2]>,
    drew: bool,
    waiting: bool,
    strip: bool,
    depth: Coverage,
    uncorrected: Option<u32>,
    camera: Coverage,
}

#[derive(Clone, Default)]
struct Coverage {
    triangles: usize,
    left: bool,
    right: bool,
}

impl Coverage {
    fn scene(&self) -> bool {
        self.triangles >= 20 && self.left && self.right
    }
}

impl Backdrop {
    fn break_run(&mut self) {
        self.row = None;
        self.columns.clear();
    }

    fn finish(&mut self, width: u32) {
        // Depth clears and state-only lists between pictures are neutral.
        if self.drew {
            // Seeing a matching edge without its other tiles is evidence
            // of a panel. Do not keep rearming that layout on every scene.
            for rows in &self.matched_edges {
                if !self.split_rows.contains(&(false, *rows)) {
                    self.previous_rows.remove(&(false, *rows));
                }
            }
            if self.rows_width != Some(width) || self.previous_rows.is_empty() {
                self.previous_rows.clear();
                self.rows_width = None;
            }
            let scene = self.camera.scene();
            let renewed = self.strip && scene;
            let alone = self.strip
                && self.camera.triangles == 0
                && self.previous_width == Some(width)
                && self.alone < 2
                && !self.split_rows.is_empty()
                && self.split_rows.is_subset(&self.previous_rows);
            let rested = alone || !self.strip && scene && self.rows_width == Some(width);
            if renewed {
                self.previous_rows = std::mem::take(&mut self.split_rows);
                self.previous_tile = self.tile;
                self.rows_width = self
                    .previous_rows
                    .iter()
                    .any(|&(flat, _)| !flat)
                    .then_some(width);
            }
            *self = Self {
                gauges: self.gauges.finish(width),
                previous_width: (renewed || rested).then_some(width),
                rested,
                alone: if alone { self.alone + 1 } else { 0 },
                rows_width: self.rows_width,
                uncorrected: (self.camera.triangles == 0 && self.depth.scene()).then_some(width),
                previous_rows: std::mem::take(&mut self.previous_rows),
                previous_columns: self.column_rows.filter(|_| renewed),
                previous_tile: self.previous_tile,
                ..Self::default()
            };
        }
    }
}

impl Coverage {
    fn observe(&mut self, state: State, c: &[u32]) {
        let (left, right) = triangle_extent(
            c,
            (state.clip[0] & 4095) as i32,
            (state.clip[1] & 4095) as i32,
        );
        let w = i64::from(state.width());
        if right < left || right < 0 || left >= w {
            return;
        }
        self.triangles = self.triangles.saturating_add(1);
        let [near, far] = state.reaches(left, right);
        self.left |= near;
        self.right |= far;
    }
}

/// Qualify a spanning strip immediately if this submission proves it,
/// or use the preceding picture when the scene arrives separately.
fn backdrops(
    capture: &RdpCapture,
    camera: &[bool],
    mut state: State,
    past: &mut Backdrop,
) -> Vec<bool> {
    let mut unchanged = vec![false; camera.len()];
    let mut candidates: Vec<(usize, usize)> = Vec::new();

    let mut first = 0;
    let mut resumed = past.row.is_some();
    let mut boundaries = capture.submission_boundaries.iter().peekable();
    for (i, c) in capture.commands.iter().enumerate() {
        // Immediate publication cannot see the next submission either.
        while boundaries.next_if(|b| **b == i).is_some() {
            candidates.clear();
            first = i;
            resumed = past.row.is_some();
        }
        let code = op(c);
        if code == super::SYNC_FULL || code == 0x3f && state.color != c[..2] {
            candidates.clear();
            // A sync can separate the sky from its camera. Carry
            // spanning evidence across one such fence, never the
            // candidates themselves. A second fence closes it.
            if code == super::SYNC_FULL
                && past.strip
                && past.camera.triangles == 0
                && past.depth.triangles == 0
                && !past.waiting
            {
                past.waiting = true;
            } else {
                past.finish(state.width());
            }
            past.break_run();
        }
        if code == 0x2d && state.clip != c[..2] {
            past.break_run();
        }
        state.observe(c);
        // Two flat triangles can make a tile of the background.
        let flat = matches!(code, 8..=15)
            && !camera[i]
            // Opaque surfaces force the blender too, without reading
            // the image behind them.
            && state.mode[1] & 0x4040 != 0x4040
            && !(code & 1 != 0
                && state.mode[1] & 4 == 0
                && state.mode[1] & 0x30 != 0
                && c[c.len() - 3] | c[c.len() - 1] != 0);
        if past.waiting && (flat || matches!(code, 0x24 | 0x25)) && past.camera.triangles == 0 {
            past.finish(state.width());
        }
        past.drew |= state.artwork(c);
        // Use the decision at this point in command order, even when
        // the capture contains several pictures.
        if past.uncorrected == Some(state.width()) && matches!(code, 8..=15 | 0x24 | 0x25 | 0x36) {
            unchanged[i] = true;
        }
        if past.camera.scene() {
            unchanged[i] |= past.gauges.observe(state, c, camera[i]);
        }
        if matches!(code, 8..=15) && !flat {
            past.break_run();
            if camera[i] && state.spans(x(state.clip[0]), x(state.clip[1])) {
                past.camera.observe(state, c);
                if past.camera.scene() {
                    for (start, end) in candidates.drain(..) {
                        unchanged[start..=end].fill(true);
                    }
                }
            } else if !camera[i]
                && code & 1 != 0
                && state.mode[1] & 4 == 0
                && state.mode[1] & 0x30 != 0
                && state.spans(x(state.clip[0]), x(state.clip[1]))
                && (c[c.len() - 3] != 0 || c[c.len() - 1] != 0)
            {
                // Fixed-depth panels are not evidence of a missed camera.
                past.depth.observe(state, c);
            }
        } else if code == 0x36 {
            past.break_run();
        } else if past.camera.triangles == 0 && (flat || matches!(code, 0x24 | 0x25)) {
            let tile = if flat {
                Strip::triangle(state, c)
            } else {
                let right = x(c[0]) + if state.cycle() == 2 { 4 } else { 0 };
                Strip::new(state, c, x(c[1]), right)
            };
            if flat != past.flat_row {
                past.break_run();
                past.flat_row = flat;
            }
            // A short remainder can follow an already spanning row.
            // Extend that candidate through either edge, but do not
            // include unrelated artwork laid on top of the row.
            if let Some(joined) = tile.join(past.row)
                && let Some(prev) = past.row
                // The second half of a triangle tile adds nothing, nor do
                // some of the pieces that clipping leaves. They share a
                // side with the tile.
                && (joined.left < prev.left
                    || joined.right > prev.right
                    || flat
                        && (tile.left == past.sides[0] || tile.right == past.sides[1]))
            {
                if joined.left < prev.left || joined.right > prev.right {
                    past.sides = [tile.left, tile.right];
                }
                past.run_tile = past.run_tile.max(tile.width());
                past.row = Some(joined);
                past.split |= resumed;
            } else {
                if !flat
                    && let Some(row) = past.row
                    && !row.spans(state)
                    && past.columns.len() < 64
                {
                    past.columns.push((row, past.run_tile));
                }
                first = i;
                past.row = Some(tile);
                past.sides = [tile.left, tile.right];
                past.run_tile = tile.width();
                past.split = false;
            }
            resumed = false;
            if !flat
                && let Some(row) = past.row
                && !row.spans(state)
                && let Some(at) = past.columns.iter().position(|(other, _)| {
                    other
                        .join(Some(row))
                        .is_some_and(|whole| whole.spans(state))
                })
            {
                // Either half may finish with a clipped tile. Keep the
                // widest tile across both runs in either drawing order.
                let (_, earlier) = past.columns.swap_remove(at);
                let [top, bottom] = row.rows;
                past.column_rows = Some(match past.column_rows {
                    Some([a, b]) => [a.min(top), b.max(bottom)],
                    None => row.rows,
                });
                past.tile[0] = past.tile[0].max(past.run_tile).max(earlier);
                past.strip = true;
            }
            // A centered score can share the sky's height. Require a run
            // from an edge, or a tile about as wide as the sky's. Clipping
            // and scrolling cut tiles, so neither their sides nor the
            // exact rows repeat.
            let [top, bottom] = tile.rows;
            let edge = past
                .row
                .is_some_and(|row| row.left == x(state.clip[0]) || row.right == x(state.clip[1]));
            // Only clipping cuts a triangle away from the edge.
            let least = past.previous_tile[usize::from(flat)] / if flat { 4 } else { 2 };
            let scenery = edge || least > 0 && tile.width() >= least;
            let known = if flat {
                scenery
                    && past
                        .previous_rows
                        .iter()
                        .any(|&(triangle, [t, b])| triangle && t <= top && bottom <= b)
            } else {
                edge && past.previous_rows.contains(&(false, tile.rows))
                    || scenery
                        && past
                            .previous_columns
                            .is_some_and(|[a, b]| a <= top + 32 && bottom <= b + 32)
            };
            if past.previous_width == Some(state.width())
                && known
                && !(flat && past.rested)
                && state.spans(x(state.clip[0]), x(state.clip[1]))
            {
                if !flat && past.previous_rows.contains(&(false, tile.rows)) {
                    past.matched_edges.insert(tile.rows);
                }
                unchanged[i] = true;
            }
            if let Some(strip) = past.row
                && strip.spans(state)
            {
                past.strip = true;
                let repeats = !flat
                    && past.rows_width == Some(state.width())
                    && past.previous_rows.contains(&(false, strip.rows));
                if (past.split || repeats) && past.split_rows.len() < 1024 {
                    past.split_rows.insert((flat, strip.rows));
                    past.tile[usize::from(flat)] = past.tile[usize::from(flat)].max(past.run_tile);
                }
                // Repeated triangles can share a bounding box. Only
                // visit the new suffix when extending a spanning row.
                let from = if let Some((start, end)) = candidates.last_mut()
                    && *start == first
                {
                    let next = *end + 1;
                    *end = i;
                    next
                } else {
                    candidates.push((first, i));
                    first
                };
                if past.previous_width == Some(state.width()) && (!past.rested || repeats) {
                    unchanged[from..=i].fill(true);
                }
            }
        }
    }
    unchanged
}

/// A point-sampled cutout can lose a whole column at 3/4 width.
/// Take two samples inside each pixel with the original alpha test.
/// Only duplicate an opaque replacement with full coverage and no
/// depth, framebuffer, dithered alpha or coverage dependencies.
fn cutout(s: State, original: &[u32], piece: &[u32]) -> Option<[[u32; 4]; 2]> {
    let [mode, blend] = s.mode;
    if s.cycle() != 0 || mode & 0x2c30 != 0x0c30
        // Cycle zero's blender is (pixel * 0 + pixel * 1).
        // Force blending, zap coverage and compare alpha to a threshold.
        || blend & 0xcccc_7fff != 0x0c08_4201
    {
        return None;
    }
    let step = i32::from((piece[3] >> 16) as i16);
    if !(1025..=2048).contains(&step) {
        return None;
    }
    let start = i32::from((piece[2] >> 16) as i16);
    // An integer S names the leading edge. A half-texel S already
    // denotes the center. Decline unusual phases or reversed sampling.
    let phase = (original[2] >> 16) & 31;
    if !matches!(phase, 0 | 16) {
        return None;
    }
    let center = start + 16 - phase as i32;
    let sample = |offset| {
        let mut c: [u32; 4] = piece.try_into().ok()?;
        let pos = i16::try_from(center + offset).ok()?;
        c[2] = (u32::from(pos as u16) << 16) | (c[2] & 65535);
        Some(c)
    };
    // A fifth of a destination pixel to each side, in S10.5.
    let delta = step / (5 * 32);
    Some([sample(-delta)?, sample(delta)?])
}

/// Seed with the right sample, replace it wherever the left passes,
/// then mix the right at half strength. A lone passing sample stays
/// intact. Adjacent opaque colours contribute equally. Neither passing
/// leaves the destination untouched. All draws use the same alpha test.
fn draw_cutout(s: State, [left, right]: [[u32; 4]; 2], out: &mut RdpCommands) {
    out.push(&right);
    out.push(&left);
    out.push(&[0x27000000, 0]);
    out.push(&[0x38000000, 128]);
    // Cycle zero uses pixel * fog alpha + memory * (1 - fog alpha).
    out.push(&[s.mode[0], (s.mode[1] & !0xcccc0000) | 0x04400040]);
    out.push(&right);
    out.push(&[0x27000000, 0]);
    out.push(&[0x38000000, s.fog]);
    out.push(&s.mode);
}

#[derive(Clone, Copy, PartialEq)]
struct Strip {
    rows: [u32; 2],
    left: u32,
    right: u32,
}

impl Strip {
    fn near(self, other: Self, gap: u32) -> bool {
        self.left <= other.right + gap
            && other.left <= self.right + gap
            && self.rows[0] <= other.rows[1] + gap
            && other.rows[0] <= self.rows[1] + gap
    }

    fn new(s: State, c: &[u32], l: u32, r: u32) -> Self {
        let top = ((c[1] & 4095).max(s.clip[0] & 4095) + 3) & !3;
        let end = (c[0] & 4095)
            + if s.cycle() == 2 || op(c) == 0x36 && s.cycle() == 3 {
                4
            } else {
                0
            };
        let bottom = end.min(s.clip[1] & 4095) & !3;
        Self {
            rows: [top, bottom],
            left: l.max(x(s.clip[0])),
            right: r.min(x(s.clip[1])),
        }
    }

    /// Two flat triangles make a tile, so each counts as its whole box.
    fn triangle(s: State, c: &[u32]) -> Self {
        let y = |v: u32| ((v as i32) << 18 >> 18).clamp(0, 4095) as u32;
        let (left, right) =
            triangle_extent(c, (s.clip[0] & 4095) as i32, (s.clip[1] & 4095) as i32);
        let side = |v: i64| v.clamp(0, 1023) as u32;
        let rows = [0x24000000 | y(c[0]), y(c[1])];
        Self::new(s, &rows, 4 * side(left), 4 * side(right))
    }

    fn join(self, previous: Option<Self>) -> Option<Self> {
        let other = previous?;
        (self.rows == other.rows && self.left <= other.right && self.right >= other.left).then(
            || Self {
                left: self.left.min(other.left),
                right: self.right.max(other.right),
                ..self
            },
        )
    }

    fn width(self) -> u32 {
        self.right.saturating_sub(self.left)
    }

    fn spans(self, s: State) -> bool {
        self.rows[1] > self.rows[0] && s.spans(self.left, self.right)
    }
}

// Column-major pages revisit each row after many other rows. Remember
// only adjoining intervals on exactly the same rows. A gap always wins
// over trying to guess coverage. Bound storage even for malformed lists.
#[derive(Clone, Default)]
struct Runs {
    adjacent: Option<Strip>,
    rows: std::collections::BTreeMap<[u32; 2], Strip>,
}

// A scrolling background can occasionally line up on just one row.
// Let a nonconsecutive run add bars only after a screen-sized page.
// This evidence affects classification only, never destination bounds.
#[derive(Clone, Default)]
struct Pages {
    covered: Option<[u32; 2]>,
    drew: bool,
    previous_width: Option<u32>,
}

impl Pages {
    fn finish(&mut self, width: u32) {
        if std::mem::take(&mut self.drew) {
            self.previous_width = self
                .covered
                .take()
                .filter(|[a, b]| b - a >= 2 * width)
                .map(|_| width);
        }
    }

    fn record(&mut self, [top, bottom]: [u32; 2]) {
        self.covered = Some(match self.covered {
            Some([a, b]) if a <= bottom && b >= top => [a.min(top), b.max(bottom)],
            _ => [top, bottom],
        });
    }
}

impl Runs {
    fn spans(&mut self, state: State, tile: Strip, pages: &mut Pages) -> bool {
        pages.drew = true;
        let adjacent = tile.join(self.adjacent).unwrap_or(tile);
        self.adjacent = Some(adjacent);
        let run = tile.join(self.rows.remove(&tile.rows)).unwrap_or(tile);
        if run.spans(state) {
            pages.record(run.rows);
            let draw = adjacent.spans(state) || pages.previous_width == Some(state.width());
            if draw {
                self.adjacent = None;
            }
            return draw;
        }
        if self.rows.len() < 1024 {
            self.rows.insert(tile.rows, run);
        }
        false
    }
}

/// A horizontal run of adjoining texture tiles, and the contiguous
/// rows already given black sides in this submission and color image.
#[derive(Default)]
struct Menu {
    runs: Runs,
    barred: Option<[u32; 2]>,
}

impl Menu {
    fn tile(&mut self, s: State, tile: Strip, pages: &mut Pages, out: &mut RdpCommands) {
        let rows @ [top, bottom] = tile.rows;
        let w = s.width();
        if bottom <= top
            || x(s.clip[0]) > w / 2
            || x(s.clip[1]) < 7 * w / 2
            || tile.left >= tile.right
        {
            self.runs = Runs::default();
            return;
        }
        if !self.runs.spans(s, tile, pages) {
            return;
        }
        bars(s, top, bottom, out);
        self.barred = Some(match self.barred {
            Some([a, b]) if a <= bottom && b >= top => [a.min(top), b.max(bottom)],
            _ => rows,
        });
    }

    // Restrict an overlay only where the entire draw lies on a barred
    // page. Keep the original vertical scissor and restore it immediately.
    fn clip_fade(&self, s: State, c: &[u32], out: &mut RdpCommands) -> bool {
        let Some([top, bottom]) = self.barred else {
            return false;
        };
        let y = |word: u32| {
            if op(c) == 0x36 {
                word & 4095
            } else {
                (((word as i32) << 18 >> 18).max(0)) as u32
            }
        };
        if y(c[1]).max(s.clip[0] & 4095) < top || y(c[0]).min(s.clip[1] & 4095) > bottom {
            return false;
        }
        let left = x(s.clip[0]).max(s.width() / 2);
        let right = x(s.clip[1]).min(7 * s.width() / 2);
        if left >= right {
            return false;
        }
        out.push(&[with_x(s.clip[0], left), with_x(s.clip[1], right)]);
        out.push(c);
        out.push(&s.clip);
        true
    }
}

// Stay in the rows of this draw. Deferred write bounds do not cover
// arbitrary rows at SyncFull, even in a previously scanned image.
fn bars(s: State, top: u32, bottom: u32, out: &mut RdpCommands) {
    let w = s.width();
    out.push(&[0x27000000, 0]);
    out.push(&[0x2f300000, 0]);
    out.push(&[
        0x37000000,
        if s.color[0] & 0x180000 == 0x180000 {
            255
        } else {
            0x10001
        },
    ]);
    for (left, right) in [(x(s.clip[0]), w / 2), (7 * w / 2, x(s.clip[1]))] {
        if right >= left + 4 {
            out.push(&[
                0x36000000 | ((right - 4) << 12) | (bottom - 4),
                left << 12 | top,
            ]);
        }
    }
    out.push(&[0x27000000, 0]);
    // The renderer starts with zero even if the guest never set this register.
    out.push(&[0x37000000, s.fill]);
    out.push(&s.mode);
}

fn copy_scaled(s: State, c: &[u32], out: &mut RdpCommands) {
    // Copy mode can only advance in whole texels. Use one cycle with
    // TEXEL0 and preserve the original one-bit alpha test.
    out.push(&[0x27000000, 0]);
    out.push(&[0x2f000cf0 | (s.mode[0] & 0xc000), 0x200 | (s.mode[1] & 1)]);
    out.push(&[0xfcffffff, 0xfffcf279]);
    out.push(&[0x39000000, 128]);
    // The copy cycle ignores the far clamp. One-cycle sampling would
    // repeat the edge texel. Leave the texture origin alone and only
    // change bounds when we know exactly how to restore them.
    let tile = (c[1] >> 24 & 7) as usize;
    let size = s.sizes[tile];
    if let Some([origin, end]) = size {
        out.push(&[origin, end | 0xffffff]);
    }
    out.push(c);
    out.push(&[0x27000000, 0]);
    if let Some(bounds) = size {
        out.push(&bounds);
    }
    out.push(&s.mode);
    out.push(&[0x3c000000 | s.combine[0], s.combine[1]]);
    out.push(&[0x39000000 | s.blend[0], s.blend[1]]);
}

fn rectangle(c: &mut [u32], w: u32, cycle: u32) -> bool {
    let fill = op(c) == 0x36;
    let flipped = op(c) == 0x25;
    if !fill && (cycle == 3 || flipped && cycle == 2) {
        return false;
    }
    let l = x(c[1]);
    let r = x(c[0]) + if cycle >= 2 { 4 } else { 0 };
    let left = edge(l, w);
    let mut right = edge(r, w);
    // Rounding both ends of a one-pixel stroke can erase it. Keep
    // the stroke at its corrected position, inside the draw scissor.
    if !fill && r == l + 4 && right == left && left <= 4091 {
        right += 4;
    }
    if right <= left || (fill && cycle >= 2 && right - left < 4) {
        return false;
    }
    c[1] = with_x(c[1], left);
    c[0] = with_x(c[0], if fill && cycle >= 2 { right - 4 } else { right });
    if !fill {
        let shift = if flipped { 0 } else { 16 };
        let mut step = i32::from((c[3] >> shift) as i16);
        if cycle == 2 {
            step /= 4;
            c[0] |= 3;
        }
        let grown = (step * (r - l) as i32 / (right - left) as i32).clamp(-32768, 32767);
        let start = i32::from((c[2] >> shift) as i16) + (grown - step) / 64;
        for (i, v) in [(2, start), (3, grown)] {
            c[i] = (c[i] & !(65535 << shift)) | ((v as u16 as u32) << shift);
        }
    }
    true
}

fn triangle(c: &mut [u32], w: u32) {
    // 16.16 edges move about the center. Horizontal derivatives grow
    // inversely. Vertical and along-edge derivatives remain unchanged.
    for i in [2, 4, 6] {
        c[i] = ((3 * i64::from(c[i] as i32) + (i64::from(w) << 15)) / 4) as u32;
        c[i + 1] = (3 * i64::from(c[i + 1] as i32) / 4) as u32;
    }
    let scale =
        |v: u32| (4 * i64::from(v as i32) / 3).clamp(i32::MIN.into(), i32::MAX.into()) as u32;
    let mut base = 8;
    for bit in [4, 2] {
        if op(c) & bit != 0 {
            for i in [base + 2, base + 3] {
                let a = scale((c[i] & 0xffff0000) | (c[i + 4] >> 16));
                let b = scale((c[i] << 16) | (c[i + 4] & 65535));
                c[i] = (a & 0xffff0000) | (b >> 16);
                c[i + 4] = (a << 16) | (b & 65535);
            }
            base += 16;
        }
    }
    if op(c) & 1 != 0 {
        c[base + 1] = scale(c[base + 1]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(target: u32) -> RdpCapture {
        let mut commands = RdpCommands::default();
        for c in [
            [0x3f10013f, target],
            [0x2d000000, 0x5003c0],
            [0x2f200000, 1],
            [0x37000000, 0x12341234],
        ] {
            commands.push(&c);
        }
        commands.push(&[0x244fc3bc, 0, 0, 0x10000400]);
        commands.push(&[0x29000000, 0]);
        RdpCapture {
            commands,
            submission_boundaries: vec![4, 5],
            ..Default::default()
        }
    }

    #[test]
    fn old_lists_end_once_after_eight_scanouts_that_follow_a_list() {
        let mut layer = Layer::default();
        let scan = |layer: &mut Layer, lists: usize| {
            for _ in 0..lists {
                layer.finished = true;
            }
            layer.outlived_old_lists()
        };
        for lists in [1, 0, 3, 1, 0, 0, 1] {
            assert!(!scan(&mut layer, lists));
        }
        // Four so far. A snapshot carries the count.
        let mut copy = layer.clone();
        for layer in [&mut layer, &mut copy] {
            let ends: Vec<_> = (0..300).map(|_| scan(layer, 1)).collect();
            assert_eq!(ends.iter().position(|&end| end), Some(3));
            assert_eq!(ends.iter().filter(|&&end| end).count(), 1);
        }
    }

    #[test]
    fn dormant_images_retain_only_their_scanned_rows_during_a_live_scene() {
        let base = 0x100000;
        let mut layer = Layer::default();
        let mut vi = [0; 14];
        vi[0] = 2;
        vi[1] = base + 640;
        vi[2] = 320;
        vi[9] = (108 << 16) | 748;
        vi[10] = (34 << 16) | 434;
        vi[12] = 512;
        vi[13] = 1024;
        layer.shown(vi, 8 << 20);
        vi[1] = 0x200000;
        for _ in 0..300 {
            layer.shown(vi, 8 << 20);
        }
        let old = layer.screens.back_mut().unwrap();
        assert!(old.stale());
        old.changes = u8::MAX;
        old.idle = u16::MAX;
        vi[1] = 0x300000;
        layer.shown(vi, 8 << 20);
        let state = State {
            color: [0x3f10013f, base],
            clip: [0x2d000000, 0x5003c0],
            mode: [0x2f000000, 0],
            ..State::default()
        };
        assert!(state.visible(&layer.screens, false).is_none());
        let visible = state.visible(&layer.screens, true).unwrap();
        assert_eq!(visible.clip.map(|v| v & 4095), [4, 804]);
        for wrong in [
            State {
                depth: base,
                ..state
            },
            State {
                mode: [0x2f000000, 0x20],
                ..state
            },
            State {
                color: [0x3f10013f, base + 2],
                ..state
            },
        ] {
            assert!(wrong.visible(&layer.screens, true).is_none());
        }
        for (fence, scan) in [
            (false, None),
            (true, None),
            (false, Some(vi[1])),
            (true, Some(vi[1])),
            (true, Some(base + 640)),
        ] {
            let mut candidate = layer.clone();
            candidate.state = state;
            let mut scene = RdpCapture::default();
            scene
                .commands
                .push(&[0x088003c0, 0x03c00000, 0, 0, 0, 0, 320 << 16, 0]);
            if fence {
                scene.commands.push(&[0x29000000, 0]);
            }
            candidate.camera = vec![true; scene.commands.len()];
            candidate.reshape(&mut scene, &Default::default());
            if let Some(origin) = scan {
                let mut vi = vi;
                vi[1] = origin;
                candidate.shown(vi, 8 << 20);
            }
            // Showing the image itself makes it a current screen again.
            if scan == Some(base + 640) {
                assert!(!candidate.synced_scene);
                continue;
            }
            let mut hud = RdpCapture::default();
            let score = [0x24200100, 0x00100080, 0, 0x10000400];
            hud.commands.push(&score);
            candidate.camera = vec![false];
            candidate.reshape(&mut hud, &Default::default());
            assert!(hud.commands.iter().all(|c| c != score));
        }
        for (scans, extra, expected) in [
            (7, None, true),
            (8, None, false),
            (0, Some([0x29000000, 0]), false),
            (0, Some([0x365003c0, 0]), false),
            (0, Some([0x3f10013f, 0x400000]), false),
        ] {
            let mut candidate = layer.clone();
            candidate.state = state;
            let draw = |layer: &mut Layer, word: &[u32], camera: bool| {
                let mut capture = RdpCapture::default();
                capture.commands.push(word);
                layer.camera = vec![camera];
                layer.reshape(&mut capture, &Default::default());
                capture.commands
            };
            draw(
                &mut candidate,
                &[0x088003c0, 0x03c00000, 0, 0, 0, 0, 320 << 16, 0],
                true,
            );
            for _ in 1..scans {
                candidate.shown(vi, 8 << 20);
            }
            draw(&mut candidate, &[0x29000000, 0], false);
            if scans > 0 {
                candidate.shown(vi, 8 << 20);
            }
            if let Some(c) = extra {
                draw(&mut candidate, &c, false);
                draw(&mut candidate, &state.color, false);
            }
            let score = [0x24200100, 0x00100080, 0, 0x10000400];
            assert_eq!(
                draw(&mut candidate, &score, false)
                    .iter()
                    .all(|c| c != score),
                expected
            );
            draw(&mut candidate, &[0x2f200000, 1], false);
            draw(&mut candidate, &[0x37000000, 0x12341234], false);
            let full = draw(&mut candidate, &[0x244fc3bc, 0, 0, 0x10000400], false);
            assert!(!full.iter().any(|c| op(c) == 0x36));
        }
        // Before its fence a scene may be framed by thin lines or fade.
        for (mode, fill, expected) in [
            ([0x2f300000, 0], [0x365003c0, 0], false),
            ([0x2f000000, 0], [0x365003c0, 0], false),
            ([0x2f300000, 0], [0x364fc118, 0x118], true),
            ([0x2f300000, 0], [0x364fc11c, 0x118], false),
            ([0x2f300000, 0], [0x364fc1dc, 0], false),
            ([0x2f300000, 0], [0x364fc3bc, 0x1e0], false),
            ([0x2f000000, 0x0c084240], [0x365003c0, 0], false),
            ([0x2f100000, 0x504340], [0x365003c0, 0], true),
            ([0x2f000000, 0x504340], [0x365003c0, 0], true),
        ] {
            let mut candidate = layer.clone();
            candidate.state = state;
            let mut capture = RdpCapture::default();
            let score = [0x24200100, 0x00100080, 0, 0x10000400];
            let list = &mut capture.commands;
            list.push(&[0x088003c0, 0x03c00000, 0, 0, 0, 0, 320 << 16, 0]);
            list.push(&mode);
            list.push(&fill);
            list.push(&state.mode);
            list.push(&score);
            candidate.camera = (0..list.len()).map(|i| i == 0).collect();
            candidate.reshape(&mut capture, &Default::default());
            assert_eq!(capture.commands.iter().all(|c| c != score), expected);
        }
        layer.shown([0; 14], 8 << 20);
        assert!(state.visible(&layer.screens, true).is_none());
    }

    #[test]
    fn copy_and_bars_require_the_scanned_extent() {
        let mut layer = Layer::default();
        let mut vi = [0; 14];
        vi[0] = 2;
        vi[1] = 0x100000;
        vi[2] = 320;
        vi[9] = (108 << 16) | 748;
        vi[10] = 480;
        vi[12] = 512;
        vi[13] = 1024;
        for (target, rows, expect) in [
            (0x200000, 480, false),
            (0x100000 - 639, 480, false),
            (0x100000 - 640, 480, true),
            (0x100000, 478, true),
            (0x100000, 480, true),
        ] {
            vi[10] = (34 << 16) | (34 + rows);
            layer.shown(vi, 8 << 20);
            let mut capture = picture(target);
            layer.camera = vec![false; capture.commands.len()];
            layer.reshape(&mut capture, &Default::default());
            if !expect {
                assert_eq!(capture, picture(target));
                continue;
            }
            let ops: Vec<_> = capture.commands.iter().map(op).collect();
            assert_eq!(ops.iter().filter(|&&o| o == 0x36).count(), 2);
            assert_eq!(ops.iter().filter(|&&o| o == 0x24).count(), 1);
            let start = (vi[1] - target) / 640;
            for fill in capture.commands.iter().filter(|c| op(c) == 0x36) {
                assert!((fill[1] & 4095) >= start * 4);
                assert!((fill[0] & 4095) + 4 <= (start + rows / 2) * 4);
            }
            let copy = capture.commands.iter().find(|c| op(c) == 0x24).unwrap();
            assert_eq!((x(copy[1]), x(copy[0])), (160, 1120));
            assert_eq!(ops[capture.submission_boundaries[1]], 0x29);
            assert_eq!(ops.last(), Some(&0x29));
        }
    }

    #[test]
    fn use_the_renderer_limits_and_inherited_registers() {
        let mut rdp = super::super::RdpState::default();
        let blend = [0x39000000, 0x11223344];
        let combine = [0x3c111111, 0x22223333];
        rdp.record(&blend);
        rdp.record(&combine);
        let mut layer = Layer::from_state(&rdp);
        let mut vi = [0; 14];
        vi[0] = 2;
        vi[1] = 0x100000;
        vi[2] = 320;
        vi[6] = 525;
        vi[9] = (108 << 16) | 748;
        vi[10] = (34 << 16) | 524;
        vi[12] = 512;
        vi[13] = 1024;
        for register in [12, 13] {
            vi[register] |= 1024 << 16;
            layer.shown(vi, 8 << 20);
            assert!(layer.screens.is_empty());
            vi[register] &= 4095;
        }
        layer.shown(vi, 8 << 20);
        assert_eq!(layer.screens[0].rows, 240);
        let mut capture = picture(vi[1]);
        layer.camera = vec![false; capture.commands.len()];
        layer.reshape(&mut capture, &rdp);
        assert!(capture.commands.iter().any(|c| c == blend));
        assert!(capture.commands.iter().any(|c| c == combine));
        for origin in [0x200000, 0x300000, 0x200000, 0x300000] {
            vi[1] = origin;
            layer.shown(vi, 8 << 20);
        }
        assert!(layer.screens.iter().any(|s| s.origin == 0x100000));
        for _ in 0..60 {
            layer.shown(vi, 8 << 20);
        }
        assert!(layer.screens.iter().any(|s| s.origin == 0x100000));
        for origin in [0x200000, 0x300000, 0x200000, 0x300000] {
            vi[1] = origin;
            layer.shown(vi, 8 << 20);
        }
        let stale = |layer: &Layer| layer.screens.iter().filter(|s| s.stale()).count();
        assert_eq!(stale(&layer), 1);
        // A flat picture in the unused image is no proof of a screen.
        // A camera's scene is: the game needed its third buffer again.
        for scene in [false, true] {
            let mut late = layer.clone();
            let mut capture = picture(0x100000);
            let mut commands = RdpCommands::default();
            for (index, c) in capture.commands.iter().enumerate() {
                if index == 4 {
                    commands.push(&[0x088003c0, 0x03c00000, 0, 0, 0, 0, 320 << 16, 0]);
                    commands.push(&[0x24200100, 0x00100080, 0, 0x10000400]);
                    continue;
                }
                commands.push(c);
            }
            capture.commands = commands;
            capture.submission_boundaries.clear();
            late.camera = vec![false; capture.commands.len()];
            late.camera[4] = scene;
            let before = capture.commands.clone();
            late.reshape(&mut capture, &rdp);
            assert_eq!(capture.commands.iter().ne(before.iter()), scene);
        }
        for _ in 0..300 {
            layer.shown(vi, 8 << 20);
        }
        assert_eq!(stale(&layer), 2);
        // Another picture size ends all of them.
        vi[13] = 512;
        layer.shown(vi, 8 << 20);
        assert_eq!(layer.screens.len(), 1);
    }

    #[test]
    fn short_scanout_keeps_the_last_column_out_of_the_bars() {
        let mut layer = Layer::default();
        let mut vi = [0; 14];
        vi[0] = 2;
        vi[1] = 0x100000;
        vi[2] = 320;
        vi[9] = (124 << 16) | 732;
        vi[10] = (34 << 16) | 514;
        vi[12] = 0x21a;
        vi[13] = 1024;
        layer.shown(vi, 8 << 20);
        assert_eq!(layer.screens[0].columns, 319);
        let mut capture = picture(vi[1]);
        layer.camera = vec![false; capture.commands.len()];
        layer.reshape(&mut capture, &Default::default());
        let end = capture
            .commands
            .iter()
            .filter(|c| op(c) == 0x36)
            .map(|c| x(c[0]) + 4)
            .max();
        assert_eq!(end, Some(319 * 4));
        vi[9] -= 4;
        layer.shown(vi, 8 << 20);
        assert!(layer.screens.is_empty());
    }

    #[test]
    fn preserve_full_screen_fades_and_masks_but_move_small_artwork() {
        let state = State {
            color: [0x3f10013f, 0x100000],
            clip: [0x2d000000, 0x5003c0],
            mode: [0x2f000000, 0x4000],
            ..Default::default()
        };
        let a = [0x088003c0, 0, 320 << 16, 0, 0, 0x15558, 0, 0];
        let b = [0x080003c0, 0x03c00000, 0, 0, 0, 0x15558, 0, 0];
        assert!(state.screen_overlay(&a, false));
        assert!(state.screen_overlay(&b, false));
        let mut narrow = b;
        narrow[2] = 320 << 16; // Unused XL must not widen the bounds.
        narrow[5] = 0;
        narrow[6] = 8 << 16;
        assert!(!state.screen_overlay(&narrow, false));
        let mut fade = [0x0d8003c0, 0, 320 << 16, 0, 0, 0, 0, 0];
        assert!(state.screen_overlay(&fade, false));
        // The same fade inside a border, stopping 16 lines short.
        fade[0] = 0x0d800380;
        fade[1] = 32;
        assert!(state.screen_overlay(&fade, false));
        fade[0] = 0x0f8003c0;
        assert!(!state.screen_overlay(&fade, false), "textured");
        fade[2] = 640 << 16;
        assert!(state.screen_overlay(&fade, false), "far past the screen");
        let textured = State {
            combine: [0, 1 << 6],
            ..state
        };
        fade[1] = 0;
        assert!(textured.screen_overlay(&fade, false), "hides everything");
        let mut wipe = fade;
        wipe[3] = (-0x20000_i32) as u32; // The right edge ends at 160.
        assert!(state.screen_overlay(&wipe, false), "texture unused");
        for combine in [[1 << 5, 0], [0, 1 << 24], [9, 0], [0, 2 << 18], [0, 1]] {
            assert!(!State { combine, ..state }.textureless());
        }
        let empty = [0x0f800000, 0, 0, 0, 0, 0, 0, 0];
        assert!(!state.oversized(&empty));
        let near = [0x0f800491, 0, 1754 << 16, (-6_i32 << 16) as u32, 0, 0, 0, 0];
        assert!(!textured.hides_all(&near));
        assert!(!textured.screen_overlay(&wipe, false), "part of a wipe");
        // 512 pixels a row and still 240 lines.
        let wide = State {
            color: [0x3f1001ff, 0x100000],
            clip: [0x2d000000, 0x8003c0],
            ..state
        };
        fade[2] = 768 << 16;
        assert!(wide.screen_overlay(&fade, false), "high resolution");
        fade[0] = 0x0d800040;
        assert!(!state.screen_overlay(&fade, true), "shallow");
        for mask in [[0x24030380, 32], [0x24500380, 0x4d0020]] {
            assert!(state.screen_overlay(&mask, true));
            assert!(!state.screen_overlay(&mask, false));
        }
        assert!(!state.screen_overlay(&[0x24030080, 0], true));
    }

    #[test]
    fn filter_minified_point_samples_without_alpha_test_and_restore_modes() {
        for (step, alpha, expected) in [(1024, 0, true), (512, 0, false), (1024, 1, false)] {
            let mode = [0x2f000c00, alpha];
            let mut layer = Layer::default();
            layer.screens.push_front(Screen {
                origin: 0x100000,
                width: 320,
                columns: 320,
                size: 2,
                rows: 240,
                changes: 0,
                idle: 0,
            });
            let mut capture = RdpCapture::default();
            for c in [[0x3f10013f, 0x100000], [0x2d000000, 0x5003c0], mode] {
                capture.commands.push(&c);
            }
            capture
                .commands
                .push(&[0x24100040, 0, 0, step << 16 | 1024]);
            layer.camera = vec![false; 4];
            layer.reshape(&mut capture, &Default::default());
            let modes: Vec<_> = capture.commands.iter().filter(|c| op(c) == 0x2f).collect();
            assert_eq!(modes.len(), if expected { 3 } else { 1 });
            if expected {
                assert_eq!(modes[1], [0x2f002c00, 0]);
                assert_eq!(modes[2], mode);
            }
        }
    }

    #[test]
    fn two_complementary_fields_prove_only_their_shared_extent() {
        for (width, step) in [(624, 2048), (576, 1984)] {
            let mut layer = Layer::default();
            let mut vi = [0; 14];
            vi[0] = 0x42;
            vi[1] = 0x100000;
            vi[2] = width;
            vi[9] = (108 << 16) | (108 + width);
            vi[10] = (34 << 16) | 514;
            vi[12] = 1024;
            vi[13] = 0x2000000 | step;
            layer.shown(vi, 8 << 20);
            layer.shown(vi, 8 << 20);
            assert!(layer.screens.is_empty());
            vi[1] += 2 * width;
            vi[10] -= 2;
            layer.shown(vi, 8 << 20);
            let screen = layer.screens.front().unwrap();
            assert_eq!(screen.origin, 0x100000);
            let mut sampled = [false; 480];
            for line in 0..239 {
                let row = (512 + line * step) as usize / 1024;
                sampled[row..row + 2].fill(true);
            }
            assert_eq!(
                screen.rows as usize,
                sampled.iter().take_while(|&&row| row).count()
            );
            vi[13] += 1024 << 16;
            vi[1] = 0x200000;
            layer.shown(vi, 8 << 20);
            vi[13] -= 1024 << 16;
            layer.shown(vi, 8 << 20);
            assert_eq!(layer.screens.front().unwrap().origin, 0x200000);
            vi[0] = 0x302; // Replication skips rows without a second tap.
            layer.shown(vi, 8 << 20);
            assert!(layer.screens.is_empty());
        }
    }

    #[test]
    fn progressive_reduction_needs_a_nonzero_tap_on_every_row() {
        for step in [1025, 0x540, 2016, 2017, 2048] {
            for bias in [0, 31, 32, 512, 1023] {
                let mut layer = Layer::default();
                let mut vi = [0; 14];
                vi[0] = 0x202;
                vi[1] = 0x100000;
                vi[2] = 320;
                vi[9] = (108 << 16) | 748;
                vi[10] = (34 << 16) | 514;
                vi[12] = 512;
                vi[13] = bias << 16 | step;
                layer.shown(vi, 8 << 20);
                if step > 2016 {
                    assert!(layer.screens.is_empty());
                    continue;
                }
                let mut used = [false; 481];
                for y in 0..240 {
                    let pos = (bias + y * step) as usize;
                    used[pos >> 10] = true;
                    if (pos >> 5) & 31 != 0 {
                        used[(pos >> 10) + 1] = true;
                    }
                }
                let count = layer.screens[0].rows as usize;
                assert!(count >= 240 && used[..count].iter().all(|&b| b));
                vi[0] |= 0x40;
                layer.shown(vi, 8 << 20);
                assert!(layer.screens.is_empty());
            }
        }
    }

    #[test]
    fn tiled_page_and_fade_stay_inside_the_draw_and_submission() {
        let full = [0x2d000000, 0x5003c0];
        for (gap, split, clip, expected) in [
            (0, false, full, true),
            (4, false, full, false),
            (0, true, full, true),
            (4, true, full, false),
            // The following fade covers more columns or both fields.
            (0, false, [0x2d020000, 0x4e03c0], true),
            (0, false, [0x2d000000, 0x025003c0], true),
        ] {
            let mut layer = Layer::default();
            layer.screens.push_front(Screen {
                origin: 0x100000,
                width: 320,
                columns: 319,
                size: 2,
                rows: 240,
                changes: 0,
                idle: 0,
            });
            let mut capture = RdpCapture::default();
            for c in [[0x3f10013f, 0x100000], clip, [0x2f000000, 0]] {
                capture.commands.push(&c);
            }
            if split {
                capture.commands.push(&[0xf7000000, 0x12341234]);
            }
            capture.commands.push(&[0x24280380, 32, 0, 0x04000400]);
            if split {
                capture.submission_boundaries.push(capture.commands.len());
            }
            capture
                .commands
                .push(&[0x24500380, ((640 + gap) << 12) | 32, 0, 0x04000400]);
            capture.commands.push(&full);
            capture.commands.push(&[0x2f000000, 0x4000]);
            let fade = [0x36500380, 32];
            capture.commands.push(&fade);
            layer.camera = vec![false; capture.commands.len()];
            layer.reshape(&mut capture, &Default::default());
            let list: Vec<_> = capture.commands.iter().collect();
            let fills: Vec<_> = list
                .iter()
                .filter(|c| op(c) == 0x36 && **c != fade)
                .collect();
            assert_eq!(fills.len(), if expected { 2 } else { 0 });
            if split {
                let boundary = capture.submission_boundaries[0];
                assert_eq!(list[..boundary].iter().filter(|c| op(c) == 0x24).count(), 1);
                assert!(!list[..boundary].iter().any(|c| op(c) == 0x36));
                assert_eq!(list[boundary..].iter().filter(|c| op(c) == 0x24).count(), 1);
            }
            if expected {
                let restored = list.iter().rfind(|c| op(c) == 0x37).unwrap();
                assert_eq!(restored[1], if split { 0x12341234 } else { 0 });
                for c in fills {
                    assert_eq!((c[1] & 4095, (c[0] & 4095) + 4), (32, 896));
                    assert!(x(c[0]) + 4 <= 319 * 4);
                }
            }
            if expected && clip == full {
                let at = list.iter().position(|c| *c == fade).unwrap();
                assert_eq!(list[at - 1], [0x2d0a0000, 0x4603c0]);
                assert_eq!(list[at + 1], [0x2d000000, 0x5003c0]);
            } else {
                assert_eq!(list.last().unwrap(), &&fade[..]);
            }
        }
    }

    #[test]
    fn clear_spanning_a_wide_inset_stays_but_a_panel_moves() {
        let mut state = State {
            color: [0x3f10013f, 0x100000],
            clip: [0x2d048000, 0x4b83c0],
            ..Default::default()
        };
        assert!(state.spans(72, 1204 + 4));
        assert!(!state.spans(72, 1204));
        state.clip = [0x2d100000, 0x4003c0];
        assert!(!state.spans(256, 1024));
    }

    #[test]
    fn only_spanning_tiles_before_a_camera_scene_are_scenery() {
        for (gap, sync, count, sky) in [
            (0, false, 20, true),
            (4, false, 20, false),
            (0, true, 20, false),
            (0, false, 1, false),
        ] {
            let mut capture = RdpCapture::default();
            let list = &mut capture.commands;
            list.push(&[0x3f10013f, 0x100000]);
            list.push(&[0x2d000000, 0x5003c0]);
            // The first 304 pixels alone reach the width threshold.
            // The final 16 pixels must still stay with their neighbours.
            list.push(&[0x244c0200, 0x100, 0, 0x04000400]);
            list.push(&[0x24500200, 0x4c0100, 0, 0x04000400]);
            list.push(&[0x24280100, 0, 0, 0x04000400]);
            list.push(&[0x24500100, (640 + gap) << 12, 0, 0x04000400]);
            if sync {
                list.push(&[0x29000000, 0]);
            }
            let mut camera = vec![false; list.len()];
            for _ in 0..count {
                list.push(&[0x088003c0, 0, 320 << 16, 0, 0, 0, 0, 0]);
            }
            camera.resize(list.len(), true);
            let marked = backdrops(
                &capture,
                &camera,
                State::default(),
                &mut Backdrop::default(),
            );
            let scene = !sync && count >= 20;
            assert_eq!(&marked[2..4], &[scene, scene]);
            assert_eq!(&marked[4..6], &[sky, sky]);
        }
    }

    #[test]
    fn only_immovable_draws_pin_a_stroke_and_only_for_a_recent_layout() {
        let mut vi = [0; 14];
        vi[0] = 2;
        vi[1] = 0x100000;
        vi[2] = 320;
        vi[9] = (108 << 16) | 748;
        vi[10] = (34 << 16) | 514;
        vi[12] = 512;
        vi[13] = 1024;
        let stroke = [0x36000080 | (253 << 14), 0x80 | (242 << 14)];
        let draw = |layer: &mut Layer, depth: bool| {
            let mut capture = RdpCapture::default();
            let list = &mut capture.commands;
            list.push(&[0x3f10013f, vi[1]]);
            list.push(&[0x2d000000, 0x5003c0]);
            list.push(&[0x2f000000, 0]);
            for _ in 0..20 {
                list.push(&[0x088003c0, 0, 320 << 16, 0, 0, 0, 0, 0]);
            }
            list.push(&[0x24000100 | (238 << 14), 0x80 | (206 << 14), 0, 0x04000400]);
            list.push(&[0x2f300000, 0]);
            list.push(&stroke);
            list.push(&[0x2f000000, if depth { 0x30 } else { 0 }]);
            list.push(&[0x24000100 | (282 << 14), 0x80 | (258 << 14), 0, 0x04000400]);
            list.push(&[0x29000000, 0]);
            // A mark on texture coordinates alone does not pin a rectangle.
            layer.camera = (0..list.len())
                .map(|i| (3..23).contains(&i) || i == 27)
                .collect();
            layer.reshape(&mut capture, &Default::default());
            capture.commands.iter().any(|c| c == stroke)
        };
        let mut layer = Layer::default();
        layer.shown(vi, 8 << 20);
        assert!(!draw(&mut layer, false));
        assert!(!draw(&mut layer, true));
        let mut idle = layer.clone();
        for _ in 0..8 {
            idle.shown(vi, 8 << 20);
        }
        assert!(!draw(&mut idle, false));
        let mut changed = layer.clone();
        let mut wide = vi;
        wide[2] = 640;
        wide[12] = 1024;
        changed.shown(wide, 8 << 20);
        changed.shown(vi, 8 << 20);
        assert!(!draw(&mut changed, false));
        layer.shown(vi, 8 << 20);
        assert!(draw(&mut layer, true));
    }

    #[test]
    fn a_line_of_type_is_not_a_panel() {
        for rows in [[0, 64], [0, 4]] {
            let mut g = Gauges::default();
            g.fixed.push(Strip {
                left: 0,
                right: 32,
                rows,
            });
            let step = if rows[1] == 4 { 128 } else { 40 };
            g.movable.extend((0..4).map(|i| Strip {
                left: i * step,
                right: (i + 1) * step,
                rows,
            }));
            assert!(g.finish(320).previous.is_empty());
        }
    }

    #[test]
    fn a_tiled_banner_is_not_a_dial_even_next_to_a_fixed_piece() {
        let tile = |left| Strip {
            left,
            right: left + 128,
            rows: [0, 128],
        };
        for (origin, count, kept) in [(0, 3, 3), (0, 10, 0), (320, 3, 0)] {
            let mut g = Gauges::default();
            g.fixed.push(tile(origin));
            g.movable.extend((0..count).map(|i| tile(origin + 128 * i)));
            assert_eq!(g.finish(320).previous.len(), kept);
        }
    }

    #[test]
    fn a_chain_includes_all_anchors_in_either_draw_order() {
        let piece = |l: u32, r: u32| Strip {
            left: 4 * l,
            right: 4 * r,
            rows: [0, 64],
        };
        for (joint, right) in [(70, 90), (120, 170)] {
            for reverse in [false, true] {
                let mut g = Gauges::default();
                g.fixed.extend([piece(0, 36), piece(joint, right)]);
                if reverse {
                    g.fixed.reverse();
                }
                g.movable.push(piece(41, joint));
                assert_eq!(g.finish(320).previous.is_empty(), right > 160);
            }
        }
    }

    #[test]
    fn adjoining_depth_writes_cannot_extend_a_gauge_into_the_scene() {
        let tile = |left| Strip {
            left,
            right: left + 128,
            rows: [0, 64],
        };
        for reverse in [false, true] {
            let mut g = Gauges::default();
            g.fixed.extend((1..10).map(|n| tile(128 * n)));
            if reverse {
                g.fixed.reverse();
            }
            g.movable.push(tile(0));
            assert_eq!(g.finish(320).previous.len(), 1);
        }
    }

    #[test]
    fn a_later_depth_write_pins_only_its_connected_dial_in_the_next_picture() {
        let state = State {
            color: [0x3f10013f, 0x100000],
            clip: [0x2d000000, 0x5003c0],
            mode: [0x2f000000, 0],
            ..State::default()
        };
        let rect = |left: u32, right: u32| {
            [
                0x24000100 | (right << 14),
                0x80 | (left << 14),
                0,
                0x04000400,
            ]
        };
        let mut scene = RdpCapture::default();
        for _ in 0..20 {
            scene
                .commands
                .push(&[0x088003c0, 0, 320 << 16, 0, 0, 0, 0, 0]);
        }
        let mut dial = RdpCapture::default();
        dial.commands.push(&rect(210, 242));
        dial.commands.push(&rect(242, 254));
        dial.commands.push(&rect(30, 60));
        dial.submission_boundaries.push(1);
        let mut end = RdpCapture::default();
        end.commands.push(&[0x2f000000, 0x34]);
        end.commands.push(&rect(258, 282));
        end.commands.push(&[0x29000000, 0]);
        let mut past = Backdrop::default();
        for fixed in [false, true, false] {
            backdrops(&scene, &[true; 20], state, &mut past);
            let keep = backdrops(&dial, &[false; 3], state, &mut past);
            assert_eq!(keep, [fixed, fixed, false]);
            if fixed {
                // No matching anchor this picture. Do not keep the hint.
                past.finish(320);
            } else {
                backdrops(&end, &[false; 3], state, &mut past);
            }
        }
        let mut empty = Backdrop::default();
        backdrops(&dial, &[false; 3], state, &mut empty);
        backdrops(&end, &[false; 3], state, &mut empty);
        assert!(empty.gauges.previous.is_empty());
    }

    #[test]
    fn inset_camera_and_flat_depth_pieces_anchor_a_gauge_but_scene_geometry_does_not() {
        let state = State {
            color: [0x3f10013f, 0x100000],
            clip: [0x2d000000, 0x5003c0],
            mode: [0x2f000000, 0],
            ..State::default()
        };
        let inset = State {
            clip: [0x2d380000, 0x4803c0],
            ..state
        };
        let depth = State {
            mode: [0x2f000000, 0x30],
            ..state
        };
        let panel = [0x24480100, 0x00380080, 0, 0x04000400];
        let flat = [
            0x09800100,
            0x01000080,
            0,
            0,
            240 << 16,
            0,
            260 << 16,
            0,
            0,
            0,
            0,
            0,
        ];
        let mut sloping = flat;
        sloping[9] = 1;
        let mut large = flat;
        large[4] = 180 << 16;
        for (s, c, marked, expected) in [
            (inset, flat, true, true),
            (state, flat, true, false),
            (depth, flat, false, true),
            (
                State {
                    mode: [0x2f000000, 0x20],
                    ..state
                },
                flat,
                false,
                false,
            ),
            (depth, sloping, false, false),
            (depth, large, false, false),
            (state, flat, false, false),
        ] {
            let mut g = Gauges::default();
            g.observe(s, &c, marked);
            g.observe(state, &panel, false);
            let mut next = g.finish(320);
            assert_eq!(next.observe(state, &panel, false), expected);
            assert!(!next.observe(
                State {
                    color: [0x3f10027f, 0x200000],
                    ..state
                },
                &panel,
                false
            ));
        }
        let mut g = Gauges::default();
        g.observe(depth, &[0x24500100, 0x003c0080, 0, 0], false);
        assert!(g.fixed.is_empty());
        g.observe(depth, &flat, false);
        for _ in 0..256 {
            g.observe(state, &panel, false);
        }
        assert!(g.finish(320).previous.is_empty());
    }

    #[test]
    fn scenery_redrawn_only_now_and_then_stays_wide_but_other_rows_do_not() {
        let wall = |top: u32| {
            [(0, 160), (160, 320)]
                .map(|(l, r)| [0x24000080 + (r << 14) + top, (l << 14) + top, 0, 0])
        };
        // Every tile arrives by itself, before the camera's scene.
        let draw = |past: &mut Backdrop, page: &[[u32; 4]], scene: bool, split: bool| {
            let mut capture = RdpCapture::default();
            let list = &mut capture.commands;
            list.push(&[0x3f10013f, 0x100000]);
            list.push(&[0x2d000000, 0x5003c0]);
            list.push(&[0x2f000000, 0]);
            page.iter().for_each(|c| list.push(c));
            if split {
                capture.submission_boundaries = (4..=list.len()).collect();
            }
            let mut camera = vec![false; list.len()];
            if scene {
                for _ in 0..20 {
                    list.push(&[0x088003c0, 0, 320 << 16, 0, 0, 0, 0, 0]);
                }
                camera.resize(list.len(), true);
            }
            // The scene may sit between two fences of its own.
            list.push(&[0x29000000, 0]);
            list.push(&[0x29000000, 0]);
            camera.resize(list.len(), false);
            let keep = backdrops(&capture, &camera, State::default(), past);
            keep[3..3 + page.len()].iter().filter(|&&kept| kept).count()
        };
        let picture =
            |past: &mut Backdrop, page: &[[u32; 4]], scene: bool| draw(past, page, scene, true);
        let mut past = Backdrop::default();
        assert_ne!(picture(&mut past, &wall(0), true), 2);
        for _ in 0..3 {
            picture(&mut past, &[], true);
        }
        let rested = past.clone();
        assert_eq!(picture(&mut past, &wall(0), true), 2);
        // A menu that opens over such a scene has rows of its own.
        let mut menu = rested.clone();
        assert_eq!(picture(&mut menu, &wall(64), false), 0);
        assert_eq!(picture(&mut menu, &wall(0), false), 0);

        let mut panel = rested.clone();
        assert_eq!(picture(&mut panel, &wall(0)[..1], true), 1);
        assert_eq!(picture(&mut panel, &wall(0)[..1], true), 0);
        let mut mixed = Backdrop::default();
        let both = [wall(0), wall(128)].concat();
        picture(&mut mixed, &both, true);
        picture(&mut mixed, &[], true);
        let mut partial = both.clone();
        partial.remove(1);
        assert_eq!(picture(&mut mixed, &partial, false), 3);
        picture(&mut mixed, &[], true);
        assert_eq!(picture(&mut mixed, &partial, false), 2);
        let mut grouped = rested.clone();
        for expected in [2, 2, 2, 0] {
            assert_eq!(draw(&mut grouped, &wall(0), false, false), expected);
        }
        // Keep the hint through two isolated redraws. More is a menu.
        past = rested;
        for expected in [2, 2, 2, 0] {
            assert_eq!(picture(&mut past, &wall(0), false), expected);
        }
        // Back in the scene after the menu, the wall is known again.
        picture(&mut past, &[], true);
        assert_eq!(picture(&mut past, &wall(0), true), 2);
    }

    #[test]
    fn scenery_in_columns_or_flat_triangles_stays_wide_in_the_next_picture() {
        let tile = |l: u32, r: u32, top: u32| [0x24000100 + (r << 14) + top, (l << 14) + top, 0, 0];
        let half = |l: u32, r: u32, top: u32| {
            let bottom = top + 256;
            [
                0x08800000 | bottom,
                bottom << 16 | top,
                0,
                0,
                l << 16,
                0,
                r << 16,
                0,
            ]
        };
        let mut past = Backdrop::default();
        let mut state = State::default();
        let mut picture = |origin: u32, mode: u32, page: &[Vec<u32>]| {
            let mut capture = RdpCapture::default();
            let list = &mut capture.commands;
            list.push(&[0x3f10013f, origin]);
            list.push(&[0x2d000000, 0x5003c0]);
            list.push(&[0x2f000000, mode]);
            page.iter().for_each(|c| list.push(c));
            let mut camera = vec![false; list.len()];
            for _ in 0..20 {
                list.push(&[0x088003c0, 0, 320 << 16, 0, 0, 0, 0, 0]);
            }
            camera.resize(list.len(), true);
            let keep = backdrops(&capture, &camera, state, &mut past);
            capture.commands.iter().for_each(|c| state.observe(c));
            keep[3..3 + page.len()].to_vec()
        };
        // The left half of every row comes first. The page then scrolls.
        let columns = |top: u32| {
            [
                (0, 160, top),
                (0, 160, top + 256),
                (160, 320, top),
                (160, 320, top + 256),
            ]
            .map(|(l, r, y)| tile(l, r, y).to_vec())
        };
        assert_eq!(picture(0x100000, 0, &columns(64)), [false; 4]);
        assert_eq!(picture(0x200000, 0, &columns(80)), [true; 4]);
        assert_eq!(
            picture(0x100000, 0, &[tile(152, 168, 100).to_vec()]),
            [false]
        );
        picture(0x200000, 0, &columns(80));
        // A lone half is a panel, also where the page was before.
        assert_eq!(picture(0x100000, 0, &columns(64)[..1]), [true]);
        assert_eq!(picture(0x200000, 0, &columns(64)[..1]), [false]);

        let mut interrupted = columns(64).to_vec();
        interrupted.insert(2, vec![0x365003c0, 0]);
        picture(0x100000, 0, &interrupted);
        assert_eq!(picture(0x200000, 0, &columns(64)[..1]), [false]);
        let gap = [half(0, 159, 0).to_vec(), half(160, 320, 0).to_vec()];
        assert_eq!(picture(0x100000, 0, &gap), [false; 2]);
        let centered = [
            half(0, 160, 0).to_vec(),
            half(160, 320, 0).to_vec(),
            half(152, 168, 0).to_vec(),
        ];
        assert_eq!(picture(0x200000, 0, &centered), [true, true, false]);
        // Flat triangles count unless they blend with the image.
        let sky = [half(0, 160, 0).to_vec(), half(160, 320, 0).to_vec()];
        for (mode, expected) in [(0x0f0a4000, true), (0x00504240, false)] {
            picture(0x100000, mode, &sky);
            assert_eq!(picture(0x200000, mode, &sky), [expected; 2], "{mode:08x}");
        }

        // A game may also submit every piece by itself.
        let mut past = Backdrop::default();
        let mut state = State::default();
        let mut picture = |origin: u32, page: &[Vec<u32>]| {
            let mut capture = RdpCapture::default();
            let list = &mut capture.commands;
            for c in [
                [0x3f10013f, origin],
                [0x2d000000, 0x5003c0],
                [0x2f000000, 0],
            ] {
                list.push(&c);
            }
            page.iter().for_each(|c| list.push(c));
            capture.submission_boundaries = (4..=list.len()).collect();
            let mut camera = vec![false; list.len()];
            for _ in 0..20 {
                list.push(&[0x088003c0, 0, 320 << 16, 0, 0, 0, 0, 0]);
            }
            camera.resize(list.len(), true);
            let keep = backdrops(&capture, &camera, state, &mut past);
            capture.commands.iter().for_each(|c| state.observe(c));
            keep[3..3 + page.len()].to_vec()
        };
        // Each half may be a run of several tiles. Scrolling sideways
        // moves their sides and cuts the outer ones. The broad triangles
        // above them say nothing about the size of a tile.
        let runs = |by: u32| {
            let sides = [0, 80 - by, 160 - by, 240 - by, 320 - by, 320];
            [0, 2]
                .into_iter()
                .flat_map(|half| [64, 320].map(|top| (half, top)))
                .flat_map(|(half, top)| {
                    (half..half + 2 + half / 2).map(move |i| (sides[i], sides[i + 1], top))
                })
                .filter(|(l, r, _)| l < r)
                .map(|(l, r, top)| tile(l, r, top).to_vec())
                .chain([half(0, 300, 640).to_vec(), half(20, 320, 640).to_vec()])
                .collect::<Vec<_>>()
        };
        picture(0x100000, &runs(0));
        let scrolled = runs(5);
        let keep = picture(0x200000, &scrolled);
        assert_eq!(keep, vec![true; scrolled.len()]);
        let score = [tile(152, 168, 100).to_vec()];
        assert_eq!(picture(0x100000, &score), [false]);
        // A narrow final column must not reduce the width threshold.
        for sides in [[(0, 300), (300, 320)], [(300, 320), (0, 300)]] {
            let asymmetric = sides
                .into_iter()
                .flat_map(|(l, r)| [64, 320].map(|y| tile(l, r, y).to_vec()))
                .collect::<Vec<_>>();
            picture(0x200000, &asymmetric);
            assert_eq!(picture(0x100000, &score), [false]);
        }
        // The sides of a small score window are not scenery edges.
        let narrow = vec![0x2d260000, 0x2a03c0];
        picture(0x200000, &columns(64));
        assert_eq!(
            picture(0x100000, &[narrow.clone(), score[0].clone()]),
            [false; 2]
        );
        // Clipping leaves pieces of a tile in any order, the first of
        // them away from the edge and some inside the row so far.
        let clipped = [
            (15, 158),
            (0, 158),
            (58, 158),
            (140, 158),
            (158, 203),
            (158, 318),
            (218, 318),
            (158, 190),
            (318, 319),
            (318, 320),
        ];
        for mirrored in [false, true] {
            let pieces = clipped.map(|(l, r)| {
                let (l, r) = if mirrored { (320 - r, 320 - l) } else { (l, r) };
                half(l, r, 0).to_vec()
            });
            picture(0x200000, &pieces);
            assert_eq!(picture(0x300000, &pieces), [true; 10]);
        }
        assert_eq!(picture(0x100000, &centered[2..]), [false]);
        picture(0x200000, &sky);
        assert_eq!(
            picture(0x100000, &[narrow, centered[2].clone()]),
            [false; 2]
        );
    }

    #[test]
    fn a_wipe_past_the_screen_covers_the_sides_but_a_sliding_panel_does_not() {
        let clip = [0x2d000000, 0x5003c0];
        let squeezed = [0x2d0a0000, 0x4603c0];
        // Left edge, right edge and the window the piece is drawn in.
        for (left, right, window) in [
            (-320, 30, clip),
            (160, 400, clip),
            (-80, 10, squeezed),
            (-20, 200, squeezed),
        ] {
            let mut layer = Layer::default();
            layer.screens.push_front(Screen {
                origin: 0x100000,
                width: 320,
                columns: 320,
                size: 2,
                rows: 240,
                changes: 0,
                idle: 0,
            });
            let mut capture = RdpCapture::default();
            for c in [[0x3f10013f, 0x100000], clip, [0x2f000000, 0x00504340]] {
                capture.commands.push(&c);
            }
            capture
                .commands
                .push(&[0x088003c0, 0, 320 << 16, 0, 0, 0, 0, 0]);
            let edge = |v: i32| (v << 16) as u32;
            let piece = [0x08800200, 0x02000100, 0, 0, edge(left), 0, edge(right), 0];
            capture.commands.push(&piece);
            layer.camera = vec![false, false, false, true, false];
            layer.reshape(&mut capture, &Default::default());
            let list: Vec<_> = capture.commands.iter().collect();
            let at = list.iter().rposition(|c| op(c) == 8).unwrap();
            assert_eq!(list[at - 1], window, "{left}..{right}");
        }
    }

    #[test]
    fn cutout_samples_reach_all_four_source_columns_without_overdraw_of_blended_art() {
        let mut state = State {
            mode: [0xef008cff, 0x0f0a4201],
            ..Default::default()
        };
        let original = [0x24010040, 0, 0, 0x04000400];
        let mut piece = original;
        assert!(rectangle(&mut piece, 320, 0));
        let samples = cutout(state, &original, &piece).unwrap();
        let mut columns = [false; 4];
        for sample in samples {
            assert_eq!(sample[..2], piece[..2]);
            for x in 0..3 {
                let column = (((sample[2] >> 16) << 5) + x * (sample[3] >> 16)) >> 10;
                columns[column as usize] = true;
            }
        }
        assert_eq!(columns, [true; 4]);
        state.observe(&[0xf8000000, 0x11223344]);
        let mut out = RdpCommands::default();
        draw_cutout(state, samples, &mut out);
        assert_eq!(out[7], [0x38000000, 0x11223344]);
        assert_eq!(out[8], state.mode);
        state.mode[0] = 0xef008cef; // independently seeded alpha noise
        assert!(cutout(state, &original, &piece).is_none());
        state.mode[0] = 0xef008cff;
        for bit in [1, 2, 8, 16, 32, 64, 128, 0x400000, 0x4000] {
            state.mode[1] = 0x0f0a4201 ^ bit;
            assert!(cutout(state, &original, &piece).is_none());
        }
    }

    #[test]
    fn alternating_parities_refresh_only_previously_paired_images() {
        let mut vi = [0; 14];
        vi[0] = 0x42;
        vi[2] = 624;
        vi[9] = (108 << 16) | 732;
        vi[10] = (34 << 16) | 514;
        vi[12] = 1024;
        vi[13] = 0x02000800;
        let stride = 624 * 2;
        let [a, b, c] = [0x100000, 0x200000, 0x300000];
        let mut layer = Layer::default();
        for origin in [a, a + stride, b, b + stride, c, c + stride] {
            vi[1] = origin;
            layer.shown(vi, 8 << 20);
        }
        for _ in 0..60 {
            for origin in [a, b + stride, 0x400000] {
                vi[1] = origin;
                layer.shown(vi, 8 << 20);
            }
        }
        assert_eq!(layer.screens.iter().filter(|s| !s.stale()).count(), 2);
        for origin in [a, b] {
            assert!(
                layer
                    .screens
                    .iter()
                    .any(|s| s.origin == origin && s.rows == 480)
            );
        }
        // A field from a much smaller window cannot prolong the pair.
        vi[10] -= 200;
        for _ in 0..10 {
            for origin in [a, b + stride] {
                vi[1] = origin;
                layer.shown(vi, 8 << 20);
            }
        }
        assert!(layer.screens.iter().all(Screen::stale));
    }

    #[test]
    fn a_scene_filtered_through_another_format_stays_wide() {
        let base = 0x100000;
        for (between, wide) in [([0x3f88027f, base], true), ([0x3f88027f, 0x300000], false)] {
            let mut layer = Layer::default();
            layer.screens.push_front(Screen {
                origin: base,
                width: 320,
                columns: 320,
                size: 2,
                rows: 240,
                changes: 0,
                idle: 0,
            });
            let mut capture = RdpCapture::default();
            let list = &mut capture.commands;
            list.push(&[0x3f10013f, base]);
            list.push(&[0x2d000000, 0x5003c0]);
            list.push(&[0x2f000000, 0]);
            list.push(&[0x088003c0, 0x03c00000, 0, 0, 0, 0, 320 << 16, 0]);
            list.push(&between);
            list.push(&[0x3f10013f, base]);
            let whole = [0x245003c0, 0, 0, 0x04000400];
            list.push(&whole);
            layer.camera = (0..list.len()).map(|i| i == 3).collect();
            layer.reshape(&mut capture, &Default::default());
            assert_eq!(capture.commands.iter().any(|c| c == whole), wide);
        }
    }

    #[test]
    fn a_current_pair_outranks_a_dormant_alias_and_survives_eviction() {
        let mut vi = [0; 14];
        vi[0] = 0x42;
        vi[2] = 624;
        vi[9] = (108 << 16) | 732;
        vi[12] = 1024;
        vi[13] = 0x02000800;
        let stride = 1248;
        let a = 0x100000;
        let mut layer = Layer::default();
        let mut show = |layer: &mut Layer, origin, end: u32| {
            vi[1] = origin;
            vi[10] = (34 << 16) | end;
            layer.shown(vi, 8 << 20);
        };
        show(&mut layer, a, 314);
        show(&mut layer, a + stride, 314);
        show(&mut layer, a + 2 * stride, 514);
        show(&mut layer, a + 3 * stride, 514);
        for _ in 0..6 {
            show(&mut layer, a, 314);
            show(&mut layer, 0x200000, 314);
        }
        let state = State {
            color: [0x3f10026f, a],
            clip: [0x2d000000, 0x9c0780],
            mode: [0x2f000000, 0],
            ..State::default()
        };
        for scene in [true, false] {
            assert_eq!(
                state
                    .visible(&layer.screens, scene)
                    .unwrap()
                    .clip
                    .map(|v| v & 4095),
                [0, 1120]
            );
        }
        let mut layer = Layer::default();
        show(&mut layer, a, 514);
        show(&mut layer, a + stride, 514);
        // A shifted pair shares one field with a dormant image. Its
        // last row no longer covers the old image's last row.
        let mut shifted = layer.clone();
        for _ in 0..300 {
            show(&mut shifted, 2 * a, 514);
        }
        show(&mut shifted, a - stride, 514);
        show(&mut shifted, a, 514);
        assert!(state.visible(&shifted.screens, false).is_none());

        for buffer in 2..=7 {
            show(&mut layer, buffer * a, 514);
            show(&mut layer, buffer * a + stride, 514);
            show(&mut layer, a, 514);
        }
        assert_eq!(layer.screens.len(), 6);
        assert!(state.visible(&layer.screens, false).is_some());
    }

    #[test]
    fn copy_releases_only_its_own_clamp_then_restores_it() {
        let mut state = State::default();
        let copy = [0x24100040, 3 << 24, 0, 0x10000400];
        state.observe(&[0x32001000, 0x02040040]);
        let mut unknown = RdpCommands::default();
        copy_scaled(state, &copy, &mut unknown);
        assert_eq!(unknown[4], copy);
        let mut rdp = super::super::RdpState::default();
        for op in [0x32, 0x30, 0x34, 0x33] {
            let load = [(op << 24) | 0x4020, 0x03080040];
            state.observe(&load);
            rdp.record(&load);
            for source in [state, Layer::from_state(&rdp).state] {
                let mut commands = RdpCommands::default();
                copy_scaled(source, &copy, &mut commands);
                assert_eq!(commands[4], [0x32004020, 0x03ffffff]);
                assert_eq!(commands[5], copy);
                assert_eq!(commands[7], [0x32004020, 0x03080040]);
            }
        }
    }

    #[test]
    fn one_pixel_texture_strokes_move_even_when_both_edges_round_together() {
        let mut stroke = [0x2400c020, 8 << 12, 0, 0x4000400];
        assert_eq!(edge(8, 320), edge(12, 320));
        assert!(rectangle(&mut stroke, 320, 0));
        assert_eq!((x(stroke[1]), x(stroke[0])), (168, 172));
    }

    #[test]
    fn column_runs_never_bridge_a_gap_or_borrow_other_rows() {
        let s = State {
            color: [0x3f10013f, 0x100000],
            clip: [0x2d000000, 0x5003c0],
            ..Default::default()
        };
        let mut pages = Pages::default();
        for pass in 0..3 {
            let mut runs = Runs::default();
            for top in (0..640).step_by(32) {
                assert!(!runs.spans(
                    s,
                    Strip {
                        rows: [top, top + 32],
                        left: 0,
                        right: 640
                    },
                    &mut pages
                ));
            }
            for top in (0..640).step_by(32) {
                let gap = pass == 1 && top == 32;
                let tile = Strip {
                    rows: [top, top + 32],
                    left: if gap { 644 } else { 640 },
                    right: 1280,
                };
                assert_eq!(runs.spans(s, tile, &mut pages), pass == 1 && !gap);
            }
            pages.finish(320);
        }
    }

    #[test]
    fn menu_triangle_only_blacks_whole_rows_inside_its_vertical_extent() {
        let mut layer = Layer::default();
        layer.screens.push_front(Screen {
            origin: 0x100000,
            width: 320,
            columns: 320,
            size: 2,
            rows: 240,
            changes: 0,
            idle: 0,
        });
        let mut capture = RdpCapture::default();
        for c in [
            [0x3f10013f, 0x100000],
            [0x2d000000, 0x5003c0],
            [0x37000000, 0],
            [0x2f000000, 0],
        ] {
            capture.commands.push(&c);
        }
        capture
            .commands
            .push(&[0x08800201, 0x02010101, 0, 0, 0, 0, 320 << 16, 0]);
        layer.camera = vec![false; 5];
        layer.reshape(&mut capture, &Default::default());
        let rows: Vec<_> = capture
            .commands
            .iter()
            .filter(|c| op(c) == 0x36)
            .map(|c| (c[1] & 4095, (c[0] & 4095) + 4))
            .collect();
        assert_eq!(rows, [(260, 512); 2]);
    }

    #[test]
    fn panel_preserves_opaque_sides_but_a_fade_needs_bars() {
        for (mode, switch, expected) in [(0x4000, false, 0), (0x4040, false, 2), (0x4000, true, 2)]
        {
            let mut layer = Layer::default();
            let mut capture = RdpCapture::default();
            for origin in [0x100000, 0x200000] {
                layer.screens.push_front(Screen {
                    origin,
                    width: 320,
                    columns: 320,
                    size: 2,
                    rows: 240,
                    changes: 0,
                    idle: 0,
                });
            }
            for c in [
                [0x3f10013f, 0x100000],
                [0x2d000000, 0x5003c0],
                [0x37000000, 0],
                [0x2f000000, mode],
            ] {
                capture.commands.push(&c);
            }
            capture
                .commands
                .push(&[0x088003c0, 0x03c00000, 0, 0, 0, 0, 320 << 16, 0]);
            layer.camera = vec![false; 5];
            layer.reshape(&mut capture, &Default::default());
            let mut panel = RdpCapture::default();
            if switch {
                panel.commands.push(&[0x3f10013f, 0x200000]);
            }
            panel.commands.push(&[0x2f000000, 0x4040]);
            panel
                .commands
                .push(&[0x08800200, 0x02000100, 0, 0, 0, 0, 320 << 16, 0]);
            layer.camera = vec![false; panel.commands.len()];
            layer.reshape(&mut panel, &Default::default());
            assert_eq!(
                panel.commands.iter().filter(|c| op(c) == 0x36).count(),
                expected
            );
        }
    }

    #[test]
    fn only_showing_the_drawn_image_retires_scene_and_background_hints() {
        for camera in [true, false] {
            for (origin, expected) in [(0x200000, 0), (0x100000, 2), (0x100000 + 4 * 640, 2)] {
                let mut layer = Layer::default();
                let mut vi = [0; 14];
                vi[0] = 2;
                vi[1] = 0x100000;
                vi[2] = 320;
                vi[9] = (108 << 16) | 748;
                vi[10] = (34 << 16) | 514;
                vi[12] = 512;
                vi[13] = 1024;
                layer.shown(vi, 8 << 20);
                let mut capture = RdpCapture::default();
                for c in [
                    [0x3f10013f, vi[1]],
                    [0x2d000000, 0x5003c0],
                    [0x37000000, 0],
                    [0x2f000000, 0x4000],
                ] {
                    capture.commands.push(&c);
                }
                capture
                    .commands
                    .push(&[0x088003c0, 0x03c00000, 0, 0, 0, 0, 320 << 16, 0]);
                capture.commands.push(&[0x29000000, 0]);
                layer.camera = vec![false; 6];
                layer.camera[4] = camera;
                layer.reshape(&mut capture, &Default::default());
                vi[1] = origin;
                layer.shown(vi, 8 << 20);
                let mut panel = RdpCapture::default();
                panel.commands.push(&[0x2f000000, 0x4040]);
                panel
                    .commands
                    .push(&[0x08800200, 0x02000100, 0, 0, 0, 0, 320 << 16, 0]);
                layer.camera = vec![false; 2];
                layer.reshape(&mut panel, &Default::default());
                assert_eq!(
                    panel.commands.iter().filter(|c| op(c) == 0x36).count(),
                    expected,
                    "camera={camera} origin={origin}"
                );
            }
        }
    }

    #[test]
    fn clipped_shade_pieces_need_no_other_submission() {
        let mut s = State {
            color: [0x3f10013f, 0x100000],
            clip: [0x2d000000, 0x5003c0],
            mode: [0x2f000000, 0x4040],
            ..Default::default()
        };
        let part = |left: u32, right: u32, top: u32, bottom: u32| {
            [
                0x08800000 | bottom,
                top,
                right << 16,
                0,
                left << 16,
                0,
                0,
                0,
            ]
        };
        assert!(!s.shade_corner(&part(0, 320, 32, 32)));
        assert!(s.shade_corner(&part(0, 320, 0, 16)));
        assert!(s.shade_corner(&part(0, 40, 0, 960)));
        assert!(s.shade_corner(&part(100, 320, 80, 960)));
        assert!(!s.shade_corner(&part(40, 320, 80, 896)));
        assert!(!s.shade_corner(&part(0, 40, 0, 32)));
        // Rounding may end a clipped piece one pixel outside.
        let outside = |pixels: i32| part(-pixels as u32, 200, 0, 960);
        assert!(s.shade_corner(&outside(1)));
        assert!(!s.shade_corner(&outside(10)));
        s.mode[1] = 0x4000;
        assert!(!s.shade_corner(&part(0, 320, 0, 16)));
    }

    #[test]
    fn inset_scene_with_separate_tiles_and_camera_fence() {
        let s = State {
            color: [0x3f10013f, 0x100000],
            clip: [0x2d048000, 0x4b83c0],
            mode: [0x2f000000, 0x4000],
            ..Default::default()
        };
        assert!(s.screen_overlay(&[0x360683c0, 72 << 12], true));
        assert!(!s.screen_overlay(&[0x361403c0, 240 << 12], true));
        let first = [0x24280100, 72 << 12, 0, 0x4000400];
        let last = [0x244b8100, 640 << 12, 0, 0x4000400];
        for (left, expected) in [(18, true), (28, false)] {
            let tri = [0x088003c0, 0x03c00000, 0, 0, left << 16, 0, 302 << 16, 0];
            assert_eq!(s.screen_overlay(&tri, false), expected);
            let mut past = Backdrop::default();
            let mut page = RdpCapture::default();
            page.commands.push(&first);
            page.submission_boundaries.push(1);
            page.commands.push(&last);
            page.commands.push(&[0x29000000, 0]);
            assert_eq!(backdrops(&page, &[false; 3], s, &mut past), [false; 3]);
            let mut camera = RdpCapture::default();
            for _ in 0..20 {
                camera.commands.push(&tri);
            }
            camera.commands.push(&[0x29000000, 0]);
            backdrops(&camera, &[true; 21], s, &mut past);
            let mut transition = past.clone();
            let mut hud = RdpCapture::default();
            hud.commands.push(&[0x24280100, 608 << 12, 0, 0x4000400]);
            hud.commands.push(&[0x29000000, 0]);
            assert_eq!(backdrops(&hud, &[false; 2], s, &mut transition), [false; 2]);
            assert_eq!(
                backdrops(&page, &[false; 3], s, &mut transition),
                [false; 3]
            );
            assert_eq!(
                backdrops(&page, &[false; 3], s, &mut past),
                [expected, expected, false]
            );
        }
    }

    #[test]
    fn a_partial_color_fill_consumes_the_hint_but_a_depth_clear_does_not() {
        let s = State {
            color: [0x3f10013f, 0x100000],
            depth: 0x100000,
            clip: [0x2d000000, 0x5003c0],
            ..Default::default()
        };
        let mut past = Backdrop {
            uncorrected: Some(320),
            ..Default::default()
        };
        let mut capture = RdpCapture::default();
        let fill = [0x360c8080, 0x00028020];
        for c in [
            fill,
            [0x29000000, 0],
            [0x3f10013f, 0x200000],
            fill,
            [0x29000000, 0],
            fill,
        ] {
            capture.commands.push(&c);
        }
        let keep = backdrops(&capture, &[false; 6], s, &mut past);
        assert!(keep[3]);
        assert!(!keep[5]);
    }

    #[test]
    fn only_sloped_depth_without_a_camera_keeps_the_next_picture_unchanged() {
        for (slope, mode, marked, expected) in [
            (1, 16, false, true),
            (0, 16, false, false),
            (1, 20, false, false),
            (1, 16, true, false),
        ] {
            let s = State {
                color: [0x3f10013f, 0x100000],
                clip: [0x2d000000, 0x5003c0],
                mode: [0x2f000000, mode],
                ..Default::default()
            };
            let mut capture = RdpCapture::default();
            for _ in 0..20 {
                capture.commands.push(&[
                    0x098003c0,
                    0x03c00000,
                    0,
                    0,
                    0,
                    0,
                    320 << 16,
                    0,
                    0,
                    slope,
                    0,
                    0,
                ]);
            }
            capture.commands.push(&[0x29000000, 0]);
            capture.commands.push(&[0x3f10013f, 0x200000]);
            capture.commands.push(&[0x24280100, 0, 0, 0x4000400]);
            capture.commands.push(&[0x29000000, 0]);
            capture.commands.push(&[0x24280100, 0, 0, 0x4000400]);
            let mut marks = [false; 25];
            marks[..20].fill(marked);
            let keep = backdrops(&capture, &marks, s, &mut Backdrop::default());
            assert_eq!(keep[22], expected);
            assert!(!keep[24]);
        }
    }

    #[test]
    fn a_separate_scene_needs_both_edges_before_the_next_background() {
        let state = State {
            color: [0x3f10013f, 0x100000],
            clip: [0x2d000000, 0x5003c0],
            ..Default::default()
        };
        let strip = [0x24500100, 0, 0, 0x04000400];
        for (left, right, expected) in [
            (0, 320, true),
            (40, 320, false),
            (0, 240, false),
            (40, 240, false),
        ] {
            // Flat bottom. Unused XL at zero cannot prove the left side.
            let tri = [0x088003c0, 0x03c00000, 0, 0, left << 16, 0, right << 16, 0];
            for separate in [true, false] {
                let mut past = Backdrop::default();
                let mut page = RdpCapture::default();
                page.commands.push(&strip);
                let mut scene = RdpCapture::default();
                let mut marks = vec![];
                if !separate {
                    scene.commands.push(&strip);
                    scene.submission_boundaries.push(1);
                    marks.push(false);
                } else {
                    assert!(!backdrops(&page, &[false], state, &mut past)[0]);
                }
                for _ in 0..20 {
                    scene.commands.push(&tri);
                }
                marks.resize(scene.commands.len(), true);
                scene.commands.push(&[0x29000000, 0]);
                marks.push(false);
                assert!(!backdrops(&scene, &marks, state, &mut past)[0]);
                assert_eq!(backdrops(&page, &[false], state, &mut past)[0], expected);
                let mut sync = RdpCapture::default();
                sync.commands.push(&[0x29000000, 0]);
                backdrops(&sync, &[false], state, &mut past);
                assert!(!backdrops(&page, &[false], state, &mut past)[0]);
            }
        }
    }
}
