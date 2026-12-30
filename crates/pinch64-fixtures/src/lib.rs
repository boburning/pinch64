// SPDX-License-Identifier: GPL-3.0-or-later

//! Small original guest programs. Keep their instruction encoding independent
//! of the machine and compiler under test. See tools/bench/README.md for the
//! workloads and crates/pinch64-core/tests/fixtures for IPL3 provenance.

mod cpu;
mod rsp;
pub mod seven_zip;
use std::path::Path;

const IPL3: &[u8; 4096] =
    include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");

/// The compatibility IPL3 reads a big-endian length from the header and
/// loads the payload from ROM offset 0x1000 to physical address 0x400.
pub fn image(payload: &[u32]) -> Vec<u8> {
    let size = u32::try_from(std::mem::size_of_val(payload)).expect("fixture exceeds IPL3 length");
    let mut rom = IPL3.to_vec();
    rom[0x10..0x14].copy_from_slice(&size.to_be_bytes());
    rom.extend(payload.iter().flat_map(|word| word.to_be_bytes()));
    rom.resize(rom.len().next_multiple_of(0x1000), 0);
    rom
}

/// A production IPL3 cartridge with one big-endian MIPS ELF32 segment
/// and its entry at the first instruction. Return the ROM payload offset
/// so the native controls can describe exactly which bytes to compile.
pub fn production(words: &[u32], load: u32) -> (Vec<u8>, u32) {
    let half = |value: u16| value.to_be_bytes().to_vec();
    let word = |value: u32| value.to_be_bytes().to_vec();
    let bytes = 4 * words.len() as u32;
    let mut elf = b"\x7fELF\x01\x02\x01\0\0\0\0\0\0\0\0\0".to_vec();
    elf.extend([half(2), half(8), word(1), word(load), word(52), word(0)].concat());
    elf.extend([word(0x2000_0000), half(52), half(32), half(1)].concat());
    elf.extend([half(40), half(0), half(0)].concat());
    elf.extend([word(1), word(128), word(load), word(load), word(bytes)].concat());
    elf.extend([word(bytes), word(7), word(16)].concat());
    elf.resize(128, 0);
    elf.extend(words.iter().flat_map(|word| word.to_be_bytes()));
    let mut rom =
        include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-prod.z64").to_vec();
    rom.resize(rom.len().next_multiple_of(256) + 2 * 256, 0);
    let offset = rom.len() as u32 + 128;
    rom.extend(elf);
    rom.resize(rom.len().next_multiple_of(0x1000), 0);
    (rom, offset)
}

const T0: u32 = 8;
const T1: u32 = 9;
const T2: u32 = 10;
const T3: u32 = 11;
const T4: u32 = 12;
const T5: u32 = 13;
const T6: u32 = 14;
const T7: u32 = 15;
const K0: u32 = 26;
const K1: u32 = 27;
const NOP: u32 = 0;
const ERET: u32 = 0x42000018;
const TLBWI: u32 = 0x42000002;

const fn i_type(op: u32, rs: u32, rt: u32, imm: i32) -> u32 {
    op << 26 | rs << 21 | rt << 16 | (imm as u32 & 0xffff)
}
const fn r_type(rs: u32, rt: u32, rd: u32, shamt: u32, funct: u32) -> u32 {
    rs << 21 | rt << 16 | rd << 11 | shamt << 6 | funct
}
pub const fn lui(rt: u32, imm: i32) -> u32 {
    i_type(0x0F, 0, rt, imm)
}
pub const fn ori(rt: u32, rs: u32, imm: i32) -> u32 {
    i_type(0x0D, rs, rt, imm)
}
pub const fn andi(rt: u32, rs: u32, imm: i32) -> u32 {
    i_type(0x0C, rs, rt, imm)
}
const fn addiu(rt: u32, rs: u32, imm: i32) -> u32 {
    i_type(0x09, rs, rt, imm)
}
const fn lbu(rt: u32, off: i32, rs: u32) -> u32 {
    i_type(0x24, rs, rt, off)
}
const fn sb(rt: u32, off: i32, rs: u32) -> u32 {
    i_type(0x28, rs, rt, off)
}
pub const fn bne(rs: u32, rt: u32, off: i32) -> u32 {
    i_type(0x05, rs, rt, off)
}
pub const fn lw(rt: u32, off: i32, rs: u32) -> u32 {
    i_type(0x23, rs, rt, off)
}
pub const fn sw(rt: u32, off: i32, rs: u32) -> u32 {
    i_type(0x2B, rs, rt, off)
}
const fn beq(rs: u32, rt: u32, off: i32) -> u32 {
    i_type(0x04, rs, rt, off)
}
const fn bltz(rs: u32, off: i32) -> u32 {
    i_type(0x01, rs, 0, off)
}
const fn addu(rd: u32, rs: u32, rt: u32) -> u32 {
    r_type(rs, rt, rd, 0, 0x21)
}
const fn xor(rd: u32, rs: u32, rt: u32) -> u32 {
    r_type(rs, rt, rd, 0, 0x26)
}
const fn sll(rd: u32, rt: u32, sa: u32) -> u32 {
    r_type(0, rt, rd, sa, 0x00)
}
const fn mfc0(rt: u32, rd: u32) -> u32 {
    0x40000000 | rt << 16 | rd << 11
}
const fn bgezal(rs: u32, off: i32) -> u32 {
    i_type(0x01, rs, 0x11, off)
}
const fn and(rd: u32, rs: u32, rt: u32) -> u32 {
    r_type(rs, rt, rd, 0, 0x24)
}
const fn jr(rs: u32) -> u32 {
    r_type(rs, 0, 0, 0, 0x08)
}
const fn mtc0(rt: u32, rd: u32) -> u32 {
    0x40800000 | rt << 16 | rd << 11
}

/// Store a 32-bit constant through T1.
pub fn store(base: u32, off: i32, value: u32) -> [u32; 3] {
    [
        lui(T1, (value >> 16) as i32),
        ori(T1, T1, value as i32),
        sw(T1, off, base),
    ]
}

pub fn branch_back(code: &[u32], target: i32) -> [u32; 2] {
    [beq(0, 0, target - (code.len() as i32 + 1)), NOP]
}

/// libdragon's vi_ntsc_p, 640-wide 16-bit. All guests program the VI
/// before the main loop so cartridge run --fields can count fields.
pub fn program_vi(interrupt_line: Option<u32>) -> Vec<u32> {
    let mut code = vec![lui(T0, 0xA440)];
    for (off, value) in [
        (0x04, 0x100000),
        (0x08, 640),
        (0x14, 0x03E52239),
        (0x18, 0x20D),
        (0x1C, 0xC15),
        (0x20, 0x0C150C15),
        (0x24, 0x006C02EC),
        (0x28, 0x002501FF),
        (0x2C, 0x000E0204),
        (0x30, 0x400),
        (0x34, 0x400),
        (0x00, 0x3302),
    ] {
        code.extend(store(T0, off, value));
        if off == 0x08
            && let Some(line) = interrupt_line
        {
            code.extend(store(T0, 0x0C, line));
        }
    }
    code
}

pub fn compute() -> Vec<u32> {
    cpu::compute_at(&[lui(T2, 0x8020)])
}
pub fn rsp_compute() -> Vec<u32> {
    let mut code = rsp::start_rsp();
    code.extend(compute());
    code
}

pub fn write_roms(out: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(out)?;
    let write = |name: &str, words: Vec<u32>| -> std::io::Result<()> {
        let path = out.join(format!("{name}.z64"));
        std::fs::write(&path, image(&words))?;
        println!("wrote {}", path.display());
        Ok(())
    };
    write("compute", compute())?;
    write("product", cpu::product())?;
    write("weighted", cpu::weighted())?;
    write("palette", cpu::palette())?;
    write("posted", cpu::posted())?;
    write("dma-rows", cpu::dma_rows(false))?;
    write("dma-idle", cpu::dma_rows(true))?;
    write("clock", cpu::clock())?;
    write("deadline", cpu::deadline())?;
    write("enable", cpu::enable())?;
    write("streams", cpu::streams())?;
    write("compare", cpu::compare(false))?;
    write("bc1", cpu::compare(true))?;
    write("filter", cpu::filtered_sum())?;
    write("checked", cpu::checked())?;
    write("odds", cpu::odd_sum(false))?;
    write("odds-sparse", cpu::odd_sum(true))?;
    write("shared-tail", cpu::shared_tail(false))?;
    write("shared-tail-sparse", cpu::shared_tail(true))?;
    write("dot", cpu::dot())?;
    write("scale", cpu::scale())?;
    write("ties", cpu::ties(false))?;
    write("ties-zero", cpu::ties(true))?;
    write("folded", cpu::folded())?;
    write("phases", cpu::phases())?;
    write("ring", cpu::ring(4, false, false, false))?;
    write("lanes", cpu::lanes())?;
    write("mixchain", cpu::mixchain())?;
    write("masked-dot", cpu::masked_dot())?;
    write("replacement", cpu::replacement(false))?;
    write("replacement-alias", cpu::replacement(true))?;
    write("overlay", cpu::overlay(false))?;
    write("overlay-same", cpu::overlay(true))?;
    write("indirect", cpu::indirect(false))?;
    write("indirect-same", cpu::indirect(true))?;
    write("ring-unrolled", cpu::ring(4, false, false, true))?;
    write("ring-next", cpu::ring(4, false, true, false))?;
    write("ring8", cpu::ring(1, false, false, false))?;
    write("ring16", cpu::ring(2, false, false, false))?;
    write("ring64", cpu::ring(8, false, false, false))?;
    write("ring-cop1", cpu::ring(8, true, false, false))?;
    write("mapped", cpu::mapped())?;
    write("tone", cpu::tone(Vec::new()))?;
    write("idle", rsp::idle(false))?;
    write("rsp", rsp::rsp())?;
    write("rsp-compute", rsp_compute())?;
    write("rsp-products", rsp::rsp_products(false))?;
    write("rsp-vector-entry", rsp::rsp_products(true))?;
    write("rsp-sums", rsp::rsp_sums())?;
    write("rsp-select", rsp::rsp_select())?;
    write("rsp-clip", rsp::rsp_clip())?;
    write("rsp-logic", rsp::rsp_logic())?;
    write("rsp-fractional", rsp::rsp_fractional())?;
    write("rsp-transfers", rsp::rsp_transfers())?;
    write("rsp-quad", rsp::rsp_quad())?;
    write("rsp-bytes", rsp::rsp_bytes())?;
    write("rsp-packed", rsp::rsp_packed())?;
    write("rsp-status", rsp::rsp_status())?;
    write("rsp-signal", rsp::rsp_signal())?;
    write("rsp-flag", rsp::rsp_flag())?;
    write("rsp-call", rsp::rsp_call(false))?;
    write("rsp-call-live", rsp::rsp_call(true))?;
    write("calls", cpu::calls(&[]))?;
    write("two-calls", cpu::two_calls())?;
    write("leaves", cpu::leaves())?;
    write("likely", cpu::likely())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(bytes: &[u8], offset: usize) -> u32 {
        u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap())
    }

    #[test]
    fn ipl3_length_excludes_padding() {
        let rom = image(&[0x01234567, 0x89abcdef]);
        assert_eq!(rom.len(), 8192);
        assert_eq!(word(&rom, 0x10), 8);
        assert_eq!(&rom[..0x10], &IPL3[..0x10]);
        assert_eq!(&rom[0x14..4096], &IPL3[0x14..]);
        assert_eq!(word(&rom, 4096), 0x01234567);
        assert_eq!(word(&rom, 4100), 0x89abcdef);
        assert!(rom[4104..].iter().all(|&v| v == 0));
        assert_eq!(image(&[0; 1024]).len(), 8192);
    }

    #[test]
    fn overlay_changes_only_the_pi_source() {
        let mut rom = image(&cpu::overlay(false));
        // BNE ends the page. DMA replaces the slot but retains the return.
        assert_eq!(word(&rom, 0x2bfc), 0x16c0fff5);
        assert_eq!(word(&rom, 0x2c00), 0x26b50001);
        assert_eq!(word(&rom, 0x2c04), 0x03e00008);
        assert_eq!(word(&rom, 0x1400), 0x26b50002);
        assert_eq!(word(&rom, 0x1404), 0x03e00008);
        rom.copy_within(0x2c00..0x2c08, 0x1400);
        assert_eq!(rom, image(&cpu::overlay(true)));
    }

    #[test]
    fn indirect_changes_only_two_destinations() {
        let mut rom = image(&cpu::indirect(false));
        let (a, b, c) = (0x80001fd0, 0x80002fd0, 0x80003fd0);
        for (i, expected) in [a, 1 << 20, b, 1 << 19, a, 1 << 18, c, 1 << 18]
            .into_iter()
            .enumerate()
        {
            assert_eq!(word(&rom, 0x1400 + i * 4), expected);
        }
        for (page, step) in [(0x2000, 5i32), (0x3000, 9), (0x4000, -13)] {
            let offset = 0x1000 + page - 0x400;
            // ADDIU loads the weight twelve words before the branch slot.
            assert_eq!(word(&rom, offset - 48), 0x240d0000 | (step as u32 & 0xffff));
            assert_eq!(word(&rom, offset - 4), 0x1580fff8);
            assert_eq!(word(&rom, offset), 0x024b9021);
        }
        rom.copy_within(0x1400..0x1404, 0x1408);
        rom.copy_within(0x1400..0x1404, 0x1418);
        assert_eq!(rom, image(&cpu::indirect(true)));
    }
}
