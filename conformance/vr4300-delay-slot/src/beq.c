/* SPDX-License-Identifier: GPL-3.0-or-later */

#include "probe.h"

int main(void)
{
    return run_probe((struct slot_case)SLOT_CASE("ordinary-beq", ordinary_beq),
                     (struct slot_case)SLOT_CASE("nested-beq", nested_beq), 0);
}
