/* SPDX-License-Identifier: GPL-3.0-or-later */

#include "probe.h"

int main(void)
{
    return run_probe((struct slot_case)SLOT_CASE("ordinary-bgezal", ordinary_bgezal),
                     (struct slot_case)SLOT_CASE("nested-bgezal", nested_bgezal), 1);
}
