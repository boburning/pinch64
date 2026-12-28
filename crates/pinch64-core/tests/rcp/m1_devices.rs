// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    ControllerState, ExecutionExit, GuestTime, Machine, PhysicalAddress, RunRequest, SnapshotError,
    VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
// ceil(3094 clocks/line * 263 lines * 93_750_000 / 48_681_818)
const FIRST_FIELD: u64 = 1_567_042;

// Directive words program real SI, VI and AI registers through the reference CPU.
// Each component has a deliberately small, explicitly prepared RAM region.
fn program() -> (Machine, VirtualAddress) {
    let mut words = Vec::new();
    fn li(words: &mut Vec<u32>, reg: u32, value: u32) {
        words.push(0x3c00_0000 | (reg << 16) | (value >> 16));
        words.push(0x3400_0000 | (reg << 21) | (reg << 16) | (value & 0xffff));
    }
    fn write(words: &mut Vec<u32>, base: u32, offset: u32, value: u32) {
        li(words, 8, value);
        words.push(0xac08_0000 | (base << 21) | offset);
    }

    li(&mut words, 16, 0xa480_0000); // SI
    li(&mut words, 17, 0xa440_0000); // VI
    li(&mut words, 18, 0xa450_0000); // AI
    li(&mut words, 19, 0xa000_2000); // PIF command and RDRAM output buffers
    write(&mut words, 19, 0x00, 0x0104_0100);
    write(&mut words, 19, 0x04, 0x0000_00fe);
    write(&mut words, 19, 0x3c, 1);
    write(&mut words, 16, 0x00, 0x2000);
    write(&mut words, 16, 0x10, 0x1fc0_07c0);
    words.push(0x8e09_0018); // lw t1, SI_STATUS – prior write busy
    write(&mut words, 16, 0x04, 0x1fc0_07c0);
    let pending = VirtualAddress(ENTRY + words.len() as u64 * 4);
    words.push(0x8e0a_0018); // lw t2, SI_STATUS – current read busy
    words.push(0x926b_0003); // lbu t3, 3(s3) – high button byte of SI response
    words.push(0x8e0c_0000); // lw t4, SI_DRAM_ADDR – last word written
    words.push(0x000b_5a00); // sll t3, t3, 8
    words.push(0x356b_0001); // ori t3, t3, 1
    words.push(0xa66b_0010); // sh t3, 16(s3) – pixel 1 changes with input
    li(&mut words, 8, 0x07c1);
    words.push(0xa668_0012); // sh t0, 18(s3) – pixel 2 is green
    write(&mut words, 17, 0x04, 0x2010);
    write(&mut words, 17, 0x08, 2);
    write(&mut words, 17, 0x24, 0x0080_0082);
    write(&mut words, 17, 0x28, 0x0024_0026);
    write(&mut words, 17, 0x00, 0x302);
    write(&mut words, 19, 0x20, 0x1234_edcb);
    write(&mut words, 19, 0x24, 0x8000_7fff);
    write(&mut words, 18, 0x00, 0x2020);
    write(&mut words, 18, 0x10, 1103);
    write(&mut words, 18, 0x08, 1);
    write(&mut words, 18, 0x04, 8);
    let loop_address = ENTRY + words.len() as u64 * 4;
    words.push(0x0800_0000 | (((loop_address as u32) >> 2) & 0x03ff_ffff));
    words.push(0);
    let bytes: Vec<_> = words.iter().flat_map(|word| word.to_be_bytes()).collect();
    let machine =
        Machine::load_m1_program(PhysicalAddress(0x1000), VirtualAddress(ENTRY), &bytes).unwrap();
    (machine, pending)
}

fn run_to_field(machine: &mut Machine) {
    assert_eq!(Machine::m1_nominal_field_rate(), (48_681_818, 3094 * 263));
    let report = machine.run_to_field(2_000_000).unwrap();
    assert_eq!(
        report.exit,
        ExecutionExit::EventDue {
            at: GuestTime::from_ticks(FIRST_FIELD)
        }
    );
}

#[test]
fn an_earlier_m1_restore_can_be_checkpointed_after_a_general_restore() {
    let (mut machine, _) = program();
    let reset = machine.m1_snapshot_bytes().unwrap();
    let initial = machine.snapshot_bytes();
    let request = RunRequest {
        event_at: None,
        stop_at: None,
        instruction_budget: 1,
    };
    assert_eq!(machine.run(request).retired, 1);
    let later = machine.snapshot();
    machine.restore(&later);
    machine.restore_m1_bytes(&reset).unwrap();
    assert!(machine.snapshot_bytes() == initial);
    assert_eq!(machine.run(request).retired, 1);
    let resumed = machine.state_digest();
    machine.restore(&later);
    assert_eq!(machine.state_digest(), resumed);
}

#[test]
fn oversize_snapshots_are_classified_by_their_tag_and_change_nothing() {
    let (mut machine, _) = program();
    let before = machine.m1_snapshot_bytes().unwrap();
    let capacity = machine.m1_snapshot_capacity().unwrap();
    // Not this format at all, whatever its length.
    assert_eq!(
        machine.restore_m1_bytes(&vec![0; capacity + 1]),
        Err(SnapshotError::Incompatible)
    );
    // This format's tag, but longer than any state of this profile.
    let mut tagged = before.clone();
    tagged.resize(capacity + 1, 0);
    assert_eq!(
        machine.restore_m1_bytes(&tagged),
        Err(SnapshotError::InvalidState)
    );
    assert_eq!(machine.m1_snapshot_bytes().unwrap(), before);
}

#[test]
fn guest_devices_sample_input_and_restore_pending_si() {
    let (mut machine, pending) = program();
    let reset = machine.m1_snapshot_bytes().unwrap();
    assert!(reset.len() <= machine.m1_snapshot_capacity().unwrap());
    let mut m0 = Machine::new(VirtualAddress(ENTRY));
    assert_eq!(
        m0.restore_m1_bytes(&reset),
        Err(SnapshotError::Incompatible)
    );
    let first = ControllerState {
        buttons: 0x8000,
        x: -3,
        y: 4,
    };
    assert!(machine.set_controller(first));
    let report = machine.run(RunRequest {
        stop_at: Some(pending),
        instruction_budget: 100,
        event_at: None,
    });
    assert_eq!(report.exit, ExecutionExit::ReachedPc);
    let last_sample = machine.last_controller_sample().unwrap();
    assert_eq!(last_sample.ticks() + 1, machine.observe_cpu().time.ticks());
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(0x2003), 4),
        Some([0, 0, 0, 0].as_slice())
    );
    let snapshot = machine.m1_snapshot_bytes().unwrap();
    run_to_field(&mut machine);
    let first_result = machine.m1_snapshot_bytes().unwrap();
    let frame = machine.video_frame().unwrap().unwrap();
    assert_eq!((frame.width, frame.height), (2, 1));
    assert_eq!(frame.rgba5551_be, [0x80, 1, 7, 0xc1]);
    let audio = machine.audio_samples().unwrap();
    assert_eq!(
        (audio.clock_hz, audio.clocks_per_sample),
        (48_681_818, 1104)
    );
    assert_eq!(audio.samples, [[4660, -4661], [-32768, 32767]]);
    assert_eq!(machine.observe_cpu().register(9), Some(1));
    assert_eq!(machine.observe_cpu().register(10), Some(0x1001));
    assert_eq!(machine.observe_cpu().register(12), Some(0x203c));
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(0x2003), 4),
        Some([0x80, 0, 0xfd, 4].as_slice())
    );
    let first_digest = machine.state_digest();
    assert!(
        machine
            .restore_m1_bytes(&snapshot[..snapshot.len() - 1])
            .is_err()
    );
    assert_eq!(machine.m1_snapshot_bytes().unwrap(), first_result);
    machine.restore_m1_bytes(&snapshot).unwrap();
    run_to_field(&mut machine);
    assert_eq!(machine.m1_snapshot_bytes().unwrap(), first_result);
    let audio = machine.take_audio().unwrap();
    assert_eq!(audio.samples, [[4660, -4661], [-32768, 32767]]);
    assert!(!audio.incomplete);
    assert!(machine.audio_samples().is_none());
    assert_eq!(machine.state_digest(), first_digest);
    machine.restore_m1_bytes(&first_result).unwrap();
    assert_eq!(machine.audio_samples(), Some(&audio));

    machine.restore_m1_bytes(&reset).unwrap();
    run_to_field(&mut machine);
    assert_eq!(
        machine.video_frame().unwrap().unwrap().rgba5551_be,
        [0, 1, 7, 0xc1]
    );
}
