// SPDX-License-Identifier: GPL-3.0-or-later
//
// The general RSP fallback: an interpreter over live IMEM words.
#include "rsp.h"

// Return the number of retired words. If one word needs the caller,
// its PC and any pending delay slot are still live.
u32 hybrid_rsp_run(RspState *__restrict s, u8 *__restrict m, u32 *__restrict r,
                   Vu *__restrict v, Vu *__restrict acc, u32 words) {
  RspCtx context = {
    .state = s,
    .co = bits_mask(s->vco),
    .ne = bits_mask(s->vco >> 8),
    .cc = bits_mask(s->vcc),
    .clip = bits_mask(s->vcc >> 8),
    .ce = bits_mask(s->vce),
  };
  RspCtx *c = &context;
  u32 pc = s->pc, retired = 0;
  for (; retired < words; retired++) {
    const u32 w = rbe32(m + 0x1000 + pc);
    const int kind = rsp_kind(w);
    if (kind == RSP_PLAIN) {
      if (UNLIKELY(!rsp_op(RSP_ARGS, w))) break;
      if (s->slot) {
        s->slot = 0;
        s->taken = 0;
        pc = s->resume;
      } else {
        pc = (pc + 4) & PC_MASK;
      }
      continue;
    }
    if (UNLIKELY(kind == RSP_REFUSED || s->slot)) break;
    u32 target = pc + 8, taken = 1;
    if (kind == RSP_BRANCH) {
      taken = (u32)rsp_taken(RSP_ARGS, w, pc);
      if (taken) target = pc + 4 + ((u32)(s32)(s16)w << 2);
    } else if (kind == RSP_JUMP) {
      target = w << 2;
      if (w >> 26 == 3) r[31] = (pc + 8) & PC_MASK;
    } else {
      target = r[w >> 21 & 31];
      if ((w & 63) == 9) wr(RSP_ARGS, w >> 11 & 31, (pc + 8) & PC_MASK);
    }
    s->slot = 1;
    s->taken = taken;
    s->resume = target & PC_MASK;
    pc = (pc + 4) & PC_MASK;
  }
  s->pc = pc;
  s->vco = get_vco(c);
  s->vcc = get_vcc(c);
  s->vce = mask_bits(c->ce);
  return retired;
}

int hybrid_rsp_layout(const size_t *layout, size_t count) {
#define FIELD(f) offsetof(RspState, f), sizeof(((RspState *)0)->f)
  static const size_t expected[] = {
    sizeof(RspState), _Alignof(RspState),
    FIELD(rcp), FIELD(rsq),
    FIELD(pc), FIELD(slot), FIELD(resume), FIELD(taken),
    FIELD(div_pending), FIELD(div_in), FIELD(div_out),
    FIELD(vco), FIELD(vcc), FIELD(vce), FIELD(cop0_known), FIELD(cop0),
  };
#undef FIELD
  return count == sizeof(expected) / sizeof(size_t) &&
         memcmp(layout, expected, sizeof(expected)) == 0;
}
