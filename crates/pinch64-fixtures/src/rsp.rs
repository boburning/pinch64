// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

// Scalar, DMEM and vector work repeat from IMEM 0.
const RSP_LOOP: &[u32] = &[
    addiu(T0, T0, 1),
    sw(T0, 0, 0),
    lw(T1, 4, 0),
    0x4A020850, // vadd $v1, $v1, $v2
    0x4A0418D0, // vadd $v3, $v3, $v4
    addu(T2, T1, T0),
    xor(T3, T2, T0),
    0x08000000, // j 0
    NOP,
];
pub(super) fn load_rsp(words: &[u32]) -> Vec<u32> {
    let mut code = vec![lui(T0, 0xA400)]; // SP DMEM; IMEM is at 0x1000
    for (i, word) in (0..).zip(words.iter().copied()) {
        code.extend(store(T0, 0x1000 + 4 * i, word));
    }
    code
}

pub(super) fn start_rsp() -> Vec<u32> {
    let mut code = load_rsp(RSP_LOOP);
    code.extend([lui(T0, 0xA408), sw(0, 0, T0)]); // SP_PC = 0
    code.push(lui(T0, 0xA404));
    code.extend(store(T0, 0x10, 0x5)); // SP_STATUS: clear halt and broke
    code
}

pub(super) fn rsp() -> Vec<u32> {
    cpu::tone(start_rsp())
}

fn cpu_sum(offset: i32) -> Vec<u32> {
    // Sum 1 through 4096 during the task and publish a CPU result beside
    // the RSP output so a combined run can exercise both compilers.
    vec![
        addiu(T6, 0, 0),
        addiu(T7, 0, 4096),
        addu(T6, T6, T7),
        addiu(T7, T7, -1),
        bne(T7, 0, -3),
        NOP,
        sw(T6, offset, T4),
    ]
}

pub(super) fn rsp_signal() -> Vec<u32> {
    // SIG0 holds the RSP in the loop. The BNE tests the old r9 before
    // its slot samples SP_STATUS for the next AND.
    let task = vec![
        ori(T0, 0, 0x80),
        mfc0(T1, 4),
        sw(T1, 0, 0),
        and(T1, T1, T0),
        bne(T1, 0, -2),
        mfc0(T1, 4),
        sw(T1, 4, 0),
        0x0000000D, // BREAK
    ];
    let prime = store(T3, 0x10, 0x0C00); // set SIG0, clear SIG1
    let mut code = program_vi(None);
    code.extend(load_rsp(&task));
    code.push(lui(T3, 0xA404));
    code.extend(prime);
    // After the sum, clear SIG0 and set SIG1 without stopping the RSP.
    let mut work = cpu_sum(12);
    work.extend(store(T3, 0x10, 0x1200));
    let mut output = vec![
        lw(T6, 0, T0),
        sw(T6, 0, T4),
        lw(T7, 4, T0),
        sw(T7, 4, T4),
        sw(T1, 8, T4),
    ];
    output.extend(prime);
    repeat_rsp(code, &output, None, &work)
}

pub(super) fn rsp_status() -> Vec<u32> {
    // Count to 1,024 in DMEM with vector work between the stores.
    let task = vec![
        addiu(T0, 0, 1024),
        addiu(T1, 0, 0),
        addiu(T1, T1, 1),
        sw(T1, 0, 0),
        0x4A020850,
        0x4A0418D0, // vadd, vadd
        addiu(T0, T0, -1),
        bne(T0, 0, -6),
        NOP,
        0x0000000D, // break
    ];
    // Publish the DMEM count and SP_STATUS.
    let mut code = program_vi(None);
    code.extend(load_rsp(&task));
    repeat_rsp(
        code,
        &[lw(T7, 0, T0), sw(T7, 0, T4), sw(T1, 4, T4)],
        None,
        &[],
    )
}

pub(super) fn rsp_call(live: bool) -> Vec<u32> {
    // The task publishes 4,096 in DMEM before BREAK.
    let task = vec![
        addiu(T0, 0, 4096),
        addiu(T1, 0, 0),
        addiu(T1, T1, 1),
        addiu(T0, T0, -1),
        bne(T0, 0, -3),
        sw(T1, 0, 0),
        0x0000000D,
    ];
    let mut code = program_vi(None);
    code.extend(load_rsp(&task));
    code.extend([addiu(T7, 0, 0), beq(0, 0, 4), NOP]); // skip the helper
    let call = 0x0C000000 | (0x100 + code.len() as u32);
    code.extend([lw(T1, 0x10, 5), jr(31), NOP]);
    // Test HALT after returning. Only the live variant changes a register
    // on each trip around the backedge.
    let poll = [
        addiu(4, 0, 1),
        call,
        addu(5, T3, 0),
        and(T6, T1, 4),
        beq(T6, 0, -5),
        if live { addu(T7, T7, 4) } else { NOP },
    ];
    repeat_rsp(
        code,
        &[lw(T6, 0, T0), sw(T6, 0, T4), sw(T1, 4, T4), sw(T7, 8, T4)],
        Some(&poll),
        &[],
    )
}

pub(super) fn rsp_sums() -> Vec<u32> {
    // Low VCO bits select lanes 0, 2, 3, 5 and 7. Set every high bit.
    let mut task = vec![
        0xC8012004,
        0xC8022005, // LQV v1, v2 from DMEM 64 and 80
        addiu(T0, 0, 4096),
        ori(T1, 0, 0xFFAD),
    ];
    let loop_start = task.len() as i32;
    task.extend([
        addiu(T0, T0, -1),
        0x48C90000, // CTC2 t1, VCO
        0x4A0208D0, // VADD v3, v1, v2
        0x4B40011D, // VSAR v4, ACC_LO
        0x484A0000, // CFC2 t2, VCO
        0x48C90000, // CTC2 t1, VCO
    ]);
    task.extend([
        bne(T0, 0, loop_start - task.len() as i32 - 1),
        0x4A020951, // VSUB v5, v1, v2 in the slot
        0x4B40019D, // VSAR v6, ACC_LO
        0x484B0000, // CFC2 t3, VCO
        0xE8032000,
        0xE8042001,
        0xE8052002,
        0xE8062003, // SQV at DMEM 0..63
        sw(T2, 96, 0),
        sw(T3, 100, 0),
        0x0000000D, // BREAK
    ]);
    let mut code = program_vi(None);
    code.extend(load_rsp(&task));
    for (i, pair) in (0..).zip([
        0x7FFF8000, 0x80007FFF, 0x80000000, 0xFFFF1234, 0x00000001, 0xFFFF8000, 0xFFFF7FFF,
        0x80004321,
    ]) {
        code.extend(store(T0, 64 + 4 * i, pair));
    }
    let mut output = vec![];
    for (i, offset) in (0..).zip([96, 100].into_iter().chain((0..64).step_by(4))) {
        output.extend([lw(T7, offset, T0), sw(T7, 4 * i, T4)]);
    }
    repeat_rsp(code, &output, None, &[])
}

pub(super) fn rsp_select() -> Vec<u32> {
    // The first four lanes tie with neither, low, high and both VCO bits.
    let mut task = vec![
        0xC8012006,
        0xC8022007, // LQV v1, v2 from DMEM 96 and 112
        addiu(T0, 0, 4096),
        ori(T1, 0, 0xFCFA),
    ];
    let loop_start = task.len() as i32;
    task.extend([
        addiu(T0, T0, -1),
        0x48C90000, // CTC2 t1, VCO
        0x4A0208E0, // VLT v3, v1, v2
        0x4BC20927, // VMRG v4, v1, v2[6]
        0x484A0800, // CFC2 t2, VCC
        0x48C90000, // CTC2 t1, VCO
        0x4A020961, // VEQ v5, v1, v2
        0x484B0800, // CFC2 t3, VCC
        0x4A0209A2, // VNE v6, v1, v2 with cleared VCO
        0x484C0800, // CFC2 t4, VCC
        0x48C90000, // CTC2 t1, VCO
    ]);
    task.extend([
        bne(T0, 0, loop_start - task.len() as i32 - 1),
        0x4A0209E3, // VGE v7, v1, v2 in the slot
        0x484D0800, // CFC2 t5, VCC
        sw(T2, 0, 0),
        sw(T3, 4, 0),
        sw(T4, 8, 0),
        sw(T5, 12, 0),
        0xE8032001,
        0xE8042002,
        0xE8052003,
        0xE8062004,
        0xE8072005, // SQV v3..v7
        0x0000000D, // BREAK
    ]);
    let mut code = program_vi(None);
    code.extend(load_rsp(&task));
    for (i, pair) in (0..).zip([
        0x00050005, 0x00050005, 0x80007FFF, 0xFFFF0000, 0x00050005, 0x00050005, 0x7FFF8000,
        0x0000FFFF,
    ]) {
        code.extend(store(T0, 96 + 4 * i, pair));
    }
    let mut output = vec![];
    for offset in (0..96).step_by(4) {
        output.extend([lw(T7, offset, T0), sw(T7, offset, T4)]);
    }
    repeat_rsp(code, &output, None, &cpu_sum(96))
}

pub(super) fn rsp_clip() -> Vec<u32> {
    // Same mixed-sign operands as the RSP reference restore case.
    let mut task = vec![
        0xC8012006,
        0xC8022007, // LQV v1, v2 from DMEM 96 and 112
        0xC8032008,
        0xC8042009, // LQV v3, v4 from DMEM 128 and 144
        addiu(T0, 0, 4096),
    ];
    let loop_start = task.len() as i32;
    task.extend([
        addiu(T0, T0, -1),
        0x4A020965, // VCH v5, v1, v2
        0x48490000,
        0x484A0800,
        0x484BF880, // CFC2 VCO, VCC, VCE alias 31
        0x4A0419A4, // VCL v6, v3, v4 still sees the VCH flags
        0x484C0800,
        0x484D1000,
        0x484E0000, // CFC2 VCC, VCE, VCO
    ]);
    task.extend([
        bne(T0, 0, loop_start - task.len() as i32 - 1),
        0x4A0209E6, // VCR v7, v1, v2 in the slot
        0x4B40021D, // VSAR v8, ACC_LO
        0x484FE880, // CFC2 VCC alias 29
        0xE8052000,
        0xE8062001,
        0xE8072002,
        0xE8082003, // SQV v5..v8
    ]);
    for (i, register) in (0..).zip([T1, T2, T3, T4, T5, T6, T7]) {
        task.push(sw(register, 64 + 4 * i, 0));
    }
    task.push(0x0000000D); // BREAK
    let mut code = program_vi(None);
    code.extend(load_rsp(&task));
    for (i, pair) in (0..).zip([
        0x00000001, 0x7FFF8000, 0xFFFF4000, 0x8000FFFE, 0xFFFFFFFF, 0x80007FFF, 0x00027FFF,
        0xFFFFFFFE, 0xFFFF0001, 0x0001FFFF, 0x0000FFFF, 0xFFFF0001, 0x0001FFFF, 0x00010002,
        0x00000001, 0x0000FFFD,
    ]) {
        code.extend(store(T0, 96 + 4 * i, pair));
    }
    let mut output = vec![];
    for offset in (0..89).step_by(4).rev() {
        output.extend([lw(T7, offset, T0), sw(T7, offset, T4)]);
    }
    repeat_rsp(code, &output, None, &cpu_sum(92))
}

pub(super) fn rsp_logic() -> Vec<u32> {
    // Lane 6 and the second operand match the vector logic reference case.
    let mut task = vec![
        0xC801200A,
        0xC802200B, // LQV v1, v2 from DMEM 160 and 176
        addiu(T0, 0, 4096),
    ];
    let loop_start = task.len() as i32;
    task.extend([
        addiu(T0, T0, -1),
        0x4A0208C7, // VMUDH v3, v1, v2
        0x4B0000DD,
        0x4B20011D, // VSAR v3, ACC_HI and v4, ACC_MD
        0x4B820968,
        0x4B8209A9, // VAND and VNAND v5, v6 with v2[4]
        0x4B8209EA,
        0x4B820A2B, // VOR and VNOR v7, v8
        0x4B820A6C,
        0x4B820AAD, // VXOR and VNXOR v9, v10
        0x4B4002DD, // VSAR v11, ACC_LO saves the original VNXOR result
        0x4A42EAB3, // VMOV v10[5], v2[4] with selector 2 and lane field 29
    ]);
    task.extend([
        bne(T0, 0, loop_start - task.len() as i32 - 1),
        0x4B40031D, // VSAR v12, ACC_LO in the slot
    ]);
    for i in 0..10 {
        task.push(0xE8002000 | (3 + i) << 16 | i); // SQV v3..v12
    }
    task.push(0x0000000D); // BREAK
    let mut code = program_vi(None);
    code.extend(load_rsp(&task));
    for (i, pair) in (0..).zip([
        0x8000FFFF, 0xF00F00FF, 0x5555CCCC, 0xCC331234, 0x00010102, 0x02030304, 0x04050506,
        0x06070708,
    ]) {
        code.extend(store(T0, 160 + 4 * i, pair));
    }
    let mut output = vec![];
    for offset in (0..160).step_by(4) {
        output.extend([lw(T7, offset, T0), sw(T7, offset, T4)]);
    }
    repeat_rsp(code, &output, None, &cpu_sum(160))
}

pub(super) fn rsp_fractional() -> Vec<u32> {
    // Same signed halfwords as vector_products_restore_all_accumulator_slices.
    let task = vec![
        0xC8012005,
        0xC8022006, // LQV v1, v2 from DMEM 80 and 96
        addiu(T0, 0, 4096),
        addiu(T0, T0, -1),
        0x4A0208C0, // VMULF v3, v1, v2
        bne(T0, 0, -3),
        0x4A020908, // VMACF v4, v1, v2 in the slot
        0x4B00015D,
        0x4B20019D,
        0x4B4001DD, // VSAR v5..v7, HI, MD, LO
        0xE8032000,
        0xE8042001,
        0xE8052002,
        0xE8062003,
        0xE8072004, // SQV
        0x0000000D, // BREAK
    ];
    let mut code = program_vi(None);
    code.extend(load_rsp(&task));
    for (i, pair) in (0..).zip([
        0x80008000, 0x00010001, 0x00017FFF, 0xE0004000, 0x80007FFF, 0x4000C000, 0xBFFF7FFF,
        0xFFFF4000,
    ]) {
        code.extend(store(T0, 80 + 4 * i, pair));
    }
    let mut output = vec![];
    for offset in (0..80).step_by(4) {
        output.extend([lw(T7, offset, T0), sw(T7, offset, T4)]);
    }
    repeat_rsp(code, &output, None, &[])
}

pub(super) fn rsp_transfers() -> Vec<u32> {
    // v1 sees a new count each trip. The first LDV crosses the DMEM end.
    // Offsets below count transfers, not bytes.
    let transfer = |op: u32, kind: u32, element: u32, offset: i32, base: u32| {
        op << 26 | base << 21 | 1 << 16 | kind << 11 | element << 7 | (offset as u32 & 127)
    };
    let mut task = vec![addiu(T0, 0, 0), addiu(T1, 0, 4096), addiu(T2, 0, 4)];
    let loop_start = task.len() as i32;
    task.extend([
        addiu(T0, T0, 1),
        sw(T0, 0, 0),
        transfer(0x32, 3, 0, -1, T2), // LDV from 4092
        transfer(0x32, 3, 8, 0, 0),   // LDV from 0
        transfer(0x32, 2, 13, 0, 0),  // LLV clips to three bytes
        transfer(0x32, 1, 1, 1, 0),   // LSV from 2
        transfer(0x32, 0, 9, 4, 0),   // LBV from 4
        transfer(0x3A, 3, 12, 2, 0),  // SDV to 16, wrapping the source
        transfer(0x3A, 2, 4, 6, 0),   // SLV to 24
        transfer(0x3A, 1, 15, 14, 0), // SSV to 28, wrapping the source
        transfer(0x3A, 0, 6, 30, 0),  // SBV to 30
    ]);
    task.extend([
        bne(T0, T1, loop_start - task.len() as i32 - 1),
        transfer(0x3A, 0, 9, 31, 0), // SBV to 31 in the slot
        0x0000000D,                  // BREAK
    ]);
    let mut code = program_vi(None);
    code.extend(load_rsp(&task));
    code.extend(store(T0, 4092, 0x11223344));
    code.extend(store(T0, 4, 0x55667788));
    let mut output = vec![];
    for offset in (0..16).step_by(4) {
        output.extend([lw(T7, 16 + offset, T0), sw(T7, offset, T4)]);
    }
    repeat_rsp(code, &output, None, &cpu_sum(16))
}

pub(super) fn rsp_quad() -> Vec<u32> {
    // LQV and SQV scale their displacements by sixteen, even when unaligned.
    let quad = |op: u32, element: u32, offset: i32, base: u32| {
        op << 26 | base << 21 | 1 << 16 | 4 << 11 | element << 7 | (offset as u32 & 127)
    };
    let mut task = vec![addiu(T0, 0, 0), addiu(T1, 0, 4096), addiu(T2, 0, 5)];
    let loop_start = task.len() as i32;
    task.extend([
        addiu(T0, T0, 1),
        sw(T0, -16, 0),
        addiu(T3, T0, -3),     // cycle through all DMEM alignments
        quad(0x32, 0, -1, 0),  // load bytes 4080..4095
        quad(0x32, 14, 0, T2), // two bytes fit at the end of v1
        quad(0x32, 4, 0, T3),  // on the last trip, three bytes to the DMEM end
        quad(0x3A, 0, 1, 0),   // full row at 16
    ]);
    task.extend([
        bne(T0, T1, loop_start - task.len() as i32 - 1),
        quad(0x3A, 13, 2, T2), // slot writes bytes 37..47, wrapping its source
        0x0000000D,            // BREAK
    ]);
    let mut code = program_vi(None);
    code.extend(load_rsp(&task));
    for (address, value) in [
        (4084, 0x11223344),
        (4088, 0x55667788),
        (4092, 0x99AABBCC),
        (4, 0xD0D1D2D3),
        (32, 0x80818283),
        (36, 0x84858687),
    ] {
        code.extend(store(T0, address, value));
    }
    let mut output = vec![];
    for offset in (0..32).step_by(4) {
        output.extend([lw(T7, 16 + offset, T0), sw(T7, offset, T4)]);
    }
    repeat_rsp(code, &output, None, &cpu_sum(32))
}

pub(super) fn rsp_bytes() -> Vec<u32> {
    let mut task = vec![
        0xC8012002,
        0xC8022002, // LQV v1 and v2 from DMEM 32
        addiu(T0, 0, -4096),
        ori(T2, 0, 0x81A5),
        ori(T4, 0, 0x7E12),
    ];
    let loop_start = task.len() as i32;
    task.extend([
        andi(T1, T0, 7),
        addiu(T1, T1, 17),
        addiu(T0, T0, 1),
        0xC9212800, // LRV v1, 0(r9) loads one through eight bytes
        0x480B0B80, // MFC2 r11, v1[7] straddles the final merge
        0x488B1180, // MTC2 r11, v2[3] consumes the load
        0x488C1000, // MTC2 r12, v2[0]
        0x488A1780, // MTC2 r10, v2[15] writes a single byte
        0x480D1780, // MFC2 r13, v2[15] wraps to byte zero
        0x480E1000, // MFC2 r14, v2[0]
    ]);
    task.extend([
        bne(T0, 0, loop_start - task.len() as i32 - 1),
        0x480F0F00, // MFC2 r15, v1[14] in the slot
        0xE8012004,
        0xE8022005, // SQV v1 and v2 into DMEM 64..95
        sw(T3, 96, 0),
        sw(T5, 100, 0),
        sw(T6, 104, 0),
        sw(T7, 108, 0),
        0x0000000D, // BREAK
    ]);
    let mut code = program_vi(None);
    code.extend(load_rsp(&task));
    for (address, value) in [
        (16, 0x10111213),
        (20, 0x14151617),
        (32, 0xA0A1A2A3),
        (36, 0xA4A5A6A7),
        (40, 0xA8A9AAAB),
        (44, 0xACADAEAF),
    ] {
        code.extend(store(T0, address, value));
    }
    let mut output = vec![];
    for offset in (0..45).step_by(4).rev() {
        output.extend([lw(T7, 64 + offset, T0), sw(T7, offset, T4)]);
    }
    repeat_rsp(code, &output, None, &cpu_sum(48))
}

pub(super) fn rsp_packed() -> Vec<u32> {
    let mut task = vec![addiu(T0, 0, 4096)];
    let loop_start = task.len() as i32;
    task.extend([
        addiu(T0, T0, -1),
        addiu(T1, T0, 0x1B),
        addiu(T2, T0, 3),
        addiu(T3, T0, -3),
        0xC9633000, // LPV v3, 0(r11), starting at 0xffd on the last trip
        0xC9043804, // LUV v4, 32(r8)
        0x4A04196C, // VXOR v5, v3, v4
        0xC9213301, // LPV v1[6], 8(r9)
    ]);
    task.extend([
        bne(T0, 0, loop_start - task.len() as i32 - 1),
        0xC94238FF, // LUV v2[1], -8(r10) in the slot
        0xE8012004, // SQV v1..v5 into DMEM 64..143
        0xE8022005,
        0xE8032006,
        0xE8042007,
        0xE8052008,
        0x0000000D, // BREAK
    ]);
    let mut code = program_vi(None);
    code.extend(load_rsp(&task));
    for (address, value) in [
        (32, 0x10203040),
        (36, 0x50607080),
        (40, 0x90A0B0C0),
        (44, 0xD0E0F0FF),
        (4088, 0x55667788),
        (4092, 0x99AABBCC),
        (0, 0x11223344),
        (4, 0x55667788),
    ] {
        code.extend(store(T0, address, value));
    }
    let mut output = vec![];
    for offset in (0..80).step_by(4) {
        output.extend([lw(T7, 64 + offset, T0), sw(T7, offset, T4)]);
    }
    repeat_rsp(code, &output, None, &cpu_sum(80))
}

pub(super) fn rsp_products(vector_entry: bool) -> Vec<u32> {
    // V1/V2 and V3/V4 hold the low/high halves of two sets of 16.16 numbers.
    let mut task: Vec<u32> = (1..5).map(|v| 0xC8002000 | v << 16 | (v + 3)).collect(); // LQV from DMEM 64..127
    task.push(addiu(T0, 0, 4096));
    let loop_start = task.len() as i32;
    for i in 0..4 {
        // Broadcast B[i] to all lanes. Seed with VMUDL, then add the rest.
        let product = |funct: u32, vs: u32, vt: u32| {
            0x4A000000 | (8 + i) << 21 | vt << 16 | vs << 11 | 5 << 6 | funct
        };
        task.extend([
            product(if i != 0 { 0x0C } else { 0x04 }, 1, 3), // VMADL or VMUDL
            product(0x0D, 2, 3),                             // VMADM
            product(0x0E, 1, 4),                             // VMADN
            product(0x0F, 2, 4),                             // VMADH
        ]);
    }
    // Move only the independent loop counter past the products in the second image.
    task.insert(
        if vector_entry {
            task.len()
        } else {
            loop_start as usize
        },
        addiu(T0, T0, -1),
    );
    task.extend([
        bne(T0, 0, loop_start - task.len() as i32 - 1),
        NOP,
        0x4B40019D, // VSAW v6, ACC_LO
        0xE8052000,
        0xE8062001, // SQV v5 and v6 at DMEM 0 and 16
        0x0000000D, // BREAK
    ]);
    let mut code = program_vi(None);
    code.extend(load_rsp(&task));
    let a = [1.5, -2.25, 3.125, -4.5, 256.75, -128.25, 8192.0, -8192.25];
    let b = [-1.25, 0.5, 3.5, 1.75, 0.0, 0.0, 0.0, 0.0];
    let mut offset = 64;
    for vector in [a, b] {
        for shift in [0, 16] {
            let lanes = vector.map(|x| (((x * 65536.0) as i32 >> shift) as u32) & 0xffff);
            for pair in lanes.as_chunks::<2>().0 {
                code.extend(store(T0, offset, pair[0] << 16 | pair[1]));
                offset += 4;
            }
        }
    }
    let mut output = vec![];
    for offset in (0..32).step_by(4) {
        output.extend([lw(T7, offset, T0), sw(T7, offset, T4)]);
    }
    repeat_rsp(code, &output, None, &[])
}

fn repeat_rsp(mut code: Vec<u32>, output: &[u32], poll: Option<&[u32]>, work: &[u32]) -> Vec<u32> {
    let default_poll = &[lw(T1, 0x10, T3), andi(T6, T1, 1), beq(T6, 0, -3), NOP];
    let poll = poll.unwrap_or(default_poll);
    code.extend([
        lui(T2, 0xA408),
        lui(T3, 0xA404),
        lui(T4, 0xA030),
        ori(T5, 0, 5),
    ]);
    let loop_start = code.len() as i32;
    code.extend([sw(0, 0, T2), sw(T5, 0x10, T3)]); // reset PC, clear HALT and BROKE
    code.extend(work);
    code.extend(poll);
    code.extend(output);
    code.extend(branch_back(&code, loop_start));
    code.extend([NOP; 16]);
    code
}

pub(super) fn idle(signal_vi: bool) -> Vec<u32> {
    let mut handler = vec![
        mfc0(K1, 13),
        andi(K1, K1, 0x8000),
        beq(K1, 0, 11),
        NOP, // Cause.IP7 (timer)?
        mfc0(K1, 11),
        lui(K0, 0),
        ori(K0, K0, 0x4000),
        addu(K1, K1, K0),
        mtc0(K1, 11),
        lui(K0, 0xA030),
        lw(K1, 0, K0),
        addiu(K1, K1, 1),
        sw(K1, 0, K0), // timer count
        ERET,
        lui(K0, 0xA440),
        sw(0, 0x10, K0), // writing VI_CURRENT acknowledges the VI
        lui(K0, 0xA030),
        lw(K1, 4, K0),
        addiu(K1, K1, 1),
        sw(K1, 4, K0), // VI count
        ERET,
    ];
    assert!(handler[14] == lui(K0, 0xA440)); // the beq at 2 reaches the VI case
    let mut code = program_vi(Some(2));
    if signal_vi {
        code.extend([
            lui(T2, 0x8020),
            sw(0, 0, T2),
            lui(T3, 0xA030),
            addiu(T4, 0, 0),
        ]);
        handler.insert(handler.len() - 1, sw(K1, 0, T2)); // publish the VI count before ERET
    }
    code.push(lui(T0, 0xA000));
    for (i, word) in (0..).zip(handler) {
        code.extend(store(T0, 0x180 + 4 * i, word));
    }
    code.push(lui(T0, 0xA430));
    code.extend(store(T0, 0x0C, 0x0080)); // MI_MASK: set VI
    code.extend([mfc0(T1, 9), addiu(T1, T1, 0x4000), mtc0(T1, 11)]); // Compare = Count + 0x4000
    code.extend([lui(T1, 0), ori(T1, T1, 0x8401), mtc0(T1, 12)]); // Status: IE, IM2, IM7
    if signal_vi {
        let loop_start = code.len() as i32;
        code.extend([
            lw(T1, 0, T2),
            i_type(0x14, T1, 0, -1),
            lw(T1, 0, T2), // beql t1, zero, . / lw
            addiu(T4, T4, 1),
            sw(T4, 8, T3),
            sw(0, 0, T2),
        ]);
        code.extend(branch_back(&code, loop_start));
    } else {
        code.extend([beq(0, 0, -1), NOP]);
    }
    code.extend([NOP; 16]);
    code
}

pub(super) fn rsp_flag() -> Vec<u32> {
    let mut code = start_rsp();
    code.extend(idle(true));
    code
}
