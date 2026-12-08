// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{CartridgeImage, Machine, PhysicalAddress, VirtualAddress};
use std::fmt;

const CIC_6102_7101_SEED: u8 = 0x3f;
const CIC_6102_7101_CHECKSUM: [u8; 6] = [0xa5, 0x36, 0xc0, 0xf1, 0xd8, 0x59];
const IPL3_ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_a400_0040);
const IPL3_DMEM_START: u32 = 0x0400_0040;
const IPL3_ROM_START: usize = 0x40;
const IPL3_ROM_END: usize = 0x1000;

/// Rejection before the cartridge's boot code can run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ipl3BootError {
    ChecksumMismatch { actual: [u8; 6] },
}

impl fmt::Display for Ipl3BootError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ChecksumMismatch { actual } => {
                formatter.write_str("CIC 6102/7101 IPL2 checksum mismatch (calculated ")?;
                for byte in actual {
                    write!(formatter, "{byte:02x}")?;
                }
                formatter.write_str(")")
            }
        }
    }
}

impl std::error::Error for Ipl3BootError {}

impl Machine {
    /// Authenticate and enter the 6102/7101 IPL3 using the cartridge destination.
    ///
    /// Recognized PAL destinations select the PAL handoff. The default is NTSC,
    /// including homebrew images that explicitly permit any region.
    pub fn start_cartridge_ipl3(cartridge: CartridgeImage) -> Result<Self, Ipl3BootError> {
        let header = cartridge.header();
        let region_free = header.game_code[1..3] == *b"ED" && header.version & 2 != 0;
        let pal_destination = matches!(
            header.game_code[3],
            b'D' | b'F' | b'H' | b'I' | b'L' | b'P' | b'S' | b'U' | b'W' | b'X' | b'Y' | b'Z'
        );
        let television_type = u64::from(region_free || !pal_destination);
        Self::start_6102_7101_ipl3(cartridge, television_type)
    }

    /// Authenticate and enter the cartridge's IPL3 for a cold NTSC CIC-6102 boot.
    ///
    /// Guest time starts at the IPL2 handoff. This implements the checksum and
    /// handoff directly. Later RDRAM initialization still runs as guest code.
    pub fn start_ntsc_6102_ipl3(cartridge: CartridgeImage) -> Result<Self, Ipl3BootError> {
        Self::start_6102_7101_ipl3(cartridge, 1)
    }

    /// Authenticate and enter the cartridge's IPL3 for a cold PAL CIC-7101 boot.
    ///
    /// The seed and IPL2 checksum match CIC-6102. Guest IPL3 sees the PAL
    /// television flag, and device execution continues on the reference profile.
    pub fn start_pal_7101_ipl3(cartridge: CartridgeImage) -> Result<Self, Ipl3BootError> {
        Self::start_6102_7101_ipl3(cartridge, 0)
    }

    fn start_6102_7101_ipl3(
        cartridge: CartridgeImage,
        television_type: u64,
    ) -> Result<Self, Ipl3BootError> {
        let actual = cartridge.ipl2_checksum(CIC_6102_7101_SEED);
        if actual != CIC_6102_7101_CHECKSUM {
            return Err(Ipl3BootError::ChecksumMismatch { actual });
        }

        let mut machine = Self::cartridge_profile(cartridge, IPL3_ENTRY, television_type == 0);
        machine
            .cartridge_si
            .as_mut()
            .expect("cartridge SI")
            .enter_cold_handoff();
        let cartridge = machine.cartridge.as_ref().expect("attached cartridge");
        let rsp = machine.rsp.as_mut().expect("cartridge SP");
        let pi = machine.pi.as_mut().expect("cartridge PI");
        let cop0 = machine.cop0.as_mut().expect("cartridge CPU control");
        let rom = cartridge.bytes();

        let timing = u32::from_be_bytes(rom[..4].try_into().expect("validated header"));
        pi.set_rom_timing(timing);
        for (index, word) in rom[IPL3_ROM_START..IPL3_ROM_END]
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
        {
            let address = PhysicalAddress(IPL3_DMEM_START + index as u32 * 4);
            assert!(rsp.write_local_word(address, u32::from_be_bytes(*word)));
        }

        // IPL1 and IPL2 leave the CPU in the big-endian kernel profile
        // with CU0, CU1, FR and cached KSEG0 enabled.
        cop0.status = 0x3400_0000;
        cop0.config = (cop0.config & !7) | 3;
        // s3..s7 are cartridge, television type, reset type, CIC seed
        // and PIF version. The IPL1 stack points into SP IMEM.
        machine.cpu.gpr[19..24].copy_from_slice(&[
            0,
            television_type,
            0,
            u64::from(CIC_6102_7101_SEED),
            1,
        ]);
        machine.cpu.gpr[29] = 0xffff_ffff_a400_1ff0;
        Ok(machine)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Access, ControllerState, ExecutionExit, RunReport, RunRequest};

    fn handoff_with_probe(program: &[u32]) -> Machine {
        let image = include_bytes!("../tests/fixtures/libdragon-ipl3-compat.z64");
        let mut machine =
            Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(image.to_vec()).unwrap())
                .unwrap();
        install_probe(&mut machine, program);
        machine
    }

    fn install_probe(machine: &mut Machine, program: &[u32]) {
        // Exercise the authenticated handoff's device state with an authored
        // guest probe independent of the remaining libdragon IPL3 code.
        let rsp = machine.rsp.as_mut().unwrap();
        for (index, &word) in program.iter().enumerate() {
            assert!(
                rsp.write_local_word(PhysicalAddress(IPL3_DMEM_START + 4 * index as u32), word)
            );
        }
    }

    fn run_probe(machine: &mut Machine, budget: u64) -> RunReport {
        machine.run(RunRequest {
            stop_at: None,
            instruction_budget: budget,
            event_at: None,
        })
    }

    #[test]
    fn pal_handoff_uses_the_pal_audio_clock() {
        let image = include_bytes!("../tests/fixtures/libdragon-ipl3-compat.z64");
        let mut machine =
            Machine::start_pal_7101_ipl3(CartridgeImage::from_bytes(image.to_vec()).unwrap())
                .unwrap();
        install_probe(
            &mut machine,
            &[
                0x3c08_a450, // lui t0, $a450 (AI)
                0x3c09_a000, // lui t1, $a000 (uncached RAM)
                0x3c0a_1234, // lui t2, $1234
                0x354a_abcd, // ori t2, t2, $abcd
                0xad2a_0200, // sw t2, $200(t1), first stereo frame
                0x340b_044f, // ori t3, zero, 1103
                0xad0b_0010, // sw t3, AI_DACRATE
                0x340b_000f, // ori t3, zero, 15
                0xad0b_0014, // sw t3, AI_BITRATE
                0x340b_0001, // ori t3, zero, 1
                0xad0b_0008, // sw t3, AI_CONTROL
                0x340b_0200, // ori t3, zero, $200
                0xad0b_0000, // sw t3, AI_DRAM_ADDR
                0x340b_0008, // ori t3, zero, 8
                0xad0b_0004, // sw t3, AI_LEN
                0x340b_0001, // ori t3, zero, 1
                0xad0b_0008, // sw t3, AI_CONTROL again while busy
                0x1000_ffff, // beq zero, zero, .
                0,
            ],
        );
        // Ceil(1104 * 93,750,000 / 49,656,530) = 2085.
        assert_eq!(
            run_probe(&mut machine, 15 + 2084),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 15 + 2084
            }
        );
        assert!(machine.audio_samples().is_none());
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        let audio = machine.audio_samples().unwrap();
        assert_eq!(
            (audio.clock_hz, audio.clocks_per_sample),
            (49_656_530, 1104)
        );
        assert_eq!(audio.samples, [[0x1234, -21555]]);
    }

    #[test]
    fn cold_pif_control_word_accepts_libultra_style_boot_termination() {
        // The pinned SM5 boot model clears the post-checksum command, and
        // libultra reads the last word, sets bit 3 and writes it back.
        let mut machine = handoff_with_probe(&[
            0x3c08_bfc0, // lui t0, $bfc0, PIF
            0x3c09_a480, // lui t1, $a480, SI
            0x8d02_07fc, // lw v0, PIF RAM last word
            0x344a_0008, // ori t2, v0, 8
            0xad0a_07fc, // sw t2, PIF RAM last word
            0x8d23_0018, // lw v1, SI_STATUS while write pending
            0x8d04_07fc, // lw a0, PIF control cleared on completion
            0x8d25_0018, // lw a1, SI_STATUS with the completed interrupt
            0xad0a_07fc, // sw t2, second termination command in running mode
        ]);
        assert_eq!(
            run_probe(&mut machine, 5),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 5
            }
        );
        assert_eq!(machine.observe_cpu().register(2), Some(0));
        let mut replay = Machine::new(VirtualAddress(0));
        replay.restore(&machine.snapshot());
        for candidate in [&mut machine, &mut replay] {
            assert_eq!(run_probe(candidate, 3).retired, 3);
            let cpu = candidate.observe_cpu();
            assert_eq!(cpu.register(3), Some(3));
            assert_eq!(cpu.register(4), Some(0));
            assert_eq!(cpu.register(5), Some(0x1000));
            let before = candidate.state_digest();
            assert_eq!(
                run_probe(candidate, 1),
                RunReport {
                    exit: ExecutionExit::UnsupportedAddress {
                        address: VirtualAddress(0xffff_ffff_bfc0_07fc),
                        access: Access::Store,
                    },
                    retired: 0,
                }
            );
            assert_eq!(candidate.state_digest(), before);
        }
        assert_eq!(machine.state_digest(), replay.state_digest());
    }

    #[test]
    fn cold_pif_dma_can_prepare_joybus_as_it_terminates_boot() {
        let probe = [
            0x3c08_a480, // lui t0, $a480, SI
            0x3c09_bfc0, // lui t1, $bfc0, PIF
            0x340a_0200, // ori t2, zero, $200
            0xad0a_0000, // sw t2, SI_DRAM_ADDR
            0x3c0b_1fc0, // lui t3, $1fc0
            0x356b_07c0, // ori t3, t3, $07c0
            0xad0b_0010, // sw t3, WR64B
            0,
            0x8d22_07fc, // lw v0, PIF control word
            0xad00_0018, // acknowledge the WR64B
            0x340a_0280, // ori t2, zero, $280
            0xad0a_0000, // sw t2, SI_DRAM_ADDR
            0xad0b_0004, // sw t3, RD64B
            0,
        ];
        let mut machine = handoff_with_probe(&probe);
        let mut frame = [0; 64];
        frame[..8].copy_from_slice(&[1, 4, 1, 0, 0, 0, 0, 0xfe]);
        frame[63] = 9; // prepare Joybus and terminate boot
        for (offset, byte) in frame.into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(0x200 + offset as u32), byte)
                .unwrap();
        }
        assert!(machine.set_controller(ControllerState {
            buttons: 0x1234,
            x: -28,
            y: 98
        }));
        assert_eq!(run_probe(&mut machine, 9).retired, 9);
        assert_eq!(machine.observe_cpu().register(2), Some(0));
        assert_eq!(machine.last_controller_sample(), None);
        assert_eq!(run_probe(&mut machine, 5).retired, 5);
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(0x283), 4),
            Some(&[0x12, 0x34, 228, 98][..])
        );
        assert_eq!(
            machine.last_controller_sample(),
            Some(crate::GuestTime::from_retired(12))
        );
    }

    #[test]
    fn ipl3_boot_configures_cpu_and_pi_from_the_documented_handoff() {
        let image = include_bytes!("../tests/fixtures/libdragon-ipl3-compat.z64");
        let mut machine =
            Machine::start_ntsc_6102_ipl3(CartridgeImage::from_bytes(image.to_vec()).unwrap())
                .unwrap();
        let cop0 = machine.cop0.unwrap();
        assert_eq!(
            cop0.read_word(12, machine.cpu.time, false),
            Some(0x3400_0000)
        );
        assert_eq!(
            cop0.read_word(16, machine.cpu.time, false),
            Some(0x7006_e463)
        );
        let rsp = machine.rsp.as_ref().unwrap();
        for (address, word) in [
            (0x0400_003c, 0),
            (0x0400_0040, 0x3044_d236),
            (0x0400_0ffc, 0x6560_86b9),
            (0x0400_1000, 0),
        ] {
            assert_eq!(rsp.read_local_word(PhysicalAddress(address)), Some(word));
        }
        let pi = machine.pi.unwrap();
        for (offset, value) in [(0x14, 0x40), (0x18, 0x12), (0x1c, 7), (0x20, 3)] {
            assert_eq!(
                pi.read_word(PhysicalAddress(0x0460_0000 + offset)),
                Some(value)
            );
        }

        let before_load = machine.run(crate::RunRequest {
            stop_at: Some(VirtualAddress(0xffff_ffff_a400_0628)),
            instruction_budget: 4000,
            event_at: None,
        });
        assert_eq!(before_load.exit, crate::ExecutionExit::ReachedPc);
        let ri = machine.ri.unwrap();
        // libdragon's cold path sets AutoCC before the RAC load command.
        assert_eq!(ri.read_word(PhysicalAddress(0x0470_0004)), Some(0x40));
        assert_eq!(ri.read_word(PhysicalAddress(0x0470_000c)), Some(0));
    }
}
