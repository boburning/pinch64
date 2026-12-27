// SPDX-License-Identifier: GPL-3.0-or-later
//
// RSP instruction semantics shared by the interpreter and generated code,
// without a pipeline or stall model. They restate the Rust ones in
// `pinch64-core` (rsp.rs, rsp_vector.rs, rsp_divider.rs), which the tests
// compare them with. A word that needs the core returns 0 before any effect.
#pragma once
#include <immintrin.h>
#include <stdint.h>
#include <string.h>

typedef uint8_t u8;
typedef uint16_t u16;
typedef uint32_t u32;
typedef uint64_t u64;
typedef int16_t s16;
typedef int32_t s32;
typedef int64_t s64;
#ifndef AI
#define AI static inline __attribute__((always_inline))
#define UNLIKELY(x) __builtin_expect(!!(x), 0)
#endif

// Eight halfword lanes, lane 0 first, and their signed view.
typedef u16 V __attribute__((vector_size(16)));
typedef s16 S __attribute__((vector_size(16)));
typedef u8 B __attribute__((vector_size(16)));
typedef V Vu __attribute__((aligned(2)));

enum { RSP_WORDS = 0, RSP_STEP = 1, RSP_NEXT = 2, RSP_INTERPRET = 3 };
enum { RSP_NONE = 1, RSP_COUNTED = 2 };

struct RspCtx;
// The context, DMEM and IMEM, scalar registers, vector registers and
// accumulator slices (high, middle, low) never overlap.
typedef int (*RspRegion)(struct RspCtx *__restrict, u8 *__restrict, u32 *__restrict,
                         Vu *__restrict, Vu *__restrict);

typedef struct RspCtx {
  const u16 *rcp, *rsq;
  // Flags as lane masks: carry and not-equal halves of VCO, compare and
  // clip halves of VCC, and VCE.
  V co, ne, cc, clip, ce;
  s64 left;
  u32 pc;
  u32 slot;    // Whether the PC is a delay slot that continues at `resume`.
  u32 resume;
  u32 taken;
  u32 div_pending, div_in, div_out;
  // SP COP0 registers that cannot change while the RSP runs on its own.
  u32 cop0_known;
  u32 cop0[8];
  // One entry per IMEM word: prepared code, 0 to ask the engine,
  // RSP_COUNTED to tell it when a transfer comes here, or RSP_NONE.
  size_t *table;
  void *engine;
  u64 native;
} RspCtx;

#define RSP RspCtx *const c, u8 *const m, u32 *const r, Vu *const v, Vu *const acc
#define RSP_ARGS c, m, r, v, acc

#define PC_MASK 0xffcu

// Generated code is C++ so that the front end folds each constant word. The
// interpreter is C.
#ifdef __cplusplus
#define RSP_OP(name) template <u32 w> AI int name(RSP)
#define RSP_CALL(name) name<w>(RSP_ARGS)
#else
#define RSP_OP(name) AI int name(RSP, const u32 w)
#define RSP_CALL(name) name(RSP_ARGS, w)
#endif

AI u32 rbe32(const u8 *p) { u32 v; memcpy(&v, p, 4); return __builtin_bswap32(v); }
AI u16 rbe16(const u8 *p) { u16 v; memcpy(&v, p, 2); return __builtin_bswap16(v); }

AI V all_lanes(u16 x) { return (V){x, x, x, x, x, x, x, x}; }
AI V choose(V mask, V yes, V no) { return (V)_mm_blendv_epi8((__m128i)no, (__m128i)yes, (__m128i)mask); }
AI V negative(V a) { return (V)((S)a >> 15); }
AI V mul_hi(V a, V b) { return (V)_mm_mulhi_epi16((__m128i)a, (__m128i)b); }
AI V mul_hi_u(V a, V b) { return (V)_mm_mulhi_epu16((__m128i)a, (__m128i)b); }
AI V mul_hi_su(V a, V b) { return mul_hi(a, b) + (a & negative(b)); }
AI V below(V a, V b) { return (V)(a < b); }
AI V same(V a, V b) { return (V)(a == b); }
AI V clamp_signed(V high, V middle) {
  const __m128i lo = _mm_unpacklo_epi16((__m128i)middle, (__m128i)high);
  const __m128i hi = _mm_unpackhi_epi16((__m128i)middle, (__m128i)high);
  return (V)_mm_packs_epi32(lo, hi);
}
AI u32 mask_bits(V mask) {
  return (u32)_mm_movemask_epi8(_mm_packs_epi16((__m128i)mask, _mm_setzero_si128())) & 0xff;
}
AI V bits_mask(u32 bits) {
  const V bit = {1, 2, 4, 8, 16, 32, 64, 128};
  return (V)((all_lanes((u16)bits) & bit) == bit);
}
AI u32 get_vco(const RspCtx *c) { return mask_bits(c->co) | mask_bits(c->ne) << 8; }
AI u32 get_vcc(const RspCtx *c) { return mask_bits(c->cc) | mask_bits(c->clip) << 8; }

AI V routed(V s, u32 e) {
  const __m128i x = (__m128i)s;
  switch (e) {
    case 0: case 1: return s;
    case 2: return (V)_mm_shufflehi_epi16(_mm_shufflelo_epi16(x, 0xa0), 0xa0);
    case 3: return (V)_mm_shufflehi_epi16(_mm_shufflelo_epi16(x, 0xf5), 0xf5);
    case 4: return (V)_mm_shufflehi_epi16(_mm_shufflelo_epi16(x, 0x00), 0x00);
    case 5: return (V)_mm_shufflehi_epi16(_mm_shufflelo_epi16(x, 0x55), 0x55);
    case 6: return (V)_mm_shufflehi_epi16(_mm_shufflelo_epi16(x, 0xaa), 0xaa);
    case 7: return (V)_mm_shufflehi_epi16(_mm_shufflelo_epi16(x, 0xff), 0xff);
    default: return all_lanes(s[e & 7]);
  }
}

AI void accumulate(RSP, V high, V middle, V low) {
  const V l = acc[2] + low;
  const V carry = below(l, low);
  const V partial = acc[1] + middle;
  const V mid = partial - carry;
  const V carry2 = below(partial, middle) | below(mid, partial);
  acc[0] = acc[0] + high - carry2;
  acc[1] = mid;
  acc[2] = l;
}
AI void set_acc(RSP, V high, V middle, V low) {
  acc[0] = high;
  acc[1] = middle;
  acc[2] = low;
}

AI s64 acc_lane(RSP, int i) {
  return (s64)(s16)acc[0][i] << 32 | (u64)acc[1][i] << 16 | acc[2][i];
}
AI void set_acc_lane(RSP, int i, s64 x) {
  acc[0][i] = (u16)(x >> 32);
  acc[1][i] = (u16)(x >> 16);
  acc[2][i] = (u16)x;
}
AI u16 clamp16(s64 x) { return (u16)(x < -32768 ? -32768 : x > 32767 ? 32767 : x); }

// VMULQ, VMACQ, VRNDP and VRNDN, which only video microcode uses.
static __attribute__((noinline, unused)) void rare_multiply(RSP, u32 w) {
  const u32 fn = w & 63, vd = w >> 6 & 31, vs = w >> 11 & 31;
  const V a = v[vs], b = routed(v[w >> 16 & 31], w >> 21 & 15);
  V d = {0};
  for (int i = 0; i < 8; i++) {
    s64 x;
    if (fn == 0x03) {
      const s64 p = (s64)(s16)a[i] * (s16)b[i];
      x = (p + (p < 0 ? 31 : 0)) * 65536;
      d[i] = clamp16(x >> 17) & 0xfff0;
    } else if (fn == 0x0b) {
      x = acc_lane(RSP_ARGS, i);
      if (!(x & 1 << 21)) x += x < 0 ? 1 << 21 : x >= 1 << 22 ? -(1 << 21) : 0;
      d[i] = clamp16(x >> 17) & 0xfff0;
    } else {
      x = acc_lane(RSP_ARGS, i);
      if ((x < 0) == (fn == 0x0a))
        x = (s64)((u64)(x + (s64)(s16)b[i] * (vs & 1 ? 65536 : 1)) << 16) >> 16;
      d[i] = clamp16(x >> 16);
    }
    set_acc_lane(RSP_ARGS, i, x);
  }
  v[vd] = d;
}

AI u16 divide(RspCtx *c, u32 fn, u16 operand) {
  if (fn == 0x32 || fn == 0x36) {
    c->div_pending = 1;
    c->div_in = operand;
    return (u16)c->div_out;
  }
  const s32 input = (fn & 1) && c->div_pending ? (s32)(c->div_in << 16 | operand) : (s16)operand;
  c->div_pending = 0;
  u32 result;
  if (input == 0) {
    result = 0x7fffffff;
  } else if (input == -32768) {
    result = 0xffff0000u;
  } else {
    const u32 m = input > -32768 ? (u32)(input < 0 ? -input : input) : ~(u32)input;
    const u32 lead = (u32)__builtin_clz(m);
    const u32 bucket = ((m << lead) >> 22) & 0x1ff;
    const int root = fn & 4;
    const u32 mantissa = root ? c->rsq[(bucket & ~1u) | (lead & 1)] : c->rcp[bucket];
    const u32 scale = root ? (31 - lead) / 2 : 31 - lead;
    result = ((0x10000 | mantissa) << 14) >> scale;
    if (input < 0) result = ~result;
  }
  c->div_out = result >> 16;
  return (u16)result;
}

RSP_OP(vector_op) {
  const u32 fn = w & 63, vd = w >> 6 & 31, vs = w >> 11 & 31, vt = w >> 16 & 31;
  const u32 e = w >> 21 & 15;
  const V zero = {0}, ones = ~zero;
  if (fn == 0x37 || fn == 0x3f) return 1;
  const V a = v[vs], b = routed(v[vt], e);
  V d;
  switch (fn) {
    case 0x00: case 0x01: case 0x08: case 0x09: {
      const V upper = mul_hi(a, b), lower = a * b;
      const V high = negative(upper), middle = upper << 1 | lower >> 15, low = lower << 1;
      if (fn & 8) {
        accumulate(RSP_ARGS, high, middle, low);
      } else {
        const V l = low + all_lanes(0x8000), carry = below(l, low);
        const V mid = middle - carry;
        set_acc(RSP_ARGS, high - below(mid, middle), mid, l);
      }
      const V h = acc[0], mid = acc[1];
      if (!(fn & 1)) {
        d = clamp_signed(h, mid);
      } else {
        const V small = same(h, zero) & ~negative(mid);
        d = (small & mid) | (~small & ~negative(h));
      }
      break;
    }
    case 0x02: case 0x03: case 0x0a: case 0x0b: rare_multiply(RSP_ARGS, w); return 1;
    case 0x07: {
      const V upper = mul_hi(a, b), lower = a * b;
      set_acc(RSP_ARGS, upper, lower, zero);
      d = clamp_signed(upper, lower);
      break;
    }
    case 0x0f: {
      const V upper = mul_hi(a, b), lower = a * b;
      const V mid = acc[1] + lower;
      const V h = acc[0] + upper - below(mid, lower);
      acc[0] = h;
      acc[1] = mid;
      d = clamp_signed(h, mid);
      break;
    }
    case 0x04:
      d = mul_hi_u(a, b);
      set_acc(RSP_ARGS, zero, zero, d);
      break;
    case 0x05:
      d = mul_hi_su(a, b);
      set_acc(RSP_ARGS, negative(d), d, a * b);
      break;
    case 0x06: {
      const V middle = mul_hi_su(b, a);
      d = a * b;
      set_acc(RSP_ARGS, negative(middle), middle, d);
      break;
    }
    case 0x0c: case 0x0d: case 0x0e: {
      if (fn == 0x0c) {
        accumulate(RSP_ARGS, zero, zero, mul_hi_u(a, b));
      } else {
        const V middle = fn == 0x0d ? mul_hi_su(a, b) : mul_hi_su(b, a);
        accumulate(RSP_ARGS, negative(middle), middle, a * b);
      }
      const V h = acc[0], mid = acc[1];
      if (fn == 0x0d) {
        d = clamp_signed(h, mid);
      } else {
        d = choose(same(h, negative(mid)), acc[2], ~negative(h));
      }
      break;
    }
    case 0x10: {  // VADD: the carry joins the smaller operand, then saturates.
      const V carry = c->co;
      acc[2] = a + b - carry;
      const __m128i lo = _mm_min_epi16((__m128i)a, (__m128i)b);
      const __m128i hi = _mm_max_epi16((__m128i)a, (__m128i)b);
      d = (V)_mm_adds_epi16(_mm_subs_epi16(lo, (__m128i)carry), hi);
      c->co = c->ne = zero;
      break;
    }
    case 0x11: {
      const V carry = c->co;
      const V diff = b - carry;
      const V sat = (V)_mm_subs_epi16((__m128i)b, (__m128i)carry);
      acc[2] = a - diff;
      // When B plus the borrow wraps, one more is due after saturating.
      const V over = (V)((S)sat > (S)diff);
      d = (V)_mm_adds_epi16(_mm_subs_epi16((__m128i)a, (__m128i)sat), (__m128i)over);
      c->co = c->ne = zero;
      break;
    }
    case 0x13: {
      const V minus = negative(a);
      const V raw = (V)_mm_sign_epi16((__m128i)b, (__m128i)a);
      acc[2] = raw;
      d = raw - (same(raw, all_lanes(0x8000)) & minus & all_lanes(1));
      break;
    }
    case 0x14:
      d = a + b;
      acc[2] = d;
      c->co = below(d, a);
      c->ne = zero;
      break;
    case 0x15:
      d = a - b;
      acc[2] = d;
      c->co = below(a, b);
      c->ne = ~same(d, zero);
      break;
    case 0x1d:
      d = e >= 8 && e <= 10 ? (V)acc[e - 8] : zero;
      break;
    case 0x12: case 0x16: case 0x17: case 0x18: case 0x19: case 0x1a: case 0x1b: case 0x1c:
    case 0x1e: case 0x1f: case 0x2e: case 0x2f: case 0x38: case 0x39: case 0x3a: case 0x3b:
    case 0x3c: case 0x3d: case 0x3e:
      acc[2] = a + b;
      d = zero;
      break;
    case 0x20: case 0x21: case 0x22: case 0x23: case 0x27: {
      V take;
      const V equal = same(a, b), less = (V)((S)a < (S)b);
      switch (fn) {
        case 0x20: take = less | (equal & c->ne & c->co); break;
        case 0x21: take = equal & ~c->ne; break;
        case 0x22: take = ~equal | c->ne; break;
        case 0x23: take = ~less & ~(equal & c->ne & c->co); break;
        default: take = c->cc;
      }
      d = choose(take, a, b);
      if (fn != 0x27) {
        c->cc = take;
        c->clip = zero;
      }
      c->co = c->ne = zero;
      acc[2] = d;
      break;
    }
    case 0x24: {
      const V opposite = c->co, keep = c->ne;
      const V sum = a + b;
      const V none = same(sum, zero), fits = ~below(sum, a);
      const V accept = (none & fits) | ((none | fits) & c->ce);
      const V update = opposite & ~keep;
      const V low = (c->cc & ~update) | (accept & update);
      const V retain = opposite | keep;
      const V atleast = ~below(a, b);
      const V high = (c->clip & retain) | (atleast & ~retain);
      c->cc = low;
      c->clip = high;
      c->co = c->ne = c->ce = zero;
      const V limit = (b ^ opposite) - opposite;
      d = choose(choose(opposite, low, high), limit, a);
      acc[2] = d;
      break;
    }
    case 0x25: case 0x26: {
      const V opposite = negative(a ^ b);
      V limit = b ^ opposite;
      if (fn == 0x25) limit -= opposite;
      const V delta = a - limit;
      const V low = choose(opposite, (V)((S)delta <= (S)zero), negative(b));
      const V high = choose(opposite, negative(b), (V)((S)delta >= (S)zero));
      c->cc = low;
      c->clip = high;
      if (fn == 0x25) {
        const V extension = same(delta, ones) & opposite;
        c->ce = extension;
        c->co = opposite;
        c->ne = ~same(delta, zero) & ~extension;
      } else {
        c->ce = c->co = c->ne = zero;
      }
      d = choose(choose(opposite, low, high), limit, a);
      acc[2] = d;
      break;
    }
    case 0x28: acc[2] = d = a & b; break;
    case 0x29: acc[2] = d = ~(a & b); break;
    case 0x2a: acc[2] = d = a | b; break;
    case 0x2b: acc[2] = d = ~(a | b); break;
    case 0x2c: acc[2] = d = a ^ b; break;
    case 0x2d: acc[2] = d = ~(a ^ b); break;
    case 0x30: case 0x31: case 0x32: case 0x33: case 0x34: case 0x35: case 0x36: {
      const u32 lane = vs & 7;
      d = v[vd];
      d[lane] = fn == 0x33 ? b[lane] : divide(c, fn, v[vt][e & 7]);
      acc[2] = b;
      break;
    }
    default: return 0;
  }
  v[vd] = d;
  return 1;
}

// Guest byte I of a register is host byte I ^ 1 of its lanes.
#define GUEST_ORDER \
  ((B){1, 0, 3, 2, 5, 4, 7, 6, 9, 8, 11, 10, 13, 12, 15, 14})

AI B shuffle(B bytes, B control) {
  return (B)_mm_shuffle_epi8((__m128i)bytes, (__m128i)control);
}
AI B byte_splat(u32 x) { return (B)_mm_set1_epi8((char)x); }

// 16 bytes of DMEM from any address, wrapping at its end.
AI B dmem16(RSP, u32 at) {
  B bytes;
  at &= 0xfff;
  if (UNLIKELY(at > 0xff0)) {
    u8 copy[16];
    for (u32 i = 0; i < 16; i++) copy[i] = m[(at + i) & 0xfff];
    memcpy(&bytes, copy, 16);
  } else {
    memcpy(&bytes, m + at, 16);
  }
  return bytes;
}
AI void dmem_put(RSP, u32 at, B bytes, u32 count) {
  at &= 0xfff;
  if (UNLIKELY(at + 16 > 0x1000)) {
    for (u32 i = 0; i < count; i++) m[(at + i) & 0xfff] = bytes[i];
  } else if (count == 16) {
    memcpy(m + at, &bytes, 16);
  } else {
    B old;
    memcpy(&old, m + at, 16);
    const B index = {0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15};
    const B mask = (B)(index < byte_splat(count));
    old = (bytes & mask) | (old & ~mask);
    memcpy(m + at, &old, 16);
  }
}

// Load COUNT bytes from AT into register bytes from FIRST, up to its end.
AI void load_span(RSP, u32 vt, u32 first, u32 at, u32 count) {
  const B control = GUEST_ORDER - byte_splat(first);
  const B mask = (B)(control < byte_splat(count));
  const B old = (B)(V)v[vt];
  const B bytes = shuffle(dmem16(RSP_ARGS, at), control);
  v[vt] = (V)((bytes & mask) | (old & ~mask));
}
// Store COUNT bytes to AT from register bytes from FIRST, wrapping there.
AI void store_span(RSP, u32 vt, u32 first, u32 at, u32 count) {
  const B control = ((GUEST_ORDER ^ byte_splat(1)) + byte_splat(first)) & byte_splat(15);
  dmem_put(RSP_ARGS, at, shuffle((B)(V)v[vt], control ^ byte_splat(1)), count);
}

static __attribute__((noinline, unused)) int rare_transfer(RSP, u32 w, u32 at) {
  const u32 vt = w >> 16 & 31, kind = w >> 11 & 31, e = w >> 7 & 15;
  const u32 start = at & ~7u, offset = at & 7;
  u8 g[16], x[16];
  for (u32 i = 0; i < 16; i++) x[i] = m[(start + i) & 0xfff];
  for (u32 i = 0; i < 16; i++) g[i] = (u8)(v[vt][i / 2] >> (i & 1 ? 0 : 8));
#define MEM(i) m[(start + (i)) & 0xfff]
  if (w >> 26 == 0x32) {
    if (kind == 6 || kind == 7 || kind == 8) {
      V d;
      for (u32 i = 0; i < 8; i++)
        d[i] = (u16)(x[(offset - e + i * (kind == 8 ? 2 : 1)) & 15] << (kind == 6 ? 8 : 7));
      v[vt] = d;
    } else if (kind == 9) {
      static const u8 step[8] = {0, 4, 8, 12, 8, 12, 0, 4};
      u8 t[16];
      for (u32 i = 0; i < 8; i++) {
        const u16 p = (u16)(x[(i ? offset + step[i] - e : offset + e) & 15] << 7);
        t[2 * i] = (u8)(p >> 8);
        t[2 * i + 1] = (u8)p;
      }
      for (u32 i = e; i < (e + 8 < 16 ? e + 8 : 16); i++) g[i] = t[i];
      V d;
      for (u32 i = 0; i < 8; i++) d[i] = (u16)(g[2 * i] << 8 | g[2 * i + 1]);
      v[vt] = d;
    } else if (kind == 11) {
      const u32 from = e + (at & 8);
      for (u32 i = 0; i < 8; i++)
        v[(vt & ~7u) + ((e / 2 + i) & 7)][i] =
            (u16)(x[(from + 2 * i) & 15] << 8 | x[(from + 2 * i + 1) & 15]);
    } else if (kind != 10) {
      return 0;
    }
    return 1;
  }
  switch (kind) {
    case 6: case 7:
      for (u32 i = 0; i < 8; i++) {
        const u32 s = (e + i) & 15;
        m[(at + i) & 0xfff] = (u8)(v[vt][s & 7] >> (8 - ((kind == 7) ^ (s >= 8))));
      }
      return 1;
    case 8:
      for (u32 i = 0; i < 8; i++) {
        const u32 p = (u32)g[(e + 2 * i) & 15] << 8 | g[(e + 2 * i + 1) & 15];
        MEM((offset + 2 * i) & 15) = (u8)(p >> 7);
      }
      return 1;
    case 9: {
      static const s16 lanes[16] = {0, 6, -1, -1, 1, 7, -1, -1, 4, -1, -1, 3, 5, -1, -1, 0};
      const s32 first = lanes[e];
      for (u32 i = 0; i < 4; i++)
        MEM((offset + 4 * i) & 15) =
            first < 0 ? 0 : (u8)(v[vt][(first & 4) | ((first + i) & 3)] >> 7);
      return 1;
    }
    case 10: {
      const u32 first = (e + 16 - offset) & 15;
      for (u32 i = 0; i < 16; i++) MEM(i) = g[(first + i) & 15];
      return 1;
    }
    case 11: {
      const u32 back = 16 - (e & ~1u), to = back + offset;
      for (u32 i = 0; i < 8; i++) {
        const u16 lane = v[(vt & ~7u) + i][(back / 2 + i) & 7];
        MEM((to + 2 * i) & 15) = (u8)(lane >> 8);
        MEM((to + 2 * i + 1) & 15) = (u8)lane;
      }
      return 1;
    }
    default: return 0;
  }
#undef MEM
}

RSP_OP(transfer_op) {
  const u32 vt = w >> 16 & 31, kind = w >> 11 & 31, e = w >> 7 & 15;
  const u32 log = kind < 4 ? kind : kind == 6 || kind == 7 ? 3 : 4;
  if (kind > 11) return 0;
  const u32 at = r[w >> 21 & 31] + (((s32)(w << 25) >> 25) * (1 << log));
  if (kind > 5) return rare_transfer(RSP_ARGS, w, at);
  if (w >> 26 == 0x32) {
    if (kind == 5) {
      const u32 offset = at & 15, count = offset > e ? offset - e : 0;
      load_span(RSP_ARGS, vt, 16 - count, at & ~15u, count);
    } else if (kind == 1 && !(e & 1) && (at & 0xfff) != 0xfff) {
      v[vt][e / 2] = rbe16(m + (at & 0xfff));
    } else {
      const u32 width = kind == 4 ? 16 - (at & 15) : 1u << kind;
      load_span(RSP_ARGS, vt, e, at, width < 16 - e ? width : 16 - e);
    }
    return 1;
  }
  if (kind == 5) {
    const u32 offset = at & 15;
    store_span(RSP_ARGS, vt, e + 16 - offset, at & ~15u, offset);
  } else if (kind == 1 && !(e & 1) && (at & 0xfff) != 0xfff) {
    const u16 b = __builtin_bswap16(v[vt][e / 2]);
    memcpy(m + (at & 0xfff), &b, 2);
  } else {
    store_span(RSP_ARGS, vt, e, at, kind == 4 ? 16 - (at & 15) : 1u << kind);
  }
  return 1;
}

AI void wr(RSP, u32 i, u32 x) {
  if (i) r[i] = x;
}

RSP_OP(move_op) {
  const u32 rt = w >> 16 & 31, vs = w >> 11 & 31, e = w >> 7 & 15;
  if (w & 0x7f) return 0;
  switch (w >> 21 & 31) {
    case 0: {
      u16 x;
      if (!(e & 1)) {
        x = v[vs][e / 2];
      } else {
        x = (u16)(v[vs][e / 2] << 8 | v[vs][(e / 2 + 1) & 7] >> 8);
      }
      wr(RSP_ARGS, rt, (u32)(s32)(s16)x);
      return 1;
    }
    case 2: {
      const u32 k = vs & 3;
      const u32 x = k == 0 ? get_vco(c) : k == 1 ? get_vcc(c) : mask_bits(c->ce);
      wr(RSP_ARGS, rt, (u32)(s32)(s16)x);
      return 1;
    }
    case 4: {
      const u32 x = r[rt];
      if (!(e & 1)) {
        v[vs][e / 2] = (u16)x;
      } else {
        const u16 lane = v[vs][e / 2];
        v[vs][e / 2] = (u16)((lane & 0xff00) | (x >> 8 & 0xff));
        if (e < 15) {
          const u16 next = v[vs][e / 2 + 1];
          v[vs][e / 2 + 1] = (u16)((next & 0xff) | (x & 0xff) << 8);
        }
      }
      return 1;
    }
    case 6: {
      const u32 x = r[rt], k = vs & 3;
      if (k == 0) {
        c->co = bits_mask(x);
        c->ne = bits_mask(x >> 8);
      } else if (k == 1) {
        c->cc = bits_mask(x);
        c->clip = bits_mask(x >> 8);
      } else {
        c->ce = bits_mask(x);
      }
      return 1;
    }
    default: return 0;
  }
}

AI u32 dmem_word(RSP, u32 at) {
  at &= 0xfff;
  if (UNLIKELY(at > 0xffc))
    return (u32)m[at] << 24 | (u32)m[(at + 1) & 0xfff] << 16 |
           (u32)m[(at + 2) & 0xfff] << 8 | m[(at + 3) & 0xfff];
  return rbe32(m + at);
}
AI u16 dmem_half(RSP, u32 at) {
  at &= 0xfff;
  return (u16)(m[at] << 8 | m[(at + 1) & 0xfff]);
}

// Every word without control flow.
RSP_OP(rsp_op) {
  const u32 rs = w >> 21 & 31, rt = w >> 16 & 31, rd = w >> 11 & 31, sa = w >> 6 & 31;
  const u32 a = r[rs], b = r[rt];
  const u32 imm = (u32)(s32)(s16)w, zimm = w & 0xffff;
  switch (w >> 26) {
    case 0: {
      const u32 fn = w & 63;
      u32 x;
      if (fn < 4) {
        if (rs) return 0;
      } else if (sa) {
        return 0;
      }
      switch (fn) {
        case 0x00: x = b << sa; break;
        case 0x02: x = b >> sa; break;
        case 0x03: x = (u32)((s32)b >> sa); break;
        case 0x04: x = b << (a & 31); break;
        case 0x06: x = b >> (a & 31); break;
        case 0x07: x = (u32)((s32)b >> (a & 31)); break;
        case 0x20: case 0x21: x = a + b; break;
        case 0x22: case 0x23: x = a - b; break;
        case 0x24: x = a & b; break;
        case 0x25: x = a | b; break;
        case 0x26: x = a ^ b; break;
        case 0x27: x = ~(a | b); break;
        case 0x2a: x = (s32)a < (s32)b; break;
        case 0x2b: x = a < b; break;
        default: return 0;
      }
      wr(RSP_ARGS, rd, x);
      return 1;
    }
    case 0x08: case 0x09: wr(RSP_ARGS, rt, a + imm); return 1;
    case 0x0a: wr(RSP_ARGS, rt, (s32)a < (s32)imm); return 1;
    case 0x0b: wr(RSP_ARGS, rt, a < imm); return 1;
    case 0x0c: wr(RSP_ARGS, rt, a & zimm); return 1;
    case 0x0d: wr(RSP_ARGS, rt, a | zimm); return 1;
    case 0x0e: wr(RSP_ARGS, rt, a ^ zimm); return 1;
    case 0x0f: if (rs) return 0; wr(RSP_ARGS, rt, zimm << 16); return 1;
    case 0x10:
      if ((w & 0x7ff) || rs || rd > 7 || !(c->cop0_known >> rd & 1)) return 0;
      wr(RSP_ARGS, rt, c->cop0[rd]);
      return 1;
    case 0x12: return rs & 16 ? RSP_CALL(vector_op) : RSP_CALL(move_op);
    case 0x20: wr(RSP_ARGS, rt, (u32)(s32)(int8_t)m[(a + imm) & 0xfff]); return 1;
    case 0x21: wr(RSP_ARGS, rt, (u32)(s32)(s16)dmem_half(RSP_ARGS, a + imm)); return 1;
    case 0x23: case 0x27: wr(RSP_ARGS, rt, dmem_word(RSP_ARGS, a + imm)); return 1;
    case 0x24: wr(RSP_ARGS, rt, m[(a + imm) & 0xfff]); return 1;
    case 0x25: wr(RSP_ARGS, rt, dmem_half(RSP_ARGS, a + imm)); return 1;
    case 0x28: m[(a + imm) & 0xfff] = (u8)b; return 1;
    case 0x29: {
      const u32 at = a + imm;
      m[at & 0xfff] = (u8)(b >> 8);
      m[(at + 1) & 0xfff] = (u8)b;
      return 1;
    }
    case 0x2b: {
      const u32 at = (a + imm) & 0xfff;
      if (UNLIKELY(at > 0xffc)) {
        for (u32 i = 0; i < 4; i++) m[(at + i) & 0xfff] = (u8)(b >> (24 - 8 * i));
      } else {
        const u32 x = __builtin_bswap32(b);
        memcpy(m + at, &x, 4);
      }
      return 1;
    }
    case 0x32: case 0x3a: return RSP_CALL(transfer_op);
    default: return 0;
  }
}

enum { RSP_PLAIN = 0, RSP_BRANCH, RSP_JUMP, RSP_REGISTER, RSP_REFUSED };
AI int rsp_kind(u32 w) {
  const u32 o = w >> 26, rt = w >> 16 & 31, fn = w & 63;
  if (o == 0 && (fn == 8 || fn == 9 || fn == 13)) {
    if (fn == 8) return w & 0x001fffc0 ? RSP_REFUSED : RSP_REGISTER;
    return fn == 13 || (w & 0x001f07c0) ? RSP_REFUSED : RSP_REGISTER;
  }
  if (o == 1) return rt & ~0x11u ? RSP_REFUSED : RSP_BRANCH;
  if (o == 2 || o == 3) return RSP_JUMP;
  if (o == 4 || o == 5) return RSP_BRANCH;
  if (o == 6 || o == 7) return rt ? RSP_REFUSED : RSP_BRANCH;
  return RSP_PLAIN;
}
// The condition, with the REGIMM link applied after its operand is read.
AI int rsp_taken(RSP, u32 w, u32 pc) {
  const u32 o = w >> 26, rt = w >> 16 & 31;
  const u32 a = r[w >> 21 & 31];
  switch (o) {
    case 1:
      if (rt & 16) r[31] = (pc + 8) & PC_MASK;
      return rt & 1 ? (s32)a >= 0 : (s32)a < 0;
    case 4: return a == r[rt];
    case 5: return a != r[rt];
    case 6: return (s32)a <= 0;
    default: return (s32)a > 0;
  }
}
