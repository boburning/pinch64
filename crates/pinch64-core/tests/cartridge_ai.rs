// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    CartridgeImage, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);
const VECTOR: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0180);
const FIRST_STARTED: u64 = 15;
const SETUP_WORDS: usize = 32;
// DACRATE=1103. Ceil(n * 1104 * 93,750,000 / 48,681,818).
const SAMPLE_TICKS: [u64; 4] = [2127, 4253, 6379, 8505];
const FRAMES: [[i16; 2]; 4] = [[0x1234, -1], [i16::MIN, i16::MAX], [258, -1024], [-2, 1]];

fn program(first: u16, second: u16) -> [u32; SETUP_WORDS] {
    [
        0x3c08_a450, // lui t0, $a450 (AI)
        0x8d0f_002c, // lw t7, mirrored AI_STATUS before programming
        0x3c09_a430, // lui t1, $a430 (MI)
        0x340a_044f, // ori t2, zero, 1103
        0xad0a_0010, // sw t2, AI_DACRATE
        0x340a_000f, // ori t2, zero, 15
        0xad0a_0014, // sw t2, AI_BITRATE
        0x340a_0000 | u32::from(first),
        0xad0a_0000, // sw t2, AI_DRAM_ADDR
        0x340b_0008, // ori t3, zero, 8
        0xad0b_0004, // sw t3, AI_LEN -- submit while gated, interrupt asserts
        0x8d30_0008, // lw s0, MI_INTERRUPT
        0x8d17_000c, // lw s7, AI_STATUS while gated
        0x340a_0001, // ori t2, zero, 1
        0xad0a_0008, // sw t2, AI_CONTROL -- initial PCM clock starts
        0x8d11_000c, // lw s1, AI_STATUS
        0xad00_000c, // sw zero, AI_STATUS -- acknowledge first start
        0x340a_0000 | u32::from(second),
        0xad0a_0000, // sw t2, AI_DRAM_ADDR
        0xad0b_0004, // sw t3, AI_LEN -- queue the second buffer
        0x340c_0001, // ori t4, zero, 1
        0xad0c_0008, // sw t4, AI_CONTROL -- already enabled, preserve phase
        0x8d12_000c, // lw s2, AI_STATUS
        0x8d13_0004, // lw s3, AI_LEN
        0x3c0a_0080, // lui t2, $80 (outside installed RDRAM)
        0xad0a_0000, // sw t2, AI_DRAM_ADDR -- full, ignore
        0xad0b_0004, // sw t3, AI_LEN -- full, ignore
        0x8d34_0008, // lw s4, MI_INTERRUPT
        0x340c_0020, // ori t4, zero, MI mask set AI
        0xad2c_000c, // sw t4, MI_MASK
        0x340c_0401, // ori t4, zero, IM2 | IE
        0x408c_6000, // mtc0 t4, Status
    ]
}

fn put_bytes(machine: &mut Machine, start: u32, contents: impl IntoIterator<Item = u8>) {
    for (offset, byte) in contents.into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(start + offset as u32), byte)
            .unwrap();
    }
}

fn load(first: u16, second: u16, second_physical: u32) -> Machine {
    let mut rom = vec![0; 0x1000 + 4 * (FIRST_STARTED + SAMPLE_TICKS[3] + 2) as usize];
    rom[..4].copy_from_slice(&0x8037_1240u32.to_be_bytes());
    for (dst, word) in rom[0x1000..]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(program(first, second))
    {
        *dst = word.to_be_bytes();
    }
    let handler = [
        0x4015_6800u32, // mfc0 s5, Cause
        0x8d36_0008,    // lw s6, MI_INTERRUPT
        0xad00_000c,    // sw zero, AI_STATUS
        0x4200_0018,    // eret
    ];
    // At the final sample boundary, four earlier retirements belong to
    // the interrupt handler instead of the linear ROM instruction stream.
    let after_last_sample = FIRST_STARTED + SAMPLE_TICKS[3] - handler.len() as u64;
    let at = 0x1000 + 4 * after_last_sample as usize;
    rom[at..at + 4].copy_from_slice(&0x8d10_002cu32.to_be_bytes()); // lw s0, mirrored AI_STATUS
    let cartridge = CartridgeImage::from_bytes(rom).unwrap();
    let mut machine = Machine::load_cartridge_test_program(cartridge, ENTRY).unwrap();
    put_bytes(
        &mut machine,
        0x180,
        handler.into_iter().flat_map(u32::to_be_bytes),
    );
    for (target, frames) in [
        (u32::from(first), &FRAMES[..2]),
        (second_physical, &FRAMES[2..]),
    ] {
        let bytes = frames
            .iter()
            .flatten()
            .flat_map(|sample| sample.to_be_bytes());
        put_bytes(&mut machine, target, bytes);
    }
    machine
}

fn run(machine: &mut Machine, instruction_budget: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at: None,
        instruction_budget,
        event_at: None,
    })
}

fn tick(machine: &mut Machine, target: u64) {
    let retired = target - machine.observe_cpu().time.retired();
    assert_eq!(
        run(machine, retired),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired
        }
    );
}

fn finish(machine: &mut Machine) {
    tick(machine, FIRST_STARTED + SAMPLE_TICKS[0] - 1);
    assert!(machine.audio_samples().is_none());
    tick(machine, FIRST_STARTED + SAMPLE_TICKS[0]);
    assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..1]);
    tick(machine, FIRST_STARTED + SAMPLE_TICKS[1]);
    assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..2]);
    assert_eq!(
        run(machine, 1),
        RunReport {
            exit: ExecutionExit::InterruptDelivered,
            retired: 0
        }
    );
    assert_eq!(machine.observe_cpu().pc, VECTOR);
    let handler_end = FIRST_STARTED + SAMPLE_TICKS[1] + 4;
    tick(machine, handler_end);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(21), Some(0x400));
    assert_eq!(cpu.register(22), Some(4));
    assert_eq!(cpu.pc, VirtualAddress(ENTRY.0 + 4 * (handler_end - 4)));
    tick(machine, FIRST_STARTED + SAMPLE_TICKS[2]);
    assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..3]);
    tick(machine, FIRST_STARTED + SAMPLE_TICKS[3] + 1);
    assert_eq!(machine.observe_cpu().register(16), Some(0x0310_0000));
    let audio = machine.audio_samples().unwrap();
    assert_eq!(
        (audio.clock_hz, audio.clocks_per_sample),
        (48_681_818, 1104)
    );
    assert_eq!(audio.samples, FRAMES);
    assert!(!audio.incomplete);
}

#[test]
fn cartridge_ai_queues_pcm_and_interrupts_on_each_buffer_start_across_restore() {
    let mut machine = load(0x200, 0x300, 0x300);
    tick(&mut machine, SETUP_WORDS as u64);
    let cpu = machine.observe_cpu();
    let status_bits = 0xc310_0001;
    assert_eq!(cpu.register(15).unwrap() as u32 & status_bits, 0x0110_0000);
    assert_eq!(cpu.register(16), Some(4));
    assert_eq!(cpu.register(17).unwrap() as u32 & status_bits, 0x4310_0000);
    assert_eq!(cpu.register(18).unwrap() as u32 & status_bits, 0xc310_0001);
    assert_eq!(cpu.register(23).unwrap() as u32 & status_bits, 0x4110_0000);
    assert_eq!(cpu.register(19), Some(8));
    assert_eq!(cpu.register(20), Some(0));
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    for candidate in [&mut machine, &mut replay] {
        finish(candidate);
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
    let digest = machine.state_digest();
    assert_eq!(machine.take_audio().unwrap().samples, FRAMES);
    assert_eq!(machine.state_digest(), digest);
}

#[test]
fn cartridge_ai_delayed_page_carry_selects_the_next_physical_buffer() {
    let mut machine = load(0x1ff8, 0x2400, 0x4400);
    tick(&mut machine, SETUP_WORDS as u64);
    finish(&mut machine);
}
