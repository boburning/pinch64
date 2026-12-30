// SPDX-License-Identifier: GPL-3.0-or-later

//! Shared by the portable fallback report and the Linux research compiler.
//! Addresses are aligned and end is exclusive, with no 32-bit wrap.

pub(crate) const KSEG1_RAM_END: u32 = 0xa080_0000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Fetch {
    Direct,
    Mapped,
}

pub(crate) fn fetch(start: u32, end: u64) -> Result<Fetch, &'static str> {
    match start {
        // Sequential exits sign-extend the low PC. At the end of KUSEG
        // that would turn a fault into a valid KSEG0 fetch.
        ..0x8000_0000 if end == 0x8000_0000 => Err("kuseg_end"),
        ..0x8000_0000 if end < 0x8000_0000 => Ok(Fetch::Mapped),
        0xc000_0000.. => Ok(Fetch::Mapped),
        0x8000_0000..0xa000_0000 if end <= 0xa000_0000 => Ok(Fetch::Direct),
        // Only admit the uncached alias of possible installed RDRAM
        // (four 2 MiB chips). Dispatch still checks the actual installation.
        0xa000_0000..0xc000_0000 if end <= u64::from(KSEG1_RAM_END) => Ok(Fetch::Direct),
        0xa000_0000..0xc000_0000 if end <= 0xc000_0000 => Err("kseg1_outside_rdram"),
        _ => Err("segment_crossing"),
    }
}
