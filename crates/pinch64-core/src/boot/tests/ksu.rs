// SPDX-License-Identifier: GPL-3.0-or-later

use super::{run_probe, stall_probe};
use crate::{Access, ExecutionExit, RunReport, VirtualAddress, tlb::TlbOperation};

#[test]
fn reserved_ksu_faults_on_the_cached_kernel_load() {
    // Accu64 ID 1529. Mapped cached code remains executable after MTC0.
    // Only the kernel arm can read the word and reach the marker.
    let mut program = vec![
        0x3c02_6754, // lui v0, $6754
        0x3442_a219, // ori v0, v0, $a219
        0x3c08_801a, // lui t0, $801a
        0x3508_5004, // ori t0, t0, $5004
        0x4089_6000, // mtc0 t1, Status
    ];
    program.extend([0; 8]);
    program.extend([0x8d02_0000, 0x3403_0001]); // lw v0, 0(t0) and ori v1, zero, 1

    for ksu in [0_u32, 0x18] {
        let status = 0x2400_0000 | ksu;
        let mut m = stall_probe(0x0420_0000, &program);
        m.cpu.gpr[9] = u64::from(status);
        let tlb = &mut m.cop0.as_mut().unwrap().tlb;
        assert!(tlb.write_word(0, 31));
        assert!(tlb.write_word(10, 0x0420_0000));
        assert!(tlb.write_word(2, 0x1a)); // PFN 0, C=3, valid
        assert!(tlb.execute(TlbOperation::WriteIndexed));
        m.ram[0x1a5004..0x1a5008].copy_from_slice(&0x913b_5ec7_u32.to_be_bytes());

        let result = run_probe(&mut m, 15);
        let cop0 = m.cop0.as_ref().unwrap();
        if ksu == 0 {
            assert_eq!(result.exit, ExecutionExit::BudgetExhausted);
            assert_eq!(cop0.status, status);
            assert_eq!(m.cpu.gpr[2], 0xffff_ffff_913b_5ec7);
            assert_eq!(m.cpu.gpr[3], 1);
        } else {
            assert_eq!(
                result,
                RunReport {
                    exit: ExecutionExit::AddressErrorDelivered {
                        address: VirtualAddress(0xffff_ffff_801a_5004),
                        access: Access::Load,
                    },
                    retired: 13,
                }
            );
            assert_eq!(cop0.cause & 0x8000_007c, 0x10);
            assert_eq!(cop0.epc, VirtualAddress(0x0420_0034));
            assert_eq!(cop0.bad_vaddr.0 as u32, 0x801a_5004);
            assert_eq!(cop0.status, status | 2);
            assert_eq!(m.cpu.gpr[2], 0x6754_a219);
            assert_eq!(m.cpu.gpr[3], 0);
        }
    }
}
