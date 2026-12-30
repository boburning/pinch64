// SPDX-License-Identifier: GPL-3.0-or-later

//! The raw context lasts exactly one call. Keep its layout in step with
//! csrc/sem.h, including the optional fallback output.

pub(crate) mod loader;

use super::{Burst, Exit, Interpreter, Native, PAGE, Page, REFUSE, Report};
use std::ffi::c_void;
use std::mem::offset_of;
use std::ptr::{null, null_mut};

macro_rules! context {
    ($($field:ident: $ty:ty,)+) => {
        #[repr(C)]
        struct Ctx {
            $($field: $ty,)+
        }

        const LAYOUT: &[usize] = &[
            size_of::<Ctx>(), align_of::<Ctx>(),
            $(offset_of!(Ctx, $field), size_of::<$ty>(),)+
        ];
    };
}

pub(super) use context;

context! {
    r: *mut u64,
    f: *mut u64,
    hi: *mut u64,
    lo: *mut u64,
    fcsr: *mut u32,
    status: *mut u32,
    write_latch: *mut u64,
    cause: u32,
    stepped_banks: u32,
    ram: *mut u8,
    hidden: *mut u8,
    written: *mut u64,
    map: *mut u32,
    code_pages: *mut u8,
    code_lines: *mut u8,
    pc: u64,
    branch_pc: u64,
    resume_pc: u64,
    left: i64,
    fetched: *mut u32,
    fills: u64,
    fill_cost: i64,
    data: *mut u32,
    unwritten: *mut [u8; 16],
    posted: *mut u32,
    posted_old: *mut [u8; 16],
    posts: *mut u32,
    data_fills: u64,
    data_fill_cost: i64,
    stalls: u64,
    slot: u32,
    cop1: u32,
    fast_fp: u32,
    full: u32,
    cached_segment: u32,
    rsp_runs: u32,
    fill: unsafe extern "C" fn(*mut c_void, u32) -> u32,
    fill_with: *mut c_void,
    clear: unsafe extern "C" fn(*mut c_void, u32, i32) -> i32,
    code_store: Option<unsafe extern "C" fn(*mut c_void, u32, u32)>,
    hot: Option<unsafe extern "C" fn(*mut c_void, u32)>,
    engine: *mut c_void,
    entries: *mut u32,
    heat: *mut u16,
    ram_bytes: u32,
    learn: u32,
    stale: u32,
    publish: u32,
    publish_at: u32,
    publish_store: u32,
    interpreted: u64,
    native: u64,
    native_calls: u64,
    stepped: u64,
    ran: *mut u64,
    found: u32,
    ways: *mut c_void,
    generation: *const u32,
    inexact_missing: u32,
    inexact_reads: u64,
    fallback: *mut [u64; 2],
    fallback_limit: u64,
    fallback_count: u64,
    merge: *mut u32,
}

unsafe extern "C" {
    fn hybrid_layout(layout: *const usize, count: usize) -> i32;
    fn hybrid_interpret(context: *mut Ctx, single: i32) -> i32;
}

fn agrees(layout: &[usize]) -> bool {
    // SAFETY: C checks the length before comparing and retains no pointer.
    unsafe { hybrid_layout(layout.as_ptr(), layout.len()) != 0 }
}

pub(super) fn check_layout() {
    assert!(agrees(LAYOUT), "C and Rust disagree on the CPU context");
}

#[test]
fn checks_every_context_field_against_c() {
    check_layout();
    assert!(!agrees(&LAYOUT[2..]));
    let mut wrong = LAYOUT.to_vec();
    for field in 0..wrong.len() {
        wrong[field] ^= 1;
        assert!(!agrees(&wrong));
        wrong[field] ^= 1;
    }
}

struct Callbacks<'a> {
    bytes: u32,
    filled: &'a mut Vec<u32>,
    fill: &'a mut dyn FnMut(u32) -> Option<Page>,
    clear: &'a dyn Fn(u32, bool) -> bool,
}

unsafe extern "C" fn fill(with: *mut c_void, address: u32) -> u32 {
    // SAFETY: run lends this stack object to C. Calls are synchronous,
    // exclusive, and finish before the next callback.
    let callbacks = unsafe { &mut *with.cast::<Callbacks<'_>>() };
    // The caller stores the answer in the map under this page.
    callbacks.filled.push(address >> 12);
    (callbacks.fill)(address).map_or(REFUSE, |page| page.entry(callbacks.bytes))
}

unsafe extern "C" fn clear(with: *mut c_void, physical: u32, store: i32) -> i32 {
    // SAFETY: same lifetime as fill. All accesses fit one aligned doubleword.
    let callbacks = unsafe { &*with.cast::<Callbacks<'_>>() };
    (callbacks.clear)(physical & !7, store != 0).into()
}

pub(super) fn run(
    cpu: &mut Interpreter,
    b: &mut Burst<'_>,
    output: Option<&mut [[u64; 2]]>,
) -> Report {
    let single = b.single;
    with_context(cpu, b, |c, functions| {
        // The slice is an exclusive borrow for this burst. The interpreter
        // writes two u64s per row, only below this limit. No pointer survives
        // the call and neither dispatch nor the guest can select the buffer.
        if let Some(rows) = output {
            c.fallback = rows.as_mut_ptr();
            c.fallback_limit = rows.len() as u64;
        }
        if let Some(index) = functions
            && !single
        {
            // SAFETY: Same context and buffer guarantees as below. The index
            // and page and line flags belong to this RAM size. No mappings
            // change during the burst.
            return unsafe { index.run(c) };
        }
        // SAFETY: The buffers are disjoint mutable borrows for this call. Only
        // fill supplies entries to the private 2^20-page map. An accessible page
        // fits RAM and its side tables. Aligned widths and partial-word accesses
        // stay within one page. The two 512-entry cache tables are indexed with
        // nine bits. The page and line flags cover all of RAM. Neither C
        // nor a callback retains the context.
        unsafe { hybrid_interpret(c, single.into()) }
    })
}

impl Interpreter {
    /// Retry a known doubleword merge in a matching part after device sync.
    /// On retirement return the start and store length (zero for loads).
    /// The caller owns store visibility and the timing queue.
    pub fn run_merge(&mut self, b: &mut Burst<'_>, lanes: &mut [u32; 2]) -> Report {
        assert!(b.budget == 1 && b.slot.is_none());
        with_context(self, b, |c, functions| {
            c.merge = lanes.as_mut_ptr();
            // SAFETY: Same buffers as run, plus two exclusive output words
            // for the duration of this call. The entry checks its data page.
            unsafe { functions.expect("installed code").run(c) }
        })
    }
}

fn with_context(
    cpu: &mut Interpreter,
    b: &mut Burst<'_>,
    execute: impl FnOnce(&mut Ctx, Option<&loader::Index>) -> i32,
) -> Report {
    let bytes = cpu.bytes as usize;
    assert_eq!(b.ram.len(), bytes);
    assert_eq!(b.hidden.len(), bytes / 2);
    assert_eq!(b.written.len(), (bytes / PAGE).div_ceil(64));
    assert_eq!(b.gpr[0], 0);
    let mut callbacks = Callbacks {
        bytes: cpu.bytes,
        filled: &mut cpu.filled,
        fill: &mut *b.fill,
        clear: b.clear,
    };
    let with = (&raw mut callbacks).cast();
    let (status, write_latch, cause) = match &mut b.interrupts {
        Some(on) => (&raw mut *on.status, &raw mut *on.write_latch, on.cause),
        None => (null_mut(), null_mut(), 0),
    };
    let mut c = Ctx {
        r: b.gpr.as_mut_ptr(),
        f: b.fpr.as_mut_ptr(),
        hi: b.hi,
        lo: b.lo,
        // COP1 enabled, nearest rounding and Inexact exception disabled.
        fast_fp: (b.cop1 && *b.fcsr & (3 | 1 << 7) == 0).into(),
        fcsr: b.fcsr,
        status,
        write_latch,
        cause,
        stepped_banks: 0,
        ram: b.ram.as_mut_ptr(),
        hidden: b.hidden.as_mut_ptr(),
        written: b.written.as_mut_ptr(),
        map: cpu.map.as_mut_ptr(),
        code_pages: cpu.code_pages.as_mut_ptr(),
        code_lines: cpu.code_lines.as_mut_ptr(),
        pc: b.pc,
        branch_pc: b.slot.map_or(0, |(branch, _)| branch),
        resume_pc: b.slot.map_or(0, |(_, resume)| resume),
        left: b.budget.into(),
        fetched: b.fetched.as_mut_ptr(),
        fills: 0,
        fill_cost: b.fill_cost.into(),
        data: b.data.as_mut_ptr(),
        unwritten: b.unwritten.as_mut_ptr(),
        posted: b.posted.as_mut_ptr(),
        posted_old: b.posted_old.as_mut_ptr(),
        posts: b.posts,
        data_fills: 0,
        data_fill_cost: b.data_fill_cost.into(),
        stalls: 0,
        slot: b.slot.is_some().into(),
        cop1: b.cop1.into(),
        full: b.full_fpr.into(),
        cached_segment: b.cached_segment,
        rsp_runs: b.rsp_runs.into(),
        fill,
        fill_with: with,
        clear,
        code_store: None,
        hot: None,
        engine: with,
        entries: null_mut(),
        heat: null_mut(),
        ram_bytes: cpu.bytes,
        learn: 0,
        stale: 0,
        publish: 0,
        publish_at: 0,
        publish_store: 0,
        interpreted: 0,
        native: 0,
        native_calls: 0,
        stepped: 0,
        ran: null_mut(),
        found: 0,
        ways: null_mut(),
        generation: null(),
        inexact_missing: b.inexact_missing.into(),
        inexact_reads: 0,
        fallback: null_mut(),
        fallback_limit: 0,
        fallback_count: 0,
        merge: null_mut(),
    };
    let functions = cpu.functions.as_ref();
    let why = execute(&mut c, functions);
    assert_eq!(c.fallback_count, c.interpreted.min(c.fallback_limit));
    // No retirement credit for a request to step. The scheduler owns it.
    const STEP: i32 = 2;
    let step_inside = why == STEP
        && functions.is_some_and(|code| {
            // SAFETY: The context is still live, with the same mappings as above.
            unsafe { code.covers(&mut c) }
        });
    b.pc = c.pc;
    b.slot = (c.slot != 0).then_some((c.branch_pc, c.resume_pc));
    Report {
        exit: match why {
            1 => Exit::Quantum,
            STEP => Exit::Step,
            3 => Exit::Idle,
            5 => Exit::Publish {
                physical: c.publish_at,
                store: c.publish_store != 0,
            },
            _ => unreachable!("unknown interpreter exit {why}"),
        },
        left: c.left,
        retired: c.interpreted + c.native,
        native: Native {
            calls: c.native_calls,
            retired: c.native,
            by_word: c.stepped,
            step_inside,
        },
        fills: c.fills,
        data_fills: c.data_fills,
        stalls: c.stalls,
        inexact_reads: c.inexact_reads,
        stepped_banks: c.stepped_banks as u8,
    }
}
