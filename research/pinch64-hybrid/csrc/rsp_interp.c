// SPDX-License-Identifier: GPL-3.0-or-later
//
// The general RSP fallback: an interpreter over live IMEM words.
#include "rsp.h"

typedef int (*RspRegion)(RspCtx *);

int hybrid_rsp_interpret(RspCtx *c, int until_leader) {
  u32 pc = c->pc;
  int why = RSP_WORDS;
  while (c->left > 0) {
    const u32 w = rbe32(c->mem + 0x1000 + pc);
    const int kind = rsp_kind(w);
    if (kind == RSP_PLAIN) {
      if (UNLIKELY(!rsp_op(c, w))) { why = RSP_STEP; break; }
      c->left--;
      if (c->slot) {
        c->slot = 0;
        c->taken = 0;
        pc = c->resume;
        if (until_leader) { why = RSP_NEXT; break; }
      } else {
        pc = (pc + 4) & PC_MASK;
      }
      continue;
    }
    if (UNLIKELY(kind == RSP_REFUSED || c->slot)) { why = RSP_STEP; break; }
    u32 target = pc + 8, taken = 1;
    if (kind == RSP_BRANCH) {
      taken = (u32)rsp_taken(c, w, pc);
      if (taken) target = pc + 4 + ((u32)(s32)(s16)w << 2);
    } else if (kind == RSP_JUMP) {
      target = w << 2;
      if (w >> 26 == 3) c->r[31] = (pc + 8) & PC_MASK;
    } else {
      target = c->r[w >> 21 & 31];
      if ((w & 63) == 9) wr(c, w >> 11 & 31, (pc + 8) & PC_MASK);
    }
    c->left--;
    c->slot = 1;
    c->taken = taken;
    c->resume = target & PC_MASK;
    pc = (pc + 4) & PC_MASK;
  }
  c->pc = pc;
  return why;
}

int hybrid_rsp_run(RspCtx *c, RspRegion (*find)(void *, u32)) {
  for (;;) {
    if (c->left <= 0) return RSP_WORDS;
    if (find && !c->slot) {
      const RspRegion region = find(c->entries, c->pc);
      if (region) {
        const s64 before = c->left;
        const int why = region(c);
        c->native += (u64)(before - c->left);
        if (why == RSP_NEXT) continue;
        if (why == RSP_STEP) return why;
      }
    }
    const int why = hybrid_rsp_interpret(c, find != 0);
    if (why != RSP_NEXT) return why;
  }
}

void hybrid_rsp_flags_in(RspCtx *c, u32 vco, u32 vcc, u32 vce) {
  c->co = bits_mask(vco);
  c->ne = bits_mask(vco >> 8);
  c->cc = bits_mask(vcc);
  c->clip = bits_mask(vcc >> 8);
  c->ce = bits_mask(vce);
}
u32 hybrid_rsp_flags_out(const RspCtx *c, u32 *vce) {
  *vce = mask_bits(c->ce);
  return get_vco(c) | get_vcc(c) << 16;
}
