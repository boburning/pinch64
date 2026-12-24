// SPDX-License-Identifier: GPL-3.0-or-later
//
// The general fallback: an interpreter over live RDRAM words. It knows
// nothing about any title, library or prepared region.
#include "sem.h"

typedef int (*Region)(Ctx *);

AI const u8 *fetch(Ctx *c, u64 pc) {
  u32 pa;
  if (UNLIKELY(pc & 3) || !readable(c, pc, &pa)) return 0;
  return c->ram + pa;
}

AI void visit(Ctx *c, u64 pc) {
  // The count wraps, so code that replaced prepared code is learned in turn.
  uint16_t *heat = &c->heat[((u32)pc - 0x80000000u) >> 2];
  if (c->learn && ++*heat == c->learn) c->hot(c->engine, (u32)pc);
}

// Whether PC can enter prepared code, counting visits to teach the learner.
AI int arrive(Ctx *c, u64 pc) {
  const u32 pa = (u32)pc - 0x80000000u;
  if (pa >= c->ram_bytes || sx((u32)pc) != pc || (pc & 3)) return 0;
  if (c->entries[pa >> 2]) return 1;
  visit(c, pc);
  return 0;
}

// Run at least one instruction, then stop at an address that may have
// prepared code, at the end of the quantum or where the reference must step.
int hybrid_interpret(Ctx *c) {
  u64 *r = c->r, pc = c->pc;
  const u64 start = completed(c);
  // Time taken here and not yet in `c->left`, and how much of it was waiting.
  s64 spent = 0;
  u32 waited = 0;
  // The last page of instructions that nothing guarded, and its place in RAM.
  // An entry of the map that lets loads through stays so until the reference
  // steps, so the page is looked up once. The
  // first value has a bit that is clear in every page, so no PC matches it.
  u64 here = 4;
  const u8 *code = 0;
  int why;
  for (;;) {
    if (c->left <= spent) { why = QUANTUM; break; }
    const u8 *p = code + (pc & 0xffc);
    const int open = (pc & ~0xffcull) == here;
    if (UNLIKELY(!open)) {
      p = fetch(c, pc);
      if (UNLIKELY(!p)) { why = STEP; break; }
      if (!(c->map[(u32)pc >> 12] & NO_READ)) {
        here = pc & ~0xffcull;
        code = p - (pc & 0xffc);
      }
    }
    const u32 w = be32(p);
    const int kind = branch_kind(w);
    if (kind == NOT_BRANCH) {
      if (w >> 26 >= 0x20) {
        u32 wait = 0;
        if (!ends_page(pc)) {
          // It is on the page of W. As below, wait for RDP output first.
          if (UNLIKELY(!open) && c->map[(u32)pc >> 12] & NO_READ) {
            (void)fetch(c, pc + 4);
            if (c->publish) { why = STEP; break; }
          }
          wait = waits(w, be32(p + 4));
        }
        if (UNLIKELY(!op(c, r, w, 1))) { why = STEP; break; }
        spent += wait;
        waited += wait;
      } else if (UNLIKELY(!op(c, r, w, 1))) {
        why = STEP;
        break;
      }
      spent++;
      fetched(c, (u32)pc, (u32)(p - c->ram));
      pc += 4;
      continue;
    }
    if (kind == REFUSED || ((w >> 26) == 0x11 && !c->cop1)) { why = STEP; break; }
    // Before the branch has any effect, so that waiting for RDP output here
    // leaves nothing half done.
    const u8 *next = p + 4;
    if (UNLIKELY(!open || ends_page(pc))) {
      next = fetch(c, pc + 4);
      if (UNLIKELY(c->publish)) { why = STEP; break; }
    }
    u64 target = pc + 8;
    int run_slot = 1;
    switch (kind) {
      case COND:
      case LIKELY:
        if (taken(c, r, w, pc)) target = pc + 4 + ((u64)(s64)(int16_t)w << 2);
        else run_slot = kind == COND;
        break;
      case JUMP:
      case JUMP_LINK:
        target = ((pc + 4) & ~0x0fffffffull) | ((w & 0x03ffffff) << 2);
        if (kind == JUMP_LINK) r[31] = pc + 8;
        break;
      default: {
        target = r[(w >> 21) & 31];
        const u32 rd = (w >> 11) & 31;
        if (kind == JUMP_REG_LINK) SETR(rd, pc + 8);
      }
    }
    const u8 *q = run_slot ? next : 0;
    if (target == pc && kind != LIKELY && q && be32(q) == 0 &&
        (w == 0x1000ffff || kind == JUMP)) {
      why = IDLE;
      break;
    }
    spent++;
    fetched(c, (u32)pc, (u32)(p - c->ram));
    if (run_slot) {
      const u32 s = q ? be32(q) : 0;
      if (UNLIKELY(!q || branch_kind(s) != NOT_BRANCH || !op(c, r, s, 1))) {
        c->slot = 1;
        c->branch_pc = pc;
        c->resume_pc = target;
        pc += 4;
        why = STEP;
        break;
      }
      spent++;
      fetched(c, (u32)pc + 4, (u32)(q - c->ram));
    }
    pc = target;
    if (arrive(c, pc)) { why = NEXT; break; }
  }
  c->left -= spent;
  c->stalls += waited;
  c->pc = pc;
  c->interpreted += completed(c) - start;
  return why;
}

// `find` returns a region whose words match RDRAM now, or null.
static int run_burst(Ctx *c, Region (*find)(void *, u32)) {
  if (c->slot) {
    const u8 *p = fetch(c, c->pc);
    const u32 w = p ? be32(p) : 0;
    if (!p || branch_kind(w) != NOT_BRANCH || !op(c, c->r, w, 1)) return STEP;
    c->slot = 0;
    c->left--;
    fetched(c, (u32)c->pc, (u32)(p - c->ram));
    c->pc = c->resume_pc;
    c->interpreted++;
  }
  arrive(c, c->pc);
  for (;;) {
    if (c->left <= 0) return QUANTUM;
    const u32 pa = (u32)c->pc - 0x80000000u;
    Region region = 0;
    if (pa < c->ram_bytes && sx((u32)c->pc) == c->pc && !(c->pc & 3) && c->entries[pa >> 2]) {
      region = find(c->engine, (u32)c->pc);
      if (!region) visit(c, c->pc);
    }
    if (region) {
      const u64 before = completed(c);
      c->stale = 0;
      const int why = region(c);
      c->native += completed(c) - before;
      c->native_calls++;
      if (why == STEP) return STEP;
      if (why == NEXT) continue;
    }
    const int why = hybrid_interpret(c);
    if (why != NEXT) return why;
  }
}

int hybrid_burst(Ctx *c, Region (*find)(void *, u32)) {
  const int why = run_burst(c, find);
  return c->publish ? PUBLISH : why;
}
