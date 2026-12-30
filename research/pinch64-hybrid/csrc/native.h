// SPDX-License-Identifier: GPL-3.0-or-later
//
// What functions compiled ahead of time from a code map use beside `sem.h`.
//
// Every word of a function has two forms. The first is in a block that runs
// at once if the slice has time for the longest that the block can take. The
// second, here, runs one instruction and checks the time first, as the
// interpreter does. It can be entered at any word. So a function stops where
// the interpreter would, and goes on from wherever it is told to.
#pragma once
#include "sem.h"

#define ONE static __attribute__((noinline, unused))

AI u32 table_entry(u32 w) { return w >> 26 ? w >> 26 : 64 | (w & 63); }
AI u32 as_entry(u32 w, u32 e) {
  return e < 64 ? (w & 0x03ffffff) | e << 26 : (w & 0x03ffffc0) | (e & 63);
}
AI int stop_at(Ctx *c, u32 pc, int why) {
  c->pc = sx(pc);
  return why;
}
// Entry assumes readable pages and a match for the fixed bits of the plan.
// A part at a mapped address is on one page, whose translation the
// dispatcher has just checked in `map`. It holds until the part returns.
// Low address bits alone cannot identify a valid entry.
AI int can_enter(const Ctx *c) {
  return !c->slot && !(c->pc & 3) && c->pc == sx((u32)c->pc);
}

AI int refuse_at(Ctx *c, u32 pc) {
  return stop_at(c, pc, c->left > 0 ? STEP : QUANTUM);
}

AI int merge_at(Ctx *c, u32 w, u32 pc, u32 pa) {
  if (!c->merge || c->left <= 0 || !merge_double(c, c->r, w, 1))
    return refuse_at(c, pc);
  c->stepped_banks |= 1u << (pa >> 20 & 7);
  c->left--;
  c->stepped++;
  return stop_at(c, pc + 4, QUANTUM);
}

// Only plain words are prepaid. Allow for their longest waits and a
// possible transfer with its slot. Give unrun words back on every exit.
AI int begin_block(Ctx *c, u32 words, u32 extra) {
  if (UNLIKELY(c->left < words + extra)) return 0;
  c->left -= words;
  return 1;
}
AI int short_block(Ctx *c, u32 extra, u32 unrun) {
  if (c->left >= extra) return 0;
  c->left += unrun;
  return 1;
}
AI int block_word(Ctx *c, u32 pc, u32 pa, u32 w, u32 next, int fill, u32 rest, int done) {
  if (UNLIKELY(!done)) {
    c->left += rest + 1;
    return stop_at(c, pc, STEP);
  }
  if (fill || w >> 26 == 0x10) ran(c, w, pc, pa);
  if (is_in(LOADS | STORES, w) && !ends_page(pc)) stall(c, waits(w, next));
  if (is_in(STORES, w) && UNLIKELY(c->stale)) {
    c->left += rest;
    return stop_at(c, pc + 4, NEXT);
  }
  return 0;
}

// The word at PA now, for the part of a word that a loader changes.
AI u32 live(const Ctx *c, u32 pa) { return be32(c->ram + pa); }

// W, at PC and at PA in RAM, without control flow. Returns 0 to go on.
AI int one(Ctx *c, u32 w, u32 pc, u32 pa) {
  if (UNLIKELY(c->left <= 0)) return stop_at(c, pc, QUANTUM);
  u32 wait = 0;
  const int moves = w >> 26 >= 0x20 && !ends_page(pc);
  // A store may replace the next word.
  if (moves && !is_in(LOADS, w)) wait = waits(w, live(c, pa + 4));
  if (UNLIKELY(!op(c, c->r, w, 1))) return stop_at(c, pc, STEP);
  if (moves && is_in(LOADS, w)) wait = waits(w, live(c, pa + 4));
  c->left -= 1 + wait;
  c->stalls += wait;
  c->stepped++;
  ran(c, w, pc, pa);
  return UNLIKELY(c->stale) ? stop_at(c, pc + 4, NEXT) : 0;
}

#define EACH16(F, n) \
  F(n##0) F(n##1) F(n##2) F(n##3) F(n##4) F(n##5) F(n##6) F(n##7) \
  F(n##8) F(n##9) F(n##a) F(n##b) F(n##c) F(n##d) F(n##e) F(n##f)
#define EACH(F) \
  EACH16(F, 0x0) EACH16(F, 0x1) EACH16(F, 0x2) EACH16(F, 0x3) \
  EACH16(F, 0x4) EACH16(F, 0x5) EACH16(F, 0x6) EACH16(F, 0x7)
#define DEFINE(e) \
  ONE int one_##e(Ctx *c, u32 w, u32 pc, u32 pa) { return one(c, as_entry(w, e), pc, pa); }
EACH(DEFINE)
#undef DEFINE

// The slot at PC of the branch before it could not run. Its branch has.
AI int leave_slot(Ctx *c, u32 pc, u64 resume) {
  c->slot = 1;
  c->branch_pc = sx(pc - 4);
  c->resume_pc = resume;
  return stop_at(c, pc, STEP);
}

// Use the interpreter's full-width target and link. A branch with a live
// slot may pass the budget. Count each word only after it takes effect,
// whether this pair ended a block or ran one instruction at a time.
AI void retire_transfer_word(Ctx *c, u32 pc, u32 pa, int by_word) {
  c->left--;
  c->stepped += by_word;
  fetched(c, pc, pa);
}
// The slot, if the part holds it, is on the same physical page.
AI int transfer_at(Ctx *c, u32 pc, u32 pa, u32 w, u32 slot, int by_word) {
  if (UNLIKELY(c->left <= 0)) return stop_at(c, pc, QUANTUM);
  const int kind = branch_kind(w);
  if (kind == REFUSED || ((w >> 26) == 0x11 && !c->cop1)) return stop_at(c, pc, STEP);
  u64 to;
  const int run = transfer(c, c->r, w, kind, sx(pc), &to);
  if (run && !slot && may_idle(w, kind, sx(pc), to)) return stop_at(c, pc, IDLE);
  retire_transfer_word(c, pc, pa, by_word);
  if (run) {
    if (branch_kind(slot) != NOT_BRANCH || !slot_op(c, c->r, slot))
      return leave_slot(c, pc + 4, to);
    retire_transfer_word(c, pc + 4, pa + 4, by_word);
  }
  c->pc = to;
  return UNLIKELY(c->stale) ? NEXT : 0;
}
