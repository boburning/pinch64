// SPDX-License-Identifier: GPL-3.0-or-later AND MIT
//
// CVR1: hidden RGBA16 coverage after a framebuffer restore, read through a
// second draw. The guest sequence, command lists and console matrix are
// ported from Accu64's src/rdp_cpu_coverage_restore.inc at 8dd51ed (MIT,
// Copyright (c) 2026 Accu64 contributors; see README.md). Results are
// printed on IS-Viewer. See README.md for the expectations.
#include <libdragon.h>
#include <string.h>

enum {
    WIDTH = 32, HEIGHT = 8, X = 11, Y = 3,
    PIXEL = Y * WIDTH + X, PAIR = PIXEL / 4 * 4, WORDS = 4, GUARDS = 8,
    INITIAL = 0x0805, TEXEL = 0xf801, GUARD = 0x5a5a,
    SEED_INSET = 0x4000, EDGE_INSET = 0xc000,
    SEED_MODE = 0x00552008, DRAW_MODE = 0x00552048,
    SEEDS = 2, VISITS = 2,
};
enum store { NONE, SD, SW, SH, SB_HIGH, SB_LOW, CACHE, SP, STORES };
enum { ARMS = SEEDS * STORES };
enum { BAD_DP = 1, BAD_RENDER = 2, BAD_DMA = 4 };

static uint16_t surface[WIDTH * HEIGHT + 2 * GUARDS] __attribute__((aligned(16)));
static uint32_t texture[4] __attribute__((aligned(16)));
static uint32_t commands[64] __attribute__((aligned(16)));

#define DP ((volatile uint32_t *)0xa4100000)
#define MI_MODE_REG (*(volatile uint32_t *)0xa4300000)
#define MI_INTR_REG (*(volatile uint32_t *)0xa4300008)
#define SP_DMA_REG ((volatile uint32_t *)0xa4040000)
#define SP_DMEM_REG ((volatile uint32_t *)0xa4000000)

static volatile uint16_t *color(void) { return (volatile uint16_t *)UncachedAddr(surface) + GUARDS; }
static uint32_t color_physical(void) { return PhysicalAddr(surface) + 2 * GUARDS; }

static unsigned send(const uint32_t *list, size_t bytes)
{
    memcpy(commands, list, bytes);
    data_cache_hit_writeback(commands, bytes);
    const uint32_t start = PhysicalAddr(commands);
    DP[0] = start;
    DP[1] = start + bytes;
    unsigned spins = 0;
    while (!(MI_INTR_REG & 0x20))
        if (++spins > 10000000)
            return BAD_DP;
    const uint32_t end = DP[1], current = DP[2];
    MI_MODE_REG = 0x800;
    return (end == start + bytes && current == end && !(MI_INTR_REG & 0x20)) ? 0 : BAD_DP;
}

static unsigned prime(unsigned seed)
{
    const uint64_t combiner = RDPQ_COMBINER_FLAT;
    const uint32_t right = (X + 1) << 16, bottom = (Y + 1) * 4;
    const uint32_t list[] = {
        0xe7000000, 0, 0xed000000, (WIDTH * 4 << 12) | (HEIGHT * 4),
        0xff100000 | (WIDTH - 1), color_physical(), 0xef300000, 0,
        0xf7000000, INITIAL * 0x10001u,
        0xf6000000 | (((WIDTH - 1) * 4) << 12) | ((HEIGHT - 1) * 4), 0,
        0xe7000000, 0, 0xef882c3f, SEED_MODE,
        0xfa000000, 0x080010ff, 0xfc000000 | ((combiner >> 32) & 0xffffff), (uint32_t)combiner,
        0x08800000 | bottom, (bottom << 16) | (Y * 4),
        right, 0, (X << 16) + (seed ? 0 : SEED_INSET), 0, right, 0,
        0xe9000000, 0,
    };
    return send(list, sizeof list);
}

static unsigned draw(void)
{
    const uint64_t combiner = RDPQ_COMBINER_TEX;
    const uint32_t right = (X + 1) << 16, bottom = (Y + 1) * 4;
    // A left-major shaded/textured 0E triangle with constant S, T and W.
    const uint32_t triangle[40] = {
        [0] = 0x0e800000 | bottom, [1] = (bottom << 16) | (Y * 4),
        [2] = right, [4] = (X << 16) + EDGE_INSET, [6] = right,
        [8] = 0x00ff00ff, [9] = 0x00ff00ff, [25] = 0x40000000,
    };
    const uint32_t mode[] = {
        0xe7000000, 0, 0xef882c3f, DRAW_MODE,
        0xfd100007, PhysicalAddr(texture), 0xf5100000, 0x07000000,
        0xe6000000, 0, 0xf3000000, 0x07007000, 0xe7000000, 0,
        0xf5100400, 0x00080200, 0xf2000000, 0x0001c000,
        0xfc000000 | ((combiner >> 32) & 0xffffff), (uint32_t)combiner,
    };
    uint32_t list[sizeof mode / 4 + sizeof triangle / 4 + 2];
    memcpy(list, mode, sizeof mode);
    memcpy(list + sizeof mode / 4, triangle, sizeof triangle);
    list[sizeof list / 4 - 2] = 0xe9000000;
    list[sizeof list / 4 - 1] = 0;
    return send(list, sizeof list);
}

// One eight-byte row from halted SP DMEM to RDRAM.
static unsigned sp_restore(const uint32_t *before, uint32_t destination)
{
    SP_DMEM_REG[0] = before[0];
    SP_DMEM_REG[1] = before[1];
    SP_DMA_REG[0] = 0;
    SP_DMA_REG[1] = destination;
    SP_DMA_REG[3] = 7;
    for (unsigned spins = 0; spins < 1000000; spins++)
        // HALT set, BUSY and FULL clear, as Accu64 requires.
        if ((SP_DMA_REG[4] & 0xd) == 1 && SP_DMA_REG[1] == destination + 8)
            return SP_DMA_REG[0] == 8 && SP_DMEM_REG[0] == before[0] && SP_DMEM_REG[1] == before[1] ? 0 : BAD_DMA;
    return BAD_DMA;
}

static unsigned restore(enum store store, const uint32_t *before, volatile uint32_t *pair)
{
    const uint32_t word = before[1];
    switch (store) {
    case NONE:
        break;
    case SD: {
        const uint64_t value = (uint64_t)before[0] << 32 | word;
        __asm__ volatile("sd %0,0(%1)" :: "r"(value), "r"(pair) : "memory");
        break;
    }
    case SW:
        pair[1] = word;
        break;
    case SH:
        ((volatile uint16_t *)pair)[3] = word;
        break;
    case SB_HIGH:
        ((volatile uint8_t *)pair)[6] = word >> 8;
        break;
    case SB_LOW:
        ((volatile uint8_t *)pair)[7] = word;
        break;
    case CACHE: {
        uint32_t *const line = (void *)(uintptr_t)(0x80000000u | (PhysicalAddr(pair) & ~15u));
        data_cache_hit_invalidate(line, 16);
        ((volatile uint32_t *)line)[(PhysicalAddr(pair) & 15) / 4 + 1] = word;
        data_cache_hit_writeback_invalidate(line, 16);
        break;
    }
    case SP:
        return sp_restore(before, PhysicalAddr(pair));
    default:
        break;
    }
    return 0;
}

static unsigned trial(unsigned seed, enum store store, uint16_t *result)
{
    volatile uint16_t *const raw = UncachedAddr(surface);
    volatile uint16_t *const c = color();
    volatile uint32_t *const pair = (volatile uint32_t *)(c + PAIR);
    const unsigned pixels = WIDTH * HEIGHT;
    data_cache_hit_writeback_invalidate(surface, sizeof surface);
    for (unsigned i = 0; i < GUARDS; ++i) {
        c[pixels + i] = GUARD;
        raw[i] = GUARD;
    }
    unsigned errors = prime(seed);
    if (errors)
        return errors;
    uint32_t before[WORDS];
    for (unsigned i = 0; i < WORDS; ++i)
        before[i] = pair[i];
    errors |= restore(store, before, pair);
    for (unsigned i = 0; i < WORDS; ++i)
        if (before[i] != INITIAL * 0x10001u || pair[i] != before[i])
            errors |= BAD_RENDER;
    errors |= draw();
    *result = c[PIXEL];
    for (unsigned i = 0; i < pixels; ++i)
        if (i != PIXEL && c[i] != INITIAL)
            errors |= BAD_RENDER;
    for (unsigned i = 0; i < GUARDS; ++i)
        if (c[pixels + i] != GUARD || raw[i] != GUARD)
            errors |= BAD_RENDER;
    return errors;
}

int main(void)
{
    debug_init_isviewer();
    for (unsigned i = 0; i < 4; ++i)
        texture[i] = TEXEL * 0x10001u;
    data_cache_hit_writeback_invalidate(texture, sizeof texture);
    // Clear any frozen or flushed DPC state before the first list.
    *(volatile uint32_t *)0xa410000c = 0x1 | 0x4 | 0x10;
    disable_interrupts();
    static uint16_t results[VISITS][ARMS];
    static unsigned errors[VISITS][ARMS];
    for (unsigned visit = 0; visit < VISITS; ++visit)
        for (unsigned i = 0; i < ARMS; ++i) {
            const unsigned index = visit ? ARMS - 1 - i : i;
            errors[visit][index] = trial(index / STORES, index % STORES, &results[visit][index]);
        }
    enable_interrupts();
    for (unsigned visit = 0; visit < VISITS; ++visit) {
        debugf("CVR1 %u", visit);
        for (unsigned i = 0; i < ARMS; ++i)
            debugf(" %04x:%x", results[visit][i], errors[visit][i]);
        debugf("\n");
    }
    debugf("CVR1 DONE\n");
    while (1) {}
}
