// SPDX-License-Identifier: GPL-3.0-or-later

//! Public, synthetic RSP cases. No device or guest clock advances here.

use pinch64_hybrid::rsp::{Burst, Error, Slot};

mod reference;
mod regions;

pub(super) fn machine<T>(check: impl FnOnce(&mut Burst<'_>) -> T) -> T {
    // Two-byte alignment is sufficient for every vector access, even when
    // the host SIMD instructions work with 16-byte quantities.
    #[repr(C, align(16))]
    struct Arrays {
        pad: u16,
        vectors: [[u16; 8]; 32],
        accumulator: [[u16; 8]; 3],
        memory: [u8; 8192],
    }
    let mut arrays = Arrays {
        pad: 0,
        vectors: [[0; 8]; 32],
        accumulator: [[0; 8]; 3],
        memory: [0; 8192],
    };
    check(&mut Burst {
        memory: &mut arrays.memory,
        registers: &mut [0; 32],
        vectors: &mut arrays.vectors,
        accumulator: &mut arrays.accumulator,
        pc: 0,
        slot: None,
        vco: 0,
        vcc: 0,
        vce: 0,
        pending_high: None,
        output_high: 0,
        cop0: [None; 7],
    })
}

pub(super) fn imem(b: &mut Burst<'_>, at: usize, words: &[u32]) {
    for (i, word) in words.iter().enumerate() {
        let start = 4096 + at + i * 4;
        b.memory[start..start + 4].copy_from_slice(&word.to_be_bytes());
    }
}

#[test]
fn a_live_slot_survives_a_refused_word_and_imem_replacement() {
    for (old_link, taken, resume) in [(0xffff_fffe, true, 12), (0, false, 4)] {
        machine(|b| {
            b.pc = 0xffc;
            b.registers[31] = old_link;
            imem(b, 0xffc, &[0x07f0_0003]); // BLTZAL r31,+3
            imem(b, 0, &[0x0c00_0004]); // JAL in a slot
            assert_eq!(b.run(0), Ok(0));
            assert_eq!((b.pc, b.slot, b.registers[31]), (0xffc, None, old_link));
            assert_eq!(b.run(1), Ok(1));
            let slot = Some(Slot { resume, taken });
            assert_eq!((b.pc, b.slot, b.registers[31]), (0, slot, 4));
            assert_eq!(b.run(20), Ok(0));
            assert_eq!((b.pc, b.slot, b.registers[31]), (0, slot, 4));
            imem(b, 0, &[0x27e2_ffff]); // ADDIU r2,r31,-1
            assert_eq!(b.run(1), Ok(1));
            assert_eq!((b.pc, b.slot, b.registers[2]), (resume, None, 3));
        });
    }
}

#[test]
fn jalr_uses_the_old_target_and_the_slot_reads_the_new_link() {
    for split in [false, true] {
        machine(|b| {
            b.registers[1] = 0xffff_f013;
            imem(
                b,
                0,
                &[
                    0x0020_0809, // JALR r1,r1, with the target masked to 0x10
                    0x2422_ffff, // ADDIU r2,r1,-1
                    0x2403_0001, // skipped
                    0x0000_000d, // skipped
                    0x2400_0001, // ADDIU to zero
                    0x0000_000d, // BREAK
                ],
            );
            if split {
                assert_eq!(b.run(1), Ok(1));
                assert_eq!(
                    (b.pc, b.slot),
                    (
                        4,
                        Some(Slot {
                            resume: 16,
                            taken: true
                        })
                    )
                );
            }
            assert_eq!(b.run(u32::MAX), Ok(if split { 2 } else { 3 }));
            assert_eq!((b.pc, b.slot), (20, None));
            assert_eq!(&b.registers[..4], &[0, 8, 7, 0]);
        });
    }
}

#[test]
fn only_stable_register_reads_retire() {
    machine(|b| {
        // MFC0 r1,SP_STATUS followed by a semaphore read into r1.
        imem(b, 0, &[0x4001_2000, 0x4001_3800]);
        b.registers[1] = 99;
        assert_eq!(b.run(2), Ok(0));
        assert_eq!((b.pc, b.registers[1]), (0, 99));
        b.cop0[4] = Some(0x102);
        assert_eq!(b.run(2), Ok(1));
        assert_eq!((b.pc, b.registers[1]), (4, 0x102));
        for word in [
            0x4001_3800, // semaphore
            0x4001_4000, // DPC
            0x4081_2000, // MTC0
            0x0000_000d, // BREAK
            0x4801_0001, // malformed MFC2
            0xe801_6000, // unknown vector store
            0x0020_0800, // SLL with nonzero rs
        ] {
            imem(b, 4, &[word]);
            assert_eq!(b.run(2), Ok(0), "{word:08x}");
            assert_eq!((b.pc, b.registers[1]), (4, 0x102));
            assert_eq!(b.memory[..4096], [0; 4096]);
        }
    });
}

#[test]
fn reject_invalid_fetch_addresses_and_zero_register_before_running() {
    machine(|b| {
        imem(b, 0, &[0x2401_0001]);
        for bad in [1, 0xfff, 0x1000, 0xffff] {
            b.pc = bad;
            assert_eq!(b.run(1), Err(Error::InvalidState));
            b.pc = 0;
            b.slot = Some(Slot {
                resume: bad,
                taken: true,
            });
            assert_eq!(b.run(2), Err(Error::InvalidState));
            b.slot = None;
        }
        b.registers[0] = 9;
        assert_eq!(b.run(1), Err(Error::InvalidState));
        assert_eq!((b.pc, b.registers[1]), (0, 0));
    });
}

#[test]
fn scalar_and_vector_transfers_wrap_dmem_but_only_stores_wrap_registers() {
    machine(|b| {
        b.memory[..4096].fill(0x5a);
        b.registers[2] = 0x80fe_dcba;
        imem(b, 0, &[0xac22_ffff, 0x8423_ffff, 0x9424_ffff, 0x9c25_ffff]);
        assert_eq!(b.run(4), Ok(4));
        assert_eq!(&b.registers[3..6], &[0xffff_80fe, 0x80fe, 0x80fe_dcba]);
        assert_eq!(&b.memory[4094..4096], &[0x5a, 0x80]);
        assert_eq!(&b.memory[..4], &[0xfe, 0xdc, 0xba, 0x5a]);

        b.registers[1] = 3;
        b.registers[2] = 0xabcd_8123;
        b.vectors[2] = [
            0x1011, 0x1213, 0x1415, 0x1617, 0x1819, 0x1a1b, 0x1c1d, 0x1e1f,
        ];
        // LLV, SLV from byte 13 with scaled offset -4. MTC2 and MFC2 at byte 15.
        imem(b, 16, &[0xc822_16ff, 0xe822_16ff, 0x4882_1780, 0x4803_1780]);
        let code = b.memory[4096..].to_vec();
        assert_eq!(b.run(1), Ok(1));
        assert_eq!(&b.vectors[2][6..], &[0x1c80, 0xfedc]);
        assert_eq!(b.run(3), Ok(3));
        assert_eq!(&b.memory[..4], &[0xfe, 0xdc, 0x10, 0x5a]);
        assert_eq!((b.vectors[2][0], b.vectors[2][7]), (0x1011, 0xfe81));
        assert_eq!(b.registers[3], 0xffff_8110);
        assert_eq!(b.memory[4096..], code);
    });
}

#[test]
fn aliased_add_saturates_the_destination_but_keeps_low_accumulator_bits() {
    machine(|b| {
        b.vectors[1] = [0x7fff, 0x8000, 0, 0x7fff, 0x8000, 0xffff, 1, 0];
        b.vectors[2] = [1, 0x5555, 0xffff, 0xaaaa, 0x8000, 0xbbbb, 0x7fff, 0xcccc];
        b.vco = 0xa505;
        b.vcc = 0xf0c3;
        b.vce = 0xab;
        b.accumulator[1] = [0x5a5a; 8];
        imem(b, 0, &[0x4a42_0890, 0x4b40_00dd]); // VADD e2, VSAW low
        assert_eq!(b.run(2), Ok(2));
        assert_eq!(
            b.vectors[2],
            [0x7fff, 0x8001, 0, 0x7ffe, 0x8000, 0x8000, 0x7fff, 0x7fff]
        );
        assert_eq!(
            b.vectors[3],
            [0x8001, 0x8001, 0, 0x7ffe, 0, 0x7fff, 0x8000, 0x7fff]
        );
        assert_eq!(b.accumulator[2], b.vectors[3]);
        assert_eq!(b.accumulator[1], [0x5a5a; 8]);
        assert_eq!((b.vco, b.vcc, b.vce), (0, 0xf0c3, 0xab));
    });
}

#[test]
fn fractional_accumulation_wraps_at_48_bits_before_saturation() {
    for (word, saturated) in [
        (0x4a02_08c8, [0x8000, 0x7fff, 0, 0x7fff]), // VMACF
        (0x4a02_08c9, [0, 0xffff, 0, 0xffff]),      // VMACU
    ] {
        machine(|b| {
            // Add twice the signed product to MAX, 0, -2 and MIN.
            b.vectors[1][..4].copy_from_slice(&[1, 0x8000, 1, 0xffff]);
            b.vectors[2][..4].copy_from_slice(&[1, 0x8000, 1, 1]);
            b.accumulator[0][..4].copy_from_slice(&[0x7fff, 0, 0xffff, 0x8000]);
            b.accumulator[1][..4].copy_from_slice(&[0xffff, 0, 0xffff, 0]);
            b.accumulator[2][..4].copy_from_slice(&[0xffff, 0, 0xfffe, 0]);
            imem(b, 0, &[word]);
            assert_eq!(b.run(1), Ok(1));
            assert_eq!(b.accumulator[0][..4], [0x8000, 0, 0, 0x7fff]);
            assert_eq!(b.accumulator[1][..4], [0, 0x8000, 0, 0xffff]);
            assert_eq!(b.accumulator[2][..4], [1, 0, 0, 0xfffe]);
            assert_eq!(b.vectors[3][..4], saturated);
        });
    }
}

#[test]
fn the_divider_consumes_a_shared_high_half_exactly_once() {
    // Same operands as the public reciprocal cases in core/tests/rsp_reference.rs.
    machine(|b| {
        b.vectors[1] = [0, 1, 2, 0x8000, 0x1234, 0xffff, 0xc000, 0x20];
        b.vectors[2].fill(0xdead);
        imem(b, 0, &[0x4a81_00b0, 0x4a21_08b6, 0x4a41_38b1, 0x4a41_38b1]);
        assert_eq!(b.run(2), Ok(2)); // VRCP followed by VRSQH
        assert_eq!(&b.vectors[2][..2], &[0x09ac, 7]);
        assert_eq!((b.pending_high, b.output_high), (Some(1), 7));
        assert_eq!(b.run(1), Ok(1)); // VRCPL with 0x0001_0002
        assert_eq!(b.vectors[2][7], 0x7fff);
        assert_eq!(b.pending_high, None);
        assert_eq!(b.run(1), Ok(1)); // identical VRCPL with 0x0002
        assert_eq!((b.vectors[2][7], b.output_high), (0xe000, 0x3fff));
        assert_eq!(
            b.accumulator[2],
            [0, 0, 2, 2, 0x1234, 0x1234, 0xc000, 0xc000]
        );
    });
}
