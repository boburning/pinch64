// SPDX-License-Identifier: GPL-3.0-or-later
//
// The interpreter again, reporting each instruction that it retires.
#define OBSERVED 1
#define hybrid_interpret hybrid_interpret_observed
#define hybrid_single hybrid_single_observed
#define hybrid_burst hybrid_burst_observed
#include "interp.c"
