// SPDX-License-Identifier: GPL-3.0-or-later

//! Cartridge-profile Video Interface registers, line timing and interrupt.
//!
//! The line counter follows the pinned ares comparator
//! (`ares/n64/vi/vi.cpp` and `io.cpp` at 99a40a48), which steps whole lines in
//! video clocks. Register layouts and the standard presets match pinned
//! libdragon `src/vi.h` (e356bf3f). Scanout belongs to the host renderer.

use crate::{PhysicalAddress, m1};
use sha2::{Digest, Sha256};

/// Initial horizontal interval, also used for the unprogrammed blank
/// diagnostic VI. Matches H_SYNC = 0x7ff at the IPL3 handoff.
const BLANK_STEP: u64 = 0x800;
/// Power-on VI_V_INTR in the comparator. Hardware cold values are unqualified.
const RESET_V_INTR: u16 = 0x100;

/// Readback VI registers in address order, `VI_CTRL` through `VI_Y_SCALE`.
pub(crate) const REGISTER_COUNT: usize = 14;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Vi {
    pub(crate) clock_hz: u32,
    control: u32,
    origin: u32,
    width: u32,
    v_intr: u16,
    burst: u32,
    v_sync: u16,
    h_sync: u32,
    h_sync_leap: u32,
    h_video: u32,
    v_video: u32,
    v_burst: u32,
    x_scale: u32,
    y_scale: u32,
    /// Current line in the field (9 bits).
    vcounter: u16,
    /// Interlaced field parity, reported in VI_V_CURRENT bit 0.
    field: bool,
    /// Position in the five-line H_SYNC leap pattern.
    leap_counter: u8,
    interrupt: bool,
    /// Video clocks from the profile origin to the next line start.
    next_clock: u64,
    /// CPU tick at which `next_clock` is reached.
    next_tick: u64,
    /// Nominal RDRAM service for the current line, if any remains.
    reads: Option<LineReads>,
    /// Tick of the latest active line at `V_VIDEO` start. Host pacing only.
    field_start: Option<FieldStart>,
}

/// Latch source geometry at the line boundary. Updating a register
/// mid-line cannot move a request behind the current CPU tick.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct LineReads {
    /// Absolute video clock of the left edge.
    start: u64,
    /// Byte address of the first source pixel in this line.
    origin: u32,
    /// Source pixels per output dot in 2.10 fixed point.
    step: u16,
    span: u16,
    group: u16,
    tick: u64,
}

impl LineReads {
    const PIXELS: u32 = 16;

    fn group_tick(&self, end: u64, hz: u32) -> Option<u64> {
        // Always round from the left edge. At X_SCALE 0x200 a group
        // spans 32 dots or 128 VI clocks (about 123 NTSC Count).
        let pixels = u32::from(self.group) * Self::PIXELS;
        let dot = (pixels * 1024).div_ceil(u32::from(self.step));
        let clock = self.start.checked_add(4 * u64::from(dot))?;
        if dot >= u32::from(self.span) || clock >= end {
            return None;
        }
        m1::cpu_ticks_at(u128::from(clock), u128::from(hz))
            .try_into()
            .ok()
    }
}

/// When the VI reads its picture from RDRAM, and what that costs the RDP.
/// Later fields are taken to keep the registers and nominal line length.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct PictureScan {
    /// Tick at which a picture starts, about a field ahead at most.
    start: u64,
    /// Ticks from the first picture line to the last.
    picture: u64,
    field: u64,
    /// Longer drawing time while a picture is read, in 64ths.
    share: u64,
    origin: u32,
    /// The same for what a cache line transfer and an RSP DMA take from the
    /// RDP.
    line: u8,
    dma: u8,
}

impl PictureScan {
    pub(crate) fn reads(&self, tick: u64) -> bool {
        let since = (tick.wrapping_sub(self.start) as i64).rem_euclid(self.field as i64);
        (since as u64) < self.picture
    }

    /// What a transfer beside the RDP at `tick` takes from it, if that is
    /// `ticks` with the VI off.
    pub(crate) fn traffic_ticks(&self, tick: u64, ticks: u32, dma: bool) -> u32 {
        if !self.reads(tick) {
            return ticks;
        }
        let share = u32::from(if dma { self.dma } else { self.line });
        ticks + (ticks * share + 32) / 64
    }

    /// A field has a length, and no share is above 1.
    pub(crate) fn valid(&self) -> bool {
        i64::try_from(self.field).is_ok_and(|field| field > 0) && self.line <= 64 && self.dma <= 64
    }

    /// Leaves out what only planned draws use.
    pub(crate) fn hash(&self, hash: &mut Sha256) {
        for value in [self.start, self.picture, self.field] {
            hash.update(value.to_be_bytes());
        }
        hash.update([self.line, self.dma]);
    }

    /// The extra time of a draw to `image` at `tick`, now or later, that
    /// takes `ticks` with the VI off. A `light` draw loses 25/64 as much as
    /// others in anti-aliasing modes 0 and 1. It was measured in mode 0 only.
    pub(crate) fn draw_ticks(&self, tick: u64, ticks: u64, image: u32, light: bool) -> u64 {
        if !self.reads(tick) {
            return 0;
        }
        // Reading the megabyte that is drawn to costs more, except when the
        // VI reads so little that no share was measured.
        let same = self.share != 0 && image >> 20 & 0xf == self.origin >> 20;
        let share = self.share + 2 * u64::from(same);
        let part = if light && self.line == 22 { 25 } else { 64 };
        (ticks * share * part + 32 * 64) / (64 * 64)
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct FieldStart {
    tick: u64,
    /// A field request stopped for RDP output before reporting this line.
    interrupted: bool,
}

impl Vi {
    pub(crate) fn cartridge(tv: crate::Television) -> Self {
        let mut vi = Self {
            clock_hz: tv.clock_hz(),
            control: 0,
            origin: 0,
            width: 0,
            v_intr: RESET_V_INTR,
            burst: 0,
            v_sync: 0,
            h_sync: 0,
            h_sync_leap: 0,
            h_video: 0,
            v_video: 0,
            v_burst: 0,
            x_scale: 0,
            y_scale: 0,
            vcounter: 0,
            field: false,
            leap_counter: 0,
            interrupt: false,
            next_clock: 0,
            next_tick: 0,
            reads: None,
            field_start: None,
        };
        vi.schedule(BLANK_STEP);
        vi
    }

    /// IPL1 programs V_INTR and leaves H_VIDEO and the interrupt clear.
    /// Early NTSC console captures also show BURST and H_SYNC already set
    /// before libdragon Stage 1. See the cartridge VI architecture notes.
    pub(crate) fn enter_cold_handoff(&mut self) {
        self.v_intr = 0x3ff;
        self.burst = 1;
        self.h_sync = 0x7ff;
    }

    /// Register index for the 64-byte mirrored VI register block.
    pub(crate) fn register(address: PhysicalAddress) -> Option<usize> {
        (address.0 & 0xfff0_0000 == 0x0440_0000)
            .then_some(((address.0 & 0x3f) >> 2) as usize)
            .filter(|&index| index < REGISTER_COUNT)
    }

    pub(crate) fn interrupt_pending(&self) -> bool {
        self.interrupt
    }

    fn active(&self) -> bool {
        self.control & 3 != 0
    }

    /// Nominal scanout load on RDRAM. Use whole lines as in start_line,
    /// independent of host rendering or the horizontal beam position.
    pub(crate) fn picture_line(&self) -> bool {
        let start = (self.v_video >> 17) as u16;
        let end = (self.v_video as u16) >> 1;
        self.control & 2 != 0 // RGBA16 or RGBA32
            && self.width != 0
            && (self.h_video >> 16) < (self.h_video & 0x3ff)
            && (start..end).contains(&self.vcounter)
    }

    /// The scan as the registers stand, or `None` without a picture.
    pub(crate) fn scan(&self) -> Option<PictureScan> {
        let half_lines = i64::from(self.v_sync) + 1;
        let start = i64::from(self.v_video >> 17) * 2;
        let end = (i64::from(self.v_video & 0x3ff) & !1).min(half_lines);
        let width = (self.h_video & 0x3ff).checked_sub(self.h_video >> 16)?;
        if self.control & 2 == 0 || self.width == 0 || width == 0 || start >= end {
            return None;
        }
        let ticks = |half_lines: i64| {
            let clocks = half_lines as u128 * u128::from((self.h_sync & 0xfff) + 1) / 2;
            m1::cpu_ticks_at(clocks, u128::from(self.clock_hz)) as u64
        };
        let field = ticks(half_lines);
        if field == 0 {
            return None;
        }
        // The next edge wraps the field, also when V_SYNC was lowered.
        let next_line = i64::from(self.vcounter) * 2 + 2;
        let next_line = if next_line < half_lines { next_line } else { 0 };
        // N64Research ac4def44, NTSC: v45 and task_timing v88 at 320 16-bit
        // pixels, v15 and v45 at 640. The line between them is assumed.
        // Anti-aliasing reads the lines around each one too.
        let bytes = ((width * (self.x_scale & 0xfff)) >> 10) << (self.control & 1) << 1;
        let wide = (bytes.saturating_sub(640) / 40).min(16);
        let share = match self.control >> 8 & 3 {
            0 | 1 => 8 + wide,
            2 => 2,
            _ => wide / 8,
        };
        // v56, and v59 for instruction fills, 320x240 in mode 0 and 640 wide
        // in mode 2. Not measured in mode 3 or for other widths.
        let (line, dma) = match self.control >> 8 & 3 {
            0 | 1 => (22, 16),
            2 => (9, 6),
            _ => (0, 0),
        };
        Some(PictureScan {
            start: self
                .next_tick
                .saturating_add(ticks((start - next_line).rem_euclid(half_lines))),
            picture: ticks(end - start),
            field,
            share: share.into(),
            origin: self.origin,
            line,
            dma,
        })
    }

    pub(crate) fn read(&self, register: usize) -> u32 {
        match register {
            0 => self.control,
            1 => self.origin,
            2 => self.width,
            3 => u32::from(self.v_intr),
            4 => u32::from(self.vcounter) << 1 | u32::from(self.field),
            5 => self.burst,
            6 => u32::from(self.v_sync),
            7 => self.h_sync,
            8 => self.h_sync_leap,
            9 => self.h_video,
            10 => self.v_video,
            11 => self.v_burst,
            12 => self.x_scale,
            13 => self.y_scale,
            _ => unreachable!("decoded VI register"),
        }
    }

    pub(crate) fn registers(&self) -> [u32; REGISTER_COUNT] {
        std::array::from_fn(|register| self.read(register))
    }

    /// A guest store at `tick`. Enabling a stopped VI starts a new field
    /// at the store: Accu64 #1233 (docs/qualification/timing-state.md, "VI
    /// short restart", 165a09e8) stopped an NTSC raster at CURRENT 128,
    /// which is line 64, for 0 to 4,096 Count. After every hold, CURRENT
    /// next read 2 one programmed line after the enable, and the field
    /// wrapped 783,485..783,632 Count after it. Holds longer than 4,096
    /// Count, including a VI that stayed off since reset, are inferred to
    /// behave like the 4,096-Count arm.
    ///
    /// Line 0 keeps the field parity and leap counter, and the store does
    /// not evaluate V_INTR or the field start for it. Not modeled: CURRENT
    /// keeps its stopped value until the first edge after short holds, and
    /// holds of 256..2,752 Count add an edge to 0 within 108 Count of the
    /// enable.
    pub(crate) fn write_at(&mut self, register: usize, value: u32, tick: u64) {
        let stopped = !self.active();
        self.write(register, value);
        if register == 0 && stopped && self.active() {
            let now = m1::video_clocks_at(u128::from(tick), u128::from(self.clock_hz));
            self.next_clock = now.try_into().expect("video clock fits in u64");
            self.vcounter = 0;
            self.reads = None;
            self.schedule(u64::from(self.h_sync & 0xfff) + 1);
        }
    }

    pub(crate) fn write(&mut self, register: usize, value: u32) {
        const PAIR_10: u32 = 0x03ff_03ff;
        const PAIR_12: u32 = 0x0fff_0fff;
        match register {
            // Bits 0-15 as in the comparator, plus libdragon's documented
            // dedither enable in bit 16.
            0 => self.control = value & 0x1_ffff,
            1 => self.origin = value & 0x00ff_ffff,
            2 => self.width = value & 0xfff,
            3 => self.v_intr = (value & 0x3ff) as u16,
            // Any VI_V_CURRENT store acknowledges the interrupt.
            4 => self.interrupt = false,
            5 => self.burst = value & 0x3fff_ffff,
            6 => self.v_sync = (value & 0x3ff) as u16,
            7 => self.h_sync = value & 0x001f_0fff,
            8 => self.h_sync_leap = value & PAIR_12,
            9 => self.h_video = value & PAIR_10,
            10 => self.v_video = value & PAIR_10,
            11 => self.v_burst = value & PAIR_10,
            12 => self.x_scale = value & PAIR_12,
            13 => self.y_scale = value & PAIR_12,
            _ => unreachable!("decoded VI register"),
        }
    }

    /// The scheduler stops at each service tick. Only line starts advance
    /// RI refresh. A zero-length leap can start another line on this tick.
    pub(crate) fn advance(&mut self, tick: u64, timed: bool) -> (u64, Option<PhysicalAddress>) {
        let mut lines = 0;
        while self.next_tick <= tick {
            let clock = self.next_clock;
            let duration = self.start_line(tick);
            self.schedule(duration);
            if timed {
                self.reads = self.line_reads(clock, tick);
            }
            lines += 1;
        }
        (lines, self.take_read(tick))
    }

    pub(crate) fn take_read(&mut self, tick: u64) -> Option<PhysicalAddress> {
        let reads = self.reads.as_mut().filter(|r| r.tick <= tick)?;
        let address = reads.origin + 2 * LineReads::PIXELS * u32::from(reads.group);
        reads.group += 1;
        if let Some(next) = reads.group_tick(self.next_clock, self.clock_hz) {
            reads.tick = next;
        } else {
            self.reads = None;
        }
        Some(PhysicalAddress(address))
    }

    /// Accu64 #1509 finds a same-bank cost even with H_START closed.
    /// Model one initial RGBA16 group at the line edge, then pace the
    /// remaining groups inside the horizontal window. Timing only.
    fn line_reads(&self, clock: u64, tick: u64) -> Option<LineReads> {
        let start = u32::from(self.vcounter).checked_sub(self.v_video >> 17)?;
        let step = self.x_scale & 0xfff;
        if self.control & 3 != 2
            || self.width == 0
            || step == 0
            || u32::from(self.vcounter) >= (self.v_video & 0x3ff) >> 1
        {
            return None;
        }
        let row = (start * (self.y_scale & 0xfff) + (self.y_scale >> 16)) >> 10;
        let origin = self.origin + 2 * (row * self.width + (self.x_scale >> 26));
        let left = self.h_video >> 16;
        Some(LineReads {
            start: clock + u64::from(left) * 4,
            origin,
            step: step as u16,
            span: (self.h_video & 0x3ff).saturating_sub(left) as u16,
            group: 0,
            tick,
        })
    }

    pub(crate) fn next_service_tick(&self) -> u64 {
        self.reads.as_ref().map_or(self.next_tick, |r| r.tick)
    }

    pub(crate) fn valid_reads(&self, now: u64, timed: bool) -> bool {
        self.reads.as_ref().is_none_or(|r| {
            timed
                && (1..=0xfff).contains(&r.step)
                && r.span <= 0x3ff
                && r.group > 0
                && r.origin < 0x200_0000
                && r.start < self.next_clock
                && self.next_clock - r.start <= 4096
                // After host RDP application, the submitting CPU store
                // can still owe the device work for its own tick.
                && r.tick >= now
                && r.tick < self.next_tick
                && self.clock_hz != 0
                && r.group_tick(self.next_clock, self.clock_hz) == Some(r.tick)
        })
    }

    /// Process one line start and return its duration in video clocks.
    fn start_line(&mut self, tick: u64) -> u64 {
        if !self.active() {
            self.vcounter = 0;
            return match self.h_sync & 0xfff {
                0 => BLANK_STEP,
                total => u64::from(total) + 1,
            };
        }
        self.vcounter = (self.vcounter + 1) & 0x1ff;
        let progressive = self.v_sync & 1 != 0;
        if self.half_line() > self.v_sync {
            self.vcounter = 0;
            self.field ^= !progressive;
            self.leap_counter = (self.leap_counter + 1) % 5;
        }
        if self.vcounter == (self.v_video >> 17) as u16 {
            self.field_start = Some(FieldStart {
                tick,
                interrupted: false,
            });
        }
        if self.coincides(progressive) {
            self.interrupt = true;
        }
        if self.vcounter == 1 {
            let pattern = (self.h_sync >> 16) & 0x1f;
            let lane = (pattern >> self.leap_counter) & 1;
            u64::from((self.h_sync_leap >> (16 * lane)) & 0xfff)
        } else {
            self.ordinary_line()
        }
    }

    fn half_line(&self) -> u16 {
        self.vcounter << 1 | u16::from(self.field)
    }

    fn coincides(&self, progressive: bool) -> bool {
        let v_intr = self.v_intr;
        if progressive || v_intr & 1 != 0 {
            return self.vcounter == v_intr >> 1;
        }
        let half_line = self.half_line();
        if self.field {
            half_line + 1 == v_intr
        } else {
            half_line == v_intr || (v_intr == 0 && half_line == self.v_sync)
        }
    }

    fn schedule(&mut self, duration: u64) {
        self.next_clock += duration;
        let ticks = m1::cpu_ticks_at(u128::from(self.next_clock), u128::from(self.clock_hz));
        self.next_tick = ticks.try_into().unwrap_or(u64::MAX);
    }

    /// Tick of the next line start.
    pub(crate) fn next_line_tick(&self) -> u64 {
        self.next_tick
    }

    /// Starts of lines before this one only count the line: none of them
    /// raises the interrupt, or begins a field, its picture or a line of
    /// another length. May name an earlier line than it has to.
    pub(crate) fn next_telling_line_tick(&self) -> u64 {
        if !self.active() {
            return self.next_tick;
        }
        // No field ends before half of `v_sync`. From there on each line may.
        let last = self.v_sync >> 1;
        if self.vcounter >= last {
            return self.next_tick;
        }
        // The interrupt comes at either line, by field and scan mode. Line 1
        // has a length of its own.
        let interrupt = self.v_intr >> 1;
        let picture = (self.v_video >> 17) as u16;
        let lines = [1, interrupt.saturating_sub(1), interrupt, picture, last];
        let ahead = lines
            .into_iter()
            .filter_map(|line| line.checked_sub(self.vcounter + 1))
            .min()
            .unwrap_or(0);
        self.line_tick_after(ahead)
    }

    /// Start of a line after the next one, if those between are ordinary.
    fn line_tick_after(&self, lines: u16) -> u64 {
        let clock = self.next_clock + u64::from(lines) * self.ordinary_line();
        m1::cpu_ticks_at(u128::from(clock), u128::from(self.clock_hz))
            .try_into()
            .unwrap_or(u64::MAX)
    }

    /// Video clocks of every line but line 1.
    fn ordinary_line(&self) -> u64 {
        u64::from(self.h_sync & 0xfff) + 1
    }

    /// An NTSC 320x240 RGBA16 picture from line `top` on, at line 0 of a
    /// field that began at tick 0.
    #[cfg(test)]
    pub(crate) fn showing(control: u32, origin: u32, top: u32, open: bool) -> Self {
        let mut vi = Self::cartridge(crate::Television::Ntsc);
        let sides = if open { 0x006c_02ec } else { 0 };
        for (register, value) in [
            (1, origin),
            (2, 320),
            (6, 525),
            (7, 3093),
            (8, 0x0c15_0c15),
            (9, sides),
            (10, (2 * top) << 16 | (2 * top + 474)),
            (12, 0x200),
            (13, 0x400),
            (0, control),
        ] {
            vi.write_at(register, value, 0);
        }
        vi
    }

    #[cfg(test)]
    pub(crate) fn field_started_at(&self, tick: u64) -> bool {
        self.field_start
            .as_ref()
            .is_some_and(|start| start.tick == tick)
    }

    pub(crate) fn interrupted_field_at(&self, tick: u64) -> bool {
        self.field_start
            .as_ref()
            .is_some_and(|start| start.interrupted && start.tick == tick)
    }

    pub(crate) fn hash_state(&self, hash: &mut Sha256) {
        for register in [
            self.control,
            self.origin,
            self.width,
            u32::from(self.v_intr),
            self.burst,
            u32::from(self.v_sync),
            self.h_sync,
            self.h_sync_leap,
            self.h_video,
            self.v_video,
            self.v_burst,
            self.x_scale,
            self.y_scale,
            self.clock_hz,
        ] {
            hash.update(register.to_be_bytes());
        }
        hash.update(self.vcounter.to_be_bytes());
        hash.update([
            u8::from(self.field),
            self.leap_counter,
            u8::from(self.interrupt),
        ]);
        hash.update(self.next_clock.to_be_bytes());
        if let Some(reads) = &self.reads {
            hash.update(b"VIRD\0");
            hash.update(reads.start.to_be_bytes());
            hash.update(reads.origin.to_be_bytes());
            hash.update(reads.step.to_be_bytes());
            hash.update(reads.span.to_be_bytes());
            hash.update(reads.group.to_be_bytes());
        }
    }
}

impl crate::Machine {
    /// Effective console, including an explicit IPL3 entry override.
    pub fn television(&self) -> crate::Television {
        use crate::Television;
        match &self.vi {
            Some(vi) if vi.clock_hz == Television::Mpal.clock_hz() => Television::Mpal,
            Some(vi) if vi.clock_hz == Television::Pal.clock_hz() => Television::Pal,
            _ => Television::Ntsc,
        }
    }

    /// Whether the cartridge VI uses the PAL clock selected at boot.
    /// Direct-load diagnostics use NTSC. Guest VI programming still determines
    /// the actual interval between cartridge fields.
    pub fn uses_pal_video_clock(&self) -> bool {
        self.television() == crate::Television::Pal
    }

    /// Mean fields per second as a ratio for a steady cartridge VI mode.
    /// Ten fields cover both interlace parities and the five-field leap pattern.
    /// No estimate for a blank VI or a mode without regular active starts.
    pub fn cartridge_field_rate(&self) -> Option<(u32, u32)> {
        let vi = self.vi.as_ref()?;
        let sync = u32::from(vi.v_sync);
        // The 9-bit line counter must pass V_SYNC before it wraps. Each
        // parity must reach line one (the leap) and the active start.
        if !vi.active() || !(3..=1021).contains(&sync) || vi.v_video >> 17 >= sync.div_ceil(2) {
            return None;
        }
        // Progressive fields have (sync + 1)/2 lines. Interlaced pairs
        // have sync/2 + 1 lines then sync/2. Line one takes the selected
        // leap count directly, all other lines take H_SYNC + 1.
        let ordinary_lines = 5 * (sync + 1) - 10;
        let high = ((vi.h_sync >> 16) & 31).count_ones();
        let leaps = high * (vi.h_sync_leap >> 16) + (5 - high) * (vi.h_sync_leap & 0xfff);
        let clocks = ordinary_lines * ((vi.h_sync & 0xfff) + 1) + 2 * leaps;
        Some((10 * vi.clock_hz, clocks))
    }

    /// Cartridge VI register readback in address order, `VI_CTRL` through
    /// `VI_Y_SCALE`. Observation has no guest effect. `None` without a cartridge VI.
    pub fn video_registers(&self) -> Option<[u32; REGISTER_COUNT]> {
        self.vi.as_ref().map(Vi::registers)
    }

    pub(crate) fn run_to_vi_field(&mut self, instruction_budget: u64) -> Option<crate::RunReport> {
        let mut retired = 0;
        loop {
            // Line starts are scheduled a line ahead, so stopping at each
            // one observes every field start without a second clock. The
            // one exception: enabling a blank VI with H_SYNC 0 moves the next
            // start before `at`, and the request still ends at `at`.
            // Publication can preempt EventDue after VI already advanced.
            // Retry that boundary through the engine so any pending output
            // still takes precedence, even with no retirements left.
            let vi = self.vi.as_ref()?;
            let now = self.cpu.time.ticks();
            let at = if vi.interrupted_field_at(now) {
                now
            } else {
                vi.next_line_tick()
            };
            let report = self.run(crate::RunRequest {
                stop_at: None,
                // The fast engine can pass the budget by a delay slot.
                instruction_budget: instruction_budget.saturating_sub(retired),
                event_at: Some(crate::GuestTime::from_ticks(at)),
            });
            retired += report.retired;
            let vi = self.vi.as_mut()?;
            // The fast engine can report the line a few ticks late.
            if let Some(start) = vi.field_start.as_mut().filter(|start| start.tick >= at) {
                start.interrupted = matches!(report.exit, crate::ExecutionExit::RdpOutputPending);
            } else if matches!(report.exit, crate::ExecutionExit::EventDue { .. }) {
                continue;
            }
            return Some(crate::RunReport {
                exit: report.exit,
                retired,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The NTSC raster of Accu64 #1232/#1233 with both windows empty.
    fn ntsc() -> Vi {
        let mut vi = Vi::cartridge(crate::Television::Ntsc);
        for (register, value) in [(6, 525), (7, 3093), (8, 0x0c15_0c15), (0, 0x3202)] {
            vi.write_at(register, value, 0);
        }
        vi
    }

    fn current(vi: &Vi) -> u32 {
        vi.read(4) & !1
    }

    /// Lines taken one by one find nothing to tell before the named one, and
    /// its tick and that of the line after are the ones they come to.
    #[test]
    fn only_counting_lines_come_before_the_next_telling_one() {
        let mut passed = 0;
        for v_sync in [525, 524, 626, 40] {
            for v_intr in [0, 1, 2, 3, 30, 31, 524, 1023] {
                for (v_video, leap) in [(0x0025_01ff, 0x0c15_0c15), (0, 0x0c20_0c00)] {
                    let mut vi = ntsc();
                    for (register, value) in [
                        (3, v_intr),
                        (6, v_sync),
                        (7, 0x0015_0c15),
                        (8, leap),
                        (10, v_video),
                    ] {
                        vi.write_at(register, value, 0);
                    }
                    vi.write_at(4, 0, 0);
                    for _ in 0..1500 {
                        let telling = vi.next_telling_line_tick();
                        let (next, field) = (vi.next_line_tick(), vi.field);
                        assert!(next <= telling);
                        vi.field_start = None;
                        let after = vi.line_tick_after(1);
                        vi.advance(next, false);
                        if next < telling {
                            passed += 1;
                            assert!(!vi.interrupt && vi.field_start.is_none());
                            assert_eq!((vi.field, vi.next_line_tick()), (field, after));
                            assert_eq!(vi.next_telling_line_tick(), telling);
                        }
                        vi.interrupt = false;
                    }
                }
            }
        }
        assert!(passed > 50_000, "{passed}");
    }

    #[test]
    fn drawing_slows_by_the_share_measured_for_each_mode() {
        // N64Research ac4def44, NTSC: drawing time with the VI on over the
        // time with it off.
        for (control, width, origin, console, whole_field, light) in [
            // v88: ten rows of four game lists, nearly all inside a picture.
            (0x1_3012, 320, 0x20_0000, 1.128, false, false),
            // v88: a sky of two-cycle triangles without depth.
            (0x1_3012, 320, 0x20_0000, 1.052, false, true),
            // v15: whole lists that also run through the blanking.
            (0x1_3052, 640, 0x20_0000, 1.324, true, false),
            // v45: means of eight kinds, in another and the same megabyte.
            (0x3242, 640, 0x20_0000, 1.028, true, false),
            (0x3242, 640, 0x40_0000, 1.056, true, false),
            // v15 and v43.
            (0x3302, 640, 0x20_0000, 1.036, true, false),
            (0x3302, 320, 0x20_0000, 1.005, true, false),
        ] {
            let mut vi = Vi::showing(control, origin, 18, true);
            vi.write(12, width * 1024 / 640);
            vi.write(6, 525 - u32::from(width == 640));
            let scan = vi.scan().unwrap();
            let ticks = if whole_field {
                scan.field
            } else {
                scan.picture
            };
            let extra: u64 = (0..1_000)
                .map(|at| {
                    scan.draw_ticks(scan.start + ticks * at / 1_000, 10_000, 0x40_0000, light)
                })
                .sum();
            let ratio = 1.0 + extra as f64 / 1e7;
            let error = if light { 0.005 } else { 0.02 };
            assert!((ratio - console).abs() < error, "{control:x}: {ratio}");
        }
        // Without a measurement, modes 2 and 3 treat all draws alike.
        for control in [0x3242, 0x3302] {
            let mut vi = Vi::showing(control, 0x20_0000, 18, true);
            vi.write(12, 0x400); // 1,280 bytes a line, where mode 3 has a share.
            let scan = vi.scan().unwrap();
            let [light, other] =
                [true, false].map(|light| scan.draw_ticks(scan.start, 10_000, 0x20_0000, light));
            assert!(light > 0);
            assert_eq!(light, other);
        }
    }

    #[test]
    fn traffic_beside_the_rdp_costs_the_factor_measured_for_each_mode() {
        // N64Research ac4def44 hw/v56, NTSC: what a transfer takes from the
        // RDP with the VI on over the same with it off. Means over whole
        // lists, which also run through the blanking. (mode, width, line,
        // DMA)
        for (control, width, line, dma) in [(0x1_3012, 320, 1.32, 1.23), (0x3242, 640, 1.13, 1.09)]
        {
            let mut vi = Vi::showing(control, 0, 18, true);
            vi.write(12, width * 1024 / 640);
            let scan = vi.scan().unwrap();
            for (dma, console) in [(false, line), (true, dma)] {
                let cost: u32 = (0..1_000)
                    .map(|at| scan.traffic_ticks(scan.start + scan.field * at / 1_000, 640, dma))
                    .sum();
                let factor = f64::from(cost) / 640_000.0;
                assert!(
                    (factor - console).abs() < 0.02,
                    "{control:x} {dma}: {factor}"
                );
            }
        }
        let mode_3 = Vi::showing(0x3302, 0, 18, true).scan().unwrap();
        assert_eq!(mode_3.traffic_ticks(mode_3.start, 640, false), 640);
    }

    #[test]
    fn a_scan_finds_the_pictures_of_later_fields() {
        let mut vi = Vi::showing(0x1_3016, 0, 18, true);
        let mut now = 0;
        for _ in 0..3 * 263 {
            // From every line, the next four fields as the VI later runs them.
            if vi.vcounter.is_multiple_of(40) {
                let scan = vi.scan().unwrap();
                let mut later = vi.clone();
                for _ in 0..4 * 263 {
                    let line = later.next_tick;
                    later.advance(line, false);
                    let reads = scan.draw_ticks(line + 100, 64, 0x10_0000, false) != 0;
                    assert_eq!(reads, later.picture_line(), "{now} {line}");
                }
            }
            now = vi.next_tick;
            vi.advance(now, false);
        }
        // Nothing is read without a picture.
        for (register, value) in [(0, 0x1_3014), (2, 0), (9, 0), (10, 0x00ff_0025)] {
            let mut closed = vi.clone();
            closed.write(register, value);
            assert!(closed.scan().is_none(), "register {register}");
        }
    }

    #[test]
    fn any_sync_values_leave_a_scan_usable() {
        // A line is under way when the geometry shrinks or grows.
        for (v_sync, h_sync) in [
            (0, 0),
            (0, 3092),
            (525, 0),
            (1, 1),
            (40, 3093),
            (1023, 4095),
        ] {
            for line in [0, 100, 262] {
                let mut vi = Vi::showing(0x1_3016, 0, 0, true);
                for _ in 0..line {
                    vi.advance(vi.next_tick, false);
                }
                let now = vi.next_tick - 5_900;
                vi.write(6, v_sync);
                vi.write(7, h_sync);
                for tick in [now, now + 5_900, now + 10_000_000] {
                    if let Some(scan) = vi.scan() {
                        assert!(scan.draw_ticks(tick, 64, 0, false) <= 10);
                    }
                }
            }
        }
        // V_SYNC below the counter: the next line is line 0, in the picture.
        let mut vi = Vi::showing(0x1_3016, 0, 0, true);
        for _ in 0..100 {
            vi.advance(vi.next_tick, false);
        }
        vi.write(6, 41);
        let scan = vi.scan().unwrap();
        assert_eq!(scan.start, vi.next_tick);
    }

    /// Advances line by line until CURRENT changes and returns that tick.
    fn next_change(vi: &mut Vi) -> u64 {
        let before = current(vi);
        loop {
            let tick = vi.next_line_tick();
            vi.advance(tick, false);
            if current(vi) != before {
                return tick;
            }
        }
    }

    #[test]
    fn enabling_a_stopped_vi_starts_a_field_at_the_store() {
        // Accu64 #1233 brackets in Count (half the CPU tick rate), measured
        // from the enable store, per requested hold: the change to CURRENT 2,
        // the change to 4 and the wrap to 0. The 256..2,752-Count arms add an
        // edge to 0 first, so their change to 4 was never measured; the
        // model's line period alone is checked there.
        type Bracket = std::ops::RangeInclusive<u64>;
        let arms: [(u64, Bracket, Option<Bracket>, Bracket); 7] = [
            (0, 2_913..=3_086, Some(5_898..=6_063), 783_485..=783_632),
            (64, 2_970..=3_086, Some(5_947..=6_063), 783_500..=783_630),
            (256, 2_963..=3_101, None, 783_507..=783_630),
            (768, 2_963..=3_101, None, 783_507..=783_630),
            (1_536, 2_962..=3_101, None, 783_499..=783_630),
            (2_752, 2_934..=3_100, None, 783_507..=783_630),
            (4_096, 2_934..=3_085, Some(5_933..=6_062), 783_499..=783_630),
        ];
        let count = |ticks: u64| ticks / 2;
        for (hold, to_2, to_4, to_0) in arms {
            let mut vi = ntsc();
            let mut edge = 0;
            while current(&vi) != 128 {
                edge = next_change(&mut vi);
            }
            // The fixture stops the raster just after it sees line 64.
            let stop = edge + 100;
            vi.advance(stop, false);
            vi.write_at(0, 0, stop);
            assert_eq!(current(&vi), 128, "hold {hold}");
            let start = stop + 2 * hold;
            vi.advance(start, false);
            vi.write_at(0, 0x3202, start);
            let first = next_change(&mut vi);
            assert_eq!(current(&vi), 2, "hold {hold}");
            assert!(to_2.contains(&count(first - start)), "hold {hold}");
            let second = next_change(&mut vi);
            assert_eq!(current(&vi), 4, "hold {hold}");
            if let Some(to_4) = to_4 {
                assert!(to_4.contains(&count(second - start)), "hold {hold}");
            }
            let wrap = loop {
                let tick = next_change(&mut vi);
                if current(&vi) == 0 {
                    break tick;
                }
            };
            assert!(to_0.contains(&count(wrap - start)), "hold {hold}");
        }
    }
}
