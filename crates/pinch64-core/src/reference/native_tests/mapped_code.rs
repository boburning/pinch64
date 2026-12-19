// SPDX-License-Identifier: GPL-3.0-or-later

//! Blocks of TLB-mapped code follow the live translation. A TLB write or
//! an ASID change can give the same virtual PC other words, or none,
//! without touching the I-cache. Each entry therefore reads the block's
//! words again through the current mapping, so native code switches
//! exactly where the reference engine and stepping do.

use super::{LOOP_PC, Machine, NativeCpu, RunRequest, boot_payload_at, budget, copy};
use crate::tlb::{Tlb, TlbOperation};
use crate::{ExecutionExit, VirtualAddress};

// Each loop starts in the even page of a pair and continues in the odd
// page, which can map to either of two frames. The pair lies in the user
// segment or, sign-extended, in KSEG3.
const CODE_VA: u64 = 0x0040_0000;
const KSEG3_VA: u64 = 0xffff_ffff_e040_0000;
const EVEN_FRAME: u32 = 0x0010_0000;
const ODD_ONE: u32 = 0x0010_5000;
const ODD_TWO: u32 = 0x0010_7000;
const ASID: u64 = 0x2a;
// The refill handler counts in s0 and restores the loop's ASID, then
// retries the fetch.
const REFILL: [u32; 7] = [
    0x2610_0001, // addiu s0, s0, 1
    0x341a_002a, // ori k0, zero, ASID
    0x409a_5000, // mtc0 k0, EntryHi
    0,
    0,
    0,
    0x4200_0018, // eret
];
const HANDLER: [u32; 5] = [
    0x401a_7000, // mfc0 k0, EPC
    0x275a_0004, // addiu k0, k0, 4
    0x409a_7000, // mtc0 k0, EPC
    0,
    0x4200_0018, // eret
];

/// A loop that adds `step` to t2 each pass. Its words start at `entry`
/// with eight NOPs, and `head` is the loop's first word. Loop regions
/// refuse the Status read, so blocks run the loop. Only the odd page's
/// words differ between the two steps.
struct Layout {
    entry: u32,
    head: u32,
    words: fn(u16) -> Vec<u32>,
}

/// One word ends the even page; the rest of the loop starts the odd page.
const STRADDLE: Layout = Layout {
    entry: 0xfdc,
    head: 0xffc,
    words: |step| {
        let mut words = vec![0; 8];
        words.extend([
            0x2529_0001,                   // loop: addiu t1, t1, 1
            0x254a_0000 | u32::from(step), // addiu t2, t2, step
            0x4019_6000,                   // mfc0 t9, Status
            0x018a_6021,                   // addu t4, t4, t2
            0x000c_68c0,                   // sll t5, t4, 3
            0x01ab_7023,                   // subu t6, t5, t3
            0x1000_fff9,                   // b loop
            0,
        ]);
        words
    },
};

/// The loop branches from the even page to a tail at the start of the odd
/// page, which branches back. The block joins the tail as its taken path.
const JOINED: Layout = Layout {
    entry: 0xfc0,
    head: 0xfe0,
    words: |step| {
        let mut words = vec![0; 8];
        words.extend([
            0x2529_0001, // loop: addiu t1, t1, 1
            0x4019_6000, // mfc0 t9, Status
            0x018a_6021, // addu t4, t4, t2
            0x1000_0004, // b tail
            0x000c_68c0, // sll t5, t4, 3
            0,
            0,
            0,
            0x254a_0000 | u32::from(step), // tail: addiu t2, t2, step
            0x1000_fff6,                   // b loop
            0,
        ]);
        words
    },
};

/// The loop adds a data word, read through s2, to t2 each pass.
const DATA_LOAD: Layout = Layout {
    entry: 0,
    head: 0x20,
    words: |_| {
        let mut words = vec![0; 8];
        words.extend([
            0x2529_0001, // loop: addiu t1, t1, 1
            0x8e4f_0000, // lw t7, 0(s2)
            0x4019_6000, // mfc0 t9, Status
            0x014f_5021, // addu t2, t2, t7
            0x000c_68c0, // sll t5, t4, 3
            0x1000_fffa, // b loop
            0,
        ]);
        words
    },
};

/// The loop stores its pass count to a KSEG0 word through s2.
const KSEG0_STORE: Layout = Layout {
    entry: 0,
    head: 0x20,
    words: |_| {
        let mut words = vec![0; 8];
        words.extend([
            0x2529_0001, // loop: addiu t1, t1, 1
            0xae49_0000, // sw t1, 0(s2)
            0x4019_6000, // mfc0 t9, Status
            0x254a_0001, // addiu t2, t2, 1
            0x000c_68c0, // sll t5, t4, 3
            0x1000_fffa, // b loop
            0,
        ]);
        words
    },
};

fn entry_lo(frame: u32, cached: bool) -> u64 {
    // Cached noncoherent or uncached, dirty, valid, not global.
    let attribute = if cached { 3 } else { 2 };
    u64::from((frame >> 12) << 6 | attribute << 3 | 1 << 2 | 1 << 1)
}

/// Map the pair at `code`, with `odd` behind the loop's second page.
fn map(tlb: &mut Tlb, code: u64, odd: u32, cached: bool) {
    assert!(
        tlb.write_word(0, 0)
            && tlb.write_word(10, code | ASID)
            && tlb.write_word(2, entry_lo(EVEN_FRAME, true))
            && tlb.write_word(3, entry_lo(odd, cached))
            && tlb.write_word(5, 0)
            && tlb.execute(TlbOperation::WriteIndexed)
    );
}

/// Native, reference and stepped integer IR.
struct Engines {
    head: VirtualAddress,
    native: Machine,
    engine: NativeCpu,
    reference: Machine,
    stepped: Machine,
}

impl Engines {
    fn new(layout: &Layout) -> Self {
        Self::at(layout, CODE_VA)
    }

    fn at(layout: &Layout, code: u64) -> Self {
        // A KSEG0 trampoline enters the mapped loop through k1.
        let mut native = boot_payload_at(&[0; 10], LOOP_PC);
        let at = (LOOP_PC.0 as u32 & 0x1fff_ffff) as usize;
        native.ram[at..at + 4].copy_from_slice(&0x0360_0008u32.to_be_bytes()); // jr k1
        // The even page holds the NOPs and the loop's first word.
        let mut write = |at: u32, word: u32| {
            let at = at as usize;
            native.ram[at..at + 4].copy_from_slice(&word.to_be_bytes());
        };
        let (one, two) = ((layout.words)(1), (layout.words)(2));
        for (i, (one, two)) in one.into_iter().zip(two).enumerate() {
            let offset = layout.entry + 4 * i as u32;
            if offset < 0x1000 {
                assert_eq!(one, two);
                write(EVEN_FRAME + offset, one);
            } else {
                write(ODD_ONE + offset - 0x1000, one);
                write(ODD_TWO + offset - 0x1000, two);
            }
        }
        // Refills of 32-bit user addresses use the vector at 0. Other
        // exceptions skip the faulting word.
        for (base, handler) in [(0, &REFILL[..]), (0x180, &HANDLER[..])] {
            for (i, word) in handler.iter().enumerate() {
                let at = base + 4 * i;
                native.ram[at..at + 4].copy_from_slice(&word.to_be_bytes());
            }
        }
        let cop0 = native.cop0.as_mut().unwrap();
        cop0.status = 0x3000_0000;
        map(&mut cop0.tlb, code, ODD_ONE, true);
        native.cpu.gpr[8..17].fill(0);
        native.cpu.gpr[27] = code + u64::from(layout.entry);
        Self {
            head: VirtualAddress(code + u64::from(layout.head)),
            reference: copy(&native),
            stepped: copy(&native),
            native,
            engine: NativeCpu::default(),
        }
    }

    fn machines(&mut self) -> [&mut Machine; 3] {
        [&mut self.native, &mut self.reference, &mut self.stepped]
    }

    /// Run all three over the same instructions, then on to the loop
    /// head so that t1 and t2 count whole passes. Return the loop passes,
    /// the change in t2 and the native engine's retirements.
    fn run(&mut self, instructions: u64) -> (u64, u64, u64) {
        let (t1, t2) = (self.native.cpu.gpr[9], self.native.cpu.gpr[10]);
        let native_before = self.engine.stats().retired;
        self.advance(instructions);
        self.run_to_loop();
        self.compare();
        (
            self.native.cpu.gpr[9].wrapping_sub(t1),
            self.native.cpu.gpr[10].wrapping_sub(t2),
            self.engine.stats().retired - native_before,
        )
    }

    /// Run all three over the same instructions, comparing each request.
    fn advance(&mut self, instructions: u64) {
        let mut remaining = instructions;
        // A delivered exception ends a request without retiring.
        for _ in 0..2 * instructions {
            if remaining == 0 {
                break;
            }
            let request = budget(remaining);
            let report = self.native.run_native(request, &mut self.engine);
            assert_eq!(self.reference.run(request), report);
            assert_eq!(self.stepped.run_integer_ir(request).run, report);
            remaining -= report.retired;
        }
        assert_eq!(remaining, 0);
    }

    fn compare(&self) {
        let cpu = self.native.observe_cpu();
        assert_eq!(self.reference.observe_cpu(), cpu);
        assert_eq!(self.stepped.observe_cpu(), cpu);
        assert_eq!(self.reference.state_digest(), self.native.state_digest());
        assert_eq!(self.stepped.state_digest(), self.native.state_digest());
    }

    /// Try the loop's block directly, with no interpreted fetch first.
    /// Every refusal leaves the machine untouched.
    fn enter(&mut self) -> Option<(u64, Option<crate::DelaySlot>)> {
        assert_eq!(self.native.cpu.pc, self.head);
        let entered = self
            .native
            .run_native_block(&budget(64), 0, &mut self.engine);
        if entered.is_none() {
            assert_eq!(self.native.observe_cpu(), self.reference.observe_cpu());
        }
        entered
    }

    fn run_to_loop(&mut self) {
        let request = RunRequest {
            stop_at: Some(self.head),
            ..budget(64)
        };
        let report = self.native.run_native(request, &mut self.engine);
        assert_eq!(report.exit, ExecutionExit::ReachedPc);
        assert_eq!(self.reference.run(request), report);
        assert_eq!(self.stepped.run_integer_ir(request).run, report);
    }
}

fn set_asid(engines: &mut Engines, asid: u64) {
    for machine in engines.machines() {
        assert!(machine.cop0.as_mut().unwrap().tlb.write_word(10, asid));
    }
}

#[test]
fn a_mapped_block_follows_a_tlb_remap_and_an_asid_change() {
    follow_remaps(&STRADDLE, CODE_VA);
}

#[test]
fn a_joined_mapped_tail_follows_a_remap_of_its_page() {
    follow_remaps(&JOINED, CODE_VA);
}

/// Kernel code mapped through KSEG3 runs in blocks under the same live
/// checks as user-segment code.
#[test]
fn a_kseg3_block_follows_a_tlb_remap_and_an_asid_change() {
    follow_remaps(&STRADDLE, KSEG3_VA);
    follow_remaps(&JOINED, KSEG3_VA);
}

/// The guest can install a mapping that ends at the top of the user
/// segment. Discovery must stop there without computing an offset for
/// the word after it, which would overflow.
#[test]
fn discovery_stops_at_the_top_of_the_user_segment() {
    // The pair's odd page is the segment's last. The address after it is
    // not a 32-bit address, so no line can be resident there.
    stops_at_segment_end(0x7fff_e000, ODD_ONE + 0xfe0, (0x8000_0000, None));
}

/// Blocks leave out the last page of KSEG3, so no PC after a block's
/// words, or after a delay slot, passes the top of the address space.
/// Discovery from the page below stops before it, and the page itself
/// refuses entry.
#[test]
fn discovery_stops_below_the_last_page_of_kseg3() {
    const LAST: u64 = 0xffff_ffff_ffff_f000;
    let mut machine =
        stops_at_segment_end(LAST - 0x1000, EVEN_FRAME + 0xfe0, (LAST, Some(ODD_ONE)));
    let mut engine = NativeCpu::default();
    for _ in 0..10_000 {
        machine.cpu.pc = VirtualAddress(LAST);
        assert_eq!(machine.run_native_block(&budget(8), 0, &mut engine), None);
    }
    assert_eq!(engine.stats().compiled_regions, 0);
}

/// Map a pair at `pair` and make a line of `addiu t1, t1, 1` resident in
/// `frame`, with a virtual address that ends a segment. Fill the line at
/// virtual `next` from the physical address beside it, if any. Compile the block at the first line.
/// One native entry must retire only that line, stop at `next` and match
/// the reference. Return the machine after the entry.
fn stops_at_segment_end(pair: u64, frame: u32, next: (u64, Option<u32>)) -> Machine {
    let mut machine = boot_payload_at(&[0; 10], LOOP_PC);
    let tlb = &mut machine.cop0.as_mut().unwrap().tlb;
    assert!(
        tlb.write_word(0, 0)
            && tlb.write_word(10, pair | ASID)
            && tlb.write_word(2, entry_lo(EVEN_FRAME, true))
            && tlb.write_word(3, entry_lo(ODD_ONE, true))
            && tlb.write_word(5, 0)
            && tlb.execute(TlbOperation::WriteIndexed)
    );
    let line: [u8; 32] = std::array::from_fn(|i| 0x2529_0001u32.to_be_bytes()[i % 4]);
    let next_pc = VirtualAddress(next.0);
    let start = VirtualAddress(next.0 - 0x20);
    let cache = machine.icache.as_mut().unwrap();
    cache.fill(start, crate::PhysicalAddress(frame), line);
    if let Some(physical) = next.1 {
        cache.fill(next_pc, crate::PhysicalAddress(physical), line);
    }
    let mut engine = NativeCpu::default();
    // Warm the head until it compiles, then compare one native entry with
    // the reference. Both stop at the first PC past the segment.
    for _ in 0..10_000 {
        machine.cpu.pc = start;
        machine.cpu.gpr[9] = 0;
        let reference = (engine.stats().compiled_regions == 1).then(|| copy(&machine));
        let entered = machine.run_native_block(&budget(8), 0, &mut engine);
        if let (Some(mut reference), Some(entered)) = (reference, entered) {
            assert_eq!(entered, (8, None));
            assert_eq!(reference.run(budget(8)).retired, 8);
            assert_eq!(machine.cpu.gpr[9], 8);
            // Sequential execution past a segment is unpredictable on
            // hardware. This pins the reference's choice, not a hardware
            // expectation.
            assert_eq!(machine.cpu.pc, next_pc);
            assert_eq!(machine.observe_cpu(), reference.observe_cpu());
            return machine;
        }
    }
    panic!("{:?}", engine.stats());
}

/// A mapped block's KSEG0 data follows Config K0. After K0 becomes
/// uncached, a load must read RAM, not the line that an earlier cached
/// pass left in the D-cache.
#[test]
fn a_mapped_block_reads_kseg0_data_through_the_cache_only_while_k0_is_cached() {
    const DATA: u32 = 0x2000;
    let mut engines = Engines::new(&DATA_LOAD);
    let set_data = |engines: &mut Engines, value: u32| {
        for machine in engines.machines() {
            for (i, byte) in value.to_be_bytes().into_iter().enumerate() {
                machine
                    .record_test_write(crate::PhysicalAddress(DATA + i as u32), byte)
                    .unwrap();
            }
            machine.cpu.gpr[18] = 0xffff_ffff_8000_0000 | u64::from(DATA);
        }
    };
    set_data(&mut engines, 1);
    let (passes, added, native) = engines.run(200_000);
    assert_eq!(added, passes);
    assert!(native > 50_000, "{native}");
    // RAM changes behind the resident line, then K0 becomes uncached.
    set_data(&mut engines, 5);
    for machine in engines.machines() {
        let cop0 = machine.cop0.as_mut().unwrap();
        cop0.config = cop0.config & !7 | 2;
    }
    let (passes, added, native) = engines.run(50_000);
    assert_eq!(added, 5 * passes);
    // Block prefixes before the refused load still run natively.
    assert!(native > 0);
}

/// The same for a store: after K0 becomes uncached, it must reach RAM and
/// take the uncached timing, not update the resident line.
#[test]
fn a_mapped_block_stores_kseg0_data_through_the_cache_only_while_k0_is_cached() {
    let mut engines = Engines::new(&KSEG0_STORE);
    for machine in engines.machines() {
        machine.cpu.gpr[18] = 0xffff_ffff_8000_2000;
    }
    let (_, _, native) = engines.run(200_000);
    assert!(native > 50_000, "{native}");
    for machine in engines.machines() {
        let cop0 = machine.cop0.as_mut().unwrap();
        cop0.config = cop0.config & !7 | 2;
    }
    let (passes, _, native) = engines.run(50_000);
    assert!(native > 0);
    // The engines already agree on time and every byte of RAM.
    let stored = engines.native.observe_word(crate::PhysicalAddress(0x2000));
    assert_eq!(stored, Some(engines.native.cpu.gpr[9] as u32));
    assert!(passes > 0);
}

/// A mapped block's loads from a mapped data page use the live
/// translation at every access, so a remap between requests reaches them.
#[test]
fn a_mapped_block_loads_through_a_remapped_data_page() {
    const DATA_VA: u64 = 0x0060_0000;
    const FRAMES: [u32; 2] = [0x0011_0000, 0x0011_2000];
    let mut engines = Engines::new(&DATA_LOAD);
    let map_data = |engines: &mut Engines, frame: u32, asid: u64| {
        for machine in engines.machines() {
            let tlb = &mut machine.cop0.as_mut().unwrap().tlb;
            assert!(
                tlb.write_word(0, 1)
                    && tlb.write_word(10, DATA_VA | asid)
                    && tlb.write_word(2, entry_lo(frame, true))
                    && tlb.write_word(3, 0)
                    && tlb.write_word(5, 0)
                    && tlb.execute(TlbOperation::WriteIndexed)
                    // The current ASID stays the loop's.
                    && tlb.write_word(10, ASID)
            );
            machine.cpu.gpr[18] = DATA_VA;
        }
    };
    for machine in engines.machines() {
        for (frame, value) in FRAMES.into_iter().zip([1u32, 3]) {
            for (i, byte) in value.to_be_bytes().into_iter().enumerate() {
                machine
                    .record_test_write(crate::PhysicalAddress(frame + i as u32), byte)
                    .unwrap();
            }
        }
    }
    map_data(&mut engines, FRAMES[0], ASID);
    let reads = |engines: &Engines| engines.engine.stats().reads;
    let (passes, added, native) = engines.run(200_000);
    assert_eq!(added, passes);
    assert!(native > 50_000, "{native}");
    let before = reads(&engines);
    let (passes, added, _) = engines.run(50_000);
    assert_eq!(added, passes);
    assert!(reads(&engines) > before);
    // The same virtual page, another frame.
    map_data(&mut engines, FRAMES[1], ASID);
    let before = reads(&engines);
    let (passes, added, native) = engines.run(200_000);
    assert_eq!(added, 3 * passes);
    assert!(native > 20_000, "{native}");
    assert!(reads(&engines) > before);

    // The data entry now belongs to another ASID, while the frame's line
    // stays resident. Every load takes a refill exception, which the
    // handler counts and retries, so the loop stops and no block may
    // serve the load.
    map_data(&mut engines, FRAMES[1], ASID ^ 0x15);
    let (before, t1) = (reads(&engines), engines.native.cpu.gpr[9]);
    // Enter the block directly at its head: only the word before the
    // load may run.
    let entered = engines
        .native
        .run_native_block(&budget(64), 0, &mut engines.engine)
        .map_or(0, |(retired, _)| retired);
    assert!(entered <= 1, "{entered}");
    assert_eq!(reads(&engines), before);
    for machine in [&mut engines.reference, &mut engines.stepped] {
        assert_eq!(machine.run(budget(entered)).retired, entered);
    }
    engines.compare();
    engines.advance(20_000);
    engines.compare();
    assert_eq!(engines.native.cpu.gpr[9], t1 + 1);
    assert!(engines.native.cpu.gpr[16] > 100);
    assert_eq!(reads(&engines), before);
}

fn follow_remaps(layout: &Layout, code: u64) {
    let mut engines = Engines::at(layout, code);
    // Blocks compile after 4,096 visits to their head.
    let (passes, added, native) = engines.run(200_000);
    assert_eq!(added, passes);
    assert!(native > 50_000, "{native}");
    let refused = |engines: &mut Engines| {
        let before = engines.engine.stats().instruction_view;
        assert_eq!(engines.enter(), None);
        assert_eq!(engines.engine.stats().instruction_view, before + 1);
    };

    // Enter at once, before any fetch, after each change. The I-cache
    // still holds the loop's line, and its view is unchanged.
    // Another ASID has no entry for the page.
    set_asid(&mut engines, ASID ^ 0x15);
    refused(&mut engines);
    set_asid(&mut engines, ASID);
    // The same frame, uncached. The resident line's tag still matches,
    // but the fetch must bypass it.
    for machine in engines.machines() {
        map(
            &mut machine.cop0.as_mut().unwrap().tlb,
            code,
            ODD_ONE,
            false,
        );
    }
    refused(&mut engines);
    // The second page alone moves to another frame. The entry page and
    // the resident lines are unchanged.
    for machine in engines.machines() {
        map(&mut machine.cop0.as_mut().unwrap().tlb, code, ODD_TWO, true);
    }
    refused(&mut engines);
    let changed = engines.engine.stats().changed_code;
    let (passes, added, native) = engines.run(200_000);
    assert_eq!(added, 2 * passes);
    assert!(native > 20_000, "{native}");
    assert!(engines.engine.stats().changed_code > changed);

    // A guest fetch under another ASID takes a refill exception, whose
    // handler restores the ASID. The loop then runs natively again.
    set_asid(&mut engines, ASID ^ 0x15);
    let (passes, added, native) = engines.run(200_000);
    assert_eq!(engines.native.cpu.gpr[16], 1);
    assert_eq!(added, 2 * passes);
    assert!(native > 20_000, "{native}");
}
