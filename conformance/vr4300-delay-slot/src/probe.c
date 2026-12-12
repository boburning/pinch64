/* SPDX-License-Identifier: GPL-3.0-or-later */

#include <inttypes.h>
#include <stddef.h>
#include <stdio.h>

#include <libdragon.h>

#include "probe.h"

_Static_assert(offsetof(struct slot_observation, original_link) == 32, "assembly result layout");

static volatile uint32_t fields;

static void count_field(void)
{
    fields++;
}

static void print_observation(struct slot_case test, struct slot_observation value)
{
    uint32_t branch = (uint32_t)(uintptr_t)test.branch;
    uint32_t outer = (uint32_t)(uintptr_t)test.outer_target;

    printf("%s\n", test.name);
    printf("slot=%" PRIu32 " next=%" PRIu32 " inner=%" PRIu32 "\n",
           value.lexical_slot, value.lexical_next, value.inner_target);
    printf("outer=%" PRIu32 " outer+4=%" PRIu32 "\n",
           value.outer_target, value.outer_next);
    printf("outer+32=%" PRIu32 " outer+36=%" PRIu32 "\n",
           value.displaced_target, value.displaced_next);
    printf("ra=%08" PRIx32 " saved=%08" PRIx32 "\n", value.link, value.original_link);
    printf("branch=%08" PRIx32 " outer=%08" PRIx32 "\n", branch, outer);

    fprintf(stderr,
            "P64-SLOT %s slot=%" PRIu32 " next=%" PRIu32 " inner=%" PRIu32
            " outer=%" PRIu32 " outer_next=%" PRIu32 " displaced=%" PRIu32
            " displaced_next=%" PRIu32 " ra=%08" PRIx32 " saved=%08" PRIx32
            " branch=%08" PRIx32 " outer_pc=%08" PRIx32 "\n",
            test.name, value.lexical_slot, value.lexical_next, value.inner_target,
            value.outer_target, value.outer_next, value.displaced_target, value.displaced_next,
            value.link, value.original_link, branch, outer);
}

int run_probe(struct slot_case ordinary, struct slot_case nested, int expect_link)
{
    debug_init_isviewer();
    console_init();
    console_set_render_mode(RENDER_MANUAL);

    struct slot_observation baseline = {0};
    ordinary.run(&baseline);
    print_observation(ordinary, baseline);
    uint32_t expected_link = expect_link
        ? (uint32_t)(uintptr_t)ordinary.branch + 8
        : baseline.original_link;
    if (baseline.lexical_slot != 1 || baseline.lexical_next != 1
            || baseline.inner_target || baseline.outer_target || baseline.outer_next
            || baseline.displaced_target || baseline.displaced_next
            || baseline.link != expected_link) {
        printf("Ordinary control failed\n");
        fprintf(stderr, "P64-SLOT CONTROL-FAILED\n");
        console_render();
        for (;;) {}
    }

    printf("Ordinary control passed\nRunning nested branch\n");
    disable_interrupts();
    register_VI_handler(count_field);
    enable_interrupts();
    console_render();
    uint32_t after_render = fields;
    /* Let the VI present the queued READY screen before the nested case. */
    while (fields - after_render < 2) {}
    fprintf(stderr, "P64-SLOT READY\n");

    struct slot_observation result = {0};
    disable_interrupts();
    unregister_VI_handler(count_field);
    nested.run(&result);
    enable_interrupts();
    print_observation(nested, result);
    printf("Nested branch returned\n");
    fprintf(stderr, "P64-SLOT DONE\n");
    console_render();
    for (;;) {}
}
