// SPDX-License-Identifier: GPL-3.0-or-later

//! Read back the actual start image and page deltas with no visitor,
//! renderer, or CPU interpreter producing the expected observations.

mod replay;

use super::*;
use crate::{DelaySlot, VirtualAddress};
use std::sync::{Arc, Mutex};

struct Output(Arc<Mutex<Vec<u8>>>);

impl Write for Output {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn next(input: &mut &[u8]) -> (Position, Entry) {
    let n = u32::from_le_bytes(input.split_off(..4).unwrap().try_into().unwrap());
    postcard::from_bytes(input.split_off(..n as usize).unwrap()).unwrap()
}

#[test]
fn live_slot_and_last_installed_page_survive_the_wire() {
    let mut m = Machine::new(VirtualAddress(0xffff_ffff_8000_1004));
    m.ram = vec![0; 8 << 20].into_boxed_slice();
    m.ram[0x7f_ffff] = 19;
    m.cpu.delay_slot = Some(DelaySlot {
        branch_pc: VirtualAddress(m.cpu.pc.0 - 4),
        resume_pc: VirtualAddress(0xffff_ffff_a123_4560),
    });
    m.cpu.gpr[31] = 0x8877_6655_4433_2211;
    m.hi_lo.hi = 1 << 63;
    m.hi_lo.lo = 1 << 62;
    m.cop1.write_doubleword(9, true, 0x7ff8_0000_0000_0123);
    m.cop2_latch = 1 << 61;
    m.cop0 = Some(Cop0::default());
    let c = m.cop0.as_mut().unwrap();
    c.ll_bit = true;
    c.ll_addr = 123;
    assert!(c.tlb.write_word(10, 0x45));
    m.cpu_stall = Some(CpuStall {
        pending: 11,
        ..Default::default()
    });

    let output = Arc::new(Mutex::new(Vec::new()));
    let mut log = Recorder::new(Box::new(Output(output.clone()))).unwrap();
    let at = Position {
        retired: 543,
        faults: 2,
    };
    log.start(at, &m);
    let cpu = m.cpu;
    m.cpu.delay_slot = None;
    m.cpu.pc = cpu.delay_slot.unwrap().resume_pc;
    m.cpu.gpr[31] = 0;
    m.ram[0x7f_ffff] = 0;
    let later = Position {
        retired: at.retired + 1,
        ..at
    };
    log.checkpoint(later, &m);
    log.checkpoint(later, &m);
    m.ram[0x7f_ffff] = 19;
    log.checkpoint(later, &m);
    let id = log.finish().unwrap();

    let bytes = Arc::try_unwrap(output).unwrap().into_inner().unwrap();
    assert_eq!(id.sha256, <[u8; 32]>::from(Sha256::digest(&bytes)));
    let mut input = &bytes[TAG.len() + 32..];
    let (
        p,
        Entry::Start {
            contract,
            state,
            ram,
        },
    ) = next(&mut input)
    else {
        panic!()
    };
    assert_eq!(contract, id.contract);
    assert_eq!(p, at);
    assert_eq!(ram.as_slice(), m.ram.as_ref());
    assert_eq!(state.cpu, cpu);
    assert_eq!((state.hi_lo.hi, state.hi_lo.lo), (1 << 63, 1 << 62));
    assert_eq!(state.cop1.registers()[9], 0x7ff8_0000_0000_0123);
    assert_eq!(state.cop2_latch, 1 << 61);
    assert!(state.cop0.ll_bit);
    assert_eq!(state.cop0.ll_addr, 123);
    assert_eq!(state.cop0.tlb.read_word(10), Some(0x45));
    assert_eq!(state.stall.pending, 11);
    let page = |last| {
        let mut block = [0; 4096];
        block[4095] = last;
        (0x7f_f000, <[u8; 32]>::from(Sha256::digest(block)))
    };
    for expected in [vec![page(0)], vec![], vec![page(19)]] {
        let (p, Entry::Checkpoint { state, pages, .. }) = next(&mut input) else {
            panic!()
        };
        assert_eq!(p, later);
        assert_eq!(state.cpu, m.cpu);
        assert_eq!(pages, expected);
    }
    assert!(matches!(next(&mut input), (_, Entry::End { .. })));
    assert!(input.is_empty());
}
