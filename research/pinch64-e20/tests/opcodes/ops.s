# E20 (#4) interpreter opcode tests: each function runs once as N64Recomp
# generated code and once in the N1 interpreter from the same machine state;
# the harness compares registers, FPU state and the data buffer ($a0).
        .set noreorder
        .set noat
        .text
        .macro func name
        .globl \name
        .type \name, @function
        .ent \name
\name:
        .endm
        .macro endf name
        .end \name
        .size \name, . - \name
        .endm

        func t_alu
        lui     $2, 0x8765
        ori     $2, $2, 0x4321
        slt     $3, $2, $5
        sltu    $6, $2, $5
        slti    $7, $5, -5
        sltiu   $8, $5, 0x7fff
        sra     $9, $2, 7
        srl     $10, $2, 7
        srav    $11, $2, $5
        srlv    $12, $2, $6
        nor     $13, $2, $5
        xor     $14, $2, $6
        andi    $15, $2, 0xf0f0
        xori    $16, $5, 0xffff
        addiu   $17, $5, -1234
        subu    $18, $5, $2
        lb      $19, 3($4)
        lbu     $20, 5($4)
        lh      $21, 6($4)
        lhu     $22, 10($4)
        sb      $2, 17($4)
        sh      $2, 22($4)
        sw      $5, 24($4)
        jr      $31
        lw      $23, 28($4)
        endf t_alu

        func t_unaligned
        lwl     $2, 1($4)
        lwr     $2, 4($4)
        lwl     $3, 6($4)
        lwr     $3, 9($4)
        lwl     $5, 3($4)
        lwr     $6, 0($4)
        lwl     $7, 0($4)
        lwr     $8, 3($4)
        swl     $9, 33($4)
        swr     $9, 36($4)
        swl     $10, 42($4)
        swr     $10, 45($4)
        swl     $11, 48($4)
        jr      $31
        swr     $12, 55($4)
        endf t_unaligned

        func t_likely
        move    $2, $0
        beql    $5, $5, 1f
        addiu   $2, $2, 1
        addiu   $2, $2, 100
1:      bnel    $5, $5, 2f
        addiu   $2, $2, 2
        bgezl   $0, 3f
        addiu   $2, $2, 4
2:      addiu   $2, $2, 200
3:      blezl   $6, 4f
        addiu   $2, $2, 8
        addiu   $2, $2, 16
4:      bgtzl   $6, 5f
        addiu   $2, $2, 32
        addiu   $2, $2, 64
5:      bltzl   $7, 6f
        addiu   $2, $2, 128
        addiu   $2, $2, 256
6:      beql    $5, $6, 7f
        addiu   $2, $2, 512
7:      jr      $31
        nop
        endf t_likely

        func t_muldiv
        mult    $5, $6
        mfhi    $2
        mflo    $3
        multu   $5, $6
        mfhi    $7
        mflo    $8
        div     $0, $5, $6
        mfhi    $9
        mflo    $10
        divu    $0, $5, $6
        mfhi    $11
        mflo    $12
        dsll32  $13, $5, 0
        or      $13, $13, $6
        dmult   $13, $7
        mfhi    $14
        mflo    $15
        dmultu  $13, $7
        mfhi    $16
        mflo    $17
        ddiv    $0, $13, $6
        mfhi    $18
        mflo    $19
        ddivu   $0, $13, $6
        mfhi    $20
        mflo    $21
        mthi    $5
        jr      $31
        mtlo    $6
        endf t_muldiv

        func t_leaf
        addiu   $2, $2, 3
        sll     $2, $2, 1
        jr      $31
        addu    $16, $16, $2
        endf t_leaf

        func t_calls
        addiu   $29, $29, -24
        sw      $31, 20($29)
        move    $2, $5
        move    $16, $0
        la      $25, t_leaf
        jalr    $25
        addiu   $2, $2, 1
        bal     t_leaf_far
        addiu   $2, $2, 2
        bgezal  $6, t_leaf_far
        addiu   $2, $2, 5
        bltzal  $6, t_leaf_far
        addiu   $2, $2, 7
        jal     t_leaf
        nop
        lw      $31, 20($29)
        jr      $31
        addiu   $29, $29, 24
        endf t_calls

        func t_leaf_far
        j       t_leaf
        addiu   $2, $2, 11
        endf t_leaf_far

        func t_table
        sltiu   $1, $5, 4
        beqz    $1, 9f
        sll     $2, $5, 2
        lui     $1, %hi(table)
        addu    $1, $1, $2
        lw      $2, %lo(table)($1)
        jr      $2
        nop
10:     b       8f
        li      $2, 10
11:     b       8f
        li      $2, 11
12:     b       8f
        li      $2, 12
13:     b       8f
        li      $2, 13
9:      li      $2, 99
8:      jr      $31
        addu    $3, $2, $5
        endf t_table

        func t_64
        dsll    $2, $5, 3
        dsrl    $3, $5, 5
        dsra    $6, $5, 7
        dsll32  $7, $5, 4
        dsrl32  $8, $7, 2
        dsra32  $9, $7, 1
        dsllv   $10, $5, $6
        dsrlv   $11, $7, $6
        dsrav   $12, $7, $5
        daddu   $13, $7, $5
        dsubu   $14, $5, $7
        daddiu  $15, $7, -77
        sd      $7, 64($4)
        ld      $17, 64($4)
        lwu     $18, 64($4)
        jr      $31
        ld      $19, 72($4)
        endf t_64

        func t_cop1
        mtc1    $5, $f4
        cvt.s.w $f6, $f4
        mtc1    $6, $f8
        cvt.s.w $f8, $f8
        add.s   $f10, $f6, $f8
        sub.s   $f12, $f6, $f8
        mul.s   $f14, $f10, $f12
        abs.s   $f16, $f12
        neg.s   $f18, $f16
        div.s   $f20, $f6, $f16
        sqrt.s  $f22, $f16
        cvt.d.s $f24, $f20
        mul.d   $f24, $f24, $f24
        add.d   $f26, $f24, $f24
        trunc.w.s $f28, $f20
        mfc1    $2, $f28
        round.w.d $f28, $f24
        mfc1    $3, $f28
        floor.w.s $f28, $f20
        mfc1    $7, $f28
        ceil.w.s  $f28, $f20
        mfc1    $8, $f28
        cvt.w.d $f28, $f26
        mfc1    $9, $f28
        c.lt.s  $f6, $f8
        bc1t    1f
        li      $10, 1
        li      $10, 2
1:      c.eq.d  $f24, $f24
        bc1f    2f
        li      $11, 3
        li      $11, 4
2:      swc1    $f20, 80($4)
        sdc1    $f24, 88($4)
        lwc1    $f0, 96($4)
        ldc1    $f2, 104($4)
        dmfc1   $12, $f26
        dmtc1   $5, $f30
        mov.s   $f4, $f6
        mov.d   $f28, $f2
        cfc1    $13, $31
        jr      $31
        cvt.s.d $f30, $f26
        endf t_cop1

        .section .rodata
        .align 2
table:  .word 10b, 11b, 12b, 13b
