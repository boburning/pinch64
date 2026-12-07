# Pinch64 M0 integer seed diagnostic.
# SPDX-License-Identifier: GPL-3.0-or-later
# Original work authored for Pinch64; see README.md in this directory.
#
# Big-endian MIPS III (VR4300 subset). Loaded at physical RDRAM 0x00001000 and
# entered at KSEG1 virtual 0xA0001000 (uncached, unmapped). Results are stored
# through KSEG1 to physical 0x00002000..0x0000200F. Execution is complete when
# the CPU is about to execute the instruction at `done`.
#
# Registers use numeric names because MIPS ABIs assign different symbolic names;
# comments use O32 names (r8 = t0 ... r23 = s7).

        .set noreorder
        .set noat
        .text
        .globl start
start:
        lui     $8, 0xA000              # t0 = 0xFFFFFFFF_A0000000
        ori     $8, $8, 0x2000          # t0 = 0xFFFFFFFF_A0002000 (result base)
        addiu   $9, $0, 10              # t1 = loop counter
        addu    $10, $0, $0             # t2 = running sum
        addu    $11, $0, $0             # t3 = delay-slot execution count
loop:
        addu    $10, $10, $9            # sum += counter
        addiu   $9, $9, -1              # counter -= 1
        bne     $9, $0, loop
        addiu   $11, $11, 1             # delay slot: runs on every iteration
        sw      $10, 0($8)              # [0x2000] = sum

        lui     $12, 0x7FFF
        ori     $12, $12, 0xFFFF        # t4 = 0x00000000_7FFFFFFF
        addiu   $13, $12, 1             # 32-bit wrap, sign-extended; no trap
        sw      $13, 4($8)              # [0x2004]
        nor     $14, $0, $0             # all 64 bits set
        sll     $15, $12, 1             # 32-bit shift, result sign-extended
        srl     $16, $13, 4
        sra     $17, $13, 4
        slt     $18, $13, $0            # signed compare
        sltu    $19, $13, $0            # unsigned compare
        sltu    $20, $0, $13
        ori     $0, $12, 0xFFFF         # write to r0 is discarded

        lui     $4, 0x1122
        ori     $4, $4, 0x3344          # a0 = 0x11223344
        sw      $4, 8($8)               # [0x2008] = 11 22 33 44
        addiu   $5, $0, -86             # a1 low byte = 0xAA
        sb      $5, 9($8)               # [0x2009] = AA
        lw      $6, 8($8)
        lb      $7, 9($8)
        lbu     $2, 9($8)
        lbu     $3, 11($8)
        addiu   $23, $0, 0x600D
        sw      $23, 12($8)             # [0x200C] = completion sentinel
done:
        beq     $0, $0, done            # completion: about to execute this
        nop
