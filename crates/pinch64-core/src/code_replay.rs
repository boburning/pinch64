// SPDX-License-Identifier: GPL-3.0-or-later

//! Capture one code range while store tracking runs, then replay it on a
//! bare machine from cartridge bytes, to test whether the code it wrote
//! follows from the image, its register inputs and a counted set of other
//! bytes.
//!
//! The capture splits execution inside the range into segments. A segment
//! starts when the stepped CPU is about to run an instruction in the range
//! and ends when it is about to run one outside. Each keeps the number of
//! instructions it retired in the range, the entry time, PC, integer
//! registers and HI/LO, and how it ended: a call (the link register holds
//! the address after the last delay slot), an exception (the next PC is an
//! exception vector) or a departure. Every byte that a load in the range
//! reads is one of three kinds:
//! - a cartridge byte, as the code record's origin shadow verifies it;
//! - a byte whose last CPU store came from inside the range;
//! - otherwise an external byte, kept with its value and segment.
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
//! uncached but code can enable caching via Config. Replay places the first
//! fetched version of each recorded code line in the range into RDRAM.
//! Before each segment it copies every ROM buffer logged up to the
//! segment's start from the image, takes the logged bytes past the image
//! end, and then writes that segment's external bytes and SP memory words.
//! A first segment and one after a departure take every register from the
//! capture. After a call only caller-saved registers come from the capture,
//! and the callee-saved ones (`s0`-`s7`, `gp`, `sp`, `fp`) must already
//! match. After an exception every register except `k0` and `k1` must
//! match. A mismatch is counted and the captured value is used. The replay
//! then steps until the PC leaves the range or it has retired as many
//! instructions as the capture did. A call or departure must then leave at
//! the captured PC. The replay cannot take a captured exception, so it must
//! stop where the CPU stood when it was taken: the PC that EPC (ErrorEPC
//! for a cache error) saved, or the delay slot after a saved branch. The
//! next segment then supplies the PC.
//!
//! The result compares each word of a recorded fetched line whose store PC
//! lies in the range with replay RDRAM just before the next segment after
//! that fetch, or at the end of replay. For a match, the last replay CPU
//! store to each of the four bytes must also agree. Placed lines, ROM
//! copies and external bytes revoke credit for the bytes they supply. Only
//! inputs applied before the check affect it. Replay compares output
//! without checking the exact writer PC or how often it ran.
//!
//! The premises are that RDRAM indexes equal physical addresses, that a PI
//! transfer does not land in the middle of a segment, and that no other
//! device rewrites a byte that the range wrote. A broken premise can show
//! up as a mismatch; it does not make an unaffected word match. Exceptions
//! that the replay machine cannot raise, such as interrupts, only shorten
//! its segments.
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

use crate::code_record::{CodeLine, CodeObserver, LIMIT};
use crate::icache::LINE_BYTES;
use crate::{
    CartridgeImage, DelaySlot, ExecutionExit, GuestTime, Machine, PhysicalAddress, RunRequest,
    VirtualAddress,
};
use std::ops::Range;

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
}

/// A PI ROM buffer the capture saw.
struct RomCopy {
    at: GuestTime,
    ram: Range<usize>,
    /// First cartridge address.
    cartridge: u32,
    /// The bytes the copy left past the end of the image, which the image
    /// cannot supply.
    past: Box<[u8]>,
}

pub(crate) struct Capture {
    range: Range<u32>,
    segments: Vec<Segment>,
    /// External bytes: segment index, RAM index and value, once per
    /// segment and address.
    external: Vec<(usize, usize, u8)>,
    /// The segment that last read each external address.
    external_seen: std::collections::HashMap<usize, usize>,
    copies: Vec<RomCopy>,
    /// SP memory words that loads in the range read: segment index, offset
    /// in the SP local memory and value, once per segment and offset.
    sp_words: Vec<(usize, u16, u32)>,
    /// The segment that last read each SP memory offset.
    sp_seen: std::collections::HashMap<u16, usize>,
    /// Whether the last CPU store to each RAM byte ran inside the range.
    written: Vec<bool>,
    last_pc: u32,
    /// Inside the range while the segment list is full.
    skipping: bool,
    dropped: u64,
}

impl Capture {
    pub(crate) fn new(range: Range<u32>, ram: usize) -> Self {
        Self {
            range,
            segments: Vec::new(),
            external: Vec::new(),
            external_seen: std::collections::HashMap::new(),
            copies: Vec::new(),
            sp_words: Vec::new(),
            sp_seen: std::collections::HashMap::new(),
            written: vec![false; ram],
            last_pc: 0,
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
            if exit == Exit::Exception {
                segment.resume = cpu.exception_pc as u32;
            }
        }
        if inside {
            self.last_pc = cpu.pc as u32;
        }
    }

    /// The stepped CPU retired the instruction at `pc`.
    pub(crate) fn retired(&mut self, pc: u64) {
        if self.inside(pc)
            && let Some(segment) = self.segments.last_mut().filter(|s| s.exit == Exit::Open)
        {
            segment.steps += 1;
        }
    }

    pub(crate) fn stored(&mut self, pc: u64, ram: Range<usize>) {
        let inside = self.inside(pc);
        let end = ram.end.min(self.written.len());
        self.written[ram.start.min(end)..end].fill(inside);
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
            let past = &written[in_image(image, cartridge, written.len())..];
            self.copies.push(RomCopy {
                at,
                ram,
                cartridge,
                past: past.into(),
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
            if rom
                || self.written.get(index) == Some(&true)
                || self.external_seen.insert(index, segment) == Some(segment)
            {
                continue;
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

    /// Forget which bytes the range wrote, as a restore discards them. The
    /// segments stay, and later reads of bytes the range wrote before the
    /// restore count as external bytes, or show as mismatches if the
    /// restored state differs.
    pub(crate) fn rebase(&mut self, ram: usize) {
        self.written = vec![false; ram];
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
    /// Instructions the capture saw start inside the range.
    pub captured_steps: u64,
    /// Instructions the replay retired.
    pub replayed_steps: u64,
    /// External bytes the replay was given, counted once per segment.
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
    /// stopped somewhere other than where a captured exception was taken,
    /// or whose capture accessed an SP register or stored to SP memory.
    pub exit_mismatches: u64,
    /// Fetched words attributed to a store inside the range.
    pub words_checked: u64,
    /// Checked words matching both the replay CPU stores and replay RAM.
    /// Replay continues past a mismatch with captured registers, so this is
    /// evidence only when both mismatch counts are 0 and `replayed_steps`
    /// equals `captured_steps`.
    pub words_matched: u64,
    /// Capture entries not kept because a list was full. A replay with
    /// dropped entries is not attempted.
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
    pub fn enable_code_capture(&mut self, range: Range<u32>) {
        self.enable_code_store_record();
        let ram = self.ram.len();
        let observer = self.code_observer.as_mut().expect("enabled");
        observer.capture = Some(Box::new(Capture::new(range, ram)));
    }

    /// Replay the capture so far (see the module notes). `None` without a
    /// capture or a cartridge. This does not drain the record.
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
    let mut machine = Machine::with_ram(VirtualAddress(0), ram);
    machine.cop0 = Some(crate::cop0::Cop0::default());
    // Only the local memory is used: the RSP stays halted.
    machine.rsp = Some(crate::rsp::Rsp::default());
    machine.code_observer = Some(Box::new(CodeObserver::for_replay(ram)));
    let range = &capture.range;
    let code_line = |line: &&CodeLine| {
        let start = line.physical.0 | 0x8000_0000;
        start < range.end && start + LINE_BYTES as u32 > range.start
    };
    let mut placed = std::collections::HashSet::new();
    for line in lines.iter().filter(code_line) {
        if placed.insert(line.physical.0) {
            supply(&mut machine, line.physical.0 as usize, &line.bytes);
        }
    }
    // Fetched words the range wrote, in fetch order.
    let mut produced: Vec<(GuestTime, usize, usize, [u8; 4])> = lines
        .iter()
        .enumerate()
        .flat_map(|(index, line)| {
            line.stores
                .iter()
                .enumerate()
                .filter_map(move |(word, pc)| {
                    pc.filter(|pc| range.contains(pc)).map(|_| {
                        let bytes = line.bytes[4 * word..][..4].try_into().unwrap();
                        let address = line.physical.0 as usize + 4 * word;
                        (line.at, index, address, bytes)
                    })
                })
        })
        .collect();
    // Checked and matched words of each line.
    let mut per_line = vec![(0_u8, 0_u8); lines.len()];
    produced.sort_by_key(|&(at, ..)| at);
    let mut produced = produced.into_iter().peekable();
    let mut copies = capture.copies.iter().peekable();
    let mut external = capture.external.iter().peekable();
    let mut sp_words = capture.sp_words.iter().peekable();
    let mut addresses = std::collections::HashSet::new();
    let mut previous = Exit::Departure;
    for (index, segment) in capture.segments.iter().enumerate() {
        while let Some((_, line, address, bytes)) = produced.next_if(|&(at, ..)| at <= segment.at) {
            check(&machine, address, &bytes, &mut per_line[line]);
        }
        while let Some(copy) = copies.next_if(|copy| copy.at <= segment.at) {
            let within = in_image(image, copy.cartridge, copy.ram.len());
            if let Some(bytes) = image.read_bytes(PhysicalAddress(copy.cartridge), within) {
                supply(&mut machine, copy.ram.start, bytes);
                report.rom_bytes += bytes.len() as u64;
            }
            supply(&mut machine, copy.ram.start + within, &copy.past);
            report.past_image_bytes += copy.past.len() as u64;
        }
        while let Some(&(_, ram, byte)) = external.next_if(|(segment, ..)| *segment == index) {
            supply(&mut machine, ram, &[byte]);
            report.external_bytes += 1;
            addresses.insert(ram);
        }
        while let Some(&(_, offset, word)) = sp_words.next_if(|(segment, ..)| *segment == index) {
            let address = PhysicalAddress(SP_LOCAL_BASE | u32::from(offset));
            let rsp = machine.rsp.as_mut().expect("replay RSP");
            assert!(rsp.write_local_word(address, word), "SP local word");
            report.sp_words += 1;
        }
        for register in 1..32 {
            let own = match previous {
                Exit::Call => CALLEE_SAVED.contains(&register),
                // Handlers may clobber k0 and k1.
                Exit::Exception => register != 26 && register != 27,
                Exit::Open | Exit::Departure => false,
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
        let exited = run_segment(&mut machine, range, segment.steps, &mut report);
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
            Exit::Open => exited,
        };
        if short || exited.is_none() || exited != expected || segment.sp_device {
            report.exit_mismatches += 1;
        }
        previous = segment.exit;
    }
    for (_, line, address, bytes) in produced {
        check(&machine, address, &bytes, &mut per_line[line]);
    }
    for (line, (checked, matched)) in lines.iter().zip(per_line) {
        if checked > 0 {
            report.words_checked += u64::from(checked);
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
    report.external_addresses = addresses.len() as u64;
    report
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
fn run_segment(
    machine: &mut Machine,
    range: &Range<u32>,
    steps: u64,
    report: &mut CodeReplay,
) -> Option<u32> {
    for _ in 0..steps {
        if !range.contains(&(machine.cpu.pc.0 as u32)) {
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

/// Count one checked word in `(checked, matched)`.
fn check(machine: &Machine, address: usize, bytes: &[u8; 4], line: &mut (u8, u8)) {
    line.0 += 1;
    let observer = machine.code_observer.as_ref().expect("replay observer");
    line.1 += u8::from(
        observer.replay_wrote(address, *bytes)
            && machine.ram.get(address..address + 4) == Some(&bytes[..]),
    );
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
            at: GuestTime::from_ticks(1),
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
        });
        let mut code = [0; LINE_BYTES];
        code[..8].copy_from_slice(&[0x8d, 0x2a, 0, 0, 0xae, 0x2a, 0, 0]);
        let mut produced = [0; LINE_BYTES];
        produced[..4].fill(0x5a);
        let mut stores = [None; 8];
        stores[0] = Some(CODE + 4);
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
    fn replay_requires_the_last_stored_value_and_ram_to_agree() {
        let (mut capture, mut lines) = capture();
        capture.range.end += 4;
        capture.segments[0].steps = 3;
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
        let (capture, mut lines) = capture();
        // The placed line extends past the end of the range. Even a
        // nonzero word at CODE + 8 already agrees before the first store.
        lines[0].bytes[8..12].fill(0x31);
        lines[0].stores[2] = Some(CODE + 4);
        lines[0].at = GuestTime::from_ticks(3);
        let placed = replay(&capture, &lines, 0, &image(0x5a), 0x4000);
        assert_eq!((placed.words_checked, placed.words_matched), (2, 1));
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
            at: GuestTime::from_ticks(5),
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
        let capture = *observer.capture.take().unwrap();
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
            capture.retired(u64::from(pc));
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
