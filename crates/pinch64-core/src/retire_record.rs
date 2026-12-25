// SPDX-License-Identifier: GPL-3.0-or-later

//! An optional count of the instructions a machine retired, by address and
//! word, and of the instructions its calls went to, as input for scoring a
//! code map.
//!
//! **Counted.** Each retirement at the step's retire point adds one to its
//! (virtual PC, word) pair. The PC is its low 32 bits. The word is the one
//! that ran: a cached line's word even after RAM under it changed. An
//! instruction that takes an exception does not retire. One that runs
//! again after an exception counts each time it retires. A likely branch
//! that is not taken retires, and its annulled slot does not.
//!
//! **Every engine counts in one place.** While recording, requests leave
//! resident runs, store loops and native regions and blocks alone, and a
//! pending RDP draw is not extended, as with store tracking (see
//! `code_record`). All code then passes the step, which counts it once.
//! The engines are equivalent, so this changes speed only. Counting inside
//! the resident run would add work to its all-hit loop, which a runtime
//! flag slowed by about 7% (see `resident`).
//!
//! **The coarse runtime** (feature `flat-runtime`) takes over while
//! recording as it does otherwise. Its engine retires most instructions
//! without the step, and reports each one in order to the same count (see
//! `FlatBurst::observe`). Its reference steps count at the step, as above.
//! An instruction that the engine refuses is counted only by the step that
//! runs it, so a branch and a refused slot are each counted once.
//!
//! **Idle.** An idle window still passes at once: a self-branch, a status
//! or Count poll, and the NOPs that pad one. Those retirements are not
//! counted. [`RetireRecord::idle_skipped`] holds their number, and
//! [`RetireRecord::idle`] holds it by the PC at which each window opened:
//! the idle loop's first instruction, or the first NOP of padding before
//! it. The laps
//! that the machine steps before it admits a window, and after a window
//! ends, do retire and are counted. An integer IR request and a machine
//! that tracks stores step every lap, so there every lap counts. The coarse
//! runtime retires nothing while it waits at a branch to itself. The time it
//! passes is skipped at one instruction a tick, up to what the request has
//! left, by the PC of that branch.
//!
//! **Call targets.** A call is `jal`, `jalr` with a link register other
//! than `zero`, or `bltzal`, `bgezal`, `bltzall` or `bgezall` when taken.
//! When one retires, its target address is open. The next retirement at
//! that address closes it and records that (PC, word) as a call target.
//! So an interrupt between the call and its target, or a fault in the
//! delay slot that runs the call again, still ends at the target. A call
//! whose target never retires records none, and stays open: the address
//! becomes a call target if it retires later by any path. A linking branch
//! that is not taken opens nothing. A `bal` to the word after its delay slot is a call
//! by this rule, and that word is a call target. Skipped idle laps record
//! no call.
//!
//! The record observes only. It is not machine state: it is excluded from
//! the state digest and snapshots, and it never changes timing or effects.
//! A restore keeps it, with the calls still open, so it holds what this
//! instance retired on every path it ran.

use crate::{CpuObservation, Machine};
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

/// What a machine retired between [`Machine::enable_retire_record`] and
/// [`Machine::take_retire_record`] (see the module notes).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RetireRecord {
    /// The low 32 bits of the virtual PC, the instruction word and how
    /// often that pair retired, in order of PC and then word.
    pub instructions: Vec<(u32, u32, u64)>,
    /// The PC and word of each instruction that retired as the target of
    /// a call, in the same order. Each is also in `instructions`.
    pub call_targets: Vec<(u32, u32)>,
    /// All retirements counted: the sum over `instructions`.
    pub retired: u64,
    /// Idle retirements that the machine passed at once. They are not in
    /// `instructions`.
    pub idle_skipped: u64,
    /// The same retirements by the PC at which the machine stood when it
    /// passed them, in ascending order: an address in the idle code, not
    /// the PC of each instruction passed. The counts sum to `idle_skipped`.
    pub idle: Vec<(u32, u64)>,
}

/// Two `u32` writes mixed by one multiply each. The default hasher costs
/// about as much as a stepped instruction.
#[derive(Default)]
struct Mix(u64);

impl Hasher for Mix {
    fn finish(&self) -> u64 {
        self.0 ^ self.0 >> 32
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_u32(u32::from(byte));
        }
    }

    fn write_u32(&mut self, value: u32) {
        self.0 = (self.0.rotate_left(32) ^ u64::from(value)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

type Pair = (u32, u32);

#[derive(Default)]
pub(crate) struct RetireObserver {
    counts: HashMap<Pair, u64, BuildHasherDefault<Mix>>,
    targets: HashSet<Pair, BuildHasherDefault<Mix>>,
    /// Targets of retired calls that have yet to retire. Nearly always
    /// empty or one address.
    open: Vec<u32>,
    idle: HashMap<u32, u64, BuildHasherDefault<Mix>>,
    /// RA before the step in progress. `bgezal ra` tests it before linking.
    pub(crate) link_before: u64,
}

impl RetireObserver {
    /// The one place a retirement is added. `call` is the target when the
    /// instruction is a call (see the module notes). Another engine in
    /// this crate calls this for each instruction it retires.
    pub(crate) fn retired(&mut self, pc: u32, word: u32, call: Option<u32>) {
        *self.counts.entry((pc, word)).or_default() += 1;
        if let Some(index) = self.open.iter().position(|&target| target == pc) {
            self.open.swap_remove(index);
            self.targets.insert((pc, word));
        }
        if let Some(target) = call
            && !self.open.contains(&target)
        {
            self.open.push(target);
        }
    }

    /// Idle retirements passed without a step, with the machine at `pc`.
    pub(crate) fn skipped(&mut self, pc: u32, count: u64) {
        if count != 0 {
            *self.idle.entry(pc).or_default() += count;
        }
    }

    fn finish(self) -> RetireRecord {
        let mut instructions: Vec<_> = self
            .counts
            .into_iter()
            .map(|((pc, word), count)| (pc, word, count))
            .collect();
        instructions.sort_unstable();
        let mut call_targets: Vec<_> = self.targets.into_iter().collect();
        call_targets.sort_unstable();
        let mut idle: Vec<_> = self.idle.into_iter().collect();
        idle.sort_unstable();
        RetireRecord {
            retired: instructions.iter().map(|&(_, _, count)| count).sum(),
            instructions,
            call_targets,
            idle_skipped: idle.iter().map(|&(_, count)| count).sum(),
            idle,
        }
    }
}

/// The target of the call `word` that the step just retired at `pc`, from
/// the CPU as that step left it. `link_before` is RA as the step found it.
pub(crate) fn call_target(
    pc: u64,
    word: u32,
    cpu: &CpuObservation,
    link_before: u64,
) -> Option<u32> {
    let taken = match word >> 26 {
        0x03 => true,
        0x00 => word & 0x3f == 0x09 && (word >> 11) & 31 != 0,
        0x01 if matches!((word >> 16) & 31, 0x10..=0x13) => {
            let rs = ((word >> 21) & 31) as usize;
            // The link is written after the test.
            let value = if rs == 31 { link_before } else { cpu.gpr[rs] };
            ((word >> 16) & 1 == 0) == ((value as i64) < 0)
        }
        _ => false,
    };
    // A retired transfer leaves its own slot. An untaken likely branch
    // leaves none.
    cpu.delay_slot
        .filter(|slot| taken && slot.branch_pc.0 == pc)
        .map(|slot| slot.resume_pc.0 as u32)
}

impl Machine {
    /// Begin counting retirements and call targets (see the module notes).
    /// Earlier activity is not reconstructed. Execution stays on the
    /// stepped path, apart from idle windows, until the record is taken.
    /// Do not combine with [`Self::enable_code_store_record`], which also
    /// steps idle laps.
    pub fn enable_retire_record(&mut self) {
        let observer = self.code_observer.get_or_insert_with(|| {
            let mut observer = Box::<crate::code_record::CodeObserver>::default();
            observer.counts_only = true;
            observer
        });
        observer.retire.get_or_insert_with(Box::default);
    }

    /// Stop counting and return the record, or `None` if none was begun.
    pub fn take_retire_record(&mut self) -> Option<RetireRecord> {
        let observer = self.code_observer.as_mut()?;
        let retire = observer.retire.take()?;
        if observer.counts_only {
            self.code_observer = None;
        }
        Some(retire.finish())
    }

    /// Idle retirements that a request passed at once from `pc`.
    pub(crate) fn observe_idle_skip(&mut self, pc: u64, count: u64) {
        if let Some(observer) = self.code_observer.as_mut()
            && let Some(retire) = observer.retire.as_mut()
        {
            retire.skipped(pc as u32, count);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CartridgeImage, DelaySlot, ExecutionExit, RunRequest, VirtualAddress};

    const BASE: u32 = 0x8000_0400;
    const JR_RA: u32 = 0x03e0_0008;

    /// The address of payload word `index`.
    const fn at(index: u32) -> u32 {
        BASE + 4 * index
    }

    fn pc(index: u32) -> VirtualAddress {
        VirtualAddress(i64::from(at(index) as i32) as u64)
    }

    const fn jal(index: u32) -> u32 {
        0x0c00_0000 | (at(index) >> 2) & 0x03ff_ffff
    }

    /// A machine at the first payload word, after the IPL3 copied it.
    fn boot(payload: &[u32]) -> Machine {
        let mut rom = include_bytes!("../tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
        let bytes = size_of_val(payload).max(320);
        rom[0x10..0x14].copy_from_slice(&(bytes as u32).to_be_bytes());
        let end = rom.len() + bytes;
        rom.extend(payload.iter().copied().flat_map(u32::to_be_bytes));
        rom.resize(end, 0);
        let mut machine =
            Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(rom).unwrap()).unwrap();
        let entry = RunRequest {
            stop_at: Some(pc(0)),
            instruction_budget: 2_000_000,
            event_at: None,
        };
        assert_eq!(machine.run(entry).exit, ExecutionExit::ReachedPc);
        machine
    }

    /// The general exception handler. A fault in a delay slot repairs `t4`
    /// and returns to the branch. Any other fault is skipped.
    const HANDLER: [u32; 8] = [
        0x401b_6800, // 180: mfc0 k1, Cause
        0x401a_7000, // 184: mfc0 k0, EPC
        0x0760_0002, // 188: bltz k1, 194 (Cause.BD is bit 31)
        0,           // 18c
        0x275a_0004, // 190: addiu k0, k0, 4
        0x3c0c_8000, // 194: lui t4, $8000
        0x409a_7000, // 198: mtc0 k0, EPC
        0x4200_0018, // 19c: eret
    ];

    /// Every kind of call, a linking branch that is not taken, a fault in
    /// a call's delay slot and a call whose target faults.
    fn calls() -> Vec<u32> {
        vec![
            0x4080_6000,                   //  0: mtc0 zero, Status (normal vector)
            0x3c19_8000,                   //  1: lui t9, $8000
            0x3739_0000 | at(27) & 0xffff, //  2: ori t9, t9, G
            0x340c_0001,                   //  3: ori t4, zero, 1 (an unaligned base)
            jal(25),                       //  4: jal F
            0,                             //  5
            jal(25),                       //  6: jal F, run again after its slot faults
            0x8d8b_0000,                   //  7: lw t3, 0(t4): address error while t4 is 1
            0x0320_f809,                   //  8: jalr ra, t9 (G)
            0,                             //  9
            0x0411_0012,                   // 10: bgezal zero, H (taken)
            0,                             // 11
            0x0410_0007,                   // 12: bltzal zero, 20 (not taken)
            0,                             // 13
            0x0411_0001,                   // 14: bgezal zero, 16 (the word after its slot)
            0,                             // 15
            0,                             // 16: a call target
            0x0412_0002,                   // 17: bltzall zero, 20 (not taken, slot annulled)
            0x340d_0007,                   // 18: ori t5, zero, 7 (never retires)
            0x0413_000b,                   // 19: bgezall zero, K (taken)
            0,                             // 20: its slot, and where 12 and 17 did not go
            jal(33),                       // 21: jal S
            0,                             // 22
            0x1000_ffff,                   // 23: stop
            0,                             // 24
            JR_RA,                         // 25: F
            0,                             // 26
            JR_RA,                         // 27: G
            0,                             // 28
            JR_RA,                         // 29: H
            0,                             // 30
            JR_RA,                         // 31: K
            0,                             // 32
            0x0000_000c,                   // 33: S: syscall, which the handler skips
            JR_RA,                         // 34
            0,                             // 35
        ]
    }

    #[test]
    fn each_retirement_counts_once_and_only_taken_calls_name_a_target() {
        let payload = calls();
        let mut machine = boot(&payload);
        for (index, word) in HANDLER.into_iter().enumerate() {
            let at = 0x180 + 4 * index;
            machine.ram[at..at + 4].copy_from_slice(&word.to_be_bytes());
        }
        machine.enable_retire_record();
        let (mut retired, mut exceptions) = (0, Vec::new());
        loop {
            let report = machine.run(RunRequest {
                stop_at: Some(pc(23)),
                instruction_budget: 1000,
                event_at: None,
            });
            retired += report.retired;
            match report.exit {
                ExecutionExit::ReachedPc => break,
                exit => exceptions.push(exit),
            }
        }
        assert!(
            matches!(
                exceptions[..],
                [
                    ExecutionExit::AddressErrorDelivered { .. },
                    ExecutionExit::SoftwareExceptionDelivered { .. }
                ]
            ),
            "{exceptions:?}"
        );
        let record = machine.take_retire_record().unwrap();

        // By hand from the listing. F runs once for word 4 and once for
        // word 6, whose first try ends in its slot. The handler retires
        // seven words for that fault and eight for the syscall.
        let mut expected: Vec<(u32, u32, u64)> = Vec::new();
        for index in [
            0, 1, 2, 3, 4, 5, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 19, 20, 21, 22,
        ] {
            expected.push((at(index), payload[index as usize], 1));
        }
        expected.push((at(6), payload[6], 2));
        for index in [25, 26] {
            expected.push((at(index), payload[index as usize], 2));
        }
        for index in [27, 28, 29, 30, 31, 32, 34, 35] {
            expected.push((at(index), payload[index as usize], 1));
        }
        for (index, word) in HANDLER.into_iter().enumerate() {
            let count = if index == 4 { 1 } else { 2 };
            expected.push((0x8000_0180 + 4 * index as u32, word, count));
        }
        expected.sort_unstable();
        assert_eq!(record.instructions, expected);
        assert_eq!(record.retired, 50);
        assert_eq!(retired, 50);
        assert_eq!(record.idle_skipped, 0);
        // F, G, H and K, and the word after the slot of 14. Not word 20,
        // which two untaken linking branches named, and not S.
        assert_eq!(
            record.call_targets,
            [
                (at(16), 0),
                (at(25), JR_RA),
                (at(27), JR_RA),
                (at(29), JR_RA),
                (at(31), JR_RA)
            ]
        );
        assert_eq!(machine.take_retire_record(), None);
        assert_eq!(machine.take_code_record(), None);
    }

    /// 300 calls from a loop that the resident path runs, then an idle loop.
    fn hot_loop() -> Vec<u32> {
        vec![
            0x3408_012c, // 0: ori t0, zero, 300
            jal(8),      // 1: loop: jal F
            0,           // 2
            0x2508_ffff, // 3: addiu t0, t0, -1
            0x1500_fffc, // 4: bne t0, zero, loop
            0,           // 5
            0x1000_ffff, // 6: b 6
            0,           // 7
            JR_RA,       // 8: F
            0,           // 9
        ]
    }

    fn run_in_requests(machine: &mut Machine) -> Vec<crate::RunReport> {
        (0..40)
            .map(|_| {
                machine.run(RunRequest {
                    stop_at: None,
                    instruction_budget: 997,
                    event_at: None,
                })
            })
            .collect()
    }

    #[test]
    fn recording_changes_no_guest_state_and_counts_what_batches_would_run() {
        let payload = hot_loop();
        let mut plain = boot(&payload);
        let mut recorded = boot(&payload);
        recorded.enable_retire_record();
        // The code record may run beside it and sees the same fills.
        let mut both = boot(&payload);
        both.enable_code_record();
        both.enable_retire_record();
        let mut coded = boot(&payload);
        coded.enable_code_record();

        let reports = run_in_requests(&mut plain);
        assert_eq!(run_in_requests(&mut recorded), reports);
        assert_eq!(run_in_requests(&mut both), reports);
        run_in_requests(&mut coded);
        assert_eq!(recorded.state_digest(), plain.state_digest());
        assert_eq!(both.state_digest(), plain.state_digest());
        assert_eq!(recorded.observe_cpu(), plain.observe_cpu());
        // The plain machine passed idle laps at once, so this guest uses
        // the path that the record must leave on.
        assert!(plain.idle_ticks_skipped() > 0);

        let record = recorded.take_retire_record().unwrap();
        assert_eq!(both.take_retire_record().unwrap(), record);
        assert_eq!(both.take_code_record(), coded.take_code_record());
        let count = |index: u32| {
            let found: Vec<_> = record
                .instructions
                .iter()
                .filter(|entry| entry.0 == at(index))
                .collect();
            assert_eq!(found.len(), 1, "word {index}");
            assert_eq!(found[0].1, payload[index as usize]);
            found[0].2
        };
        assert_eq!(count(0), 1);
        for index in [1, 2, 3, 4, 5, 8, 9] {
            assert_eq!(count(index), 300, "word {index}");
        }
        // The idle loop's two words are all that is left. Most laps were
        // passed at once, and each one is either counted or skipped.
        let idle = count(6) + count(7);
        assert_eq!(record.instructions.len(), 10);
        assert_eq!(record.retired, 1 + 7 * 300 + idle);
        assert!(record.idle_skipped > 30_000, "{}", record.idle_skipped);
        // Every window opened at the loop's branch.
        assert_eq!(record.idle, [(at(6), record.idle_skipped)]);
        let requested: u64 = reports.iter().map(|report| report.retired).sum();
        assert_eq!(record.retired + record.idle_skipped, requested);
        assert_eq!(record.call_targets, [(at(8), JR_RA)]);
    }

    /// A countdown hot enough for the native engine to compile.
    #[cfg(feature = "native-cpu")]
    #[test]
    fn the_native_engine_steps_and_counts_the_same_while_recording() {
        let payload = [
            0x3408_7fff, // 0: ori t0, zero, $7fff
            0x2508_ffff, // 1: loop: addiu t0, t0, -1
            0x1500_fffe, // 2: bne t0, zero, loop
            0,           // 3
            0x1000_ffff, // 4: b 4
            0,           // 5
        ];
        let run = |machine: &mut Machine, engine: &mut crate::NativeCpu| -> Vec<_> {
            let request = RunRequest {
                stop_at: None,
                instruction_budget: 997,
                event_at: None,
            };
            (0..120)
                .map(|_| machine.run_native(request, engine))
                .collect()
        };
        // Without the record this loop does retire in generated code.
        let mut plain = boot(&payload);
        let mut compiled = crate::NativeCpu::default();
        let reports = run(&mut plain, &mut compiled);
        assert!(compiled.stats().retired > 0);

        let mut recorded = boot(&payload);
        recorded.enable_retire_record();
        let mut engine = crate::NativeCpu::default();
        assert_eq!(run(&mut recorded, &mut engine), reports);
        assert_eq!(engine.stats().retired, 0);
        assert_eq!(recorded.state_digest(), plain.state_digest());
        let record = recorded.take_retire_record().unwrap();
        let loop_words: Vec<_> = record.instructions[1..4].to_vec();
        assert_eq!(
            loop_words,
            [1, 2, 3].map(|index| (at(index), payload[index as usize], 0x7fff))
        );
        let requested: u64 = reports.iter().map(|report| report.retired).sum();
        assert_eq!(record.retired + record.idle_skipped, requested);
    }

    #[test]
    fn a_restore_keeps_the_record_and_its_open_calls() {
        let payload = hot_loop();
        let mut machine = boot(&payload);
        machine.enable_retire_record();
        // Stop in the delay slot of the first call, with its target open.
        let step = |machine: &mut Machine, budget| {
            machine.run(RunRequest {
                stop_at: None,
                instruction_budget: budget,
                event_at: None,
            })
        };
        assert_eq!(step(&mut machine, 2).retired, 2);
        assert_eq!(machine.observe_cpu().pc, pc(2));
        let snapshot = machine.snapshot();
        machine.restore(&snapshot);
        // The slot, F and its slot, and two more. The two before the
        // restore are still counted, and F is the target of their call.
        assert_eq!(step(&mut machine, 5).retired, 5);
        let record = machine.take_retire_record().unwrap();
        let listed = |index: u32| (at(index), payload[index as usize], 1);
        assert_eq!(record.instructions, [0, 1, 2, 3, 4, 8, 9].map(listed));
        assert_eq!((record.retired, record.idle_skipped), (7, 0));
        assert_eq!(record.call_targets, [(at(8), JR_RA)]);
    }

    #[test]
    fn a_target_stays_open_across_an_interrupt_handler_and_closes_once() {
        let mut observer = RetireObserver::default();
        observer.retired(0x100, 0x0c00_0080, Some(0x200)); // jal $200
        observer.retired(0x104, 0, None); // its slot
        // An interrupt is taken before the target. Its handler calls too.
        observer.retired(0x180, 0x0c00_00c0, Some(0x300));
        observer.retired(0x184, 0, None);
        observer.retired(0x300, JR_RA, None);
        observer.retired(0x304, 0, None);
        observer.retired(0x188, 0x4200_0018, None); // eret
        observer.retired(0x200, 0x2402_0001, None); // the target at last
        observer.retired(0x204, JR_RA, None);
        // A later pass through the same address without a call.
        observer.retired(0x200, 0x2402_0002, None);
        observer.skipped(0x400, 5);
        observer.skipped(0x180, 4);
        observer.skipped(0x400, 3);
        observer.skipped(0x500, 0);
        let record = observer.finish();
        assert_eq!(record.call_targets, [(0x200, 0x2402_0001), (0x300, JR_RA)]);
        assert_eq!(record.retired, 10);
        assert_eq!(record.idle_skipped, 12);
        assert_eq!(record.idle, [(0x180, 4), (0x400, 8)]);
        assert_eq!(
            record.instructions[5..7],
            [(0x200, 0x2402_0001, 1), (0x200, 0x2402_0002, 1)]
        );
    }

    #[test]
    fn a_call_is_a_linking_transfer_that_was_taken() {
        let mut cpu = Machine::new(VirtualAddress(0)).observe_cpu();
        let branch = 0x8000_1000_u64;
        let slot = |resume_pc| {
            Some(DelaySlot {
                branch_pc: VirtualAddress(branch),
                resume_pc: VirtualAddress(resume_pc),
            })
        };
        cpu.gpr[8] = u64::MAX; // t0 is negative
        cpu.gpr[31] = branch + 8; // RA as the branch linked it
        let call = |word, cpu: &CpuObservation, before| call_target(branch, word, cpu, before);

        cpu.delay_slot = slot(0x8000_2000);
        for (word, taken) in [
            (0x0c00_0800, true),  // jal
            (0x0800_0800, false), // j
            (0x0100_f809, true),  // jalr ra, t0
            (0x0100_4809, true),  // jalr t1, t0 links another register
            (0x0100_0809, true),  // jalr at, t0
            (0x0100_0009, false), // jalr zero, t0 links nothing
            (0x0100_0008, false), // jr t0
            (0x0510_03ff, true),  // bltzal t0
            (0x0511_03ff, false), // bgezal t0
            (0x0512_03ff, true),  // bltzall t0
            (0x0500_03ff, false), // bltz t0
            (0x0411_03ff, true),  // bgezal zero
            (0x0410_03ff, false), // bltzal zero
            (0x1000_03ff, false), // beq zero, zero
        ] {
            let expected = taken.then_some(0x8000_2000);
            assert_eq!(call(word, &cpu, 0), expected, "{word:08x}");
        }
        // The test is on all 64 bits. A value that is negative only as a
        // 32-bit word is not negative, and the reverse.
        for (value, negative) in [
            (0x0000_0000_8000_0000_u64, false),
            (0x0000_0000_ffff_ffff, false),
            (0x7fff_ffff_ffff_ffff, false),
            (0xffff_ffff_0000_0000, true),
            (0x8000_0000_0000_0000, true),
            (0, false),
        ] {
            cpu.gpr[9] = value;
            for (word, when_negative) in [
                (0x0530_03ff, true),  // bltzal t1
                (0x0531_03ff, false), // bgezal t1
                (0x0532_03ff, true),  // bltzall t1
                (0x0533_03ff, false), // bgezall t1
            ] {
                let expected = (negative == when_negative).then_some(0x8000_2000);
                assert_eq!(call(word, &cpu, 0), expected, "{word:08x} {value:016x}");
            }
        }
        // An untaken likely branch leaves no slot.
        cpu.delay_slot = None;
        assert_eq!(call(0x0513_03ff, &cpu, 0), None);
        // A slot left by another transfer is not this word's.
        cpu.delay_slot = Some(DelaySlot {
            branch_pc: VirtualAddress(branch - 4),
            resume_pc: VirtualAddress(0x8000_2000),
        });
        assert_eq!(call(0x0c00_0800, &cpu, 0), None);
        // `bgezal ra` to the word after its slot: taken or not, the slot
        // resumes there. RA before the link decides, not the link itself,
        // which is negative here.
        cpu.delay_slot = slot(branch + 8);
        assert_eq!(call(0x07f1_0001, &cpu, 5), Some(0x8000_1008));
        assert_eq!(call(0x07f1_0001, &cpu, u64::MAX), None);
    }
}
