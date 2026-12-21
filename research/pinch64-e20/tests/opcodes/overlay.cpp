// E20 (#4) synthetic-image test with overlay versions, no game data.
// Versions A and B of o_main (with a jump table) and o_nb share vram and are
// prepared from a fabricated learning file; version C is not prepared.
// Checks: first-entry match per version, generated results equal the
// interpreter's, CPU stores drop functions (including a neighbour sharing a
// 16-byte line), a changed table under unchanged code drops the function,
// and an unprepared version runs interpreted.
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <cstdint>
#include <vector>
#include "recomp.h"
#include "funcs/recomp_overlays.inl"

extern "C" {
uint8_t e20_dirty[1 << 19];
void e20_dirty_far(uint64_t) {}
void e20_sticky(uint64_t, uint64_t) {}
struct E20Service { const char* name; recomp_func_t* func; };
extern const E20Service e20_services[] = {{nullptr, nullptr}};
void yield_self(uint8_t*) {}
void pause_self(uint8_t*) {}
void switch_error(const char* f, uint32_t v, uint32_t t) { fprintf(stderr, "switch_error %s %08X %08X\n", f, v, t); abort(); }
void do_break(uint32_t) { abort(); }
void recomp_syscall_handler(uint8_t*, recomp_context*, int32_t) { abort(); }
recomp_func_t* e20_prepared_function(int32_t) { return nullptr; }
recomp_func_t* e20_interp_function(uint32_t target);
recomp_func_t* e20_lookup(uint32_t target);
void e20_synthetic_attach(uint8_t* rdram);
void e20_synthetic_add(uint32_t, recomp_func_t*, uint32_t, uint32_t);
const uint64_t* e20_synthetic_counts();
}
extern "C" recomp_func_t* get_function(int32_t vram) {
    recomp_func_t* f = e20_lookup((uint32_t)vram);
    return f ? f : e20_interp_function((uint32_t)vram);
}

static uint8_t mem[8 << 20];
static std::vector<uint8_t> read(const char* path) {
    std::vector<uint8_t> v;
    FILE* f = fopen(path, "rb");
    if (!f) { perror(path); exit(2); }
    for (int c; (c = fgetc(f)) != EOF;) v.push_back((uint8_t)c);
    fclose(f);
    return v;
}
// Writes a version word by word through the store hook, as a guest copy would.
static void store_version(const std::vector<uint8_t>& body, uint32_t vram) {
    for (size_t i = 0; i + 4 <= body.size(); i += 4) {
        uint32_t w = (uint32_t)body[i] << 24 | body[i + 1] << 16 | body[i + 2] << 8 | body[i + 3];
        uint64_t off = vram - 0x80000000u + i;
        *(uint32_t*)(mem + off) = w;
        e20_mark_range(off, 4);
    }
}
static int failures = 0;
static void expect(bool ok, const char* what) {
    printf("%s %s\n", ok ? "ok  " : "FAIL", what);
    failures += !ok;
}
static int64_t run(recomp_func_t* f, int64_t a1, int reg) {
    recomp_context c{};
    c.r5 = a1;
    c.r29 = (int32_t)0x80300000;
    c.f_odd = &c.f0.u32h;
    f(mem, &c);
    return reg == 2 ? c.r2 : c.r3;
}

int main(int argc, char** argv) {
    if (argc < 5) { fprintf(stderr, "usage: overlay A.bin B.bin C.bin VRAM\n"); return 2; }
    auto a = read(argv[1]), b = read(argv[2]), cv = read(argv[3]);
    uint32_t main_vram = (uint32_t)strtoul(argv[4], nullptr, 16);
    uint32_t nb_vram = main_vram + 0x44;
    e20_synthetic_attach(mem);
    for (const auto& s : section_table)
        for (size_t i = 0; i < s.num_funcs; i++)
            e20_synthetic_add(s.ram_addr + s.funcs[i].offset, s.funcs[i].func, s.rom_addr + s.funcs[i].offset, s.funcs[i].rom_size);
    const uint64_t* n = e20_synthetic_counts();  // checked, matched, mismatched, dropped

    store_version(a, main_vram);
    recomp_func_t* f = e20_lookup(main_vram);
    expect(f != nullptr && n[1] == 1, "version A matches its plane");
    bool same = true;
    for (int i = -1; i < 5; i++) same &= run(f, i, 2) == run(e20_interp_function(main_vram), i, 2);
    expect(same, "version A generated equals interpreted (jump table and default)");
    expect(e20_lookup(nb_vram) != nullptr && n[1] == 2, "neighbour matches");

    store_version(b, main_vram);
    expect(n[3] == 2, "loading B drops A and the neighbour sharing its last line");
    f = e20_lookup(main_vram);
    expect(f != nullptr && n[1] == 3, "version B matches its plane");
    same = true;
    for (int i = -1; i < 5; i++) same &= run(f, i, 2) == run(e20_interp_function(main_vram), i, 2);
    expect(same && run(f, 1, 2) == 21, "version B generated equals interpreted");
    expect(run(get_function(nb_vram), 5, 3) == 24, "neighbour re-checked after the drop");

    // Same code, one table entry changed: the baked table no longer holds.
    uint64_t table = main_vram - 0x80000000u + 0x800;
    uint32_t entry0 = *(uint32_t*)(mem + table);
    *(uint32_t*)(mem + table) = *(uint32_t*)(mem + table + 4);
    e20_mark_range(table, 4);
    uint64_t mism = n[2];
    expect(e20_lookup(main_vram) == nullptr && n[2] == mism + 1, "changed table under unchanged code: mismatch");
    expect(run(get_function(main_vram), 0, 2) == 21, "and the interpreter follows the new table");
    *(uint32_t*)(mem + table) = entry0;
    e20_mark_range(table, 4);

    store_version(cv, main_vram);
    mism = n[2];
    expect(e20_lookup(main_vram) == nullptr && n[2] == mism + 1, "unprepared version C: no candidate matches");
    expect(run(get_function(main_vram), 7, 2) == 300 && run(get_function(main_vram), 2, 2) == 32, "version C runs interpreted");
    printf("e20 overlay test: %d failed\n", failures);
    return failures != 0;
}
