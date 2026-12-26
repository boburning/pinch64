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
  fetched(c, pc, pa);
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
