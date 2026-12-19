// SPDX-License-Identifier: GPL-3.0-or-later
// A program that loads code over a function it already ran, as an overlay
// loader does, and runs it again.

#include <libdragon.h>
#include <stdint.h>

// Two leaf functions of the same size, each in its own 32-byte line.
__asm__(
    ".set push\n"
    ".set noreorder\n"
    ".section .text.slot, \"ax\", @progbits\n"
    ".balign 32\n"
    ".globl slot\n"
    ".type slot, @function\n"
    "slot:\n"
    "    jr $ra\n"
    "    li $v0, 1\n"
    ".size slot, . - slot\n"
    ".balign 32\n"
    ".globl replacement\n"
    ".type replacement, @function\n"
    "replacement:\n"
    "    jr $ra\n"
    "    li $v0, 2\n"
    ".size replacement, . - replacement\n"
    ".set pop\n");

int slot(void);
int replacement(void);

int main(void)
{
    debug_init_isviewer();
    debugf("P64-OVERLAY slot %p returns %d\n", (void *)slot, slot());
    volatile uint32_t *to = (volatile uint32_t *)slot;
    const volatile uint32_t *from = (const volatile uint32_t *)replacement;
    for (int i = 0; i < 2; i++) {
        to[i] = from[i];
    }
    data_cache_hit_writeback((void *)slot, 8);
    inst_cache_hit_invalidate((void *)slot, 8);
    debugf("P64-OVERLAY loaded, slot returns %d\n", slot());
    for (;;) {}
}
