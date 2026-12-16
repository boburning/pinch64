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
    clock_hz: u32,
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
    /// Tick of the latest active line at `V_VIDEO` start. Host pacing only.
    field_start: Option<FieldStart>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct FieldStart {
    tick: u64,
    /// A field request stopped for RDP output before reporting this line.
    interrupted: bool,
}

impl Vi {
    pub(crate) fn cartridge(pal: bool) -> Self {
        let mut vi = Self {
            clock_hz: if pal {
                m1::PAL_VIDEO_HZ
            } else {
                m1::NTSC_VIDEO_HZ as u32
            },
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

    pub(crate) fn write(&mut self, register: usize, value: u32) {
        if crate::pdiag::field() < 30 { eprintln!("p64-vi write field={} reg={register} value={value:#010x}", crate::pdiag::field()); }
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

    /// Start every line due at or before `tick`, after that tick's instruction.
    /// RI refresh follows these horizontal boundaries even with output off.
    pub(crate) fn advance(&mut self, tick: u64) -> u64 {
        let mut lines = 0;
        while self.next_tick <= tick {
            let duration = self.start_line(tick);
            self.schedule(duration);
            lines += 1;
        }
        lines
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
            crate::pdiag::count(0);
            self.interrupt = true;
        }
        if self.vcounter == 1 {
            let pattern = (self.h_sync >> 16) & 0x1f;
            let lane = (pattern >> self.leap_counter) & 1;
            u64::from((self.h_sync_leap >> (16 * lane)) & 0xfff)
        } else {
            u64::from(self.h_sync & 0xfff) + 1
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
    }
}

impl crate::Machine {
    /// Whether the cartridge VI uses the PAL clock selected at boot.
    /// Direct-load diagnostics use NTSC. Guest VI programming still determines
    /// the actual interval between cartridge fields.
    pub fn uses_pal_video_clock(&self) -> bool {
        self.vi
            .as_ref()
            .is_some_and(|vi| vi.clock_hz == m1::PAL_VIDEO_HZ)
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
        self.run_to_vi_field_with(instruction_budget, Self::run)
    }

    /// Run a cartridge to the next VI field with the opt-in CPU engine.
    #[cfg(feature = "native-cpu")]
    pub fn run_native_to_vi_field(
        &mut self,
        instruction_budget: u64,
        engine: &mut crate::NativeCpu,
    ) -> Option<crate::RunReport> {
        self.run_to_vi_field_with(instruction_budget, |machine, request| {
            machine.run_native(request, engine)
        })
    }

    fn run_to_vi_field_with(
        &mut self,
        instruction_budget: u64,
        mut run: impl FnMut(&mut Self, crate::RunRequest) -> crate::RunReport,
    ) -> Option<crate::RunReport> {
        let mut retired = 0;
        loop {
            // Line starts are scheduled a line ahead, so stopping at each
            // one observes every field start without a second clock.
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
            let report = run(
                self,
                crate::RunRequest {
                    stop_at: None,
                    instruction_budget: instruction_budget - retired,
                    event_at: Some(crate::GuestTime::from_ticks(at)),
                },
            );
            retired += report.retired;
            let vi = self.vi.as_mut()?;
            if let Some(start) = vi.field_start.as_mut().filter(|start| start.tick == at) {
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
