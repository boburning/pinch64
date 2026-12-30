// SPDX-License-Identifier: GPL-3.0-or-later
//
// Standalone test process linked to a freshly built library of one-word
// functions. No dispatcher, interpreter, fallback or external input.
#include "sem.h"
#include <inttypes.h>
#include <stdio.h>

typedef struct {
  int (*run)(Ctx *);
  u64 pc, r[32], f[32], hi, lo;
  u32 fcsr, cop1, data_tag;
  const u32 *program;
  size_t words;
} Sample;

// Only the test supplies these declarations and numeric initializers.
#include "samples.h"

static int probe(Sample s) {
  u8 ram[16384] = {0}, hidden[8192] = {0}, no_code[512] = {0};
  u32 fetched[512] = {0}, data[512] = {0};
  data[1] = s.data_tag;
  u64 written = 0;
  for (size_t i = 0; i < s.words; ++i) {
    const u32 word = __builtin_bswap32(s.program[i]);
    memcpy(ram + 0x400 + 4 * i, &word, 4);
  }
  u8 initial[sizeof ram];
  memcpy(initial, ram, sizeof ram);
  Ctx c = {
    .r = s.r, .f = s.f, .hi = &s.hi, .lo = &s.lo, .fcsr = &s.fcsr,
    .pc = s.pc, .ram = ram, .ram_bytes = sizeof ram,
    .hidden = hidden, .written = &written,
    .code_pages = no_code, .code_lines = no_code,
    .cop1 = s.cop1, .full = s.cop1, .fast_fp = s.cop1 && !(s.fcsr & 0x83),
    .fetched = fetched, .data = data, .fill_cost = 44, .data_fill_cost = 44,
    .left = 512, .cached_segment = 8,
  };
  // These words have no data transfers. All CACHE operands are direct.
  // Use the block form, with enough time even for DDIV. NEXT means the
  // only word completed. STEP must leave it wholly for the reference.
  const int why = s.run(&c);
  const int retired = why == NEXT;
  if ((why != STEP && !retired) || c.interpreted || c.stepped ||
      c.slot || c.publish || c.stale || c.inexact_reads || c.data_fills ||
      c.fills != (u64)retired ||
      (!retired && c.stalls) || c.left != 512 - 45 * retired - (s64)c.stalls ||
      written || memcmp(ram, initial, sizeof ram) ||
      memcmp(hidden, (u8[8192]){0}, sizeof hidden)) return 1;
  const u32 line = ((u32)s.pc & 0x1fffffff) / 32;
  for (size_t i = 0; i < 512; ++i) {
    if (data[i] != (!retired && i == 1 ? s.data_tag : 0) ||
        fetched[i] != (retired && i == line ? line + 1 : 0)) return 1;
  }
  printf("%d %" PRIx64 " %" PRIx64 " %" PRIx64 " %" PRIx32,
         retired, c.pc, s.hi, s.lo, s.fcsr);
  for (size_t i = 0; i < 32; ++i) printf(" %" PRIx64, s.r[i]);
  for (size_t i = 0; i < 32; ++i) printf(" %" PRIx64, s.f[i]);
  return putchar('\n') == EOF;
}

int main(void) {
  for (size_t i = 0; i < sizeof samples / sizeof *samples; ++i) {
    if (probe(samples[i])) {
      const size_t offset = ((samples[i].pc & 0x1fffffff) - 0x400) / 4;
      fprintf(stderr, "unexpected exit, accounting or side effect on sample %zu"
                      " (word %08" PRIx32 ")\n", i, samples[i].program[offset]);
      return 1;
    }
  }
  return 0;
}
