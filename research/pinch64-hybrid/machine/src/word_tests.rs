// SPDX-License-Identifier: GPL-3.0-or-later

//! Exercise the product burst before it can hand a word to Machine::step.
//! This test crate can use the core's private instruction helpers, without
//! adding any research module or API to the ordinary core.

use crate as exact;

#[path = "../../src/kernel_tests/words.rs"]
mod words;
use words::{Sample, State};

// The burst's only imports from its parent are the two cache sizes and
// the cost of a cold fill. All probes start with a cold instruction line.
const DATA_LINES: usize = 512;
const FETCH_LINES: usize = 512;
const LINE_FILL: u32 = 44;
#[path = "../../../../crates/pinch64-core/src/reference/fast/burst.rs"]
mod burst;

fn fast(case: &Sample) -> (bool, State) {
    let mut actual = case.before;
    let mut ram = case.ram();
    let initial = ram;
    let mut pages = vec![burst::NO_READ | burst::NO_WRITE; burst::PAGES];
    for page in 0..ram.len() / 4096 {
        pages[0x80000 + page] = (page as u32) << 12;
    }
    let mut pages: Box<[u32; burst::PAGES]> = pages.try_into().unwrap();
    let mut b = burst::Burst {
        gpr: &mut actual.r,
        fpr: &mut actual.f,
        hi: &mut actual.hi,
        lo: &mut actual.lo,
        cop1: case.cop1,
        full_fpr: case.cop1,
        fast_fp: case.cop1 && actual.fcsr & 0x83 == 0,
        other_mode: case.cop1 && burst::has_other_mode(actual.fcsr),
        computed: None,
        stepped_banks: 0,
        rsp_is_current: false,
        breaks_round: false,
        fcsr: &mut actual.fcsr,
        status: 0,
        write_latch: 0,
        epc: 0,
        returned: false,
        returns_above: i64::MAX,
        interrupt_mask: 0,
        cause: 0,
        pc: actual.pc,
        slot: None,
        ram: &mut ram,
        hidden: &mut [0; 8192],
        written: &mut [0],
        map: &mut pages,
        fill: &mut |_| panic!("unexpected translation"),
        clear: &|_, _, _| true,
        publish: None,
        turn: None,
        rounds: burst::Rounds::new(1),
        fetched: &mut [0; FETCH_LINES],
        data: &mut case.data(),
        unwritten: &mut [[0; 16]; DATA_LINES],
        cached_segment: 4,
        posted: &mut [0; 128],
        posted_old: &mut [[0; 16]; 128],
        posts: &mut 0,
        rsp_runs: false,
        rsp_can_signal: false,
        fills: 0,
        data_fills: 0,
        stalls: 0,
        left: 1,
        count: &|_| panic!("unexpected read of Count"),
    };
    let end = b.run();
    assert_eq!((b.slot, b.publish, b.data_fills), (None, None, 0));
    assert!(b.ram == initial && b.hidden.iter().all(|&x| x == 0) && b.written == [0]);
    let retired = match end {
        burst::End::Time => {
            assert_eq!(b.fills, 1);
            assert_eq!(b.left, -i64::from(LINE_FILL) - b.stalls as i64);
            true
        }
        burst::End::Step => {
            assert_eq!((b.left, b.fills, b.stalls), (1, 0, 0));
            false
        }
        other => panic!("{}: {other:?}", case.name),
    };
    case.check_lines(retired, b.fetched, b.data);
    actual.pc = b.pc;
    (retired, actual)
}

#[test]
fn fast_burst_observes_each_word() {
    let profile = crate::Engine::Fast.timing_profile();
    assert_eq!((profile.name, profile.version), ("fast", 8));
    assert_eq!(profile.costs["line_fill_ticks"], u64::from(LINE_FILL));
    for case in words::samples() {
        // The ordinary debug view has no FPR bank or cache tags. Check
        // those inputs and effects against the same exact CPU here.
        let prefix = ((case.before.pc - words::ENTRY) / 4) as usize;
        let mut m = words::control(&case.program, prefix, case.cop1);
        let holds_line = |m: &crate::Machine| {
            m.dcache
                .as_ref()
                .is_some_and(|d| d.held(crate::PhysicalAddress(0x2010)).is_some())
        };
        let cached = case.data()[1] != 0;
        assert_eq!(holds_line(&m), cached, "{}", case.name);
        assert_eq!(
            *m.cop1.registers_and_fcsr().0,
            case.before.f,
            "{}",
            case.name
        );
        assert!(m.ram.as_ref() == case.ram());
        let _ = words::step(&mut m);
        assert_eq!(holds_line(&m), cached && !case.expected.0, "{}", case.name);
        assert_eq!(
            *m.cop1.registers_and_fcsr().0,
            case.expected.1.f,
            "{}",
            case.name
        );
        assert!(m.ram.as_ref() == case.ram());
        case.compare("Rust fast v8", fast(&case)).unwrap();
    }
}
