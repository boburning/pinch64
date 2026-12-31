// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, CartridgeImage, ExecutionExit, HIDDEN_RDRAM_POWER_ON, Machine, PhysicalAddress,
    RunReport, RunRequest, VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_b000_1000;
const DESTINATION: PhysicalAddress = PhysicalAddress(0x780);
const DMA_BYTES: usize = 144;
const PAYLOAD_START: usize = 0x1800;

const START: [u32; 16] = [
    0x3c08_a460, // lui t0, $a460 (PI)
    0x3409_0040, // ori t1, zero, $40
    0xad09_0014, // sw t1, PI_BSD_DOM1_LAT(t0)
    0x3409_0012, // ori t1, zero, $12
    0xad09_0018, // sw t1, PI_BSD_DOM1_PWD(t0)
    0x3409_0007, // ori t1, zero, 7
    0xad09_001c, // sw t1, PI_BSD_DOM1_PGS(t0)
    0x3409_0003, // ori t1, zero, 3
    0xad09_0020, // sw t1, PI_BSD_DOM1_RLS(t0)
    0x3409_0780, // ori t1, zero, $780
    0xad09_0000, // sw t1, PI_DRAM_ADDR(t0)
    0x3c09_1000, // lui t1, $1000
    0x3529_1800, // ori t1, t1, $1800
    0xad09_0004, // sw t1, PI_CART_ADDR(t0)
    0x3409_008f, // ori t1, zero, 143
    0xad09_000c, // sw t1, PI_WR_LEN(t0)
];

const WAIT_AND_READ: [u32; 7] = [
    0x8d02_0010, // poll: lw v0, PI_STATUS(t0)
    0x3049_0008, // andi t1, v0, 8
    0x1120_fffd, // beq t1, zero, poll
    0,
    0x8d04_0000, // lw a0, PI_DRAM_ADDR(t0)
    0x8d05_0004, // lw a1, PI_CART_ADDR(t0)
    0x8d06_000c, // lw a2, PI_WR_LEN(t0)
];

fn fixture(words: &[u32]) -> Machine {
    fixture_with_payload(words, &(0..DMA_BYTES as u8).collect::<Vec<_>>())
}

fn fixture_with_payload(words: &[u32], payload: &[u8]) -> Machine {
    fixture_with_header(words, payload, None)
}

fn fixture_with_header(words: &[u32], payload: &[u8], save: Option<u8>) -> Machine {
    let mut image = vec![0; PAYLOAD_START + payload.len()];
    image[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    if let Some(save) = save {
        image[0x3c..0x40].copy_from_slice(&[b'E', b'D', 0, save << 4]);
    }
    for (bytes, word) in image[0x1000..].as_chunks_mut::<4>().0.iter_mut().zip(words) {
        *bytes = word.to_be_bytes();
    }
    image[PAYLOAD_START..].copy_from_slice(payload);
    Machine::load_cartridge_test_program(
        CartridgeImage::from_bytes(image).unwrap(),
        VirtualAddress(ENTRY),
    )
    .unwrap()
}

fn run(machine: &mut Machine, instructions: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at: None,
        instruction_budget: instructions,
        event_at: None,
    })
}

fn complete(machine: &mut Machine, instructions: u64) {
    assert_eq!(
        run(machine, instructions),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: instructions
        }
    );
}

fn start_open_bus(source: u32, destination: u32, length: u32, page_size: u32) -> [u32; 10] {
    let page_register = if (0x1000_0000..0x8000_0000).contains(&source) {
        0xad09_001c // sw t1, PI_BSD_DOM1_PGS(t0)
    } else {
        0xad09_002c // sw t1, PI_BSD_DOM2_PGS(t0)
    };
    [
        0x3c08_a460,             // lui t0, $a460 (PI)
        0x3409_0000 | page_size, // ori t1, zero, page-size code
        page_register,
        0x3409_0000 | destination,       // ori t1, zero, destination
        0xad09_0000,                     // sw t1, PI_DRAM_ADDR(t0)
        0x3c09_0000 | (source >> 16),    // lui t1, source upper
        0x3529_0000 | (source & 0xffff), // ori t1, t1, source lower
        0xad09_0004,                     // sw t1, PI_CART_ADDR(t0)
        0x3409_0000 | (length - 1),      // ori t1, zero, encoded length
        0xad09_000c,                     // sw t1, PI_WR_LEN(t0)
    ]
}

#[test]
fn outbound_pi_transfer_to_an_unselected_device_completes_and_replays() {
    for (source, save) in [
        (0x0800_127e, 1),
        (0x0500_127e, 3),
        (0x2000_127e, 3),
        (0x1f80_127e, 3), // past the mounted image
    ] {
        // RDRAM row remaining: 8, then 128 bytes. The selected domain has 256-byte
        // pages. The two buffers cost 23 and 143 RCP clocks respectively.
        // The second buffer crosses the external page at $1300.
        let mut start = start_open_bus(source, 0x7f8, 136, 6);
        start[9] = 0xad09_0008; // PI_RD_LEN: RDRAM to PI.
        let program = [
            start.as_slice(),
            &WAIT_AND_READ,
            &[
                0x3c09_a430, // lui t1, $a430 (MI)
                0x8d30_0008, // lw s0, MI_INTR(t1)
                0x3409_0002, // ori t1, zero, 2
                0xad09_0010, // sw t1, PI_STATUS (acknowledge PI)
                0x3c09_a430, // lui t1, $a430
                0x8d31_0008, // lw s1, MI_INTR(t1)
                0x8d12_0034, // lw s2, last outbound halfword in both lanes
            ],
        ]
        .concat();
        let mut machine = fixture_with_header(&program, &[], Some(save));
        let contents: [u8; 136] = std::array::from_fn(|index| index as u8 ^ 0xa5);
        for (index, value) in contents.into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(0x7f8 + index as u32), value)
                .unwrap();
        }
        let sram = machine.cartridge_sram_bytes().map(<[u8]>::to_vec);
        let eeprom = machine.cartridge_eeprom_bytes().map(<[u8]>::to_vec);
        complete(&mut machine, start.len() as u64);
        complete(&mut machine, 34);
        assert_eq!(machine.observe_cpu().register(2), Some(1));
        let mut replay = Machine::new(VirtualAddress(0));
        replay.restore(&machine.snapshot());

        for candidate in [&mut machine, &mut replay] {
            complete(candidate, 213); // one tick before the 249-tick deadline
            assert_eq!(candidate.observe_cpu().register(2), Some(1));
            assert_eq!(
                candidate
                    .run(RunRequest {
                        stop_at: Some(VirtualAddress(ENTRY + 4 * program.len() as u64)),
                        instruction_budget: 30,
                        event_at: None,
                    })
                    .exit,
                ExecutionExit::ReachedPc
            );
            let cpu = candidate.observe_cpu();
            for (register, expected) in [
                (2, 8),
                (4, 0x880),
                (5, u64::from(source + 136)),
                (6, 0x7f),
                (16, 0x10),
                (17, 0),
                (18, 0x2322_2322), // [134, 135] XOR 0xa5
            ] {
                assert_eq!(cpu.register(register), Some(expected), "r{register}");
            }
            assert_eq!(
                candidate.observe_bytes(PhysicalAddress(0x7f8), 136),
                Some(contents.as_slice())
            );
            assert_eq!(candidate.cartridge_sram_bytes(), sram.as_deref());
            assert_eq!(candidate.cartridge_eeprom_bytes(), eeprom.as_deref());
        }
        assert_eq!(machine.state_digest(), replay.state_digest());
    }
}

#[test]
fn outbound_pi_to_an_unselected_device_cancels_and_rejects_whole_span_overruns() {
    let mut start = start_open_bus(0x0800_127e, DESTINATION.0, 136, 6);
    start[9] = 0xad09_0008; // PI_RD_LEN.
    let mut program = start.to_vec();
    program.extend([
        0x3409_0001, // ori t1, zero, 1
        0xad09_0010, // sw t1, PI_STATUS (cancel)
    ]);
    program.resize(300, 0);
    program.extend([
        0x8d02_0010, // lw v0, PI_STATUS after all nominal deadlines
        0x3c09_a430, // lui t1, $a430 (MI)
        0x8d23_0008, // lw v1, MI_INTR
    ]);
    let mut machine = fixture(&program);
    complete(&mut machine, program.len() as u64);
    assert_eq!(machine.observe_cpu().register(2), Some(0));
    assert_eq!(machine.observe_cpu().register(3), Some(0));

    for (source, dram) in [(0x0fff_ff80, 0x0000_0780), (0x0800_0100, 0x003f_ff80)] {
        let mut invalid = start_open_bus(source, dram & 0xffff, 136, 6).to_vec();
        invalid[3] = 0x3c09_0000 | (dram >> 16); // lui t1, destination upper
        invalid.insert(4, 0x3529_0000 | (dram & 0xffff)); // ori t1, low half
        *invalid.last_mut().unwrap() = 0xad09_0008;
        let mut machine = fixture(&invalid);
        complete(&mut machine, invalid.len() as u64 - 1);
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(0xffff_ffff_a460_0008),
                    access: Access::Store
                },
                retired: 0
            }
        );
        assert_eq!(machine.state_digest(), before);
    }
}

#[test]
fn absent_disk_pi_dma_uses_the_domain_and_page_layout_of_each_window() {
    for (source, deadline, expected) in [
        // Domain 2: 256-byte pages, one address strobe plus four halfwords,
        // 15 + 4*2 = 23 RCP clocks, rounded to 35 CPU ticks.
        (
            0x0500_127e,
            35,
            [0x12, 0x7e, 0x12, 0x7e, 0x12, 0x7e, 0x12, 0x7e],
        ),
        // Domain 1: four-byte pages, three address strobes plus four
        // halfwords, 3*79 + 4*23 = 329 RCP clocks, rounded to 494 ticks.
        (
            0x0600_127e,
            494,
            [0x12, 0x7e, 0x12, 0x80, 0x12, 0x80, 0x12, 0x84],
        ),
    ] {
        let timing = [
            0x3c08_a460, // lui t0, $a460 (PI)
            0x3409_0040, // ori t1, zero, $40
            0xad09_0014, // sw t1, PI_BSD_DOM1_LAT
            0x3409_0012, // ori t1, zero, $12
            0xad09_0018, // sw t1, PI_BSD_DOM1_PWD
            0xad00_001c, // sw zero, PI_BSD_DOM1_PGS (four-byte pages)
            0x3409_0003, // ori t1, zero, 3
            0xad09_0020, // sw t1, PI_BSD_DOM1_RLS
        ];
        let start = start_open_bus(source, DESTINATION.0, 8, 6);
        let program = [
            timing.as_slice(),
            &start,
            &WAIT_AND_READ,
            &[
                0x3c09_a430, // lui t1, $a430 (MI)
                0x8d30_0008, // lw s0, MI_INTR(t1)
            ],
        ]
        .concat();
        let mut machine = fixture_with_header(&program, &[], Some(3));
        complete(&mut machine, (timing.len() + start.len()) as u64);
        complete(&mut machine, deadline - 2);
        assert_eq!(machine.observe_bytes(DESTINATION, 8), Some(&[0; 8][..]));
        complete(&mut machine, 1);
        assert_eq!(
            machine.observe_bytes(DESTINATION, 8),
            Some(expected.as_slice())
        );
        assert_eq!(
            machine
                .run(RunRequest {
                    stop_at: Some(VirtualAddress(ENTRY + 4 * program.len() as u64)),
                    instruction_budget: 20,
                    event_at: None,
                })
                .exit,
            ExecutionExit::ReachedPc
        );
        let cpu = machine.observe_cpu();
        for (register, expected) in [
            (2, 8),
            (4, 0x788),
            (5, u64::from(source + 8)),
            (6, 0x7f),
            (16, 0x10),
        ] {
            assert_eq!(cpu.register(register), Some(expected), "r{register}");
        }
    }
}

#[test]
fn pi_open_bus_dma_keeps_the_page_latch_across_buffer_commit_and_restore() {
    let start = start_open_bus(0x0800_127e, DESTINATION.0, 137, 6);
    let program = [
        start.as_slice(),
        &WAIT_AND_READ,
        &[
            0x3c09_a430, // lui t1, $a430 (MI)
            0x8d30_0008, // lw s0, MI_INTR(t1)
            0x3409_0002, // ori t1, zero, 2
            0xad09_0010, // sw t1, PI_STATUS (acknowledge PI)
            0x3c09_a430, // lui t1, $a430
            0x8d31_0008, // lw s1, MI_INTR(t1)
        ],
    ]
    .concat();
    let mut machine = fixture(&program);
    complete(&mut machine, start.len() as u64);
    // DOM2 has 256-byte pages and zero LAT/PWD/RLS. First address strobe
    // and 64 halfwords take 143 RCP clocks, rounded to 215 guest ticks.
    complete(&mut machine, 213);
    assert_eq!(machine.observe_bytes(DESTINATION, 138), Some(&[0; 138][..]));
    complete(&mut machine, 1);
    let mut expected = [0; 138];
    for pair in expected[..128].as_chunks_mut::<2>().0 {
        *pair = [0x12, 0x7e];
    }
    assert_eq!(machine.observe_bytes(DESTINATION, 138), Some(&expected[..]));

    let prefix = expected;
    expected[128..].copy_from_slice(&[0x12, 0x7e, 0x13, 0, 0x13, 0, 0x13, 0, 0x13, 0]);
    let snapshot = machine.snapshot();
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&snapshot);
    assert_eq!(machine.state_digest(), replay.state_digest());
    for candidate in [&mut machine, &mut replay] {
        // First tail halfword is still on the initial page. Four more use
        // the address latched at $1300. The extra 25 RCP clocks bring the
        // cumulative deadline to 252 ticks, including the initial issue.
        complete(candidate, 36);
        assert_eq!(candidate.observe_bytes(DESTINATION, 138), Some(&prefix[..]));
        complete(candidate, 1);
        assert_eq!(
            candidate.observe_bytes(DESTINATION, 138),
            Some(&expected[..])
        );
        assert_eq!(
            candidate
                .run(RunRequest {
                    stop_at: Some(VirtualAddress(ENTRY + 4 * program.len() as u64)),
                    instruction_budget: 30,
                    event_at: None
                })
                .exit,
            ExecutionExit::ReachedPc
        );
        let cpu = candidate.observe_cpu();
        for (register, expected) in [
            (2, 8),
            (4, 0x810),
            (5, 0x0800_1308),
            (6, 0x7f),
            (16, 0x10),
            (17, 0),
        ] {
            assert_eq!(cpu.register(register), Some(expected), "r{register}");
        }
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
}

#[test]
fn pi_open_bus_dma_relatches_after_a_discarded_prefix_and_coexists_with_eeprom() {
    // Four bytes are fetched before the RDRAM row boundary, and none
    // are published. The second halfword nevertheless strobes $1300.
    let start = start_open_bus(0x0834_12fe, 0x7fc, 13, 6);
    let program = [start.as_slice(), &WAIT_AND_READ].concat();
    for save in [None, Some(1), Some(2)] {
        let mut machine = fixture_with_header(&program, &[], save);
        let eeprom = machine.cartridge_eeprom_bytes().map(<[u8]>::to_vec);
        machine
            .record_test_write(PhysicalAddress(0x7fc), 0xa5)
            .unwrap();
        let result = machine.run(RunRequest {
            stop_at: Some(VirtualAddress(ENTRY + 4 * program.len() as u64)),
            instruction_budget: 300,
            event_at: None,
        });
        assert_eq!(result.exit, ExecutionExit::ReachedPc);
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(0x7fc), 15),
            Some(
                &[
                    0xa5, 0, 0, 0, 0x13, 0, 0x13, 0, 0x13, 0, 0x13, 0, 0x13, 0, 0
                ][..]
            )
        );
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(4), Some(0x810));
        assert_eq!(cpu.register(5), Some(0x0834_130c));
        assert_eq!(machine.cartridge_eeprom_bytes(), eeprom.as_deref());
    }
}

fn start_rom_open_bus(source: u32, length: u32) -> [u32; 10] {
    let mut start = start_open_bus(source, DESTINATION.0, length, 6);
    start[2] = 0xad09_001c; // sw t1, PI_BSD_DOM1_PGS(t0)
    start
}

#[test]
fn pi_dma_entirely_past_the_mounted_rom_reads_open_bus_through_restore() {
    // Pinch64 preserves the mounted byte length. Start at its first absent
    // halfword and apply the unselected page latch described by pinned ares.
    let start = start_rom_open_bus(0x1000_187e, 138);
    let program = [start.as_slice(), &WAIT_AND_READ].concat();
    let mut machine = fixture_with_payload(&program, &[0xa5; 126]);
    complete(&mut machine, start.len() as u64 + 213);
    assert_eq!(machine.observe_bytes(DESTINATION, 138), Some(&[0; 138][..]));
    let mut hidden = [0; 69];
    assert!(machine.read_hidden_rdram_for_rdp(DESTINATION.0, &mut hidden));
    assert_eq!(hidden, [HIDDEN_RDRAM_POWER_ON; 69]);
    complete(&mut machine, 1);
    assert!(machine.read_hidden_rdram_for_rdp(DESTINATION.0, &mut hidden));
    assert_eq!(hidden[..64], [0; 64]);
    assert_eq!(hidden[64..], [HIDDEN_RDRAM_POWER_ON; 5]);
    let prefix = [0x18, 0x7e].repeat(64);
    assert_eq!(
        machine.observe_bytes(DESTINATION, 128),
        Some(prefix.as_slice())
    );
    let mut expected = prefix;
    expected.extend([0x18, 0x7e, 0x19, 0, 0x19, 0, 0x19, 0, 0x19, 0]);
    let request = RunRequest {
        stop_at: Some(VirtualAddress(ENTRY + 4 * program.len() as u64)),
        instruction_budget: 80,
        event_at: None,
    };
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    let report = machine.run(request);
    assert_eq!(report.exit, ExecutionExit::ReachedPc);
    assert_eq!(replay.run_integer_ir(request).run, report);
    assert_eq!(
        replay.observe_bytes(DESTINATION, 138),
        Some(expected.as_slice())
    );
    assert_eq!(replay.observe_cpu().register(2), Some(8));
    assert_eq!(replay.observe_cpu().register(5), Some(0x1000_1908));
    assert!(replay.read_hidden_rdram_for_rdp(DESTINATION.0, &mut hidden));
    assert_eq!(hidden, [0; 69]);
    assert_eq!(replay.state_digest(), machine.state_digest());
}

#[test]
fn pi_dma_past_image_respects_the_rom_and_is_viewer_responder_boundaries() {
    for (source, length, payload_len) in [
        (0x1000_187e, 2, 127), // One byte of the first halfword still exists.
        (0x1000_187c, 6, 127), // An odd-sized image has no qualified end.
        (0x13fe_fffe, 3, 0),   // Last fetched halfword reaches the IS-Viewer window.
        (0x13ff_0000, 2, 0),   // First halfword belongs to the attached board.
        (0x1fbf_fffe, 3, 0),   // Last fetched halfword leaves the ROM aperture.
    ] {
        let start = start_rom_open_bus(source, length);
        let mut machine = fixture_with_payload(&start, &vec![0xa5; payload_len]);
        machine.attach_is_viewer().unwrap();
        complete(&mut machine, start.len() as u64 - 1);
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(0xffff_ffff_a460_000c),
                    access: Access::Store,
                },
                retired: 0,
            },
            "source {source:#x}"
        );
        assert_eq!(machine.state_digest(), before);
    }

    // RDRAM to PI needs a span that no board answers.
    for source in [
        0x1000_187c, // the image itself
        0x13fe_fffe, // ends in the IS-Viewer window
        0x13ff_0000,
        0x1fbf_fffe, // leaves the ROM aperture
    ] {
        let mut start = start_rom_open_bus(source, 4);
        start[9] = 0xad09_0008; // PI_RD_LEN
        let mut machine = fixture(&start);
        machine.attach_is_viewer().unwrap();
        complete(&mut machine, start.len() as u64 - 1);
        let before = machine.state_digest();
        let report = run(&mut machine, 1);
        assert_eq!(report.retired, 0, "source {source:#x}");
        assert!(matches!(
            report.exit,
            ExecutionExit::UnsupportedAddress {
                access: Access::Store,
                ..
            }
        ));
        assert_eq!(machine.state_digest(), before);
    }

    let start = start_rom_open_bus(0x1400_1234, 2);
    let program = [start.as_slice(), &WAIT_AND_READ].concat();
    let mut machine = fixture_with_payload(&program, &[]);
    machine.attach_is_viewer().unwrap();
    let completion = machine.run(RunRequest {
        stop_at: Some(VirtualAddress(ENTRY + 4 * program.len() as u64)),
        instruction_budget: 120,
        event_at: None,
    });
    assert_eq!(completion.exit, ExecutionExit::ReachedPc);
    assert_eq!(
        machine.observe_bytes(DESTINATION, 2),
        Some(&[0x12, 0x34][..])
    );
}

#[test]
fn pi_dma_straddling_the_image_end_keeps_the_last_rom_halfword_until_the_next_page() {
    // The pinned ares PI bus applied at the image's exact end (ares itself
    // truncates its ROM to a multiple of eight bytes): the ROM selected at
    // the transfer's first strobe answers nothing past the image, so the bus
    // keeps the last halfword the ROM drove; the next page strobe (PGS 6:
    // 256-byte pages) selects no device and latches its address. The image
    // ends at 0x1000_187e.
    let payload: Vec<u8> = (0..126).collect();
    let start = start_rom_open_bus(0x1000_1870, 152);
    let program = [start.as_slice(), &WAIT_AND_READ].concat();
    let mut expected = payload[0x70..].to_vec(); // 14 ROM bytes
    expected.extend([124, 125].repeat(65)); // 0x187e..0x1900
    expected.extend([0x19, 0].repeat(4)); // 0x1900..0x1908
    assert_eq!(expected.len(), 152);
    let request = RunRequest {
        stop_at: Some(VirtualAddress(ENTRY + 4 * program.len() as u64)),
        instruction_budget: 400,
        event_at: None,
    };
    let mut machine = fixture_with_payload(&program, &payload);
    // The 143 cartridge clocks and 95 half ticks of RDRAM service put
    // the first commit at 262 ticks. The second buffer is still in flight.
    complete(&mut machine, start.len() as u64 + 265);
    let first = machine.observe_bytes(DESTINATION, 152).unwrap();
    assert_eq!(first[..128], expected[..128]);
    assert_ne!(
        first[128..],
        expected[128..],
        "the snapshot is mid-transfer"
    );
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    for machine in [&mut machine, &mut replay] {
        assert_eq!(machine.run(request).exit, ExecutionExit::ReachedPc);
        assert_eq!(
            machine.observe_bytes(DESTINATION, 152),
            Some(expected.as_slice())
        );
        assert_eq!(machine.observe_cpu().register(5), Some(0x1000_1908));
    }
    assert_eq!(replay.state_digest(), machine.state_digest());

    // An image that ends exactly at a page boundary: the next page latches
    // its address at once. 16 bytes from 8 before the end of the image.
    let payload: Vec<u8> = (0..0x100).map(|i| i as u8).collect();
    let start = start_rom_open_bus(0x1000_18f8, 16);
    let program = [start.as_slice(), &WAIT_AND_READ].concat();
    let mut machine = fixture_with_payload(&program, &payload);
    assert_eq!(machine.run(request).exit, ExecutionExit::ReachedPc);
    let mut expected = payload[0xf8..].to_vec();
    expected.extend([0x19, 0].repeat(4));
    assert_eq!(
        machine.observe_bytes(DESTINATION, 16),
        Some(expected.as_slice())
    );
}

#[test]
fn pi_dma_leaves_the_zeros_that_the_header_checksum_proves_at_their_end() {
    // The image ends at the odd address 0x1000_1803. Its checksum makes the
    // ROM zeros up to 0x1010_1000, where a page of open bus starts.
    let start = start_rom_open_bus(0x1010_0ff8, 16);
    let program = [start.as_slice(), &WAIT_AND_READ].concat();
    let mut image = vec![0; PAYLOAD_START];
    image[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    // From the Python package ipl3checksum 1.3.1, for CIC 6102/7101.
    image[0x10..0x18].copy_from_slice(&0x4d8e_5ded_5401_a2c5_u64.to_be_bytes());
    for (bytes, word) in image[0x1000..]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(&program)
    {
        *bytes = word.to_be_bytes();
    }
    image.extend([1, 2, 3]);
    let mut machine = Machine::load_cartridge_test_program(
        CartridgeImage::from_bytes(image).unwrap(),
        VirtualAddress(ENTRY),
    )
    .unwrap();
    let report = machine.run(RunRequest {
        stop_at: Some(VirtualAddress(ENTRY + 4 * program.len() as u64)),
        instruction_budget: 400,
        event_at: None,
    });
    assert_eq!(report.exit, ExecutionExit::ReachedPc);
    assert_eq!(
        machine.observe_bytes(DESTINATION, 16),
        Some(&[0, 0, 0, 0, 0, 0, 0, 0, 0x10, 0, 0x10, 0, 0x10, 0, 0x10, 0][..])
    );
}

#[test]
fn pi_dma_past_the_image_end_stops_where_an_is_viewer_board_answers() {
    // An even image ending 0x100 bytes below the IS-Viewer window: a
    // transfer from 16 bytes before its end that reaches the window stops
    // with the board attached and runs without it. An image ending exactly
    // at the window has no unpopulated span to run into.
    for (image_end, source, length, viewer, runs) in [
        (0x13fe_ff00u32, 0x13fe_fef0u32, 0x120u32, true, false),
        (0x13fe_ff00, 0x13fe_fef0, 0x120, false, true),
        (0x13fe_ff00, 0x13fe_fef0, 0x110, true, true),
        (0x13ff_0000, 0x13fe_fff8, 16, true, false),
        (0x13ff_0000, 0x13fe_fff8, 16, false, true),
    ] {
        let start = start_rom_open_bus(source, length);
        let payload = vec![0xa5; (image_end - 0x1000_0000) as usize - PAYLOAD_START];
        let mut machine = fixture_with_payload(&start, &payload);
        if viewer {
            machine.attach_is_viewer().unwrap();
        }
        complete(&mut machine, start.len() as u64 - 1);
        let expected = if runs {
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 1,
            }
        } else {
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(0xffff_ffff_a460_000c),
                    access: Access::Store,
                },
                retired: 0,
            }
        };
        assert_eq!(
            run(&mut machine, 1),
            expected,
            "{source:#x} + {length:#x}, viewer {viewer}"
        );
    }
}

#[test]
fn upper_pi_open_bus_dma_relatches_across_pages_and_stops_at_the_last_halfword() {
    // The empty Domain 1 region spans the 0x20000000 address boundary.
    // The bus latches ff7e for the first page, then zeros for the next.
    for (source, length, first_word, next_word) in [
        (0x1fff_ff7e, 138, [0xff, 0x7e], Some([0, 0])),
        (0x7fff_ff7e, 130, [0xff, 0x7e], None),
    ] {
        let start = start_open_bus(source, DESTINATION.0, length, 6);
        let program = [start.as_slice(), &WAIT_AND_READ].concat();
        let mut machine = fixture_with_header(&program, &[], Some(3));
        let end = VirtualAddress(ENTRY + 4 * program.len() as u64);
        complete(&mut machine, start.len() as u64);
        // With zero timings, the first 128-byte buffer costs 143 RCP
        // clocks and is visible at the 215th CPU tick including issue.
        complete(&mut machine, 213);
        assert_eq!(
            machine.observe_bytes(DESTINATION, length as usize),
            Some(&[0; 138][..length as usize])
        );
        complete(&mut machine, 1);
        let primed: Vec<u8> = first_word.repeat(64);
        assert_eq!(
            machine.observe_bytes(DESTINATION, 128),
            Some(primed.as_slice())
        );
        let mut expected = primed;
        expected.extend(first_word);
        if let Some(word) = next_word {
            expected.extend(word.repeat(4));
        }
        let request = RunRequest {
            stop_at: Some(end),
            instruction_budget: 300,
            event_at: None,
        };
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&machine.snapshot());
        let result = machine.run(request);
        assert_eq!(result.exit, ExecutionExit::ReachedPc);
        assert_eq!(mixed.run_integer_ir(request).run, result);
        assert_eq!(
            mixed.observe_bytes(DESTINATION, length as usize),
            Some(expected.as_slice())
        );
        let cpu = mixed.observe_cpu();
        assert_eq!(cpu.register(2), Some(8));
        let signed_cursor = (source + length) as i32 as i64 as u64;
        assert_eq!(cpu.register(5), Some(signed_cursor));
        assert_eq!(mixed.state_digest(), machine.state_digest());
    }
}

#[test]
fn pi_open_bus_dma_rejects_cross_aperture_and_configured_parallel_save_sources() {
    for (source, length, save) in [
        (0x05ff_fffe, 3, None),    // Mixes two external bus domains.
        (0x07ff_fffe, 3, None),    // Crosses the IPL-to-save aperture.
        (0x0fff_fffe, 3, None),    // Fetched length extends past the save aperture.
        (0x0834_abce, 2, Some(4)), // Outside configured banked SRAM.
        (0x0834_abce, 2, Some(5)), // Outside configured FlashRAM.
        (0x1fcf_fffe, 4, None),    // Crosses from the SI window.
        (0x7fff_fffe, 3, None),    // Rounds to four bytes, past the qualified upper range.
        (0x8000_0000, 2, None),    // No modeled upper PI DMA response.
    ] {
        let start = start_open_bus(source, DESTINATION.0, length, 0);
        let mut machine = fixture_with_header(&start, &[], save);
        complete(&mut machine, start.len() as u64 - 1);
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(0xffff_ffff_a460_000c),
                    access: Access::Store,
                },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), before);
    }
}

#[test]
fn dma_loaded_code_becomes_executable_after_guest_instruction_cache_invalidation() {
    // The PI writes physical RDRAM, while the guest's previously fetched
    // instruction remains cached. Invalidation then lets the CPU fetch the
    // new code, as required when boot software loads a stage into RAM.
    let warm_cache = [
        0x3c0b_7006, // lui t3, $7006
        0x356b_e463, // ori t3, t3, $e463
        0x408b_8000, // mtc0 t3, Config, cached KSEG0
        0x3c0c_8000, // lui t4, $8000
        0x358c_0780, // ori t4, t4, $780 (cached destination)
        0x0180_f809, // jalr ra, t4
        0,           // delay slot
        0x0040_8025, // or s0, v0, zero (initial code)
    ];
    let mut start = START;
    start[14] = 0x3409_000b; // transfer the three replacement instructions
    let transition = [
        0x0180_f809, // jalr ra, t4
        0,
        0x0040_8825, // or s1, v0, zero (still cached)
        0xbd90_0000, // cache Hit_Invalidate_I, 0(t4)
        0x0180_f809, // jalr ra, t4
        0,           // fresh result remains in v0
    ];
    let program = [warm_cache.as_slice(), &start, &WAIT_AND_READ, &transition].concat();
    let old_code = [0x2402_0031_u32, 0x03e0_0008, 0]; // addiu v0, zero, $31; jr ra; nop
    let new_code = [0x2402_0075_u32, 0x03e0_0008, 0]; // addiu v0, zero, $75; jr ra; nop
    let replacement: Vec<_> = new_code.into_iter().flat_map(u32::to_be_bytes).collect();
    let mut machine = fixture_with_payload(&program, &replacement);
    for (offset, byte) in old_code.into_iter().flat_map(u32::to_be_bytes).enumerate() {
        machine
            .record_test_write(PhysicalAddress(DESTINATION.0 + offset as u32), byte)
            .unwrap();
    }
    complete(&mut machine, (warm_cache.len() + 3 + start.len()) as u64);
    assert_eq!(machine.observe_cpu().register(16), Some(0x31));
    assert_eq!(machine.observe_word(DESTINATION), Some(old_code[0]));
    let pending = machine.snapshot();
    let initial = machine.state_digest();
    let mut completed = None;
    for _ in 0..2 {
        let report = machine.run(RunRequest {
            stop_at: Some(VirtualAddress(ENTRY + program.len() as u64 * 4)),
            instruction_budget: 1024,
            event_at: None,
        });
        assert_eq!(report.exit, ExecutionExit::ReachedPc);
        assert_eq!(
            machine.observe_bytes(DESTINATION, replacement.len()),
            Some(&replacement[..])
        );
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(17), Some(0x31)); // cached code before invalidation
        assert_eq!(cpu.register(2), Some(0x75)); // new code after invalidation
        let digest = machine.state_digest();
        assert_eq!(*completed.get_or_insert((report, digest)), (report, digest));
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&pending);
        assert_eq!(machine.state_digest(), initial);
    }
}

#[test]
fn aligned_pi_dma_publishes_blocks_in_order_and_replays_the_pending_tail() {
    // N64brew PI DMA: aligned transfers advance halfword-wise on PI and
    // commit 128-byte internal buffers to RDRAM. The pinned ram780/rom0
    // fixture shows sequential bytes, rounded DRAM address and readback.
    // With DOM1 timing above, nominal cartridge cycles are 79 + 64*23 for
    // the first block and 8*23 for the tail on the same cartridge page.
    // Add 95 half ticks of setup/writeback for the first buffer and 44
    // for the tail, which opens the next RDRAM row. The cumulative deadlines
    // are 2374 and 2672 ticks.
    let program = [
        START.as_slice(),
        &[
            0x8d02_0010, // lw v0, PI_STATUS(t0)
            0x1040_0002, // beq v0, zero, +2
            0x8d04_0040, // lw a0, PI_DRAM_ADDR mirror(t0)
            0x1000_fffc, // beq zero, zero, loop
            0x8d04_0000, // lw a0, PI_DRAM_ADDR(t0)
        ],
    ]
    .concat();
    let mut machine = fixture(&program);
    complete(&mut machine, START.len() as u64);
    assert_eq!(
        machine.observe_bytes(DESTINATION, DMA_BYTES).unwrap(),
        &[0; DMA_BYTES]
    );
    complete(&mut machine, 2372);
    assert_eq!(machine.observe_cpu().register(4), Some(0x780));
    assert_eq!(
        machine.observe_bytes(DESTINATION, DMA_BYTES).unwrap(),
        &[0; DMA_BYTES]
    );
    complete(&mut machine, 1);
    let mut prefix = [0; DMA_BYTES];
    for (byte, value) in prefix[..128].iter_mut().zip(0..) {
        *byte = value;
    }
    assert_eq!(
        machine.observe_bytes(DESTINATION, DMA_BYTES).unwrap(),
        prefix
    );
    assert_eq!(machine.observe_cpu().register(2), Some(1));
    let snapshot = machine.snapshot();
    let saved = machine.state_digest();
    let mut completed_digest = None;
    for _ in 0..2 {
        complete(&mut machine, 3);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(2), Some(1));
        assert_eq!(cpu.register(4), Some(0x800));
        complete(&mut machine, 294);
        assert_eq!(
            machine.observe_bytes(DESTINATION, DMA_BYTES).unwrap(),
            prefix
        );
        complete(&mut machine, 8);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(2), Some(8));
        assert_eq!(cpu.register(4), Some(0x810));
        assert_eq!(
            machine.observe_bytes(DESTINATION, DMA_BYTES).unwrap(),
            (0..144).collect::<Vec<u8>>()
        );
        let digest = machine.state_digest();
        assert_eq!(*completed_digest.get_or_insert(digest), digest);
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), saved);
    }
}

#[test]
fn aligned_pi_dma_duration_delta_matches_console_capture() {
    // Rasky/n64_pi_dma_test at fea460b, data/pidma_ram780_rom0.log.
    // Compare durations within one cartridge page. The differences
    // share fixed polling overhead and cover one extra halfword within
    // a buffer, one across a buffer boundary, and a full additional buffer.
    let elapsed = |length: u32, destination: u32| {
        let mut start = START;
        start[9] = 0x3409_0000 | destination;
        start[14] = 0x3409_0000 | (length - 1);
        let program = [start.as_slice(), &WAIT_AND_READ].concat();
        let mut machine = fixture(&program);
        assert_eq!(
            machine
                .run(RunRequest {
                    stop_at: Some(VirtualAddress(ENTRY + 4 * program.len() as u64)),
                    instruction_budget: 3000,
                    event_at: None,
                })
                .exit,
            ExecutionExit::ReachedPc
        );
        (machine.observe_cpu().time.ticks() / 2) as i64
    };
    for (short, long, expected) in [(6, 8, 12..=28), (128, 130, 22..=53), (16, 144, 1122..=1157)] {
        let delta = elapsed(long, 0x780) - elapsed(short, 0x780);
        assert!(
            expected.contains(&delta),
            "{short} to {long} bytes took {delta} additional Count ticks"
        );
    }
    // ram782_rom0 records 158–166 Count ticks for eight bytes with a
    // masked destination, compared with 158–165 at the aligned address.
    let masked_delta = elapsed(8, 0x782) - elapsed(8, 0x780);
    assert!(
        (-7..=8).contains(&masked_delta),
        "masked transfer took {masked_delta} additional Count ticks"
    );
}

#[test]
fn sp_dma_reads_after_pi_publication_on_a_shared_retirement() {
    const BUFFER: PhysicalAddress = PhysicalAddress(0x300);
    const OLD: [u8; 8] = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88];
    const NEW: [u8; 8] = [0x6a, 0x5b, 0x4c, 0x3d, 0x2e, 0x1f, 0x0a, 0x9b];

    for (sp_lead, expected_dmem) in [
        (0, [0x6a5b_4c3d, 0x2e1f_0a9b]),
        (1, [0x1122_3344, 0x5566_7788]),
    ] {
        let mut program = vec![
            0x3c08_a460, // t0 = PI registers
            0x3c09_a404, // t1 = SP registers
            0x3c0a_a400, // t2 = SP memory
            0x340b_0300, // t3 = shared RDRAM buffer
            0xad0b_0000, // PI_DRAM_ADDR
            0xad2b_0004, // SP_DRAM_ADDR
            0xad20_0000, // SP_MEM_ADDR = DMEM + 0
            0x3c0b_1000,
            0x356b_1800, // t3 = ROM payload
            0xad0b_0004, // PI_CART_ADDR
            0xad00_0014, // Domain 1 LAT = 0
            0xad00_0018, // Domain 1 PWD = 0
            0xad00_001c, // Domain 1 PGS = 0 (four-byte pages)
            0xad00_0020, // Domain 1 RLS = 0
            0x340b_0007, // t3 = eight transfer bytes minus one
            0xad0b_000c, // PI_WR_LEN
        ];
        // The two page starts and four halfwords cost 38 RCP clocks.
        // Setup and writeback add 34 half CPU ticks. The SP beat is due
        // 24 retirements after its start store.
        let pi_publish = program.len() + 73;
        let sp_start = pi_publish - sp_lead - 24;
        program.resize(sp_start - 1, 0);
        program.push(0xad2b_0008); // SP_RD_LEN
        program.resize(pi_publish, 0);
        program.extend([
            0x8d4c_0000, // lw t4, 0(t2): first DMEM word
            0x8d4d_0004, // lw t5, 4(t2): second DMEM word
        ]);

        let mut machine = fixture_with_payload(&program, &NEW);
        for (offset, byte) in OLD.into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(BUFFER.0 + offset as u32), byte)
                .unwrap();
        }
        complete(&mut machine, sp_start as u64);
        assert_eq!(
            machine.observe_bytes(BUFFER, OLD.len()),
            Some(OLD.as_slice())
        );
        let mut replay = Machine::new(VirtualAddress(0));
        replay.restore(&machine.snapshot());

        for candidate in [&mut machine, &mut replay] {
            complete(candidate, (pi_publish - sp_start) as u64);
            assert_eq!(
                candidate.observe_bytes(BUFFER, NEW.len()),
                Some(NEW.as_slice())
            );
            complete(candidate, 2);
            let cpu = candidate.observe_cpu();
            assert_eq!(
                cpu.register(12),
                Some(expected_dmem[0]),
                "SP lead {sp_lead}"
            );
            assert_eq!(
                cpu.register(13),
                Some(expected_dmem[1]),
                "SP lead {sp_lead}"
            );
        }
        assert_eq!(machine.state_digest(), replay.state_digest());
    }
}

#[test]
fn completed_dma_updates_registers_without_snooping_the_cpu_cache() {
    let mut start = START;
    start[14] = 0x3409_008d; // ori t1, zero, 141 (142 bytes, rounds only DRAM)
    let program = [
        &[
            0x400b_8000, // mfc0 t3, Config
            0x396b_0001, // xori t3, t3, 1 (K0=2 to K0=3)
            0x408b_8000, // mtc0 t3, Config
            0,
            0,
            0x3c0a_8000, // lui t2, $8000
            0x354a_0780, // ori t2, t2, $780
            0x8d43_0000, // lw v1, 0(t2), prime the D-cache with zero
        ],
        start.as_slice(),
        &[
            0x8d02_0010, // poll: lw v0, PI_STATUS(t0)
            0x304b_0008, // andi t3, v0, 8
            0x1160_fffd, // beq t3, zero, poll
            0,
            0x8d04_0000, // lw a0, PI_DRAM_ADDR(t0)
            0x8d05_0004, // lw a1, PI_CART_ADDR(t0)
            0x8d06_000c, // lw a2, PI_WR_LEN(t0)
            0x8d47_0000, // lw a3, 0(t2), still cached
            0xbd51_0000, // cache Hit_Invalidate_D, 0(t2)
            0x8d4b_0000, // lw t3, 0(t2), now read the DMA bytes
            0x3409_0002, // ori t1, zero, 2
            0xad09_0010, // sw t1, PI_STATUS(t0), acknowledge interrupt
            0x8d0c_0010, // lw t4, PI_STATUS(t0)
            0x1000_ffff, // beq zero, zero, here
            0,
        ],
    ]
    .concat();
    let mut machine = fixture(&program);
    assert_eq!(
        machine
            .run(RunRequest {
                stop_at: Some(VirtualAddress(ENTRY + 4 * (program.len() - 2) as u64)),
                instruction_budget: 3000,
                event_at: None,
            })
            .exit,
        ExecutionExit::ReachedPc
    );
    let cpu = machine.observe_cpu();
    for (register, expected) in [
        (2, 8),
        (3, 0),
        (4, 0x810),
        (5, 0x1000_188e),
        (6, 0x7f),
        (7, 0),
        (11, 0x0001_0203),
        (12, 0),
    ] {
        assert_eq!(cpu.register(register), Some(expected), "r{register}");
    }
}

#[test]
fn rdram_row_boundary_splits_the_first_block_and_reset_discards_the_tail() {
    let mut start = START;
    start[9] = 0x3409_07f8; // ori t1, zero, $7f8
    let program = [
        start.as_slice(),
        &[
            0x3c0a_a000, // lui t2, $a000
            0x8d43_07f8, // poll: lw v1, $7f8(t2)
            0x1060_fffe, // beq v1, zero, poll
            0,
            0xad00_0014, // sw zero, PI_BSD_DOM1_LAT(t0), ignored while busy
            0x8d02_0010, // lw v0, PI_STATUS(t0)
            0x3409_0001, // ori t1, zero, 1
            0xad09_0010, // sw t1, PI_STATUS(t0), cancel and clear the error
            0x8d0b_0010, // lw t3, PI_STATUS(t0)
            0x8d0c_0014, // lw t4, PI_BSD_DOM1_LAT(t0)
            0x1000_ffff, // beq zero, zero, here
            0,
        ],
    ]
    .concat();
    let mut machine = fixture(&program);
    let destination = PhysicalAddress(0x7f8);
    // Eight bytes to the row boundary. Cartridge time costs 513 half
    // ticks and setup/writeback cost 34, for a deadline of 274 ticks.
    complete(&mut machine, 15 + 273);
    assert_eq!(
        machine.observe_bytes(destination, DMA_BYTES).unwrap(),
        &[0; DMA_BYTES]
    );
    complete(&mut machine, 1);
    let mut expected = [0; DMA_BYTES];
    expected[..8].copy_from_slice(&[0, 1, 2, 3, 4, 5, 6, 7]);
    assert_eq!(
        machine.observe_bytes(destination, DMA_BYTES).unwrap(),
        expected
    );
    complete(&mut machine, 3000);
    assert_eq!(
        machine.observe_bytes(destination, DMA_BYTES).unwrap(),
        expected
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(5));
    assert_eq!(cpu.register(11), Some(0));
    assert_eq!(cpu.register(12), Some(0x40));
}

#[test]
fn unsupported_dma_requests_exit_before_arming_or_publishing() {
    // A ROM request past the image runs on into unpopulated space (see
    // pi_dma_straddling_the_image_end_keeps_the_last_rom_halfword_until_the_next_page).
    for edits in [
        // Destination 0x00400000 is beyond installed RDRAM.
        &[(9, 0x3c09_0040)][..],
        // Source 0xffffff00 for 512 bytes: no ROM, and its end overflows.
        &[(11, 0x3c09_ffff), (12, 0x3529_ff00), (14, 0x3409_01ff)][..],
    ] {
        let mut program = START;
        for &(index, word) in edits {
            program[index] = word;
        }
        let mut machine = fixture(&program);
        complete(&mut machine, 15);
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(0xffff_ffff_a460_000c),
                    access: Access::Store,
                },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), before);
    }
}

fn fixture_with_interrupt_handler(words: &[u32]) -> Machine {
    let handler: [u32; 8] = [
        0x4030_6800, // dmfc0 s0, Cause
        0x4011_7000, // mfc0 s1, EPC
        0x3409_0002, // ori t1, zero, 2
        0xad09_0010, // sw t1, PI_STATUS(t0), acknowledge the PI interrupt
        0x8d52_0008, // lw s2, MI_INTERRUPT(t2)
        0x4013_6800, // mfc0 s3, Cause
        0x4200_0018, // eret
        0,
    ];
    let payload: Vec<_> = handler.into_iter().flat_map(u32::to_be_bytes).collect();
    fixture_with_payload(words, &payload)
}

#[test]
fn pi_completion_can_unmask_into_the_installed_guest_handler_and_replay() {
    // N64brew MI (rev 5753) gives PI its own source bit, independent of
    // the mask. The mask gates CPU Int0 (Cause.IP2, NEC §6.3.6).
    // This guest installs the actual handler through PI before unmasking.
    let mut start = START;
    start[9] = 0x3409_0180; // ori t1, zero, $180 (BEV-clear general vector)
    start[14] = 0x3409_001f; // ori t1, zero, 31 (32 bytes)
    let before = [
        &[
            0x3409_0401, // ori t1, zero, $401 (IM2 | IE)
            0x4089_6000, // mtc0 t1, Status
            0,
        ],
        start.as_slice(),
        &[
            0x3c0a_a430, // lui t2, $a430
            0x8d42_0008, // poll: lw v0, MI_INTERRUPT(t2)
            0x1040_fffe, // beq v0, zero, poll
            0,
            0x8d44_000c, // lw a0, MI_MASK(t2)
            0x4005_6800, // mfc0 a1, Cause
            0x3409_0200, // ori t1, zero, $200 (enable PI in MI_MASK)
        ],
    ]
    .concat();
    let unmask_pc = VirtualAddress(ENTRY + 4 * before.len() as u64);
    let resume_pc = VirtualAddress(unmask_pc.0 + 4);
    let program = [
        before.as_slice(),
        &[
            0xad49_000c, // sw t1, MI_MASK(t2)
            0x3403_dead, // ori v1, zero, $dead (resume here after ERET)
        ],
    ]
    .concat();
    let mut machine = fixture_with_interrupt_handler(&program);
    let stop = |machine: &mut Machine, pc| {
        machine.run(RunRequest {
            stop_at: Some(pc),
            instruction_budget: 1000,
            event_at: None,
        })
    };
    assert_eq!(stop(&mut machine, unmask_pc).exit, ExecutionExit::ReachedPc);
    assert_eq!(
        machine.observe_word(PhysicalAddress(0x180)).unwrap(),
        0x4030_6800
    );
    assert_eq!(machine.observe_cpu().register(2), Some(0x10));
    assert_eq!(machine.observe_cpu().register(4), Some(0));
    assert_eq!(machine.observe_cpu().register(5), Some(0));
    let snapshot = machine.snapshot();
    let mut completed_digest = None;
    for _ in 0..2 {
        assert_eq!(
            run(&mut machine, 2),
            RunReport {
                exit: ExecutionExit::InterruptDelivered,
                retired: 1,
            }
        );
        assert_eq!(
            machine.observe_cpu().pc,
            VirtualAddress(0xffff_ffff_8000_0180)
        );
        assert_eq!(machine.observe_cpu().register(3), Some(0));
        assert_eq!(
            stop(&mut machine, resume_pc),
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: 7,
            }
        );
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(16), Some(0x400));
        assert_eq!(cpu.register(17), Some(resume_pc.0));
        assert_eq!(cpu.register(18), Some(0));
        assert_eq!(cpu.register(19), Some(0));
        complete(&mut machine, 1);
        assert_eq!(machine.observe_cpu().register(3), Some(0xdead));
        let digest = machine.state_digest();
        assert_eq!(*completed_digest.get_or_insert(digest), digest);
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
    }
}

#[test]
fn mi_interrupt_mask_commands_read_back_from_register_mirrors() {
    let program = [
        0x3c0a_a430, // lui t2, $a430
        0x3409_0aaa, // ori t1, zero, $aaa, set all mask bits
        0xad49_001c, // sw t1, MI_MASK mirror(t2)
        0x8d42_000c, // lw v0, MI_MASK(t2)
        0x3409_0111, // ori t1, zero, $111, clear SP, AI and PI
        0xad49_000c, // sw t1, MI_MASK(t2)
        0x8d43_001c, // lw v1, MI_MASK mirror(t2)
        0x8d44_0018, // lw a0, MI_INTERRUPT mirror(t2)
    ];
    let mut machine = fixture(&program);
    complete(&mut machine, program.len() as u64);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(0x3f));
    assert_eq!(cpu.register(3), Some(0x2a));
    assert_eq!(cpu.register(4), Some(0));
}

#[test]
fn unmasked_pi_completion_interrupts_the_pending_branch_slot() {
    let setup = [
        0x3c0a_a430, // lui t2, $a430
        0x3409_0200, // ori t1, zero, $200 (set PI mask)
        0xad49_000c, // sw t1, MI_MASK(t2)
        0x3409_0401, // ori t1, zero, $401 (IM2 | IE)
        0x4089_6000, // mtc0 t1, Status
        0,
    ];
    let mut start = START;
    start[9] = 0x3409_0180; // ori t1, zero, $180 (general vector)
    start[14] = 0x3409_001f; // ori t1, zero, 31 (32 bytes)
    let program = [
        setup.as_slice(),
        start.as_slice(),
        &[
            0,
            0,
            0x1000_ffff, // polling branch to itself
            0,
        ],
    ]
    .concat();
    let branch_pc = VirtualAddress(ENTRY + (setup.len() + START.len() + 2) as u64 * 4);
    let mut machine = fixture_with_interrupt_handler(&program);
    // Cartridge time for 32 bytes is 1341 half ticks. Setup/writeback
    // add 46. The branch retires at the 694-tick completion boundary,
    // so the interrupt reaches its delay slot.
    complete(&mut machine, (setup.len() + START.len() - 1) as u64 + 693);
    assert_eq!(machine.observe_cpu().pc, branch_pc);
    assert_eq!(machine.observe_word(PhysicalAddress(0x180)), Some(0));
    for _ in 0..2 {
        let snapshot = machine.snapshot();
        assert_eq!(
            run(&mut machine, 2),
            RunReport {
                exit: ExecutionExit::InterruptDelivered,
                retired: 1,
            }
        );
        assert_eq!(
            machine.observe_word(PhysicalAddress(0x180)),
            Some(0x4030_6800)
        );
        assert_eq!(
            machine.run(RunRequest {
                stop_at: Some(branch_pc),
                instruction_budget: 10,
                event_at: None,
            }),
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: 7,
            }
        );
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(16), Some(0x8000_0400));
        assert_eq!(cpu.register(17), Some(branch_pc.0));
        assert_eq!(cpu.register(18), Some(0));
        assert_eq!(cpu.register(19), Some(0xffff_ffff_8000_0000));
        machine.restore(&snapshot);
    }
}

#[test]
fn odd_pi_writes_match_hardware_bytes_cursors_and_length_only_followup() {
    // Decoded from rasky/n64_pi_dma_test at fea460b0. Three aligned
    // offsets exercise a shortened first row, the full 128-byte buffer,
    // and the extra byte from a subsequent buffer. The captured test
    // performs a second eight-byte transfer by only writing WR_LEN.
    for (dram, length, written, next_cart, next_dram) in [
        (0x780, 1, 1, 2u32, 0x788),
        (0x780, 125, 125, 126, 0x800),
        (0x780, 127, 128, 128, 0x800),
        (0x780, 129, 130, 130, 0x808),
        (0x788, 119, 119, 120, 0x800),
        (0x788, 121, 122, 122, 0x808),
        (0x7f8, 7, 7, 8, 0x800),
        (0x7f8, 9, 10, 10, 0x808),
    ] {
        let mut start = START;
        start[9] = 0x3409_0000 | dram;
        start[14] = 0x3409_0000 | (length - 1);
        let followup = [
            0x3409_0002, // ori t1, zero, 2
            0xad09_0010, // sw t1, PI_STATUS(t0), acknowledge first completion
            0x3409_0007, // ori t1, zero, 7 (eight bytes)
            0xad09_000c, // sw t1, PI_WR_LEN(t0), keep previous cursors
        ];
        let program = [start.as_slice(), &WAIT_AND_READ, &followup, &WAIT_AND_READ].concat();
        let mut machine = fixture(&program);
        for offset in 0..DMA_BYTES as u32 {
            machine
                .record_test_write(PhysicalAddress(dram + offset), 0xaa)
                .unwrap();
        }
        complete(&mut machine, START.len() as u64);
        let snapshot = machine.snapshot();
        let pending = machine.state_digest();
        let stop_at = |machine: &mut Machine, index| {
            machine.run(RunRequest {
                stop_at: Some(VirtualAddress(ENTRY + index as u64 * 4)),
                instruction_budget: 4000,
                event_at: None,
            })
        };
        let mut expected = [0xaa; DMA_BYTES];
        for (byte, value) in expected[..written as usize].iter_mut().zip(0..) {
            *byte = value;
        }
        for _ in 0..2 {
            assert_eq!(
                stop_at(&mut machine, start.len() + WAIT_AND_READ.len()).exit,
                ExecutionExit::ReachedPc
            );
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.register(4), Some(u64::from(next_dram)));
            assert_eq!(cpu.register(5), Some(0x1000_1800 + u64::from(next_cart)));
            assert_eq!(cpu.register(6), Some(0x7f));
            assert_eq!(
                machine
                    .observe_bytes(PhysicalAddress(dram), DMA_BYTES)
                    .unwrap(),
                expected,
                "first transfer, dst {dram:#x}, len {length}"
            );
            assert_eq!(
                stop_at(&mut machine, program.len()).exit,
                ExecutionExit::ReachedPc
            );
            let mut after_followup = expected;
            let start = (next_dram - dram) as usize;
            for (byte, value) in after_followup[start..start + 8]
                .iter_mut()
                .zip(next_cart as u8..)
            {
                *byte = value;
            }
            assert_eq!(
                machine
                    .observe_bytes(PhysicalAddress(dram), DMA_BYTES)
                    .unwrap(),
                after_followup,
                "length-only followup, dst {dram:#x}, len {length}"
            );
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
            assert_eq!(machine.state_digest(), pending);
        }
    }
}

#[test]
fn odd_pi_request_needs_the_full_last_source_halfword() {
    let mut program = START;
    program[14] = 0x3409_0000; // length one
    let mut machine = fixture_with_payload(&program, &[0x5a]);
    complete(&mut machine, 15);
    let before = machine.state_digest();
    assert_eq!(
        run(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0xffff_ffff_a460_000c),
                access: Access::Store,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.state_digest(), before);
}

#[test]
fn misaligned_pi_dst_matches_captured_masked_bytes_and_buffer_holes() {
    // Independent payload spans from the pinned rasky ram786/ram7fe
    // captures. Each gives the destination offset, ROM offset and length.
    for (dram, length, next_dram, next_cart, readback, spans) in [
        (0x786, 1, 0x788u32, 2u32, 0x79, &[][..]),
        (0x786, 7, 0x788, 8, 0x79, &[(0, 0, 1)][..]),
        (0x786, 121, 0x800, 122, 0x7f, &[(0, 0, 116)][..]),
        (
            0x786,
            123,
            0x808,
            124,
            0x7f,
            &[(0, 0, 116), (122, 122, 2)][..],
        ),
        (
            0x7fe,
            131,
            0x888,
            132,
            0x7f,
            &[(2, 2, 122), (130, 124, 8)][..],
        ),
    ] {
        let mut start = START;
        start[9] = 0x3409_0000 | dram;
        start[14] = 0x3409_0000 | (length - 1);
        let program = [start.as_slice(), &WAIT_AND_READ].concat();
        let mut machine = fixture(&program);
        for offset in 0..DMA_BYTES as u32 {
            machine
                .record_test_write(PhysicalAddress(dram + offset), 0xaa)
                .unwrap();
        }
        complete(&mut machine, start.len() as u64);
        if dram == 0x7fe {
            // The first row carries one fetched halfword, with a 159-tick
            // deadline. Its mask suppresses both bytes before the restore.
            complete(&mut machine, 158);
            assert_eq!(
                machine
                    .observe_bytes(PhysicalAddress(dram), DMA_BYTES)
                    .unwrap(),
                &[0xaa; DMA_BYTES],
            );
        }
        let snapshot = machine.snapshot();
        let digest = machine.state_digest();
        let mut expected = [0xaa; DMA_BYTES];
        for &(offset, rom, bytes) in spans {
            for (target, value) in expected[offset..offset + bytes].iter_mut().zip(rom..) {
                *target = value;
            }
        }
        for _ in 0..2 {
            assert_eq!(
                machine
                    .run(RunRequest {
                        stop_at: Some(VirtualAddress(ENTRY + program.len() as u64 * 4)),
                        instruction_budget: 4000,
                        event_at: None,
                    })
                    .exit,
                ExecutionExit::ReachedPc,
            );
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.register(4), Some(u64::from(next_dram)));
            assert_eq!(cpu.register(5), Some(0x1000_1800 + u64::from(next_cart)));
            assert_eq!(cpu.register(6), Some(readback));
            assert_eq!(
                machine
                    .observe_bytes(PhysicalAddress(dram), DMA_BYTES)
                    .unwrap(),
                expected,
                "dst {dram:#x}, len {length}",
            );
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
            assert_eq!(machine.state_digest(), digest);
        }
    }
}

#[test]
fn misaligned_first_row_does_not_arm_a_transfer_with_an_out_of_ram_tail() {
    // The second request's unadjusted destination plus length fits
    // exactly, but the short-row successor leaves an extra RAM gap.
    for (low_address, length) in [(0xfffe, 4), (0xf7fe, 2050)] {
        let mut start = START;
        start[14] = 0x3409_0000 | (length - 1);
        let program = [
            &start[..9],
            &[0x3c09_003f, 0x3529_0000 | low_address],
            &start[10..],
        ]
        .concat();
        let mut machine = fixture_with_payload(&program, &vec![0; length as usize]);
        complete(&mut machine, (program.len() - 1) as u64);
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(0xffff_ffff_a460_000c),
                    access: Access::Store,
                },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), before);
    }
}

#[test]
fn without_an_is_viewer_board_its_window_is_unpopulated_rom_space() {
    // Retail carts leave 0x13FF0000 empty, so a span may run through it to
    // the end of the ROM aperture. The external page latch takes a new
    // address at 0x13FF0000, a page boundary for any PGS.
    for (source, length, expected) in [
        (0x13fe_fffe, 4, [0xff, 0xfe, 0, 0]),
        (0x13ff_0000, 2, [0, 0, 0, 0]),
        (0x1fbf_fffc, 4, [0xff, 0xfc, 0xff, 0xfc]),
    ] {
        let start = start_rom_open_bus(source, length);
        let program = [start.as_slice(), &WAIT_AND_READ].concat();
        let mut machine = fixture_with_payload(&program, &[]);
        let snapshot = machine.snapshot();
        let request = RunRequest {
            stop_at: Some(VirtualAddress(ENTRY + 4 * program.len() as u64)),
            instruction_budget: 200,
            event_at: None,
        };
        let report = machine.run(request);
        assert_eq!(report.exit, ExecutionExit::ReachedPc, "source {source:#x}");
        let written = &expected[..length as usize];
        assert_eq!(
            machine.observe_bytes(DESTINATION, length as usize),
            Some(written)
        );
        let mut replay = Machine::new(VirtualAddress(0));
        replay.restore(&snapshot);
        assert_eq!(replay.run_integer_ir(request).run, report);
        assert_eq!(replay.state_digest(), machine.state_digest());
    }
    // Leaving the aperture still stops.
    {
        let (source, length) = (0x1fbf_fffe, 3);
        let start = start_rom_open_bus(source, length);
        let mut machine = fixture_with_payload(&start, &[0xa5; 126]);
        complete(&mut machine, start.len() as u64 - 1);
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(0xffff_ffff_a460_000c),
                    access: Access::Store,
                },
                retired: 0,
            },
            "source {source:#x}"
        );
        assert_eq!(machine.state_digest(), before);
    }
}

#[test]
fn pi_data_latch_includes_the_last_fetched_halfword_even_when_discarded() {
    // With DRAM misaligned by two, a five-byte request publishes three
    // bytes. Even a one-byte request still strobes a complete halfword.
    for (length, expected) in [(5, 0x4567_4567), (1, 0x0123_0123)] {
        let start = start_open_bus(0x1000_1800, 0x782, length, 6);
        let program = [start.as_slice(), &WAIT_AND_READ, &[0x8d07_0034]].concat();
        let mut machine = fixture_with_payload(&program, &[1, 0x23, 2, 3, 0x45, 0x67]);
        let report = machine.run(RunRequest {
            stop_at: Some(VirtualAddress(ENTRY + 4 * program.len() as u64)),
            instruction_budget: 300,
            event_at: None,
        });
        assert_eq!(report.exit, ExecutionExit::ReachedPc);
        assert_eq!(machine.observe_cpu().register(7), Some(expected));
        let bytes = if length == 5 { [1, 0x23, 2, 0] } else { [0; 4] };
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(0x782), 4),
            Some(bytes.as_slice())
        );
    }
}
