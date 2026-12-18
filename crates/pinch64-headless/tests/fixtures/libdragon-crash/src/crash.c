// SPDX-License-Identifier: GPL-3.0-or-later
// A program that fails on purpose: it stores through a null pointer.

#include <libdragon.h>

static volatile int *target;

__attribute__((noinline)) void store_result(int value)
{
    *target = value;
}

int main(void)
{
    debug_init_isviewer();
    debugf("P64-CRASH start\n");
    store_result(42);
    debugf("P64-CRASH unreachable\n");
    for (;;) {}
}
