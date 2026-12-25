// SPDX-License-Identifier: GPL-3.0-or-later
//
// The general fallback: an interpreter over live RDRAM words. It knows
// nothing about any title, library or prepared region.
//
// `observed.c` compiles this a second time with OBSERVED, which reports each
// retired instruction. That copy runs no prepared code. The plain copy does
// no work for the report.
#include "sem.h"

typedef int (*Region)(Ctx *);

AI const u8 *fetch(Ctx *c, u64 pc) {
  u32 pa;
  if (UNLIKELY(pc & 3) || !readable(c, pc, &pa)) return 0;
  return c->ram + pa;
}

SELDOM void learn(Ctx *c, u32 pc) { c->hot(c->engine, pc); }
AI void visit(Ctx *c, u64 pc) {
  // The count wraps, so code that replaced prepared code is learned in turn.
  uint16_t *heat = &c->heat[((u32)pc - 0x80000000u) >> 2];
  if (c->learn && ++*heat == c->learn) learn(c, (u32)pc);
}

// The place in RAM of code at PC, or none if past its end. A game may run its
// code through the TLB.
AI u32 place_of(Ctx *c, u64 pc) {
  if (sx((u32)pc) != pc || (pc & 3)) return ~0u;
  const u32 pa = (u32)pc - 0x80000000u;
  if (!UNLIKELY(pa >= c->ram_bytes)) return pa;
  u32 e = c->map[(u32)pc >> 12];
  if (e & UNFILLED) e = c->map[(u32)pc >> 12] = c->fill(c->fill_with, (u32)pc);
  // Deferred RDP output is a matter for the fetch.
  if ((e & NO_READ) && !(e & GUARD_READ)) return ~0u;
  return (e & ~0xfffu) | ((u32)pc & 0xfff);
}

// Whether PC can enter prepared code, counting visits to teach the learner.
AI int arrive(Ctx *c, u64 pc) {
  const u32 pa = place_of(c, pc);
  if (pa >= c->ram_bytes) return 0;
  if (c->entries[pa >> 2]) return 1;
  if ((u32)pc == (0x80000000u | pa)) visit(c, pc);
  return 0;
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
    return branch_kind(w) == NOT_BRANCH && op(c, r, w, 1); \
  }
EACH(SLOT)
#undef SLOT
#define NAME(e) slot_##e,
static const Slot slots[128] = {EACH(NAME)};
#undef NAME

// W at PC completed, from P in RAM.
AI void retire(Ctx *c, u32 pc, u32 w, const u8 *p) {
  fetched(c, pc, (u32)(p - c->ram));
#ifdef OBSERVED
  c->observe(c->observe_with, pc, w, c->call);
  c->call = 0;
#else
  (void)w;
#endif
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
#ifdef OBSERVED
      // A linking REGIMM branch that is taken.
      if (w >> 26 == 1 && (w >> 16 & 0x10)) c->call = CALL | (u32)*target;
#endif
      return 1;
    case JUMP:
    case JUMP_LINK:
      *target = ((pc + 4) & ~0x0fffffffull) | ((w & 0x03ffffff) << 2);
      if (kind == JUMP_LINK) r[31] = pc + 8;
#ifdef OBSERVED
      if (kind == JUMP_LINK) c->call = CALL | (u32)*target;
#endif
      return 1;
    default: {
      *target = r[(w >> 21) & 31];
      const u32 rd = (w >> 11) & 31;
      if (kind == JUMP_REG_LINK) SETR(rd, pc + 8);
#ifdef OBSERVED
      if (kind == JUMP_REG_LINK && rd) c->call = CALL | (u32)*target;
#endif
      return 1;
    }
  }
}

// Whether W, a transfer of KIND at PC to TARGET with its slot at Q, only waits
// for an interrupt.
AI int idles(u32 w, int kind, u64 pc, u64 target, const u8 *q) {
  return target == pc && kind != LIKELY && q && be32(q) == 0 &&
         (w == 0x1000ffff || kind == JUMP);
}

// Run W, the word at PC and at P in RAM, with its delay slot. OPEN: nothing
// guards its page.
AI int step(Ctx *c, u64 *r, u64 *at, u32 w, const u8 *p, s64 *spent, int open) {
  const u64 pc = *at;
  const int kind = branch_kind(w);
  if (kind == NOT_BRANCH) {
    u32 wait = 0;
    if (w >> 26 >= 0x20 && !ends_page(pc)) {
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
    retire(c, (u32)pc, w, p);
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
  if (idles(w, kind, pc, target, q)) return IDLE;
  ++*spent;
  retire(c, (u32)pc, w, p);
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
    retire(c, (u32)pc + 4, s, q);
  }
  *at = target;
  return arrive(c, target) ? NEXT : JUMPED;
}

// The interpreter is a chain of tail calls, one function for each table
// entry, so that each word takes one jump, from the end of the word before
// it. SPENT is time taken and not yet in `c->left`. PC + PLACE is the word's
// place in RAM, on a page that nothing guards. An entry of the map that lets
// loads through stays so until the reference steps.
typedef int (*Run)(Ctx *c, u64 *r, u64 pc, u32 w, s64 spent, u64 place);
#define TAIL __attribute__((musttail)) return
static const Run runs[128];

static int leave(Ctx *c, u64 pc, s64 spent, int why) {
  c->left -= spent;
  c->pc = pc;
  return why;
}

// Go on at PC, on any page.
static int turn(Ctx *c, u64 *r, u64 pc, u32 w, s64 spent, u64 place) {
  for (;;) {
    if (c->left <= spent) return leave(c, pc, spent, QUANTUM);
    const u8 *p = fetch(c, pc);
    if (UNLIKELY(!p)) return leave(c, pc, spent, STEP);
    w = be32(p);
    if (!(c->map[(u32)pc >> 12] & NO_READ)) {
      place = (u64)p - pc;
      TAIL runs[entry(w)](c, r, pc, w, spent, place);
    }
    const int why = step(c, r, &pc, w, p, &spent, 0);
    if (why >= 0) return leave(c, pc, spent, why);
  }
}

#define RUN(e) \
  static int run_##e(Ctx *c, u64 *r, u64 pc, u32 w, s64 spent, u64 place) { \
    const u64 before = pc; \
    const int why = step(c, r, &pc, known(w, e), (const u8 *)(pc + place), &spent, 1); \
    if (UNLIKELY(why >= 0)) return leave(c, pc, spent, why); \
    if (UNLIKELY(why == JUMPED ? ((pc ^ before) & ~0xffcull) != 0 : !(pc & 0xffc))) \
      TAIL turn(c, r, pc, w, spent, place); \
    if (UNLIKELY(c->left <= spent)) return leave(c, pc, spent, QUANTUM); \
    w = be32((const u8 *)(pc + place)); \
    TAIL runs[entry(w)](c, r, pc, w, spent, place); \
  }
EACH(RUN)
#undef RUN
#define NAME(e) run_##e,
static const Run runs[128] = {EACH(NAME)};
#undef NAME

// Run at least one instruction, then stop at an address that may have
// prepared code, at the end of the quantum or where the reference must step.
int hybrid_interpret(Ctx *c) {
  const u64 start = completed(c);
  const int why = turn(c, c->r, c->pc, 0, 0, 0);
  c->interpreted += completed(c) - start;
  return why;
}

// A wider view, entered as prepared code at the first word of a routine that
// takes a width-to-height ratio in a3, or the left and right edges in a1 and
// a2. Scale them by 4/3 and leave the routine itself to the interpreter. The
// guest's memory and time stay as they are. When the first word needs the
// reference step, or its exception returns to it, control comes here again
// before it is done. `hybrid_widened_at` is that word's address until then, so that one
// call is not scaled twice.
#ifdef OBSERVED
extern _Thread_local u64 hybrid_widened_at;
int hybrid_widen_ratio(Ctx *c);
int hybrid_widen_edges(Ctx *c);
#else
_Thread_local u64 hybrid_widened_at;
u64 hybrid_widened; // Times that a view was widened.

static int widen(Ctx *c, u32 first, u32 last) {
  static _Thread_local u64 stack, caller;
  static _Thread_local u32 result[2];
  if (hybrid_widened_at == c->pc && stack == c->r[29] && caller == c->r[31] &&
      result[0] == (u32)c->r[first] && result[1] == (u32)c->r[last]) return INTERPRET;
  for (u32 n = first; n <= last; n++) {
    const u32 bits = (u32)c->r[n];
    float value;
    memcpy(&value, &bits, 4);
    value *= 4.0f / 3.0f;
    u32 scaled;
    memcpy(&scaled, &value, 4);
    c->r[n] = sx(scaled);
  }
  hybrid_widened_at = c->pc;
  __atomic_fetch_add(&hybrid_widened, 1, __ATOMIC_RELAXED);
  stack = c->r[29];
  caller = c->r[31];
  result[0] = (u32)c->r[first];
  result[1] = (u32)c->r[last];
  return INTERPRET;
}
int hybrid_widen_ratio(Ctx *c) { return widen(c, 7, 7); }
int hybrid_widen_edges(Ctx *c) { return widen(c, 5, 6); }
#endif

// The instruction in a live delay slot. Returns 0 to refuse.
static int run_slot_alone(Ctx *c) {
  const u8 *p = fetch(c, c->pc);
  const u32 w = p ? be32(p) : 0;
  if (!p || branch_kind(w) != NOT_BRANCH || !op(c, c->r, w, 1)) return 0;
  c->slot = 0;
  c->left--;
  retire(c, (u32)c->pc, w, p);
  c->pc = c->resume_pc;
  c->interpreted++;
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
    c->pc = pc + 4;
  } else {
    if (kind == REFUSED || ((w >> 26) == 0x11 && !c->cop1)) return STEP;
    u64 target;
    if (transfer(c, c->r, w, kind, pc, &target)) {
      if (target == pc && idles(w, kind, pc, target, fetch(c, pc + 4))) return IDLE;
      if (c->publish) return STEP;
      c->slot = 1;
      c->branch_pc = pc;
      c->resume_pc = target;
      c->pc = pc + 4;
    } else {
      c->pc = target;
    }
  }
  c->left--;
  retire(c, (u32)pc, w, p);
  c->interpreted++;
  return QUANTUM;
}

// Run one instruction, for a caller that must stop after it. The slot of a
// branch is the next instruction. No wait for a next word is counted.
int hybrid_single(Ctx *c) {
  const int why = run_single(c);
  return c->publish ? PUBLISH : why;
}

// `find` returns a region whose words match RDRAM now, or null.
static int run_burst(Ctx *c, Region (*find)(void *, u32)) {
  if (c->slot && !run_slot_alone(c)) return STEP;
  arrive(c, c->pc);
  if (hybrid_widened_at && c->pc == hybrid_widened_at + 4) hybrid_widened_at = 0; // Stepped.
  for (;;) {
    if (c->left <= 0) return QUANTUM;
#ifndef OBSERVED
    const Way *way = &c->ways[(u32)c->pc >> 2 & (WAYS - 1)];
    if (way->pc == (u32)c->pc && way->generation == *c->generation && sx((u32)c->pc) == c->pc &&
        !((c->map[way->first_page] | c->map[way->last_page]) & NO_READ)) {
      const u64 before = completed(c);
      c->stale = 0;
      const u32 index = way->region;
      const int why = way->run(c);
      const u64 ran = completed(c) - before;
      c->native += ran;
      c->native_calls++;
      c->ran[index] += ran;
      if (why == NEXT) continue;
      if (why != INTERPRET) return why;
      goto interpret;
    }
#endif
    const u32 pa = place_of(c, c->pc);
    Region region = 0;
    if (pa < c->ram_bytes && c->entries[pa >> 2]) {
      region = find(c->engine, 0x80000000u | pa);
      const int direct = (u32)c->pc == (0x80000000u | pa);
      if (!region && direct) visit(c, c->pc);
      // Generated code knows its addresses, so it runs only where it was made.
      if (!direct && region != hybrid_widen_ratio && region != hybrid_widen_edges) region = 0;
#ifdef OBSERVED
      // Prepared code does not report what it retires. A wider view retires
      // nothing, and changes what the guest computes, so it stays.
      if (region != hybrid_widen_ratio && region != hybrid_widen_edges) region = 0;
#endif
    }
    if (region) {
      const u64 before = completed(c);
      c->stale = 0;
      const int why = region(c);
      const u64 ran = completed(c) - before;
      c->native += ran;
      c->native_calls++;
      c->ran[c->found] += ran;
      if (why == NEXT) continue;
      if (why != INTERPRET) return why;
    }
#ifndef OBSERVED
  interpret:;
#endif
    const u64 at = c->pc, before = completed(c);
    const int why = hybrid_interpret(c);
    if (at == hybrid_widened_at && completed(c) != before) hybrid_widened_at = 0;
    if (why != NEXT) return why;
  }
}

int hybrid_burst(Ctx *c, Region (*find)(void *, u32)) {
  const int why = run_burst(c, find);
  return c->publish ? PUBLISH : why;
}
