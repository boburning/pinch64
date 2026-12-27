// SPDX-License-Identifier: GPL-3.0-or-later
//
// The general RSP fallback: an interpreter over live IMEM words.
#include "rsp.h"

// Run until no word is left, one needs the core, or (`until_leader`) a
// transfer reaches a word that may start prepared code.
static int interpret(RspCtx *__restrict c, u8 *__restrict m, u32 *__restrict r, Vu *__restrict v,
                     Vu *__restrict acc, int until_leader) {
  u32 pc = c->pc;
  int why = RSP_WORDS;
  while (c->left > 0) {
    const u32 w = rbe32(m + 0x1000 + pc);
    const int kind = rsp_kind(w);
    if (kind == RSP_PLAIN) {
      if (UNLIKELY(!rsp_op(RSP_ARGS, w))) { why = RSP_STEP; break; }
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
      taken = (u32)rsp_taken(RSP_ARGS, w, pc);
      if (taken) target = pc + 4 + ((u32)(s32)(s16)w << 2);
    } else if (kind == RSP_JUMP) {
      target = w << 2;
      if (w >> 26 == 3) r[31] = (pc + 8) & PC_MASK;
    } else {
      target = r[w >> 21 & 31];
      if ((w & 63) == 9) wr(RSP_ARGS, w >> 11 & 31, (pc + 8) & PC_MASK);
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

int hybrid_rsp_run(RspCtx *c, u8 *m, u32 *r, Vu *v, Vu *acc,
                   size_t (*find)(void *, u32, int)) {
  // A run starts wherever the one before it stopped, so its first word need
  // not start anything worth preparing.
  for (int learn = 0;; learn = 1) {
    if (c->left <= 0) return RSP_WORDS;
    if (find && !c->slot) {
      size_t code = c->table[c->pc >> 2];
      if (!code || (learn && code == RSP_COUNTED)) code = find(c->engine, c->pc, learn);
      if (code > RSP_COUNTED) {
        const RspRegion region = (RspRegion)code;
        const s64 before = c->left;
        const int why = region(c, m, r, v, acc);
        c->native += (u64)(before - c->left);
        if (why == RSP_NEXT) continue;
        if (why == RSP_STEP) return why;
        // Too few words are left for the next block.
      }
    }
    const int why = interpret(c, m, r, v, acc, find != 0);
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

// One word without control flow. Returns 0 before any effect if it needs the
// core.
int hybrid_rsp_word(RspCtx *c, u8 *m, u32 *r, Vu *v, Vu *acc, u32 w) {
  return rsp_op(RSP_ARGS, w);
}
