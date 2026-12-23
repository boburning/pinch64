// E20 (#4) research: the N1 interpreter for unprepared code.
//
// An indirect call whose target has no prepared function runs here, over
// `recomp_context`, reading code from guest memory as the game loaded it.
// Calls into other unprepared code stay in this interpreter with their own
// $ra; calls and tail jumps to prepared code are ordinary C calls, so
// prepared code may block or call back. Generated callers do not set $ra, so
// entry sets it to a sentinel, and a jump to the sentinel returns.
// Stores mark the dirty bitmap like generated stores.
#include <cfenv>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <map>
#include <mutex>
#include <string>
#include <unordered_map>
#include <set>
#include <vector>

#include "recomp.h"

extern "C" uint64_t e20_interp_counts[3] = {};  // entries, instructions, prepared calls
extern "C" recomp_func_t* e20_prepared_function(int32_t vram);
struct E20Service { const char* name; recomp_func_t* func; };
extern "C" const E20Service e20_services[];

extern "C" uint8_t e20_code[1 << 19] = {};  // used synthetic functions covering each line

namespace {

thread_local uint32_t pending_target;
// Prepared targets the interpreter called, with counts (for the report).
std::mutex called_mutex;
std::map<uint32_t, uint64_t> called;
// Executed instructions by primary opcode, SPECIAL function and COP1 format.
uint64_t opcodes[64], specials[64], cop1[32];
constexpr uint32_t SENTINEL = 0xE20E20E0;  // kseg2, never game code here
constexpr uint64_t WATCHDOG = 1ull << 28;

// Services bound by address from `E20_BIND` ("vram name" lines): the
// interpreter calls the ultramodern service, never the libultra bytes.
// A bound name the runtime does not implement aborts when reached.
[[noreturn]] void fail(const char* what, uint32_t pc, uint32_t word);
std::once_flag bind_once;
std::unordered_map<uint32_t, const E20Service*> bound;

void load_bindings() {
    const char* path = getenv("E20_BIND");
    if (!path) return;
    FILE* f = fopen(path, "r");
    if (!f) fail("cannot open E20_BIND", 0, 0);
    unsigned vram;
    char name[128];
    while (fscanf(f, "%x %127s", &vram, name) == 2) {
        for (const E20Service* s = e20_services; s->name; s++) {
            // A name with no implementation here (an SDK internal that only
            // other services call) stays with the interpreter.
            if (strcmp(s->name, name) == 0 && s->func) bound[vram] = s;
        }
    }
    fclose(f);
    fprintf(stderr, "e20 interp: %zu services bound\n", bound.size());
}

// Learning run (E20_LEARN=path): code pages as first executed (a new version
// when an executed word no longer matches), function starts, jr targets and
// the pages holding the jump tables they used. Starts, jumps and table pages
// carry the version of the code page they were seen in (its plane).
const bool learning = getenv("E20_LEARN") != nullptr;
std::mutex learn_mutex;
std::unordered_map<uint32_t, std::vector<std::vector<uint32_t>>> pages;
std::set<std::pair<uint32_t, uint32_t>> starts;                      // vram, plane
std::set<std::tuple<uint32_t, uint32_t, uint32_t>> jumps;            // site, target, plane
std::map<std::pair<uint32_t, uint32_t>, std::vector<uint32_t>> data_pages;  // page, plane
uint64_t learn_conflicts = 0;
thread_local uint32_t last_load[32];
thread_local uint32_t start_pending = 0;

uint64_t kseg0(uint32_t vram) { return (uint64_t)(int64_t)(int32_t)vram - 0xFFFFFFFF80000000ull; }
bool direct(uint32_t vram) { return vram >= 0x80000000u && kseg0(vram) < (8u << 20); }

// Current version of the code page holding `pc` (learn_mutex held).
uint32_t plane_of(uint32_t pc) {
    auto it = pages.find(pc & ~0xFFFu);
    return it == pages.end() || it->second.empty() ? 0 : (uint32_t)it->second.size() - 1;
}

void learn_table(uint8_t* rdram, uint32_t site, uint32_t target, uint32_t entry) {
    std::lock_guard lock{learn_mutex};
    uint32_t plane = plane_of(site);
    jumps.insert({site, target, plane});
    if (!direct(entry)) return;
    // The entry's page and the next, for tables that cross, as the jr sees them.
    for (uint32_t page = entry & ~0xFFFu; page <= (entry & ~0xFFFu) + 0x1000 && direct(page); page += 0x1000) {
        if (data_pages.contains({page, plane})) continue;
        std::vector<uint32_t> copy(1024);
        memcpy(copy.data(), rdram + kseg0(page), 4096);
        data_pages.emplace(std::pair{page, plane}, std::move(copy));
    }
}

void learn_word(uint8_t* rdram, uint32_t pc, uint32_t word) {
    uint32_t page = pc & ~0xFFFu;
    if (!direct(page)) return;  // KSEG0 code only
    std::lock_guard lock{learn_mutex};
    auto& versions = pages[page];
    if (versions.empty() || versions.back()[(pc - page) / 4] != word) {
        if (!versions.empty()) learn_conflicts++;
        std::vector<uint32_t> copy(1024);
        memcpy(copy.data(), rdram + kseg0(page), 4096);
        versions.push_back(std::move(copy));
    }
    if (pc == start_pending) {
        starts.insert({pc, (uint32_t)versions.size() - 1});
        start_pending = 0;
    }
}

// The next instruction fetched at `vram` starts a function.
void learn_start(uint32_t vram) { start_pending = vram; }

// The generator's poll-loop rule, for interpreted code: a backward branch
// whose loop body (at most 16 words) has no store, call, jump or other
// branch and writes no load-base register yields the guest thread, so an
// idle or polling loop lets the machine advance (v3 liveness rule).
bool poll_loop(uint8_t* rdram, uint32_t target, uint32_t branch) {
    thread_local std::unordered_map<uint32_t, bool> cache;
    auto it = cache.find(branch);
    if (it != cache.end()) return it->second;
    bool ok = target <= branch && branch - target <= 15 * 4;
    uint32_t bases = 0, written = 0;
    for (uint32_t a = target; ok && a <= branch + 4; a += 4) {
        uint32_t w = *(uint32_t*)(rdram + (a - 0x80000000u));
        uint32_t op = w >> 26, rs = (w >> 21) & 31, rt = (w >> 16) & 31, rd = (w >> 11) & 31;
        if (a == branch) continue;
        if (op == 0x00) {
            uint32_t fn = w & 63;
            if (fn == 0x08 || fn == 0x09 || fn == 0x0C || fn == 0x0D) ok = false;
            written |= 1u << rd;
        } else if (op == 0x01 || op == 0x02 || op == 0x03 || (op >= 0x04 && op <= 0x07) ||
                   (op >= 0x14 && op <= 0x17) || (op >= 0x28 && op <= 0x3F && op != 0x31 && op != 0x35 && op != 0x2F)) {
            ok = false;
        } else if (op == 0x11 && rs == 0x08) {
            ok = false;
        } else if (op >= 0x20 && op <= 0x27) {
            bases |= 1u << rs;
            written |= 1u << rt;
        } else if (op != 0x11 && op != 0x31 && op != 0x35 && op != 0x2F) {
            written |= 1u << rt;
        }
    }
    ok = ok && (bases & written & ~1u) == 0;
    cache[branch] = ok;
    return ok;
}

// The function to call for `target`, or nullptr to interpret it.
// Synthetic image (E20_SYNTH_IMAGE=path): prepared functions generated from
// a learning run, possibly several per vram (overlay versions). A function is
// used only after its words, and the jump tables baked into it
// (E20_SYNTH_TABLES), equal the image's; a store or DMA into any of those
// lines drops it until it is checked again. e20_code counts the used
// functions covering each line. One guest thread runs at a time and PI DMA
// completes inside the call, so the store hook reads e20_code unlocked.
struct Candidate {
    recomp_func_t* func;
    uint32_t vram, rom;
    std::vector<std::pair<uint32_t, uint32_t>> ranges;  // vram, bytes
    bool valid;
};
const char* synth_path = getenv("E20_SYNTH_IMAGE");
std::vector<uint8_t> synth_image;
std::unordered_map<uint32_t, std::vector<Candidate>> candidates;
std::once_flag tables_once;
std::recursive_mutex synth_mutex;
uint64_t synth_counts[4] = {};  // checked, matched, mismatched, dropped
uint8_t* synth_rdram = nullptr;

void synthetic_add(uint32_t vram, recomp_func_t* func, uint32_t rom, uint32_t size) {
    if (synth_image.empty()) {
        FILE* f = fopen(synth_path, "rb");
        if (!f) fail("cannot open E20_SYNTH_IMAGE", 0, 0);
        fseek(f, 0, SEEK_END);
        synth_image.resize(ftell(f));
        fseek(f, 0, SEEK_SET);
        if (fread(synth_image.data(), 1, synth_image.size(), f) != synth_image.size()) fail("short synthetic image", 0, 0);
        fclose(f);
    }
    Candidate c{func, vram, rom, {}, false};
    if (size) c.ranges.push_back({vram, size});
    candidates[vram].push_back(std::move(c));
}

// "ROM TABLE_VRAM ENTRIES" per jump table, ROM naming the function's image offset.
void load_tables() {
    const char* path = getenv("E20_SYNTH_TABLES");
    if (!path) return;
    FILE* f = fopen(path, "r");
    if (!f) fail("cannot open E20_SYNTH_TABLES", 0, 0);
    std::unordered_map<uint32_t, Candidate*> by_rom;
    for (auto& [vram, list] : candidates)
        for (Candidate& c : list) by_rom[c.rom] = &c;
    unsigned rom, table, entries;
    while (fscanf(f, "%x %x %u", &rom, &table, &entries) == 3) {
        auto it = by_rom.find(rom);
        if (it == by_rom.end()) fail("jump table for an unknown function", table, rom);
        it->second->ranges.push_back({table, entries * 4});
    }
    fclose(f);
}

void mark(const Candidate& c, int delta) {
    for (auto [vram, bytes] : c.ranges)
        for (uint64_t line = kseg0(vram) >> 4; line <= (kseg0(vram) + bytes - 1) >> 4; line++) e20_code[line] += delta;
}

bool matches(const Candidate& c) {
    for (auto [vram, bytes] : c.ranges) {
        if (!direct(vram) || !direct(vram + bytes - 1)) return false;
        for (uint32_t i = 0; i < bytes; i += 4) {
            uint64_t at = (uint64_t)c.rom + (vram + i - c.vram);
            if (at + 4 > synth_image.size()) return false;
            const uint8_t* w = synth_image.data() + at;
            uint32_t expected = (uint32_t)w[0] << 24 | w[1] << 16 | w[2] << 8 | w[3];
            if (*(uint32_t*)(synth_rdram + kseg0(vram + i)) != expected) return false;
        }
    }
    return true;
}

recomp_func_t* e20_synthetic_function(uint32_t vram) {
    std::call_once(tables_once, load_tables);
    std::lock_guard lock{synth_mutex};
    auto it = candidates.find(vram);
    if (it == candidates.end()) return nullptr;
    for (Candidate& c : it->second)
        if (c.valid) return c.func;
    synth_counts[0]++;
    for (Candidate& c : it->second) {
        if (matches(c)) {
            c.valid = true;
            mark(c, 1);
            synth_counts[1]++;
            return c.func;
        }
    }
    synth_counts[2]++;
    return nullptr;
}

// A store or DMA reached a line some used function covers.
void code_store(uint64_t offset, uint64_t size) {
    std::lock_guard lock{synth_mutex};
    for (auto& [vram, list] : candidates) {
        for (Candidate& c : list) {
            if (!c.valid) continue;
            for (auto [v, bytes] : c.ranges) {
                if (kseg0(v) < offset + size && offset < kseg0(v) + bytes) {
                    c.valid = false;
                    mark(c, -1);
                    synth_counts[3]++;
                    break;
                }
            }
        }
    }
}

void synthetic_report() {
    if (synth_path) {
        size_t n = 0;
        for (auto& [vram, list] : candidates) n += list.size();
        fprintf(stderr, "e20 synthetic: functions %zu checked %llu matched %llu mismatched %llu dropped %llu\n",
                n, (unsigned long long)synth_counts[0], (unsigned long long)synth_counts[1],
                (unsigned long long)synth_counts[2], (unsigned long long)synth_counts[3]);
    }
}

recomp_func_t* lookup(uint32_t target) {
    std::call_once(bind_once, load_bindings);
    auto it = bound.find(target);
    if (it != bound.end()) {
        if (!it->second->func) fail("bound service not implemented", target, 0);
        return it->second->func;
    }
    if (synth_path) return e20_synthetic_function(target);
    return e20_prepared_function((int32_t)target);
}



uint8_t* dump_rdram = nullptr;

// E20_RAM_DUMP=path: the 8 MiB of KSEG0 as big-endian bytes, written when the
// interpreter stops on something it cannot run and at the end of a learning
// run, so the recognizer can match SDK code the game inflated at run time.
void dump_ram() {
    const char* path = getenv("E20_RAM_DUMP");
    if (!path || !dump_rdram) return;
    FILE* f = fopen(path, "wb");
    if (!f) return;
    std::vector<uint8_t> out(8u << 20);
    for (size_t i = 0; i < out.size(); i += 4) {
        uint32_t w = *(uint32_t*)(dump_rdram + i);
        out[i] = w >> 24; out[i + 1] = w >> 16; out[i + 2] = w >> 8; out[i + 3] = w;
    }
    fwrite(out.data(), 1, out.size(), f);
    fclose(f);
}

[[noreturn]] void fail(const char* what, uint32_t pc, uint32_t word) {
    fprintf(stderr, "e20 interp: %s at %08X (word %08X)\n", what, pc, word);
    dump_ram();
    std::abort();
}

struct Cpu {
    uint8_t* rdram;
    recomp_context* ctx;

    gpr* gp() { return &ctx->r0; }
    fpr* fp() { return &ctx->f0; }
    int64_t r(int i) { return i ? (int64_t)gp()[i] : 0; }
    void w(int i, int64_t v) {
        if (i) gp()[i] = (gpr)v;
    }
    void w32(int i, uint32_t v) { w(i, (int64_t)(int32_t)v); }

    // As generated code addresses memory: KSEG0 inside RDRAM, or KUSEG
    // through the memfd page aliases the TLB service maps past it.
    static uint64_t offset(uint32_t addr, uint32_t size) {
        uint64_t off = (uint64_t)(int64_t)(int32_t)addr - 0xFFFFFFFF80000000ull;
        if (addr >= 0x80000000u && off + size > (8u << 20)) {
            fail("memory outside direct-mapped RDRAM", addr, 0);
        }
        return off;
    }
    uint8_t lb(uint32_t a) { return rdram[offset(a, 1) ^ 3]; }
    uint16_t lh(uint32_t a) { return *(uint16_t*)(rdram + (offset(a, 2) ^ 2)); }
    uint32_t lw(uint32_t a) { return *(uint32_t*)(rdram + offset(a, 4)); }
    void sb(uint32_t a, uint8_t v) {
        uint64_t o = offset(a, 1);
        rdram[o ^ 3] = v;
        e20_mark_range(o, 1);
    }
    void sh(uint32_t a, uint16_t v) {
        uint64_t o = offset(a, 2);
        *(uint16_t*)(rdram + (o ^ 2)) = v;
        e20_mark_range(o, 2);
    }
    void sw(uint32_t a, uint32_t v) {
        uint64_t o = offset(a, 4);
        *(uint32_t*)(rdram + o) = v;
        e20_mark_range(o, 4);
    }

    // FR=0: a 32-bit FPU register N lives in the low (even) or high (odd)
    // half of the even register's 64 bits, as generated code keeps it.
    uint32_t f32(int n) { return n & 1 ? fp()[n - 1].u32h : fp()[n].u32l; }
    void setf32(int n, uint32_t v) {
        if (n & 1) {
            fp()[n - 1].u32h = v;
        } else {
            fp()[n].u32l = v;
        }
    }
    float fs(int n) {
        uint32_t v = f32(n);
        float f;
        memcpy(&f, &v, 4);
        return f;
    }
    void setfs(int n, float f) {
        uint32_t v;
        memcpy(&v, &f, 4);
        setf32(n, v);
    }
    double fd(int n) {
        if (n & 1) fail("odd double register", 0, n);
        return fp()[n].d;
    }
    void setfd(int n, double d) {
        if (n & 1) fail("odd double register", 0, n);
        fp()[n].d = d;
    }
};

template <typename T>
bool compare(T a, T b, uint32_t cond) {
    bool unordered = std::isnan(a) || std::isnan(b);
    bool less = !unordered && a < b;
    bool equal = !unordered && a == b;
    return ((cond & 1) && unordered) || ((cond & 2) && equal) || ((cond & 4) && less);
}

__attribute__((noipa, optimize("rounding-math")))
void run(uint8_t* rdram, recomp_context* ctx, uint32_t entry) {
    Cpu c{rdram, ctx};
    if (ctx->mips3_float_mode) fail("FR=1 float mode", entry, 0);
    uint32_t pc = entry, npc = entry + 4;
    uint64_t steps = 0;
    c.w32(31, SENTINEL);
    bool c1 = false;
    // A call or jump leaving this code waits for its delay slot: armed at 2,
    // acts at 0.
    enum { NONE, CALL, JUMP } armed = NONE;
    int countdown = 0;
    uint32_t armed_target = 0, armed_ret = 0;
    e20_interp_counts[0]++;
    for (;;) {
        uint32_t word = c.lw(pc);
        if (learning) learn_word(rdram, pc, word);
        uint32_t cur = pc;
        pc = npc;
        npc += 4;
        e20_interp_counts[1]++;
        if (++steps > WATCHDOG) fail("watchdog: 2^28 instructions with no call out", cur, word);
        uint32_t op = word >> 26, rs = (word >> 21) & 31, rt = (word >> 16) & 31;
        uint32_t rd = (word >> 11) & 31, sa = (word >> 6) & 31, fn = word & 63;
        opcodes[op]++;
        if (op == 0) specials[fn]++;
        if (op == 0x11) cop1[rs]++;
        int32_t simm = (int16_t)(word & 0xFFFF);
        uint32_t uimm = word & 0xFFFF;
        uint32_t addr = (uint32_t)(c.r(rs) + simm);
        uint32_t branch = cur + 4 + (uint32_t)(simm << 2);
        // A taken branch sets npc; a likely branch not taken skips its slot.
        auto take = [&](bool cond, bool likely) {
            if (cond) {
                if (branch <= cur && poll_loop(rdram, branch, cur)) {
                    yield_self(rdram);
                    steps = 0;
                }
                npc = branch;
            } else if (likely) {
                pc = npc;
                npc += 4;
            }
        };
        // Call `target` after the delay slot, returning to cur + 8.
        auto call = [&](uint32_t target, int link) {
            armed_ret = cur + 8;
            c.w32(link, armed_ret);
            armed = CALL;
            armed_target = target;
            countdown = 2;
        };
        switch (op) {
            case 0x00:
                switch (fn) {
                    case 0x00: c.w32(rd, (uint32_t)c.r(rt) << sa); break;
                    case 0x02: c.w32(rd, (uint32_t)c.r(rt) >> sa); break;
                    case 0x03: c.w32(rd, (uint32_t)((int32_t)c.r(rt) >> sa)); break;
                    case 0x04: c.w32(rd, (uint32_t)c.r(rt) << (c.r(rs) & 31)); break;
                    case 0x06: c.w32(rd, (uint32_t)c.r(rt) >> (c.r(rs) & 31)); break;
                    case 0x07: c.w32(rd, (uint32_t)((int32_t)c.r(rt) >> (c.r(rs) & 31))); break;
                    case 0x08:  // jr: return, switch table or tail jump
                        if (learning && rs != 31) learn_table(rdram, cur, (uint32_t)c.r(rs), last_load[rs]);
                        armed = JUMP;
                        armed_target = (uint32_t)c.r(rs);
                        countdown = 2;
                        break;
                    case 0x09: call((uint32_t)c.r(rs), rd); break;  // jalr
                    case 0x0D: fail("break", cur, word);
                    case 0x0F: break;  // sync
                    case 0x10: c.w(rd, (int64_t)ctx->hi); break;
                    case 0x11: ctx->hi = c.r(rs); break;
                    case 0x12: c.w(rd, (int64_t)ctx->lo); break;
                    case 0x13: ctx->lo = c.r(rs); break;
                    case 0x18: {
                        int64_t p = (int64_t)(int32_t)c.r(rs) * (int32_t)c.r(rt);
                        ctx->lo = (int64_t)(int32_t)p;
                        ctx->hi = (int64_t)(int32_t)(p >> 32);
                        break;
                    }
                    case 0x19: {
                        uint64_t p = (uint64_t)(uint32_t)c.r(rs) * (uint32_t)c.r(rt);
                        ctx->lo = (int64_t)(int32_t)p;
                        ctx->hi = (int64_t)(int32_t)(p >> 32);
                        break;
                    }
                    case 0x1A: {
                        int32_t a = (int32_t)c.r(rs), b = (int32_t)c.r(rt);
                        if (b == 0) {
                            ctx->lo = a < 0 ? 1 : -1;
                            ctx->hi = a;
                        } else if (a == INT32_MIN && b == -1) {
                            ctx->lo = a;
                            ctx->hi = 0;
                        } else {
                            ctx->lo = a / b;
                            ctx->hi = a % b;
                        }
                        break;
                    }
                    case 0x1B: {
                        uint32_t a = (uint32_t)c.r(rs), b = (uint32_t)c.r(rt);
                        ctx->lo = (int64_t)(int32_t)(b ? a / b : 0xFFFFFFFF);
                        ctx->hi = (int64_t)(int32_t)(b ? a % b : a);
                        break;
                    }
                    case 0x20: case 0x21: c.w32(rd, (uint32_t)(c.r(rs) + c.r(rt))); break;
                    case 0x22: case 0x23: c.w32(rd, (uint32_t)(c.r(rs) - c.r(rt))); break;
                    case 0x24: c.w(rd, c.r(rs) & c.r(rt)); break;
                    case 0x25: c.w(rd, c.r(rs) | c.r(rt)); break;
                    case 0x26: c.w(rd, c.r(rs) ^ c.r(rt)); break;
                    case 0x27: c.w(rd, ~(c.r(rs) | c.r(rt))); break;
                    case 0x14: c.w(rd, c.r(rt) << (c.r(rs) & 63)); break;
                    case 0x16: c.w(rd, (int64_t)((uint64_t)c.r(rt) >> (c.r(rs) & 63))); break;
                    case 0x17: c.w(rd, c.r(rt) >> (c.r(rs) & 63)); break;
                    case 0x1C: {
                        __int128 p = (__int128)c.r(rs) * c.r(rt);
                        ctx->lo = (uint64_t)p;
                        ctx->hi = (uint64_t)(p >> 64);
                        break;
                    }
                    case 0x1D: {
                        unsigned __int128 p = (unsigned __int128)(uint64_t)c.r(rs) * (uint64_t)c.r(rt);
                        ctx->lo = (uint64_t)p;
                        ctx->hi = (uint64_t)(p >> 64);
                        break;
                    }
                    case 0x1E: {
                        int64_t a = c.r(rs), b = c.r(rt);
                        if (b == 0) {
                            ctx->lo = a < 0 ? 1 : -1;
                            ctx->hi = a;
                        } else if (a == INT64_MIN && b == -1) {
                            ctx->lo = a;
                            ctx->hi = 0;
                        } else {
                            ctx->lo = a / b;
                            ctx->hi = a % b;
                        }
                        break;
                    }
                    case 0x1F: {
                        uint64_t a = c.r(rs), b = c.r(rt);
                        ctx->lo = b ? a / b : ~0ull;
                        ctx->hi = b ? a % b : a;
                        break;
                    }
                    case 0x2C: case 0x2D: c.w(rd, c.r(rs) + c.r(rt)); break;
                    case 0x2E: case 0x2F: c.w(rd, c.r(rs) - c.r(rt)); break;
                    case 0x38: c.w(rd, c.r(rt) << sa); break;
                    case 0x3A: c.w(rd, (int64_t)((uint64_t)c.r(rt) >> sa)); break;
                    case 0x3B: c.w(rd, c.r(rt) >> sa); break;
                    case 0x3C: c.w(rd, c.r(rt) << (sa + 32)); break;
                    case 0x3E: c.w(rd, (int64_t)((uint64_t)c.r(rt) >> (sa + 32))); break;
                    case 0x3F: c.w(rd, c.r(rt) >> (sa + 32)); break;
                    case 0x2A: c.w(rd, c.r(rs) < c.r(rt)); break;
                    case 0x2B: c.w(rd, (uint64_t)c.r(rs) < (uint64_t)c.r(rt)); break;
                    default: fail("special", cur, word);
                }
                break;
            case 0x01:
                switch (rt) {
                    case 0x00: take(c.r(rs) < 0, false); break;
                    case 0x01: take(c.r(rs) >= 0, false); break;
                    case 0x02: take(c.r(rs) < 0, true); break;
                    case 0x03: take(c.r(rs) >= 0, true); break;
                    case 0x10:  // bltzal
                        if (c.r(rs) < 0) {
                            call(branch, 31);
                        } else {
                            c.w32(31, cur + 8);
                        }
                        break;
                    case 0x11:  // bgezal; bal when rs = 0
                        if (c.r(rs) >= 0) {
                            call(branch, 31);
                        } else {
                            c.w32(31, cur + 8);
                        }
                        break;
                    default: fail("regimm", cur, word);
                }
                break;
            case 0x02:  // j: within this code, or a tail jump to prepared code
                armed = JUMP;
                armed_target = (cur & 0xF0000000) | ((word & 0x3FFFFFF) << 2);
                countdown = 2;
                break;
            case 0x03: call((cur & 0xF0000000) | ((word & 0x3FFFFFF) << 2), 31); break;
            case 0x04: take(c.r(rs) == c.r(rt), false); break;
            case 0x05: take(c.r(rs) != c.r(rt), false); break;
            case 0x06: take(c.r(rs) <= 0, false); break;
            case 0x07: take(c.r(rs) > 0, false); break;
            case 0x08: case 0x09: c.w32(rt, (uint32_t)(c.r(rs) + simm)); break;
            case 0x0A: c.w(rt, c.r(rs) < simm); break;
            case 0x0B: c.w(rt, (uint64_t)c.r(rs) < (uint64_t)(int64_t)simm); break;
            case 0x0C: c.w(rt, c.r(rs) & uimm); break;
            case 0x0D: c.w(rt, c.r(rs) | uimm); break;
            case 0x0E: c.w(rt, c.r(rs) ^ uimm); break;
            case 0x0F: c.w32(rt, uimm << 16); break;
            case 0x11: {  // COP1
                uint32_t fs = rd, ft = rt, fdr = sa;
                if (rs == 0x00) { c.w32(rt, c.f32(fs)); break; }
                if (rs == 0x01) { c.w(rt, (int64_t)c.fp()[fs & ~1u].u64); break; }
                if (rs == 0x05) { c.fp()[fs & ~1u].u64 = (uint64_t)c.r(rt); break; }
                if (rs == 0x02) { c.w32(rt, fs == 31 ? get_cop1_cs() : 0); break; }
                if (rs == 0x04) { c.setf32(fs, (uint32_t)c.r(rt)); break; }
                if (rs == 0x06) { if (fs == 31) set_cop1_cs((uint32_t)c.r(rt)); break; }
                if (rs == 0x08) {
                    bool want = rt & 1, likely = rt & 2;
                    take(c1 == want, likely);
                    break;
                }
                if (rs == 0x10) {  // S
                    float a = c.fs(fs), b = c.fs(ft);
                    switch (fn) {
                        case 0x00: c.setfs(fdr, a + b); break;
                        case 0x01: c.setfs(fdr, a - b); break;
                        case 0x02: c.setfs(fdr, a * b); break;
                        case 0x03: c.setfs(fdr, a / b); break;
                        case 0x04: c.setfs(fdr, sqrtf(a)); break;
                        case 0x05: c.setfs(fdr, fabsf(a)); break;
                        case 0x06: c.setf32(fdr, c.f32(fs)); break;
                        case 0x07: c.setfs(fdr, -a); break;
                        case 0x0D: c.setf32(fdr, (uint32_t)(int32_t)a); break;  // trunc.w
                        case 0x0C: c.setf32(fdr, (uint32_t)(int32_t)nearbyintf(a)); break;
                        case 0x0E: c.setf32(fdr, (uint32_t)(int32_t)ceilf(a)); break;
                        case 0x0F: c.setf32(fdr, (uint32_t)(int32_t)floorf(a)); break;
                        case 0x21: c.setfd(fdr, (double)a); break;
                        case 0x24: c.setf32(fdr, (uint32_t)do_cvt_w_s(a)); break;
                        default:
                            if (fn >= 0x30) { c1 = compare(a, b, fn & 7); break; }
                            fail("cop1.s", cur, word);
                    }
                    break;
                }
                if (rs == 0x11) {  // D
                    double a = c.fd(fs), b = (fn >= 0x30 || fn <= 0x03) ? c.fd(ft) : 0.0;
                    switch (fn) {
                        case 0x00: c.setfd(fdr, a + b); break;
                        case 0x01: c.setfd(fdr, a - b); break;
                        case 0x02: c.setfd(fdr, a * b); break;
                        case 0x03: c.setfd(fdr, a / b); break;
                        case 0x04: c.setfd(fdr, sqrt(a)); break;
                        case 0x05: c.setfd(fdr, fabs(a)); break;
                        case 0x06: c.setfd(fdr, a); break;
                        case 0x07: c.setfd(fdr, -a); break;
                        case 0x0D: c.setf32(fdr, (uint32_t)(int32_t)a); break;
                        case 0x0C: c.setf32(fdr, (uint32_t)(int32_t)nearbyint(a)); break;
                        case 0x0E: c.setf32(fdr, (uint32_t)(int32_t)ceil(a)); break;
                        case 0x0F: c.setf32(fdr, (uint32_t)(int32_t)floor(a)); break;
                        case 0x20: c.setfs(fdr, (float)a); break;
                        case 0x24: c.setf32(fdr, (uint32_t)do_cvt_w_d(a)); break;
                        default:
                            if (fn >= 0x30) { c1 = compare(a, b, fn & 7); break; }
                            fail("cop1.d", cur, word);
                    }
                    break;
                }
                if (rs == 0x14) {  // W
                    int32_t v = (int32_t)c.f32(fs);
                    if (fn == 0x20) { c.setfs(fdr, (float)v); break; }
                    if (fn == 0x21) { c.setfd(fdr, (double)v); break; }
                }
                fail("cop1", cur, word);
            }
            case 0x18: case 0x19: c.w(rt, c.r(rs) + simm); break;
            case 0x14: take(c.r(rs) == c.r(rt), true); break;
            case 0x15: take(c.r(rs) != c.r(rt), true); break;
            case 0x16: take(c.r(rs) <= 0, true); break;
            case 0x17: take(c.r(rs) > 0, true); break;
            case 0x20: c.w(rt, (int8_t)c.lb(addr)); break;
            case 0x21: c.w(rt, (int16_t)c.lh(addr)); break;
            case 0x22: case 0x26: {  // lwl, lwr: big-endian byte merge
                uint32_t v = (uint32_t)c.r(rt);
                uint8_t bytes[4];
                for (int i = 0; i < 4; i++) bytes[i] = (uint8_t)(v >> (24 - 8 * i));
                uint32_t base = addr & ~3u, k = addr & 3;
                if (op == 0x22) {
                    for (uint32_t i = k; i < 4; i++) bytes[i - k] = c.lb(base + i);
                } else {
                    for (uint32_t i = 0; i <= k; i++) bytes[3 - k + i] = c.lb(base + i);
                }
                c.w32(rt, (uint32_t)bytes[0] << 24 | bytes[1] << 16 | bytes[2] << 8 | bytes[3]);
                break;
            }
            case 0x23:
                c.w32(rt, c.lw(addr));
                if (learning) last_load[rt] = addr;
                break;
            case 0x27: c.w(rt, (int64_t)(uint64_t)c.lw(addr)); break;
            case 0x37: c.w(rt, (int64_t)((uint64_t)c.lw(addr) << 32 | c.lw(addr + 4))); break;
            case 0x3F:
                c.sw(addr, (uint32_t)((uint64_t)c.r(rt) >> 32));
                c.sw(addr + 4, (uint32_t)c.r(rt));
                break;
            case 0x24: c.w(rt, c.lb(addr)); break;
            case 0x25: c.w(rt, c.lh(addr)); break;
            case 0x28: c.sb(addr, (uint8_t)c.r(rt)); break;
            case 0x29: c.sh(addr, (uint16_t)c.r(rt)); break;
            case 0x2A: case 0x2E: {  // swl, swr
                uint32_t v = (uint32_t)c.r(rt), base = addr & ~3u, k = addr & 3;
                if (op == 0x2A) {
                    for (uint32_t i = k; i < 4; i++) c.sb(base + i, (uint8_t)(v >> (24 - 8 * (i - k))));
                } else {
                    for (uint32_t i = 0; i <= k; i++) c.sb(base + i, (uint8_t)(v >> (8 * (k - i))));
                }
                break;
            }
            case 0x2B: c.sw(addr, (uint32_t)c.r(rt)); break;
            case 0x2F: break;  // cache
            case 0x31: c.setf32(rt, c.lw(addr)); break;
            case 0x35:
                if (rt & 1) fail("odd ldc1", cur, word);
                c.fp()[rt].u32h = c.lw(addr);
                c.fp()[rt].u32l = c.lw(addr + 4);
                break;
            case 0x39: c.sw(addr, c.f32(rt)); break;
            case 0x3D:
                if (rt & 1) fail("odd sdc1", cur, word);
                c.sw(addr, c.fp()[rt].u32h);
                c.sw(addr + 4, c.fp()[rt].u32l);
                break;
            default: fail("opcode", cur, word);
        }
        if (countdown > 0 && --countdown == 0) {
            // After a call, continue at its return address; after a tail
            // jump, at the $ra the jump left for the callee.
            uint32_t target = armed_target;
            uint32_t next = armed == CALL ? armed_ret : 0;
            armed = NONE;
            for (;;) {
                if (target == SENTINEL) return;
                recomp_func_t* prepared = lookup(target);
                if (prepared == nullptr) {
                    if (learning && next) learn_start(target);
                    pc = target;
                    npc = target + 4;
                    break;
                }
                uint32_t after = next ? next : (uint32_t)c.r(31);
                e20_interp_counts[2]++;
                {
                    std::lock_guard lock{called_mutex};
                    called[target]++;
                }
                prepared(rdram, ctx);
                steps = 0;  // the watchdog counts instructions between calls out
                target = after;
                next = 0;
            }
        }
    }
}

}  // namespace

extern "C" recomp_func_t* e20_lookup(uint32_t target) { return lookup(target); }
extern "C" bool e20_synthetic() { return synth_path != nullptr; }
extern "C" void e20_synthetic_attach(uint8_t* rdram) { synth_rdram = rdram; }
extern "C" void e20_synthetic_add(uint32_t vram, recomp_func_t* func, uint32_t rom, uint32_t size) {
    synthetic_add(vram, func, rom, size);
}
extern "C" void e20_code_store(uint64_t offset, uint64_t size) { code_store(offset, size); }
extern "C" void e20_synthetic_report() { synthetic_report(); }
extern "C" const uint64_t* e20_synthetic_counts() { return synth_counts; }

extern "C" void e20_interp_entry(uint8_t* rdram, recomp_context* ctx) {
    dump_rdram = rdram;
    run(rdram, ctx, pending_target);
}

// Called by `get_function` for a target with no prepared function.
extern "C" recomp_func_t* e20_interp_function(uint32_t target) {
    if (learning) learn_start(target);
    pending_target = target;
    return e20_interp_entry;
}

// Write "vram count" lines for every prepared function the interpreter called.
extern "C" void e20_interp_write_calls(const char* path) {
    std::lock_guard lock{called_mutex};
    FILE* f = fopen(path, "w");
    if (!f) return;
    for (auto& [vram, n] : called) fprintf(f, "%08X %llu\n", vram, (unsigned long long)n);
    for (int i = 0; i < 64; i++)
        if (opcodes[i]) fprintf(f, "op %02X %llu\n", i, (unsigned long long)opcodes[i]);
    for (int i = 0; i < 64; i++)
        if (specials[i]) fprintf(f, "special %02X %llu\n", i, (unsigned long long)specials[i]);
    for (int i = 0; i < 32; i++)
        if (cop1[i]) fprintf(f, "cop1 %02X %llu\n", i, (unsigned long long)cop1[i]);
    fclose(f);
}

// Learning output: "start V", "jump SITE TARGET", then "page V N" and 1024
// hex words for each version N of each executed page.
extern "C" void e20_learn_write() {
    const char* path = getenv("E20_LEARN");
    if (!path) return;
    std::lock_guard lock{learn_mutex};
    FILE* f = fopen(path, "w");
    if (!f) return;
    auto words = [f](const std::vector<uint32_t>& w) {
        for (int i = 0; i < 1024; i++) fprintf(f, "%08X%c", w[i], i % 16 == 15 ? '\n' : ' ');
    };
    for (auto& [v, plane] : starts) fprintf(f, "start %08X %u\n", v, plane);
    for (auto& [site, target, plane] : jumps) fprintf(f, "jump %08X %08X %u\n", site, target, plane);
    for (auto& [page, versions] : pages) {
        for (size_t n = 0; n < versions.size(); n++) {
            fprintf(f, "page %08X %zu\n", page, n);
            words(versions[n]);
        }
    }
    for (auto& [key, w] : data_pages) {
        fprintf(f, "data %08X %u\n", key.first, key.second);
        words(w);
    }
    fclose(f);
    dump_ram();
    fprintf(stderr, "e20 learn: starts %zu jumps %zu code_pages %zu versions %llu data_pages %zu\n",
            starts.size(), jumps.size(), pages.size(), (unsigned long long)learn_conflicts, data_pages.size());
}
