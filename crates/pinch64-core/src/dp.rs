// SPDX-License-Identifier: GPL-3.0-or-later

//! RDP command interface (DPC) registers and command DMA.
//!
//! Register behavior follows N64brew "Reality Display Processor/Interface",
//! revision 5765 (<https://n64brew.dev/wiki/Reality_Display_Processor/Interface?oldid=5765>).
//! Writing DPC_START latches a pending start; further writes while it is pending
//! are ignored. Writing DPC_END either extends the current or last transfer (no
//! start pending), starts the pending transfer (none running, even under FREEZE),
//! or marks the end pending behind the running one. DPC_CURRENT follows the fetch
//! and equals DPC_END once a transfer finishes. FREEZE suspends the DMA without
//! blocking register writes. Command lengths follow N64brew "Reality Display
//! Processor/Commands", revision 5947, as in the `pinch64-rdp` fixtures.
//!
//! The pinned nemu64-test RDP cases
//! (<https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/rdp/mod.rs>)
//! fix what the interface page leaves open: a second START while START_VALID is
//! ignored, END under FREEZE still starts the pending transfer (START_VALID clears,
//! END_VALID stays clear, CURRENT = START), a started transfer reads CBUF_READY,
//! PIPE_BUSY and START_GCLK, and SYNC_FULL leaves CBUF_READY alone.
//!
//! Timing model: command DMA and execution take no guest time. A transfer runs to
//! its end within the register write that allows it, and a SYNC_FULL raises the MI
//! DP interrupt at that same boundary. This is a modeling simplification, not a
//! hardware timing claim. PIPE_BUSY and START_GCLK span from the start of a
//! transfer, even an empty one, until SYNC_FULL. CBUF_READY reads 1. The
//! per-command and DMA activity bits (TMEM_BUSY, CMD_BUSY, DMA_BUSY) read 0 because
//! the modeled work has already finished. FLUSH is a status flag set and cleared by
//! its write bits. What it does is not qualified, so it may be set or kept only
//! while the DPC is idle (no START latched, no transfer or command unfinished,
//! PIPE_BUSY clear), and a START or END write while it is set stops as
//! unsupported. While FREEZE holds an unfetched transfer, hardware may fetch ahead
//! of execution, and how far is not qualified. Reads there report this model,
//! which fetches nothing while frozen, except that DPC_CURRENT and DPC_STATUS
//! stop while an END waits behind the held transfer, and so do writes whose
//! outcome depends on that progress: a START
//! while an END waits behind the held transfer, an incremental END below the held
//! end, a lower END for the waiting transfer, and an XBUS change. Guest stores
//! or DMA writes into held command memory (RDRAM, or DMEM under XBUS) are not
//! checked: they reach the later fetch, which hardware may have made earlier.
//! Under such a hold DPC_CURRENT reads the first unfetched address and
//! DPC_STATUS reads FREEZE, the pending bits, CBUF_READY and PIPE_BUSY and
//! START_GCLK as modeled (set from a transfer's start until SYNC_FULL), with
//! CMD_BUSY, DMA_BUSY and TMEM_BUSY clear. The pinned ares RDP
//! (<https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/rdp/io.cpp>)
//! likewise fetches nothing while frozen, so its CURRENT stays put and it reports
//! DMA_BUSY and the buffer-busy bit clear. It agrees only because it models no
//! fetch-ahead either: hardware may advance CURRENT (nemu64-test's FREEZE TODO
//! suggests up to 240 bytes) and show DMA_BUSY, CMD_BUSY or CBUF_READY
//! differently. Unlike this model, ares sets PIPE_BUSY and START_GCLK only when
//! a frozen transfer is released.
//! CBUF_READY also reads 1 before any transfer; the pinned
//! cases show it only from a transfer's start on, so that value is extrapolated
//! (as in ares). CLOCK runs at the nominal RCP ratio. The PIPE_BUSY counter
//! measures the modeled active interval. CMD_BUSY and TMEM_BUSY counters read
//! zero. Writes to DPC_CURRENT or the counters,
//! simultaneous set/clear requests, and an END below CURRENT (incremental) or below
//! START (new transfer) have no qualified behavior and stop as unsupported
//! accesses.
//!
//! Framed commands are captured for the host renderer, like AI PCM capture. The
//! capture never stalls the guest: past its host budget it is marked incomplete.
//! Draining it does not change guest state or the state digest.
//!
//! RDRAM effects: in the zero-time model a command that reads or writes RDRAM
//! (triangles, rectangles, TLUT/block/tile loads) has its effect within the
//! submitting store. Without a host renderer ([`RdpOutput::Unavailable`], the
//! default) a transfer that would complete such a command stops as unsupported
//! before any effect. With [`RdpOutput::Host`] the store retires and `run`
//! stops with
//! [`ExecutionExit::RdpOutputPending`](crate::ExecutionExit::RdpOutputPending)
//! until the host applies the RDRAM writes with
//! [`Machine::complete_rdp`](crate::Machine::complete_rdp). The rest of the
//! store's tick (timers, device and DMA progress, the RSP clock) is deferred
//! until then, so the renderer sees and changes RDRAM exactly as the store left
//! it, before any same-tick DMA.

use crate::GuestTime;

/// Host budget for captured commands between drains, in 64-bit command words.
/// One pass over the 8 MiB RDRAM expansion fits.
const CAPTURE_DOUBLEWORDS: usize = 1 << 20;

const ADDRESS_MASK: u32 = 0x00ff_fff8;
const SYNC_FULL: u32 = 0x29;
const COUNTER_MASK: u32 = 0x00ff_ffff;
const CLEAR_PIPE_COUNTER: u32 = 1 << 7;
const CLEAR_CLOCK: u32 = 1 << 9;

fn rcp_counter_clock(time: GuestTime) -> u32 {
    let ticks = time.ticks();
    // 62.5 MHz RCP : 93.75 MHz nominal CPU, with a phase anchored at boot.
    let cycles = ticks / 3 * 2 + (ticks % 3) * 2 / 3;
    cycles as u32 & COUNTER_MASK
}

fn counter_elapsed(now: u32, origin: u32) -> u32 {
    now.wrapping_sub(origin) & COUNTER_MASK
}

/// Command doublewords per opcode: triangles carry 4 edge doublewords plus 8
/// shade, 8 texture and 2 depth doublewords selected by opcode bits 2..0;
/// texture rectangles carry 2; all others 1.
fn command_doublewords(opcode: u32) -> usize {
    match opcode {
        0x08..=0x0f => {
            4 + usize::from(opcode & 4 != 0) * 8
                + usize::from(opcode & 2 != 0) * 8
                + usize::from(opcode & 1 != 0) * 2
        }
        0x24 | 0x25 => 2,
        _ => 1,
    }
}

/// Whether a command reads or writes RDRAM (Commands rev. 5947): the triangles,
/// the texture and fill rectangles, and the TLUT, block and tile loads.
fn accesses_rdram(opcode: u32) -> bool {
    matches!(
        opcode,
        0x08..=0x0f | 0x24 | 0x25 | 0x30 | 0x33 | 0x34 | 0x36
    )
}

/// Whether framing `data` after `partial` completes a command that accesses RDRAM.
fn completes_rdram_access(partial: &[u32], data: &[[u8; 8]]) -> bool {
    let mut words = partial.len();
    let mut opcode = partial.first().map_or(0, |word| word >> 24 & 0x3f);
    for bytes in data {
        if words == 0 {
            opcode = u32::from(bytes[0]) & 0x3f;
        }
        words += 2;
        if words == command_doublewords(opcode) * 2 {
            if accesses_rdram(opcode) {
                return true;
            }
            words = 0;
        }
    }
    false
}

/// Who applies the RDRAM effects of submitted commands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RdpOutput {
    /// No renderer: completing a command that accesses RDRAM stops as unsupported.
    #[default]
    Unavailable,
    /// The host renders each submission and returns its RDRAM writes before the
    /// guest continues.
    Host,
}

/// RDRAM bytes a renderer wrote, at a physical address, in guest byte order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RdpWrite<'a> {
    pub address: u32,
    pub bytes: &'a [u8],
}

/// Hidden RDRAM values a renderer wrote: one per RDRAM halfword, starting at the
/// halfword at physical byte `address`, in paraLLEl-RDP's layout. Bit 1 of a
/// value is the ninth bit of the even byte and bit 0 that of the odd byte, as in
/// ares `n64/rdram/hidden.hpp` (`shift = 1 - (address & 1)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RdpHiddenWrite<'a> {
    pub address: u32,
    pub values: &'a [u8],
}

/// The power-on hidden RDRAM value of every halfword: both ninth bits set.
///
/// Hardware leaves it unspecified. paraLLEl-RDP clears its hidden buffer to this
/// value, and ares points its hidden RDRAM at that buffer
/// (`n64/vulkan/vulkan.cpp`, `rdram.hidden.data = ... begin_read_hidden_rdram()`).
pub const HIDDEN_RDRAM_POWER_ON: u8 = 0b11;

pub(crate) fn power_on_hidden_rdram(ram_bytes: usize) -> Box<[u8]> {
    vec![HIDDEN_RDRAM_POWER_ON; ram_bytes / 2].into_boxed_slice()
}

/// Why [`Machine::complete_rdp`](crate::Machine::complete_rdp) or
/// [`Machine::complete_rdp_with_hidden`](crate::Machine::complete_rdp_with_hidden)
/// applied nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RdpCompletionError {
    /// No submission is waiting for its RDRAM effects.
    NotPending,
    /// A write reaches physical memory that no RDRAM backs at this boundary.
    Unmapped { address: u32 },
    /// A hidden write starts at an odd address.
    UnalignedHidden { address: u32 },
    /// A hidden value has bits beyond the two ninth bits of its halfword;
    /// `address` is the halfword's.
    InvalidHidden { address: u32 },
}

impl std::fmt::Display for RdpCompletionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotPending => formatter.write_str("no RDP submission is waiting for its effects"),
            Self::Unmapped { address } => {
                write!(formatter, "no RDRAM backs the RDP write at {address:#010x}")
            }
            Self::UnalignedHidden { address } => {
                write!(
                    formatter,
                    "hidden RDRAM write at odd address {address:#010x}"
                )
            }
            Self::InvalidHidden { address } => {
                write!(formatter, "invalid hidden RDRAM value at {address:#010x}")
            }
        }
    }
}

impl std::error::Error for RdpCompletionError {}

/// One framed RDP command: two words per 64-bit command doubleword, high word first.
pub type RdpCommand = Box<[u32]>;

/// Bytes of RDP texture memory (TMEM).
pub const RDP_TMEM_BYTES: usize = 4096;

/// What a host returns when it finishes a pending submission, for
/// [`Machine::finish_rdp_submission`](crate::Machine::finish_rdp_submission).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RdpCompletion<'a> {
    /// RDRAM data writes, applied in order.
    pub writes: &'a [RdpWrite<'a>],
    /// Hidden RDRAM writes, applied in order after the data writes.
    pub hidden: &'a [RdpHiddenWrite<'a>],
    /// TMEM after every submitted command, in hardware byte order: byte `b` is
    /// TMEM byte address `b`, as `pinch64_rdp::Rdp::tmem` returns it. `None`
    /// leaves the machine's TMEM record unchanged.
    pub tmem: Option<&'a [u8; RDP_TMEM_BYTES]>,
}

/// RDP state recorded by the machine, from [`Machine::rdp_state`](crate::Machine::rdp_state).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RdpStateRecord<'a> {
    /// The latest of each state command framed since power-on, one doubleword
    /// each, high word first. Replaying them in order into a fresh renderer
    /// recreates the register state: the keys, convert, scissor, primitive
    /// depth, other modes, colors, combiner and images, then Set Tile for each
    /// tile, then each tile's size. The last load into a tile appears as a Set
    /// Tile Size with the load's coordinates. Commands never framed are absent.
    pub commands: Vec<[u32; 2]>,
    /// TMEM as the host last returned it, zero at power-on.
    pub tmem: &'a [u8; RDP_TMEM_BYTES],
}

/// Opcodes whose latest value is the RDP register state they set, in replay
/// order: the keys, convert, scissor, primitive depth, other modes, the fill,
/// fog, blend, primitive and environment colors, the combiner, and the
/// texture, Z and color images (Commands rev. 5947).
const STATE_OPCODES: [u32; 15] = [
    0x2a, 0x2b, 0x2c, 0x2d, 0x2e, 0x2f, 0x37, 0x38, 0x39, 0x3a, 0x3b, 0x3c, 0x3d, 0x3e, 0x3f,
];
const SET_TILE: u32 = 0x35;
const SET_TILE_SIZE: u32 = 0x32;
const STATE_SLOTS: usize = STATE_OPCODES.len() + 16;
const _: () = assert!(STATE_SLOTS <= 32, "RdpState::framed has one bit per slot");

/// RDP state that a fresh renderer lacks: the latest value of every state
/// command the DPC framed, and TMEM as the host last returned it.
///
/// Load Tile, Load Block and Load TLUT also set their tile's size, with the
/// fields of Set Tile Size: angrylion-rdp-plus `rdp_load_tile`, `rdp_load_block`
/// and `rdp_load_tlut` store them unconditionally, and Load Block's `dxt` takes
/// the place of `th`. paraLLEl-RDP skips that when a load does nothing
/// (`Renderer::load_tile` returns early for an empty or invalid load and for
/// one over 2 KiB in a line); the record follows angrylion.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct RdpState {
    /// One command doubleword per slot: [`STATE_OPCODES`], then Set Tile for
    /// tiles 0–7, then tile size for tiles 0–7.
    words: [u64; STATE_SLOTS],
    /// Bit `n` set when slot `n` was framed since power-on.
    framed: u32,
    tmem: Box<[u8; RDP_TMEM_BYTES]>,
}

impl Default for RdpState {
    fn default() -> Self {
        Self {
            words: [0; STATE_SLOTS],
            framed: 0,
            // paraLLEl-RDP's `Renderer::init_buffers` clears TMEM to zero.
            tmem: Box::new([0; RDP_TMEM_BYTES]),
        }
    }
}

impl RdpState {
    fn memory_inputs(&self) -> RdpMemoryInputs {
        let mut setup = RdpMemoryInputs::default();
        for (slot, word) in self.words.iter().copied().enumerate() {
            if self.framed & (1 << slot) != 0 {
                setup.observe((word >> 32) as u32, word as u32);
            }
        }
        setup
    }

    fn record(&mut self, command: &[u32]) {
        let (high, low) = (command[0], command[1]);
        let opcode = high >> 24 & 0x3f;
        let tile = (low >> 24 & 7) as usize;
        let (slot, high) = match opcode {
            SET_TILE => (STATE_OPCODES.len() + tile, high),
            SET_TILE_SIZE | 0x30 | 0x33 | 0x34 => (
                STATE_OPCODES.len() + 8 + tile,
                high & !(0x3f << 24) | SET_TILE_SIZE << 24,
            ),
            _ => match STATE_OPCODES.iter().position(|&state| state == opcode) {
                Some(slot) => (slot, high),
                None => return,
            },
        };
        self.words[slot] = u64::from(high) << 32 | u64::from(low);
        self.framed |= 1 << slot;
    }

    fn is_power_on(&self) -> bool {
        self.framed == 0 && self.tmem.iter().all(|&byte| byte == 0)
    }

    fn hash(&self, hash: &mut sha2::Sha256) {
        use sha2::Digest;
        if self.framed != 0 {
            hash.update(b"RDPS\0");
            hash.update(self.framed.to_be_bytes());
            for (slot, word) in self.words.iter().enumerate() {
                if self.framed & 1 << slot != 0 {
                    hash.update(word.to_be_bytes());
                }
            }
        }
        if self.tmem.iter().any(|&byte| byte != 0) {
            hash.update(b"TMEM\0");
            hash.update(&self.tmem[..]);
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum RdpLoadTileSourceObservation {
    Disjoint,
    OverlappingHull,
    Unsupported,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum RdpDrawSourceObservation {
    SeparatePages,
    SeparateBytes,
    OverlappingHull,
    Unsupported,
}

pub(crate) fn share_written_pages(
    left: &std::ops::Range<usize>,
    right: &std::ops::Range<usize>,
) -> bool {
    use crate::hidden_rdram::WRITTEN_PAGE_BYTES as PAGE;
    left.start / PAGE < right.end.div_ceil(PAGE) && right.start / PAGE < left.end.div_ceil(PAGE)
}

#[derive(Default)]
struct RdpMemoryInputs {
    image: Option<(u32, u32)>,
    tiles: [Option<u32>; 8],
    color: Option<(u32, u32)>,
    depth: Option<u32>,
    scissor_yhi: Option<u32>,
}

impl RdpMemoryInputs {
    fn observe(&mut self, high: u32, low: u32) {
        match high >> 24 & 0x3f {
            0x3d => self.image = Some((high, low)),
            SET_TILE => self.tiles[(low >> 24 & 7) as usize] = Some(high),
            0x3f => self.color = Some((high, low)),
            0x3e => self.depth = Some(low & 0xff_ffff),
            0x2d => self.scissor_yhi = Some(low & 0xfff),
            _ => {}
        }
    }

    /// Classifies the dirty hull against a full scissored framebuffer and Z
    /// buffer. Shaders load a coarse tile before narrower per-pixel tests.
    /// Byte separation also covers hidden values since both planes and the
    /// observed DMA writes are halfword aligned.
    fn draw_source(
        &self,
        dirty: &std::ops::Range<usize>,
        rdram_len: usize,
    ) -> RdpDrawSourceObservation {
        use RdpDrawSourceObservation as Source;
        let (Some((color, address)), Some(depth), Some(yhi)) =
            (self.color, self.depth, self.scissor_yhi)
        else {
            return Source::Unsupported;
        };
        let color_bpp = match color >> 19 & 31 {
            2 => 2,
            3 => 4,
            _ => return Source::Unsupported,
        };
        let width = (color & 1023) as usize + 1;
        let pixels = width * ((yhi >> 2) as usize + 1);
        let color_start = (address & 0xff_ffff) as usize;
        let depth_start = depth as usize;
        let color = color_start..color_start + pixels * color_bpp;
        let depth = depth_start..depth_start + pixels * 2;
        if !color_start.is_multiple_of(8)
            || !depth_start.is_multiple_of(8)
            || color.end > rdram_len
            || depth.end > rdram_len
            || (color.start < depth.end && depth.start < color.end)
        {
            return Source::Unsupported;
        }
        let overlaps =
            |range: &std::ops::Range<usize>| range.start < dirty.end && dirty.start < range.end;
        if overlaps(&color) || overlaps(&depth) {
            Source::OverlappingHull
        } else if share_written_pages(&color, dirty) || share_written_pages(&depth, dirty) {
            Source::SeparateBytes
        } else {
            Source::SeparatePages
        }
    }

    /// Logical bytes a pinned paraLLEl-RDP RGBA16 Load Tile may sample, rounded to
    /// complete 8-byte groups relative to each row's first requested pixel.
    /// A strided source is conservatively treated as one enclosing range.
    fn rgba16_source_hull(
        &self,
        high: u32,
        low: u32,
        rdram_len: usize,
    ) -> Option<std::ops::Range<usize>> {
        let (image, address) = self.image?;
        let tile = self.tiles[(low >> 24 & 7) as usize]?;
        if (image >> 19 & 31) != 2 || (tile >> 19 & 31) != 2 {
            return None;
        }
        let width = ((image & 1023) + 1) as usize;
        let address = (address & 0xff_ffff) as usize;
        let slo = (high >> 14 & 1023) as usize;
        let shi = (low >> 14 & 1023) as usize;
        let tlo = (high >> 2 & 1023) as usize;
        let thi = (low >> 2 & 1023) as usize;
        let rows = thi.checked_sub(tlo)? + 1;
        let pixels = (shi.checked_sub(slo)? + 1).next_multiple_of(4);
        if slo + pixels > width {
            return None;
        }
        let row_bytes = pixels * 2;
        let tile_pitch = ((tile >> 9 & 0x1ff) as usize) * 8;
        let tmem_coverage = tile_pitch.max(row_bytes);
        if tmem_coverage * rows > 4096 && 4096 / tmem_coverage < 2 {
            return None;
        }
        let start = address + 2 * (width * tlo + slo);
        let end = address + 2 * (width * thi + slo) + row_bytes;
        (end <= rdram_len).then_some(start..end)
    }
}

struct PendingDrawInspection<'a> {
    join_load: bool,
    join_draw: bool,
    join_dirty_draw: bool,
    load: &'a mut bool,
    draw: &'a mut bool,
    blocked_opcode: &'a mut Option<u8>,
    dma_write_hull: Option<&'a std::ops::Range<usize>>,
    blocked_texture: &'a mut Option<RdpLoadTileSourceObservation>,
    blocked_draw: &'a mut Option<RdpDrawSourceObservation>,
    rdram_len: usize,
}

/// Commands the guest submitted since the previous drain, in submission order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RdpCapture {
    pub commands: Vec<RdpCommand>,
    /// Later commands exceeded the host budget and were not captured. The guest
    /// consumed them normally; a renderer must not present this capture as complete.
    pub incomplete: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Cursor {
    start: u32,
    end: u32,
    current: u32,
    /// End of the running or last transfer; `end` may hold a pending value.
    run_end: u32,
    start_pending: bool,
    end_pending: bool,
}

impl Cursor {
    /// The next doubleword address to fetch, advancing past it, or `None` when idle.
    fn next(&mut self) -> Option<u32> {
        if self.current >= self.run_end && self.start_pending && self.end_pending {
            // The finished transfer gives way to the pending one.
            self.current = self.start;
            self.run_end = self.end;
            self.start_pending = false;
            self.end_pending = false;
        }
        (self.current < self.run_end).then(|| {
            let address = self.current;
            self.current += 8;
            address
        })
    }
}

#[derive(Clone, Default)]
pub(crate) struct Dpc {
    cursor: Cursor,
    xbus: bool,
    freeze: bool,
    flush: bool,
    pipe_busy: bool,
    clock_origin: u32,
    pipe_origin: u32,
    pipe_accumulated: u32,
    interrupt: bool,
    /// Words of a command whose remaining doublewords have not been fetched yet.
    partial: Vec<u32>,
    capture: RdpCapture,
    captured_doublewords: usize,
    output: RdpOutput,
    stage: OutputStage,
    state: RdpState,
}

/// Progress of a host-rendered submission's RDRAM effects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum OutputStage {
    #[default]
    Idle,
    /// The effects await the host. A CPU store's tick is unfinished and its rest
    /// is owed; an RSP store comes last in its tick, so nothing is owed.
    Pending { tail_owed: bool },
    /// The effects are applied; the rest of the CPU store's tick has not run yet.
    Applied,
}

/// The processor whose store reached the DPC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Submitter {
    /// A CPU store, before the rest of its tick.
    Cpu,
    /// An RSP COP0 move, the last work of its tick.
    Rsp,
}

impl Dpc {
    /// The register offset for a physical address in the DPC window. The eight
    /// registers mirror every 0x20 bytes through 0x041F_FFFF.
    pub(crate) fn register(physical: u32) -> Option<u32> {
        (physical & 0xfff0_0000 == 0x0410_0000).then_some(physical & 0x1c)
    }

    pub(crate) fn read(&self, register: u32, time: GuestTime) -> Option<u32> {
        let cursor = &self.cursor;
        // FREEZE holds a transfer whose fetch-ahead is not qualified. Without
        // a waiting END, hardware CURRENT stays inside the held transfer and
        // the model reports its lowest value, fetching nothing as ares does.
        // With an END waiting, a fetch-ahead may already have promoted it, so
        // CURRENT may be in the next transfer and the pending bits may differ.
        let unknown = self.freeze && cursor.current < cursor.run_end && cursor.end_pending;
        match register {
            0x00 => Some(cursor.start),
            0x04 => Some(cursor.end),
            0x08 if !unknown => Some(cursor.current),
            0x0c if !unknown => Some(self.status()),
            0x10 => Some(counter_elapsed(rcp_counter_clock(time), self.clock_origin)),
            0x14 | 0x1c => Some(0), // Zero-time command execution and TMEM loads.
            0x18 => Some(self.pipe_counter(rcp_counter_clock(time))),
            _ => None,
        }
    }

    fn pipe_counter(&self, now: u32) -> u32 {
        let active = if self.pipe_busy {
            counter_elapsed(now, self.pipe_origin)
        } else {
            0
        };
        (self.pipe_accumulated + active) & COUNTER_MASK
    }

    fn status(&self) -> u32 {
        const CBUF_READY: u32 = 1 << 7;
        u32::from(self.xbus)
            | u32::from(self.freeze) << 1
            | u32::from(self.flush) << 2
            | u32::from(self.pipe_busy) << 3 // START_GCLK
            | u32::from(self.pipe_busy) << 5
            | CBUF_READY
            | u32::from(self.cursor.end_pending) << 9
            | u32::from(self.cursor.start_pending) << 10
    }

    /// Applies a register write and runs the DMA it allows. `fetch` reads one
    /// command doubleword at an RDRAM address or, with `xbus`, a DMEM address.
    /// Returns `false` with no effect for an unsupported write or a transfer that
    /// would read outside the available memory.
    pub(crate) fn write(
        &mut self,
        register: u32,
        value: u32,
        time: GuestTime,
        fetch: impl FnMut(u32, bool) -> Option<[u8; 8]>,
        submitter: Submitter,
    ) -> bool {
        self.write_inner(register, value, time, fetch, submitter, None)
    }

    fn write_inner(
        &mut self,
        register: u32,
        value: u32,
        time: GuestTime,
        mut fetch: impl FnMut(u32, bool) -> Option<[u8; 8]>,
        submitter: Submitter,
        pending_draw_load: Option<PendingDrawInspection<'_>>,
    ) -> bool {
        let mut cursor = self.cursor;
        let (mut xbus, mut freeze, mut flush) = (self.xbus, self.freeze, self.flush);
        // FREEZE holds a transfer whose fetch-ahead is not qualified: a write whose
        // outcome depends on how far hardware fetched stops.
        let held = freeze && cursor.current < cursor.run_end;
        match register {
            // A START written while one is pending is ignored. With an END pending
            // behind a held transfer, hardware may already have started that
            // transfer and so latch this START instead.
            0x00 if cursor.start_pending => return !cursor.end_pending,
            0x00 => {
                cursor.start = value & ADDRESS_MASK;
                cursor.start_pending = true;
            }
            0x04 => {
                let pending_end = cursor.end_pending.then_some(cursor.end);
                cursor.end = value & ADDRESS_MASK;
                // Hardware may already run the waiting transfer, so lowering its
                // END could fall below a fetched-ahead CURRENT.
                if pending_end.is_some_and(|end| cursor.end < end) {
                    return false;
                }
                if !cursor.start_pending {
                    // Shrinking an incremental transfer below CURRENT is undocumented.
                    if cursor.end < cursor.current || held && cursor.end < cursor.run_end {
                        return false;
                    }
                    cursor.run_end = cursor.end;
                } else if cursor.end < cursor.start {
                    return false; // as above, for a new transfer
                } else if cursor.current < cursor.run_end {
                    cursor.end_pending = true;
                } else {
                    cursor.current = cursor.start;
                    cursor.run_end = cursor.end;
                    cursor.start_pending = false;
                    cursor.end_pending = false;
                }
            }
            0x0c => {
                for (clear, set, bit) in [
                    (1, 2, &mut xbus),
                    (4, 8, &mut freeze),
                    (0x10, 0x20, &mut flush),
                ] {
                    match (value & clear != 0, value & set != 0) {
                        (true, true) => return false,
                        (true, false) => *bit = false,
                        (false, true) => *bit = true,
                        (false, false) => {}
                    }
                }
                // The held commands may already come from the old source.
                if held && xbus != self.xbus {
                    return false;
                }
            }
            _ => return false,
        }
        // What FLUSH does is not qualified, so it is held only by an idle DPC: no
        // START latched, no transfer or command unfinished, PIPE_BUSY clear. Any
        // state it might discard or clear stops the write, and so does a START or
        // END while it is set. END_PENDING implies an unfetched transfer, and a
        // partially fetched command keeps PIPE_BUSY set.
        let before = &self.cursor;
        if flush
            && (register != 0x0c
                || before.start_pending
                || before.current < before.run_end
                || self.pipe_busy)
        {
            return false;
        }
        // Read the whole transfer before any effect so a failing fetch leaves none.
        // The planned cursor also carries any pending transfer it promoted, even
        // one that fetches nothing.
        let mut data = Vec::new();
        if !freeze {
            while let Some(address) = cursor.next() {
                match fetch(address, xbus) {
                    Some(bytes) => data.push(bytes),
                    None => return false,
                }
            }
        }
        let starts = self.cursor.start_pending && !cursor.start_pending;
        let rdram_access = completes_rdram_access(&self.partial, &data);
        if rdram_access && self.output == RdpOutput::Unavailable {
            return false;
        }
        if let Some(probe) = pending_draw_load {
            if self.stage != (OutputStage::Pending { tail_owed: false })
                || submitter != Submitter::Rsp
                || self.capture.incomplete
            {
                return false;
            }
            // Inspect the same framed commands the ordinary write will commit.
            // A partial END or state-only command can proceed. At most one
            // backing-memory effect can join, and SyncFull must wait.
            let mut words = self.partial.len();
            let mut opcode = self.partial.first().map_or(0, |word| word >> 24 & 0x3f);
            let mut second_effect = None;
            let mut captured = self.captured_doublewords;
            let mut setup = probe.dma_write_hull.map(|_| self.state.memory_inputs());
            for bytes in &data {
                if words == 0 {
                    opcode = u32::from(bytes[0]) & 0x3f;
                }
                words += 2;
                if words == command_doublewords(opcode) * 2 {
                    captured += words / 2;
                    if captured > CAPTURE_DOUBLEWORDS {
                        return false;
                    }
                    if opcode == SYNC_FULL {
                        *probe.blocked_opcode = Some(opcode as u8);
                        return false;
                    }
                    if accesses_rdram(opcode) {
                        let is_draw = matches!(opcode, 0x08..=0x0f | 0x24 | 0x25 | 0x36);
                        let draw_source = if is_draw {
                            setup
                                .as_ref()
                                .zip(probe.dma_write_hull)
                                .map(|(setup, dirty)| setup.draw_source(dirty, probe.rdram_len))
                        } else {
                            None
                        };
                        let draw_sources_ready = probe.dma_write_hull.is_none()
                            || (probe.join_dirty_draw
                                && draw_source == Some(RdpDrawSourceObservation::SeparatePages));
                        let allowed = (probe.join_load && opcode == 0x34)
                            || (probe.join_draw && is_draw && draw_sources_ready);
                        if draw_source.is_some() {
                            *probe.blocked_draw = draw_source;
                        }
                        if !allowed || second_effect.is_some() {
                            *probe.blocked_opcode = Some(opcode as u8);
                            if opcode == 0x34
                                && let (Some(setup), Some(dirty)) = (&setup, probe.dma_write_hull)
                            {
                                let [high, low] = [0, 4].map(|start| {
                                    u32::from_be_bytes(bytes[start..start + 4].try_into().unwrap())
                                });
                                use RdpLoadTileSourceObservation as Source;
                                *probe.blocked_texture = Some(
                                    match setup.rgba16_source_hull(high, low, probe.rdram_len) {
                                        Some(source)
                                            if source.start < dirty.end
                                                && dirty.start < source.end =>
                                        {
                                            Source::OverlappingHull
                                        }
                                        Some(_) => Source::Disjoint,
                                        None => Source::Unsupported,
                                    },
                                );
                            }
                            return false;
                        }
                        second_effect = Some(opcode);
                    }
                    if matches!(opcode, 0x3d | SET_TILE | 0x3f | 0x3e | 0x2d)
                        && let Some(setup) = setup.as_mut()
                    {
                        let [high, low] = [0, 4].map(|start| {
                            u32::from_be_bytes(bytes[start..start + 4].try_into().unwrap())
                        });
                        setup.observe(high, low);
                    }
                    words = 0;
                }
            }
            *probe.load = second_effect == Some(0x34);
            *probe.draw = second_effect.is_some() && !*probe.load;
        } else {
            debug_assert_eq!(
                self.stage,
                OutputStage::Idle,
                "the run loop finishes a submission's tick before another store"
            );
        }
        if rdram_access {
            self.stage = OutputStage::Pending {
                tail_owed: submitter == Submitter::Cpu,
            };
        }
        let now = rcp_counter_clock(time);
        let pipe_before = self.pipe_busy;
        let pipe_total = self.pipe_counter(now);
        let clear_pipe_counter = register == 0x0c && value & CLEAR_PIPE_COUNTER != 0;
        if register == 0x0c && value & CLEAR_CLOCK != 0 {
            self.clock_origin = now;
        }
        // PIPE_BUSY becomes 1 as soon as a transfer starts, including an empty one.
        if starts {
            self.pipe_busy = true;
        }
        self.cursor = cursor;
        self.xbus = xbus;
        self.freeze = freeze;
        self.flush = flush;
        for bytes in data {
            self.receive(bytes);
        }
        if pipe_before != self.pipe_busy || clear_pipe_counter {
            self.pipe_accumulated = if clear_pipe_counter { 0 } else { pipe_total };
            self.pipe_origin = if self.pipe_busy { now } else { 0 };
        }
        true
    }

    fn receive(&mut self, bytes: [u8; 8]) {
        self.pipe_busy = true;
        let [high, low] = [0, 4]
            .map(|at| u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]));
        self.partial.extend([high, low]);
        let opcode = self.partial[0] >> 24 & 0x3f;
        let doublewords = command_doublewords(opcode);
        if self.partial.len() < doublewords * 2 {
            return;
        }
        let command = std::mem::take(&mut self.partial).into_boxed_slice();
        self.state.record(&command);
        if opcode == SYNC_FULL {
            self.pipe_busy = false;
            self.interrupt = true;
        }
        if !self.capture.incomplete
            && self.captured_doublewords + doublewords <= CAPTURE_DOUBLEWORDS
        {
            self.captured_doublewords += doublewords;
            self.capture.commands.push(command);
        } else {
            self.capture.incomplete = true;
        }
    }

    pub(crate) fn interrupt_pending(&self) -> bool {
        self.interrupt
    }

    /// MI_MODE ClearDP.
    pub(crate) fn clear_interrupt(&mut self) {
        self.interrupt = false;
    }

    pub(crate) fn output_pending(&self) -> bool {
        matches!(self.stage, OutputStage::Pending { .. })
    }

    /// Whether a submission has not finished: its output is pending, or applied
    /// with the rest of its CPU store's tick still to run.
    pub(crate) fn tick_unfinished(&self) -> bool {
        self.stage != OutputStage::Idle
    }

    /// Ends a completed submission; true if the rest of its tick is still owed.
    pub(crate) fn finish_applied_output(&mut self) -> bool {
        let applied = self.stage == OutputStage::Applied;
        if applied {
            self.stage = OutputStage::Idle;
        }
        applied
    }

    fn take_capture(&mut self) -> RdpCapture {
        self.captured_doublewords = 0;
        std::mem::take(&mut self.capture)
    }

    /// Appends the DPC state to the cartridge fingerprint when it differs from
    /// reset. The output mode is included because it decides whether a later
    /// store completes or stops. The host capture is excluded.
    pub(crate) fn hash_state(&self, hash: &mut sha2::Sha256) {
        use sha2::Digest;
        let c = &self.cursor;
        let host = self.output == RdpOutput::Host;
        let counters = [self.clock_origin, self.pipe_origin, self.pipe_accumulated];
        if *c == Cursor::default()
            && !(self.xbus || self.freeze || self.flush || self.pipe_busy || self.interrupt || host)
            && self.partial.is_empty()
            && self.stage == OutputStage::Idle
            && counters == [0; 3]
            && self.state.is_power_on()
        {
            return;
        }
        hash.update(b"DPCS\0");
        for word in [c.start, c.end, c.current, c.run_end] {
            hash.update(word.to_be_bytes());
        }
        let flags = [
            c.start_pending,
            c.end_pending,
            self.xbus,
            self.freeze,
            self.pipe_busy,
            self.interrupt,
            host,
            self.flush,
        ];
        let packed = flags
            .iter()
            .enumerate()
            .fold(0u8, |byte, (bit, &flag)| byte | u8::from(flag) << bit);
        let stage = match self.stage {
            OutputStage::Idle => 0,
            OutputStage::Pending { tail_owed: true } => 1,
            OutputStage::Applied => 2,
            OutputStage::Pending { tail_owed: false } => 3,
        };
        hash.update([packed, stage, self.partial.len() as u8]);
        for word in &self.partial {
            hash.update(word.to_be_bytes());
        }
        if counters != [0; 3] {
            hash.update(b"DPCT\0");
            for count in counters {
                hash.update(count.to_be_bytes());
            }
        }
        self.state.hash(hash);
    }
}

impl crate::Machine {
    /// Commands the guest submitted to the RDP since the previous call, in order.
    /// Draining does not change guest state or its digest. Returns `None` for a
    /// profile without the RDP command interface.
    pub fn take_rdp_commands(&mut self) -> Option<RdpCapture> {
        Some(self.dp.as_mut()?.take_capture())
    }

    /// Selects who applies RDP RDRAM effects. Accepted only before the DPC leaves
    /// its reset state; returns `false` otherwise or without a DPC.
    pub fn set_rdp_output(&mut self, output: RdpOutput) -> bool {
        let Some(dp) = self.dp.as_mut() else {
            return false;
        };
        let at_reset = dp.cursor == Cursor::default()
            && !(dp.xbus || dp.freeze || dp.flush || dp.pipe_busy || dp.interrupt)
            && dp.stage == OutputStage::Idle
            && dp.partial.is_empty()
            && dp.capture == RdpCapture::default()
            && dp.clock_origin == 0
            && dp.pipe_accumulated == 0;
        if at_reset {
            dp.output = output;
        }
        at_reset
    }

    /// Whether a submission's RDRAM effects await [`Self::complete_rdp`].
    pub fn rdp_output_pending(&self) -> bool {
        self.dp.as_ref().is_some_and(Dpc::output_pending)
    }

    #[cfg(feature = "rdp-publication-probe")]
    #[doc(hidden)]
    pub fn can_probe_rsp_draw_publication(&self) -> bool {
        self.dp.as_ref().is_some_and(|dp| {
            dp.stage == (OutputStage::Pending { tail_owed: false }) && !dp.freeze && !dp.flush
        }) && self
            .rsp
            .as_ref()
            .is_some_and(|rsp| !rsp.dma_active() && !rsp.cpu_clock_tick_pending())
            && self.rdp_rdram_map().is_identity(self.ram.len())
    }

    /// The RDRAM map the RDP uses: the one its submitting store saw when it
    /// fetched the commands. A CPU store fetched before its tick advanced the
    /// clock; an RSP store fetched at the current time.
    fn rdp_rdram_map(&self) -> crate::ri::RdramMap {
        let mut time = self.cpu.time;
        if self
            .dp
            .as_ref()
            .is_some_and(|dp| dp.stage == OutputStage::Pending { tail_owed: true })
        {
            time = crate::GuestTime::from_ticks(time.ticks() - 1);
        }
        self.ri
            .as_ref()
            .map_or(crate::ri::RdramMap::Linear(self.ram.len()), |ri| {
                ri.memory_map(self.ram.len(), time)
            })
    }

    /// Reads physical RDRAM in guest byte order as the RDP sees it: while a
    /// submission is pending, as its store left it. Returns `false`, leaving
    /// `output` unspecified, when any byte is not backed by RDRAM. Reading has
    /// no guest effect.
    pub fn read_rdram_for_rdp(&self, physical: u32, output: &mut [u8]) -> bool {
        let layout = self.rdp_rdram_map();
        let Some(range) = layout.range(crate::PhysicalAddress(physical), output.len()) else {
            return false;
        };
        layout.copy_read(&self.ram, range, output);
        true
    }

    /// Physical RDRAM ranges whose bytes or hidden values, as the RDP sees them,
    /// may have changed since the previous call, other than by RDP completions.
    /// `None` means any byte may have: on the first call, after a restore or
    /// Expansion Pak installation, in a profile without hidden RDRAM, and while
    /// or just after the RDP sees RAM other than unchanged at its own address
    /// (other RI decoding, or low device current). Ranges are whole 4 KiB
    /// pages, in order. The record is host bookkeeping: it is not guest state
    /// and snapshots and digests leave it out.
    ///
    /// An RDP host that keeps its own copy of RDRAM calls this at each
    /// synchronization and refreshes only these ranges. Taking the record
    /// clears it, so a machine has at most one such host; any other caller
    /// would hide writes from it.
    pub fn take_rdram_writes_for_rdp(&mut self) -> Option<Vec<std::ops::Range<u32>>> {
        let identity = self.rdp_rdram_map().is_identity(self.ram.len());
        let written = self.hidden_rdram.as_mut()?.take_written(identity)?;
        Some(
            written
                .into_iter()
                .map(|range| range.start as u32..range.end.min(self.ram.len()) as u32)
                .collect(),
        )
    }

    /// Reads hidden RDRAM as the RDP sees it, one value per halfword from the
    /// halfword at even physical byte `physical` (see [`RdpHiddenWrite`]).
    /// Returns `false`, leaving `output` unspecified, for an odd address, when any
    /// halfword is not backed by RDRAM, or without hidden RDRAM. Reading has no
    /// guest effect. Unlike data bytes, hidden bits read as stored at any RDRAM
    /// current setting: how low current corrupts them is not modeled.
    pub fn read_hidden_rdram_for_rdp(&self, physical: u32, output: &mut [u8]) -> bool {
        let Some(hidden) = self.hidden_rdram.as_ref().map(|hidden| hidden.values()) else {
            return false;
        };
        if !physical.is_multiple_of(2) {
            return false;
        }
        let Some(range) = self
            .rdp_rdram_map()
            .range(crate::PhysicalAddress(physical), output.len() * 2)
        else {
            return false;
        };
        output.copy_from_slice(&hidden[range.start / 2..range.end / 2]);
        true
    }

    /// Applies a pending submission's RDRAM writes, in order, and lets the guest
    /// continue; after a CPU store, the next `run` first finishes its tick.
    /// Nothing is applied on error. Hidden RDRAM stays unchanged: use
    /// [`Self::complete_rdp_with_hidden`] when the submission changed it.
    ///
    /// The writes must be the effects of every command the guest submitted:
    /// a host whose drained capture was `incomplete` cannot produce them and
    /// must not complete the submission.
    pub fn complete_rdp(&mut self, writes: &[RdpWrite<'_>]) -> Result<(), RdpCompletionError> {
        self.complete_rdp_with_hidden(writes, &[])
    }

    /// [`Self::complete_rdp`] that also applies the submission's hidden RDRAM
    /// writes, after the data writes. Nothing is applied on error. The TMEM
    /// record stays unchanged: use [`Self::finish_rdp_submission`] to return it.
    pub fn complete_rdp_with_hidden(
        &mut self,
        writes: &[RdpWrite<'_>],
        hidden: &[RdpHiddenWrite<'_>],
    ) -> Result<(), RdpCompletionError> {
        self.finish_rdp_submission(RdpCompletion {
            writes,
            hidden,
            tmem: None,
        })
    }

    /// Applies a pending submission's RDRAM data and hidden writes and records
    /// the TMEM it left, then lets the guest continue as
    /// [`Self::complete_rdp`] does. Nothing is applied on error.
    ///
    /// TMEM is guest state the machine cannot compute: only loads change it,
    /// and every load reads RDRAM, so each change reaches the machine through
    /// a completion. Snapshots and the digest include the record, and
    /// [`Self::rdp_state`] returns it for a renderer created after a restore.
    pub fn finish_rdp_submission(
        &mut self,
        completion: RdpCompletion<'_>,
    ) -> Result<(), RdpCompletionError> {
        let RdpCompletion {
            writes,
            hidden,
            tmem,
        } = completion;
        if !self.rdp_output_pending() {
            return Err(RdpCompletionError::NotPending);
        }
        let layout = self.rdp_rdram_map();
        let ranges = writes
            .iter()
            .map(|write| {
                layout
                    .range(crate::PhysicalAddress(write.address), write.bytes.len())
                    .ok_or(RdpCompletionError::Unmapped {
                        address: write.address,
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let hidden_ranges = hidden
            .iter()
            .map(|write| {
                let address = write.address;
                if !address.is_multiple_of(2) {
                    return Err(RdpCompletionError::UnalignedHidden { address });
                }
                if let Some(index) = write.values.iter().position(|&value| value > 0b11) {
                    let address = address.wrapping_add(2 * index as u32);
                    return Err(RdpCompletionError::InvalidHidden { address });
                }
                let range = layout
                    .range(crate::PhysicalAddress(address), write.values.len() * 2)
                    .ok_or(RdpCompletionError::Unmapped { address })?;
                Ok(range.start / 2..range.end / 2)
            })
            .collect::<Result<Vec<_>, _>>()?;
        for (write, range) in writes.iter().zip(ranges) {
            self.ram[range].copy_from_slice(write.bytes);
        }
        if !hidden.is_empty() {
            let stored = self
                .hidden_rdram
                .as_mut()
                .expect("every profile with a DPC has hidden RDRAM")
                .values_unrecorded();
            for (write, range) in hidden.iter().zip(hidden_ranges) {
                stored[range].copy_from_slice(write.values);
            }
        }
        let dp = self.dp.as_mut().expect("pending");
        if let Some(tmem) = tmem {
            dp.state.tmem.copy_from_slice(tmem);
        }
        dp.stage = match dp.stage {
            OutputStage::Pending { tail_owed: true } => OutputStage::Applied,
            _ => OutputStage::Idle,
        };
        Ok(())
    }

    /// RDP state a renderer created now would lack. `None` for a profile
    /// without the RDP command interface, and while a submission awaits the
    /// host: the record then already holds that submission's state commands
    /// but TMEM from before it, so a renderer rebuilt from it would draw the
    /// submission's earlier commands with later state. Between submissions,
    /// for a host that drains and renders the capture at each completion, the
    /// complete undrained capture holds no loads or draws that read RDRAM, so
    /// replaying it after the record changes nothing. Reading has no guest effect.
    pub fn rdp_state(&self) -> Option<RdpStateRecord<'_>> {
        if self.rdp_output_pending() {
            return None;
        }
        let state = &self.dp.as_ref()?.state;
        Some(RdpStateRecord {
            commands: (0..STATE_SLOTS)
                .filter(|slot| state.framed & 1 << slot != 0)
                .map(|slot| {
                    let word = state.words[slot];
                    [(word >> 32) as u32, word as u32]
                })
                .collect(),
            tmem: &state.tmem,
        })
    }

    /// The RSP and the DPC it reaches through COP0 $c8–$c15, if the profile has an RSP.
    pub(crate) fn rsp_with_dpc(&mut self) -> Option<(&mut crate::rsp::Rsp, DpcBus<'_>)> {
        let layout = self.rdram_map();
        let rsp = self.rsp.as_mut()?;
        Some((
            rsp,
            DpcBus {
                dp: self.dp.as_mut(),
                ram: &self.ram,
                layout,
                time: self.cpu.time,
                #[cfg(feature = "rdp-publication-probe")]
                probe_ranges: None,
                #[cfg(feature = "rdp-publication-probe")]
                probe_load: false,
                #[cfg(feature = "rdp-publication-probe")]
                probe_draw: false,
                #[cfg(feature = "rdp-publication-probe")]
                probe_join_load: false,
                #[cfg(feature = "rdp-publication-probe")]
                probe_join_draw: false,
                #[cfg(feature = "rdp-publication-probe")]
                probe_join_dirty_draw: false,
                #[cfg(feature = "rdp-publication-probe")]
                probe_allow_dma_start: false,
                #[cfg(feature = "rdp-publication-probe")]
                probe_blocked_opcode: None,
                #[cfg(feature = "rdp-publication-probe")]
                probe_dma: None,
                #[cfg(feature = "rdp-publication-probe")]
                probe_dma_write_hull: None,
                #[cfg(feature = "rdp-publication-probe")]
                probe_blocked_texture: None,
                #[cfg(feature = "rdp-publication-probe")]
                probe_blocked_draw: None,
                #[cfg(feature = "rdp-publication-probe")]
                probe_conflicting_fetch: false,
            },
        ))
    }
}

/// The machine-owned DPC as the RSP reaches it, with RDRAM for command fetches.
pub(crate) struct DpcBus<'a> {
    dp: Option<&'a mut Dpc>,
    ram: &'a [u8],
    layout: crate::ri::RdramMap,
    time: GuestTime,
    #[cfg(feature = "rdp-publication-probe")]
    pub(crate) probe_ranges: Option<&'a [std::ops::Range<usize>]>,
    #[cfg(feature = "rdp-publication-probe")]
    pub(crate) probe_load: bool,
    #[cfg(feature = "rdp-publication-probe")]
    pub(crate) probe_draw: bool,
    #[cfg(feature = "rdp-publication-probe")]
    pub(crate) probe_join_load: bool,
    #[cfg(feature = "rdp-publication-probe")]
    pub(crate) probe_join_draw: bool,
    #[cfg(feature = "rdp-publication-probe")]
    pub(crate) probe_join_dirty_draw: bool,
    #[cfg(feature = "rdp-publication-probe")]
    pub(crate) probe_allow_dma_start: bool,
    #[cfg(feature = "rdp-publication-probe")]
    pub(crate) probe_blocked_opcode: Option<u8>,
    #[cfg(feature = "rdp-publication-probe")]
    pub(crate) probe_dma: Option<crate::reference::RdpPublicationRspStop>,
    #[cfg(feature = "rdp-publication-probe")]
    pub(crate) probe_dma_write_hull: Option<&'a std::ops::Range<usize>>,
    #[cfg(feature = "rdp-publication-probe")]
    pub(crate) probe_blocked_texture: Option<RdpLoadTileSourceObservation>,
    #[cfg(feature = "rdp-publication-probe")]
    pub(crate) probe_blocked_draw: Option<RdpDrawSourceObservation>,
    #[cfg(feature = "rdp-publication-probe")]
    pub(crate) probe_conflicting_fetch: bool,
}

impl crate::rsp::DpcPort for DpcBus<'_> {
    #[cfg(feature = "rdp-publication-probe")]
    fn publication_probe_active(&self) -> bool {
        self.probe_ranges.is_some()
    }

    #[cfg(feature = "rdp-publication-probe")]
    fn probe_allows_dma_start(&self) -> bool {
        self.probe_allow_dma_start
    }

    #[cfg(feature = "rdp-publication-probe")]
    fn note_dma_probe(&mut self, probe: Option<crate::sp_dma::SpDmaProbe>) {
        if let (Some(ranges), Some(probe)) = (self.probe_ranges, probe)
            && self.layout.is_identity(self.ram.len())
        {
            self.probe_dma = Some(crate::reference::RdpPublicationRspStop::Dma {
                to_rdram: probe.to_rdram,
                overlap: probe.draw_overlap(self.ram.len(), ranges),
            });
        }
    }

    fn read(&mut self, register: u32) -> Option<u32> {
        #[cfg(feature = "rdp-publication-probe")]
        if self.probe_ranges.is_some() && !matches!(register, 0x08 | 0x0c) {
            return None;
        }
        // The interface documentation only qualifies DPC_CLOCK as an RSP counter.
        if matches!(register, 0x14 | 0x18 | 0x1c) {
            return None;
        }
        self.dp.as_ref()?.read(register, self.time)
    }

    fn write(&mut self, register: u32, value: u32, dmem: &crate::sp_memory::SpLocalMemory) -> bool {
        let (ram, layout) = (self.ram, self.layout);
        let Some(dp) = self.dp.as_mut() else {
            return false;
        };
        #[cfg(feature = "rdp-publication-probe")]
        if let Some(ranges) = self.probe_ranges {
            if !matches!(register, 0x00 | 0x04) || !layout.is_identity(ram.len()) {
                return false;
            }
            let mut conflict = false;
            let guarded_fetch = |address: u32, xbus: bool| {
                if !xbus {
                    let read = layout.range(crate::PhysicalAddress(address), 8)?;
                    if ranges
                        .iter()
                        .any(|draw| read.start < draw.end && draw.start < read.end)
                    {
                        conflict = true;
                        return None;
                    }
                }
                fetch_doubleword(address, xbus, Some(dmem), ram, layout)
            };
            let join_dirty_draw = self.probe_join_dirty_draw
                && self.probe_dma_write_hull.is_some_and(|dirty| {
                    ranges
                        .iter()
                        .all(|first| !share_written_pages(first, dirty))
                });
            let accepted = dp.write_inner(
                register,
                value,
                self.time,
                guarded_fetch,
                Submitter::Rsp,
                Some(PendingDrawInspection {
                    join_load: self.probe_join_load,
                    join_draw: self.probe_join_draw,
                    join_dirty_draw,
                    load: &mut self.probe_load,
                    draw: &mut self.probe_draw,
                    blocked_opcode: &mut self.probe_blocked_opcode,
                    dma_write_hull: self.probe_dma_write_hull,
                    blocked_texture: &mut self.probe_blocked_texture,
                    blocked_draw: &mut self.probe_blocked_draw,
                    rdram_len: ram.len(),
                }),
            );
            self.probe_conflicting_fetch = conflict;
            return accepted;
        }
        let fetch =
            |address: u32, xbus: bool| fetch_doubleword(address, xbus, Some(dmem), ram, layout);
        dp.write(register, value, self.time, fetch, Submitter::Rsp)
    }

    fn output_pending(&self) -> bool {
        self.dp.as_ref().is_some_and(|dp| dp.output_pending())
    }
}

/// One command doubleword from RDRAM through the RI map or, with `xbus`, from
/// DMEM with wrapping offsets; `None` outside RDRAM or without SP memory.
pub(crate) fn fetch_doubleword(
    address: u32,
    xbus: bool,
    dmem: Option<&crate::sp_memory::SpLocalMemory>,
    ram: &[u8],
    layout: crate::ri::RdramMap,
) -> Option<[u8; 8]> {
    if xbus {
        return Some(dmem?.read_dmem::<8>(address));
    }
    let range = layout.range(crate::PhysicalAddress(address), 8)?;
    let mut bytes = [0; 8];
    layout.copy_read(ram, range, &mut bytes);
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::{Dpc, GuestTime, counter_elapsed, rcp_counter_clock};

    #[cfg(feature = "rdp-publication-probe")]
    #[test]
    fn rgba16_tile_source_bounds_include_the_last_padded_group() {
        let mut setup = super::RdpMemoryInputs::default();
        setup.observe(0x3d10_0008, 0x1001); // Nine RGBA16 pixels per source row.
        setup.observe(0x3510_0200, 0x0200_0000); // RGBA16 tile 2.
        let low = 0x0201_0008; // Tile 2, SH=4, TH=2 in integer coordinates.
        let high = 0x3400_8004; // SL=2, TL=1 in integer coordinates.
        assert_eq!(
            setup.rgba16_source_hull(high, low, 0x2000),
            Some(0x1017..0x1031)
        );
        assert_eq!(setup.rgba16_source_hull(high, low, 0x1030), None);
        setup.observe(0x3508_0200, 0x0200_0000);
        assert_eq!(setup.rgba16_source_hull(high, low, 0x2000), None);
    }

    #[cfg(feature = "rdp-publication-probe")]
    #[test]
    fn draw_source_distinguishes_overlap_from_a_shared_dirty_page() {
        use super::RdpDrawSourceObservation as Source;
        let mut setup = super::RdpMemoryInputs::default();
        setup.observe(0x3f10_001f, 0x1000); // RGBA16, 32 pixels per row.
        setup.observe(0x3e00_0000, 0x4000);
        setup.observe(0x2d00_0000, 0x0000_003c); // 16 rows, 1 KiB per plane.
        assert_eq!(
            setup.draw_source(&(0x4000..0x4008), 0x8000),
            Source::OverlappingHull
        );
        assert_eq!(
            setup.draw_source(&(0x1400..0x1408), 0x8000),
            Source::SeparateBytes
        );
        assert_eq!(
            setup.draw_source(&(0x6000..0x6008), 0x8000),
            Source::SeparatePages
        );
        assert_eq!(
            setup.draw_source(&(0x1000..0x1008), 0x43ff),
            Source::Unsupported
        );
    }

    fn digest(dpc: &Dpc) -> Vec<u8> {
        use sha2::Digest;
        let mut hash = sha2::Sha256::new();
        dpc.hash_state(&mut hash);
        hash.finalize().to_vec()
    }

    /// Each recorded register and TMEM byte alone changes the DPC's digest;
    /// framing a command that sets no state changes nothing.
    #[test]
    fn the_rdp_state_record_alone_changes_the_digest() {
        let reset = digest(&Dpc::default());
        let with = |command: [u32; 2]| {
            let mut dpc = Dpc::default();
            dpc.state.record(&command);
            dpc
        };
        assert_eq!(digest(&with([0x2700_0000, 0])), reset, "Sync Pipe");
        let combine = digest(&with([0x3c00_0000, 1]));
        assert_ne!(combine, reset);
        assert_ne!(digest(&with([0x3c00_0000, 2])), combine);
        // Set Tile Size and Load Tile with the same fields set the same state.
        assert_eq!(
            digest(&with([0x3200_0004, 0x0300_0008])),
            digest(&with([0x3400_0004, 0x0300_0008]))
        );
        assert_ne!(
            digest(&with([0x3200_0004, 0x0300_0008])),
            digest(&with([0x3200_0004, 0x0400_0008])),
            "tiles are separate"
        );
        let mut base = Dpc::default();
        base.state.tmem[2048] = 1;
        let base_digest = digest(&base);
        assert_ne!(base_digest, reset);
        for address in 0..super::RDP_TMEM_BYTES {
            let mut dpc = base.clone();
            dpc.state.tmem[address] ^= 2;
            assert_ne!(digest(&dpc), base_digest, "TMEM byte {address}");
        }
    }

    #[test]
    fn counter_wrap_retains_the_cpu_to_rcp_phase() {
        let clock = |time| rcp_counter_clock(GuestTime::from_ticks(time));
        assert_eq!(clock(25_165_823), 0x00ff_ffff);
        assert_eq!(clock(25_165_824), 0);
        assert_eq!(clock(25_165_825), 0);
        assert_eq!(clock(25_165_826), 1);
        assert_eq!(counter_elapsed(clock(25_165_826), clock(25_165_823)), 2);
    }
}
