// SPDX-License-Identifier: GPL-3.0-or-later

//! Run RSP words with the C semantics in `csrc/rsp.h`.

use crate::rsp_code::{self, RspCode};
use pinch64_core::flat::FlatRsp;
use pinch64_native::rsp::region::Layout;
use std::ffi::c_void;
use std::mem::offset_of;

/// Eight lane masks, as `V` in `csrc/rsp.h`.
#[derive(Clone, Copy, Default)]
#[repr(C, align(16))]
struct Lanes([u16; 8]);

/// `RspCtx` in `csrc/rsp.h`, field for field.
#[repr(C)]
pub(crate) struct Ctx {
    rcp: *const u16,
    rsq: *const u16,
    flags: [Lanes; 5],
    left: i64,
    pc: u32,
    slot: u32,
    resume: u32,
    taken: u32,
    div_pending: u32,
    div_in: u32,
    div_out: u32,
    cop0_known: u32,
    cop0: [u32; 8],
    table: *mut usize,
    engine: *mut c_void,
    native: u64,
}

/// Where generated code finds its context.
pub(crate) const LAYOUT: Layout = {
    const FLAGS: i32 = offset_of!(Ctx, flags) as i32;
    Layout {
        flags: [FLAGS, FLAGS + 16, FLAGS + 32, FLAGS + 48, FLAGS + 64],
        left: offset_of!(Ctx, left) as i32,
        pc: offset_of!(Ctx, pc) as i32,
        slot: offset_of!(Ctx, slot) as i32,
        taken: offset_of!(Ctx, taken) as i32,
        resume: offset_of!(Ctx, resume) as i32,
        known: offset_of!(Ctx, cop0_known) as i32,
        system: offset_of!(Ctx, cop0) as i32,
    }
};

/// `RspRegion` in `csrc/rsp.h`.
pub(crate) type RegionFn =
    unsafe extern "C" fn(*mut Ctx, *mut u8, *mut u32, *mut [u16; 8], *mut [u16; 8]) -> i32;

unsafe extern "C" {
    fn hybrid_rsp_run(
        context: *mut Ctx,
        memory: *mut u8,
        registers: *mut u32,
        vectors: *mut [u16; 8],
        accumulator: *mut [u16; 8],
        find: Option<unsafe extern "C" fn(*mut c_void, u32) -> usize>,
    ) -> i32;
    fn hybrid_rsp_word(
        context: *mut Ctx,
        memory: *mut u8,
        registers: *mut u32,
        vectors: *mut [u16; 8],
        accumulator: *mut [u16; 8],
        word: u32,
    ) -> i32;
    fn hybrid_rsp_flags_in(context: *mut Ctx, vco: u32, vcc: u32, vce: u32);
    fn hybrid_rsp_flags_out(context: *const Ctx, vce: *mut u32) -> u32;
}

/// Run words until none are left or one needs the core. Returns the number
/// that prepared code ran.
pub(crate) fn run(rsp: &mut FlatRsp<'_>, code: Option<&mut RspCode>) -> u64 {
    let (table, engine) = code.map_or((std::ptr::null_mut(), std::ptr::null_mut()), |code| {
        (code.select(rsp.imem, rsp.memory), (&raw mut *code).cast())
    });
    let (pending, output) = rsp.divider.halves();
    let mut cop0 = [0; 8];
    cop0[..7].copy_from_slice(&rsp.cop0);
    let mut context = Ctx {
        rcp: pinch64_core::RECIPROCAL.as_ptr(),
        rsq: pinch64_core::RECIPROCAL_SQUARE_ROOT.as_ptr(),
        flags: [Lanes::default(); 5],
        left: rsp.left.cast_signed(),
        pc: rsp.pc.into(),
        slot: rsp.resume.is_some().into(),
        resume: rsp.resume.unwrap_or(0).into(),
        taken: rsp.taken.into(),
        div_pending: pending.is_some().into(),
        div_in: pending.unwrap_or(0).into(),
        div_out: output.into(),
        cop0_known: 0x7f,
        cop0,
        table,
        engine,
        native: 0,
    };
    let mut vce = 0;
    // SAFETY: every pointer covers the whole array that `rsp.h` indexes, with
    // register numbers below 32 and memory offsets masked to a bank.
    let flags = unsafe {
        hybrid_rsp_flags_in(
            &raw mut context,
            (*rsp.vco).into(),
            (*rsp.vcc).into(),
            (*rsp.vce).into(),
        );
        hybrid_rsp_run(
            &raw mut context,
            rsp.memory.as_mut_ptr(),
            rsp.registers.as_mut_ptr(),
            rsp.vectors.as_mut_ptr(),
            rsp.accumulator.as_mut_ptr(),
            (!engine.is_null()).then_some(rsp_code::find),
        );
        hybrid_rsp_flags_out(&raw const context, &raw mut vce)
    };
    *rsp.vco = flags as u16;
    *rsp.vcc = (flags >> 16) as u16;
    *rsp.vce = vce as u8;
    rsp.divider.set_halves(
        (context.div_pending != 0).then_some(context.div_in as u16),
        context.div_out as u16,
    );
    rsp.pc = context.pc as u16;
    rsp.resume = (context.slot != 0).then_some(context.resume as u16);
    rsp.taken = context.taken != 0;
    rsp.left = context.left.cast_unsigned();
    context.native
}

/// Run one word for generated code with the interpreter's semantics.
///
/// # Safety
/// The pointers must be those that `run` gave the generated code.
pub(crate) unsafe extern "C" fn word(
    context: *mut u8,
    memory: *mut u8,
    registers: *mut u32,
    vectors: *mut [u16; 8],
    accumulator: *mut [u16; 8],
    word: u32,
) -> i32 {
    // SAFETY: as for `run`, of which this is a part.
    unsafe {
        hybrid_rsp_word(
            context.cast(),
            memory,
            registers,
            vectors,
            accumulator,
            word,
        )
    }
}
