// SPDX-License-Identifier: GPL-3.0-or-later
//
// VR4300 instruction semantics shared by the interpreter and generated code.
// Generated code passes constant words, so the compiler folds the decode.
//
// Each operation either completes with the exact architectural result (less
// the FPU Inexact flag) or returns 0 before any effect. A refused word goes
// to Pinch64's reference step. Refusals include every device address,
// exception, subnormal, NaN, infinity and reserved encoding, and every COP0
// word but the moves of Status that `op_10` allows.
#pragma once
#include <math.h>
#include <stdint.h>
#include <string.h>

typedef uint8_t u8;
typedef uint32_t u32;
typedef uint64_t u64;
typedef int32_t s32;
typedef int64_t s64;

#define AI static inline __attribute__((always_inline))
#define UNLIKELY(x) __builtin_expect(!!(x), 0)

enum { WAYS = 8192 };
enum { NO_READ = 1, NO_WRITE = 2, UNFILLED = 4 };
// In a data cache record: the line was written since it was filled.
// And RDRAM would still hold the bytes in `unwritten`, for SP DMA.
enum { CHANGED = 1 << 30, UNWRITTEN = 1 << 29, FLAGS = CHANGED | UNWRITTEN };
// GUARD_READ and GUARD_WRITE say that deferred RDP output is the only reason
// for the refusal three bits below, so an exact test can lift it.
enum { GUARD_READ = NO_READ << 3, GUARD_WRITE = NO_WRITE << 3 };
enum { INTERPRET = 0, QUANTUM = 1, STEP = 2, IDLE = 3, NEXT = 4, PUBLISH = 5 };

// A region that `find` found for PC, while `generation` is that of all code
// and the CPU can read its pages.
struct Ctx;
typedef struct Way {
  int (*run)(struct Ctx *);
  u32 pc, generation, first_page, last_page, region;
} Way;

enum { POSTED = 128 };

typedef struct Ctx {
  u64 *r;
  u64 *f;
  u64 *hi, *lo;
  u32 *fcsr;
  // COP0 Status, what MTC0 last wrote, and Cause. Null refuses all of COP0.
  u32 *status;
  u64 *write_latch;
  u32 cause;
  // RDRAM banks touched as in exact steps, one bit per MiB.
  u32 stepped_banks;
  u8 *ram;
  u8 *hidden;
  u64 *written;
  u32 *map;
  // One byte per 4 KiB of RAM: whether some 32-byte line holds valid code.
  const u8 *code_pages;
  const u8 *code_lines;
  u64 pc, branch_pc, resume_pc;
  s64 left;
  // The line, plus one, in each line of the guest's instruction cache.
  u32 *fetched;
  u64 fills;
  s64 fill_cost;
  // The same for its data cache.
  u32 *data;
  u8 (*unwritten)[16];
  // The lines of RDRAM that changed after the time that the running RSP has
  // reached, oldest first, what each held before, and how many entries.
  u32 *posted;
  u8 (*posted_old)[16];
  u32 *posts;
  u64 data_fills;
  s64 data_fill_cost;
  // Time that instructions took beyond the first, fills apart.
  u64 stalls;
  u32 slot, cop1, fast_fp, full;
  // The top three bits of an address whose stores the data cache keeps.
  u32 cached_segment;
  u32 rsp_runs;
  u32 (*fill)(void *, u32);
  void *fill_with;
  // Whether deferred RDP output leaves this address alone.
  int (*clear)(void *, u32, int);
  // Optional notification before a store to a prepared line. The store
  // itself marks the code stale, even without an observer.
  void (*code_store)(void *, u32, u32);
  void (*hot)(void *, u32);
  void *engine;
  u32 *entries;
  uint16_t *heat;
  u32 ram_bytes;
  u32 learn;
  // Set when a store changes a line that holds prepared code.
  u32 stale;
  // Set when an access must wait for deferred RDP output at `publish_at`.
  u32 publish, publish_at, publish_store;
  u64 interpreted, native, native_calls;
  // Of `native`, what ran one instruction at a time.
  u64 stepped;
  // Instructions that each region ran, and the one that `find` found.
  u64 *ran;
  u32 found;
  Way *ways;
  // Changes with every change to what `find` can find.
  const u32 *generation;
  // Reads of FCSR while an Inexact that was kept out of it is missing.
  u32 inexact_missing;
  u64 inexact_reads;
  // Optional interpreter output for one burst. Each row is the original
  // 64-bit PC and the word as fetched. No generated entry writes here.
  u64 (*fallback)[2];
  u64 fallback_limit;
  u64 fallback_count;
  // Only for one compiled word after device sync. Start and store length
  // in RAM on success, length zero for a load.
  u32 *merge;
} Ctx;

AI u64 sx(u32 v) { return (u64)(s64)(s32)v; }
AI u32 be32(const u8 *p) {
  u32 v;
  memcpy(&v, p, 4);
  return __builtin_bswap32(v);
}

// Calls that are seldom made keep every register, so that the code around
// them need not save any. Clang before 17 loses the result of such a call.
#if __clang_major__ >= 17
#define SELDOM static __attribute__((noinline, cold, preserve_most, unused))
#else
#define SELDOM static __attribute__((noinline, cold, unused))
#endif

// The map entry E of VA has a flag of REFUSE.
SELDOM u32 refused(Ctx *c, u32 va, u32 e, u32 refuse) {
  if (e & UNFILLED) {
    e = c->fill(c->fill_with, va);
    c->map[va >> 12] = e;
  }
  if ((e & refuse) && (e & (refuse << 3))) {
    const u32 pa = (e & ~0xfffu) | (va & 0xfff);
    if (c->clear(c->engine, pa, refuse == NO_WRITE)) return e & ~refuse;
    c->publish = 1;
    c->publish_at = pa;
    c->publish_store = refuse == NO_WRITE;
  }
  return e;
}
AI u32 page(Ctx *c, u64 va, u32 refuse) {
  if (UNLIKELY(sx((u32)va) != va)) return NO_READ | NO_WRITE;
  const u32 e = c->map[(u32)va >> 12];
  return UNLIKELY(e & refuse) ? refused(c, (u32)va, e, refuse) : e;
}

// The instruction at VA, physical address PA, completed: fill its line if
// absent. The index is virtual and the tag physical, as in the VR4300.
AI void fetched(Ctx *c, u32 va, u32 pa) {
  u32 *held = &c->fetched[va >> 5 & 511];
  const u32 line = (pa >> 5) + 1;
  if (UNLIKELY(*held != line)) {
    *held = line;
    c->left -= c->fill_cost;
    c->fills++;
  }
}

// Add an entry, or refuse if the list is full.
AI int post(Ctx *c, u32 line, const u8 *old) {
  if (*c->posts >= POSTED) return 0;
  c->posted[*c->posts] = line;
  memcpy(c->posted_old[(*c->posts)++], old, 16);
  return 1;
}
// The record at INDEX held a changed line, plus one, until another replaced it.
// A full list cannot stop that, so it then shows all.
SELDOM void evict(Ctx *c, u32 index, u32 line) {
  if (!post(c, line - 1, c->unwritten[index])) *c->posts = 0;
}
// Before a store that is not through cached KSEG0 and can be uncached: show the
// line, once the RSP reaches the CPU's time.
SELDOM int post_store(Ctx *c, u32 pa) {
  const u32 index = pa >> 4 & 511, line = pa >> 4, held = c->data[index];
  const int kept = (held & UNWRITTEN) && (held & ~FLAGS) == line + 1;
  if (c->rsp_runs && !(*c->posts && c->posted[*c->posts - 1] == line) &&
      !post(c, line, kept ? c->unwritten[index] : c->ram + (pa & ~15u)))
    return 0;
  if (kept) c->data[index] = held & ~UNWRITTEN;
  return 1;
}

// The same for the data of a load or store. It must complete. A store marks
// the line as changed, which only CACHE looks at.
AI void accessed(Ctx *c, u32 va, u32 pa, u32 changed) {
  u32 *held = &c->data[va >> 4 & 511];
  const u32 line = (pa >> 4) + 1, was = *held;
  *held = was | changed;
  if (UNLIKELY((was & ~FLAGS) != line)) {
    c->left -= c->data_fill_cost;
    c->data_fills++;
    *held = line | changed;
    if (UNLIKELY(was & UNWRITTEN) && c->rsp_runs) evict(c, va >> 4 & 511, was & ~FLAGS);
  }
}

// Before a store through cached KSEG0: keep what RDRAM holds until the line is
// written back.
AI void withhold(Ctx *c, u32 va, u32 pa) {
  u32 *held = &c->data[pa >> 4 & 511];
  if (va >> 29 == c->cached_segment && !(*held & UNWRITTEN)) {
    *held |= UNWRITTEN;
    memcpy(c->unwritten[pa >> 4 & 511], c->ram + (pa & ~15u), 16);
  }
}

// The whole pipeline waits after an instruction that completes. The costs are
// those of `cpu_stall.rs` in the core.
AI void stall(Ctx *c, u32 n) {
  c->left -= n;
  c->stalls += n;
}

// Sets of major opcodes, one bit each.
#define OP(n) (1ull << (n))
enum : u64 {
  LOADS = 0xffull << 0x20 | OP(0x37),
  STORES = 0x7full << 0x28 | OP(0x39) | OP(0x3d) | OP(0x3f),
  // The first two are LDL and LDR.
  TRANSFERS = OP(0x1a) | OP(0x1b) | LOADS | STORES | OP(0x31) | OP(0x35),
};
AI int is_in(u64 set, u32 w) { return set >> (w >> 26) & 1; }

// What W waits for the word after it, outside a delay slot: a load if that
// names its register, and a store if that uses the data cache.
AI u32 waits(u32 w, u32 next) {
  if (is_in(LOADS, w)) {
    const u32 rt = (w >> 16) & 31;
    const int first = ((next >> 21) & 31) == rt, second = ((next >> 16) & 31) == rt;
    if (!(first | second) || rt == 0) return 0;
    switch (next >> 26) {
      case 2: case 3: return 0;  // J, JAL
      case 0x10: case 0x11: return second && ((next >> 21) & 31) < 8;
      case 0x31: case 0x35: case 0x39: case 0x3d: return first;  // rt is an FPR.
      case 0x2f: return first && ((next >> 16) & 31) == 5;
      default: return 1;
    }
  }
  return is_in(STORES, w) && is_in(TRANSFERS, next);
}
// A word that ends a page is taken not to wait.
AI int ends_page(u64 pc) { return (pc & 0xffc) == 0xffc; }

// Instructions completed, up to a constant.
AI u64 completed(const Ctx *c) {
  return 0 - (u64)c->left - c->fills * (u64)c->fill_cost -
         c->data_fills * (u64)c->data_fill_cost - c->stalls;
}

AI int readable(Ctx *c, u64 va, u32 *pa) {
  u32 e = page(c, va, NO_READ);
  *pa = (e & ~0xfffu) | ((u32)va & 0xfff);
  return !UNLIKELY(e & NO_READ);
}

// The last thing that can refuse a load, as `store_at` is for a store.
AI int load_at(Ctx *c, u64 va, u32 *pa) {
  if (!readable(c, va, pa)) return 0;
  accessed(c, (u32)va, *pa, 0);
  return 1;
}

SELDOM void code_stored(Ctx *c, u32 pa) {
  c->stale = 1;
  if (c->code_store) c->code_store(c->engine, pa, 8);
}
// The interpreter and generated functions both request notification here.
// A caller unable to handle invalidation must refuse before the write.
AI int store_at(Ctx *c, u64 va, u32 *pa, int interpreter) {
  u32 e = page(c, va, NO_WRITE);
  if (UNLIKELY(e & NO_WRITE)) return 0;
  *pa = (e & ~0xfffu) | ((u32)va & 0xfff);
  const int code = UNLIKELY(c->code_pages[*pa >> 12]) && c->code_lines[*pa >> 5];
  if (code && !interpreter) return 0;
  if (UNLIKELY((u32)va >> 29 != c->cached_segment) && !post_store(c, *pa)) return 0;
  if (code) code_stored(c, *pa);
  accessed(c, (u32)va, *pa, CHANGED);
  withhold(c, (u32)va, *pa);
  return 1;
}

// Hidden RDRAM and the written-page record, as `hidden_rdram::transfer`.
AI void touched(Ctx *c, u32 pa) { c->written[pa >> 18] |= 1ull << ((pa >> 12) & 63); }
AI void put(Ctx *c, u32 pa, u64 v, u32 n) {
  touched(c, pa);
  u8 *h = c->hidden + (pa >> 1);
  if (n == 1) {
    c->ram[pa] = (u8)v;
    *h = pa & 1 ? (*h & 2) | (v & 1) : *h & 1;
  } else if (n == 2) {
    uint16_t b = __builtin_bswap16((uint16_t)v);
    memcpy(c->ram + pa, &b, 2);
    *h = (v & 1) * 3;
  } else if (n == 4) {
    u32 b = __builtin_bswap32((u32)v);
    memcpy(c->ram + pa, &b, 4);
    h[0] = ((v >> 16) & 1) * 3;
    h[1] = (v & 1) * 3;
  } else {
    u64 b = __builtin_bswap64(v);
    memcpy(c->ram + pa, &b, 8);
    for (int i = 0; i < 4; i++) h[i] = ((v >> (48 - 16 * i)) & 1) * 3;
  }
}
AI void put_bytes(Ctx *c, u32 pa, const u8 *b, u32 n) {
  touched(c, pa);
  memcpy(c->ram + pa, b, n);
  for (u32 i = pa; i < pa + n;) {
    u8 *h = c->hidden + (i >> 1);
    if (!(i & 1) && i + 1 < pa + n) {
      *h = (c->ram[i + 1] & 1) * 3;
      i += 2;
    } else {
      *h = i & 1 ? (*h & 2) | (c->ram[i] & 1) : *h & 1;
      i++;
    }
  }
}

#define SETR(i, v)              \
  do {                          \
    u64 v_ = (v);               \
    if (i) r[i] = v_;           \
  } while (0)

// Single and double operands that need no exception or special result.
AI float f32_of(u64 b) { u32 w = (u32)b; float v; memcpy(&v, &w, 4); return v; }
AI double f64_of(u64 b) { double v; memcpy(&v, &b, 8); return v; }
AI u64 of_f32(float v) { u32 w; memcpy(&w, &v, 4); return w; }
AI u64 of_f64(double v) { u64 w; memcpy(&w, &v, 8); return w; }
AI int ok32(u64 b) {
  u32 m = (u32)b & 0x7fffffff;
  return m == 0 || (m - 0x00800000u) < 0x7f000000u;
}
AI int ok64(u64 b) {
  u64 m = b & 0x7fffffffffffffffull;
  return m == 0 || (m - 0x0010000000000000ull) < 0x7fe0000000000000ull;
}
// A result strictly inside the normal range rounded there on its own.
AI int inside32(u64 b) { return (((u32)b & 0x7fffffff) - 0x00800001u) < 0x7effffffu; }
AI int inside64(u64 b) {
  return ((b & 0x7fffffffffffffffull) - 0x0010000000000001ull) < 0x7fdfffffffffffffull;
}
AI int zero32(u64 b) { return ((u32)b & 0x7fffffff) == 0; }
AI int zero64(u64 b) { return (b << 1) == 0; }

#define FP_DECODE                                                           \
  const u32 fmt = (w >> 21) & 31, ft = (w >> 16) & 31, fs = (w >> 11) & 31; \
  const u32 fd = (w >> 6) & 31, fn = w & 63;                                \
  u64 *const f = c->f;                                                      \
  if (!c->cop1) return 0;                                                   \
  const u64 a = f[c->full ? fs : fs & ~1u];                                 \
  (void)fmt; (void)ft; (void)fd; (void)fn; (void)a;

AI int fp_s_binary(Ctx *c, u32 w) {
  FP_DECODE
  if (!c->fast_fp) return 0;
  const u64 b = f[ft];
  if (!ok32(a) || !ok32(b)) return 0;
  const float x = f32_of(a), y = f32_of(b);
  u64 d;
  if (fn <= 1) {
    d = of_f32(fn == 0 ? x + y : x - y);
    if (!inside32(d) && !zero32(d)) return 0;
  } else if (fn == 2) {
    d = of_f32(x * y);
    if (!inside32(d) && !(zero32(a) || zero32(b))) return 0;
  } else {
    if (zero32(b)) return 0;
    d = of_f32(x / y);
    if (!inside32(d) && !zero32(a)) return 0;
  }
  *c->fcsr &= ~0x0003f000u;
  f[fd] = d;
  // Zero operands finish early, as does a multiply by a power of two.
  if (zero32(a) || zero32(b) || (fn == 2 && (!(a & 0x007fffffu) || !(b & 0x007fffffu)))) stall(c, 1);
  else stall(c, fn <= 1 ? 2 : fn == 2 ? 4 : 28);
  return 1;
}
AI int fp_s_compare(Ctx *c, u32 w) {
  FP_DECODE
  if (!c->fast_fp || fd) return 0;
  const float x = f32_of(a), y = f32_of(f[ft]);
  if (x != x || y != y) return 0;
  const u32 rel = x < y ? 4 : x == y ? 2 : 0;
  *c->fcsr = (*c->fcsr & ~0x0083f000u) | (fn & rel ? 0x00800000u : 0);
  return 1;
}
AI int fp_d_binary(Ctx *c, u32 w) {
  FP_DECODE
  if (!c->fast_fp) return 0;
  const u64 b = f[ft];
  if (!ok64(a) || !ok64(b)) return 0;
  const double x = f64_of(a), y = f64_of(b);
  u64 d;
  if (fn <= 1) {
    d = of_f64(fn == 0 ? x + y : x - y);
    if (!inside64(d) && !zero64(d)) return 0;
  } else if (fn == 2) {
    d = of_f64(x * y);
    if (!inside64(d) && !(zero64(a) || zero64(b))) return 0;
  } else {
    if (zero64(b)) return 0;
    d = of_f64(x / y);
    if (!inside64(d) && !zero64(a)) return 0;
  }
  *c->fcsr &= ~0x0003f000u;
  f[fd] = d;
  // Zero operands finish early, as does a multiply by a power of two.
  if (zero64(a) || zero64(b) || (fn == 2 && (!(a & 0x000fffffffffffffull) || !(b & 0x000fffffffffffffull)))) stall(c, 1);
  else stall(c, fn <= 1 ? 2 : fn == 2 ? 7 : 57);
  return 1;
}
AI int fp_d_compare(Ctx *c, u32 w) {
  FP_DECODE
  if (!c->fast_fp || fd || (!c->full && ((fs | ft) & 1))) return 0;
  const double x = f64_of(a), y = f64_of(f[ft]);
  if (x != x || y != y) return 0;
  const u32 rel = x < y ? 4 : x == y ? 2 : 0;
  *c->fcsr = (*c->fcsr & ~0x0083f000u) | (fn & rel ? 0x00800000u : 0);
  return 1;
}
// Beyond the first clock of a completed conversion, root or sign change.
AI u32 fp_waits(u32 fmt, u32 fn, u64 a) {
  if (fmt == 20) return (u32)a ? 4 : 1;
  if (fmt == 21) return a ? 4 : 1;
  const int single = fmt == 16;
  if (fn == 4) return (single ? zero32(a) : zero64(a)) ? 1 : single ? 28 : 57;
  if (fn == 0x20) return 1;
  return fn == 5 || fn == 7 || fn == 0x21 ? 0 : 4;
}
AI int fp_arith(Ctx *c, u32 w) {
  FP_DECODE
  if (fn == 6 && ft == 0 && (fmt | 1) == 17) {  // MOV leaves the causes.
    f[fd] = a;
    return 1;
  }
  if (!c->fast_fp) return 0;
  u64 d;
  if (fmt == 16) {
    if (fn <= 3) return fp_s_binary(c, w);
    if ((fn & 0x30) == 0x30) return fp_s_compare(c, w);
    {
      if (ft || !ok32(a)) return 0;
      const float x = f32_of(a);
      switch (fn) {
        case 4:
          if ((a & 0x80000000u) && !zero32(a)) return 0;
          d = of_f32(sqrtf(x));
          break;
        case 5: d = (u32)a & 0x7fffffff; break;
        case 7: d = (u32)a ^ 0x80000000u; break;
        case 0x21: d = of_f64((double)x); break;
        default: goto to_fixed32;
      }
    }
    goto done;
  to_fixed32:;
    const double x = f32_of(a);
    double t;
    switch (fn) {
      case 0x08: case 0x0c: case 0x24: case 0x25: t = nearbyint(x); break;
      case 0x09: case 0x0d: t = trunc(x); break;
      case 0x0a: case 0x0e: t = ceil(x); break;
      case 0x0b: case 0x0f: t = floor(x); break;
      default: return 0;
    }
    if ((fn & 0x3c) == 8 || fn == 0x25) {
      if (!(fabs(x) < 9007199254740992.0)) return 0;
      d = (u64)(s64)t;
    } else {
      if (!(x >= -2147483648.0 && x < 2147483648.0 && t < 2147483648.0)) return 0;
      d = (u32)(s32)t;
    }
  } else if (fmt == 17) {
    if (fn <= 3) return fp_d_binary(c, w);
    if ((fn & 0x30) == 0x30) return fp_d_compare(c, w);
    {
      if (ft || !ok64(a)) return 0;
      const double x = f64_of(a);
      double t;
      switch (fn) {
        case 4:
          if ((a >> 63) && !zero64(a)) return 0;
          d = of_f64(sqrt(x));
          goto done;
        case 5: d = a & 0x7fffffffffffffffull; goto done;
        case 7: d = a ^ 0x8000000000000000ull; goto done;
        case 0x20:
          d = of_f32((float)x);
          if (!inside32(d) && !zero64(a)) return 0;
          goto done;
        case 0x08: case 0x0c: case 0x24: case 0x25: t = nearbyint(x); break;
        case 0x09: case 0x0d: t = trunc(x); break;
        case 0x0a: case 0x0e: t = ceil(x); break;
        case 0x0b: case 0x0f: t = floor(x); break;
        default: return 0;
      }
      if ((fn & 0x3c) == 8 || fn == 0x25) {
        if (!(fabs(x) < 9007199254740992.0)) return 0;
        d = (u64)(s64)t;
      } else {
        if (!(x >= -2147483648.0 && x < 2147483648.0 && t < 2147483648.0)) return 0;
        d = (u32)(s32)t;
      }
    }
  } else if (fmt == 20 || fmt == 21) {
    if (ft || (fn != 0x20 && fn != 0x21)) return 0;
    const s64 v = fmt == 20 ? (s64)(s32)a : (s64)a;
    if (v < -(1ll << 55) || v >= (1ll << 55)) return 0;
    d = fn == 0x20 ? of_f32((float)v) : of_f64((double)v);
  } else {
    return 0;
  }
done:
  *c->fcsr &= ~0x0003f000u;
  f[fd] = d;
  stall(c, fp_waits(fmt, fn, a));
  return 1;
}

// Conversions and roots are shared by a compiled batch.
static __attribute__((noinline, unused)) int fp_other(Ctx *c, u32 w) { return fp_arith(c, w); }

AI u32 *fpr_word(Ctx *c, u32 i) {
  return (u32 *)c->f + (c->full ? 2 * i : 2 * (i & ~1u) + (i & 1));
}

// Every instruction without control flow, one function per opcode, so that
// generated code names the one it needs. Returns 0 to refuse.
#define FIELDS Ctx *c, u64 *r, const u32 w, const int interpreter
#define DECODE                                                              \
  const u32 o = w >> 26, rs = (w >> 21) & 31, rt = (w >> 16) & 31;          \
  const u32 rd = (w >> 11) & 31, sa = (w >> 6) & 31;                        \
  const u64 imm = (u64)(s64)(int16_t)w, zimm = w & 0xffff;                  \
  const u64 a = r[rs], b = r[rt];                                           \
  u32 pa;                                                                   \
  (void)o; (void)rd; (void)sa; (void)imm; (void)zimm; (void)a; (void)b;     \
  (void)pa; (void)interpreter; (void)c;

AI int sp_00(FIELDS) {
  DECODE
  SETR(rd, sx((u32)b << sa)); return 1;
}
AI int sp_02(FIELDS) {
  DECODE
  SETR(rd, sx((u32)b >> sa)); return 1;
}
AI int sp_03(FIELDS) {
  DECODE
  SETR(rd, sx((u32)((s64)b >> sa))); return 1;
}
AI int sp_04(FIELDS) {
  DECODE
  if (sa) return 0; SETR(rd, sx((u32)b << (a & 31))); return 1;
}
AI int sp_06(FIELDS) {
  DECODE
  if (sa) return 0; SETR(rd, sx((u32)b >> (a & 31))); return 1;
}
AI int sp_07(FIELDS) {
  DECODE
  if (sa) return 0; SETR(rd, sx((u32)((s64)b >> (a & 31)))); return 1;
}
AI int sp_10(FIELDS) {
  DECODE
  if (w & 0x03ff07c0) return 0; SETR(rd, *c->hi); return 1;
}
AI int sp_12(FIELDS) {
  DECODE
  if (w & 0x03ff07c0) return 0; SETR(rd, *c->lo); return 1;
}
AI int sp_11(FIELDS) {
  DECODE
  if (w & 0x001fffc0) return 0; *c->hi = a; return 1;
}
AI int sp_13(FIELDS) {
  DECODE
  if (w & 0x001fffc0) return 0; *c->lo = a; return 1;
}
AI int sp_14(FIELDS) {
  DECODE
  if (sa) return 0; SETR(rd, b << (a & 63)); return 1;
}
AI int sp_16(FIELDS) {
  DECODE
  if (sa) return 0; SETR(rd, b >> (a & 63)); return 1;
}
AI int sp_17(FIELDS) {
  DECODE
  if (sa) return 0; SETR(rd, (u64)((s64)b >> (a & 63))); return 1;
}
AI int sp_18(FIELDS) {
  DECODE
  {  // The VR4300 uses all of RS and 35 bits of RT.
    if (w & 0xffc0) return 0;
    const u64 p = a * (u64)((s64)(b << 29) >> 29);
    *c->hi = sx((u32)(p >> 32));
    *c->lo = sx((u32)p);
    stall(c, 4);
    return 1;
  }
}
AI int sp_19(FIELDS) {
  DECODE
  {
    if (w & 0xffc0) return 0;
    const u64 p = (u64)(u32)a * (u32)b;
    *c->hi = sx((u32)(p >> 32));
    *c->lo = sx((u32)p);
    stall(c, 4);
    return 1;
  }
}
AI int sp_1a(FIELDS) {
  DECODE
  {
    // Mismatched divisor signs take the reference's measured path.
    if ((w & 0xffc0) || b == 0 || ((s32)b < 0) != ((s64)b < 0)) return 0;
    const s64 n = (s32)a, d = (s64)b;
    *c->lo = sx((u32)(n / d));
    *c->hi = sx((u32)(n % d));
    stall(c, 36);
    return 1;
  }
}
AI int sp_1b(FIELDS) {
  DECODE
  if ((w & 0xffc0) || (u32)b == 0) return 0;
    *c->lo = sx((u32)a / (u32)b);
    *c->hi = sx((u32)a % (u32)b);
    stall(c, 36);
    return 1;
}
AI int sp_1c(FIELDS) {
  DECODE
  {
    if (w & 0xffc0) return 0;
    const __int128 p = (__int128)(s64)a * (s64)b;
    *c->hi = (u64)((unsigned __int128)p >> 64);
    *c->lo = (u64)p;
    stall(c, 7);
    return 1;
  }
}
AI int sp_1d(FIELDS) {
  DECODE
  {
    if (w & 0xffc0) return 0;
    const unsigned __int128 p = (unsigned __int128)a * b;
    *c->hi = (u64)(p >> 64);
    *c->lo = (u64)p;
    stall(c, 7);
    return 1;
  }
}
AI int sp_1e(FIELDS) {
  DECODE
  if ((w & 0xffc0) || b == 0 || b == ~0ull) return 0;
    *c->lo = (u64)((s64)a / (s64)b);
    *c->hi = (u64)((s64)a % (s64)b);
    stall(c, 68);
    return 1;
}
AI int sp_1f(FIELDS) {
  DECODE
  if ((w & 0xffc0) || b == 0) return 0;
    *c->lo = a / b;
    *c->hi = a % b;
    stall(c, 68);
    return 1;
}
AI int sp_20(FIELDS) {
  DECODE
  {
    s32 v;
    if (sa || __builtin_sadd_overflow((s32)a, (s32)b, &v)) return 0;
    SETR(rd, sx((u32)v));
    return 1;
  }
}
AI int sp_21(FIELDS) {
  DECODE
  if (sa) return 0; SETR(rd, sx((u32)a + (u32)b)); return 1;
}
AI int sp_22(FIELDS) {
  DECODE
  {
    s32 v;
    if (sa || __builtin_ssub_overflow((s32)a, (s32)b, &v)) return 0;
    SETR(rd, sx((u32)v));
    return 1;
  }
}
AI int sp_23(FIELDS) {
  DECODE
  if (sa) return 0; SETR(rd, sx((u32)a - (u32)b)); return 1;
}
AI int sp_24(FIELDS) {
  DECODE
  if (sa) return 0; SETR(rd, a & b); return 1;
}
AI int sp_25(FIELDS) {
  DECODE
  if (sa) return 0; SETR(rd, a | b); return 1;
}
AI int sp_26(FIELDS) {
  DECODE
  if (sa) return 0; SETR(rd, a ^ b); return 1;
}
AI int sp_27(FIELDS) {
  DECODE
  if (sa) return 0; SETR(rd, ~(a | b)); return 1;
}
AI int sp_2a(FIELDS) {
  DECODE
  if (sa) return 0; SETR(rd, (s64)a < (s64)b); return 1;
}
AI int sp_2b(FIELDS) {
  DECODE
  if (sa) return 0; SETR(rd, a < b); return 1;
}
AI int sp_2d(FIELDS) {
  DECODE
  if (sa) return 0; SETR(rd, a + b); return 1;
}
AI int sp_2f(FIELDS) {
  DECODE
  if (sa) return 0; SETR(rd, a - b); return 1;
}
AI int sp_34(FIELDS) {
  DECODE
  return a != b;  // An untaken TEQ, as after a division.
}
AI int sp_38(FIELDS) {
  DECODE
  if (rs) return 0; SETR(rd, b << sa); return 1;
}
AI int sp_3a(FIELDS) {
  DECODE
  if (rs) return 0; SETR(rd, b >> sa); return 1;
}
AI int sp_3b(FIELDS) {
  DECODE
  if (rs) return 0; SETR(rd, (u64)((s64)b >> sa)); return 1;
}
AI int sp_3c(FIELDS) {
  DECODE
  if (rs) return 0; SETR(rd, b << (sa + 32)); return 1;
}
AI int sp_3e(FIELDS) {
  DECODE
  if (rs) return 0; SETR(rd, b >> (sa + 32)); return 1;
}
AI int sp_3f(FIELDS) {
  DECODE
  if (rs) return 0; SETR(rd, (u64)((s64)b >> (sa + 32))); return 1;
}
AI int op_08(FIELDS) {
  DECODE
  {
    s32 v;
    if (__builtin_sadd_overflow((s32)a, (s32)imm, &v)) return 0;
    SETR(rt, sx((u32)v));
    return 1;
  }
}
AI int op_09(FIELDS) {
  DECODE
  SETR(rt, sx((u32)a + (u32)imm)); return 1;
}
AI int op_0a(FIELDS) {
  DECODE
  SETR(rt, (s64)a < (s64)imm); return 1;
}
AI int op_0b(FIELDS) {
  DECODE
  SETR(rt, a < imm); return 1;
}
AI int op_0c(FIELDS) {
  DECODE
  SETR(rt, a & zimm); return 1;
}
AI int op_0d(FIELDS) {
  DECODE
  SETR(rt, a | zimm); return 1;
}
AI int op_0e(FIELDS) {
  DECODE
  SETR(rt, a ^ zimm); return 1;
}
AI int op_0f(FIELDS) {
  DECODE
  SETR(rt, sx((u32)zimm << 16)); return 1;
}
AI int op_19(FIELDS) {
  DECODE
  SETR(rt, a + imm); return 1;
}
AI int fp_move(FIELDS) {
  DECODE
  if (!c->cop1 || (w & 0x7ff)) return 0;
  switch (rs) {
    case 0: SETR(rt, sx(*fpr_word(c, rd))); return 1;
    case 1: SETR(rt, c->f[c->full ? rd : rd & ~1u]); return 1;
    case 2:
      if (rd != 31) return 0;
      c->inexact_reads += c->inexact_missing;
      SETR(rt, sx(*c->fcsr));
      return 1;
    case 4: *fpr_word(c, rd) = (u32)b; return 1;
    case 5: c->f[c->full ? rd : rd & ~1u] = b; return 1;
    default: return 0;
  }
}
AI int op_10(FIELDS) {
  DECODE
  // MFC0 and MTC0 of Status, fewer than the Fast engine's burst runs. A write
  // may only enable or disable interrupts. One that lets an interrupt in goes
  // to the exact step, which ends the slice for it.
  enum { STATUS = 12 << 11, IE = 1, EXL_ERL = 6, INTERRUPTS = 0xff00 };
  if ((w & 0xffff) != STATUS || !c->status) return 0;
  if (rs == 0) { SETR(rt, sx(*c->status)); return 1; }
  const u32 v = (u32)b;
  if (rs != 4 || ((v ^ *c->status) & ~(u32)(IE | INTERRUPTS))) return 0;
  if ((v & (IE | EXL_ERL)) == IE && (v & c->cause & INTERRUPTS)) return 0;
  *c->status = v;
  *c->write_latch = b;
  stall(c, 1);
  return 1;
}
AI int op_11(FIELDS) {
  return ((w >> 21) & 31) < 8 ? fp_move(c, r, w, interpreter) : fp_arith(c, w);
}
AI int op_20(FIELDS) {
  DECODE
  if (!load_at(c, a + imm, &pa)) return 0; SETR(rt, (u64)(s64)(int8_t)c->ram[pa]); return 1;
}
AI int op_24(FIELDS) {
  DECODE
  if (!load_at(c, a + imm, &pa)) return 0; SETR(rt, c->ram[pa]); return 1;
}
AI int op_21(FIELDS) {
  DECODE
  {
    if (((a + imm) & 1) || !load_at(c, a + imm, &pa)) return 0;
    uint16_t v;
    memcpy(&v, c->ram + pa, 2);
    v = __builtin_bswap16(v);
    SETR(rt, o == 0x21 ? (u64)(s64)(int16_t)v : v);
    return 1;
  }
}
AI int op_23(FIELDS) {
  DECODE
  {
    if (((a + imm) & 3) || !load_at(c, a + imm, &pa)) return 0;
    const u32 v = be32(c->ram + pa);
    SETR(rt, o == 0x23 ? sx(v) : v);
    return 1;
  }
}
AI int op_37(FIELDS) {
  DECODE
  {
    if (((a + imm) & 7) || !load_at(c, a + imm, &pa)) return 0;
    u64 v;
    memcpy(&v, c->ram + pa, 8);
    SETR(rt, __builtin_bswap64(v));
    return 1;
  }
}
AI int op_22(FIELDS) {
  DECODE
  {  // LWL
    if (!load_at(c, a + imm, &pa)) return 0;
    const u32 k = 8 * (pa & 3), v = be32(c->ram + (pa & ~3u));
    SETR(rt, sx((v << k) | ((u32)b & ((1u << k) - 1))));
    return 1;
  }
}
AI int op_26(FIELDS) {
  DECODE
  {  // LWR
    if (!load_at(c, a + imm, &pa)) return 0;
    const u32 k = 24 - 8 * (pa & 3), v = be32(c->ram + (pa & ~3u));
    const u32 low = ((u32)b & ~(0xffffffffu >> k)) | (v >> k);
    SETR(rt, k ? (b & 0xffffffff00000000ull) | low : sx(low));
    return 1;
  }
}
AI int op_28(FIELDS) {
  DECODE
  if (!store_at(c, a + imm, &pa, interpreter)) return 0; put(c, pa, b, 1); return 1;
}
AI int op_29(FIELDS) {
  DECODE
  if (((a + imm) & 1) || !store_at(c, a + imm, &pa, interpreter)) return 0; put(c, pa, b, 2); return 1;
}
AI int op_2b(FIELDS) {
  DECODE
  if (((a + imm) & 3) || !store_at(c, a + imm, &pa, interpreter)) return 0; put(c, pa, b, 4); return 1;
}
// LDL, LDR, SDL and SDR. Only the synchronized entry can call this.
// Translate the byte address before selecting the lanes. No cache fills.
AI int merge_double(FIELDS) {
  DECODE
  const int store = o >= 0x2c, left = !(o & 1);
  const u64 va = a + imm;
  const u32 deny = store ? NO_WRITE : NO_READ;
  const u32 e = page(c, va, deny);
  if (e & deny) return 0;
  pa = (e & ~0xfffu) | ((u32)va & 0xfff);
  const u32 k = pa & 7, n = left ? 8 - k : k + 1;
  if (!left) pa &= ~7u;
  u64 v = __builtin_bswap64(b);
  u8 *bytes = (u8 *)&v + (left ? 0 : 8 - n);
  if (store) {
    if (c->code_pages[pa >> 12] && c->code_lines[pa >> 5])
      code_stored(c, pa & ~7u);
    put_bytes(c, pa, bytes, n);
  } else {
    memcpy(bytes, c->ram + pa, n);
    SETR(rt, __builtin_bswap64(v));
  }
  c->merge[0] = pa;
  c->merge[1] = store ? n : 0;
  c->stepped_banks |= 1u << (pa >> 20 & 7);
  return 1;
}

AI int op_3f(FIELDS) {
  DECODE
  if (((a + imm) & 7) || !store_at(c, a + imm, &pa, interpreter)) return 0; put(c, pa, b, 8); return 1;
}
AI int op_2a(FIELDS) {
  DECODE
  {  // SWL
    if (!store_at(c, a + imm, &pa, interpreter)) return 0;
    const u32 v = __builtin_bswap32((u32)b);
    put_bytes(c, pa, (const u8 *)&v, 4 - (pa & 3));
    return 1;
  }
}
AI int op_2e(FIELDS) {
  DECODE
  {  // SWR
    if (!store_at(c, a + imm, &pa, interpreter)) return 0;
    const u32 v = __builtin_bswap32((u32)b), n = (pa & 3) + 1;
    put_bytes(c, pa & ~3u, (const u8 *)&v + 4 - n, n);
    return 1;
  }
}
AI int op_2f(FIELDS) {
  DECODE
  // Match integer_ir::supported_cache_op before translating the operand, but
  // leave Index Load Tag, which sets TagLo, to the exact step. Fill I and Hit
  // Write Back I leave no line changes, and Fill I takes no time here.
  const u64 supported = OP(0) | OP(1) | OP(8) | OP(9) |
                        OP(0x0d) | OP(0x10) | OP(0x11) | OP(0x14) |
                        OP(0x15) | OP(0x18) | OP(0x19);
  if (!(supported & OP(rt))) return 0;
  // CACHE: memory is coherent under this contract, so apart from a bad
  // address only the records of lines held can change.
  const u64 va = a + imm;
  if (va & 3) return 0;
  if (sx((u32)va) == va && ((u32)va >> 30) == 2) pa = (u32)va & 0x1fffffff;
  else if (!readable(c, va, &pa)) return 0;
  u32 *const code = &c->fetched[(u32)va >> 5 & 511], *const data = &c->data[(u32)va >> 4 & 511];
  const u32 held = *data & ~FLAGS, changed = *data & CHANGED, line = (pa >> 4) + 1;
  // Every operation below that ends the record shows the line.
  const int ends = rt == 0x01 || rt == 0x09 || (held != line && rt == 0x0d) ||
                   (held == line && (rt == 0x11 || rt == 0x15 || rt == 0x19));
  if (ends && (*data & UNWRITTEN) && c->rsp_runs &&
      !post(c, held - 1, c->unwritten[(u32)va >> 4 & 511]))
    return 0;
  switch (rt) {
    case 0x00: stall(c, 5); *code = 0; break;  // Index Invalidate
    case 0x08: stall(c, 6); *code = 0; break;  // Index Store Tag I
    case 0x09: stall(c, 5); *data = 0; break;  // Index Store Tag D
    case 0x10:  // Hit Invalidate I
      stall(c, *code == (pa >> 5) + 1 ? 7 : 5);
      if (*code == (pa >> 5) + 1) *code = 0;
      break;
    case 0x18: stall(c, 5); break;  // Hit Writeback I
    // Index Writeback Invalidate. The core takes 10 for a changed line on its
    // own and 17 for each of a row of them with a loop of four instructions.
    case 0x01: stall(c, changed ? 17 : held ? 6 : 4); *data = 0; break;
    case 0x0d:  // Create Dirty Exclusive
      stall(c, !changed ? 6 : held == line ? 4 : 10);
      *data = (held == line ? *data : line) | CHANGED;
      break;
    // Hit Invalidate, Hit Writeback Invalidate and Hit Writeback. The last
    // mostly runs over rows of changed lines, so it takes the 17 of a row.
    case 0x11: case 0x15: case 0x19:
      if (held != line) { stall(c, 4); break; }
      if (rt == 0x19) stall(c, changed ? 17 : 4);
      else stall(c, changed && rt == 0x15 ? 10 : 6);
      *data = rt == 0x19 ? held : 0;
      break;
  }
  return 1;
}
AI int op_31(FIELDS) {
  DECODE
  if (!c->cop1 || ((a + imm) & 3) || !load_at(c, a + imm, &pa)) return 0; *fpr_word(c, rt) = be32(c->ram + pa); return 1;
}
AI int op_35(FIELDS) {
  DECODE
  {
    if (!c->cop1 || ((a + imm) & 7) || !load_at(c, a + imm, &pa)) return 0;
    u64 v;
    memcpy(&v, c->ram + pa, 8);
    c->f[c->full ? rt : rt & ~1u] = __builtin_bswap64(v);
    return 1;
  }
}
AI int op_39(FIELDS) {
  DECODE
  if (!c->cop1 || ((a + imm) & 3) || !store_at(c, a + imm, &pa, interpreter)) return 0; put(c, pa, *fpr_word(c, rt), 4); return 1;
}
AI int op_3d(FIELDS) {
  DECODE
  if (!c->cop1 || ((a + imm) & 7) || !store_at(c, a + imm, &pa, interpreter)) return 0; put(c, pa, c->f[c->full ? rt : rt & ~1u], 8); return 1;
}

AI int op(FIELDS) {
  switch (w >> 26) {
    case 0:
      switch (w & 63) {
        case 0x00: return sp_00(c, r, w, interpreter);
        case 0x02: return sp_02(c, r, w, interpreter);
        case 0x03: return sp_03(c, r, w, interpreter);
        case 0x04: return sp_04(c, r, w, interpreter);
        case 0x06: return sp_06(c, r, w, interpreter);
        case 0x07: return sp_07(c, r, w, interpreter);
        case 0x10: return sp_10(c, r, w, interpreter);
        case 0x12: return sp_12(c, r, w, interpreter);
        case 0x11: return sp_11(c, r, w, interpreter);
        case 0x13: return sp_13(c, r, w, interpreter);
        case 0x14: return sp_14(c, r, w, interpreter);
        case 0x16: return sp_16(c, r, w, interpreter);
        case 0x17: return sp_17(c, r, w, interpreter);
        case 0x18: return sp_18(c, r, w, interpreter);
        case 0x19: return sp_19(c, r, w, interpreter);
        case 0x1a: return sp_1a(c, r, w, interpreter);
        case 0x1b: return sp_1b(c, r, w, interpreter);
        case 0x1c: return sp_1c(c, r, w, interpreter);
        case 0x1d: return sp_1d(c, r, w, interpreter);
        case 0x1e: return sp_1e(c, r, w, interpreter);
        case 0x1f: return sp_1f(c, r, w, interpreter);
        case 0x20: return sp_20(c, r, w, interpreter);
        case 0x21: return sp_21(c, r, w, interpreter);
        case 0x22: return sp_22(c, r, w, interpreter);
        case 0x23: return sp_23(c, r, w, interpreter);
        case 0x24: return sp_24(c, r, w, interpreter);
        case 0x25: return sp_25(c, r, w, interpreter);
        case 0x26: return sp_26(c, r, w, interpreter);
        case 0x27: return sp_27(c, r, w, interpreter);
        case 0x2a: return sp_2a(c, r, w, interpreter);
        case 0x2b: return sp_2b(c, r, w, interpreter);
        case 0x2d: return sp_2d(c, r, w, interpreter);
        case 0x2f: return sp_2f(c, r, w, interpreter);
        case 0x34: return sp_34(c, r, w, interpreter);
        case 0x38: return sp_38(c, r, w, interpreter);
        case 0x3a: return sp_3a(c, r, w, interpreter);
        case 0x3b: return sp_3b(c, r, w, interpreter);
        case 0x3c: return sp_3c(c, r, w, interpreter);
        case 0x3e: return sp_3e(c, r, w, interpreter);
        case 0x3f: return sp_3f(c, r, w, interpreter);
        default: return 0;
      }
    case 0x08: return op_08(c, r, w, interpreter);
    case 0x09: return op_09(c, r, w, interpreter);
    case 0x0a: return op_0a(c, r, w, interpreter);
    case 0x0b: return op_0b(c, r, w, interpreter);
    case 0x0c: return op_0c(c, r, w, interpreter);
    case 0x0d: return op_0d(c, r, w, interpreter);
    case 0x0e: return op_0e(c, r, w, interpreter);
    case 0x0f: return op_0f(c, r, w, interpreter);
    case 0x19: return op_19(c, r, w, interpreter);
    case 0x10: return op_10(c, r, w, interpreter);
    case 0x11: return op_11(c, r, w, interpreter);
    case 0x20: return op_20(c, r, w, interpreter);
    case 0x24: return op_24(c, r, w, interpreter);
    case 0x21: return op_21(c, r, w, interpreter);
    case 0x25: return op_21(c, r, w, interpreter);
    case 0x23: return op_23(c, r, w, interpreter);
    case 0x27: return op_23(c, r, w, interpreter);
    case 0x37: return op_37(c, r, w, interpreter);
    case 0x22: return op_22(c, r, w, interpreter);
    case 0x26: return op_26(c, r, w, interpreter);
    case 0x28: return op_28(c, r, w, interpreter);
    case 0x29: return op_29(c, r, w, interpreter);
    case 0x2b: return op_2b(c, r, w, interpreter);
    case 0x3f: return op_3f(c, r, w, interpreter);
    case 0x2a: return op_2a(c, r, w, interpreter);
    case 0x2e: return op_2e(c, r, w, interpreter);
    case 0x2f: return op_2f(c, r, w, interpreter);
    case 0x31: return op_31(c, r, w, interpreter);
    case 0x35: return op_35(c, r, w, interpreter);
    case 0x39: return op_39(c, r, w, interpreter);
    case 0x3d: return op_3d(c, r, w, interpreter);
    default: return 0;
  }
}

// W, in a delay slot. The Fast engine leaves COP0 there to the exact step.
AI int slot_op(Ctx *c, u64 *r, u32 w) { return w >> 26 != 0x10 && op(c, r, w, 1); }

// W, at PC and at PA in RAM, completed. A COP0 word records what an exact step
// would: no line, but its fetch for the RDRAM interface.
AI void ran(Ctx *c, u32 w, u32 pc, u32 pa) {
  if (w >> 26 == 0x10) c->stepped_banks |= 1u << (pa >> 20 & 7);
  else fetched(c, pc, pa);
}

// How a word can redirect control. Words that are not accepted here but are
// branches are refused by `op`, whose decoder does not list them.
enum { NOT_BRANCH = 0, COND, LIKELY, JUMP, JUMP_LINK, JUMP_REG, JUMP_REG_LINK, REFUSED };
AI int branch_kind(u32 w) {
  const u32 o = w >> 26, rs = (w >> 21) & 31, rt = (w >> 16) & 31;
  switch (o) {
    case 0:
      if ((w & 63) == 8) return (w & 0x001fffc0) ? REFUSED : JUMP_REG;
      if ((w & 63) == 9) return (w & 0x001f07c0) ? REFUSED : JUMP_REG_LINK;
      return NOT_BRANCH;
    case 1:
      if ((rt & ~0x13u) != 0) return NOT_BRANCH;
      if ((rt & 0x10) && rs == 31) return REFUSED;
      return rt & 2 ? LIKELY : COND;
    case 2: return JUMP;
    case 3: return JUMP_LINK;
    case 4: case 5: case 6: case 7: return COND;
    case 0x14: case 0x15: case 0x16: case 0x17: return LIKELY;
    case 0x11:
      if (rs != 8) return NOT_BRANCH;
      if (rt & ~3u) return REFUSED;
      return rt & 2 ? LIKELY : COND;
    default: return NOT_BRANCH;
  }
}

// The condition of a COND or LIKELY word, with the REGIMM link applied.
AI int taken(Ctx *c, u64 *r, u32 w, u64 pc) {
  const u32 o = w >> 26, rt = (w >> 16) & 31;
  const u64 a = r[(w >> 21) & 31];
  switch (o) {
    case 1: {
      const int t = rt & 1 ? (s64)a >= 0 : (s64)a < 0;
      if (rt & 0x10) r[31] = pc + 8;
      return t;
    }
    case 4: case 0x14: return a == r[rt];
    case 5: case 0x15: return a != r[rt];
    case 6: case 0x16: return (s64)a <= 0;
    case 7: case 0x17: return (s64)a > 0;
    default: return ((*c->fcsr >> 23) & 1) == (rt & 1);
  }
}

// Give W, a transfer of KIND at PC, its effects and TARGET. Returns whether
// its slot runs.
AI int transfer(Ctx *c, u64 *r, u32 w, int kind, u64 pc, u64 *target) {
  *target = pc + 8;
  switch (kind) {
    case COND:
    case LIKELY:
      if (!taken(c, r, w, pc)) return kind == COND;
      *target = pc + 4 + ((u64)(s64)(int16_t)w << 2);
      return 1;
    case JUMP:
    case JUMP_LINK:
      *target = ((pc + 4) & ~0x0fffffffull) | ((w & 0x03ffffff) << 2);
      if (kind == JUMP_LINK) r[31] = pc + 8;
      return 1;
    default: {
      *target = r[(w >> 21) & 31];
      const u32 rd = (w >> 11) & 31;
      if (kind == JUMP_REG_LINK) SETR(rd, pc + 8);
      return 1;
    }
  }
}

// Only these non-linking self-branches can idle with an empty slot.
AI int may_idle(u32 w, int kind, u64 pc, u64 target) {
  return target == pc && (w == 0x1000ffff || kind == JUMP);
}
