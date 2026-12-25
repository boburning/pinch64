# Frame-rate methods: a first catalogue

December 24, 2026. A research draft for gate A3 of the
[native builds proposal](2026-12-22-native-builds-proposal.md#5-phase-a--the-factory-test).
It records methods and evidence. It authorizes nothing and changes no gate.
Game FPS patches as a player feature belong to
[M6-25](../ENHANCEMENTS.md#delivery-map).

**Nothing here has been run on Pinch64, except where a line says so.** Each
line says whether a source states it, it is inferred, or it is a proposal.

## What the gate asks

A3 has two ways. This catalogue serves the second, "rate raised":

- In one game the kit run draws at least 2.0 times the distinct frames per
  guest second of the run without the patch.
- A guest event named before the run recurs within 1% of its interval.
- The method comes from a written catalogue and uses no decompilation.
- No frame is generated or interpolated. The scoring route's named actions,
  audio and save still pass.

Three things follow. They are inferred.

- NTSC games draw at 60 divided by a whole number of fields. From 30 to 60
  is exactly 2.0 times, so one missed field fails. From 20 to 60 has margin.
  From 20 to 30 is 1.5 times and fails.
- A frame counts only if its picture differs. Drawing twice for each step of
  game logic adds none. The logic must step more often, in smaller steps.
- Audio usually paces itself from the retrace, apart from game logic. It
  would not show that the logic ran fast. The named event should be a logic
  event, such as a clock digit or a looping animation.

## How a game paces its frames

The console's own library documents the mechanisms. An observer of the
machine sees each one without the game's source.

| Mechanism | Source | What the machine shows |
| --- | --- | --- |
| The VI manager sends a message every N retraces | [`osViSetEvent`](https://ultra64.ca/files/documentation/online-manuals/man/n64man/os/osViSetEvent.html): "message send cycle = 60Hz/retrace count" | The VI interrupt, a countdown reloaded from N, a queue send |
| A game waits for several retrace messages for each frame | Inferred from the same manual page and the scheduler's [per-retrace client messages](https://github.com/decompals/ultralib/blob/main/src/sched/sched.c#L258) | Fields between changes of the displayed buffer |
| A swap takes effect at the next retrace | [`osViSwapBuffer`](https://ultra64.ca/files/documentation/online-manuals/man/n64man/os/osViSwapBuffer.html) | The buffer base changes at a retrace, not at the call |
| Frame time measured from the CPU counter | [`osGetCount`](https://ultra64.ca/files/documentation/online-manuals/man/n64man/os/osGetCount.html): the counter runs at half the CPU clock | One counter read for each frame, and a RAM cell that follows the fields in a frame |
| Fixed logic ticks, several for each drawn frame | Inferred from a report on one game by [TASVideos](https://tasvideos.org/GameResources/N64/MarioKart64/Patches) | A loop body that runs N times for each flip |

One caution from the library's source: it
[writes the buffer address at every retrace](https://github.com/decompals/ultralib/blob/main/src/io/viswapcontext.c#L59).
A flip is a change of that address, not a write to it. Pinch64's
[frame counter](../../tools/bench/README.md#count-frame-flips-between-actions)
already counts flips this way.

## Sort the game first

These steps are proposals. None has been tried.

1. Record the fields between flips over the span. One steady value means a
   fixed wait. A varying value means that the game draws as fast as it can.
2. Run again with a time cost changed, so that the fields between flips
   change. Search RAM for cells whose value in each frame equals the fields
   that frame or the one before took. A hit is a frame-time variable.
3. Count loop bodies in the game's thread that run as many times as there
   are fields between flips. A hit is a tick loop.
4. Measure the named event in guest seconds in both runs. If its interval
   holds while the frame count changes, the logic follows time. If the
   interval moves with the frame count, the logic counts frames.

[Peanuts](https://github.com/igawa6/peanuts-native/blob/main/peanuts-docs/development/FPS-METHODS.md)
sorts games the same way with a player's test: at caps of 30 and 60, does a
three-second walk end in the same place?

## The methods

Ordered by how little they need to know about the game.

| | Method | Needs to know | 2.0 times | The 1% event | Standing |
| --- | --- | --- | --- | --- | --- |
| M1 | Lower CPU, RSP and drawing time; leave the counter and VI alone | Nothing | Only where the game draws as fast as it can | Inferred to hold if logic follows time | Candidate. It is also A3's first way |
| M2 | Change the counter rate or the VI rate | Nothing | Possible | Expected to fail | A probe for sorting only |
| M3 | Replay a published code | The exact revision | Possible | Fails in 10 of 38 by their authors' notes, one with a question mark | Evidence only. See below |
| M4 | Shorten the frame wait where logic follows time | One site | Inferred, with M1. No margin from 30 | Inferred to hold | The main candidate |
| M5 | Shorten the wait and lower the tick count | Two or more sites | Inferred: exactly 2.0 | Inferred to hold | Candidate without margin |
| M6 | Shorten the wait and correct each frame-counted constant | Every such site | Possible | Fails until complete | Dead end without source |
| M7 | Inject a routine | The game's code | Not verified | Not verified | Evidence only. See below |

### M1. Lower the time costs

- **Changes** how much work fits in a field. Guest clocks keep their rate.
- **Gain.** Only a game that draws as fast as it can gains. On the #1838
  branch one slowed span rose from 21.6 to 28.6 frames a guest second with
  drawing time halved and the RSP cost at 1 half tick. That was a
  [local trial](https://github.com/boburning/pinch64/issues/1893#issuecomment-8049405334)
  of a setting the branch does not have. An opening sequence in another game
  kept its rate at every CPU and RSP cost tried, by
  [section 5](2026-12-22-native-builds-proposal.md#5-phase-a--the-factory-test).
  Inferred: 2.0 times needs a game that runs
  at half its own cap or less.
- **Fails** on a game with a fixed wait: nothing changes. A game that counts
  frames runs fast.
- **Evidence elsewhere.** Other emulators offer this as a global setting and
  check it on no game. Mupen64Plus has
  [`CountPerOp` and an overclock divisor](https://github.com/mupen64plus/mupen64plus-core/blob/master/src/main/main.c#L428-L429),
  and its libretro core warns of Count Per Op that
  [changing it "will break stuff"](https://github.com/libretro/mupen64plus-libretro-nx/blob/develop/libretro/libretro_core_options.h#L1495).
  Project64 ships
  [an overclock setting](https://github.com/project64/project64/blob/2e88fbe88d04685c350f31e4d0a812b5bc8df56b/Config/Enhancements/GoldenEye%20007%20(U).enh)
  on by default for one game.

### M2. Change the counter rate or the VI rate

- **Changes** the time base that the game reads.
- **Gain.** Inferred: a faster VI gives a fixed-wait game more frames in a
  guest second, and its logic runs faster by the same factor. Expect the 1%
  rule to fail. Use it in step 2 above.
- **Evidence.** The Mupen64Plus libretro core offers a
  [VI refresh option](https://github.com/libretro/mupen64plus-libretro-nx/blob/develop/libretro/libretro_core_options.h#L1434-L1451)
  as an overclock.
- **Rule.** [#499](https://github.com/boburning/pinch64/issues/499) says not
  to change guest clocks silently. A kit that used M1 or M2 would name it.

### M4. Shorten the frame wait where logic follows time

- **Changes** the number of retraces the game waits for each frame: a
  variable, an immediate, or the argument to `osViSetEvent`.
- **Finding the site** (proposed). Walk back from the flip to the swap call,
  to its thread, to that thread's message receives. Candidates are an
  immediate loaded once a frame that equals the fields between flips, a RAM
  cell read on that path with that value, and the cell that the VI manager
  reloads its countdown from. Set each to 1 and count frames. Leave the
  scheduler's own retrace count alone: audio is paced from it.
- **Gain.** Inferred: from 60/N to 60 if the work fits in a field, so pair
  it with M1. Speed holds because each step is measured.
- **Fails** when the work does not fit: frames repeat, or the wait stays.
  Parts that count frames anyway, such as text and cutscenes, run fast.
- **Evidence.** None found of this change with speed kept. It is inferred
  from the mechanisms above.

### M5. Shorten the wait and lower the tick count

- **Changes** two things: ticks for each drawn frame to 1, and the wait to
  one retrace.
- **Gain.** Inferred: 30 to 60 with logic still at 60 ticks a second.
  Exactly 2.0 times, with no margin.
- **Fails** with the tick count alone. TASVideos reports that "the lag
  frames every other frame still exist" and the game plays at half pace.
  Constants can differ by game mode.

### M6. Correct every frame-counted constant

- **Needs** every speed, timer and animation step. No bounded search from
  observation is known.
- **Evidence.** A published note on one game reads "Too fast, needs pacing
  code". Peanuts records the same dead end as its last method, for when
  nothing above works safely.

### M3 and M7. Published codes and injected routines

The owner's lean in
[section 9](2026-12-22-native-builds-proposal.md#owners-answers-so-far) is to
re-derive effects and not copy Project64's files, which are GPLv2. Until
that is decided, published codes are evidence of what a game allows. They
are not a method a kit may use.

Counts from
[Project64's enhancement files](https://github.com/project64/project64/tree/2e88fbe88d04685c350f31e4d0a812b5bc8df56b/Config/Enhancements),
by entry name and code form, with nothing run:

- 115 files hold 183 entries. About 54 concern frame rate or pacing.
- 38 aim at a higher rate, in 24 titles. 29 write a small whole number to
  one to five addresses, by their form. 3 rewrite an instruction's
  immediate. 6 are
  injected routines, in 2 titles.
- **10 of the 38 carry the author's note that the game runs too fast,** in 9
  titles. One of the ten says so with a question mark. No file ships a speed fix for them. Other notes say "May freeze"
  and "physics can get wonky".

So 10 of 38 published changes are noted as too fast, one with a question
mark. Whether the other 28 keep speed is unknown. Nothing was run.

## What breaks

- Physics, by an author's note. Animation tied to frames, by TASVideos.
  Movies hold their own rate, by Peanuts.
- Inferred: a game that reads the pad once a frame samples input twice as
  often. A route's input timing can then shift, and a route here has
  [already failed](2026-12-22-native-builds-proposal.md#5-phase-a--the-factory-test)
  on a shift of one request.

## How the reference projects do it

- **Peanuts** keeps one table: method, when it fits, the profile rows, and
  examples. Methods run from cheapest and most general to a last entry for
  when nothing works safely. It lists traps already met. After every game
  it adds the example, a row if the method is new, and a trap if one
  failed. Its
  [contributing guide](https://github.com/igawa6/peanuts-native/blob/main/CONTRIBUTING.md)
  requires measured frame times and game speed for a cap, or a mark that
  the cap is experimental. Keep that shape here.
- **Ports built with N64Recomp** raise the rate by
  [RT64](https://github.com/rt64/rt64/blob/main/README.md), which
  interpolates "by generating new frames".
  [Zelda 64: Recompiled](https://github.com/Zelda64Recomp/Zelda64Recomp/blob/dev/README.md#high-framerate-support)
  says that changing the frame rate has no effect on gameplay. None was
  found that raises the logic rate. The gate excludes this.

## Not verified

- Every proposed search. No game has been sorted.
- Whether any published code keeps game speed, and what the "Lagfix"
  entries change.
- Whether any game paces frames by polling the VI's current line.
- Three sites refused the fetch: n64brew.dev, emulation.gametechwiki.com
  and dinosaurpla.net.

## Not in scope

- Interpolated or generated frames, and frames that an emulator repeats.
- Running the emulator faster than real time.
- Patches built from a decompilation.
- Console clock modifications.

## After each game

Add the game's class, the method tried and its measured rate and event
interval. Add a row if the method is new. Add a trap if it failed.

A game of the factory test stays unnamed. Publish its class and counts
only, and keep its addresses and evidence private.
