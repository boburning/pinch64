// E20 (#4) interpreter opcode tests. Each test function in ops.s runs as
// N64Recomp generated code and in the N1 interpreter from the same state;
// registers r1-r30, all FPU registers, FCSR and the data buffer must
// match. $ra is not compared, nor the stack word t_calls saves it in:
// generated calls do not write it. Odd FPU registers in single ops are out
// of scope: generated code asserts on them with FR=0.
// Mode "interp": callees are interpreted too. Mode "mixed": the interpreter
// calls generated callees (the prepared-call path).
#include <cstdio>
#include <cstring>
#include <cstdint>
#include <vector>
#include "recomp.h"

extern "C" {
uint8_t e20_dirty[1 << 19];
void e20_dirty_far(uint64_t) {}
void e20_sticky(uint64_t, uint64_t) {}
struct E20Service { const char* name; recomp_func_t* func; };
static int service_calls = 0;
void test_service(uint8_t*, recomp_context* ctx) { service_calls++; ctx->r2 = 0; }
extern const E20Service e20_services[] = {{"test_service", test_service}, {nullptr, nullptr}};
void yield_self(uint8_t*) {}
void pause_self(uint8_t*) {}
recomp_func_t* e20_interp_function(uint32_t target);
void switch_error(const char* func, uint32_t vram, uint32_t jtbl) {
    fprintf(stderr, "switch_error %s %08X %08X\n", func, vram, jtbl);
    abort();
}
void do_break(uint32_t vram) { fprintf(stderr, "break %08X\n", vram); abort(); }
void recomp_syscall_handler(uint8_t*, recomp_context*, int32_t) { abort(); }
#define F(n) void n(uint8_t*, recomp_context*);
F(t_alu) F(t_unaligned) F(t_likely) F(t_muldiv) F(t_leaf) F(t_calls) F(t_leaf_far) F(t_table) F(t_64) F(t_cop1)
}

struct Test { const char* name; uint32_t vram; recomp_func_t* func; };
#include "tests.inc"  // {name, vram, func} for every test function

static gpr* G(recomp_context& c) { return &c.r0; }
static fpr* FP(recomp_context& c) { return &c.f0; }
static bool mixed = false;
recomp_func_t* by_vram(uint32_t vram) {
    for (const Test& t : tests) if (t.vram == vram) return t.func;
    return nullptr;
}
extern "C" recomp_func_t* get_function(int32_t vram) {
    recomp_func_t* f = by_vram((uint32_t)vram);
    if (!f) { fprintf(stderr, "no function %08X\n", vram); abort(); }
    return f;
}
extern "C" recomp_func_t* e20_prepared_function(int32_t vram) {
    return mixed ? by_vram((uint32_t)vram) : nullptr;
}

constexpr uint32_t DATA = 0x80200000, STACK = 0x80300000;
static uint64_t seed = 0x9E3779B97F4A7C15ull;
static uint64_t next() { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; return seed; }

int main(int argc, char** argv) {
    mixed = argc > 1 && strcmp(argv[1], "mixed") == 0;
    bool bind = argc > 1 && strcmp(argv[1], "bind") == 0;
    std::vector<uint8_t> image;
    FILE* f = fopen(argc > 2 ? argv[2] : "image.bin", "rb");
    if (!f) { perror("image"); return 2; }
    for (int c; (c = fgetc(f)) != EOF;) image.push_back((uint8_t)c);
    fclose(f);
    static uint8_t mem_a[8 << 20], mem_b[8 << 20];
    int failures = 0, runs = 0;
    if (bind) {
        // run.sh binds t_leaf_far to test_service: an interpreted t_calls
        // with $a2 >= 0 calls it twice (bal, bgezal) and never runs its code.
        for (size_t i = 0x1000; i + 4 <= image.size(); i += 4) {
            uint32_t w = (uint32_t)image[i] << 24 | image[i + 1] << 16 | image[i + 2] << 8 | image[i + 3];
            *(uint32_t*)(mem_a + 0x100000 + i - 0x1000) = w;
        }
        recomp_context c{};
        c.r29 = (int32_t)STACK;
        c.r6 = 1;
        c.f_odd = &c.f0.u32h;
        uint32_t calls = 0;
        for (const Test& t : tests) if (strcmp(t.name, "t_calls") == 0) calls = t.vram;
        e20_interp_function(calls)(mem_a, &c);
        printf("e20 binding test: %d service calls (expected 2)\n", service_calls);
        return service_calls != 2;
    }
    for (const Test& t : tests) {
        for (int round = 0; round < 16; round++) {
            memset(mem_a, 0, sizeof(mem_a));
            // Code and table words from the image (big-endian) into runtime
            // memory (native words, bytes at addr ^ 3).
            for (size_t i = 0x1000; i + 4 <= image.size(); i += 4) {
                uint32_t w = (uint32_t)image[i] << 24 | image[i + 1] << 16 | image[i + 2] << 8 | image[i + 3];
                *(uint32_t*)(mem_a + 0x100000 + i - 0x1000) = w;
            }
            for (uint32_t i = 0; i < 256; i += 4) *(uint32_t*)(mem_a + (DATA - 0x80000000u) + i) = (uint32_t)next();
            recomp_context a{};
            for (int r = 1; r < 32; r++) G(a)[r] = (int64_t)(int32_t)next();
            a.r4 = (int32_t)DATA;
            a.r29 = (int32_t)STACK;
            a.r5 = round < 8 ? (int64_t)(round - 2) : (int64_t)(int32_t)next();  // table index / small values
            if (round % 3 == 0) a.r6 = (int64_t)(int32_t)next() | 1;
            for (int r = 0; r < 32; r += 2) FP(a)[r].u64 = next();
            a.f_odd = &a.f0.u32h;
            a.mips3_float_mode = false;
            recomp_context b = a;
            b.f_odd = &b.f0.u32h;
            memcpy(mem_b, mem_a, sizeof(mem_a));
            uint8_t* ra = mem_a;
            uint8_t* rb = mem_b;
            uint32_t cs = get_cop1_cs();
            t.func(ra, &a);
            uint32_t cs_a = get_cop1_cs();
            set_cop1_cs(cs);
            e20_interp_function(t.vram)(rb, &b);
            uint32_t cs_b = get_cop1_cs();
            set_cop1_cs(cs);
            runs++;
            bool bad = false;
            for (int r = 1; r < 31; r++) {
                if (G(a)[r] != G(b)[r]) { fprintf(stderr, "%s round %d: r%d %016llX vs %016llX\n", t.name, round, r, (unsigned long long)G(a)[r], (unsigned long long)G(b)[r]); bad = true; }
            }
            // hi/lo are locals in generated functions; mfhi/mflo results are compared.
            for (int r = 0; r < 32; r += 2) {
                if (FP(a)[r].u64 != FP(b)[r].u64) { fprintf(stderr, "%s round %d: f%d %016llX vs %016llX\n", t.name, round, r, (unsigned long long)FP(a)[r].u64, (unsigned long long)FP(b)[r].u64); bad = true; }
            }
            if (cs_a != cs_b) { fprintf(stderr, "%s round %d: fcsr %08X vs %08X\n", t.name, round, cs_a, cs_b); bad = true; }
            if (memcmp(mem_a + (DATA - 0x80000000u), mem_b + (DATA - 0x80000000u), 256) != 0 ||
                memcmp(mem_a + (STACK - 0x80000000u) - 256, mem_b + (STACK - 0x80000000u) - 256, 252) != 0) {
                fprintf(stderr, "%s round %d: memory\n", t.name, round); bad = true;
            }
            failures += bad;
        }
    }
    printf("e20 opcode tests (%s): %d runs, %d failed\n", mixed ? "mixed" : "interp", runs, failures);
    return failures != 0;
}
