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

        let mut machine = Self::cartridge_profile(cartridge, IPL3_ENTRY);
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
