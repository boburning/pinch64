// E20 research runtime (#4), contract N1. Replaces ultramodern's wall-clock
// events, timers and audio and librecomp's SP/AI translation with calls into
// Pinch64's machine (the exact RCP, CPU parked; see src/main.rs).
//
// libultra behavior is reproduced from its documented register protocol:
// task load and start, yield, VI field registers, AI buffers and DAC rate.

#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <atomic>
#include <mutex>
#include <optional>
#include <thread>
#include <vector>
#include <sys/mman.h>
#include <unistd.h>

#include "ultramodern/ultramodern.hpp"
#include "ultramodern/input.hpp"
#include "librecomp/game.hpp"
#include "librecomp/addresses.hpp"
#include "librecomp/overlays.hpp"
#include "librecomp/helpers.hpp"
#include "recomp.h"

extern "C" {
struct E20Op {
    uint32_t kind, addr, value;
};
void e20_regs(const E20Op* ops, size_t n, uint32_t* out);
uint32_t e20_store_bridge(uint32_t offset, const uint32_t* words, size_t n);
uint64_t e20_count();
void e20_task_started();
uint32_t e20_wait_event(uint32_t mask, uint64_t deadline, uint32_t has_deadline);
uint32_t e20_next_input(uint16_t* buttons, int8_t* x, int8_t* y);
void e20_vi_field();
void e20_attach(void* runtime);
void osInitialize_recomp(uint8_t* rdram, recomp_context* ctx);
__attribute__((weak)) void recomp_entrypoint(uint8_t* rdram, recomp_context* ctx);
void e20_register_sections();
void e20_synthetic_register();
bool e20_synthetic();
void e20_synthetic_attach(uint8_t* rdram);
char* e20_save_buffer(size_t size);
}

namespace {

constexpr uint32_t SP_STATUS = 0xA4040010, SP_MEM_ADDR = 0xA4040000, SP_DRAM_ADDR = 0xA4040004,
                   SP_RD_LEN = 0xA4040008, SP_DMA_BUSY = 0xA4040018, SP_PC = 0xA4080000;
constexpr uint32_t MI_INIT_MODE = 0xA4300000;
constexpr uint32_t VI_BASE = 0xA4400000;
constexpr uint32_t AI_DRAM = 0xA4500000, AI_LEN = 0xA4500004, AI_CONTROL = 0xA4500008,
                   AI_STATUS = 0xA450000C, AI_DACRATE = 0xA4500010, AI_BITRATE = 0xA4500014;
constexpr uint32_t MI_SP = 0x01, MI_AI = 0x04, MI_VI = 0x08, MI_DP = 0x20;
constexpr uint32_t OS_TASK_YIELDED = 1, OS_TASK_DP_WAIT = 2, OS_TASK_LOADABLE = 4;
constexpr uint32_t OS_YIELD_DATA_SIZE = 0x900;
constexpr uint32_t NTSC_VI_CLOCK = 48681812;

uint8_t* g_rdram = nullptr;
int32_t e20_entry = 0;

}  // namespace

// librecomp code checks this flag; the research host never quits by it.
std::atomic_bool exited = false;

// Diagnostics: task starts, then SP, DP, AI and VI interrupts handled.
extern "C" uint64_t e20_counts[5] = {};

namespace {

struct Event {
    PTR(OSMesgQueue) mq = NULLPTR;
    OSMesg msg = 0;
};
Event ev_sp, ev_dp, ev_ai, ev_si;

struct Vi {
    PTR(OSViMode) mode = NULLPTR;
    PTR(void) framebuffer = NULLPTR;
    PTR(void) next_framebuffer = NULLPTR;
    uint32_t features = 0;
    bool black = false;
    bool repeat_line = false;
    float x_scale = 1.0f, y_scale = 1.0f;
    PTR(OSMesgQueue) mq = NULLPTR;
    OSMesg msg = 0;
    int retrace_count = 1;
    int retrace_left = 1;
} vi;

struct Timer {
    PTR(OSTimer) timer;
    uint64_t deadline;
    uint64_t interval;
    PTR(OSMesgQueue) mq;
    OSMesg msg;
};
std::vector<Timer> timers;

// osGetCount clamp (liveness rule): never backwards, and charge each call.
uint64_t last_count = 0, count_calls = 0, count_base = 0;

uint32_t phys(uint32_t vaddr) { return vaddr & 0x1FFFFFFF; }

uint32_t rd(uint32_t addr) {
    E20Op op{1, addr, 0};
    uint32_t out = 0;
    e20_regs(&op, 1, &out);
    return out;
}

void run(std::initializer_list<E20Op> ops, uint32_t* out = nullptr) {
    std::vector<E20Op> v(ops);
    uint32_t dummy[16];
    e20_regs(v.data(), v.size(), out ? out : dummy);
}

void post(const Event& e, ultramodern::EventMessageSource src) {
    if (e.mq != NULLPTR) {
        ultramodern::enqueue_external_message_src(e.mq, e.msg, false, src);
    }
}

// libultra __osViSwapContext, reproduced from the VI register protocol.
// libultra osViModeNtscLan1, the mode __osViInit starts the VI with.
const OSViMode ntsc_lan1 = {
    {0, 0, 0}, 2,
    {0x311E, 320, 0x03E52239, 0x20D, 0xC15, 0x0C150C15, 0x006C02EC, 0x200, 0},
    {{0x280, 0x400, 0x002501FF, 0x000E0204, 2}, {0x280, 0x400, 0x002501FF, 0x000E0204, 2}},
};
bool vi_started = false;

void vi_swap() {
    if (!vi_started) {
        return;
    }
    uint8_t* rdram = g_rdram;
    const OSViMode* mode = vi.mode == NULLPTR ? &ntsc_lan1 : TO_PTR(OSViMode, vi.mode);
    if (vi.next_framebuffer != NULLPTR) {
        vi.framebuffer = vi.next_framebuffer;
    }
    uint32_t field = 0;  // progressive modes only in G1
    const OSViFieldRegs& f = mode->fldRegs[field];
    uint32_t ctrl = mode->comRegs.ctrl;
    // osViSetSpecialFeatures bits: gamma 0x8, gamma dither 0x4, divot 0x10, dither filter 0x10000.
    ctrl = (ctrl & ~0x1001Cu) | (vi.features & 0x1001Cu);
    uint32_t origin = phys(vi.framebuffer) + f.origin;
    uint32_t x_scale = (uint32_t)(mode->comRegs.xScale * vi.x_scale);
    uint32_t y_scale = (uint32_t)(f.yScale * vi.y_scale);
    uint32_t h_start = vi.black ? 0 : mode->comRegs.hStart;
    uint32_t v_start = f.vStart;
    run({{0, VI_BASE + 0x04, origin},
         {0, VI_BASE + 0x08, mode->comRegs.width},
         {0, VI_BASE + 0x14, mode->comRegs.burst},
         {0, VI_BASE + 0x18, mode->comRegs.vSync},
         {0, VI_BASE + 0x1C, mode->comRegs.hSync},
         {0, VI_BASE + 0x20, mode->comRegs.leap},
         {0, VI_BASE + 0x24, h_start},
         {0, VI_BASE + 0x30, x_scale},
         {0, VI_BASE + 0x28, v_start},
         {0, VI_BASE + 0x2C, f.vBurst},
         {0, VI_BASE + 0x0C, f.vIntr},
         {0, VI_BASE + 0x34, y_scale},
         {0, VI_BASE + 0x00, ctrl}});
}

void handle_bits(uint32_t bits) {
    if (bits & MI_SP) {
        e20_counts[1]++;
        run({{0, SP_STATUS, 0x8}});  // clear SP interrupt
        post(ev_sp, ultramodern::EventMessageSource::Sp);
    }
    if (bits & MI_DP) {
        e20_counts[2]++;
        run({{0, MI_INIT_MODE, 0x800}});  // clear DP interrupt
        post(ev_dp, ultramodern::EventMessageSource::Dp);
    }
    if (bits & MI_AI) {
        e20_counts[3]++;
        run({{0, AI_STATUS, 0}});
        post(ev_ai, ultramodern::EventMessageSource::Ai);
    }
    if (bits & MI_VI) {
        e20_counts[4]++;
        run({{0, VI_BASE + 0x10, 0}});  // clear VI interrupt
        vi_swap();
        count_calls = 0;
        if (--vi.retrace_left <= 0) {
            vi.retrace_left = vi.retrace_count;
            if (vi.mq != NULLPTR) {
                ultramodern::enqueue_external_message_src(vi.mq, vi.msg, false,
                                                          ultramodern::EventMessageSource::Vi);
            }
        }
        e20_vi_field();
    }
}

bool fire_timers(uint64_t now) {
    bool fired = false;
    for (size_t i = 0; i < timers.size();) {
        if (timers[i].deadline <= now) {
            ultramodern::enqueue_external_message_src(timers[i].mq, timers[i].msg, false,
                                                      ultramodern::EventMessageSource::Timer);
            fired = true;
            if (timers[i].interval != 0) {
                timers[i].deadline += timers[i].interval;
                ++i;
            } else {
                timers.erase(timers.begin() + i);
            }
        } else {
            ++i;
        }
    }
    return fired;
}

}  // namespace

// Called by wait_for_external_message when no message is queued: every
// guest thread is blocked, so the machine advances to its next event.
extern "C" void e20_pump() {
    for (;;) {
        uint64_t now = e20_count();
        if (fire_timers(now)) {
            count_calls = 0;
            return;
        }
        uint64_t deadline = 0;
        bool has = false;
        for (auto& t : timers) {
            if (!has || t.deadline < deadline) {
                deadline = t.deadline;
                has = true;
            }
        }
        uint32_t bits = e20_wait_event(MI_SP | MI_AI | MI_VI | MI_DP, deadline, has ? 1 : 0);
        count_calls = 0;
        if (bits != 0) {
            handle_bits(bits);
            return;
        }
    }
}

// ---- Events (replacing ultramodern events.cpp) ----

extern "C" void osSetEventMesg(RDRAM_ARG OSEvent event_id, PTR(OSMesgQueue) mq_, OSMesg msg) {
    switch (event_id) {
        case OS_EVENT_SP: ev_sp = {mq_, msg}; break;
        case OS_EVENT_DP: ev_dp = {mq_, msg}; break;
        case OS_EVENT_AI: ev_ai = {mq_, msg}; break;
        case OS_EVENT_SI: ev_si = {mq_, msg}; break;
        default: break;
    }
}

extern "C" void osViSetEvent(RDRAM_ARG PTR(OSMesgQueue) mq_, OSMesg msg, u32 retrace_count) {
    vi.mq = mq_;
    vi.msg = msg;
    vi.retrace_count = retrace_count;
    vi.retrace_left = retrace_count;
}

extern "C" void osViSwapBuffer(RDRAM_ARG PTR(void) frameBufPtr) { vi.next_framebuffer = frameBufPtr; }
extern "C" void osViSetMode(RDRAM_ARG PTR(OSViMode) mode_) { vi.mode = mode_; }
extern "C" void osViSetSpecialFeatures(uint32_t func) {
    // OS_VI_GAMMA_ON 1, OFF 2, GAMMA_DITHER_ON 4, OFF 8, DIVOT_ON 0x10, OFF 0x20,
    // DITHER_FILTER_ON 0x40, OFF 0x80.
    if (func & 0x01) vi.features |= 0x8;
    if (func & 0x02) vi.features &= ~0x8u;
    if (func & 0x04) vi.features |= 0x4;
    if (func & 0x08) vi.features &= ~0x4u;
    if (func & 0x10) vi.features |= 0x10;
    if (func & 0x20) vi.features &= ~0x10u;
    if (func & 0x40) vi.features |= 0x10000;
    if (func & 0x80) vi.features &= ~0x10000u;
}
// __osViInit: osCreateViManager starts the VI black on the default mode.
extern "C" void e20_vi_init() {
    if (vi_started) {
        return;
    }
    vi_started = true;
    vi.black = true;
    vi.framebuffer = (PTR(void))0x80000000u;
    vi_swap();
}
extern "C" void osViBlack(uint8_t active) { vi.black = active != 0; }
extern "C" void osViRepeatLine(uint8_t active) { vi.repeat_line = active != 0; }
extern "C" void osViSetXScale(float scale) { vi.x_scale = scale; }
extern "C" void osViSetYScale(float scale) { vi.y_scale = scale; }
extern "C" PTR(void) osViGetNextFramebuffer() { return vi.next_framebuffer; }
extern "C" PTR(void) osViGetCurrentFramebuffer() { return vi.framebuffer; }

void ultramodern::submit_rsp_task(RDRAM_ARG PTR(OSTask) task_) { (void)task_; }
void ultramodern::send_si_message() { post(ev_si, ultramodern::EventMessageSource::Si); }
void ultramodern::init_events(RDRAM_ARG ultramodern::renderer::WindowHandle) {}
void ultramodern::join_event_threads() {}
void ultramodern::events::set_callbacks(const ultramodern::events::callbacks_t&) {}
uint32_t ultramodern::get_target_framerate(uint32_t original) { return original; }
uint32_t ultramodern::get_display_refresh_rate() { return 60; }
float ultramodern::get_resolution_scale() { return 1.0f; }
void ultramodern::trigger_config_action() {}

// ---- Timers and Count on the RCP clock (replacing timer.cpp) ----

void ultramodern::init_timers(RDRAM_ARG1) {}

extern "C" u32 osGetCount() {
    uint64_t now = e20_count() + 16 * count_calls++;
    if (now <= last_count) {
        now = last_count + 1;
    }
    last_count = now;
    return (u32)now;
}

extern "C" OSTime osGetTime() {
    (void)osGetCount();
    return last_count - count_base;
}

extern "C" void osSetTime(OSTime t) { count_base = last_count - t; }

extern "C" int osSetTimer(RDRAM_ARG PTR(OSTimer) t_, OSTime countdown, OSTime interval,
                          PTR(OSMesgQueue) mq, OSMesg msg) {
    uint64_t now = e20_count();
    timers.push_back({t_, now + (countdown != 0 ? countdown : interval), interval, mq, msg});
    return 0;
}

extern "C" int osStopTimer(RDRAM_ARG PTR(OSTimer) t_) {
    for (size_t i = 0; i < timers.size(); ++i) {
        if (timers[i].timer == t_) {
            timers.erase(timers.begin() + i);
            return 0;
        }
    }
    return -1;
}

// ---- Audio (replacing ultramodern audio.cpp and librecomp ai.cpp) ----

void ultramodern::init_audio() {}
void ultramodern::set_audio_frequency(uint32_t) {}
void ultramodern::queue_audio_buffer(RDRAM_ARG PTR(int16_t), uint32_t) {}
uint32_t ultramodern::get_remaining_audio_bytes() { return 0; }

extern "C" void osAiSetFrequency_recomp(uint8_t* rdram, recomp_context* ctx) {
    uint32_t freq = (uint32_t)ctx->r4;
    uint32_t dac = (uint32_t)((float)NTSC_VI_CLOCK / (float)freq + 0.5f);
    if (dac < 132) {
        ctx->r2 = (gpr)-1;
        return;
    }
    uint32_t bitrate = dac / 66;
    if (bitrate > 16) bitrate = 16;
    run({{0, AI_DACRATE, dac - 1}, {0, AI_BITRATE, bitrate - 1}});
    ctx->r2 = NTSC_VI_CLOCK / dac;
}

extern "C" void osAiSetNextBuffer_recomp(uint8_t* rdram, recomp_context* ctx) {
    uint32_t buf = (uint32_t)ctx->r4, size = (uint32_t)ctx->r5;
    uint32_t out[1];
    run({{1, AI_STATUS, 0}}, out);
    if (out[0] & 0x80000000u) {  // AI FIFO full
        ctx->r2 = (gpr)-1;
        return;
    }
    run({{0, AI_DRAM, phys(buf)}, {0, AI_LEN, size}, {0, AI_CONTROL, 1}});
    ctx->r2 = 0;
}

extern "C" void osAiGetLength_recomp(uint8_t* rdram, recomp_context* ctx) { ctx->r2 = rd(AI_LEN); }
extern "C" void osAiGetStatus_recomp(uint8_t* rdram, recomp_context* ctx) { ctx->r2 = rd(AI_STATUS); }

// ---- SP tasks (replacing librecomp sp.cpp) ----

static uint32_t be(uint32_t v) { return v; }

extern "C" void osSpTaskLoad_recomp(uint8_t* rdram, recomp_context* ctx) {
    OSTask* task = TO_PTR(OSTask, ctx->r4);
    OSTask t = *task;
    if (t.t.flags & OS_TASK_YIELDED) {
        t.t.ucode_data = t.t.yield_data_ptr;
        t.t.ucode_data_size = t.t.yield_data_size;
        task->t.flags &= ~OS_TASK_YIELDED;
        if (t.t.flags & OS_TASK_LOADABLE) {
            t.t.ucode = MEM_W(t.t.yield_data_ptr, OS_YIELD_DATA_SIZE - 4);
        }
    }
    // Task words in machine order, pointers made physical.
    const uint32_t* w = reinterpret_cast<const uint32_t*>(&t);
    uint32_t words[16];
    for (int i = 0; i < 16; ++i) {
        uint32_t v = w[i];
        bool pointer = i == 2 || i == 4 || i == 6 || i == 8 || i == 10 || i == 11 || i == 12 || i == 14;
        words[i] = be(pointer && v != 0 ? phys(v) : v);
    }
    uint32_t addr = e20_store_bridge(0, words, 16);
    run({{0, SP_STATUS, 0x2B00},  // clear SIG0-2, set interrupt on break
         {0, SP_PC, 0x04001000},
         {2, SP_DMA_BUSY, 0x1},
         {0, SP_MEM_ADDR, 0x04000FC0},
         {0, SP_DRAM_ADDR, addr},
         {0, SP_RD_LEN, sizeof(OSTask) - 1},
         {2, SP_DMA_BUSY, 0x1},
         {0, SP_MEM_ADDR, 0x04001000},
         {0, SP_DRAM_ADDR, phys(t.t.ucode_boot)},
         {0, SP_RD_LEN, t.t.ucode_boot_size - 1},
         {2, SP_DMA_BUSY, 0x1}});
}

extern "C" void osSpTaskStartGo_recomp(uint8_t* rdram, recomp_context* ctx) {
    e20_counts[0]++;
    run({{2, SP_DMA_BUSY, 0x1}, {0, SP_STATUS, 0x125}});
    e20_task_started();
}

extern "C" void osSpTaskYield_recomp(uint8_t* rdram, recomp_context* ctx) {
    run({{0, SP_STATUS, 0x400}});  // set SIG0 (yield request)
}

extern "C" void osSpTaskYielded_recomp(uint8_t* rdram, recomp_context* ctx) {
    OSTask* task = TO_PTR(OSTask, ctx->r4);
    uint32_t status = rd(SP_STATUS);
    uint32_t result = (status & 0x100) ? OS_TASK_YIELDED : 0;  // SIG1: yielded
    if (status & 0x80) {                                        // SIG0: yield requested
        task->t.flags |= result;
        task->t.flags &= ~OS_TASK_DP_WAIT;
    }
    ctx->r2 = result;
}

extern "C" void __osSpSetPc_recomp(uint8_t* rdram, recomp_context* ctx) {
    run({{0, SP_PC, (uint32_t)ctx->r4}});
}

// ---- Input: exact poll-script values ----

extern "C" bool e20_exact_input(uint16_t* buttons, int8_t* x, int8_t* y) {
    return e20_next_input(buttons, x, y) != 0 || true;
}

// ---- Pieces of librecomp's recomp.cpp the research host provides ----

extern "C" recomp_func_t* get_function(int32_t addr);

void run_thread_function(uint8_t* rdram, uint64_t addr, uint64_t sp, uint64_t arg) {
    recomp_context ctx{};
    ctx.r29 = sp;
    ctx.r4 = arg;
    ctx.mips3_float_mode = 0;
    ctx.f_odd = &ctx.f0.u32h;
    get_function((int32_t)addr)(rdram, &ctx);
}

recomp::SaveType recomp::get_save_type() { return recomp::SaveType::Eep4k; }
bool recomp::eeprom_allowed() { return true; }
bool recomp::sram_allowed() { return false; }
bool recomp::flashram_allowed() { return false; }

// Post-freeze change 2 of the BK transfer: games that call the SDK's status
// register accessors from their own code (BK's boot code does) need them as
// services; COP0 stays out of the interpreter. Interrupt enable is the
// runtime's business, so the guest sees interrupts enabled and its writes
// have no effect, as with __osDisableInt/__osRestoreInt.
extern "C" void __osGetSR_recomp(uint8_t* rdram, recomp_context* ctx) {
    ctx->r2 = (int32_t)0x2000FF01;  // CU1, all interrupt masks, IE
}
extern "C" void __osSetSR_recomp(uint8_t* rdram, recomp_context* ctx) {}

// Refused and reported under N1: guest TLB use, breaks, bad jump tables.
// ---- TLB: guest pages aliased onto game memory ----
//
// Game memory is a shared memory file. A mapped TLB page is the same file
// page mapped again where generated code looks for that virtual address
// (rdram + vaddr - 0x80000000), so both names see one byte and the memory
// sync, which reads physical pages, stays exact.

namespace {
int rdram_fd = -1;
constexpr size_t rdram_file_size = 8u << 20;
struct TlbPage {
    uint64_t offset;
    size_t size;
    uint64_t physical;
};
std::vector<TlbPage> tlb_pages;

uint64_t tlb_offset(uint32_t vaddr) { return (uint64_t)(uint32_t)(vaddr - 0x80000000u); }

void tlb_unmap_all() {
    for (const TlbPage& p : tlb_pages) {
        mmap(g_rdram + p.offset, p.size, PROT_NONE, MAP_ANON | MAP_PRIVATE | MAP_FIXED, -1, 0);
    }
    tlb_pages.clear();
}

void tlb_map(uint32_t vaddr, uint32_t paddr, size_t size) {
    if (paddr == 0xFFFFFFFFu) {
        return;  // invalid half
    }
    paddr &= 0x1FFFFFFF;
    uint64_t offset = tlb_offset(vaddr);
    if (offset < recomp::mem_size || paddr + size > rdram_file_size) {
        fprintf(stderr, "e20: refused: TLB mapping 0x%08X -> 0x%08X\n", vaddr, paddr);
        std::exit(3);
    }
    void* at = mmap(g_rdram + offset, size, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_FIXED,
                    rdram_fd, paddr);
    if (at == MAP_FAILED) {
        fprintf(stderr, "e20: TLB alias failed\n");
        std::exit(3);
    }
    tlb_pages.push_back({offset, size, paddr});
}
}  // namespace

// A store through a TLB alias marks the physical line it reaches.
extern "C" void e20_dirty_far(uint64_t offset) {
    for (const TlbPage& p : tlb_pages) {
        if (offset >= p.offset && offset - p.offset < p.size) {
            e20_mark_range(p.physical + (offset - p.offset), 1);
            return;
        }
    }
    // Outside game memory and every alias: the store itself would fault.
}

// osMapTLB(index, pm, vaddr, evenpaddr, oddpaddr, asid)
extern "C" void osMapTLB_recomp(uint8_t* rdram, recomp_context* ctx) {
    uint32_t mask = (uint32_t)ctx->r5;
    size_t page = (((size_t)mask | 0x1FFF) + 1) / 2;
    uint32_t vaddr = (uint32_t)ctx->r6;
    tlb_map(vaddr, (uint32_t)ctx->r7, page);
    tlb_map(vaddr + (uint32_t)page, (uint32_t)MEM_W(0x10, ctx->r29), page);
}

extern "C" void e20_unmap_tlb_all() { tlb_unmap_all(); }
extern "C" void do_break(uint32_t vram) {
    fprintf(stderr, "e20: break at 0x%08X\n", vram);
    std::exit(3);
}
extern "C" void switch_error(const char* func, uint32_t vram, uint32_t jtbl) {
    fprintf(stderr, "e20: jump table out of range in %s at 0x%08X (0x%08X)\n", func, vram, jtbl);
    std::exit(3);
}

// libultra internals the runtime does not provide; reaching one is reported.
#define E20_UNPROVIDED(name)                                              \
    extern "C" void name(uint8_t*, recomp_context*) {                     \
        fprintf(stderr, "e20: refused: unprovided service %s\n", #name); \
        std::exit(3);                                                     \
    }
// IDO conversion helpers librecomp does not supply (argument in $f12,
// result in $v0:$v1).
static void e20_put_u64(recomp_context* ctx, uint64_t v) {
    ctx->r2 = (int32_t)(v >> 32);
    ctx->r3 = (int32_t)v;
}
extern "C" void __d_to_ll_recomp(uint8_t*, recomp_context* ctx) { e20_put_u64(ctx, (uint64_t)(int64_t)ctx->f12.d); }
extern "C" void __d_to_ull_recomp(uint8_t*, recomp_context* ctx) { e20_put_u64(ctx, (uint64_t)ctx->f12.d); }
extern "C" void __f_to_ull_recomp(uint8_t*, recomp_context* ctx) { e20_put_u64(ctx, (uint64_t)ctx->f12.fl); }

E20_UNPROVIDED(send_recomp)
E20_UNPROVIDED(string_to_u32_recomp)
E20_UNPROVIDED(__osGetCause_recomp)

// ---- Start ----

extern "C" int e20_runtime_main(const uint8_t* rom, size_t rom_len, uint32_t mem_size, uint32_t entry) {
    uint8_t* rdram = (uint8_t*)mmap(nullptr, recomp::allocation_size, PROT_NONE,
                                    MAP_ANON | MAP_PRIVATE, -1, 0);
    rdram_fd = memfd_create("e20-rdram", 0);
    if (rdram == MAP_FAILED || rdram_fd < 0 || ftruncate(rdram_fd, rdram_file_size) != 0 ||
        mprotect(rdram, recomp::mem_size, PROT_READ | PROT_WRITE) != 0 ||
        mmap(rdram, rdram_file_size, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_FIXED, rdram_fd, 0) ==
            MAP_FAILED) {
        fprintf(stderr, "e20: rdram mapping failed\n");
        return 1;
    }
    g_rdram = rdram;
    e20_entry = (int32_t)entry;  // where IPL3 left the CPU
    recomp::set_rom_contents(std::vector<uint8_t>(rom, rom + rom_len));
    e20_attach(rdram);

    std::thread game([rdram, mem_size]() {
        ultramodern::set_native_thread_name("e20 game");
        ultramodern::set_entrypoint_thread();
        ultramodern::init_thread_cleanup();
        recomp_context context{};
        e20_save_buffer(512);  // 4 Kbit EEPROM, erased
        // One standard controller on port 1 with no pak, as the route's
        // ordinary player run; its input comes from the poll script.
        ultramodern::input::callbacks_t input{};
        input.get_connected_device_info = [](int port) {
            return ultramodern::input::connected_device_info_t{
                port == 0 ? ultramodern::input::Device::Controller : ultramodern::input::Device::None,
                ultramodern::input::Pak::None};
        };
        ultramodern::input::set_callbacks(input);
        // Links librecomp's OS initialize services, which a build with no
        // generated call to them would otherwise leave out.
        static recomp_func_t* volatile keep = osInitialize_recomp;
        (void)keep;
        e20_register_sections();
        recomp::overlays::init_overlays();
        if (e20_synthetic()) {
            // Every learned function is a candidate, used once its words match.
            e20_synthetic_attach(rdram);
            e20_synthetic_register();
        } else {
            // The main segment IPL3 loaded (ROM 0x1000, 1 MiB at the entry point).
            load_overlays(0x1000, e20_entry, 0x100000);
        }
        context.f_odd = &context.f0.u32h;
        context.mips3_float_mode = false;
        MEM_W((int32_t)0x80000318, 0) = mem_size;  // osMemSize: the game is told 4 MiB
        try {
            if (getenv("E20_ZERO_CODE") || e20_synthetic()) {
                get_function((int32_t)e20_entry)(rdram, &context);
            } else {
                recomp_entrypoint(rdram, &context);
            }
        } catch (ultramodern::thread_terminated&) {
        }
    });
    game.join();
    for (;;) {
        std::this_thread::sleep_for(std::chrono::seconds(1));
    }
}
