// SPDX-License-Identifier: GPL-3.0-or-later
//
// Pinch64 integrated RDP scene: interpolated depth, partial coverage and
// bilinear filtering through rdpq, read back by the CPU and printed on
// IS-Viewer. See README.md for the expectations and how to rebuild.
#include <libdragon.h>

#define W 320
#define H 240

static void quad(const rdpq_trifmt_t *fmt, float *a, float *b, float *c, float *d)
{
    rdpq_triangle(fmt, a, b, c);
    rdpq_triangle(fmt, a, c, d);
}

int main(void)
{
    debug_init_isviewer();
    display_init(RESOLUTION_320x240,
                 DEPTH_32_BPP, 2, GAMMA_NONE, FILTERS_DISABLED);
    rdpq_init();
    surface_t zbuf = surface_alloc(FMT_RGBA16, W, H);

    // 8x8 RGBA16 texture whose columns step 4 in 5-bit intensity and whose
    // rows are identical, so filtering varies only in S.
    static uint16_t texels[8 * 8] __attribute__((aligned(16)));
    for (int t = 0; t < 8; t++)
        for (int s = 0; s < 8; s++) {
            uint16_t c = s * 4;
            texels[t * 8 + s] = (c << 11) | (c << 6) | (c << 1) | 1;
        }
    data_cache_hit_writeback(texels, sizeof(texels));
    surface_t tex = surface_make(texels, FMT_RGBA16, 8, 8, 16);

    surface_t *fb = display_get();
    rdpq_attach(fb, &zbuf);
    rdpq_clear(RGBA32(16, 16, 16, 0));
    rdpq_clear_z(ZBUF_MAX);

    // 1. Depth: two quads over x 20..140, y 20..100 with depth linear in x,
    // red rising from 0.1 to 0.9 and green falling from 0.9 to 0.1.
    rdpq_set_mode_standard();
    rdpq_mode_dithering(DITHER_NONE_NONE);
    rdpq_mode_combiner(RDPQ_COMBINER_FLAT);
    rdpq_mode_zbuf(true, true);
    rdpq_set_prim_color(RGBA32(255, 0, 0, 255));
    float r0[] = {20, 20, 0.1f}, r1[] = {140, 20, 0.9f}, r2[] = {140, 100, 0.9f}, r3[] = {20, 100, 0.1f};
    quad(&TRIFMT_ZBUF, r0, r1, r2, r3);
    rdpq_set_prim_color(RGBA32(0, 255, 0, 255));
    float g0[] = {20, 20, 0.9f}, g1[] = {140, 20, 0.1f}, g2[] = {140, 100, 0.1f}, g3[] = {20, 100, 0.9f};
    quad(&TRIFMT_ZBUF, g0, g1, g2, g3);

    // 2. Coverage: one antialiased triangle with a flat top on a half pixel.
    rdpq_set_mode_standard();
    rdpq_mode_dithering(DITHER_NONE_NONE);
    rdpq_mode_combiner(RDPQ_COMBINER_FLAT);
    rdpq_mode_antialias(AA_STANDARD);
    rdpq_set_prim_color(RGBA32(0, 0, 255, 255));
    float c0[] = {180, 20.5f}, c1[] = {300, 20.5f}, c2[] = {240, 100.5f};
    rdpq_triangle(&TRIFMT_FILL, c0, c1, c2);

    // 3. Filtering: S from 0.5 to 6.5 across x 20..140, T constant.
    rdpq_set_mode_standard();
    rdpq_mode_dithering(DITHER_NONE_NONE);
    rdpq_mode_combiner(RDPQ_COMBINER_TEX);
    rdpq_mode_filter(FILTER_BILINEAR);
    rdpq_tex_upload(TILE0, &tex, NULL);
    float t0[] = {20, 130, 0.5f, 2, 1}, t1[] = {140, 130, 6.5f, 2, 1},
          t2[] = {140, 170, 6.5f, 2, 1}, t3[] = {20, 170, 0.5f, 2, 1};
    quad(&TRIFMT_TEX, t0, t1, t2, t3);

    rdpq_detach_wait();

    const uint32_t *px = (const uint32_t *)UncachedAddr(fb->buffer);
    const uint16_t *zp = (const uint16_t *)UncachedAddr(zbuf.buffer);
    // Rows printed whole over the drawn x ranges.
    static const int rows[] = {40, 19, 20, 21, 149, 150};
    for (int i = 0; i < 6; i++) {
        int y = rows[i];
        int x0 = y == 40 || y >= 149 ? 16 : 176, x1 = y == 40 || y >= 149 ? 144 : 304;
        debugf("ROW %d %d", y, x0);
        for (int x = x0; x < x1; x++)
            debugf(" %08lx", (unsigned long)px[y * W + x]);
        debugf("\n");
    }
    debugf("ZROW 40 16");
    for (int x = 16; x < 144; x++)
        debugf(" %04x", zp[40 * W + x]);
    debugf("\n");

    // Show the frame and let the VI scan it out before the end marker, so a
    // run that stops on the marker has already scanned out the scene.
    display_show(fb);
    wait_ms(100);
    debugf("SCENE DONE\n");
    while (1) {}
}
