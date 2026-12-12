/* SPDX-License-Identifier: GPL-3.0-or-later */

    .text
    .set push
    .set noreorder
    .set noat

    /* $24 retains the result pointer, and $25 retains the caller's link. */
    .macro PATH_CASE name, link, nested
    .p2align 2
    .globl \name
    .globl \name\()_branch
    .globl \name\()_outer
    .globl \name\()_capture
    .ent \name
\name:
    or     $24, $4, $0
    or     $25, $31, $0
    or     $8, $0, $0
    or     $9, $0, $0
    or     $10, $0, $0
    or     $11, $0, $0
    or     $12, $0, $0
    or     $13, $0, $0
    or     $14, $0, $0
    .if \link
    addiu  $4, $0, -1
    .else
    addiu  $4, $0, 1
    .endif
    .if \nested
    j      \name\()_outer
    .endif
\name\()_branch:
    .if \link
    bgezal $4, 1f
    .else
    beq    $4, $0, 1f
    .endif
    addiu  $8, $8, 1   /* Lexically adjacent slot. */
    addiu  $9, $9, 1   /* Lexical fallthrough after that slot. */
    j      \name\()_capture
    nop
    .space 16, 0       /* Match the branch displacement in the blocked cases. */
1:
    addiu  $10, $10, 1 /* Inner target. */
    j      \name\()_capture
    nop
\name\()_outer:
    addiu  $11, $11, 1 /* Outer target. */
    addiu  $12, $12, 1 /* Following word. */
    j      \name\()_capture
    nop
    .space 16, 0
    addiu  $13, $13, 1 /* Outer target plus the encoded displacement. */
    addiu  $14, $14, 1 /* Following word at that possible destination. */
    j      \name\()_capture
    nop
\name\()_capture:
    sw     $8, 0($24)
    sw     $9, 4($24)
    sw     $10, 8($24)
    sw     $11, 12($24)
    sw     $12, 16($24)
    sw     $13, 20($24)
    sw     $14, 24($24)
    sw     $31, 28($24)
    sw     $25, 32($24)
    or     $31, $25, $0
    jr     $31
    nop
    .end \name
    .endm

    PATH_CASE ordinary_beq, 0, 0
    PATH_CASE nested_beq, 0, 1
    PATH_CASE ordinary_bgezal, 1, 0
    PATH_CASE nested_bgezal, 1, 1

    .set pop
