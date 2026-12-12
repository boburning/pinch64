/* SPDX-License-Identifier: GPL-3.0-or-later */

#ifndef PROBE_H
#define PROBE_H

#include <stdint.h>

struct slot_observation {
    uint32_t lexical_slot;
    uint32_t lexical_next;
    uint32_t inner_target;
    uint32_t outer_target;
    uint32_t outer_next;
    uint32_t displaced_target;
    uint32_t displaced_next;
    uint32_t link;
    uint32_t original_link;
};

struct slot_case {
    const char *name;
    void (*run)(struct slot_observation *);
    const uint8_t *branch;
    const uint8_t *outer_target;
};

#define DECLARE_CASE(name) \
    void name(struct slot_observation *); \
    extern const uint8_t name##_branch[], name##_outer[]

#define SLOT_CASE(label, name) { label, name, name##_branch, name##_outer }

DECLARE_CASE(ordinary_beq);
DECLARE_CASE(nested_beq);
DECLARE_CASE(ordinary_bgezal);
DECLARE_CASE(nested_bgezal);

int run_probe(struct slot_case ordinary, struct slot_case nested, int expect_link);

#endif
