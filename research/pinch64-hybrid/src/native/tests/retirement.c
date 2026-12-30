// SPDX-License-Identifier: GPL-3.0-or-later
//
// The plan's words occupy directly mapped, readable KSEG0 pages. Stop at
// the first exit, before any reference step. BREAK marks an external stop
// for the interpreter when a generated function returns to its caller.
#include "native.h"
#include <stdio.h>

typedef struct {
  int (*run)(Ctx *);
  u32 start, count;
  const u32 *words;
} Guest;
#include "functions.h"

int hybrid_interpret(Ctx *, int);

typedef struct {
  u64 r[32], f[32], hi, lo, written;
  u64 write_latch;
  u32 status, fcsr, fetched[512], data[512];
  u8 unwritten[512][16];
  u32 posted[POSTED], posts;
  u8 posted_old[POSTED][16];
  u8 ram[16384], hidden[8192], pages[4], lines[512];
  u32 clears, stores;
} State;

static u32 map[1 << 20];
static State s;
static Ctx c;
static Guest guest;
static int failures;
#define CHECK(expr) do { if (!(expr)) { \
  fprintf(stderr, "probe.c:%d: %s\n", __LINE__, #expr); ++failures; \
} } while (0)

static void word(u32 pa, u32 value) {
  u32 bytes = __builtin_bswap32(value);
  memcpy(s.ram + pa, &bytes, 4);
}

static int clear(void *engine, u32 pa, int store) {
  Ctx *ctx = engine;
  State *state = ctx->fill_with;
  state->clears++;
  return store;
}

static void changed(void *engine, u32 pa, u32 bytes) {
  Ctx *ctx = engine;
  State *state = ctx->fill_with;
  state->stores++;
  ctx->stale = 1;
}

static void bind_state(Ctx *ctx, State *state) {
  ctx->r = state->r;
  ctx->f = state->f;
  ctx->hi = &state->hi;
  ctx->lo = &state->lo;
  ctx->fcsr = &state->fcsr;
  ctx->status = &state->status;
  ctx->write_latch = &state->write_latch;
  ctx->ram = state->ram;
  ctx->hidden = state->hidden;
  ctx->written = &state->written;
  ctx->fetched = state->fetched;
  ctx->data = state->data;
  ctx->unwritten = state->unwritten;
  ctx->posted = state->posted;
  ctx->posted_old = state->posted_old;
  ctx->posts = &state->posts;
  ctx->code_pages = state->pages;
  ctx->code_lines = state->lines;
  ctx->engine = ctx;
  ctx->fill_with = state;
}

static void start(Guest g, s64 budget) {
  guest = g;
  memset(&s, 0, sizeof s);
  for (u32 i = 0; i < 4; ++i) map[0x80000 + i] = i << 12;
  c = (Ctx){
    .pc = sx(g.start), .left = budget, .map = map,
    .fill_cost = 3, .data_fill_cost = 5, .cached_segment = 4,
    .clear = clear, .code_store = changed,
  };
  bind_state(&c, &s);
  const u32 first = g.start & 0x1fffffff;
  for (u32 i = 0; i < g.count; ++i) word(first + 4 * i, g.words[i]);
  word(first + 4 * g.count, 0x0000000d);
  word(0x440, 0x0000000d);
  s.r[1] = sx(0x80003000);
}

#define compare(exit, retired, by_word) compare_at(__LINE__, exit, retired, by_word)
static void compare_at(int line, int exit, u64 retired, u64 by_word) {
  State ref;
  memcpy(&ref, &s, sizeof s);
  Ctx control = c;
  bind_state(&control, &ref);
  const int previous = failures;
  const u64 before = completed(&c);
  const int normal = hybrid_interpret(&control, 0);
  const int actual = guest.run(&c);
  CHECK(actual == exit);
  if (exit == NEXT) CHECK(normal == (control.left > 0 ? STEP : QUANTUM));
  else CHECK(normal == (c.publish ? PUBLISH : exit));
  CHECK(completed(&c) - before == retired && control.interpreted == retired);
  CHECK(c.stepped == by_word && !c.interpreted);
  CHECK(c.pc == control.pc && c.slot == control.slot);
  CHECK(c.branch_pc == control.branch_pc && c.resume_pc == control.resume_pc);
  CHECK(c.left == control.left && c.stalls == control.stalls);
  CHECK(c.fills == control.fills && c.data_fills == control.data_fills);
  CHECK(c.inexact_reads == control.inexact_reads && c.stale == control.stale);
  CHECK(c.publish == control.publish && c.publish_at == control.publish_at);
  CHECK(c.publish_store == control.publish_store);
  CHECK(c.stepped_banks == control.stepped_banks);
  CHECK(!memcmp(&s, &ref, sizeof s));
  if (failures != previous)
    fprintf(stderr, "comparison at line %d, exit %d, wanted %d\n", line, actual, exit);
}

static void transfers(void) {
  const u64 p = sx(0x80000400);
  start(likely, 20);
  compare(NEXT, 1, 1);
  // BLTZALL links on fall-through but annuls the slot.
  CHECK(s.r[31] == p + 8 && s.r[2] == 0 && c.pc == p + 8 && !c.slot);
  CHECK(c.left == 16 && c.fills == 1);

  start(unaligned_slot, 1);
  compare(STEP, 1, 1);
  CHECK(c.slot && c.pc == p + 4 && c.branch_pc == p && c.resume_pc == p + 0x40);
  CHECK(s.r[31] == p + 8 && !s.r[2] && c.left == -3);

  start(refused_block, 18);
  compare(STEP, 2, 0);
  CHECK(c.slot && c.pc == p + 8 && c.branch_pc == p + 4 && c.resume_pc == p + 0x40);
  CHECK(s.r[4] == 10 && s.r[31] == p + 12 && !s.r[2] && c.left == 13);

  start(relocated, 8);
  word(0x400, 0x08000100);
  compare(IDLE, 0, 0);
  CHECK(c.pc == p && c.left == 8 && !c.fills);
  start(relocated, 1);
  word(0x400, 0x08000110);
  compare(NEXT, 2, 2);
  CHECK(c.pc == p + 0x40 && c.left == -4);

  // P + 4 - 258 * 4 crosses the 32-bit sign boundary. The CPU adds in
  // 64 bits and does not sign-extend the resulting low word again.
  const u64 target = 0xffffffff7ffffffcULL;
  start(back, 16);
  compare(NEXT, 2, 2);
  CHECK(c.pc == target && s.r[2] == 7);
  start(back_block, 16);
  compare(NEXT, 3, 0);
  CHECK(c.pc == target && s.r[2] == 7 && s.r[3] == 1);
  start(back_slot, 16);
  compare(STEP, 1, 1);
  CHECK(c.slot && c.branch_pc == p && c.pc == p + 4 && c.resume_pc == target);

  start(rewrite_slot, 24);
  s.r[1] = p;
  s.r[2] = 0x24040007;
  s.pages[0] = s.lines[0x400 / 32] = 1;
  compare(NEXT, 3, 0);
  CHECK(c.pc == target && c.stale && !c.slot && s.stores == 1 && s.written == 1);
  CHECK(be32(s.ram + 0x400) == 0x24040007 && s.r[3] == 1 && !s.r[4]);

  // A slot replaces an internal branch target with BREAK. Leaving the
  // function is essential here. Following its old edge would write r4.
  start(rewrite_edge, 24);
  s.r[1] = p;
  s.r[2] = 0x0000000d;
  s.pages[0] = s.lines[0x400 / 32] = 1;
  compare(NEXT, 2, 2);
  CHECK(c.pc == p + 8 && c.stale && !c.slot && s.stores == 1);
  CHECK(be32(s.ram + 0x408) == 13 && !s.r[4] && c.left == 14);

  // Three laps. BNE reaches the interior twice. Both paths run the slot.
  start(looping, 14);
  compare(STEP, 10, 0);
  CHECK(c.left == 1 && c.pc == p + 16 && !s.r[2] && s.r[3] == 3);
  start(looping, 6);
  compare(QUANTUM, 4, 3);
  CHECK(c.left == -1 && c.pc == p + 4 && s.r[2] == 2 && s.r[3] == 1);

  start(indirect, 1);
  s.r[8] = p + 0x40;
  compare(NEXT, 2, 2);
  CHECK(c.pc == p + 0x40 && s.r[7] == p + 8 && s.r[2] == p + 8);

  // The prefix begins a block. Disabled COP1 refuses the branch. With
  // COP1 enabled and FCC0 clear, BC1TL retires but not its slot.
  start(fp, 20);
  compare(STEP, 1, 0);
  CHECK(c.pc == p + 4 && s.r[3] == 1 && !c.slot);
  start(fp, 20);
  c.cop1 = 1;
  compare(NEXT, 2, 0);
  CHECK(c.pc == p + 12 && s.r[3] == 1 && !s.r[2]);
  start(fp, 20);
  c.pc = p + 4;
  c.cop1 = 1;
  compare(NEXT, 1, 1);
  CHECK(c.pc == p + 12 && !s.r[3] && !s.r[2]);
  start(fp, 20);
  c.cop1 = 1;
  word(0x410, 0x0000000d); // External target of BC1TL.
  s.fcsr = 1 << 23;
  compare(NEXT, 3, 0);
  CHECK(c.pc == p + 16 && s.r[3] == 1 && s.r[2] == 7);
}

static void memory(void) {
  // LW, ADDIU, SW, LW across a page boundary. Move both halfword
  // relocations. The first load feeds the add and a load follows a store.
  for (int n = 0; n < 3; ++n) {
    start(mem, (int[]){18, 11, 7}[n]);
    word(0xff8, 0x8c220004);
    word(0x1000, 0xac23000c);
    word(0x3004, 0x7fffffff);
    if (n == 0) {
      compare(STEP, 4, 0);
      CHECK(c.pc == sx(0x80001008) && c.fills == 2 && c.data_fills == 1);
      CHECK(c.stalls == 2 && c.left == 1 && s.written == 8);
      CHECK(s.r[3] == sx(0x80000000) && s.r[4] == s.r[3]);
      CHECK(be32(s.ram + 0x300c) == 0x80000000 && be32(s.ram + 0x3008) == 0);
    } else if (n == 1) {
      compare(QUANTUM, 2, 1);
      CHECK(c.pc == sx(0x80001000) && c.left == 0 && s.written == 0);
    } else {
      compare(QUANTUM, 1, 0);
      CHECK(c.pc == sx(0x80000ffc) && c.left == -3 && s.r[3] == 0);
    }
  }

  // No lookahead wait at the last word on a page.
  start(page_end, 9);
  compare(QUANTUM, 1, 0);
  CHECK(!c.stalls && c.left == 0 && c.pc == sx(0x80001000));
  start(invalidate, 15);
  s.r[1] = c.pc;
  compare(QUANTUM, 2, 0);
  CHECK(c.fills == 2 && c.stalls == 7 && c.left == 0 && !s.r[2]);

  // One deferred read asks for one publication before any effect.
  start(mem, 20);
  map[0x80003] |= NO_READ | GUARD_READ;
  compare(STEP, 0, 0);
  CHECK(s.clears == 1 && c.publish && c.publish_at == 0x3000);
  CHECK(!c.fills && !c.data_fills && c.left == 20);

  // A store to the next instruction retires the prepared line. Charge
  // the wait for the original LW and stop before executing its replacement.
  start(rewrite, 32);
  s.r[1] = c.pc;
  s.r[2] = 0x0000000d;
  s.pages[0] = s.lines[0x400 / 32] = 1;
  map[0x80000] |= NO_WRITE | GUARD_WRITE;
  compare(NEXT, 1, 0);
  CHECK(s.stores == 1 && s.clears == 1 && c.stale && c.pc == sx(0x80000404));
  CHECK(!s.r[3] && c.stalls == 1 && c.left == 22 && be32(s.ram + 0x404) == 13);
}

static void interrupts(void) {
  // Coprocessor 1, 64-bit FPRs, all interrupts unmasked and enabled.
  enum { ON = 0x3400ff01, OFF = 0x3400ff00, PENDING = 0x400 };
  const u64 p = sx(0x80000400), high = 0x1234567800000000ull;
  start(status, 20);
  s.status = OFF;
  s.r[3] = high | ON;
  compare(NEXT, 3, 0);
  // One fill, three words and the wait of the write.
  CHECK(c.pc == p + 12 && c.left == 13 && c.stalls == 1 && c.stepped_banks == 1);
  CHECK(s.r[2] == OFF && s.r[4] == 7 && s.status == ON && s.write_latch == (high | ON));

  // The moves fill no line. The budget ends before the word that would.
  start(status, 3);
  s.status = ON;
  s.r[3] = OFF;
  c.cause = PENDING;
  compare(QUANTUM, 2, 2);
  CHECK(c.pc == p + 8 && !c.left && !c.fills && s.r[2] == ON && s.status == OFF && !s.r[4]);

  // The fill that the move leaves to the next word can end the block there.
  start(status_first, 5);
  compare(QUANTUM, 2, 0);
  CHECK(c.pc == p + 8 && !c.left && c.fills == 1 && s.r[4] == 7 && !s.r[5]);

  // Banks are 1 MiB each.
  start(status, 20);
  ran(&c, 0x40026000, (u32)p, 0x00500400);
  CHECK(c.stepped_banks == 1u << 5 && !c.fills);

  // An interrupt would come in, unless an exception holds it back.
  for (u32 level = 0; level < 3; ++level) {
    start(status, 20);
    s.status = OFF | 2 * level;
    s.r[3] = ON | 2 * level;
    c.cause = PENDING;
    compare(level ? NEXT : STEP, level ? 3 : 1, 0);
    CHECK(s.status == (level ? ON | 2 * level : OFF) && c.pc == p + (level ? 12 : 4));
  }

  // Any other bit belongs to the exact step.
  for (int bit = 0; bit < 32; ++bit) {
    if (bit == 0 || (bit >= 8 && bit < 16)) continue;
    start(status, 20);
    s.status = OFF;
    s.r[3] = OFF ^ (1u << bit);
    compare(STEP, 1, 0);
    CHECK(s.status == OFF && !s.write_latch && !c.stalls && c.pc == p + 4);
  }

  // So do the other registers, a slot, and a caller without COP0 state.
  start(count, 20);
  compare(STEP, 0, 0);
  start(status_slot, 20);
  compare(STEP, 1, 1);
  CHECK(c.slot && c.pc == p + 4 && !s.r[2] && !c.stepped_banks);
  start(status, 20);
  c.status = 0;
  CHECK(guest.run(&c) == STEP && c.pc == p && c.left == 20);
}

static void handoff(void) {
  const u64 p = sx(0x80000400);
  start(unknown, 20);
  CHECK(guest.run(&c) == INTERPRET);
  CHECK(s.r[4] == 1 && c.left == 16 && c.pc == p + 4 && !c.stepped);
  start(cut, 20);
  CHECK(guest.run(&c) == INTERPRET);
  CHECK(!s.r[31] && !c.slot && !c.fills && c.pc == p && c.left == 20);

  for (int n = 0; n < 3; ++n) {
    start(likely, 20);
    const u64 pc = (u64[]){p + 1, (u32)p, p + 4}[n];
    c.pc = pc;
    c.slot = n == 2;
    CHECK(guest.run(&c) == INTERPRET);
    CHECK(c.pc == pc && !c.fills && !s.r[31] && !s.r[2] && c.left == 20);
  }
}

int main(void) {
  for (u32 i = 0; i < 1 << 20; ++i) map[i] = NO_READ | NO_WRITE;
  transfers();
  memory();
  interrupts();
  handoff();
  return failures != 0;
}
