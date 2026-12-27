// SPDX-License-Identifier: GPL-3.0-or-later

//! Capture one code range while store tracking runs, then replay it on a
//! bare machine. Test whether the code it wrote follows from its producer
//! instructions, the cartridge image, its register inputs and a counted
//! set of other bytes.
//!
//! The capture splits execution inside the range into segments. A segment
//! starts when the stepped CPU is about to run an instruction in the range
//! and ends when it is about to run one outside. Each keeps the number of
//! instructions it retired in the range, the entry time, PC, integer
//! registers and HI/LO, and how it ended: a call (the link register holds
//! the address after the last delay slot), an exception (the next PC is an
//! exception vector) or a departure. Every byte that a load in the range
//! reads is one of four kinds:
//! - a logged image byte verified by the code record's origin shadow;
//! - a byte matching the latest PI copy past the image end;
//! - a byte written by a CPU store inside the range;
//! - otherwise an external byte, kept with its value and segment.
//!
//! Only the first load of each byte in a segment can supply an entry
//! input. A later load through a stale alias can fail to replay, but
//! cannot change an earlier load by replacing its entry input.
//!
//! The capture also logs each RDRAM range a PI ROM buffer wrote, with the
//! bytes it left past the image end (the PI bus values there, which the
//! image cannot supply). It keeps each SP memory word that a load in the
//! range reads, once per segment, with its value: the RSP and SP DMA also
//! write that memory, so these words are inputs like external bytes. It
//! marks a segment in which the range accesses an SP register, stores to SP
//! memory or fetches from it, which replay cannot check. A word the RSP
//! changes while a segment polls it replays with its first value, so it
//! shows as a mismatch. A load that waits for SP memory counts as retired
//! when its wait ends, as for the stepped CPU.
//!
//! Replay uses a machine with only RDRAM, COP0 and SP memory. KSEG0 starts
//! uncached but code can enable caching via Config. Replay seeds RDRAM
//! with the first recorded fill of each line overlapping the range on this
//! path. At each PC the first retired instruction takes precedence. It
//! may already have been cached or held when the path began. These code
//! inputs never count as stores.
//! Replay supplies PI ROM copies in the order observed relative to fills
//! and completed producer instructions. It takes bytes past the image
//! end from the capture. Before running a segment, it supplies any
//! remaining copies through entry, then the external bytes and SP words.
//! A first segment and one after a departure take every register from the
//! capture. After a call only caller-saved registers come from the capture,
//! and the callee-saved ones (`s0`-`s7`, `gp`, `sp`, `fp`) must already
//! match. After an exception every register except `k0` and `k1` must
//! match. A mismatch is counted and the captured value is used. The replay
//! then steps until the PC leaves the range or it has retired as many
//! instructions as the capture did. A call or departure must then leave at
//! the captured PC. The replay cannot take a captured exception, so it must
//! stop where the CPU stood when it was taken: the PC that EPC (ErrorEPC
//! for a cache error) saved, or the delay slot after a saved branch. For
//! an inner transfer in another's slot, that is the outer target. The
//! next segment then supplies the PC. Replay also compares the SHA-256 of
//! the ordered retired PCs and instructions in each segment (big-endian
//! u64, u32 pairs). This checks the actual producer even if a data input
//! changed its code without changing the exit PC or the output.
//!
//! The result compares each word of a recorded fetched line whose store PC
//! lies in the range with replay RDRAM after the same number of producer
//! instructions. Fills see only the PI copies preceding the fill, even
//! on the same tick. All four bytes must agree with the last replay CPU
//! stores. The last store touching any byte must also match the low 32
//! bits of the recorded PC and its position in the captured instruction
//! sequence. This distinguishes repeated visits to one PC. It does not
//! identify each contributing byte's writer. Placed lines, ROM copies
//! and external bytes revoke credit for the bytes they supply. Only
//! inputs applied before the check affect it.
//!
//! A restore ends the current segment. Check outstanding words on the
//! former path, then start with a fresh replay machine, even on a round
//! trip. Copies, data, reservations and store evidence do not carry over.
//! The first new segment supplies its register state. Like initial entry,
//! a range that needs other state from before the restore may fail to
//! replay. Restoring a different cartridge cancels capture because there
//! is only one image for all paths.
//!
//! The premises are that RDRAM indexes equal physical addresses and that
//! only the logged PI buffers and CPU stores rewrite the producer's bytes.
//! Other device writes may show up as mismatches. Exceptions that the
//! replay machine cannot raise, such as interrupts, only shorten its segments.
//!
//! An exception taken while EXL was already set saves no new PC, so its
//! exit can show as a mismatch.
//!
//! The range must be KSEG0 code. The replay machine has no FPU, TLB or
//! devices other than the local memory of a halted RSP, so code that needs
//! them stops early and counts as an exit mismatch. A marked SP segment
//! also counts as one. Enable the capture before the range first runs: a
//! later start misses its earlier stores and shows as mismatched words. The
//! replay is a diagnostic, never a source of guest state.

use crate::code_record::{CodeLine, CodeObserver, LIMIT, StoreSteps};
use crate::icache::LINE_BYTES;
use crate::{
    CartridgeImage, DelaySlot, ExecutionExit, GuestTime, Machine, PhysicalAddress, RunRequest,
    VirtualAddress,
};
use sha2::Digest;
use std::ops::Range;

// Hash only retired instructions. This is independent of the fill log:
// a held load and a retained invalidated word need not fetch again.
#[derive(Default, Clone)]
pub(crate) struct Instructions(sha2::Sha256);

impl Instructions {
    pub(crate) fn record(&mut self, pc: u64, word: u32) {
        self.0.update(pc.to_be_bytes());
        self.0.update(word.to_be_bytes());
    }

    pub(crate) fn finish(self) -> [u8; 32] {
        self.0.finalize().into()
    }
}

/// Low 32 bits of the R4300 TLB refill, XTLB refill, cache error and
/// general exception vectors, with BEV clear and then set.
const VECTORS: [u32; 8] = [
    0x8000_0000,
    0x8000_0080,
    0xa000_0100,
    0x8000_0180,
    0xbfc0_0200,
    0xbfc0_0280,
    0xbfc0_0300,
    0xbfc0_0380,
];

/// The DMEM and IMEM offset bits of a CPU SP memory address; the CPU
/// aperture mirrors both banks above them.
const SP_LOCAL_MASK: u32 = 0x1ffc;
const SP_LOCAL_BASE: u32 = 0x0400_0000;

/// Callee-saved registers in the o32 convention that N64 code uses.
const CALLEE_SAVED: [usize; 11] = [16, 17, 18, 19, 20, 21, 22, 23, 28, 29, 30];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Exit {
    Open,
    Restored,
    Call,
    Exception,
    Departure,
}

struct Segment {
    at: GuestTime,
    pc: u64,
    delay_slot: Option<DelaySlot>,
    gpr: [u64; 32],
    hi: u64,
    lo: u64,
    exit: Exit,
    to: u32,
    /// For an exception exit, where the CPU stood when it was taken.
    resume: u32,
    steps: u64,
    /// Whether the range accessed an SP register or stored to SP memory.
    sp_device: bool,
    instructions: Option<[u8; 32]>,
}

/// Outside a segment the guest clock orders input against entry. Inside,
/// replay may take a different number of ticks to reach the same store.
#[derive(Clone, Copy)]
enum CopyAt {
    Between(GuestTime),
    During { segment: usize, steps: u64 },
}

/// A PI ROM buffer the capture saw.
struct RomCopy {
    at: CopyAt,
    /// Retained fills preceding this buffer, including drained records.
    /// A copy and a fill can share a tick.
    after_fills: u64,
    ram: Range<usize>,
    /// First cartridge address.
    cartridge: u32,
    /// The bytes the copy left past the end of the image, which the image
    /// cannot supply.
    past: Box<[u8]>,
}

// Guest ticks can repeat across a restore. Split the ordered lists
// at the same observation boundary, before adopting the new RAM size.
#[derive(Clone, Copy, Default)]
struct Boundary {
    segments: usize,
    copies: usize,
    lines: usize,
    code: usize,
    ram: usize,
}

/// What can supply a byte in replay RAM. A cached load can differ
/// from the last PI transfer. A previous segment's external input
/// can also have displaced the transfer in replay RAM.
#[derive(Clone, Copy)]
enum Input {
    External,
    Producer,
    Image,
    PiTail(u8),
}

pub(crate) struct Capture {
    restores: Vec<Boundary>,
    /// Boundaries before the last record drain have no remaining lines.
    drained: usize,
    /// Entries already recorded before the capture began.
    first_line: usize,
    /// Fill ordinals span drains. Earlier PI copies can still supply
    /// segment inputs even when only later fills remain to check.
    next_fill: u64,
    first_undrained: u64,
    /// Retained fills after segment entry, in record order. Each keeps
    /// the segment index and the number of instructions already retired
    /// there. Replay and capture can take different numbers of ticks.
    fills: Vec<(usize, u64)>,
    /// Last producer store by physical word on this path.
    stores: StoreSteps,
    /// One position per checked word, in retained line and word order.
    /// Zero means the recorded writer predates this capture.
    writer_steps: Vec<u64>,
    /// First instruction retired at each KSEG0 PC per path.
    code: Vec<(PhysicalAddress, u32)>,
    placed: std::collections::HashSet<u32>,
    active: Option<Instructions>,
    range: Range<u32>,
    segments: Vec<Segment>,
    /// External bytes: segment index, RAM index and value, once per
    /// segment and address.
    external: Vec<(usize, usize, u8)>,
    /// Last segment to read each group of 64 RAM bytes, and the bytes
    /// it read. Include PI inputs without a map entry for every byte.
    reads: std::collections::HashMap<usize, (usize, u64)>,
    copies: Vec<RomCopy>,
    /// First possible PI completion in the current CPU step.
    copies_before_step: usize,
    /// SP memory words that loads in the range read: segment index, offset
    /// in the SP local memory and value, once per segment and offset.
    sp_words: Vec<(usize, u16, u32)>,
    /// The segment that last read each SP memory offset.
    sp_seen: std::collections::HashMap<u16, usize>,
    /// The last CPU store in the range can supply a byte even when
    /// PI has since changed the backing RAM under a dirty cache line.
    inputs: Vec<Input>,
    last_pc: u32,
    /// An inner transfer's slot word at an outer transfer's target, until
    /// it retires. EPC and BD can't name it.
    displaced: Option<u32>,
    /// Inside the range while the segment list is full.
    skipping: bool,
    dropped: u64,
}

impl Capture {
    pub(crate) fn new(range: Range<u32>, ram: usize) -> Self {
        Self {
            range,
            restores: Vec::new(),
            drained: 0,
            code: Vec::new(),
            placed: Default::default(),
            active: None,
            first_line: 0,
            next_fill: 0,
            first_undrained: 0,
            fills: Vec::new(),
            stores: StoreSteps::new(ram, 0),
            writer_steps: Vec::new(),
            segments: Vec::new(),
            external: Vec::new(),
            reads: std::collections::HashMap::new(),
            copies: Vec::new(),
            copies_before_step: 0,
            sp_words: Vec::new(),
            sp_seen: std::collections::HashMap::new(),
            inputs: vec![Input::External; ram],
            last_pc: 0,
            displaced: None,
            skipping: false,
            dropped: 0,
        }
    }

    fn inside(&self, pc: u64) -> bool {
        self.range.contains(&(pc as u32))
    }

    fn open(&self) -> bool {
        self.segments.last().is_some_and(|s| s.exit == Exit::Open)
    }

    /// The stepped CPU is about to run the instruction at `pc`.
    pub(crate) fn before_step(&mut self, machine_at: GuestTime, cpu: StepState) {
        self.copies_before_step = self.copies.len();
        let inside = self.inside(cpu.pc);
        if !inside {
            self.skipping = false;
        }
        if inside && !self.open() && !self.skipping {
            if self.segments.len() == LIMIT {
                self.dropped += 1;
                self.skipping = true;
            } else {
                self.segments.push(Segment {
                    at: machine_at,
                    pc: cpu.pc,
                    delay_slot: cpu.delay_slot,
                    gpr: *cpu.gpr,
                    hi: cpu.hi,
                    lo: cpu.lo,
                    exit: Exit::Open,
                    to: 0,
                    resume: 0,
                    steps: 0,
                    sp_device: false,
                    instructions: None,
                });
            }
        } else if !inside && self.open() {
            let to = cpu.pc as u32;
            let exit = if VECTORS.contains(&to) {
                Exit::Exception
            } else if cpu.gpr[31] as u32 == self.last_pc.wrapping_add(4) {
                Exit::Call
            } else {
                Exit::Departure
            };
            let segment = self.segments.last_mut().expect("open segment");
            (segment.exit, segment.to) = (exit, to);
            segment.instructions = self.active.take().map(Instructions::finish);
            if exit == Exit::Exception {
                segment.resume = self.displaced.unwrap_or(cpu.exception_pc as u32);
            }
        }
        self.displaced = None;
        if inside {
            self.last_pc = cpu.pc as u32;
            self.displaced = cpu
                .delay_slot
                .is_some_and(|slot| slot.branch_pc.0.wrapping_add(4) != cpu.pc)
                .then_some(cpu.pc as u32);
        }
    }

    /// The stepped CPU retired the instruction at `pc`.
    pub(crate) fn retired(&mut self, pc: u64, instruction: u32) {
        self.displaced = None;
        if self.inside(pc)
            && let Some(segment) = self.segments.last_mut().filter(|s| s.exit == Exit::Open)
        {
            segment.steps += 1;
            self.stores.completed += 1;
            // The CPU executes its store, advances devices, then reports
            // retirement. A PI completion on that tick follows the store.
            // Copies during stalls before this step stay where they were.
            for copy in &mut self.copies[self.copies_before_step..] {
                if let CopyAt::During { steps, .. } = &mut copy.at {
                    *steps = segment.steps;
                }
            }
            self.active.get_or_insert_default().record(pc, instruction);
            let address = VirtualAddress(pc);
            if address.is_kseg0()
                && let Some(physical) = address.direct_physical(true)
            {
                if self.code.len() == LIMIT {
                    self.dropped += u64::from(!self.placed.contains(&physical.0));
                } else if self.placed.insert(physical.0) {
                    self.code.push((physical, instruction));
                }
            }
        }
    }

    pub(crate) fn stored(
        &mut self,
        pc: u64,
        physical: PhysicalAddress,
        len: usize,
        ram: Option<Range<usize>>,
    ) {
        let input = if self.inside(pc) {
            self.stores.stored(physical.0 as usize, len);
            Input::Producer
        } else {
            Input::External
        };
        let Some(ram) = ram else { return };
        let end = ram.end.min(self.inputs.len());
        self.inputs[ram.start.min(end)..end].fill(input);
    }

    /// Observations on the entry tick precede the first step.
    fn segment_progress(&self, at: GuestTime) -> Option<(usize, u64)> {
        let segment = self.segments.last()?;
        (segment.exit == Exit::Open && segment.at < at)
            .then(|| (self.segments.len() - 1, segment.steps))
    }

    pub(crate) fn copied_from_rom(
        &mut self,
        at: GuestTime,
        ram: Range<usize>,
        cartridge: u32,
        written: &[u8],
        image: &CartridgeImage,
    ) {
        if self.copies.len() == LIMIT {
            self.dropped += 1;
        } else {
            let within = in_image(image, cartridge, written.len());
            // Giving a logged tail to the segment at entry would change
            // earlier loads. A new image byte replaces any older tail.
            for (i, input) in self.inputs[ram.clone()].iter_mut().enumerate() {
                if !matches!(input, Input::Producer) {
                    *input = if i < within {
                        Input::Image
                    } else {
                        Input::PiTail(written[i])
                    };
                }
            }
            self.copies.push(RomCopy {
                at: match self.segment_progress(at) {
                    Some((segment, steps)) => CopyAt::During { segment, steps },
                    None => CopyAt::Between(at),
                },
                after_fills: self.next_fill,
                ram,
                cartridge,
                past: written[within..].into(),
            });
        }
    }

    /// Bytes a load at `pc` received from RAM `ram`; `from_rom` says which
    /// of them the origin shadow verified.
    pub(crate) fn read(&mut self, pc: u64, ram: Range<usize>, bytes: &[u8], from_rom: &[bool]) {
        if !self.inside(pc) || !self.open() {
            return;
        }
        let segment = self.segments.len() - 1;
        for ((index, &byte), &rom) in ram.zip(bytes).zip(from_rom) {
            let (last, seen) = self.reads.entry(index / 64).or_default();
            if *last != segment {
                *last = segment;
                *seen = 0;
            }
            let bit = 1 << (index % 64);
            if *seen & bit != 0 {
                continue;
            }
            *seen |= bit;
            match self.inputs.get(index) {
                Some(Input::Producer) => continue,
                Some(Input::Image) if rom => continue,
                Some(Input::PiTail(value)) if *value == byte => continue,
                _ => {}
            }
            // The entry input displaces any previous PI byte in replay
            // RAM, even if a later load sees that byte again.
            if let Some(input) = self.inputs.get_mut(index) {
                *input = Input::External;
            }
            if self.external.len() == LIMIT {
                self.dropped += 1;
            } else {
                self.external.push((segment, index, byte));
            }
        }
    }

    /// A word load at `pc` read `word` from SP memory at `physical`.
    pub(crate) fn read_sp(&mut self, pc: u64, physical: PhysicalAddress, word: u32) {
        if !self.inside(pc) || !self.open() {
            return;
        }
        let segment = self.segments.len() - 1;
        let offset = (physical.0 & SP_LOCAL_MASK) as u16;
        if self.sp_seen.insert(offset, segment) == Some(segment) {
            return;
        }
        if self.sp_words.len() == LIMIT {
            self.dropped += 1;
        } else {
            self.sp_words.push((segment, offset, word));
        }
    }

    /// The CPU at `pc` accessed an SP register or stored to SP memory.
    pub(crate) fn used_sp_device(&mut self, pc: u64) {
        if self.inside(pc)
            && let Some(segment) = self.segments.last_mut().filter(|s| s.exit == Exit::Open)
        {
            segment.sp_device = true;
        }
    }

    fn boundary(&self, ram: usize, lines: usize) -> Boundary {
        Boundary {
            segments: self.segments.len(),
            copies: self.copies.len(),
            lines,
            code: self.code.len(),
            ram,
        }
    }

    /// Called once per new CodeLine, hence bounded by the same limit.
    pub(crate) fn filled(&mut self, line: &CodeLine) {
        self.next_fill += 1;
        if let Some(progress) = self.segment_progress(line.at) {
            self.fills.push(progress);
        }
        for (word, _) in producer_words(line, &self.range) {
            let address = line.physical.0 as usize + 4 * word;
            self.writer_steps.push(self.stores.at(address));
        }
    }

    pub(crate) fn record_drained(&mut self, dropped: u64) {
        // Earlier segments still depend on these inputs.
        self.dropped += dropped;
        self.drained = self.restores.len();
        self.first_line = 0;
        self.first_undrained = self.next_fill;
        self.fills.clear();
        self.writer_steps.clear();
    }

    /// The former segment has no further steps, even if execution
    /// resumes inside the range. Keep its checks on the former path.
    pub(crate) fn rebase(&mut self, ram: usize, lines: usize) {
        if self.restores.len() == LIMIT {
            self.dropped += 1;
        } else {
            self.restores.push(self.boundary(self.inputs.len(), lines));
        }
        if let Some(open) = self.segments.last_mut().filter(|s| s.exit == Exit::Open) {
            open.exit = Exit::Restored;
            open.instructions = self.active.take().map(Instructions::finish);
        }
        self.placed.clear();
        // Keep the position in the full capture and pending comparisons,
        // but no store on the discarded path can explain a future fill.
        self.stores = StoreSteps::new(ram, self.stores.completed);
        self.inputs = vec![Input::External; ram];
    }

    /// Each logged ROM copy: RAM range, first cartridge address and the
    /// bytes kept past the image end.
    #[cfg(test)]
    pub(crate) fn copies(&self) -> Vec<(Range<usize>, u32, &[u8])> {
        let copies = self.copies.iter();
        copies
            .map(|copy| (copy.ram.clone(), copy.cartridge, &*copy.past))
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn steps(&self) -> Vec<u64> {
        self.segments.iter().map(|segment| segment.steps).collect()
    }
}

/// CPU state seen before a stepped instruction.
pub(crate) struct StepState<'a> {
    pub(crate) pc: u64,
    pub(crate) delay_slot: Option<DelaySlot>,
    pub(crate) gpr: &'a [u64; 32],
    pub(crate) hi: u64,
    pub(crate) lo: u64,
    /// The PC an exception taken now would resume from (see
    /// [`crate::cop0::Cop0::exception_pc`]); read only on an exception exit.
    pub(crate) exception_pc: u64,
}

/// The outcome of replaying a captured code range (see the module notes).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CodeReplay {
    /// Segments captured and replayed.
    pub segments: u64,
    /// Instructions the capture saw retire inside the range.
    pub captured_steps: u64,
    /// Instructions the replay retired.
    pub replayed_steps: u64,
    /// External bytes the replay was given, counted once per segment.
    /// Bytes supplied by logged PI copies are counted separately.
    pub external_bytes: u64,
    /// Distinct RAM bytes among them.
    pub external_addresses: u64,
    /// ROM bytes the replay copied from the image.
    pub rom_bytes: u64,
    /// Bytes of ROM copies past the end of the image, which the replay was
    /// given as the capture saw them.
    pub past_image_bytes: u64,
    /// SP memory words the replay was given, counted once per segment.
    pub sp_words: u64,
    /// Register values that differed where the replay expected its own.
    pub register_mismatches: u64,
    /// Caller-saved register values taken from the capture after a call
    /// that differed from the replay's own, such as return values.
    pub call_register_inputs: u64,
    /// Segments that ended in an exception, whose replay must stop where
    /// the CPU took it.
    pub exception_exits: u64,
    /// Segments whose replay left the range at another PC, retired fewer
    /// instructions than the capture, stopped on an exit it cannot take or
    /// stopped somewhere other than where a captured exception was taken.
    /// A different sequence of retired PCs or instructions, a captured SP
    /// register access or a captured SP memory store also counts here.
    /// Each segment contributes at most one mismatch.
    pub exit_mismatches: u64,
    /// Fetched words attributed to a store inside the range.
    pub words_checked: u64,
    /// Checked words matching the last writer PC and producer instruction
    /// position, stored bytes and replay RAM.
    /// Replay continues past a mismatch with captured registers, so this is
    /// evidence only when both mismatch counts are 0 and `replayed_steps`
    /// equals `captured_steps`.
    pub words_matched: u64,
    /// Capture or record entries lost to a limit, including on earlier
    /// record drains during capture. Any loss prevents replay.
    pub dropped: u64,
    /// Each recorded line version with words attributed to the range, in
    /// record order.
    pub lines: Vec<ReplayedLine>,
}

/// A recorded code line version (see [`crate::CodeLine`]) with words
/// attributed to a store inside the replayed range.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReplayedLine {
    /// Guest time of the first fill with these bytes.
    pub at: GuestTime,
    /// The line's first physical byte.
    pub physical: PhysicalAddress,
    /// The line as filled.
    pub bytes: [u8; LINE_BYTES],
    /// Words of the line attributed to the range, which the replay checked.
    pub words_checked: u8,
    /// Checked words the replay reproduced (see
    /// [`CodeReplay::words_matched`]).
    pub words_matched: u8,
}

impl Machine {
    /// Capture execution in `range` of low 32-bit PCs for
    /// [`Self::replay_code_capture`]. Enables store tracking (see
    /// [`Self::enable_code_store_record`]).
    ///
    /// Each segment keeps the pending branch, if any, at its entry PC.
    /// The range can begin with the delay slot of a branch outside it.
    /// A new capture replaces any previous capture and skips fills
    /// before it started. It leaves the code record intact.
    pub fn enable_code_capture(&mut self, range: Range<u32>) {
        self.enable_code_store_record();
        let ram = self.ram.len();
        let observer = self.code_observer.as_mut().expect("enabled");
        let mut capture = Capture::new(range, ram);
        capture.first_line = observer.record.lines.len();
        observer.capture = Some(Box::new(capture));
    }

    /// Replay the capture so far (see the module notes). Only undrained
    /// fills are checked. This does not drain the record. Returns `None`
    /// without a capture or a cartridge. Restoring a different cartridge
    /// cancels capture even if the original is later restored.
    pub fn replay_code_capture(&self) -> Option<CodeReplay> {
        let observer = self.code_observer.as_ref()?;
        let capture = observer.capture.as_deref()?;
        let image = self.cartridge.as_deref()?;
        Some(replay(
            capture,
            &observer.record.lines,
            observer.record.dropped,
            image,
            self.ram.len(),
        ))
    }
}

fn replay(
    capture: &Capture,
    lines: &[CodeLine],
    dropped_lines: u64,
    image: &CartridgeImage,
    ram: usize,
) -> CodeReplay {
    let mut report = CodeReplay {
        segments: capture.segments.len() as u64,
        captured_steps: capture.segments.iter().map(|s| s.steps).sum(),
        dropped: capture.dropped + dropped_lines,
        ..CodeReplay::default()
    };
    if report.dropped != 0 {
        return report;
    }
    let range = &capture.range;
    let mut external = capture.external.iter().peekable();
    let mut fills = capture.fills.iter().peekable();
    let mut sp_words = capture.sp_words.iter().peekable();
    let mut addresses = std::collections::HashSet::new();
    let mut completed = 0;
    let last = capture.boundary(ram, lines.len());
    let mut start = Boundary {
        lines: capture.first_line,
        ..Boundary::default()
    };
    for (i, mut end) in capture.restores.iter().copied().chain([last]).enumerate() {
        if i < capture.drained {
            end.lines = 0;
        }
        let mut copies = capture.copies[start.copies..end.copies].iter().peekable();
        let records = &lines[start.lines..end.lines];
        // Count only fills since capture began, including earlier paths.
        let first = capture.first_undrained + (start.lines - capture.first_line) as u64;
        let mut fetched = (first..).zip(records).peekable();
        let code = &capture.code[start.code..end.code];
        let mut previous = Exit::Departure;
        let mut guest = None;
        for index in start.segments..end.segments {
            let segment = &capture.segments[index];
            let machine =
                guest.get_or_insert_with(|| replay_machine(end.ram, range, code, records));
            while let Some((ordinal, line)) = fetched.next_if(|(_, line)| line.at <= segment.at) {
                while let Some(copy) = copies.next_if(|copy| copy.after_fills <= ordinal) {
                    copy.supply(machine, image, &mut report);
                }
                check_line(Some(machine), line, capture, &mut report);
            }
            while let Some(copy) =
                copies.next_if(|copy| matches!(copy.at, CopyAt::Between(at) if at <= segment.at))
            {
                copy.supply(machine, image, &mut report);
            }
            while let Some(&(_, ram, byte)) = external.next_if(|(segment, ..)| *segment == index) {
                supply(machine, ram, &[byte]);
                report.external_bytes += 1;
                addresses.insert(ram);
            }
            while let Some(&(_, offset, word)) = sp_words.next_if(|(segment, ..)| *segment == index)
            {
                let address = PhysicalAddress(SP_LOCAL_BASE | u32::from(offset));
                let rsp = machine.rsp.as_mut().expect("replay RSP");
                assert!(rsp.write_local_word(address, word), "SP local word");
                report.sp_words += 1;
            }
            let instructions = if segment.exit == Exit::Open {
                capture.active.clone().map(Instructions::finish)
            } else {
                segment.instructions
            };
            // Merge the segment's two ordered streams. The fill ordinal
            // breaks ties between copies and fills at the same step.
            let during = std::iter::from_fn(|| {
                if let Some(&copy) = copies.peek()
                    && let CopyAt::During { segment, steps } = copy.at
                    && segment == index
                    && fetched
                        .peek()
                        .is_none_or(|(ordinal, _)| copy.after_fills <= *ordinal)
                {
                    copies.next();
                    return Some((steps, ReplayEvent::Copy(copy, image)));
                }
                let &(_, steps) = fills.next_if(|(owner, _)| *owner == index)?;
                Some((
                    steps,
                    ReplayEvent::Fill(fetched.next().expect("recorded fill").1),
                ))
            });
            // A short replay must not shift the positions of stores in
            // later segments. Anchor each to the captured prefix instead.
            machine
                .code_observer
                .as_mut()
                .expect("replay observer")
                .begin_replay_segment(completed);
            completed += segment.steps;
            replay_segment(
                machine,
                capture,
                segment,
                previous,
                instructions,
                during,
                &mut report,
            );
            previous = segment.exit;
        }
        for (ordinal, line) in fetched {
            if let Some(machine) = guest.as_mut() {
                while let Some(copy) = copies.next_if(|copy| copy.after_fills <= ordinal) {
                    copy.supply(machine, image, &mut report);
                }
            }
            check_line(guest.as_ref(), line, capture, &mut report);
        }
        start = end;
    }
    debug_assert_eq!(report.words_checked as usize, capture.writer_steps.len());
    report.external_addresses = addresses.len() as u64;
    report
}

fn producer_line(range: &Range<u32>, line: PhysicalAddress) -> bool {
    let start = line.0 | 0x8000_0000;
    start < range.end && start + LINE_BYTES as u32 > range.start
}

fn replay_machine(
    ram: usize,
    range: &Range<u32>,
    code: &[(PhysicalAddress, u32)],
    lines: &[CodeLine],
) -> Machine {
    let mut machine = Machine::with_ram(VirtualAddress(0), ram);
    machine.cop0 = Some(crate::cop0::Cop0::default());
    // Only the local memory is used: the RSP stays halted.
    machine.rsp = Some(crate::rsp::Rsp::default());
    machine.code_observer = Some(Box::new(CodeObserver::for_replay(ram)));
    let mut placed = std::collections::HashSet::new();
    for line in lines {
        if producer_line(range, line.physical) && placed.insert(line.physical.0) {
            supply(&mut machine, line.physical.0 as usize, &line.bytes);
        }
    }
    // A code line can have been fetched before capture, repeat an
    // earlier version, or get refilled after a retained word retires.
    // The first retired instruction at each PC takes precedence.
    for &(physical, instruction) in code {
        supply(
            &mut machine,
            physical.0 as usize,
            &instruction.to_be_bytes(),
        );
    }
    machine
}

enum ReplayEvent<'a> {
    Fill(&'a CodeLine),
    Copy(&'a RomCopy, &'a CartridgeImage),
}

fn replay_segment<'a>(
    machine: &mut Machine,
    capture: &Capture,
    segment: &Segment,
    previous: Exit,
    instructions: Option<[u8; 32]>,
    events: impl Iterator<Item = (u64, ReplayEvent<'a>)>,
    report: &mut CodeReplay,
) {
    for register in 1..32 {
        let own = match previous {
            Exit::Call => CALLEE_SAVED.contains(&register),
            // Handlers may clobber k0 and k1.
            Exit::Exception => register != 26 && register != 27,
            Exit::Open | Exit::Restored | Exit::Departure => false,
        };
        if machine.cpu.gpr[register] != segment.gpr[register] {
            if own {
                report.register_mismatches += 1;
            } else if previous == Exit::Call {
                report.call_register_inputs += 1;
            }
        }
        machine.cpu.gpr[register] = segment.gpr[register];
    }
    if previous == Exit::Exception
        && (machine.hi_lo.hi, machine.hi_lo.lo) != (segment.hi, segment.lo)
    {
        report.register_mismatches += 1;
    }
    (machine.hi_lo.hi, machine.hi_lo.lo) = (segment.hi, segment.lo);
    machine.cpu.pc = VirtualAddress(segment.pc);
    machine.cpu.delay_slot = segment.delay_slot;
    let before = report.replayed_steps;
    let mut events = events.peekable();
    let exited = run_segment(machine, capture, segment.steps, &mut events, report);
    // A short replay still owes a result for every retained fill. Supply
    // inputs needed by later segments but never credit the partial machine.
    for (_, event) in events {
        match event {
            ReplayEvent::Fill(line) => check_line(None, line, capture, report),
            ReplayEvent::Copy(copy, image) => copy.supply(machine, image, report),
        }
    }
    let short = report.replayed_steps - before < segment.steps;
    // The replay cannot take the captured exception, so it stops after
    // the same retirements where the CPU took it, and the next segment
    // supplies the PC.
    let expected = match segment.exit {
        Exit::Call | Exit::Departure => Some(segment.to),
        Exit::Exception => {
            report.exception_exits += 1;
            Some(segment.resume)
        }
        Exit::Open | Exit::Restored => exited,
    };
    let actual = machine
        .code_observer
        .as_mut()
        .expect("replay observer")
        .replayed_instructions();
    if short
        || exited.is_none()
        || exited != expected
        || segment.sp_device
        || instructions.is_some_and(|wanted| actual != wanted)
    {
        report.exit_mismatches += 1;
    }
}

impl RomCopy {
    fn supply(&self, machine: &mut Machine, image: &CartridgeImage, report: &mut CodeReplay) {
        let within = in_image(image, self.cartridge, self.ram.len());
        if let Some(bytes) = image.read_bytes(PhysicalAddress(self.cartridge), within) {
            supply(machine, self.ram.start, bytes);
            report.rom_bytes += bytes.len() as u64;
        }
        supply(machine, self.ram.start + within, &self.past);
        report.past_image_bytes += self.past.len() as u64;
    }
}

/// How many of `length` bytes from `cartridge` onward the image holds.
fn in_image(image: &CartridgeImage, cartridge: u32, length: usize) -> usize {
    cartridge
        .checked_sub(crate::cartridge::CARTRIDGE_ROM_BASE)
        .map_or(0, |start| {
            image
                .bytes()
                .len()
                .saturating_sub(start as usize)
                .min(length)
        })
}

/// Retire up to `steps` instructions while the PC stays in `range`. Returns
/// the low 32 bits of the PC after them, or `None` if an instruction could
/// not complete.
fn run_segment<'a>(
    machine: &mut Machine,
    capture: &Capture,
    steps: u64,
    events: &mut std::iter::Peekable<impl Iterator<Item = (u64, ReplayEvent<'a>)>>,
    report: &mut CodeReplay,
) -> Option<u32> {
    for step in 0..=steps {
        while let Some((_, event)) = events.next_if(|(after, _)| *after == step) {
            match event {
                ReplayEvent::Fill(line) => check_line(Some(machine), line, capture, report),
                ReplayEvent::Copy(copy, image) => copy.supply(machine, image, report),
            }
        }
        if step == steps || !capture.inside(machine.cpu.pc.0) {
            break;
        }
        let run = machine.run(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        report.replayed_steps += run.retired;
        if run.exit != ExecutionExit::BudgetExhausted {
            return None;
        }
    }
    Some(machine.cpu.pc.0 as u32)
}

fn supply(machine: &mut Machine, start: usize, bytes: &[u8]) {
    let end = (start + bytes.len()).min(machine.ram.len());
    if start < end {
        machine.ram[start..end].copy_from_slice(&bytes[..end - start]);
        machine
            .code_observer
            .as_mut()
            .expect("replay observer")
            .supplied(start..end);
    }
}

fn producer_words(line: &CodeLine, range: &Range<u32>) -> impl Iterator<Item = (usize, u32)> {
    line.stores
        .iter()
        .enumerate()
        .filter_map(move |(word, pc)| pc.filter(|pc| range.contains(pc)).map(|pc| (word, pc)))
}

/// Lines are already in record order, with nondecreasing ticks between
/// restores. Count each fetched word only on the path that produced it.
fn check_line(
    machine: Option<&Machine>,
    line: &CodeLine,
    capture: &Capture,
    report: &mut CodeReplay,
) {
    let mut checked = 0;
    let mut matched = 0;
    for (word, pc) in producer_words(line, &capture.range) {
        let step = capture.writer_steps[report.words_checked as usize];
        report.words_checked += 1;
        checked += 1;
        let address = line.physical.0 as usize + 4 * word;
        let bytes = line.bytes.as_chunks::<4>().0[word];
        if let Some(machine) = machine
            && step != 0
            && machine
                .code_observer
                .as_ref()
                .expect("replay observer")
                .replay_writer(address, bytes)
                == Some((pc, step))
            && machine.ram.get(address..address + 4) == Some(&bytes[..])
        {
            matched += 1;
        }
    }
    if checked > 0 {
        report.words_matched += u64::from(matched);
        report.lines.push(ReplayedLine {
            at: line.at,
            physical: line.physical,
            bytes: line.bytes,
            words_checked: checked,
            words_matched: matched,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODE: u32 = 0x8000_1000;

    fn image(byte: u8) -> CartridgeImage {
        let mut bytes = vec![0; 0x1000];
        bytes[..4].copy_from_slice(&CartridgeImage::Z64_SIGNATURE);
        bytes[0x800..0x804].fill(byte);
        CartridgeImage::from_bytes(bytes).unwrap()
    }

    /// `lw t2, 0(t1); sw t2, 0(s1)` over a ROM word that the PI copied to
    /// RAM 0x2000 before the segment, writing RAM 0x3000.
    fn capture() -> (Capture, Vec<CodeLine>) {
        let mut capture = Capture::new(CODE..CODE + 8, 0x4000);
        capture.copies.push(RomCopy {
            at: CopyAt::Between(GuestTime::from_ticks(1)),
            after_fills: 0,
            ram: 0x2000..0x2004,
            cartridge: 0x1000_0800,
            past: [].into(),
        });
        let mut gpr = [0; 32];
        gpr[9] = 0xffff_ffff_8000_2000; // t1
        gpr[17] = 0xffff_ffff_8000_3000; // s1
        capture.segments.push(Segment {
            at: GuestTime::from_ticks(2),
            pc: 0xffff_ffff_8000_1000,
            delay_slot: None,
            gpr,
            hi: 0,
            lo: 0,
            exit: Exit::Departure,
            to: CODE + 8,
            resume: 0,
            steps: 2,
            sp_device: false,
            instructions: None,
        });
        let mut code = [0; LINE_BYTES];
        code[..8].copy_from_slice(&[0x8d, 0x2a, 0, 0, 0xae, 0x2a, 0, 0]);
        let mut produced = [0; LINE_BYTES];
        produced[..4].fill(0x5a);
        let mut stores = [None; 8];
        stores[0] = Some(CODE + 4);
        capture.writer_steps.push(2);
        let lines = vec![
            CodeLine {
                at: GuestTime::from_ticks(2),
                physical: PhysicalAddress(0x1000),
                bytes: code,
                stores: [None; 8],
                rom: [None; 8],
            },
            CodeLine {
                at: GuestTime::from_ticks(9),
                physical: PhysicalAddress(0x3000),
                bytes: produced,
                stores,
                rom: [None; 8],
            },
        ];
        (capture, lines)
    }

    #[test]
    fn replay_rebuilds_output_from_the_image_and_notices_another_image() {
        let (capture, lines) = capture();
        let matched = replay(&capture, &lines, 0, &image(0x5a), 0x4000);
        assert_eq!(
            (
                matched.replayed_steps,
                matched.rom_bytes,
                matched.exit_mismatches
            ),
            (2, 4, 0)
        );
        assert_eq!((matched.words_checked, matched.words_matched), (1, 1));
        let line = matched.lines.as_slice();
        assert_eq!(line.len(), 1);
        assert_eq!(
            (line[0].physical, line[0].at),
            (lines[1].physical, lines[1].at)
        );
        assert_eq!((line[0].words_checked, line[0].words_matched), (1, 1));
        // The same capture over other cartridge bytes builds other code.
        let other = replay(&capture, &lines, 0, &image(0xa5), 0x4000);
        assert_eq!((other.words_checked, other.words_matched), (1, 0));
    }

    // Execute through a cached alias after writing through t0 (KSEG1).
    fn writer(code: &[u32]) -> Machine {
        let mut m = Machine::with_ram(VirtualAddress(0xffff_ffff_8000_1000), 0x4000);
        let mut cop0 = crate::cop0::Cop0::default();
        cop0.config |= 1;
        m.cop0 = Some(cop0);
        m.cartridge = Some(image(0).into());
        m.cpu.gpr[8] = 0xffff_ffff_a000_3000;
        m.cpu.gpr[17] = 0xffff_ffff_8000_3000;
        for (word, dest) in code.iter().zip(m.ram[0x1000..].as_chunks_mut::<4>().0) {
            *dest = word.to_be_bytes();
        }
        m
    }

    fn run(m: &mut Machine, count: u64) {
        let result = m.run(RunRequest {
            stop_at: None,
            instruction_budget: count,
            event_at: None,
        });
        assert_eq!(result.retired, count);
        assert_eq!(result.exit, ExecutionExit::BudgetExhausted);
    }

    #[test]
    fn replay_checks_both_fills_before_a_later_store_replaces_the_word() {
        let mut m = writer(&[
            0xad09_0000, // sw t1, 0(t0)
            0xbd14_0000, // cache Fill I, 0(t0)
            0xad0a_0000, // sw t2, 0(t0)
            0xbd14_0000,
        ]);
        m.cpu.gpr[9] = 1;
        m.cpu.gpr[10] = 2;
        m.enable_code_capture(CODE..CODE + 16);
        run(&mut m, 2);
        let first = m.replay_code_capture().unwrap();
        assert_eq!((first.words_checked, first.words_matched), (1, 1));
        run(&mut m, 2);
        let both = m.replay_code_capture().unwrap();
        assert_eq!((both.segments, both.exit_mismatches), (1, 0));
        assert_eq!((both.captured_steps, both.replayed_steps), (4, 4));
        assert_eq!((both.words_checked, both.words_matched), (2, 2));
        assert_eq!(both.lines[0], first.lines[0]);
        assert_eq!(both.lines[1].bytes[3], 2);
    }

    #[test]
    fn a_fetched_instruction_can_overwrite_itself() {
        // The stored instruction is the first word of a fresh I-cache
        // line. Check its fill before executing even that first word.
        let mut m = writer(&[0xad09_0000, 0x0220_0008, 0]); // sw t1, 0(t0); jr s1; nop
        m.cpu.gpr[9] = 0xad00_0000; // sw zero, 0(t0)
        m.enable_code_capture(CODE..0x8000_3004);
        run(&mut m, 4);
        assert_eq!(&m.ram[0x3000..0x3004], &[0; 4]);
        let replay = m.replay_code_capture().unwrap();
        assert_eq!((replay.segments, replay.exit_mismatches), (1, 0));
        assert_eq!((replay.captured_steps, replay.replayed_steps), (4, 4));
        assert_eq!((replay.words_checked, replay.words_matched), (1, 1));
        assert_eq!(replay.lines[0].bytes[..4], 0xad00_0000u32.to_be_bytes());
    }

    #[test]
    fn only_undrained_distinct_fills_keep_their_place_in_the_segment() {
        let mut m = writer(&[
            0xad09_0000, // sw t1, 0(t0)
            0xbd14_0000, // cache Fill I, 0(t0)
            0xbd14_0000, // duplicate
            0xad0a_0000, // sw t2, 0(t0)
            0xbd14_0000,
            0xad00_0000, // overwrite without another fill
        ]);
        m.cpu.gpr[9] = 1;
        m.cpu.gpr[10] = 2;
        let saved = m.snapshot();
        m.enable_code_capture(CODE..CODE + 24);
        run(&mut m, 3);
        assert_eq!(m.take_code_record().unwrap().lines.len(), 2); // code and output
        run(&mut m, 3);
        m.restore_owned(saved);
        m.cpu.gpr[9] = 3;
        m.cpu.gpr[10] = 4;
        run(&mut m, 6);
        let replay = m.replay_code_capture().unwrap();
        assert_eq!((replay.segments, replay.exit_mismatches), (2, 0));
        assert_eq!((replay.words_checked, replay.words_matched), (3, 3));
        let bytes: Vec<_> = replay.lines.iter().map(|line| line.bytes[3]).collect();
        assert_eq!(bytes, [2, 3, 4]);
    }

    #[test]
    fn a_drain_keeps_the_writer_but_replacing_the_capture_forgets_its_position() {
        let mut m = writer(&[
            0xad00_0000, // sw zero, 0(t0)
            0xbd14_0000, // cache Fill I, 0(t0)
            0xbd14_0000,
            0xbd14_0000,
        ]);
        m.enable_code_capture(CODE..CODE + 16);
        run(&mut m, 2);
        m.take_code_record().unwrap();
        run(&mut m, 1);
        let same = m.replay_code_capture().unwrap();
        assert_eq!((same.words_checked, same.words_matched), (1, 1));
        m.take_code_record().unwrap();
        m.enable_code_capture(CODE..CODE + 16);
        run(&mut m, 1);
        let new = m.replay_code_capture().unwrap();
        assert_eq!((new.words_checked, new.words_matched), (1, 0));
        assert_eq!((new.replayed_steps, new.exit_mismatches), (1, 0));
    }

    #[test]
    fn a_short_replay_does_not_shift_stores_in_the_next_segment() {
        let mut m = writer(&[
            0xc109_0040, // ll t1, 64(t0) outside the capture
            0xe109_0040, // sc t1, 64(t0)
            0x1120_0007, // beq t1, zero, helper (only in replay)
            0xad00_0000, // sw zero, 0(t0) on both paths
            0xad00_0004, // sw zero, 4(t0) missed in replay
            0x1000_0004, // b helper
            0,
            0xad00_0008, // next: sw zero, 8(t0) on both paths
            0xbd14_0000, // cache Fill I, 0(t0)
            0,
            0x1000_fffc, // helper: b next
            0,
        ]);
        m.enable_code_capture(CODE + 4..CODE + 40);
        run(&mut m, 11);
        assert_eq!(m.cpu.gpr[9], 1);
        let r = m.replay_code_capture().unwrap();
        assert_eq!((r.segments, r.exit_mismatches), (2, 1));
        assert_eq!((r.captured_steps, r.replayed_steps), (8, 5));
        assert_eq!((r.words_checked, r.words_matched), (3, 2));
    }

    #[test]
    fn short_replay_cannot_verify_a_fill_it_never_reaches() {
        let mut m = writer(&[
            0xc109_0000, // ll t1, 0(t0) outside the capture
            0xe109_0000, // sc t1, 0(t0)
            0x1120_0003, // beq t1, zero, exit (only in replay)
            0xad00_0004, // sw zero, 4(t0) on both paths
            0,
            0xbd14_0000, // cache Fill I, 0(t0)
        ]);
        m.enable_code_capture(CODE + 4..CODE + 24);
        run(&mut m, 6);
        assert_eq!(m.cpu.gpr[9], 1);
        let replay = m.replay_code_capture().unwrap();
        assert_eq!((replay.captured_steps, replay.replayed_steps), (5, 3));
        assert_eq!(replay.exit_mismatches, 1);
        assert_eq!((replay.words_checked, replay.words_matched), (2, 0));

        // A copy late in this segment is still an input even though the
        // short replay never reaches it. It cannot rescue the earlier fill.
        m.code_observer.as_mut().unwrap().copied_from_rom(
            m.cpu.time,
            0x3002..0x3004,
            0x1000_0800,
            &[0; 2],
            m.cartridge.as_deref().unwrap(),
        );
        let late = m.replay_code_capture().unwrap();
        assert_eq!((late.rom_bytes, late.exit_mismatches), (2, 1));
        assert_eq!(late.lines, replay.lines);
    }

    #[test]
    fn an_earlier_store_cannot_stand_in_for_a_missed_sc() {
        for linked in [true, false] {
            // Only the helper sets the reservation. No store comes between
            // LL and SC. The earlier SW already wrote the same zero word.
            let mut m = writer(&[
                0xad00_0000, // sw zero, 0(t0)
                0x0c00_0406, // jal helper
                0,
                0xe109_0000, // sc t1, 0(t0)
                0xbd14_0000, // cache Fill I, 0(t0)
                0,
                0xc109_0000, // helper: ll t1, 0(t0)
                0x03e0_0008, // jr ra
                0,
            ]);
            let end = if linked { CODE + 36 } else { CODE + 24 };
            m.enable_code_capture(CODE..end);
            run(&mut m, 8);
            assert_eq!(m.cpu.gpr[9], 1, "the guest SC succeeded");
            let replay = m.replay_code_capture().unwrap();
            let record = m.take_code_record().unwrap();
            let fill = record
                .lines
                .iter()
                .find(|line| line.physical.0 == 0x3000)
                .unwrap();
            assert_eq!(fill.stores[0], Some(CODE + 12));
            assert_eq!(replay.segments, if linked { 1 } else { 2 });
            assert_eq!(replay.captured_steps, if linked { 8 } else { 5 });
            assert_eq!(replay.replayed_steps, replay.captured_steps);
            assert_eq!((replay.register_mismatches, replay.exit_mismatches), (0, 0));
            assert_eq!(
                (replay.words_checked, replay.words_matched),
                (1, u64::from(linked))
            );
        }
    }

    #[test]
    fn replay_must_reach_the_same_visit_to_a_store_in_a_delay_slot() {
        for linked in [true, false] {
            // Both calls execute the same SW. Only the helper sets the
            // reservation. Without it SC fails and the second SW goes to
            // scratch, leaving the earlier zero and its identical PC.
            let mut m = writer(&[
                0x0c00_040a, // jal store
                0x250a_0000, // addiu t2, t0, 0
                0x0c00_040c, // jal helper
                0x250a_0020, // addiu t2, t0, 32
                0xe109_0040, // sc t1, 64(t0)
                0x0009_4940, // sll t1, t1, 5
                0x0149_5023, // subu t2, t2, t1
                0x0c00_040a, // jal store
                0,
                0xbd14_0000, // cache Fill I, 0(t0)
                0x03e0_0008, // store: jr ra
                0xad40_0000, // sw zero, 0(t2)
                0xc109_0040, // helper: ll t1, 64(t0)
                0x03e0_0008, // jr ra
                0,
            ]);
            m.enable_code_capture(CODE..CODE + if linked { 60 } else { 48 });
            run(&mut m, 17);
            assert_eq!(m.cpu.gpr[9], 32, "the guest SC succeeded");
            let replay = m.replay_code_capture().unwrap();
            assert_eq!(replay.segments, if linked { 1 } else { 2 });
            assert_eq!(replay.captured_steps, if linked { 17 } else { 14 });
            assert_eq!(replay.replayed_steps, replay.captured_steps);
            assert_eq!((replay.register_mismatches, replay.exit_mismatches), (0, 0));
            assert_eq!(
                (replay.words_checked, replay.words_matched),
                (1, u64::from(linked))
            );
        }
    }

    #[test]
    fn a_later_store_cannot_supply_a_missing_replay_store_at_a_fill() {
        for linked in [true, false] {
            let mut m = writer(&[
                0xc109_0000, // ll t1, 0(t0)
                0xe109_0000, // sc t1, 0(t0)
                0xbd14_0000, // cache Fill I, 0(t0)
                0xad00_0000, // sw zero, 0(t0)
            ]);
            let start = if linked { CODE } else { CODE + 4 };
            m.enable_code_capture(start..CODE + 16);
            run(&mut m, 3);
            assert_eq!(m.cpu.gpr[9], 1); // the guest SC always succeeds
            let fill = m.replay_code_capture().unwrap();
            assert_eq!(
                (fill.words_checked, fill.words_matched),
                (1, u64::from(linked))
            );
            run(&mut m, 1);
            let later = m.replay_code_capture().unwrap();
            assert_eq!((later.segments, later.exit_mismatches), (1, 0));
            assert_eq!(
                (later.words_checked, later.words_matched),
                (1, u64::from(linked))
            );
            assert_eq!(later.lines, fill.lines);
        }
    }

    #[test]
    fn a_replay_cannot_keep_a_store_or_a_reservation_across_restore() {
        for earlier in [0xad00_0000, 0xc109_0000] {
            // sw zero, 0(t0) or ll t1, 0(t0)
            for linked in [false, true] {
                let mut m = writer(&[
                    0xc109_0000, // ll t1, 0(t0)
                    0xe109_0000, // sc t1, 0(t0)
                    0x0220_0008, // jr s1
                    0xa500_0002, // sh zero, 2(t0) covers only the second half
                    0x1000_fffb, // b back to LL
                    earlier,
                ]);
                let saved = m.snapshot();
                let first = if linked { CODE } else { CODE + 4 };
                m.enable_code_capture(first..CODE + 24);
                m.cpu.pc.0 += 16;
                run(&mut m, 2); // still an open segment when time steps back
                m.restore(&saved);
                run(&mut m, 5);
                assert_eq!(m.cpu.gpr[9], 1, "the guest SC succeeded");
                let replay = m.replay_code_capture().unwrap();
                let steps = 5 + u64::from(linked);
                assert_eq!(
                    (replay.captured_steps, replay.replayed_steps),
                    (steps, steps)
                );
                assert_eq!(replay.exit_mismatches, 0);
                assert_eq!(replay.words_checked, 1);
                assert_eq!(replay.words_matched, u64::from(linked), "{earlier:x}");
                assert_eq!(replay.segments, 2);
            }
        }
    }

    #[test]
    fn replay_uses_the_restored_producer_even_if_it_was_already_cached() {
        for cached in [false, true] {
            // The old program uses SW. Restore one with SC at the same PC.
            // LL is outside the capture. Only the real guest can write.
            let mut old = writer(&[0, 0xad00_0000, 0x0220_0008, 0]);
            let mut new = writer(&[0xc109_0000, 0xe109_0000, 0x0220_0008, 0]);
            if cached {
                run(&mut new, 1);
            }
            old.enable_code_capture(CODE + 4..CODE + 16);
            run(&mut old, 2); // end before fetching the output
            old.restore_owned(new.snapshot());
            run(&mut old, if cached { 4 } else { 5 });
            assert_eq!(old.cpu.gpr[9], 1);
            let r = old.replay_code_capture().unwrap();
            assert_eq!((r.segments, r.captured_steps, r.replayed_steps), (2, 4, 4));
            assert_eq!((r.exit_mismatches, r.register_mismatches), (0, 0));
            assert_eq!(
                (r.words_checked, r.words_matched),
                (1, 0),
                "cached {cached}"
            );
        }
    }

    #[test]
    fn starting_capture_after_restore_skips_the_previous_program() {
        for cached in [false, true] {
            let mut old = writer(&[0, 0xad00_0000, 0x0220_0008, 0]);
            let mut new = writer(&[0xc109_0000, 0xe109_0000, 0x0220_0008, 0]);
            old.enable_code_record();
            run(&mut old, 1); // observe the SW without executing it
            if cached {
                run(&mut new, 1);
            }
            old.restore_owned(new.snapshot());
            old.enable_code_capture(CODE + 4..CODE + 16);
            run(&mut old, if cached { 4 } else { 5 });
            let r = old.replay_code_capture().unwrap();
            assert_eq!(r.exit_mismatches, 0);
            assert_eq!((r.words_checked, r.words_matched), (1, 0));
            let record = old.take_code_record().unwrap();
            assert_eq!(record.lines[0].bytes[4], 0xad); // original SW retained
        }
    }

    #[test]
    fn draining_an_incomplete_record_cannot_make_a_capture_clean() {
        let mut m = writer(&[0xad00_0000, 0x0220_0008, 0]);
        m.enable_code_capture(CODE..CODE + 12);
        run(&mut m, 4);
        m.code_observer.as_mut().unwrap().record.dropped = 3;
        for expected in [3, 0] {
            let r = m.replay_code_capture().unwrap();
            assert_eq!((r.dropped, r.replayed_steps, r.words_matched), (3, 0, 0));
            assert_eq!(m.take_code_record().unwrap().dropped, expected);
        }
    }

    #[test]
    fn a_data_input_cannot_silently_replace_the_replayed_instructions() {
        let mut m = writer(&[
            0xc109_0000, // ll t1, 0(t0)
            0x8d4b_0000, // lw t3, 0(t2) reads the backing bytes for SC
            0xe109_0000, // sc t1, 0(t0)
            0x0220_0008, // jr s1
            0,
        ]);
        m.cpu.gpr[10] = 0xffff_ffff_a000_1008;
        m.enable_code_capture(CODE + 4..CODE + 20);
        run(&mut m, 1); // the cached instruction is SC
        m.ram[0x1008..0x100c].copy_from_slice(&0xad00_0000u32.to_be_bytes());
        m.restore_owned(m.snapshot());
        run(&mut m, 5);
        assert_eq!(m.cpu.gpr[9], 1);
        assert_eq!(m.cpu.gpr[11], 0xffff_ffff_ad00_0000);
        let r = m.replay_code_capture().unwrap();
        assert_eq!((r.captured_steps, r.replayed_steps), (4, 4));
        assert_eq!(r.external_bytes, 4);
        // The bare replay has a single view of memory. The input made
        // SW execute instead, despite reaching exactly the expected PC.
        assert_eq!(r.exit_mismatches, 1);
    }

    #[test]
    fn an_image_change_cancels_the_capture_but_keeps_the_record() {
        let code = [0xad00_0000, 0x0220_0008, 0]; // sw zero, 0(t0); jr s1; nop
        let mut m = writer(&code);
        let mut other = writer(&code);
        let same = other.snapshot();
        m.enable_code_capture(CODE..CODE + 12);
        run(&mut m, 4);
        // A separate image with the same normalized bytes is fine.
        m.restore(&same);
        assert_eq!(m.replay_code_capture().unwrap().words_matched, 1);
        other.cartridge = Some(image(1).into());
        m.restore_owned(other.snapshot());
        assert!(m.replay_code_capture().is_none());
        m.restore(&same);
        assert!(m.replay_code_capture().is_none());
        assert_eq!(m.take_code_record().unwrap().lines.len(), 2);
        m.enable_code_capture(CODE..CODE + 12);
        run(&mut m, 4);
        assert_eq!(m.replay_code_capture().unwrap().words_matched, 1);
    }

    #[test]
    fn drains_and_empty_restores_keep_each_paths_ram_bounds() {
        let code = [0xad09_0000, 0x0220_0008, 0]; // sw t1, 0(t0); jr s1; nop
        let mut m = writer(&code);
        let mut small = writer(&code);
        small.ram = small.ram[..0x2000].into();
        small.cpu.gpr[8] -= 0x1800;
        small.cpu.gpr[17] -= 0x1800;
        small.cpu.gpr[9] = 0x40; // sll zero, zero, 1
        let small = small.snapshot();
        let large = m.snapshot();
        m.enable_code_capture(CODE..CODE + 12);
        run(&mut m, 4);
        m.restore(&large);
        m.restore(&small); // no steps between restores
        run(&mut m, 4);
        let before = m.replay_code_capture().unwrap();
        assert_eq!((before.words_checked, before.words_matched), (2, 2));
        assert_eq!(before.lines[0].physical, PhysicalAddress(0x3000));
        assert_eq!(before.lines[1].physical, PhysicalAddress(0x1800));
        m.take_code_record().unwrap();
        m.restore_owned(large);
        run(&mut m, 4);
        m.restore_owned(small);
        let after = m.replay_code_capture().unwrap();
        assert_eq!((after.segments, after.exit_mismatches), (3, 0));
        assert_eq!((after.captured_steps, after.replayed_steps), (9, 9));
        assert_eq!((after.words_checked, after.words_matched), (1, 1));
        assert_eq!(after.lines[0].physical, PhysicalAddress(0x3000));
        assert_eq!(m.replay_code_capture().unwrap(), after);
        m.take_code_record().unwrap();
        assert_eq!(m.replay_code_capture().unwrap().words_checked, 0);
    }

    #[test]
    fn replay_checks_fills_in_record_order_when_guest_time_steps_back() {
        for drain in [false, true] {
            // sw t1, 0(t0); jr s1; nop
            let mut m = writer(&[0xad09_0000, 0x0220_0008, 0]);
            m.cpu.gpr[9] = 0x40; // sll zero, zero, 1
            let saved = m.snapshot();
            m.enable_code_capture(CODE..CODE + 12);
            m.cpu.gpr[9] = 0;
            m.cpu.time = GuestTime::from_ticks(30);
            run(&mut m, 4);
            assert_eq!(m.replay_code_capture().unwrap().words_matched, 1);
            if drain {
                assert_eq!(m.take_code_record().unwrap().lines.len(), 2);
            }
            m.restore_owned(saved);
            run(&mut m, 4);
            let replay = m.replay_code_capture().unwrap();
            let count = if drain { 1 } else { 2 };
            assert_eq!((replay.words_checked, replay.words_matched), (count, count));
            assert_eq!(replay.exit_mismatches, 0);
            assert_eq!(replay.segments, 2);
            if !drain {
                assert!(replay.lines[0].at > replay.lines[1].at);
            }
            assert_eq!(replay.lines.last().unwrap().bytes[3], 0x40);
        }
    }

    #[test]
    fn replay_requires_all_four_bytes_even_when_supplied_bytes_match() {
        // Use two halfword stores to write 5a5a5a5a. Supply the second
        // halfword as input so that leaving it unwritten agrees in RAM.
        let (mut capture, mut lines) = capture();
        capture.segments[0].gpr[10] = 0x5a5a;
        capture
            .external
            .extend([(0, 0x3002, 0x5a), (0, 0x3003, 0x5a)]);
        // sh t2, 0(s1); sh t2, 2(s1)
        lines[0].bytes[..8].copy_from_slice(&[0xa6, 0x2a, 0, 0, 0xa6, 0x2a, 0, 2]);
        let both = replay(&capture, &lines, 0, &image(0), 0x4000);
        assert_eq!((both.words_checked, both.words_matched), (1, 1));
        // Two stores to the first half still cover just two bytes.
        lines[0].bytes[7] = 0;
        let half = replay(&capture, &lines, 0, &image(0), 0x4000);
        assert_eq!(half.exit_mismatches, 0);
        assert_eq!((half.words_checked, half.words_matched), (1, 0));
    }

    #[test]
    fn the_last_byte_store_names_the_writer_even_if_the_word_is_unchanged() {
        let (mut capture, mut lines) = capture();
        capture.segments[0].gpr[10] = 0x5a5a_5a5a;
        // sw t2, 0(s1); sb t2, 2(s1)
        lines[0].bytes[..8].copy_from_slice(&[0xae, 0x2a, 0, 0, 0xa2, 0x2a, 0, 2]);
        for (pc, expected) in [(CODE + 4, 1), (CODE, 0)] {
            lines[1].stores[0] = Some(pc);
            let r = replay(&capture, &lines, 0, &image(0), 0x4000);
            assert_eq!((r.replayed_steps, r.exit_mismatches), (2, 0));
            assert_eq!((r.words_checked, r.words_matched), (1, expected));
        }
    }

    #[test]
    fn replay_requires_the_last_stored_value_and_ram_to_agree() {
        let (mut capture, mut lines) = capture();
        capture.range.end += 4;
        capture.segments[0].steps = 3;
        capture.writer_steps[0] = 3;
        capture.segments[0].to += 4;
        capture.segments[0].gpr[10] = 0x8003;
        // SW zero, 0(s1) reaches RAM. MTC0 t2, Config makes KSEG0
        // cached, so the next SW t3, 0(s1) only dirties a cache line.
        lines[0].bytes[..12]
            .copy_from_slice(&[0xae, 0x20, 0, 0, 0x40, 0x8a, 0x80, 0, 0xae, 0x2b, 0, 0]);
        lines[1].stores[0] = Some(CODE + 8);
        for (last, fetched, expected) in [(1, 0_u32, 0), (1, 1, 0), (0, 0, 1)] {
            capture.segments[0].gpr[11] = last;
            lines[1].bytes[..4].copy_from_slice(&fetched.to_be_bytes());
            let report = replay(&capture, &lines, 0, &image(0), 0x4000);
            assert_eq!(report.replayed_steps, 3);
            assert_eq!(report.exit_mismatches, 0);
            assert_eq!((report.words_checked, report.words_matched), (1, expected));
        }
    }

    #[test]
    fn placing_code_does_not_count_as_storing_it() {
        let (mut capture, mut lines) = capture();
        // The placed line extends past the end of the range. Even a
        // nonzero word at CODE + 8 already agrees before the first store.
        lines[0].bytes[8..12].fill(0x31);
        lines[0].stores[2] = Some(CODE + 4);
        capture.writer_steps.insert(0, 2); // Alleged writer is the second instruction.
        lines[0].at = GuestTime::from_ticks(3);
        let placed = replay(&capture, &lines, 0, &image(0x5a), 0x4000);
        assert_eq!((placed.words_checked, placed.words_matched), (2, 1));
    }

    /// Launch PI before entering the producer. The destination is
    /// uncached, so a producer store competes directly with the transfer.
    fn copying_writer(destination: u64, source: u64, bytes: u64, producer: &[u32]) -> Machine {
        let mut program = vec![
            0xad4b_0000, // sw t3, PI_DRAM_ADDR(t2)
            0xad4c_0004, // sw t4, PI_CART_ADDR(t2)
            0xad4d_000c, // sw t5, PI_WR_LEN(t2)
        ];
        program.extend_from_slice(producer);
        let mut m = writer(&program);
        m.cartridge = Some(image(0x5a).into());
        m.pi = Some(Default::default());
        m.cpu.gpr[10] = 0xffff_ffff_a460_0000;
        m.cpu.gpr[11] = destination;
        m.cpu.gpr[12] = source;
        m.cpu.gpr[13] = bytes - 1;
        run(&mut m, 3);
        m
    }

    #[test]
    fn a_producer_load_can_use_the_second_pi_buffer_before_leaving_the_range() {
        // The second buffer supplies the last four bytes at 0x3000.
        let mut m = copying_writer(
            0x2f80,
            0x1000_0780,
            132,
            &[
                0x340e_0400, // ori t6, zero, 1024
                0x25ce_ffff, // addiu t6, t6, -1
                0x15c0_fffe, // bne t6, zero, loop
                0,
                0x8d09_0000, // lw t1, 0(t0)
                0xad09_0020, // sw t1, 32(t0)
                0xbd14_0020, // cache Fill I, 32(t0)
            ],
        );
        m.enable_code_capture(CODE + 12..CODE + 40);
        run(&mut m, 1 + 3 * 1024);
        assert!(m.pi.unwrap().dma_idle());
        assert_eq!(m.ram[0x3000..0x3004], [0x5a; 4]);
        let capture = m.code_observer.as_ref().unwrap().capture.as_ref().unwrap();
        assert_eq!(capture.copies.len(), 2);
        assert_eq!(capture.copies[1].ram, 0x3000..0x3004);
        let saved = m.snapshot();
        run(&mut m, 3);
        let report = m.replay_code_capture().unwrap();
        assert_eq!((report.segments, report.exit_mismatches), (1, 0));
        assert_eq!((report.rom_bytes, report.external_bytes), (132, 0));
        assert_eq!((report.words_checked, report.words_matched), (1, 1));

        // Replaying the load from a restore has the same bytes, but
        // no PI transfer supplied them on the new path.
        m.take_code_record().unwrap();
        m.restore_owned(saved);
        run(&mut m, 3);
        let restored = m.replay_code_capture().unwrap();
        assert_eq!((restored.segments, restored.exit_mismatches), (2, 0));
        assert_eq!((restored.rom_bytes, restored.external_bytes), (132, 4));
        assert_eq!((restored.words_checked, restored.words_matched), (1, 1));
    }

    #[test]
    fn a_pi_buffer_arriving_during_a_stall_precedes_the_next_fill() {
        let mut m = copying_writer(
            0x3000,
            0x1000_0810,
            4,
            &[
                0xad00_0000, // sw zero, 0(t0)
                0xbd14_0000, // cache Fill I, 0(t0)
                0xad00_0000,
                0xbd14_0000,
            ],
        );
        m.enable_code_capture(CODE + 12..CODE + 28);
        run(&mut m, 1);
        let due = m.pi.unwrap().next_due(None).unwrap();
        m.cpu_stall = Some(Default::default());
        m.cpu_stall.as_mut().unwrap().pending = (due - m.cpu.time.ticks()) as u32;
        run(&mut m, 3);
        let report = m.replay_code_capture().unwrap();
        assert_eq!((report.replayed_steps, report.exit_mismatches), (4, 0));
        assert_eq!((report.rom_bytes, report.words_checked), (4, 2));
        // PI replaced the first store. The second store still counts.
        assert_eq!(report.lines[0].words_matched, 0);
        assert_eq!(report.lines[1].words_matched, 1);
    }

    #[test]
    fn a_later_pi_tail_cannot_supply_an_earlier_load() {
        // Two real transfers target the same eight bytes. The first
        // supplies a word from the image and the second replaces it
        // with bus values from beyond the image.
        let wait = [0x340f_0040, 0x25ef_ffff, 0x15e0_fffe, 0]; // 64 iterations
        let mut code = vec![0xad4b_0000, 0xad4c_0004, 0xad4d_000c]; // DRAM, CART, LEN
        code.extend(wait);
        code.extend([0xad4b_0000, 0xad4e_0004, 0xad4d_000c]); // same DRAM, new CART
        let start = CODE + code.len() as u32 * 4;
        code.extend([
            0x8d09_0004, // lw t1, 4(t0)
            0xad09_0020, // sw t1, 32(t0)
            0xbd14_0020, // cache Fill I, 32(t0)
        ]);
        code.extend(wait);
        code.extend([0x8d09_0004, 0xad09_0040, 0xbd14_0040]); // repeat into the next line
        let end = CODE + 4 * code.len() as u32;
        // Outside the producer, replace just half the word and return
        // to the last load.
        code.extend([0xa500_0006, 0x1000_fffb, 0]); // sh zero, 6(t0); b -5; nop
        let mut m = writer(&code);
        m.pi = Some(Default::default());
        m.cartridge = Some(image(0x5a).into());
        m.cpu.gpr[10] = 0xffff_ffff_a460_0000;
        m.cpu.gpr[11] = 0x3000;
        m.cpu.gpr[12] = 0x1000_07fc;
        m.cpu.gpr[13] = 7;
        m.cpu.gpr[14] = 0x1000_0ffc;
        m.enable_code_capture(start..end);
        run(&mut m, 3 + 1 + 3 * 64 + 3 + 3);
        assert_eq!(m.ram[0x3020..0x3024], [0x5a; 4]);
        let early = m.replay_code_capture().unwrap();
        assert_eq!((early.words_checked, early.words_matched), (1, 1));
        run(&mut m, 1 + 3 * 64);
        let saved = m.snapshot();
        run(&mut m, 3);
        assert_eq!(m.ram[0x3040..0x3044], [0x10, 0, 0x10, 0]);
        let both = m.replay_code_capture().unwrap();
        assert_eq!((both.segments, both.exit_mismatches), (1, 0));
        assert_eq!((both.rom_bytes, both.past_image_bytes), (12, 4));
        assert_eq!((both.words_checked, both.words_matched), (2, 2));
        assert_eq!(both.lines[0], early.lines[0]);
        assert_eq!(both.external_bytes, 0);

        run(&mut m, 6);
        assert_eq!(m.ram[0x3040..0x3044], [0x10, 0, 0, 0]);
        let again = m.replay_code_capture().unwrap();
        assert_eq!((again.segments, again.external_bytes), (2, 2));
        assert_eq!((again.words_checked, again.words_matched), (3, 3));

        // Drain so the repeated fill is retained after restore.
        m.take_code_record().unwrap();
        m.restore_owned(saved);
        run(&mut m, 3);
        let restored = m.replay_code_capture().unwrap();
        assert_eq!((restored.segments, restored.external_bytes), (3, 2 + 4));
        assert_eq!((restored.words_checked, restored.words_matched), (1, 1));
        assert_eq!(restored.exit_mismatches, 0);
    }

    #[test]
    fn a_later_cached_alias_cannot_replace_a_first_verified_load() {
        for source in [0x1000_0ffc, 0x1000_07fc] {
            let mut m = copying_writer(
                0x3000,
                source,
                8,
                &[
                    0x8e29_0004, // load the cached alias before PI
                    0x340f_0040,
                    0x25ef_ffff,
                    0x15e0_fffe,
                    0, // wait
                    0x8d09_0004,
                    0xad09_0020,
                    0xbd14_0020, // uncached
                    0x8e29_0004,
                    0xad09_0040,
                    0xbd14_0040, // cached
                ],
            );
            m.ram[0x3004..0x3008].fill(0x78);
            m.enable_code_capture(CODE + 32..CODE + 56);
            run(&mut m, 1 + 1 + 3 * 64 + 3);
            assert_eq!(m.ram[0x3020..0x3024], m.ram[0x3004..0x3008]);
            let first = m.replay_code_capture().unwrap();
            assert_eq!(first.words_matched, 1);
            run(&mut m, 3);
            assert_eq!(m.ram[0x3040..0x3044], [0x78; 4]);
            let both = m.replay_code_capture().unwrap();
            // A single entry input cannot reproduce both aliases.
            // Keep the earlier match and fail the later check.
            assert_eq!((both.words_checked, both.words_matched), (2, 1));
            assert_eq!(both.lines[0], first.lines[0]);
            assert_eq!(both.lines[1].words_matched, 0);
        }
    }

    #[test]
    fn an_image_origin_from_before_capture_still_needs_an_input() {
        // Store tracking sees the transfer, but the new replay has no
        // copy of its own and must supply the producer's load.
        let mut m = copying_writer(
            0x3000,
            0x1000_0800,
            4,
            &[
                0x340f_0040,
                0x25ef_ffff,
                0x15e0_fffe,
                0, // wait
                0x8d09_0000,
                0xad09_0020,
                0xbd14_0020, // load, store, fill
            ],
        );
        m.enable_code_store_record();
        run(&mut m, 1 + 3 * 64);
        assert_eq!(m.ram[0x3000..0x3004], [0x5a; 4]);
        m.enable_code_capture(CODE + 28..CODE + 40);
        run(&mut m, 3);
        let report = m.replay_code_capture().unwrap();
        assert_eq!((report.rom_bytes, report.external_bytes), (0, 4));
        assert_eq!((report.words_checked, report.words_matched), (1, 1));
        assert_eq!(report.exit_mismatches, 0);
        assert_eq!(m.take_code_record().unwrap().reads.len(), 1);
    }

    #[test]
    fn a_pi_tail_cannot_hide_a_different_byte_read_from_cache() {
        let wait = [0x340f_0040, 0x25ef_ffff, 0x15e0_fffe, 0]; // 64 iterations
        for replace_tail in [false, true] {
            // Cache either the initial word or the tail itself. In the
            // latter case overwrite the tail with a second, in-image DMA.
            let mut code = Vec::new();
            if replace_tail {
                code.extend(wait);
            }
            code.push(0x8e29_0004); // lw t1, 4(s1) through the cached alias
            if replace_tail {
                code.extend([0xad4b_0000, 0xad4c_0004, 0xad4d_000c]);
            }
            code.extend(wait);
            let start = CODE + 12 + 4 * code.len() as u32;
            code.extend([0x8e29_0004, 0xad09_0020, 0xbd14_0020]); // load, store, fill
            // Reenter with s1 pointing to the uncached alias.
            code.extend([0x0100_8825, 0x1000_fffb, 0]); // or s1, t0, zero; b -5; nop
            let mut m = copying_writer(0x3000, 0x1000_0ffc, 8, &code);
            m.ram[0x3004..0x3008].fill(0x5a);
            m.cpu.gpr[12] = 0x1000_07fc;
            m.enable_code_capture(start..start + 12);
            run(
                &mut m,
                if replace_tail {
                    2 * (1 + 3 * 64) + 4
                } else {
                    1 + 1 + 3 * 64
                },
            );
            assert!(m.pi.unwrap().dma_idle());
            let initial = [0x5a; 4];
            let tail = [0x10, 0, 0x10, 0];
            let (cached, backing) = if replace_tail {
                (tail, initial)
            } else {
                (initial, tail)
            };
            assert_eq!(m.ram[0x3004..0x3008], backing);
            run(&mut m, 3);
            assert_eq!(m.ram[0x3020..0x3024], cached);
            let r = m.replay_code_capture().unwrap();
            assert_eq!((r.past_image_bytes, r.external_bytes), (4, 4));
            assert_eq!((r.words_checked, r.words_matched), (1, 1));
            assert_eq!(r.exit_mismatches, 0);

            // The stale bytes supplied to the first segment displaced
            // the PI input in replay RAM. The second needs fresh bytes.
            run(&mut m, 6);
            assert_eq!(m.ram[0x3020..0x3024], backing);
            let again = m.replay_code_capture().unwrap();
            assert_eq!((again.segments, again.exit_mismatches), (2, 0));
            assert_eq!((again.words_checked, again.words_matched), (2, 2));
            assert_eq!((again.external_addresses, again.external_bytes), (4, 8));
        }
    }

    #[test]
    fn a_pi_buffer_lands_after_the_store_on_its_completion_tick() {
        // An untimed writer retires once per tick. Start a real PI copy
        // outside the producer and place an identical zero store just
        // before, on, or just after completion. The fill follows both.
        for drain in [false, true] {
            for offset in [-1, 0, 1] {
                let mut m = copying_writer(0x3000, 0x1000_0810, 4, &[]);
                let due = m.pi.unwrap().next_due(None).unwrap();
                let left = due - m.cpu.time.ticks();
                let pc = 0x100c;
                let store = pc + 4 * (left.checked_add_signed(offset).unwrap() as usize - 1);
                let fill = pc + 4 * (left as usize + 1);
                m.ram[store..store + 4].copy_from_slice(&0xad00_0000_u32.to_be_bytes());
                m.ram[fill..fill + 4].copy_from_slice(&0xbd14_0000_u32.to_be_bytes());
                m.enable_code_capture(CODE + 12..CODE + 0x400);
                run(&mut m, left + 1);
                assert_eq!(m.cpu.time.ticks(), due + 1);
                assert!(m.pi.unwrap().dma_idle());
                if drain {
                    m.take_code_record().unwrap();
                }
                run(&mut m, 1);
                let report = m.replay_code_capture().unwrap();
                assert_eq!((report.segments, report.exit_mismatches), (1, 0));
                assert_eq!(report.replayed_steps, left + 2);
                assert_eq!(report.words_checked, 1);
                assert_eq!(
                    report.words_matched,
                    u64::from(offset > 0),
                    "offset {offset}"
                );
                assert_eq!(report.rom_bytes, 4);
            }
        }
    }

    #[test]
    fn a_pi_copy_replaces_store_evidence_only_for_later_fills() {
        // The CPU stores a zero word, then leaves the producer. A PI copy
        // of two identical bytes and the fill can share a guest tick.
        for drain in [false, true] {
            for copy_first in [false, true] {
                let mut m = writer(&[
                    0xad09_0000, // sw t1, 0(t0)
                    0,
                    0xbd14_0000, // cache Fill I, 0(t0)
                ]);
                let entry = m.cpu.pc;
                let saved = m.snapshot();
                m.enable_code_capture(CODE..CODE + 4);
                run(&mut m, 2);
                if drain {
                    m.take_code_record().unwrap();
                }
                let at = m.cpu.time;
                let image = m.cartridge.as_deref().unwrap();
                let observer = m.code_observer.as_mut().unwrap();
                let copy = |o: &mut CodeObserver| {
                    o.copied_from_rom(at, 0x3002..0x3004, 0x1000_0800, &[0; 2], image);
                };
                if copy_first {
                    copy(observer);
                }
                observer.filled(
                    at,
                    PhysicalAddress(0x3000),
                    [0; LINE_BYTES],
                    Some((0x3000..0x3020, image)),
                );
                if !copy_first {
                    copy(observer);
                }
                let replay = m.replay_code_capture().unwrap();
                assert_eq!((replay.replayed_steps, replay.exit_mismatches), (1, 0));
                assert_eq!(replay.words_checked, 1);
                assert_eq!(replay.words_matched, u64::from(!copy_first), "{replay:?}");
                assert_eq!(replay.rom_bytes, if copy_first { 2 } else { 0 });

                // Re-enter on that same tick. Neither the next store nor
                // its inputs can change the result for the preceding fill.
                m.cpu.pc = entry;
                run(&mut m, 1);
                let again = m.replay_code_capture().unwrap();
                assert_eq!(again.lines, replay.lines);
                assert_eq!((again.segments, again.rom_bytes), (2, 2));

                // A new path has no PI input. Its fill follows a fresh
                // store even though time goes back to the initial tick.
                m.restore_owned(saved);
                m.cpu.gpr[9] = 1;
                run(&mut m, 3);
                let both = m.replay_code_capture().unwrap();
                assert_eq!((both.segments, both.exit_mismatches), (3, 0));
                assert_eq!(both.words_checked, 2);
                assert_eq!(both.lines[0], replay.lines[0]);
                assert_eq!(both.lines[1].words_matched, 1);
            }
        }
    }

    #[test]
    fn supplying_one_identical_byte_voids_a_previous_store() {
        let (mut capture, lines) = capture();
        // Re-enter before the fetch and only run the load. A later input
        // replaces a byte of the first segment's output at RAM 0x3000.
        let mut gpr = capture.segments[0].gpr;
        gpr[9] = 0xffff_ffff_8000_3000;
        capture.segments.push(Segment {
            at: GuestTime::from_ticks(6),
            pc: 0xffff_ffff_8000_1000,
            delay_slot: None,
            gpr,
            hi: 0,
            lo: 0,
            exit: Exit::Open,
            to: 0,
            resume: 0,
            steps: 1,
            sp_device: false,
            instructions: None,
        });
        let matches = |capture: &Capture| {
            let report = replay(capture, &lines, 0, &image(0x5a), 0x4000);
            assert_eq!(report.words_checked, 1);
            assert_eq!(report.exit_mismatches, 0);
            report.words_matched
        };
        assert_eq!(matches(&capture), 1);
        capture.external.push((1, 0x3001, 0x5a));
        assert_eq!(matches(&capture), 0);
        capture.external.clear();
        capture.copies.push(RomCopy {
            at: CopyAt::Between(GuestTime::from_ticks(5)),
            after_fills: 1,
            ram: 0x3002..0x3004,
            cartridge: 0x1000_0800,
            past: [].into(),
        });
        assert_eq!(matches(&capture), 0);
    }

    #[test]
    fn an_external_byte_is_supplied_and_counted_once_per_segment() {
        let (mut capture, lines) = capture();
        capture.copies.clear();
        // Two reads while the segment runs; it then departs.
        capture.segments[0].exit = Exit::Open;
        for _ in 0..2 {
            capture.read(
                0xffff_ffff_8000_1000,
                0x2000..0x2004,
                &[0x5a; 4],
                &[false; 4],
            );
        }
        capture.segments[0].exit = Exit::Departure;
        let result = replay(&capture, &lines, 0, &image(0), 0x4000);
        assert_eq!((result.external_bytes, result.external_addresses), (4, 4));
        assert_eq!(result.words_matched, 1);
    }

    #[test]
    fn an_exception_exit_must_stop_where_the_exception_was_taken() {
        let (mut capture, lines) = capture();
        // An interrupt after the load, before the store.
        let segment = &mut capture.segments[0];
        (segment.exit, segment.to, segment.steps) = (Exit::Exception, 0x8000_0180, 1);
        segment.resume = CODE + 4;
        let taken = replay(&capture, &lines, 0, &image(0x5a), 0x4000);
        assert_eq!(
            (
                taken.replayed_steps,
                taken.exception_exits,
                taken.exit_mismatches
            ),
            (1, 1, 0)
        );
        // A capture that saved another PC disagrees with the replay.
        capture.segments[0].resume = CODE;
        let other = replay(&capture, &lines, 0, &image(0x5a), 0x4000);
        assert_eq!(other.exit_mismatches, 1);
    }

    #[test]
    fn an_entry_in_a_delay_slot_keeps_the_incoming_branch() {
        // Only the slot and its target retire in the selected range.
        // Falling through instead retires two instructions too, but
        // stops before the store and leaves RAM unchanged.
        let code: [u32; 5] = [
            0x1000_0002, // beq zero, zero, +2
            0x240a_0003, // addiu t2, zero, 3 (slot)
            0x240a_0007, // addiu t2, zero, 7 (skipped)
            0xae2a_0000, // sw t2, 0(s1)
            0xbd14_0000, // cache Fill I, 0(t0)
        ];
        let mut machine = Machine::with_ram(VirtualAddress(0xffff_ffff_8000_1000), 0x4000);
        let mut cop0 = crate::cop0::Cop0::default();
        cop0.config |= 1; // Cache KSEG0 to record the fetched code.
        machine.cop0 = Some(cop0);
        machine.cpu.gpr[8] = 0xffff_ffff_8000_3000;
        machine.cpu.gpr[17] = 0xffff_ffff_a000_3000;
        for (word, dest) in code
            .into_iter()
            .zip(machine.ram[0x1000..].as_chunks_mut::<4>().0)
        {
            *dest = word.to_be_bytes();
        }
        machine.enable_code_capture(CODE + 4..CODE + 16);
        let run = machine.run(RunRequest {
            stop_at: None,
            instruction_budget: 4,
            event_at: None,
        });
        assert_eq!(run.retired, 4);
        assert_eq!(machine.ram[0x3000..0x3004], 3u32.to_be_bytes());
        let observer = machine.code_observer.as_mut().unwrap();
        let capture = observer.capture.as_mut().unwrap();
        let lines = &observer.record.lines;
        assert_eq!(lines[1].stores[0], Some(CODE + 12));
        assert_eq!(capture.segments[0].exit, Exit::Departure);
        assert_eq!(capture.segments[0].to, CODE + 16);
        let report = replay(capture, lines, 0, &image(0), 0x4000);
        assert_eq!((report.captured_steps, report.replayed_steps), (2, 2));
        assert_eq!(report.exit_mismatches, 0);
        assert_eq!((report.words_checked, report.words_matched), (1, 1));

        // The captured exit must still be checked independently.
        capture.segments[0].to = CODE + 20;
        let wrong = replay(capture, lines, 0, &image(0), 0x4000);
        assert_eq!(wrong.exit_mismatches, 1);
    }

    #[test]
    fn an_interrupt_in_a_delay_slot_resumes_the_replay_in_that_slot() {
        // beq zero, zero, +2; nop (slot); nop; nop
        let code: [u32; 4] = [0x1000_0002, 0, 0, 0];
        let mut machine = Machine::with_ram(VirtualAddress(0xffff_ffff_8000_1000), 0x4000);
        machine.cop0 = Some(crate::cop0::Cop0 {
            status: 0x101, // IE and IM0
            ..crate::cop0::Cop0::default()
        });
        let bytes: Vec<u8> = code.iter().flat_map(|word| word.to_be_bytes()).collect();
        machine.ram[0x1000..0x1010].copy_from_slice(&bytes);
        machine.enable_code_capture(CODE..CODE + 0x10);
        let step = |machine: &mut Machine| {
            machine.run(RunRequest {
                stop_at: None,
                instruction_budget: 1,
                event_at: None,
            })
        };
        assert_eq!(step(&mut machine).retired, 1);
        // Software interrupt 0 arrives with the branch's slot next.
        machine.cop0.as_mut().unwrap().cause |= 0x100;
        assert_eq!(step(&mut machine).exit, ExecutionExit::InterruptDelivered);
        step(&mut machine);
        let observer = machine.code_observer.as_ref().unwrap();
        let capture = observer.capture.as_deref().unwrap();
        assert_eq!(
            (capture.segments[0].exit, capture.segments[0].resume),
            (Exit::Exception, CODE + 4)
        );
        // The replay retires the branch and stands in its slot.
        let mut line = [0; LINE_BYTES];
        line[..16].copy_from_slice(&bytes);
        let lines = [CodeLine {
            at: GuestTime::default(),
            physical: PhysicalAddress(0x1000),
            bytes: line,
            stores: [None; 8],
            rom: [None; 8],
        }];
        let report = replay(capture, &lines, 0, &image(0), 0x4000);
        assert_eq!((report.exception_exits, report.exit_mismatches), (1, 0));
    }

    #[test]
    fn a_fault_in_a_displaced_slot_resumes_the_replay_at_the_outer_target() {
        // j +16; j +24; nop; nop; syscall at the outer target
        let code: [u32; 5] = [0x0800_0404, 0x0800_0406, 0, 0, 0x0000_000c];
        let mut machine = Machine::with_ram(VirtualAddress(0xffff_ffff_8000_1000), 0x4000);
        machine.cop0 = Some(crate::cop0::Cop0::default());
        let bytes: Vec<u8> = code.iter().flat_map(|word| word.to_be_bytes()).collect();
        machine.ram[0x1000..0x1014].copy_from_slice(&bytes);
        machine.enable_code_capture(CODE..CODE + 0x20);
        let mut run = |instruction_budget| {
            machine.run(RunRequest {
                stop_at: None,
                instruction_budget,
                event_at: None,
            })
        };
        let report = run(3);
        assert_eq!(report.retired, 2);
        assert!(matches!(
            report.exit,
            ExecutionExit::SoftwareExceptionDelivered { .. }
        ));
        assert_eq!(run(1).retired, 1); // the handler's first word
        let observer = machine.code_observer.as_ref().unwrap();
        let capture = observer.capture.as_deref().unwrap();
        assert_eq!(
            (capture.segments[0].exit, capture.segments[0].resume),
            (Exit::Exception, CODE + 16)
        );
        let mut line = [0; LINE_BYTES];
        line[..20].copy_from_slice(&bytes);
        let lines = [CodeLine {
            at: GuestTime::default(),
            physical: PhysicalAddress(0x1000),
            bytes: line,
            stores: [None; 8],
            rom: [None; 8],
        }];
        let report = replay(capture, &lines, 0, &image(0), 0x4000);
        assert_eq!((report.exception_exits, report.exit_mismatches), (1, 0));
    }

    /// Capture `code` at CODE (range CODE..CODE + 12) with t1 at `t1`, s1
    /// at RAM 0x3000 and DMEM 0x10 holding `word`, and the line that
    /// fetches RAM 0x3000 as stored by CODE + 8.
    fn capture_sp(code: [u32; 4], t1: u64, word: u32) -> (Capture, [CodeLine; 2], Machine) {
        let mut machine = Machine::with_ram(VirtualAddress(0xffff_ffff_8000_1000), 0x4000);
        machine.cop0 = Some(crate::cop0::Cop0::default());
        let mut rsp = crate::rsp::Rsp::default();
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_0010), word));
        machine.rsp = Some(rsp);
        machine.cpu.gpr[9] = t1;
        machine.cpu.gpr[17] = 0xffff_ffff_8000_3000;
        let bytes: Vec<u8> = code.iter().flat_map(|word| word.to_be_bytes()).collect();
        machine.ram[0x1000..0x1010].copy_from_slice(&bytes);
        machine.enable_code_capture(CODE..CODE + 12);
        for _ in 0..4 {
            machine.run(RunRequest {
                stop_at: None,
                instruction_budget: 1,
                event_at: None,
            });
        }
        let observer = machine.code_observer.as_mut().unwrap();
        let mut capture = *observer.capture.take().unwrap();
        let mut line = [0; LINE_BYTES];
        line[..16].copy_from_slice(&bytes);
        let mut produced = [0; LINE_BYTES];
        produced[..4].copy_from_slice(&machine.ram[0x3000..0x3004]);
        let mut stores = [None; 8];
        stores[0] = Some(CODE + 8);
        let lines = [
            CodeLine {
                at: GuestTime::default(),
                physical: PhysicalAddress(0x1000),
                bytes: line,
                stores: [None; 8],
                rom: [None; 8],
            },
            CodeLine {
                at: GuestTime::from_ticks(1 << 40),
                physical: PhysicalAddress(0x3000),
                bytes: produced,
                stores,
                rom: [None; 8],
            },
        ];
        capture.filled(&lines[1]);
        (capture, lines, machine)
    }

    const DMEM_10: u64 = 0xffff_ffff_a400_0010;

    #[test]
    fn a_segment_that_loads_sp_memory_replays_the_words_it_read() {
        // Narrow loads read the aligned word and take their lanes from it:
        // lhu t2, 2(t1); lbu t3, 1(t1); sw t2, 0(s1).
        let narrow = [0x952a_0002, 0x912b_0001, 0xae2a_0000, 0];
        let (capture, lines, machine) = capture_sp(narrow, DMEM_10, 0x1122_3344);
        assert_eq!(machine.ram[0x3000..0x3004], [0, 0, 0x33, 0x44]);
        assert_eq!(machine.cpu.gpr[11], 0x22);
        assert_eq!(capture.sp_words, [(0, 0x10, 0x1122_3344)]);
        let report = replay(&capture, &lines, 0, &image(0), 0x4000);
        assert_eq!((report.exit_mismatches, report.words_matched), (0, 1));
        // lw t2, 0(t1) twice, then sw t2, 0(s1).
        let code = [0x8d2a_0000, 0x8d2a_0000, 0xae2a_0000, 0];
        let (mut capture, lines, machine) = capture_sp(code, DMEM_10, 0x5a5a_5a5a);
        assert_eq!(machine.ram[0x3000..0x3004], [0x5a; 4]);
        assert_eq!(capture.sp_words, [(0, 0x10, 0x5a5a_5a5a)]);
        let report = replay(&capture, &lines, 0, &image(0), 0x4000);
        assert_eq!(
            (
                report.replayed_steps,
                report.sp_words,
                report.exit_mismatches
            ),
            (3, 1, 0)
        );
        assert_eq!((report.words_checked, report.words_matched), (1, 1));
        // Without the word, the replay reads idle DMEM and stores zero.
        capture.sp_words.clear();
        let missing = replay(&capture, &lines, 0, &image(0), 0x4000);
        assert_eq!((missing.exit_mismatches, missing.words_matched), (0, 0));
    }

    #[test]
    fn sp_register_access_and_sp_stores_end_the_replay_in_a_mismatch() {
        let sp_status = 0xffff_ffff_a404_0010;
        for (code, t1) in [
            // lw t2, 0(t1) from SP_STATUS
            ([0x8d2a_0000, 0, 0xae2a_0000, 0], sp_status),
            // sw t2, 0(t1) to SP_STATUS
            ([0xad2a_0000, 0, 0xae2a_0000, 0], sp_status),
            // sw zero, 0(t1) to DMEM
            ([0xad20_0000, 0, 0xae2a_0000, 0], DMEM_10),
        ] {
            let (capture, lines, _) = capture_sp(code, t1, 0);
            assert!(capture.segments[0].sp_device);
            let report = replay(&capture, &lines, 0, &image(0), 0x4000);
            assert_eq!(report.exit_mismatches, 1);
        }
    }

    #[test]
    fn each_segment_keeps_the_sp_words_it_read_first() {
        let mut capture = Capture::new(CODE..CODE + 8, 0x4000);
        let state = |pc| StepState {
            pc,
            delay_slot: None,
            gpr: &[0; 32],
            hi: 0,
            lo: 0,
            exception_pc: 0,
        };
        let dmem = PhysicalAddress(0x0400_0010);
        for word in [1, 2] {
            capture.before_step(GuestTime::default(), state(0xffff_ffff_8000_1000));
            capture.read_sp(0xffff_ffff_8000_1000, dmem, word);
            capture.read_sp(0xffff_ffff_8000_1000, dmem, word + 10);
            // A mirror in the CPU aperture is the same SP memory word.
            let mirror = PhysicalAddress(0x0400_2010);
            capture.read_sp(0xffff_ffff_8000_1000, mirror, word + 20);
            capture.before_step(GuestTime::default(), state(0xffff_ffff_8000_2000));
        }
        assert_eq!(capture.sp_words, [(0, 0x10, 1), (1, 0x10, 2)]);
    }

    #[test]
    fn a_rom_copy_past_the_image_replays_the_bytes_the_capture_saw_there() {
        let image = image(0x5a);
        let (mut capture, mut lines) = capture();
        // The last image word, then a word of PI bus values, which the
        // range loads and stores as its output.
        let written = [0, 0, 0, 0, 0xab, 0xcd, 0xab, 0xcd];
        capture.copies.clear();
        capture.copied_from_rom(
            GuestTime::from_ticks(1),
            0x2000..0x2008,
            0x1000_0ffc,
            &written,
            &image,
        );
        assert_eq!(*capture.copies[0].past, [0xab, 0xcd, 0xab, 0xcd]);
        capture.segments[0].gpr[9] = 0xffff_ffff_8000_2004;
        lines[1].bytes[..4].copy_from_slice(&written[4..]);
        let report = replay(&capture, &lines, 0, &image, 0x4000);
        assert_eq!((report.rom_bytes, report.past_image_bytes), (4, 4));
        assert_eq!((report.words_checked, report.words_matched), (1, 1));
        assert_eq!(in_image(&image, 0x1000_2000, 8), 0);
        assert_eq!(in_image(&image, 0x0fff_fffc, 8), 0);
    }

    #[test]
    fn segments_end_by_call_exception_or_departure() {
        let mut capture = Capture::new(CODE..CODE + 0x100, 0x4000);
        let mut gpr = [0; 32];
        let mut step = |capture: &mut Capture, pc: u32, ra: u32| {
            gpr[31] = u64::from(ra);
            // Only read at an exception exit; the interrupt below was taken
            // with the CPU at CODE + 12.
            capture.before_step(
                GuestTime::default(),
                StepState {
                    pc: u64::from(pc),
                    delay_slot: None,
                    gpr: &gpr,
                    hi: 0,
                    lo: 0,
                    exception_pc: u64::from(CODE + 12),
                },
            );
            capture.retired(u64::from(pc), 0);
        };
        // A jal at CODE and its delay slot, then the callee.
        step(&mut capture, CODE, 0);
        step(&mut capture, CODE + 4, CODE + 8);
        step(&mut capture, 0x8000_2000, CODE + 8);
        // Back, then an interrupt.
        step(&mut capture, CODE + 8, CODE + 8);
        step(&mut capture, 0x8000_0180, CODE + 8);
        // Back, then a jump elsewhere.
        step(&mut capture, CODE + 8, CODE + 8);
        step(&mut capture, 0x8000_3000, CODE + 8);
        let exits: Vec<_> = capture.segments.iter().map(|s| (s.exit, s.steps)).collect();
        assert_eq!(
            exits,
            [(Exit::Call, 2), (Exit::Exception, 1), (Exit::Departure, 1)]
        );
        assert_eq!(capture.segments[1].resume, CODE + 12);
    }
}
