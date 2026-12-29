// SPDX-License-Identifier: GPL-3.0-or-later

//! The layout of RspState in csrc/rsp.h. SIMD masks stay on the C stack.

use super::{Burst, Error, Report, Slot, tables};
use std::mem::offset_of;

pub(super) mod region;

crate::ffi::context! {
    rcp: *const u16,
    rsq: *const u16,
    pc: u32,
    slot: u32,
    resume: u32,
    taken: u32,
    div_pending: u32,
    div_in: u32,
    div_out: u32,
    vco: u32,
    vcc: u32,
    vce: u32,
    cop0_known: u32,
    cop0: [u32; 7],
}

unsafe extern "C" {
    fn hybrid_rsp_layout(layout: *const usize, count: usize) -> i32;
    fn hybrid_rsp_run(
        context: *mut Ctx,
        memory: *mut u8,
        registers: *mut u32,
        vectors: *mut [u16; 8],
        accumulator: *mut [u16; 8],
        words: u32,
    ) -> u32;
}

fn agrees(layout: &[usize]) -> Result<bool, Error> {
    if !super::supported() {
        return Err(Error::UnsupportedHost);
    }
    // SAFETY: the target instructions are available. C checks the length
    // before comparing the entire slice and retains no pointer.
    Ok(unsafe { hybrid_rsp_layout(layout.as_ptr(), layout.len()) != 0 })
}

#[test]
fn checks_every_context_field_against_c() {
    assert_eq!(agrees(LAYOUT), Ok(true));
    assert_eq!(agrees(&LAYOUT[2..]), Ok(false));
    let mut wrong = LAYOUT.to_vec();
    for field in 0..wrong.len() {
        wrong[field] ^= 1;
        assert_eq!(agrees(&wrong), Ok(false));
        wrong[field] ^= 1;
    }
}

pub(super) fn run(
    b: &mut Burst<'_>,
    words: u32,
    code: Option<&region::Prepared>,
) -> Result<Report, Error> {
    let valid = |pc: u16| pc & !0xffc == 0;
    if !valid(b.pc) || b.slot.is_some_and(|slot| !valid(slot.resume)) || b.registers[0] != 0 {
        return Err(Error::InvalidState);
    }
    assert!(agrees(LAYOUT)?, "C and Rust disagree on the RSP context");
    let mut c = Ctx {
        rcp: tables::RECIPROCAL.as_ptr(),
        rsq: tables::RECIPROCAL_SQUARE_ROOT.as_ptr(),
        pc: b.pc.into(),
        slot: b.slot.is_some().into(),
        resume: b.slot.map_or(0, |s| s.resume.into()),
        taken: b.slot.is_some_and(|s| s.taken).into(),
        div_pending: b.pending_high.is_some().into(),
        div_in: b.pending_high.unwrap_or(0).into(),
        div_out: b.output_high.into(),
        vco: b.vco.into(),
        vcc: b.vcc.into(),
        vce: b.vce.into(),
        cop0_known: 0,
        cop0: [0; 7],
    };
    for (i, value) in b.cop0.iter().enumerate() {
        if let Some(value) = value {
            c.cop0_known |= 1 << i;
            c.cop0[i] = *value;
        }
    }

    let region_words = code.map_or(0, |code| code.enter(b, &mut c, words));
    let left = words - region_words;
    // SAFETY: the checked context and the four distinct borrowed arrays
    // live for this call. Entry and resume PCs are checked IMEM word offsets.
    // C masks subsequent addresses to their banks, registers to 0..32 and
    // divider indices to 0..512. Its vector accesses require only u16 alignment.
    let retired = unsafe {
        hybrid_rsp_run(
            &raw mut c,
            b.memory.as_mut_ptr(),
            b.registers.as_mut_ptr(),
            b.vectors.as_mut_ptr(),
            b.accumulator.as_mut_ptr(),
            left,
        )
    };
    b.pc = c.pc as u16;
    b.slot = (c.slot != 0).then_some(Slot {
        resume: c.resume as u16,
        taken: c.taken != 0,
    });
    b.pending_high = (c.div_pending != 0).then_some(c.div_in as u16);
    b.output_high = c.div_out as u16;
    b.vco = c.vco as u16;
    b.vcc = c.vcc as u16;
    b.vce = c.vce as u8;
    Ok(Report {
        retired: region_words + retired,
        region_words,
    })
}
