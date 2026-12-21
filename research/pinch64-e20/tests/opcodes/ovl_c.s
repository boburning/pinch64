# Overlay version C for the E20 synthetic-image test: o_main and o_nb at
# the same addresses in every version; o_main uses a jump table.
        .set noreorder
        .set noat
        .text
        .globl o_main
        .type o_main, @function
o_main:
        sltiu   $1, $5, 3
        beqz    $1, 9f
        sll     $2, $5, 2
        lui     $1, %hi(table)
        addu    $1, $1, $2
        lw      $2, %lo(table)($1)
        jr      $2
        nop
10:     b       8f
        li      $2, 30
11:     b       8f
        li      $2, 31
12:     b       8f
        li      $2, 32
9:      li      $2, 300
8:      jr      $31
        nop
        .size o_main, . - o_main
        .globl o_nb
        .type o_nb, @function
o_nb:
        addiu   $3, $5, 7
        jr      $31
        sll     $3, $3, 1
        .size o_nb, . - o_nb
        .section .rodata
        .align 2
table:  .word 10b, 11b, 12b
