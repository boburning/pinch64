// SPDX-License-Identifier: GPL-3.0-or-later
//
// Interpreter from 35781b48. The optional dispatcher supplies a checked
// function or asks for a live step. The compiler shares sem.h.
#include "sem.h"
#include <stddef.h>

AI const u8 *fetch(Ctx *c, u64 pc) {
  u32 pa;
  if (UNLIKELY(pc & 3) || !readable(c, pc, &pa)) return 0;
  return c->ram + pa;
}

// What `step` returns when the interpreter goes on, beside the reasons to stop.
enum { NEXT_WORD = -1, JUMPED = -2 };

// The table entry of a word: its opcode, or for SPECIAL its function.
AI u32 entry(u32 w) { return w >> 26 ? w >> 26 : 64 | (w & 63); }
// W, whose entry is E. With E known at compile time, so is the operation.
AI u32 known(u32 w, u32 e) { return e < 64 ? (w & 0x03ffffff) | e << 26 : (w & 0x03ffffc0) | (e & 63); }

// Each table names one function for each entry.
#define EACH16(F, n) \
  F(n##0) F(n##1) F(n##2) F(n##3) F(n##4) F(n##5) F(n##6) F(n##7) \
  F(n##8) F(n##9) F(n##a) F(n##b) F(n##c) F(n##d) F(n##e) F(n##f)
#define EACH(F) \
  EACH16(F, 0x0) EACH16(F, 0x1) EACH16(F, 0x2) EACH16(F, 0x3) \
  EACH16(F, 0x4) EACH16(F, 0x5) EACH16(F, 0x6) EACH16(F, 0x7)

// A word in a delay slot. Refuses those that transfer control.
typedef int (*Slot)(Ctx *, u64 *, u32);
#define SLOT(e) \
  static int slot_##e(Ctx *c, u64 *r, u32 w) { \
    w = known(w, e); \
    return branch_kind(w) == NOT_BRANCH && slot_op(c, r, w); \
  }
EACH(SLOT)
#undef SLOT
#define NAME(e) slot_##e,
static const Slot slots[128] = {EACH(NAME)};
#undef NAME

// The word at PC completed, from P in RAM.
AI void retire(Ctx *c, u64 pc, u32 word, const u8 *p) {
  fetched(c, (u32)pc, (u32)(p - c->ram));
  // A store may already have overwritten *p.
  if (UNLIKELY(c->fallback_count < c->fallback_limit)) {
    u64 *row = c->fallback[c->fallback_count++];
    row[0] = pc;
    row[1] = word;
  }
}

// Run W, the word at PC and at P in RAM, with its delay slot. OPEN: nothing
// guards its page.
AI int step(Ctx *c, u64 *r, u64 *at, u32 w, const u8 *p, s64 *spent, int open) {
  const u64 pc = *at;
  const int kind = branch_kind(w);
  if (kind == NOT_BRANCH) {
    u32 wait = 0;
    if (is_in(LOADS | STORES, w) && !ends_page(pc)) {
      // It is on the page of W. As below, wait for RDP output first.
      if (!open) {
        (void)fetch(c, pc + 4);
        if (c->publish) return STEP;
      }
      // A store may replace the next word.
      if (!is_in(LOADS, w)) wait = waits(w, be32(p + 4));
    }
    if (UNLIKELY(!op(c, r, w, 1))) return STEP;
    if (is_in(LOADS, w) && !ends_page(pc)) wait = waits(w, be32(p + 4));
    *spent += 1 + wait;
    c->stalls += wait;
    ran_at(c, w, (u32)(p - c->ram));
    retire(c, pc, w, p);
    *at = pc + 4;
    return NEXT_WORD;
  }
  if (kind == REFUSED || ((w >> 26) == 0x11 && !c->cop1)) return STEP;
  // Before the branch has any effect, so that waiting for RDP output here
  // leaves nothing half done.
  const u8 *next = p + 4;
  if (UNLIKELY(!open || ends_page(pc))) {
    next = fetch(c, pc + 4);
    if (UNLIKELY(c->publish)) return STEP;
  }
  u64 target;
  const int run_slot = transfer(c, r, w, kind, pc, &target);
  const u8 *q = run_slot ? next : 0;
  if (may_idle(w, kind, pc, target) && q && be32(q) == 0) return IDLE;
  ++*spent;
  retire(c, pc, w, p);
  if (run_slot) {
    const u32 s = q ? be32(q) : 0;
    if (UNLIKELY(!q) || (s && UNLIKELY(!slots[entry(s)](c, r, s)))) {
      c->slot = 1;
      c->branch_pc = pc;
      c->resume_pc = target;
      *at = pc + 4;
      return STEP;
    }
    ++*spent;
    retire(c, pc + 4, s, q);
  }
  *at = target;
  return JUMPED;
}

// The interpreter is a chain of tail calls, one function for each table
// entry, so that each word takes one jump, from the end of the word before
// it. SPENT is time taken and not yet in `c->left`. Keep a pointer into
// RDRAM for unguarded fetches on this page. A change of page or a misaligned
// transfer goes back through turn before the next word is read.
typedef int (*Run)(Ctx *c, u64 *r, u64 pc, u32 w, s64 spent, const u8 *page);
#define TAIL __attribute__((musttail)) return
static const Run runs[128];

static int leave(Ctx *c, u64 pc, s64 spent, int why) {
  c->left -= spent;
  c->pc = pc;
  return why;
}

// Go on at PC, on any page.
static int turn(Ctx *c, u64 *r, u64 pc, u32 w, s64 spent, const u8 *page) {
  for (;;) {
    if (c->left <= spent) return leave(c, pc, spent, QUANTUM);
    const u8 *p = fetch(c, pc);
    if (UNLIKELY(!p)) return leave(c, pc, spent, STEP);
    w = be32(p);
    if (!(c->map[(u32)pc >> 12] & NO_READ)) {
      page = p - (pc & 0xfff);
      TAIL runs[entry(w)](c, r, pc, w, spent, page);
    }
    const int why = step(c, r, &pc, w, p, &spent, 0);
    if (why >= 0) return leave(c, pc, spent, why);
  }
}

#define RUN(e) \
  static int run_##e(Ctx *c, u64 *r, u64 pc, u32 w, s64 spent, const u8 *page) { \
    const u64 before = pc; \
    const int why = step(c, r, &pc, known(w, e), page + (pc & 0xfff), &spent, 1); \
    if (UNLIKELY(why >= 0)) return leave(c, pc, spent, why); \
    if (UNLIKELY(why == JUMPED ? ((pc ^ before) & ~0xffcull) != 0 : !(pc & 0xffc))) \
      TAIL turn(c, r, pc, w, spent, page); \
    if (UNLIKELY(c->left <= spent)) return leave(c, pc, spent, QUANTUM); \
    w = be32(page + (pc & 0xfff)); \
    TAIL runs[entry(w)](c, r, pc, w, spent, page); \
  }
EACH(RUN)
#undef RUN
#define NAME(e) run_##e,
static const Run runs[128] = {EACH(NAME)};
#undef NAME

// The instruction in a live delay slot. Returns 0 to refuse.
static int run_slot_alone(Ctx *c) {
  const u8 *p = fetch(c, c->pc);
  const u32 w = p ? be32(p) : 0;
  if (!p || branch_kind(w) != NOT_BRANCH || !slot_op(c, c->r, w)) return 0;
  c->slot = 0;
  c->left--;
  retire(c, c->pc, w, p);
  c->pc = c->resume_pc;
  return 1;
}

static int run_single(Ctx *c) {
  if (c->slot) return run_slot_alone(c) ? QUANTUM : STEP;
  const u64 pc = c->pc;
  const u8 *p = fetch(c, pc);
  if (!p) return STEP;
  const u32 w = be32(p);
  const int kind = branch_kind(w);
  if (kind == NOT_BRANCH) {
    if (!op(c, c->r, w, 1)) return STEP;
    ran_at(c, w, (u32)(p - c->ram));
    c->pc = pc + 4;
  } else {
    if (kind == REFUSED || ((w >> 26) == 0x11 && !c->cop1)) return STEP;
    u64 target;
    if (transfer(c, c->r, w, kind, pc, &target)) {
      // A link is already written. Never let a slot fetch defer that
      // branch without retiring it. Only an idle candidate needs a peek.
      if (may_idle(w, kind, pc, target)) {
        const u8 *next = fetch(c, pc + 4);
        if (c->publish) return STEP;
        if (next && be32(next) == 0) return IDLE;
      }
      c->slot = 1;
      c->branch_pc = pc;
      c->resume_pc = target;
      c->pc = pc + 4;
    } else {
      c->pc = target;
    }
  }
  c->left--;
  retire(c, pc, w, p);
  return QUANTUM;
}

// A single step leaves any slot pending. A burst finishes a live slot first.
// The difference in completed() excludes stalls and line fills, even for a
// final branch that went past the budget. A publish takes priority over STEP.
int hybrid_interpret(Ctx *c, int single) {
  if (c->left <= 0) return QUANTUM;
  const u64 start = completed(c);
  int why;
  if (single) why = run_single(c);
  else if (c->slot && !run_slot_alone(c)) why = STEP;
  else why = turn(c, c->r, c->pc, 0, 0, 0);
  c->interpreted = completed(c) - start;
  return c->publish ? PUBLISH : why;
}

// Hand control back at the next entry opportunity. INTERPRET leaves the
// current word for a normal live step, including its waits and any slot.
// run_single would omit the waits and could split the pair.
int hybrid_piece(Ctx *c, int (*run)(Ctx *)) {
  if (run) {
    const u64 before = completed(c);
    c->stale = 0;
    int why = run(c);
    c->native += completed(c) - before;
    c->native_calls++;
    if (c->publish) return PUBLISH;
    if (why != INTERPRET) return why;
    if (c->left <= 0) return QUANTUM;
  }

  const u64 before = completed(c);
  int why;
  if (c->slot) {
    why = run_slot_alone(c) ? NEXT : STEP;
  } else {
    u64 pc = c->pc;
    s64 spent = 0;
    const u8 *p = fetch(c, pc);
    if (!p) return c->publish ? PUBLISH : STEP;
    const int open = !(c->map[(u32)pc >> 12] & NO_READ);
    why = step(c, c->r, &pc, be32(p), p, &spent, open);
    leave(c, pc, spent, why);
    if (why == NEXT_WORD || why == JUMPED) why = NEXT;
  }
  c->interpreted += completed(c) - before;
  return c->publish ? PUBLISH : why;
}

// Check the size, alignment and member layout before using a Rust context.
int hybrid_layout(const size_t *layout, size_t count) {
#define FIELD(f) offsetof(Ctx, f), sizeof(((Ctx *)0)->f)
  static const size_t expected[] = {
    sizeof(Ctx), _Alignof(Ctx),
    FIELD(r), FIELD(f), FIELD(hi), FIELD(lo),
    FIELD(fcsr), FIELD(status), FIELD(write_latch), FIELD(cause),
    FIELD(stepped_banks), FIELD(ram), FIELD(hidden), FIELD(written),
    FIELD(map), FIELD(code_pages), FIELD(code_lines), FIELD(pc),
    FIELD(branch_pc), FIELD(resume_pc), FIELD(left), FIELD(fetched),
    FIELD(fills), FIELD(fill_cost), FIELD(data), FIELD(unwritten),
    FIELD(posted), FIELD(posted_old), FIELD(posts), FIELD(data_fills),
    FIELD(data_fill_cost), FIELD(stalls), FIELD(slot), FIELD(cop1),
    FIELD(fast_fp), FIELD(full), FIELD(cached_segment), FIELD(rsp_runs),
    FIELD(fill), FIELD(fill_with),
    FIELD(clear), FIELD(code_store), FIELD(hot), FIELD(engine),
    FIELD(entries), FIELD(heat), FIELD(ram_bytes), FIELD(learn),
    FIELD(stale), FIELD(publish), FIELD(publish_at), FIELD(publish_store),
    FIELD(interpreted), FIELD(native), FIELD(native_calls), FIELD(stepped),
    FIELD(ran), FIELD(found), FIELD(ways), FIELD(generation),
    FIELD(inexact_missing), FIELD(inexact_reads),
    FIELD(fallback), FIELD(fallback_limit), FIELD(fallback_count),
  };
#undef FIELD
  return count == sizeof(expected) / sizeof(size_t) &&
         memcmp(layout, expected, sizeof(expected)) == 0;
}
