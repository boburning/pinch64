// SPDX-License-Identifier: GPL-3.0-or-later

//! RDP command interface (DPC) registers and command DMA.
//!
//! Register behavior follows N64brew "Reality Display Processor/Interface",
//! revision 5765 (<https://n64brew.dev/wiki/Reality_Display_Processor/Interface?oldid=5765>).
//! Writing DPC_START latches a pending start; further writes while it is pending
//! are ignored. Writing DPC_END either extends the current or last transfer (no
//! start pending), starts the pending transfer (none running, even under FREEZE),
//! or marks the end pending behind the running one. DPC_CURRENT follows the
//! command intake in guest time ([`intake`]) and reaches DPC_END after it.
//! FREEZE suspends the DMA without blocking register writes, and holds or
//! stalls command work scheduled before it set ([`freeze`]). Command lengths follow N64brew "Reality Display
//! Processor/Commands", revision 5947, as in the `pinch64-rdp` fixtures.
//!
//! The pinned nemu64-test RDP cases
//! (<https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/rdp/mod.rs>)
//! fix what the interface page leaves open: a second START while START_VALID is
//! ignored, END under FREEZE still starts the pending transfer (START_VALID clears,
//! END_VALID stays clear, CURRENT = START), a started transfer reads CBUF_READY,
//! PIPE_BUSY and START_GCLK, and SYNC_FULL leaves CBUF_READY alone.
//!
//! Command fetch runs to END within the register write that allows it;
//! only the address DPC_CURRENT reports trails it.
//! Commands issue in sequence. PipeSync, SyncTile, ordinary fill-cycle
//! rectangles ([`fill`]), other draws ([`raster`]) and texture and palette
//! uploads take additional time. SyncFull raises MI.DP after its own time
//! and a fixed drain (see [`texture`]). PIPE_BUSY and START_GCLK span from the
//! start of a transfer, even an empty one, until SyncFull completes.
//! TMEM_BUSY and DPC_TMEM follow a window around each modeled 16-bit
//! upload (see [`tmem`]). DMA_BUSY and CBUF_READY follow
//! the command intake (see [`intake`]), and CMD_BUSY each write's commands
//! from their first arrival until the last has issued (see [`command`]).
//!
//! FLUSH is a status flag set and cleared by its write bits. Its effects
//! are unqualified, so it may be set or kept only while the DPC is idle
//! (no START latched, no transfer or command unfinished, PIPE_BUSY clear).
//! A START or END write while it is set stops as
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
//! DPC_STATUS reads FREEZE, the pending bits, and PIPE_BUSY and START_GCLK
//! as modeled (set from a transfer's start until SYNC_FULL). CMD_BUSY,
//! DMA_BUSY and TMEM_BUSY are set, and CBUF_READY clear, only for work
//! scheduled before the hold: DMA_BUSY and CBUF_READY follow its intake,
//! and CMD_BUSY and TMEM_BUSY follow its hold ([`freeze`]).
//! Accu64 #1144 reads CMD_BUSY set (`062`, `0E2`) for a
//! frozen END-only offer that hardware fetched while frozen. The pinned ares RDP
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
//! measures the modeled active interval. The CMD_BUSY counter reads zero.
//! DPC_STATUS bit 6 clears DPC_TMEM. CPU word stores to CLOCK are ignored. Writes to DPC_CURRENT or
//! other counters, RSP writes to CLOCK,
//! simultaneous set/clear requests, and an END below CURRENT (incremental) or below
//! START (new transfer) have no qualified behavior and stop as unsupported
//! accesses.
//!
//! Framed commands are captured for the host renderer, like AI PCM capture. The
//! capture never stalls the guest: past its host budget it is marked incomplete.
//! Draining it does not change guest state or the state digest.
//!
//! A command that reads or writes RDRAM (triangles, rectangles or
//! TLUT/block/tile loads) has its effect within the submitting store.
//! Without a host renderer ([`RdpOutput::Unavailable`], the default), a
//! transfer that would complete such a command stops as unsupported before
//! any effect. With [`RdpOutput::Host`] the store retires and `run`
//! stops with
//! [`ExecutionExit::RdpOutputPending`](crate::ExecutionExit::RdpOutputPending)
//! until the host applies the RDRAM writes with
//! [`Machine::complete_rdp`](crate::Machine::complete_rdp). The rest of the
//! store's tick (timers, device and DMA progress, the RSP clock) is deferred
//! until then, so the renderer sees and changes RDRAM exactly as the store left
//! it, before any same-tick DMA.
//!
//! Deferred publication: when the reference engine passes a [`Deferral`], the
//! store instead retires as if the output were already applied, and the DPC
//! records a conservative memory footprint ([`RdpFootprint`]). At the first
//! conflict the access makes the output pending and retries after the host
//! publishes. Guest observations stay in the same order.
//! [`Machine::send_rdp_output`](crate::Machine::send_rdp_output) hands deferred
//! commands to the renderer early. What they write stays guarded in the same way
//! until it is published, separately from output that the guest submits later.

mod command;
pub(crate) mod contention;
mod edges;
mod fill;
mod freeze;
mod intake;
mod raster;
pub(crate) use intake::CurrentView;
mod texture;
mod tmem;

use crate::GuestTime;
use crate::rdp_footprint::{Access, ImageRegisters, RdpFootprint};

/// Host budget for captured commands between drains, in 64-bit command words.
/// One pass over the 8 MiB RDRAM expansion fits.
const CAPTURE_DOUBLEWORDS: usize = 1 << 20;

const ADDRESS_MASK: u32 = 0x00ff_fff8;
const SYNC_FULL: u32 = 0x29;
const COUNTER_MASK: u32 = 0x00ff_ffff;
const CLEAR_TMEM_COUNTER: u32 = 1 << 6;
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
    draws(opcode) || loads_texture(opcode)
}

fn draws(opcode: u32) -> bool {
    matches!(opcode, 0x08..=0x0f | 0x24 | 0x25 | 0x36)
}

fn loads_texture(opcode: u32) -> bool {
    matches!(opcode, 0x30 | 0x33 | 0x34)
}

#[cfg(feature = "rdp-output-window")]
fn state_only(opcode: u32) -> bool {
    matches!(
        opcode,
        0x00 | 0x26..=0x28 | 0x2a..=0x2f | 0x32 | 0x35 | 0x37..=0x3f
    )
}

/// Complete commands and the fetched words they consume. A partial
/// command supplies its earlier header and needs only the remaining words.
/// Planning writes the issue time into each such word.
fn framed_commands<'a>(
    partial: &[u32],
    mut data: &'a mut [intake::Fetched],
) -> impl Iterator<Item = ([u32; 2], &'a mut [intake::Fetched])> + use<'a> {
    let mut prefix = partial
        .first_chunk::<2>()
        .map(|&header| (header, partial.len() / 2));
    std::iter::from_fn(move || {
        let (header, previous) = prefix.unwrap_or((data.first()?.words, 0));
        let count = command_doublewords(header[0] >> 24 & 63) - previous;
        let command = data.split_off_mut(..count)?;
        prefix = None;
        Some((header, command))
    })
}

/// Who applies the RDRAM effects of submitted commands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RdpOutput {
    /// No renderer: completing a command that accesses RDRAM stops as unsupported.
    #[default]
    Unavailable,
    /// The host renders each submission and returns its RDRAM writes before
    /// a guest operation can observe them.
    Host,
}

/// RDRAM data to publish at a physical address, in guest byte order.
/// A renderer can include untouched bytes between changes only if their
/// values match backing storage at the point this copy takes effect.
/// Hidden RDRAM values are published separately.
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
    /// A write lacks contiguous RDRAM backing at this boundary.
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
/// fields of Set Tile Size (Nintendo 64 Programming Manual §13.9). Load Block's
/// `dxt` takes the place of `th`. The pinned paraLLEl-RDP build retains these
/// bounds even when a load transfers no texels.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct RdpState {
    /// One command doubleword per slot: [`STATE_OPCODES`], then Set Tile for
    /// tiles 0–7, then tile size for tiles 0–7.
    words: [u64; STATE_SLOTS],
    /// Bit `n` set when slot `n` was framed since power-on.
    framed: u32,
    #[serde(with = "crate::snapshot::bytes")]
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

    fn register(&self, opcode: u32) -> Option<[u32; 2]> {
        let slot = STATE_OPCODES.iter().position(|&code| code == opcode)?;
        (self.framed & (1 << slot) != 0).then(|| {
            let word = self.words[slot];
            [(word >> 32) as u32, word as u32]
        })
    }

    /// Image, scissor and depth controls in force after the framed commands.
    fn image_registers(&self) -> ImageRegisters {
        let mut registers = ImageRegisters::default();
        let mut unused = RdpFootprint::default();
        for opcode in [0x3d, 0x3e, 0x3f, 0x2d, 0x2f] {
            if let Some(header) = self.register(opcode) {
                registers.observe(header, &mut unused);
            }
        }
        registers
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

/// Framed commands in submission order, stored end to end so that recording one
/// needs no allocation of its own.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct RdpCommands {
    words: Vec<u32>,
    /// Where each command ends in `words`.
    ends: Vec<u32>,
}

impl RdpCommands {
    pub fn push(&mut self, command: &[u32]) {
        self.words.extend_from_slice(command);
        self.ends
            .push(u32::try_from(self.words.len()).expect("a bounded capture"));
    }

    /// No commands, with room for as many as these.
    fn emptied(&self) -> Self {
        Self {
            words: Vec::with_capacity(self.words.len()),
            ends: Vec::with_capacity(self.ends.len()),
        }
    }

    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &[u32]> {
        let mut start = 0;
        self.ends.iter().map(move |&end| {
            let command = &self.words[start..end as usize];
            start = end as usize;
            command
        })
    }
}

impl std::ops::Index<usize> for RdpCommands {
    type Output = [u32];

    fn index(&self, index: usize) -> &[u32] {
        let start = index.checked_sub(1).map_or(0, |last| self.ends[last]);
        &self.words[start as usize..self.ends[index] as usize]
    }
}

impl<C: AsRef<[u32]>> FromIterator<C> for RdpCommands {
    fn from_iter<I: IntoIterator<Item = C>>(commands: I) -> Self {
        let mut all = Self::default();
        for command in commands {
            all.push(command.as_ref());
        }
        all
    }
}

impl std::fmt::Debug for RdpCommands {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

// A saved state holds one list of words per command.
impl serde::Serialize for RdpCommands {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter())
    }
}

impl<'de> serde::Deserialize<'de> for RdpCommands {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Vec::<RdpCommand>::deserialize(deserializer)?
            .into_iter()
            .collect())
    }
}

/// Commands the guest submitted since the previous drain, in submission order.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RdpCapture {
    pub commands: RdpCommands,
    /// A new RDRAM-effecting submission starts at each of these command
    /// indexes. The host preserves these pass boundaries inside one capture:
    /// a later submission can load a texture that an earlier one drew.
    pub submission_boundaries: Vec<usize>,
    /// Later commands exceeded the host budget and were not captured. The guest
    /// consumed them normally; a renderer must not present this capture as complete.
    pub incomplete: bool,
}

#[cfg(feature = "rdp-output-window")]
impl RdpCapture {
    /// The capture contains at least one draw and only drawing, state or pipe commands.
    pub fn draws_only(&self) -> bool {
        self.has_effects_only(draws)
    }

    /// The capture contains a texture load and only load, state or pipe commands.
    /// It produces no RDRAM writes and contains no SyncFull.
    pub fn loads_only(&self) -> bool {
        self.has_effects_only(loads_texture)
    }

    fn has_effects_only(&self, is_effect: impl Fn(u32) -> bool) -> bool {
        let mut found_effect = false;
        for command in self.commands.iter() {
            let Some(&high) = command.first() else {
                return false;
            };
            let opcode = high >> 24 & 63;
            if is_effect(opcode) {
                found_effect = true;
            } else if !state_only(opcode) {
                return false;
            }
        }
        !self.incomplete && found_effect
    }
}

/// Raw RDP image and scissor commands in force when a prospective draw starts.
/// The renderer interprets these to determine its actual backing accesses.
#[cfg(feature = "rdp-output-window")]
#[derive(Clone, Copy)]
pub struct RdpDrawRegisters {
    pub color_image: Option<[u32; 2]>,
    pub depth_image: Option<[u32; 2]>,
    pub scissor: Option<[u32; 2]>,
}

#[cfg(feature = "rdp-output-window")]
impl RdpDrawRegisters {
    fn new(state: &RdpState) -> Self {
        Self {
            color_image: state.register(0x3f),
            depth_image: state.register(0x3e),
            scissor: state.register(0x2d),
        }
    }
}

#[cfg(feature = "rdp-output-window")]
pub(crate) struct DrawWindow<'a> {
    pub(crate) targets: &'a [std::ops::Range<usize>],
    pub(crate) dirty: Option<std::ops::Range<usize>>,
    pub(crate) admit_draw: &'a mut dyn FnMut(RdpDrawRegisters, &std::ops::Range<usize>) -> bool,
    pub(crate) joined: bool,
}

#[cfg(feature = "rdp-output-window")]
pub(crate) fn overlaps(first: &std::ops::Range<usize>, second: &std::ops::Range<usize>) -> bool {
    first.start < second.end && second.start < first.end
}

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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

/// Only capacity is reused between DPC writes. A refusal drops the buffers
/// without committing the scheduled intakes.
#[derive(Default)]
struct WriteBuffers {
    added: Vec<intake::Intake>,
    fetched: Vec<intake::Fetched>,
}

impl Clone for WriteBuffers {
    fn clone(&self) -> Self {
        // Only the live footprint and committed intakes belong in a snapshot.
        Self::default()
    }
}

/// Whether the fast engine's page map follows the guarded pages as they are.
/// Not so for a copy, which may meet another map.
#[derive(Default)]
struct GuardsFollowed(bool);

impl Clone for GuardsFollowed {
    fn clone(&self) -> Self {
        Self(false)
    }
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Dpc {
    #[serde(skip)]
    flat: Option<Box<flat::Layer>>,
    /// Host observation, which a copy shares.
    #[cfg(feature = "graphics-tasks")]
    #[serde(skip)]
    tasks: crate::graphics_tasks::Tap,
    cursor: Cursor,
    xbus: bool,
    freeze: bool,
    flush: bool,
    /// A transfer has started or a word arrived since the last framed SyncFull.
    pipe_open: bool,
    /// End of the outstanding command work, uploads included, in CPU ticks.
    load_through: u64,
    /// CMD_BUSY intervals that have not ended yet, in order.
    cmd: edges::Edges<command::Busy>,
    /// Distinct future SyncFull deadlines in guest order.
    syncs: std::collections::VecDeque<u64>,
    /// DPC_CURRENT before the first of `intakes` shows.
    shown_current: u32,
    /// Fetched doublewords still on their way to DPC_CURRENT, in order.
    intakes: edges::Edges<intake::Intake>,
    /// The earliest tick a fresh command buffer group may begin.
    intake_free: u64,
    /// Doublewords in a partial group that an END extension can still fill.
    intake_used: u8,
    /// TMEM_BUSY intervals that have not ended yet, in order.
    tmem: edges::Edges<tmem::Busy>,
    /// DPC_TMEM from intervals already folded out of `tmem`.
    tmem_accumulated: u32,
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
    /// While [`OutputStage::Deferred`], or pending after a deferral was
    /// considered: the RDRAM the unpublished commands may touch. Host
    /// bookkeeping that the digest leaves out.
    footprint: RdpFootprint,
    /// Whether the unpublished commands include some with an RDRAM effect
    /// that the host has not taken to draw. The rest are [`Self::sent`].
    #[serde(skip)]
    unsent: bool,
    /// What the commands may write that the host draws meanwhile
    /// ([`Machine::send_rdp_output`]). No snapshot is taken until they are
    /// published.
    #[serde(skip)]
    sent: Option<RdpFootprint>,
    /// What lets the access go on that made output pending.
    #[serde(skip)]
    wait: Wait,
    /// Cleared with each change of [`Self::footprint`] or [`Self::sent`].
    #[serde(skip)]
    guards_followed: GuardsFollowed,
    #[serde(skip)]
    buffers: Option<Box<WriteBuffers>>,
    /// A deferred submission must be published before a refused access retries.
    publish_requested: bool,
    /// FREEZE's hold on work scheduled before it set.
    hold: freeze::Hold,
    /// Time that other RDRAM traffic took from the work in progress.
    debt: contention::Debt,
    /// The pictures that the VI reads beside that work, as they stood at the
    /// DPC write that brought its last commands.
    scan: Option<crate::vi::PictureScan>,
    /// When that work draws plain triangles, in order.
    plain: edges::Edges<contention::Plain>,
}

/// A device DMA transfer that may still access RDRAM: its physical start
/// address, a byte count that bounds what it touches, and how.
pub(crate) type DmaSpan = (u32, u64, Access);

/// What lets a submission's RDRAM effects stay deferred while the guest runs:
/// the RDP sees identity-decoded RDRAM of this size, and these transfers are
/// all the device DMA that may still access it.
pub(crate) struct Deferral {
    pub(crate) ram_bytes: usize,
    pub(crate) dma: [Option<DmaSpan>; 6],
}

/// How a write's RDRAM-accessing commands become visible to the guest.
pub(crate) enum Completion<'a, 'w> {
    /// At the store, or later under a deferral.
    Store(Option<&'a Deferral>),
    /// Joined to the pending draw's publication.
    #[cfg(feature = "rdp-output-window")]
    Window(&'a mut DrawWindow<'w>),
    #[cfg(not(feature = "rdp-output-window"))]
    #[allow(dead_code)]
    Never(std::marker::PhantomData<&'w ()>),
}

/// What an access needs from the host while output is pending.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Wait {
    /// The publication of all output.
    #[default]
    Publication,
    /// Only that of [`Dpc::sent`]. Later output goes on being deferred.
    Sent,
    /// Only that the host takes the commands. They load what the access
    /// changes, but write nothing that it touches.
    Loads,
}

impl Wait {
    /// For an access to what [`Dpc::sent`] or the later commands hold back.
    /// `blocks` tells it for the later ones.
    fn before(access: Access, blocks: impl Fn(Access) -> bool) -> Self {
        if !blocks(access) {
            Self::Sent
        } else if blocks(Access::Read) {
            Self::Publication
        } else {
            Self::Loads
        }
    }
}

/// Progress of a host-rendered submission's RDRAM effects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum OutputStage {
    #[default]
    Idle,
    /// The effects await the host. A CPU store's tick is unfinished and its rest
    /// is owed; an RSP store comes last in its tick, so nothing is owed.
    Pending { tail_owed: bool },
    /// The effects are applied; the rest of the CPU store's tick has not run yet.
    Applied,
    /// The effects are not applied yet, but the guest continues: every guest
    /// access that could observe or change what the commands touch first
    /// publishes them ([`Dpc::footprint`]).
    Deferred,
}

/// The processor whose store reached the DPC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Submitter {
    /// A CPU store, before the rest of its tick.
    Cpu,
    /// An RSP COP0 move, the last work of its tick.
    Rsp,
}

/// Who wrote a DPC register, and the VI that slows the work it starts.
#[derive(Clone, Copy)]
pub(crate) struct Source<'a> {
    pub(crate) submitter: Submitter,
    pub(crate) vi: Option<&'a crate::vi::Vi>,
}

/// A write with scanout closed.
#[cfg(test)]
impl From<Submitter> for Source<'_> {
    fn from(submitter: Submitter) -> Self {
        Self {
            submitter,
            vi: None,
        }
    }
}

impl Dpc {
    pub(crate) fn restoration_record(&self) -> Option<RdpStateRecord<'_>> {
        if self.output_pending() || self.output_deferred() {
            return None;
        }
        Some(RdpStateRecord {
            commands: self.state_commands(),
            tmem: &self.state.tmem,
        })
    }

    /// See [`RdpStateRecord::commands`].
    pub(crate) fn state_commands(&self) -> Vec<[u32; 2]> {
        let state = &self.state;
        (0..STATE_SLOTS)
            .filter(|slot| state.framed & 1 << slot != 0)
            .map(|slot| {
                let word = state.words[slot];
                [(word >> 32) as u32, word as u32]
            })
            .collect()
    }

    /// Whether commands come from DMEM.
    #[cfg(feature = "graphics-tasks")]
    pub(crate) fn xbus(&self) -> bool {
        self.xbus
    }

    #[cfg(feature = "graphics-tasks")]
    pub(crate) fn observe_tasks(&mut self, tasks: crate::graphics_tasks::Tap) {
        self.tasks = tasks;
    }

    /// The register offset for a physical address in the DPC window. The eight
    /// registers mirror every 0x20 bytes through 0x041F_FFFF.
    pub(crate) fn register(physical: u32) -> Option<u32> {
        (physical & 0xfff0_0000 == 0x0410_0000).then_some(physical & 0x1c)
    }

    /// FREEZE holds a transfer whose fetch-ahead is not qualified. Without
    /// a waiting END, hardware CURRENT stays inside the held transfer and
    /// the model reports its lowest value, fetching nothing as ares does.
    /// With an END waiting, a fetch-ahead may already have promoted it, so
    /// CURRENT may be in the next transfer and the pending bits may differ.
    fn current_unknown(&self) -> bool {
        let cursor = &self.cursor;
        self.freeze && cursor.current < cursor.run_end && cursor.end_pending
    }

    pub(crate) fn read(&self, register: u32, time: GuestTime) -> Option<u32> {
        let unknown = self.current_unknown();
        match register {
            0x00 => Some(self.cursor.start),
            0x04 => Some(self.cursor.end),
            0x08 if !unknown => Some(self.reported_current(time.ticks())),
            0x0c if !unknown => Some(self.status(time.ticks())),
            0x10 => Some(counter_elapsed(rcp_counter_clock(time), self.clock_origin)),
            0x14 => Some(0), // The CMD_BUSY counter is not modeled.
            0x1c => Some(self.tmem_counter(self.work_now(time.ticks()))),
            0x18 => Some(self.pipe_counter(rcp_counter_clock(time))),
            _ => None,
        }
    }

    fn pipe_busy(&self) -> bool {
        self.pipe_open || !self.syncs.is_empty() || self.stalled()
    }

    fn pipe_counter(&self, now: u32) -> u32 {
        let active = if self.pipe_busy() {
            counter_elapsed(now, self.pipe_origin)
        } else {
            0
        };
        (self.pipe_accumulated + active) & COUNTER_MASK
    }

    fn status(&self, now: u64) -> u32 {
        let work = self.work_now(now);
        // TFR1 reads START_GCLK clear after a stall's thaw, PIPE_BUSY still
        // set. During the stall's hold it is extrapolated.
        let clock = self.pipe_busy() && !self.stalled();
        u32::from(self.xbus)
            | u32::from(self.freeze) << 1
            | u32::from(self.flush) << 2
            | u32::from(clock) << 3 // START_GCLK
            | u32::from(self.tmem_busy(work)) << 4
            | u32::from(self.pipe_busy()) << 5
            | u32::from(self.cmd_busy(work)) << 6
            | u32::from(self.cbuf_ready(now)) << 7
            | u32::from(self.dma_busy(now)) << 8
            | u32::from(self.cursor.end_pending) << 9
            | u32::from(self.cursor.start_pending) << 10
    }

    /// The last tick through which STATUS reads what it reads at `now`, if no
    /// DPC write comes, or `None` if it cannot be read. A held or stalled edge
    /// only ends this early. The DPC must have advanced to `now`. Before the
    /// next SyncFull no other traffic moves an edge.
    pub(crate) fn status_steady_through(&self, now: u64) -> Option<u64> {
        if self.current_unknown() {
            return None;
        }
        // A long list has thousands of these edges, and its microcode asks
        // about as often.
        let next = [
            self.cmd_edges().find(|&edge| edge > now),
            self.tmem_edges().find(|&edge| edge > now),
            self.intake_edges(now).filter(|&edge| edge > now).min(),
            self.syncs.front().copied().filter(|&edge| edge > now),
        ]
        .into_iter()
        .flatten()
        .min();
        Some(next.map_or(u64::MAX, |edge| edge - 1))
    }

    /// Applies a register write and runs the DMA it allows. `fetch` reads one
    /// command doubleword at an RDRAM address or, with `xbus`, a DMEM address.
    /// Returns `false` with no effect for an unsupported write or a transfer that
    /// would read outside the available memory.
    #[cfg(test)]
    pub(crate) fn write(
        &mut self,
        register: u32,
        value: u32,
        time: GuestTime,
        fetch: impl FnMut(u32, bool) -> Option<[u8; 8]>,
        source: Source,
        deferral: Option<&Deferral>,
    ) -> bool {
        self.write_with_window(
            register,
            value,
            time,
            fetch,
            (source, None),
            Completion::Store(deferral),
        )
    }

    pub(crate) fn write_with_window(
        &mut self,
        register: u32,
        value: u32,
        time: GuestTime,
        mut fetch: impl FnMut(u32, bool) -> Option<[u8; 8]>,
        (source, camera): (Source<'_>, Option<&crate::rsp::camera::Camera>),
        completion: Completion<'_, '_>,
    ) -> bool {
        let Source { submitter, vi } = source;
        let mut cursor = self.cursor;
        let (mut xbus, mut freeze, mut flush) = (self.xbus, self.freeze, self.flush);
        // The next fetched doubleword begins a transfer.
        let mut begins = false;
        // FREEZE holds a transfer whose fetch-ahead is not qualified: a write whose
        // outcome depends on how far hardware fetched stops.
        let held = freeze && cursor.current < cursor.run_end;
        // Nothing qualifies what a stalled DPC does with another transfer.
        if self.stalled() && matches!(register, 0x00 | 0x04) {
            return false;
        }
        match register {
            // CPU stores to the read-only clock retire without changing its
            // origin or advancing command DMA. CLR_CLOCK lives in STATUS.
            0x10 if submitter == Submitter::Cpu => return true,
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
                    begins = true;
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
                || self.pipe_busy())
        {
            return false;
        }
        // Read the whole transfer before any effect so a failing fetch leaves none.
        // The planned cursor also carries any pending transfer it promoted, even
        // one that fetches nothing.
        let mut buffers = self.buffers.take().unwrap_or_default();
        let WriteBuffers { added, fetched } = &mut *buffers;
        let deferred = self.stage == OutputStage::Deferred;
        // Commands are fetched only here, during a register write: RSP leads
        // rely on that to run while XBUS reads DMEM.
        if !freeze {
            // Whether deferred commands write none of the rest of a transfer.
            let mut untouched = None;
            loop {
                let pending = cursor.start_pending;
                let Some(address) = cursor.next() else { break };
                let promoted = pending && !cursor.start_pending;
                // Deferred commands may write the command memory: publish them
                // before this fetch reads it.
                let range = address as usize..address as usize + 8;
                if promoted {
                    untouched = None;
                }
                if deferred
                    && !xbus
                    && !*untouched.get_or_insert_with(|| {
                        let rest = address as usize..cursor.run_end as usize;
                        !self.blocks(&rest, Access::Read)
                    })
                    && self.blocks(&range, Access::Read)
                {
                    self.publish_requested = true;
                    self.wait =
                        Wait::before(Access::Read, |access| self.footprint.blocks(&range, access));
                    return false;
                }
                let Some(bytes) = fetch(address, xbus) else {
                    return false;
                };
                fetched.push(intake::Fetched::new(
                    address,
                    std::mem::take(&mut begins) || promoted,
                    bytes,
                ));
            }
        }
        let capture_size = self.captured_doublewords + self.partial.len() / 2 + fetched.len();
        if deferred && capture_size > CAPTURE_DOUBLEWORDS {
            // The earlier capture must drain before this write commits.
            self.publish_requested = true;
            self.wait = Wait::Publication;
            return false;
        }
        // A repeated END with no new words leaves the cursor and the last
        // scheduled CURRENT identical. No issue, intake or capture to plan.
        // DMA may still force publication, and this write still settles debt.
        if register == 0x04
            && !freeze
            && fetched.is_empty()
            && cursor == self.cursor
            && let Completion::Store(deferral) = completion
        {
            let now = time.ticks();
            if !self.intake_room(0, 0, now) {
                return false;
            }
            if deferred {
                self.check_deferral(capture_size, deferral, submitter);
            }
            self.settle(self.delay(now));
            self.retire_intakes(now);
            self.retire_plain(now);
            self.buffers = Some(buffers);
            return true;
        }
        let starts = self.cursor.start_pending && !cursor.start_pending;
        // Clearing FREEZE releases held work before the commands it fetches.
        let thaw = (self.freeze && !freeze)
            .then(|| self.thaw(time.ticks()))
            .flatten();
        // Held work that the thaw would push past guest time stops first.
        if thaw.is_some_and(|thaw| !self.thaw_fits(thaw)) {
            return false;
        }
        // Held work owes no debt, so at most one of the two moves an edge.
        let delay = self.delay(time.ticks());
        let shift = |tick| thaw.map_or(tick, |thaw| thaw.shift(tick));
        let Some(plan) = self.plan(fetched, time, vi, shift(self.delayed_end(delay))) else {
            return false;
        };
        let transfers = fetched
            .iter()
            .filter(|doubleword| doubleword.begins)
            .count();
        if !self.intake_room(fetched.len(), transfers, time.ticks())
            || !self.tmem_room(plan.uploads.len())
            || (plan.cmd_through != 0 && !self.cmd_room())
        {
            return false;
        }
        // A late refill or the CMD_BUSY tail may exceed guest time even
        // when the commands themselves finish in time. Check before any
        // publication decision or guest-visible change.
        let Some(intake) = self.plan_intake(
            fetched,
            time.ticks(),
            &plan,
            cursor.current,
            (
                shift(delay.intake(self.intake_free)),
                self.last_arrival(delay),
            ),
            added,
        ) else {
            return false;
        };
        let rdram_access = plan.rdram_access;
        if rdram_access && self.output == RdpOutput::Unavailable {
            return false;
        }
        let deferral = match completion {
            Completion::Store(deferral) => {
                debug_assert!(matches!(
                    self.stage,
                    OutputStage::Idle | OutputStage::Deferred
                ));
                deferral
            }
            #[cfg(feature = "rdp-output-window")]
            Completion::Window(window) => {
                if !self.accept_during_draw(fetched, window) {
                    return false;
                }
                None
            }
            #[cfg(not(feature = "rdp-output-window"))]
            Completion::Never(_) => None,
        };
        // Paths without deferral publish the earlier work first.
        debug_assert!(
            !(deferred && rdram_access && deferral.is_none()),
            "an RDRAM-effecting DPC write joined deferred output without a deferral"
        );
        // A capture that begins after a send joins nothing.
        let joins = deferred && rdram_access && (self.unsent || self.sent.is_none());
        self.unsent |= rdram_access;
        if rdram_access || deferred {
            if let Some(deferral) = deferral {
                // Commands already deferred keep what they touch.
                if !deferred {
                    self.footprint.clear_for(deferral.ram_bytes);
                }
                debug_assert_eq!(self.footprint.ram_bytes(), deferral.ram_bytes);
                // State changes commit below. Only an effect in this transfer
                // needs the image state at that point in the command stream.
                if rdram_access {
                    let mut registers = self.state.image_registers();
                    for (header, _) in framed_commands(&self.partial, fetched) {
                        registers.observe(header, &mut self.footprint);
                    }
                }
            }
            self.check_deferral(capture_size, deferral, submitter);
        }
        if joins {
            self.capture
                .submission_boundaries
                .push(self.capture.commands.len());
        }
        let now = rcp_counter_clock(time);
        let pipe_before = self.pipe_busy();
        let pipe_total = self.pipe_counter(now);
        let clear_pipe_counter = register == 0x0c && value & CLEAR_PIPE_COUNTER != 0;
        if register == 0x0c && value & CLEAR_TMEM_COUNTER != 0 {
            self.clear_tmem_counter(self.work_now(time.ticks()));
        }
        if register == 0x0c && value & CLEAR_CLOCK != 0 {
            self.clock_origin = now;
        }
        // PIPE_BUSY becomes 1 as soon as a transfer starts, including an empty one.
        if starts {
            self.pipe_open = true;
        }
        self.cursor = cursor;
        self.xbus = xbus;
        let freezes = freeze && !self.freeze;
        self.freeze = freeze;
        self.flush = flush;
        self.settle(delay);
        if let Some(thaw) = thaw {
            self.apply_thaw(thaw);
        }
        self.commit_intake(intake, time.ticks());
        // Even an empty or frozen new transfer ends the preceding group.
        if starts && transfers == 0 {
            self.intake_used = 0;
        }
        self.load_through = plan.through;
        if !fetched.is_empty() {
            self.scan = plan.scan;
        }
        self.syncs.extend(plan.syncs);
        self.extend_plain(plan.plain, self.work_now(time.ticks()));
        self.tmem.extend(plan.uploads);
        for word in fetched.iter() {
            if let Some(layer) = &mut self.flat
                && matches!(self.partial.len(), 2 | 4 | 6)
            {
                layer.edge |= camera.is_none_or(|c| c.marked(word.address, xbus, word.words));
            }
            self.receive(word.words);
        }
        // Retain what the RSP's whole DMEM can hold, as microcode buffers its
        // commands there. Larger lists still grow normally but leave no large
        // reservation behind.
        const RETAIN_DOUBLEWORDS: usize = crate::sp_memory::BANK_BYTES / 8;
        if added.capacity() <= RETAIN_DOUBLEWORDS && fetched.capacity() <= RETAIN_DOUBLEWORDS {
            fetched.clear();
            self.buffers = Some(buffers);
        }
        if pipe_before != self.pipe_busy() || clear_pipe_counter {
            self.pipe_accumulated = if clear_pipe_counter { 0 } else { pipe_total };
            self.pipe_origin = if self.pipe_busy() { now } else { 0 };
        }
        if freezes {
            self.hold_on_freeze(time.ticks());
        }
        true
    }

    fn check_deferral(
        &mut self,
        capture_size: usize,
        deferral: Option<&Deferral>,
        submitter: Submitter,
    ) {
        if deferral.is_some() {
            self.guards_followed.0 = false;
        }
        // Keep the undrained capture well inside its budget and every
        // transfer still in flight clear of the commands.
        let room = !self.capture.incomplete && capture_size <= CAPTURE_DOUBLEWORDS / 2;
        let defer = room
            && deferral.is_some_and(|deferral| {
                deferral.ram_bytes == self.footprint.ram_bytes()
                    && deferral
                        .dma
                        .iter()
                        .flatten()
                        .all(|&(start, bytes, access)| {
                            !self.footprint.blocks_span(start, bytes, access)
                        })
            });
        self.stage = if defer {
            OutputStage::Deferred
        } else {
            OutputStage::Pending {
                tail_owed: submitter == Submitter::Cpu,
            }
        };
    }

    #[cfg(feature = "rdp-output-window")]
    fn accept_during_draw(
        &self,
        data: &mut [intake::Fetched],
        window: &mut DrawWindow<'_>,
    ) -> bool {
        if self.stage != (OutputStage::Pending { tail_owed: false })
            || self.capture.incomplete
            || self.captured_doublewords + self.partial.len() / 2 + data.len() > CAPTURE_DOUBLEWORDS
        {
            return false;
        }
        let mut joined = false;
        let mut registers = window
            .dirty
            .as_ref()
            .map(|_| RdpDrawRegisters::new(&self.state));
        for (header, _) in framed_commands(&self.partial, data) {
            let opcode = header[0] >> 24 & 63;
            if draws(opcode) {
                if joined
                    || registers
                        .zip(window.dirty.as_ref())
                        .is_some_and(|(registers, dirty)| {
                            window.targets.iter().any(|target| overlaps(target, dirty))
                                || !(window.admit_draw)(registers, dirty)
                        })
                {
                    return false;
                }
                joined = true;
            } else if !state_only(opcode) {
                return false;
            } else if let Some(registers) = registers.as_mut() {
                match opcode {
                    0x3f => registers.color_image = Some(header),
                    0x3e => registers.depth_image = Some(header),
                    0x2d => registers.scissor = Some(header),
                    _ => {}
                }
            }
        }
        window.joined = joined;
        true
    }

    fn receive(&mut self, [high, low]: [u32; 2]) {
        self.pipe_open = true;
        let opcode = self.partial.first().copied().unwrap_or(high) >> 24 & 0x3f;
        let doublewords = command_doublewords(opcode);
        let whole = [high, low];
        let command: &[u32] = if doublewords == 1 && self.partial.is_empty() {
            &whole
        } else {
            self.partial.extend(whole);
            if self.partial.len() < doublewords * 2 {
                return;
            }
            &self.partial
        };
        if let Some(layer) = &mut self.flat {
            layer.camera.push(std::mem::take(&mut layer.edge));
            layer.finished |= opcode == SYNC_FULL;
        }
        #[cfg(feature = "graphics-tasks")]
        self.tasks.command(command);
        self.state.record(command);
        if opcode == SYNC_FULL {
            self.pipe_open = false;
        }
        if !self.capture.incomplete
            && self.captured_doublewords + doublewords <= CAPTURE_DOUBLEWORDS
        {
            self.captured_doublewords += doublewords;
            self.capture.commands.push(command);
        } else {
            self.capture.incomplete = true;
        }
        self.partial.clear();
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

    pub(crate) fn output_deferred(&self) -> bool {
        self.stage == OutputStage::Deferred
    }

    /// Whether deferred commands could be observed or changed by a guest
    /// `access` to the RAM bytes `range`. If so, they become pending, so
    /// that the host publishes them before the access retries.
    #[inline]
    pub(crate) fn publish_before(
        &mut self,
        range: &std::ops::Range<usize>,
        access: Access,
    ) -> bool {
        let blocks = self.output_blocks(range, access);
        if blocks {
            self.stage = OutputStage::Pending { tail_owed: false };
            self.wait = Wait::before(access, |access| self.footprint.blocks(range, access));
        }
        blocks
    }

    fn blocks(&self, range: &std::ops::Range<usize>, access: Access) -> bool {
        self.footprint.blocks(range, access)
            || self
                .sent
                .as_ref()
                .is_some_and(|sent| sent.blocks(range, access))
    }

    /// Whether a guest `access` to `range` would make deferred output
    /// pending, as [`Self::publish_before`] does, without changing anything.
    pub(crate) fn output_blocks(&self, range: &std::ops::Range<usize>, access: Access) -> bool {
        self.stage == OutputStage::Deferred && self.blocks(range, access)
    }

    /// Whether deferred output guards the pages that it did at
    /// [`Self::follow_guards`].
    pub(crate) fn guards_followed(&self) -> bool {
        self.stage == OutputStage::Deferred && self.guards_followed.0
    }

    /// The page map holds [`Self::guarded_pages`] from now on.
    pub(crate) fn follow_guards(&mut self) {
        self.guards_followed.0 = true;
    }

    /// Write the page bitmaps that deferred output guards to `words`.
    pub(crate) fn guarded_pages(&self, words: &mut [(u64, u64)]) {
        words.fill((0, 0));
        if self.stage == OutputStage::Deferred {
            self.footprint.add_guarded_pages(words);
            if let Some(sent) = &self.sent {
                sent.add_guarded_pages(words);
            }
        }
    }

    /// Make deferred output pending, before an access whose RDRAM effect is
    /// not bounded here or a refused access that asked for it. Returns whether
    /// it did.
    pub(crate) fn publish_deferred(&mut self) -> bool {
        self.publish_requested = false;
        let deferred = self.stage == OutputStage::Deferred;
        if deferred {
            self.stage = OutputStage::Pending { tail_owed: false };
            self.wait = Wait::Publication;
        }
        deferred
    }

    /// Whether output is unpublished with the guest between instructions.
    pub(crate) fn output_unpublished(&self) -> bool {
        self.stage == OutputStage::Deferred || self.sent.is_some()
    }

    /// Hand the deferred commands to the host, which publishes them later.
    fn send_deferred(&mut self) -> Option<RdpCapture> {
        // Only an access that stopped deferred output has this wait, so no tick
        // is owed.
        let waits = self.output_pending() && self.wait == Wait::Loads;
        if !(waits || self.output_deferred()) || self.sent.is_some() {
            return None;
        }
        self.stage = OutputStage::Deferred;
        self.wait = Wait::Publication;
        self.unsent = false;
        self.sent = Some(self.footprint.take_writes());
        self.guards_followed.0 = false;
        Some(self.take_capture())
    }

    /// A refused DPC write or RSP DMA start needs the deferred output first.
    pub(crate) fn take_publish_request(&mut self) -> bool {
        let wait = self.wait;
        let published = std::mem::take(&mut self.publish_requested) && self.publish_deferred();
        if published {
            self.wait = wait;
        }
        published
    }

    /// Whether a device transfer of `bytes` from `start` would observe or
    /// change deferred commands. If so, the start is refused until the host
    /// publishes them.
    pub(crate) fn refuse_dma(&mut self, (start, bytes, access): DmaSpan) -> bool {
        let blocks = |footprint: &RdpFootprint| footprint.blocks_span(start, bytes, access);
        let refuse = self.stage == OutputStage::Deferred
            && (blocks(&self.footprint) || self.sent.as_ref().is_some_and(blocks));
        if refuse {
            self.publish_requested = true;
            self.wait = Wait::before(access, |access| {
                self.footprint.blocks_span(start, bytes, access)
            });
        }
        refuse
    }

    /// Whether every byte of `range` lies in a page that the commands whose
    /// publication is next may write, as far as a deferral bounded them.
    pub(crate) fn footprint_writes_cover(&self, range: &std::ops::Range<usize>) -> Option<bool> {
        let footprint = self.sent.as_ref().unwrap_or(&self.footprint);
        (footprint.ram_bytes() != 0).then(|| footprint.writes_cover(range))
    }

    /// Whether a submission has not finished: its output is pending, or applied
    /// with the rest of its CPU store's tick still to run. Deferred output
    /// does not hold the tick.
    pub(crate) fn tick_unfinished(&self) -> bool {
        matches!(
            self.stage,
            OutputStage::Pending { .. } | OutputStage::Applied
        )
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
        // The next one is often as long. Growing it again and again from
        // nothing takes longer than a command does.
        let next = RdpCapture {
            commands: self.capture.commands.emptied(),
            ..RdpCapture::default()
        };
        let mut capture = std::mem::replace(&mut self.capture, next);
        if let Some(layer) = &mut self.flat {
            layer.reshape(&mut capture, &self.state);
        }
        capture
    }

    // An RSP pause can leave a SyncFull due but unsettled. Its debt can
    // move later CMD edges, even if only the retried DMA incurs that debt.
    // Match the first retirement in advance without running the device.
    fn cmd_retired_through(&self, work: u64) -> u64 {
        self.syncs.front().map_or(work, |&due| work.min(due))
    }

    // A finished interval can linger until the next full device tick.
    // A SyncFull due now can still be owed by an unfinished CPU store.
    pub(crate) fn snapshot(&self, now: GuestTime) -> Self {
        let mut saved = self.clone();
        let work = self.work_now(now.ticks());
        saved.retire_intakes(now.ticks());
        if saved.syncs.is_empty() && self.work_through(work).is_none() {
            saved.load_through = 0;
            saved.clear_debt();
        }
        saved.retire_cmd(self.cmd_retired_through(work));
        saved.retire_plain(work);
        saved
    }

    /// Appends the DPC state to the cartridge fingerprint when it differs from
    /// reset. The output mode is included because it decides whether a later
    /// store completes or stops. The host capture is excluded.
    pub(crate) fn hash_state(&self, hash: &mut sha2::Sha256, now: GuestTime) {
        use sha2::Digest;
        let c = &self.cursor;
        let host = self.output == RdpOutput::Host;
        let work = self.work_now(now.ticks());
        let counters = [self.clock_origin, self.pipe_origin, self.pipe_accumulated];
        if *c == Cursor::default()
            && !(self.xbus
                || self.freeze
                || self.flush
                || self.pipe_busy()
                || self.interrupt
                || host)
            && self.partial.is_empty()
            && self.stage == OutputStage::Idle
            && counters == [0; 3]
            && self.state.is_power_on()
            && self.intake_idle(now.ticks())
            && self.tmem_idle(work)
            && self.tmem_counter(work) == 0
            && self.cmd_idle(work)
            && self.hold == freeze::Hold::None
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
            self.pipe_open,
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
            OutputStage::Deferred => 4,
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
        // Work that ended by now is the same state whenever it was cleared.
        let through = self.work_through(work);
        if through.is_some() || !self.syncs.is_empty() {
            hash.update(b"DPLD\0");
            hash.update(through.unwrap_or(0).to_be_bytes());
            hash.update((self.syncs.len() as u32).to_be_bytes());
            for due in &self.syncs {
                hash.update(due.to_be_bytes());
            }
            self.hash_debt(hash);
            self.hash_plain(hash, work);
            if let Some(scan) = &self.scan {
                hash.update(b"DPSC\0");
                scan.hash(hash);
            }
        }
        self.hash_cmd(hash, self.cmd_retired_through(work));
        self.hash_intakes(hash, now.ticks());
        self.hash_tmem(hash, work);
        self.hash_hold(hash);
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
            && !(dp.xbus || dp.freeze || dp.flush || dp.pipe_busy() || dp.interrupt)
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

    /// Whether an RSP submission's output can stay pending during a guarded
    /// continuation. CPU submissions first publish before paying their tick tail.
    #[cfg(feature = "rdp-output-window")]
    pub fn can_extend_pending_draw(&self) -> bool {
        // The window clocks the RSP by itself, which a fast slice would repeat.
        if self.fast.is_some() {
            return false;
        }
        // Store tracking, code capture and the retire record observe only
        // the run loop's steps.
        if self
            .code_observer
            .as_ref()
            .is_some_and(|observer| observer.tracks_stores() || observer.retire.is_some())
        {
            return false;
        }
        // A transfer can finish on the tick that submitted this draw.
        // Use ordinary issue for a latched read or interrupt successor.
        if self
            .cpu_stall
            .is_some_and(|stall| stall.dmem_read.is_some() || stall.interrupt_delay)
        {
            return false;
        }
        // A postponed Watch is taken only at the run loop's issue boundary.
        if self
            .cop0
            .as_ref()
            .is_some_and(|cop0| cop0.watch_pending.is_some())
        {
            return false;
        }
        // The caller must present this field before running the next tick.
        if self
            .vi
            .as_ref()
            .is_some_and(|vi| vi.interrupted_field_at(self.cpu.time.ticks()))
        {
            return false;
        }
        self.dp.as_ref().is_some_and(|dp| {
            dp.stage == (OutputStage::Pending { tail_owed: false }) && !dp.freeze && !dp.flush
        }) && self.rsp.as_ref().is_some_and(|rsp| {
            !rsp.manually_clocked() && !rsp.dma_active() && !rsp.cpu_clock_tick_pending()
        }) && self.rdp_rdram_map().is_identity(self.ram.len())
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

    /// Reads physical RDRAM in guest byte order through the address map for
    /// the submission. The host reads before advancing a pending draw so it
    /// retains the submitting store's input version. Guarded continuation
    /// can write unrelated pages while the draw remains pending.
    /// Returns `false` with unspecified `output` if the range lacks contiguous backing.
    /// Reading has no guest effect.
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
        #[cfg(feature = "graphics-tasks")]
        self.graphics_tasks_note_written();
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
    /// Returns `false`, leaving `output` unspecified, for an odd address, without
    /// contiguous backing, or without hidden RDRAM. Reading has no
    /// guest effect. Unlike data bytes, hidden bits read as stored at any RDRAM
    /// current setting: how low current corrupts them is not modeled.
    pub fn read_hidden_rdram_for_rdp(&self, physical: u32, output: &mut [u8]) -> bool {
        let stored = self.observe_hidden_rdram(physical, output.len());
        stored
            .map(|stored| output.copy_from_slice(stored))
            .is_some()
    }

    /// What [`Self::read_hidden_rdram_for_rdp`] reads, in place.
    pub fn observe_hidden_rdram(&self, physical: u32, values: usize) -> Option<&[u8]> {
        let hidden = self.hidden_rdram.as_ref()?.values();
        if !physical.is_multiple_of(2) {
            return None;
        }
        let range = self
            .rdp_rdram_map()
            .range(crate::PhysicalAddress(physical), values.checked_mul(2)?)?;
        hidden.get(range.start / 2..range.end / 2)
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
        if !self.rdp_output_pending() && !self.rdp_output_sent() {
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
                // Most writes are long and right. Combine their values first,
                // which takes many at a time.
                let bits = write.values.iter().fold(0, |bits, value| bits | value);
                if bits > 0b11
                    && let Some(index) = write.values.iter().position(|&value| value > 0b11)
                {
                    let address = address.wrapping_add(2 * index as u32);
                    return Err(RdpCompletionError::InvalidHidden { address });
                }
                let range = layout
                    .range(crate::PhysicalAddress(address), write.values.len() * 2)
                    .ok_or(RdpCompletionError::Unmapped { address })?;
                Ok(range.start / 2..range.end / 2)
            })
            .collect::<Result<Vec<_>, _>>()?;
        #[cfg(feature = "graphics-tasks")]
        self.graphics_tasks_note_drawn(&ranges);
        for (write, range) in writes.iter().zip(ranges) {
            if let Some(hidden) = &mut self.hidden_rdram {
                hidden.drawn(range.clone());
            }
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
        dp.guards_followed.0 = false;
        if dp.sent.take().is_some() && dp.unsent {
            // Only the commands sent earlier are published. Later ones stay
            // as they are, unless they are pending because of the former.
            if dp.wait == Wait::Sent {
                dp.wait = Wait::Publication;
                dp.stage = OutputStage::Deferred;
            }
            return Ok(());
        }
        dp.unsent = false;
        dp.wait = Wait::Publication;
        dp.footprint = RdpFootprint::default();
        dp.publish_requested = false;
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
        self.dp.as_ref()?.restoration_record()
    }

    /// The RSP and the DPC it reaches through COP0 $c8–$c15, if the profile has an RSP.
    pub(crate) fn rsp_with_dpc(&mut self) -> Option<(&mut crate::rsp::Rsp, DpcBus<'_>)> {
        self.rsp_with_dpc_at(self.cpu.time)
    }

    /// As [`Self::rsp_with_dpc`] for an RSP whose own time differs from the
    /// CPU's.
    pub(crate) fn rsp_with_dpc_at(
        &mut self,
        time: GuestTime,
    ) -> Option<(&mut crate::rsp::Rsp, DpcBus<'_>)> {
        let rsp = self.rsp.as_mut()?;
        Some((
            rsp,
            DpcBus {
                dp: self.dp.as_mut(),
                device_deadlines: &mut self.device_deadlines,
                ram: &self.ram,
                ri: self.ri.as_ref(),
                time,
                source: Source {
                    submitter: Submitter::Rsp,
                    vi: self.vi.as_ref(),
                },
                devices: self.rdp_defer_active.then_some(DeviceDma {
                    pi: self.pi.as_ref(),
                    si: self.cartridge_si.as_ref(),
                    ai: self.cartridge_ai.as_ref(),
                }),
            },
        ))
    }

    /// Host policy: whether RDP submissions may stay unpublished while the
    /// guest runs, until a guest access could observe or change what they
    /// touch, a field starts or the host asks ([`Self::publish_rdp_output`]).
    /// Guest behavior is the same either way; only how often the host renders
    /// changes. Generated CPU code can run during deferral if its transfers
    /// to or from backing memory pass the footprint check that stepping
    /// applies.
    pub fn set_rdp_deferral(&mut self, enabled: bool) {
        self.rdp_deferral = enabled;
    }

    /// Whether submitted RDP output awaits publication while the guest runs.
    pub fn rdp_output_deferred(&self) -> bool {
        self.dp.as_ref().is_some_and(Dpc::output_deferred)
    }

    /// Make deferred RDP output pending, so that the host publishes it with
    /// [`Self::finish_rdp_submission`] before observing RDRAM, the scanout or
    /// the machine state. Returns whether any was deferred.
    pub fn publish_rdp_output(&mut self) -> bool {
        self.dp.as_mut().is_some_and(Dpc::publish_deferred)
    }

    /// Take the deferred commands so that the host draws them while the guest
    /// goes on. Their effects on RDRAM stay unpublished and what they write
    /// stays guarded, but the guest may change what they read. The next
    /// [`Self::finish_rdp_submission`] publishes them alone, also while later
    /// output is deferred or pending.
    ///
    /// Output that is pending because the guest is about to change what the
    /// commands load can be taken too. It is deferred again, and the guest
    /// goes on. `None` in every other state, and while earlier commands still
    /// await their publication.
    pub fn send_rdp_output(&mut self) -> Option<RdpCapture> {
        self.dp.as_mut()?.send_deferred()
    }

    /// Whether commands from [`Self::send_rdp_output`] await publication.
    pub fn rdp_output_sent(&self) -> bool {
        self.dp.as_ref().is_some_and(|dp| dp.sent.is_some())
    }

    /// Whether every byte of physical `range` lies in a page that the
    /// pending commands may write, as bounded when they could be deferred.
    /// `None` without such a bound. Hosts can check their readback with it.
    pub fn rdp_footprint_writes_cover(&self, range: std::ops::Range<usize>) -> Option<bool> {
        self.dp.as_ref()?.footprint_writes_cover(&range)
    }

    /// What a submission from the CPU or the RSP needs to stay deferred, if
    /// deferral is active and the RDP sees identity-decoded RDRAM.
    pub(crate) fn rdp_deferral_context(&self, sp_dma: [Option<DmaSpan>; 2]) -> Option<Deferral> {
        if !self.rdp_defer_active || !self.rdp_rdram_map().is_identity(self.ram.len()) {
            return None;
        }
        DeviceDma {
            pi: self.pi.as_ref(),
            si: self.cartridge_si.as_ref(),
            ai: self.cartridge_ai.as_ref(),
        }
        .deferral(self.ram.len(), sp_dma)
    }

    /// Before a guest access to the RAM bytes `range` (indices into RAM):
    /// stop for the host to publish deferred RDP output it could observe or
    /// change. The access then retries.
    #[inline]
    pub(crate) fn publish_before(
        &mut self,
        range: &std::ops::Range<usize>,
        access: Access,
    ) -> Result<(), crate::ExecutionExit> {
        if self
            .dp
            .as_mut()
            .is_some_and(|dp| dp.publish_before(range, access))
        {
            return Err(crate::ExecutionExit::RdpOutputPending);
        }
        Ok(())
    }

    /// Stop for the host to publish any deferred RDP output, before an access
    /// whose RDRAM effects are not bounded here.
    pub(crate) fn publish_before_any(&mut self) -> Result<(), crate::ExecutionExit> {
        if self.publish_rdp_output() {
            return Err(crate::ExecutionExit::RdpOutputPending);
        }
        Ok(())
    }

    /// An RSP exit: a COP0 move refused until deferred output is published
    /// stops for publication instead, with the move still owed.
    pub(crate) fn rsp_exit(&mut self, exit: crate::ExecutionExit) -> crate::ExecutionExit {
        if self.dp.as_mut().is_some_and(Dpc::take_publish_request) {
            if let Some(rsp) = self.rsp.as_mut() {
                rsp.owe_publication();
            }
            crate::ExecutionExit::RdpOutputPending
        } else {
            exit
        }
    }
}

/// The device DMA, other than the RSP's, that may access RDRAM while RDP
/// output is deferred.
#[derive(Clone, Copy)]
pub(crate) struct DeviceDma<'a> {
    pi: Option<&'a crate::pi::Pi>,
    si: Option<&'a crate::m1::Si>,
    ai: Option<&'a crate::m1::Ai>,
}

impl DeviceDma<'_> {
    fn deferral(self, ram_bytes: usize, sp_dma: [Option<DmaSpan>; 2]) -> Option<Deferral> {
        let [ai, ai_queued] = self.ai.map_or([None; 2], crate::m1::Ai::rdram_spans);
        Some(Deferral {
            ram_bytes,
            dma: [
                sp_dma[0],
                sp_dma[1],
                self.pi.and_then(crate::pi::Pi::rdram_span),
                self.si.and_then(crate::m1::Si::rdram_span),
                ai,
                ai_queued,
            ],
        })
    }
}

/// The machine-owned DPC as the RSP reaches it, with RDRAM for command fetches.
pub(crate) struct DpcBus<'a> {
    dp: Option<&'a mut Dpc>,
    device_deadlines: &'a mut crate::machine::DeviceDeadlines,
    ram: &'a [u8],
    ri: Option<&'a crate::ri::RdramInterface>,
    time: GuestTime,
    /// The RSP, and the VI at `time`.
    source: Source<'a>,
    /// Present while RDP output may be deferred.
    devices: Option<DeviceDma<'a>>,
}

impl DpcBus<'_> {
    fn rdram_map(&self) -> crate::ri::RdramMap {
        self.ri
            .map_or(crate::ri::RdramMap::Linear(self.ram.len()), |ri| {
                ri.memory_map(self.ram.len(), self.time)
            })
    }
}

impl crate::rsp::DpcPort for DpcBus<'_> {
    fn read(&mut self, register: u32) -> Option<u32> {
        self.dp.as_ref()?.read(register, self.time)
    }

    fn write(
        &mut self,
        register: u32,
        value: u32,
        dmem: &crate::sp_memory::SpLocalMemory,
        sp_dma: [Option<DmaSpan>; 2],
    ) -> bool {
        let (ram, layout) = (self.ram, self.rdram_map());
        let identity = layout.is_identity(ram.len());
        let deferral = self
            .devices
            .filter(|_| identity)
            .and_then(|devices| devices.deferral(ram.len(), sp_dma));
        let Some(dp) = self.dp.as_mut() else {
            return false;
        };
        let fetch = |address: u32, xbus: bool| {
            if identity && !xbus {
                return ram.get(address as usize..)?.first_chunk().copied();
            }
            fetch_doubleword(address, xbus, Some(dmem), ram, layout)
        };
        let accepted = dp.write_with_window(
            register,
            value,
            self.time,
            fetch,
            (self.source, dmem.camera.as_deref()),
            Completion::Store(deferral.as_ref()),
        );
        #[cfg(feature = "graphics-tasks")]
        if accepted {
            dp.tasks.submitted(ram);
        }
        if accepted && let Some(due) = dp.next_due() {
            // A texture completion can follow the next VI read but
            // precede the end of an otherwise skippable interval.
            self.device_deadlines.next = self.device_deadlines.next.min(due);
            self.device_deadlines.idle = self.device_deadlines.idle.min(due);
        }
        accepted
    }

    fn refuse_dma(&mut self, span: DmaSpan) -> bool {
        self.dp.as_mut().is_some_and(|dp| dp.refuse_dma(span))
    }

    fn dma_started(&mut self, length: u32) {
        if let Some(dp) = &mut self.dp {
            dp.contend_dma(self.time.ticks(), length);
        }
    }

    fn output_pending(&self) -> bool {
        self.dp.as_ref().is_some_and(|dp| dp.output_pending())
    }
}

/// A DPC access during an unpublished draw. The canonical DPC transaction
/// still commits only after fetching and qualifying the entire transfer.
#[cfg(feature = "rdp-output-window")]
pub(crate) struct DrawDpc<'machine, 'window, 'policy> {
    pub(crate) bus: DpcBus<'machine>,
    pub(crate) window: &'window mut DrawWindow<'policy>,
}

#[cfg(feature = "rdp-output-window")]
impl crate::rsp::DpcPort for DrawDpc<'_, '_, '_> {
    fn read(&mut self, register: u32) -> Option<u32> {
        if matches!(register, 0x08 | 0x0c) {
            self.bus.read(register)
        } else {
            None
        }
    }

    fn write(
        &mut self,
        register: u32,
        value: u32,
        dmem: &crate::sp_memory::SpLocalMemory,
        _: [Option<DmaSpan>; 2],
    ) -> bool {
        if !matches!(register, 0x00 | 0x04) {
            return false;
        }
        let (ram, layout) = (self.bus.ram, self.bus.rdram_map());
        if !layout.is_identity(ram.len()) {
            return false;
        }
        let Some(dp) = self.bus.dp.as_mut() else {
            return false;
        };
        let targets = self.window.targets;
        let fetch = |address: u32, xbus: bool| {
            if !xbus {
                let range = layout.range(crate::PhysicalAddress(address), 8)?;
                if targets.iter().any(|target| overlaps(target, &range)) {
                    return None;
                }
            }
            fetch_doubleword(address, xbus, Some(dmem), ram, layout)
        };
        dp.write_with_window(
            register,
            value,
            self.bus.time,
            fetch,
            (self.bus.source, dmem.camera.as_deref()),
            Completion::Window(self.window),
        )
    }

    fn refuse_dma(&mut self, span: DmaSpan) -> bool {
        self.bus.refuse_dma(span)
    }

    fn dma_started(&mut self, length: u32) {
        self.bus.dma_started(length);
    }

    fn output_pending(&self) -> bool {
        self.bus.output_pending()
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

mod flat;

impl crate::Machine {
    /// Keep flat artwork in proportion during Wider 3D view. Off by default.
    pub fn set_flat_shape(&mut self, enabled: bool) {
        let enabled = enabled && self.wider_view();
        if let (Some(rsp), Some(dp)) = (&mut self.rsp, &mut self.dp) {
            rsp.track_camera(enabled, self.cpu.time.ticks() != 0);
            if dp.flat.is_some() != enabled {
                dp.flat = enabled.then(|| Box::new(flat::Layer::from_state(&dp.state)));
            }
        }
    }

    /// Whether the current wider view tracks flat artwork.
    pub fn flat_shape(&self) -> bool {
        self.dp.as_ref().is_some_and(|dp| dp.flat.is_some())
    }

    /// Remember the actual VI source after a successful scanout.
    pub fn note_scanout(&mut self) {
        if let Some(layer) = self.dp.as_mut().and_then(|dp| dp.flat.as_mut())
            && let Some(vi) = &self.vi
        {
            layer.shown(vi.registers(), self.ram.len());
            if layer.outlived_old_lists()
                && let Some(rsp) = &mut self.rsp
            {
                rsp.forget_unknown_camera();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Dpc, GuestTime, RdpCapture, RdpCommand, counter_elapsed, rcp_counter_clock};

    #[test]
    fn completed_work_has_one_checkpoint_regardless_of_the_last_device_tick() {
        use crate::{Machine, Snapshot, VirtualAddress};

        for tick in [43, 44, 45] {
            let mut m = Machine::new(VirtualAddress(0));
            let mut dp = Dpc::default();
            // A single NoOp occupies ticks through 44 without an interrupt.
            assert!(dp.write(
                4,
                8,
                GuestTime::from_ticks(40),
                |_, _| Some([0; 8]),
                super::Submitter::Rsp.into(),
                None
            ));
            assert_eq!(dp.load_through, 44);
            m.dp = Some(dp);
            m.cpu.time = GuestTime::from_ticks(tick);

            // Grouped execution need not have advanced the DPC by now.
            let digest = m.state_digest();
            let bytes = m.snapshot_bytes();
            assert!(bytes == m.snapshot().to_bytes());
            assert_eq!(m.dp.as_ref().unwrap().load_through, 44);
            m.dp.as_mut().unwrap().advance(m.cpu.time);
            assert_eq!(m.state_digest(), digest);
            assert!(m.snapshot_bytes() == bytes, "tick {tick}");

            // A subsequent SyncFull still waits for any unfinished work,
            // then occupies four clocks and drains for another 116.
            m.restore_owned(Snapshot::from_bytes(&bytes, &m).unwrap());
            let dp = m.dp.as_mut().unwrap();
            assert!(dp.write(
                4,
                16,
                m.cpu.time,
                |_, _| Some(0x2900_0000_0000_0000u64.to_be_bytes()),
                super::Submitter::Rsp.into(),
                None
            ));
            assert_eq!(dp.next_due(), Some(tick.max(44) + 120));
        }
    }

    #[test]
    fn a_checkpoint_keeps_a_sync_due_on_the_unfinished_cpu_tick() {
        use crate::{Machine, Snapshot, VirtualAddress};

        let mut m = Machine::new(VirtualAddress(0));
        m.cpu.time = GuestTime::from_ticks(160);
        m.dp = Some(Dpc {
            output: super::RdpOutput::Host,
            stage: super::OutputStage::Applied,
            load_through: 160,
            syncs: [160].into(),
            ..Dpc::default()
        });
        let bytes = m.snapshot_bytes();
        m.restore_owned(Snapshot::from_bytes(&bytes, &m).unwrap());
        let dp = m.dp.as_mut().unwrap();
        assert_eq!(dp.stage, super::OutputStage::Applied);
        assert_eq!(dp.next_due(), Some(160));
        assert!(!dp.interrupt_pending());
        dp.advance(m.cpu.time);
        assert!(dp.interrupt_pending());
        assert_eq!(dp.next_due(), None);
    }

    #[test]
    fn split_triangle_coefficients_survive_a_failed_fetch_and_restore() {
        use super::{RdpOutput, Submitter};
        use crate::{Machine, Snapshot, VirtualAddress};

        // Shaded, textured triangles take 22 doublewords with Z and 20
        // without. Depending on the split, the retry fetches 24 to 44
        // doublewords. The coefficients and the flipped rectangle's
        // second doubleword look like SyncFull headers.
        let mut words: Vec<u32> = (0..84).map(|i| 0x2900_0000 | i).collect();
        words[0] = 0xcf00_0000;
        words[44] = 0xce00_0000;
        words.extend([0xe500_4004, 0x0000_1001, 0x2900_0000, 0x0400_0400]);
        words.extend([0xe900_0000, 0]);
        let end = words.len() as u32 * 4;
        let now = GuestTime::from_ticks(40);
        let submit = |dp: &mut Dpc, limit| {
            dp.write(
                4,
                limit,
                now,
                |address, _| {
                    let pair = words.get(address as usize / 4..)?.first_chunk::<2>()?;
                    // The failed transfer sees different bytes before running
                    // off the end. None of those bytes may survive the retry.
                    if limit > end {
                        return Some([0xff; 8]);
                    }
                    Some(std::array::from_fn(|i| pair[i / 4].to_be_bytes()[i % 4]))
                },
                Submitter::Rsp.into(),
                None,
            )
        };
        for cut in 1..22 {
            let mut dp = Dpc {
                output: RdpOutput::Host,
                ..Dpc::default()
            };
            assert!(submit(&mut dp, cut * 8));
            assert!(dp.capture.commands.is_empty());
            assert_eq!(dp.partial, words[..cut as usize * 2]);

            let mut machine = Machine::new(VirtualAddress(0));
            machine.cpu.time = now;
            machine.dp = Some(dp);
            let saved = machine.snapshot_bytes();
            assert!(!submit(machine.dp.as_mut().unwrap(), end + 8));
            assert!(machine.snapshot_bytes() == saved);
            let restored = Snapshot::from_bytes(&saved, &machine).unwrap();
            let mut retry = machine.dp.take().unwrap();
            machine.restore_owned(restored);
            for dp in [&mut retry, machine.dp.as_mut().unwrap()] {
                assert!(submit(dp, end));
                assert!(dp.partial.is_empty());
                assert_eq!(dp.syncs.len(), 1);
                assert!(!dp.pipe_open);
                let commands = dp.take_capture().commands;
                assert_eq!(commands.len(), 4);
                assert_eq!(&commands[0], &words[..44]);
                assert_eq!(&commands[1], &words[44..84]);
                assert_eq!(&commands[2], &words[84..88]);
                assert_eq!(&commands[3], &words[88..]);
            }
        }
    }

    #[test]
    fn a_capture_is_saved_as_one_list_of_words_per_command() {
        let commands: Vec<RdpCommand> = [2, 4, 44, 2]
            .into_iter()
            .map(|words| (0..words).map(|word| words << 8 | word).collect())
            .collect();
        let capture = RdpCapture {
            commands: commands.iter().collect(),
            submission_boundaries: vec![1, 3],
            incomplete: false,
        };
        let bytes = postcard::to_allocvec(&capture).unwrap();
        let listed = (&commands, &capture.submission_boundaries, false);
        assert_eq!(bytes, postcard::to_allocvec(&listed).unwrap());
        let restored: RdpCapture = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(restored, capture);
        assert!(restored.commands.iter().eq(commands.iter().map(|c| &c[..])));
    }

    #[cfg(feature = "rdp-output-window")]
    #[test]
    fn a_split_triangle_joins_only_after_its_entire_transfer_qualifies() {
        use super::{DrawWindow, OutputStage, RdpDrawRegisters, RdpOutput, Submitter};
        use std::cell::Cell;

        const COLOR: [u32; 2] = [0x3f10_001f, 0x0800];
        // An image binding, a four-doubleword triangle, and a fill rectangle.
        let commands = [
            COLOR,
            [0x0800_0000, 0],
            [0; 2],
            [0; 2],
            [0; 2],
            [0x3600_0000, 0],
        ];
        let fetch = |address: u32, _: bool| {
            let words = commands.get(address as usize / 8)?;
            Some(std::array::from_fn(|i| words[i / 4].to_be_bytes()[i % 4]))
        };
        let mut dpc = Dpc {
            output: RdpOutput::Host,
            stage: OutputStage::Pending { tail_owed: false },
            ..Dpc::default()
        };
        let allow = Cell::new(false);
        let tested = Cell::new(0);
        let mut admit = |registers: RdpDrawRegisters, dirty: &std::ops::Range<usize>| {
            assert_eq!(registers.color_image, Some(COLOR));
            assert_eq!(dirty, &(0x4000..0x5000));
            tested.set(tested.get() + 1);
            allow.get()
        };
        let output = 0..0x1000;
        let mut window = DrawWindow {
            targets: std::slice::from_ref(&output),
            dirty: Some(0x4000..0x5000),
            admit_draw: &mut admit,
            joined: false,
        };
        let end = |dpc: &mut Dpc, window: &mut DrawWindow<'_>, address| {
            dpc.write_with_window(
                0x04,
                address,
                GuestTime::from_ticks(9),
                fetch,
                (Submitter::Rsp.into(), None),
                super::Completion::Window(window),
            )
        };

        assert!(end(&mut dpc, &mut window, 24));
        assert_eq!(dpc.partial, [0x0800_0000, 0, 0, 0]);
        assert_eq!(tested.get(), 0);
        assert!(!window.joined);
        let before = digest(&dpc);
        assert!(!end(&mut dpc, &mut window, 40));
        assert_eq!(tested.get(), 1);
        assert_eq!(digest(&dpc), before);
        assert_eq!(dpc.capture.commands.len(), 1);

        allow.set(true);
        assert!(!end(&mut dpc, &mut window, 48), "two draws prevent joining");
        assert_eq!(digest(&dpc), before);
        assert_eq!(dpc.capture.commands.len(), 1);
        assert!(end(&mut dpc, &mut window, 40));
        assert!(window.joined);
        assert!(dpc.partial.is_empty());
        assert_eq!(
            dpc.capture.commands[1].as_ref(),
            [0x0800_0000, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(dpc.stage, OutputStage::Pending { tail_owed: false });
    }

    fn digest(dpc: &Dpc) -> Vec<u8> {
        use sha2::Digest;
        let mut hash = sha2::Sha256::new();
        dpc.hash_state(&mut hash, GuestTime::from_ticks(0));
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

#[cfg(test)]
mod capture_capacity_witness {
    use super::*;

    /// The fast engine asks for an access's exact check only on the pages
    /// marked here, so none that sent or later output holds back may lack it.
    /// Later commands also keep what earlier ones hold back.
    #[test]
    fn the_marked_pages_hold_every_access_to_earlier_and_later_output() {
        for send in [false, true] {
            marked_pages_hold_every_access(send);
        }
    }

    fn marked_pages_hold_every_access(send: bool) {
        const IMAGES: [u32; 2] = [0x10_0000, 0x30_0000];
        const TEXTURE: u32 = 0x8000;
        let mut dp = Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        let deferral = Deferral {
            ram_bytes: 4 << 20,
            dma: [None; 6],
        };
        for image in IMAGES {
            let list = [
                0x3f10_000f_0000_0000 | u64::from(image),
                0x2d00_0000_0000_0010,
                0x2f30_0000_0000_0000,
                0x3605_0028_0000_0000,
                0x3d10_0000_0000_0000 | u64::from(image + TEXTURE),
                0x3300_0000_0000_0000,
            ];
            let fetch = |address: u32, _| Some(list[address as usize / 8].to_be_bytes());
            for (register, value) in [(0, 0), (4, 8 * list.len() as u32)] {
                let now = GuestTime::from_ticks(10);
                let source = Submitter::Rsp.into();
                assert!(dp.write(register, value, now, fetch, source, Some(&deferral)));
            }
            if send && image == IMAGES[0] {
                assert!(dp.send_deferred().is_some());
            }
        }
        let mut guarded = [(0, 0); 16];
        dp.guarded_pages(&mut guarded);
        for image in IMAGES {
            // Sent commands took the texels along.
            let loads = !send || image != IMAGES[0];
            for (at, drawn, held) in [(image, true, true), (image + TEXTURE, false, loads)] {
                let (at, page) = (at as usize, at as usize >> 12);
                let (load, store) = guarded[page / 64];
                for (access, pages, held) in
                    [(Access::Read, load, drawn), (Access::Write, store, held)]
                {
                    assert_eq!(dp.output_blocks(&(at..at + 4), access), held);
                    assert_eq!(pages >> (page % 64) & 1 != 0, held, "{at:#x} {access:?}");
                }
            }
        }
    }

    /// A guest that waited for the host to take commands goes on. Output that
    /// then can't be deferred waits for its publication like any other.
    #[test]
    fn a_wait_for_taken_commands_ends_with_them() {
        const IMAGE: u32 = 0x10_0000;
        let deferral = Deferral {
            ram_bytes: 4 << 20,
            dma: [None; 6],
        };
        let list = [
            0x3f10_000f_0000_0000 | u64::from(IMAGE),
            0x2d00_0000_0000_0010,
            0x2f30_0000_0000_0000,
            0x3605_0028_0000_0000,
            0x3d10_0000_0000_0000 | u64::from(IMAGE + 0x8000),
            0x3300_0000_0000_0000,
        ];
        let fetch = |address: u32, _| Some(list[address as usize / 8].to_be_bytes());
        let submit = |dp: &mut Dpc, deferral| {
            for (register, value) in [(0, 0), (4, 8 * list.len() as u32)] {
                let now = GuestTime::from_ticks(10);
                let source = Submitter::Rsp.into();
                assert!(dp.write(register, value, now, fetch, source, deferral));
            }
        };
        let mut dp = Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        submit(&mut dp, Some(&deferral));
        let texel = IMAGE as usize + 0x8000;
        assert!(dp.publish_before(&(texel..texel + 4), Access::Write));
        assert!(dp.send_deferred().is_some());
        assert!(!dp.publish_before(&(texel..texel + 4), Access::Write));
        // The host is done with them.
        dp.sent = None;
        dp.stage = OutputStage::Idle;
        submit(&mut dp, None);
        assert!(dp.output_pending());
        assert!(dp.send_deferred().is_none());
    }

    #[test]
    fn a_fetch_waits_for_output_over_any_part_of_its_list() {
        const IMAGE: u32 = 0x10_0000;
        let fill = [
            0x3f10_000f_0000_0000 | u64::from(IMAGE),
            0x2d00_0000_0000_0010,
            0x2f30_0000_0000_0000,
            0x3605_0028_0000_0000,
        ];
        let fetch =
            |at: u32, _| Some((fill.get(at as usize / 8).copied().unwrap_or(0)).to_be_bytes());
        let deferral = Deferral {
            ram_bytes: 4 << 20,
            dma: [None; 6],
        };
        let write = |dp: &mut Dpc, register, value| {
            let now = GuestTime::from_ticks(10);
            let source = Submitter::Rsp.into();
            dp.write(register, value, now, fetch, source, Some(&deferral))
        };
        let mut drawn = Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        assert!(write(&mut drawn, 0, 0) && write(&mut drawn, 4, 8 * fill.len() as u32));
        assert_eq!(drawn.stage, OutputStage::Deferred);
        let end = (IMAGE..)
            .step_by(8)
            .find(|&at| !drawn.output_blocks(&(at as usize..at as usize + 8), Access::Read));
        let end = end.unwrap();
        for (list, free) in [
            (IMAGE - 0x100..IMAGE, true),
            (IMAGE - 0x100..IMAGE + 8, false),
            (IMAGE..IMAGE + 8, false),
            (end - 8..end + 0x100, false),
            (end..end + 0x100, true),
        ] {
            let mut dp = drawn.clone();
            assert!(write(&mut dp, 0, list.start));
            assert_eq!(write(&mut dp, 4, list.end), free, "{list:x?}");
            assert_eq!(dp.take_publish_request(), !free, "{list:x?}");

            // The same list behind one that FREEZE holds.
            let mut dp = drawn.clone();
            assert!(write(&mut dp, 0xc, 1 << 3)); // SET_FREEZE
            for (register, value) in [(0, 0x1000), (4, 0x1010), (0, list.start), (4, list.end)] {
                assert!(write(&mut dp, register, value));
            }
            assert_eq!(write(&mut dp, 0xc, 1 << 2), free, "{list:x?}"); // CLR_FREEZE
            assert_eq!(dp.take_publish_request(), !free, "{list:x?}");
        }
    }

    #[test]
    fn a_list_comes_from_the_chip_that_answers_its_address() {
        use crate::{Machine, PhysicalAddress, VirtualAddress, rsp::DpcPort};
        const CHIP: usize = 1 << 21;
        for swapped in [false, true] {
            let mut machine = Machine::with_ram(VirtualAddress(0), Machine::BASE_RDRAM_BYTES);
            for (chip, color) in [(0, 0x1111_1111_u32), (1, 0x2222_2222)] {
                let words = [0x3700_0000_u32.to_be_bytes(), color.to_be_bytes()];
                machine.ram[chip * CHIP..][..8].copy_from_slice(words.as_flattened());
            }
            let ri = machine.ri.insert(Default::default());
            ri.enable_chip_routing();
            for (offset, value) in [(4, 0x40), (8, 0), (12, 0x14), (0, 0x0e)] {
                assert!(ri.write_word(PhysicalAddress(0x0470_0000 + offset), value));
            }
            let at = PhysicalAddress(0x03f8_0008);
            assert!(ri.write_broadcast_delay(at, 0x1808_2838, Some(16)));
            // Move chip 0 aside, enable both and give each its place.
            let [first, second] = if swapped {
                [0x0800_0000, 0]
            } else {
                [0, 0x0800_0000]
            };
            let enable = if swapped { 0x03f0_000c } else { 0x03f0_080c };
            for (address, value) in [
                (0x03f0_0004, 0x1000_0000),
                (0x03f0_100c, 0x4600_0000),
                (0x03f0_0004, second),
                (enable, 0x4600_0000),
                (0x03f0_1004, first),
            ] {
                assert!(ri.write_chip_word(PhysicalAddress(address), value));
            }
            let map = machine.rdram_map();
            assert_eq!(map.is_identity(machine.ram.len()), !swapped);
            machine.dp = Some(Dpc {
                output: RdpOutput::Host,
                ..Dpc::default()
            });
            machine.rsp = Some(Default::default());
            let (rsp, mut bus) = machine.rsp_with_dpc().unwrap();
            let dmem = rsp.local_memory();
            assert!(bus.write(0, 0, dmem, [None; 2]) && bus.write(4, 8, dmem, [None; 2]));
            let color = machine.dp.unwrap().state.register(0x37).unwrap()[1];
            assert_eq!(color, if swapped { 0x2222_2222 } else { 0x1111_1111 });
        }
    }

    #[test]
    fn two_independently_admissible_transfers_fit_the_publication_boundary() {
        // Both command lists reuse the same base. Their one texture load only
        // reads, so there is no feedback from the first into the second.
        let fetch = |address: u32, _: bool| {
            Some(
                match address {
                    0 => 0x3d10_001f_0070_0000u64,
                    8 => 0x3510_0200_0000_0000u64,
                    16 => 0x3400_0000_0000_0000u64,
                    _ => 0,
                }
                .to_be_bytes(),
            )
        };
        let deferral = Deferral {
            ram_bytes: 8 << 20,
            dma: [None; 6],
        };
        let new_dpc = || Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        let write = |dp: &mut Dpc, register, value, defer| {
            dp.write(
                register,
                value,
                GuestTime::from_ticks(10),
                fetch,
                Submitter::Rsp.into(),
                defer,
            )
        };
        let sizes = [3 << 20, 6 << 20];
        for size in sizes {
            let mut standalone = new_dpc();
            assert!(write(&mut standalone, 0, 0, None));
            assert!(write(&mut standalone, 4, size, None));
            assert!(standalone.output_pending());
            assert!(!standalone.take_capture().incomplete);
        }

        let mut joined = new_dpc();
        assert!(write(&mut joined, 0, 0, Some(&deferral)));
        assert!(write(&mut joined, 4, sizes[0], Some(&deferral)));
        assert_eq!(joined.stage, OutputStage::Deferred);
        assert!(write(&mut joined, 0, 0, Some(&deferral)));
        if !write(&mut joined, 4, sizes[1], Some(&deferral)) {
            assert!(
                joined.take_publish_request(),
                "the prior output must be requested"
            );
            assert!(!joined.take_capture().incomplete);
            joined.stage = OutputStage::Idle;
            joined.footprint = RdpFootprint::default();
            assert!(write(&mut joined, 4, sizes[1], Some(&deferral)));
        }
        assert!(
            !joined.take_capture().incomplete,
            "no accepted list loses commands"
        );
    }
}
