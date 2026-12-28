// SPDX-License-Identifier: GPL-3.0-or-later
//
// Pinch64 training scene for profile-guided builds: lit, textured and
// depth-tested meshes that the CPU transforms and rdpq draws, a row of
// rectangles, mixed sound and steady CPU work. See README.md.
#include <libdragon.h>

#define RINGS 12
#define SECTORS 20
#define SPHERES 6

typedef struct {
    float position[3], normal[3], texture[2];
} vertex_t;

static vertex_t vertices[(RINGS + 1) * (SECTORS + 1)];
static uint16_t indices[RINGS * SECTORS * 6];
static uint16_t texels[32 * 32] __attribute__((aligned(16)));
static uint16_t tiles[16 * 16] __attribute__((aligned(16)));

typedef struct {
    float at[3], speed[3], spin;
} body_t;

static body_t bodies[SPHERES];

static void make_mesh(void)
{
    vertex_t *v = vertices;
    for (int r = 0; r <= RINGS; r++)
        for (int s = 0; s <= SECTORS; s++, v++) {
            float a = r * (float)M_PI / RINGS, b = s * 2 * (float)M_PI / SECTORS;
            v->normal[0] = fm_sinf(a) * fm_cosf(b);
            v->normal[1] = fm_cosf(a);
            v->normal[2] = fm_sinf(a) * fm_sinf(b);
            for (int i = 0; i < 3; i++)
                v->position[i] = v->normal[i];
            v->texture[0] = 2.0f * s / SECTORS;
            v->texture[1] = 2.0f * r / RINGS;
        }
    uint16_t *i = indices;
    for (int r = 0; r < RINGS; r++)
        for (int s = 0; s < SECTORS; s++) {
            int a = r * (SECTORS + 1) + s, b = a + SECTORS + 1;
            uint16_t quad[] = {a, a + 1, b, b, a + 1, b + 1};
            for (int k = 0; k < 6; k++)
                *i++ = quad[k];
        }
}

static void wave(void *ctx, samplebuffer_t *out, int position, int length, bool seeking)
{
    int16_t *samples = CachedAddr(samplebuffer_append(out, length));
    for (int i = 0; i < length; i++)
        samples[i] = ((position + i) * (int)(intptr_t)ctx & 255) * 32 - 4096;
    data_cache_hit_writeback(samples, length * 2);
}

static void move_bodies(void)
{
    for (int a = 0; a < SPHERES; a++) {
        body_t *one = &bodies[a];
        for (int i = 0; i < 3; i++) {
            one->at[i] += one->speed[i];
            if (fabsf(one->at[i]) > (i == 2 ? 3.0f : 4.0f))
                one->speed[i] = -one->speed[i];
        }
        one->spin += 0.03f;
        for (int b = a + 1; b < SPHERES; b++) {
            float gap = 0;
            for (int i = 0; i < 3; i++) {
                float d = one->at[i] - bodies[b].at[i];
                gap += d * d;
            }
            if (gap < 1.0f)
                for (int i = 0; i < 3; i++) {
                    float swap = one->speed[i];
                    one->speed[i] = bodies[b].speed[i];
                    bodies[b].speed[i] = swap;
                }
        }
    }
}

static const rdpq_trifmt_t SHADED = {
    .pos_offset = 0, .shade_offset = 6, .tex_offset = -1, .z_offset = 2};
static const rdpq_trifmt_t TEXTURED = {
    .pos_offset = 0, .shade_offset = 6, .tex_offset = 3, .z_offset = 2};

static void draw_body(const body_t *body, int kind, const surface_t *picture)
{
    // X, Y, Z, S, T, 1/W, R, G, B, A of each transformed vertex.
    static float out[(RINGS + 1) * (SECTORS + 1)][10];
    float c = fm_cosf(body->spin), n = fm_sinf(body->spin);
    bool textured = kind % 3;

    rdpq_set_mode_standard();
    rdpq_mode_zbuf(true, true);
    rdpq_mode_antialias(AA_STANDARD);
    rdpq_mode_persp(textured);
    rdpq_mode_combiner(textured ? RDPQ_COMBINER_TEX_SHADE : RDPQ_COMBINER_SHADE);
    rdpq_mode_blender(kind % 4 == 3 ? RDPQ_BLENDER_MULTIPLY : 0);
    if (textured) {
        rdpq_mode_filter(FILTER_BILINEAR);
        rdpq_tex_upload(TILE0, picture, &(rdpq_texparms_t){
            .s.repeats = REPEAT_INFINITE, .t.repeats = REPEAT_INFINITE});
    }

    for (int i = 0; i < (RINGS + 1) * (SECTORS + 1); i++) {
        const vertex_t *v = &vertices[i];
        float *o = out[i];
        float x = c * v->position[0] + n * v->position[2] + body->at[0];
        float y = v->position[1] + body->at[1];
        float z = c * v->position[2] - n * v->position[0] + body->at[2] - 9;
        float w = -1.0f / z;
        float light = (c * v->normal[0] + n * v->normal[2]) * 0.5f + v->normal[1] * 0.5f;
        light = light > 0 ? 0.25f + 0.75f * light : 0.25f;
        o[0] = 160 + 240 * x * w;
        o[1] = 120 - 240 * y * w;
        o[2] = 1.0f - 4 * w;
        o[3] = v->texture[0] * 32;
        o[4] = v->texture[1] * 32;
        o[5] = w;
        o[6] = light;
        o[7] = light * (1.0f - 0.1f * kind);
        o[8] = light * (0.3f + 0.1f * kind);
        o[9] = kind % 4 == 3 ? 0.6f : 1;
    }
    const rdpq_trifmt_t *format = textured ? &TEXTURED : &SHADED;
    for (int i = 0; i < RINGS * SECTORS * 6; i += 3) {
        const float *a = out[indices[i]], *b = out[indices[i + 1]], *d = out[indices[i + 2]];
        if ((b[0] - a[0]) * (d[1] - a[1]) - (b[1] - a[1]) * (d[0] - a[0]) > 0)
            continue;
        rdpq_triangle(format, a, b, d);
    }
}

int main(void)
{
    debug_init_isviewer();
    display_init(RESOLUTION_320x240, DEPTH_16_BPP, 3, GAMMA_NONE, FILTERS_RESAMPLE);
    rdpq_init();
    audio_init(32000, 4);
    mixer_init(8);

    make_mesh();
    for (int i = 0; i < 32 * 32; i++)
        texels[i] = ((i ^ i >> 5) & 4) ? 0xffff : (i * 2113) | 1;
    for (int i = 0; i < 16 * 16; i++)
        tiles[i] = (i * 515) | 1;
    data_cache_hit_writeback(texels, sizeof(texels));
    data_cache_hit_writeback(tiles, sizeof(tiles));
    uint32_t seed = 1;
    for (int b = 0; b < SPHERES; b++)
        for (int i = 0; i < 3; i++) {
            seed = seed * 1103515245 + 12345;
            bodies[b].at[i] = (int)(seed >> 16 & 511) / 100.0f - 2.5f;
            bodies[b].speed[i] = (int)(seed >> 20 & 63) / 800.0f - 0.04f;
        }

    surface_t zbuf = surface_alloc(FMT_RGBA16, 320, 240);
    surface_t picture = surface_make_linear(texels, FMT_RGBA16, 32, 32);
    surface_t tile = surface_make_linear(tiles, FMT_RGBA16, 16, 16);

    static waveform_t waves[4];
    for (int i = 0; i < 4; i++) {
        waves[i] = (waveform_t){.name = "wave", .bits = 16, .channels = 1, .frequency = 22050 + 1000 * i,
            .len = WAVEFORM_UNKNOWN_LEN, .read = wave, .ctx = (void *)(intptr_t)(i + 1)};
        mixer_ch_play(i, &waves[i]);
        mixer_ch_set_vol(i, 0.2f, 0.2f);
    }

    for (int frame = 0;; frame++) {
        move_bodies();
        surface_t *fb = display_get();
        rdpq_attach(fb, &zbuf);
        rdpq_clear(RGBA32(24, 48, 96, 255));
        rdpq_clear_z(ZBUF_MAX);
        for (int b = 0; b < SPHERES; b++)
            draw_body(&bodies[b], b, &picture);
        rdpq_set_mode_standard();
        rdpq_mode_alphacompare(1);
        rdpq_tex_upload(TILE0, &tile, NULL);
        for (int i = 0; i < 40; i++)
            rdpq_texture_rectangle(TILE0, 8 + i % 20 * 15, 8 + i / 20 * 208, 20 + i % 20 * 15, 20 + i / 20 * 208, 0, 0);
        rdpq_detach_show();
        if (audio_can_write()) {
            mixer_poll(audio_write_begin(), audio_get_buffer_length());
            audio_write_end();
        }
        if (frame % 10 == 9)
            debugf("FRAME %d\n", frame + 1);
    }
}
