# Comparison with an idealized architecture — December 24, 2026

**Dated assessment.** It authorizes no work and changes no
[decision](../DECISIONS.md). The [architecture guide](../ARCHITECTURE.md) owns the
contracts. The author of the proposal wrote it, so it is a self-review.
[Section 8](#8-checks-and-remaining-uncertainty) says what was reviewed separately.

**Outcome, December 25, 2026.** The work it recommended is done, and the text
below is unchanged:

- Change 1 is [#1959](https://github.com/boburning/pinch64/pull/1959). Change 2
  is [#1981](https://github.com/boburning/pinch64/pull/1981): libretro's own
  routine was repaired, as section 7 allows, because `write_state` would have
  needed changes that the player's saves share.
- Rooms were fixed in [#1964](https://github.com/boburning/pinch64/pull/1964)
  and [#1976](https://github.com/boburning/pinch64/pull/1976). Change 3, one
  shared rule for ending a session, isn't worth it after that. Both now try the
  write, ask, and then leave. They share about two lines, and the rest differs
  for the reasons in section 5.
- A late result, which has no test in section 6, can't reach another session
  while the player has one worker that handles its requests in order. A second
  worker would need that test.
- Changes 4 and 5 wait for the next save medium and the next input device.

It answers one question: which differences between Pinch64 and an architecture
derived from its behavior alone are worth adopting?

| Input | Revision |
| --- | --- |
| Behavior catalogue the proposal was derived from | [`74a085d7`](https://github.com/boburning/pinch64/tree/74a085d739b66038a4126864a082b7bbd8ef3d79/docs/spec), read from `main` `640733e0`. [Later corrections](../spec/README.md#revisions) |
| Proposal | [The original text](2026-12-24-architecture-proposal.md), unchanged (SHA-256 `4c61a702…3d020f73`) |
| Code compared | `f89e9bca` at first. Changed facts and all checks in section 8 at `b91bb9fd` |

## 1. Verdict

**Keep the current architecture. Don't restructure Pinch64 around the proposal.**

- Most of the proposal already exists, often in a better form.
- Several of its claims were wrong or unsafe once compared with the code
  ([section 9](#9-what-changed-from-the-proposal)).
- Tracing three changes through both designs found two places where one shared
  rule might help. Neither needs a new crate.
- A few small improvements came out of it. The first is
  [merged](https://github.com/boburning/pinch64/pull/1959). The next is small
  and has a trial that works but isn't ready ([section 7](#7-next-slice)).

The target is therefore today's crates and dependencies, with the contracts in
section 3 stated plainly and shared owners for the rules that section 5
names. A finding that the design is sound is not proof that it is
fast enough. No change here affects the speed of emulation.

## 2. What a redesign must keep

| Kind | Items |
| --- | --- |
| **Requirements.** Losing one is a defect | The same contract and input give the same run. Unfinished work survives a snapshot and takes effect once. A refused load changes nothing. A save that couldn't be written is never dropped silently. A renderer's writes to guest memory are part of the run. Libretro's frontend owns pacing and cartridge save files. The reference machine needs no compiler, GPU or UI. Play works offline |
| **Accepted policies.** The owner can change them | A state older than your progress is refused. Play with cheats uses its own files. A state fits one exact build. Rooms use a visible delay and don't predict. One process. A save is written on the session worker. A state file is trusted, so late join would first need a decoder for hostile ones |
| **Compatibility contracts.** They can change, but only with a migration or a version | Names and formats of saves, states and `.pinch64-disk` files. The 2,000,000-retirement request budget: movies count requests, and it decides where one without a field ends |
| **Incidental.** Free to change | Five state slots, the number of recovery copies, the 30, 300 and 600 request waits, how code is split into files, such as `player.rs` at about 7,100 lines |
| **Known limits and defects.** Not to be copied | Libretro's own file replacement ([section 7](#7-next-slice)). In a room, a write that first fails at the end was reported only after the save was lost ([#1964](https://github.com/boburning/pinch64/pull/1964) is changing that) |

**The proposal would have changed behavior** in ways its text didn't announce:

- The desktop would refuse a state after a cheat change. Today it loads with
  the state's cheats and then goes on with the current ones.
- A state would stay refused after the save's bytes returned to what they
  were. Today contents are compared, so it loads again.
- It calls its unit a field. Its step can end without one, so it behaves like
  today's request under a misleading name.

## 3. Target architecture

Keep the crates. `core` uses no other Pinch64 crate but the optional code generator,
`host` owns the shared session, and each surface owns its policy.

| Contract | Statement | Status |
| --- | --- | --- |
| Unit of execution | One *request* takes one input entry and ends as a field, no field, or halted | Exists |
| Exactly once | Buttons and sticks are levels, set again for each request. A Pak change, disk change, mouse movement or restart is applied once, by the call that names it. Cheats apply before every request, and boot codes once per boot. An interrupted request is resumed, never issued again | Exists. The guide doesn't say it in one place |
| Snapshot | Holds unfinished DMA, programming, interrupts and drawing. Not offered while a renderer submission is open | Exists |
| Restore | Can fail in three ways: refused, with nothing changed; the new renderer fails and the old one is rebuilt, so play goes on; or the renderer is lost, which needs `recover_renderer` | Exists |
| Renderer | Its continuation is guest state. Images and swapchains are not | Exists |
| Generated code | Checks live memory on entry and falls back in the same request. Forgetting to clear it costs speed, not correctness | Exists |
| A runtime with other timing | Runs under its own named contract, chosen at launch. The one under research runs inside `Machine` and needs no new session interface, but must expose its identity, contract version and capabilities. A small interface waits for a runtime that isn't that machine | [December 23 direction](2026-12-23-execution-architecture.md#9-session-interface) |
| Progress | In memory, visible, confirmed on disk, whole, kept as a copy. Each step fails differently | Exists since #1959 |
| Replacing a file | One staged publisher in `host`, with two policies: `write_state` follows a link, `write_owned_state` never does | **Libretro has another.** Section 7 |
| Ending a session | Progress that can't be written holds the end back until the player decides | Exists. **A room asks only about a failure that it already knows of.** #1964 is to close that |
| Protected media | One list that every surface must answer for | **Written twice.** With the next medium |

## 4. The critical contracts under realistic conditions

| Question | Finding | Evidence |
| --- | --- | --- |
| Can an interrupted request repeat an effect? | Not in the project. **The proposal could:** its `Break` result ended a step early and left the caller to repeat it, with the Pak swap inside. Withdrawn | Existing tests cut requests inside stalls, DMA, flash programming and native loops, then restore: 287 core tests passed |
| Can a late result reach the wrong session? | No path found. One action is pending at a time, results carry a request number, and a confirmation is checked again before it replaces a card | Player tests for rejected requests and stale confirmations passed. The search for paths was by reading |
| Is renderer state safe to drop? | No. The proposal called it a cache. A restore must rebuild it, and rebuilding can fail | 11 restore tests passed with the software Vulkan renderer. A failed rebuild and its recovery are tested with a stand-in |
| Does native execution need another boundary? | No. Exact fallback inside a request already works. The runtime under research has other timing, so it is a choice at launch and not an engine to fall back from | The native tests above, and reading |
| Does a save survive an interruption? | It didn't. A game can write one save over several seconds, and every kept copy could be partial. Fixed for solo play | #1959, with its tests and limits. Rooms: #1964, in progress |

## 5. Ranked comparison

| # | Change | Benefit | Cost | Evidence | Recommendation |
| --- | --- | --- | --- | --- | --- |
| 1 | Keep the last whole save | An interrupted save no longer costs the session's earlier ones | Up to nine small files per medium, briefly ten | Reproduced loss with a real game; #1959 | **Done** |
| 2 | `host`'s publisher for libretro's files | 64DD and SD card files stop deleting or breaking what is around them, and are confirmed on disk | Four cases where today's code does better must be solved first | Trial and review, section 7 | **Next** |
| 3 | One rule for ending a session, alone or in a room | The last write is always tried before the player is asked | Small, but the two wait for different things | The exercise below, #1964 | **Fix rooms first,** then see if a shared rule is still worth it |
| 4 | One list of protected media | A listed medium doesn't compile until each surface decides about it | As much code as now | Trial: adding a medium broke the player and libretro at one place each | **With the next medium** |
| 5 | A common form for timed input events in movies | The next device needs less recording code | Unknown. The movie format must stay readable | Cost measured below, saving not shown | Try it with the next device, inside `movie.rs` |
| 6 | One call that applies cheats and runs a request | A rule that can't be forgotten | Four callers, one of which needs the counts | Reading. Nothing is broken | Leave |
| 7 | A storage thread | Fewer stalls, if they are ever heard | Ordering, late failures, closing | The project measured and declined it for now | Defer to its own condition |
| 8 | Prediction in rooms | No input delay | A correction of four requests cost about 70 to 170 ms with a software renderer, more than the 67 ms of the four fields | [Existing measurements](../MULTIPLAYER.md#measure-rollback-before-optimizing), which are better on a real GPU | No change |
| 9 | New kernel, domain and application crates | None found | Every open branch and test | The exercise below | Withdraw |
| 10 | One policy for loading states | None: the differences are deliberate | Breaks rewind or undo | Reading | Withdraw |

### Three changes traced through both designs

**A new input device.** The proposal said that sessions and movies would stay
untouched. The history says otherwise. These are lines added in files that
aren't test files or READMEs, unit tests inside them included:

| Device | First landing: `core` | `host` | headless | Recording it in movies: `movie.rs` | headless |
| --- | ---: | ---: | ---: | ---: | ---: |
| Mouse ([#1674](https://github.com/boburning/pinch64/pull/1674)) | 264 | 46 | 73 | 255, with the Bio Sensor ([#1704](https://github.com/boburning/pinch64/pull/1704)) | 89 |
| Bio Sensor ([#1680](https://github.com/boburning/pinch64/pull/1680)) | 125 | 10 | 41 | as above | |
| Voice unit ([#1665](https://github.com/boburning/pinch64/pull/1665)) | 620 | 33 | 233 | 425 ([#1666](https://github.com/boburning/pinch64/pull/1666)) | 169 |

Libretro support came later and isn't counted. The session itself cost little.
**Recording cost much more, because each device got its own movie lines and
checks.** That is a real benefit of the proposal's single input stream, and the
first version of this assessment missed it. It would be a change inside
`movie.rs`. Whether it would make the next device cheaper isn't shown.

**A failed write as the game ends.** Alone, the player tries the last write,
holds the game open if it fails, and asks. A room also asked, but only if a
write had already failed. Its last write came after leaving, so a first failure
there could only be reported. The proposal's `decide_end` has the same gap
unless the write is tried first. What the two should share is the order: try,
decide, then leave. #1964 is being extended to do that inside `player` and
`room`. No new crate is needed. The two aren't the same, though: a room may
write only what both machines agree on, and must keep the other player waiting
while it asks.

**A new save medium.** Today it needs a comparison in `host`, then a refusal in
libretro and in the player that nobody is reminded to write. With change 4 the
compiler asks for both. The proposal's `Medium` type does the same, but needs a
publisher, a binding and a store in three new modules first. The list gets the
benefit without them. Neither can force a new medium onto the list.

## 6. The Gherkin catalogue

**Keep it whole, as a dated snapshot.** Its [README](../spec/README.md) now says
that it may differ from current behavior, that the guides own the contracts,
and that ordinary changes don't have to update it. The first version asked for
the opposite, and was out of date within hours when #1959 landed.

**Don't promote any scenario yet.** These were the best candidates. All have an
owning contract, and four of the five have tests that fail when they break. A
maintained copy would add upkeep and no check:

| Scenario | Contract | Existing tests, all run for this assessment |
| --- | --- | --- |
| Save, close and open again | [Player](../../crates/pinch64-player/README.md) | `sync_saves_each_changed_medium_and_retries_failed_writes`. For headless, `a_memory_objective_carries_progress_into_a_cold_scripted_run` |
| Refuse a state that doesn't fit and keep playing | [Restore](../ARCHITECTURE.md#graphics-restore-and-persistence) | `a_kept_state_that_does_not_fit_changes_nothing`, `protected_state_loads_check_the_board_and_each_mounted_pak` |
| Recover from a failed write | [Player](../../crates/pinch64-player/README.md) | `a_failed_write_blocks_and_is_retried`, `sync_saves_each_changed_medium_and_retries_failed_writes` |
| Replay a recording | [Testing](../TESTING.md) | `a_movie_records_a_run_and_verifies_its_replay` |
| Ignore a result meant for another session | [Player](../../crates/pinch64-player/README.md) | `rejected_requests_do_not_replace_a_completed_result_or_consume_a_revision`, `confirmation_for_an_earlier_recovery_cannot_replace_a_different_card` cover old *requests*. **A late result has no test** |

The gap in the last row needs a Rust test and not a scenario.

Start a maintained set when somebody needs to *read* scenarios to do a job, for
example a manual acceptance run of an installed package. A Gherkin runner isn't
worth its upkeep now: it would add a second way to call the same Rust tests.

## 7. Next slice

**Use `host`'s file replacement for libretro's 64DD and SD card files.**

`replace_file` in `crates/pinch64-libretro/src/frontend/disk.rs` is a second,
simpler version of `write_state` in `crates/pinch64-host/src/storage.rs`. I
ran the same small tests on both, on Linux:

| When a save is replaced | Libretro today | With `write_state` |
| --- | --- | --- |
| Another file named `<save>.tmp` is there | **Overwritten, then gone** | Kept |
| The save is a link to a file elsewhere | **Link replaced, linked file left old** | Linked file updated |
| Permissions of the existing file | **Reset** | Kept |
| The folder is flushed after the rename | **No**, so a power cut can undo a save that Pinch64 considers written | Yes |
| Permissions of a new file | The system's default | **Owner only (`0600`)** |
| A write was killed halfway | Its leftover is reused and removed | **Its leftover stays, one more each time** |
| The folder can be written but not read | Saved | **Not saved** |
| The folder can't be flushed | Not noticed | **The whole file is written again every ten seconds** |

The reviewer found the last three. The first two of them were run and the last
one was read in the code. So calling the shared routine as it is would trade
four problems for four others. The existing tests that keep disk and card
writes between sessions pass with either. I haven't seen a player lose anything
this way.

**Accept it when:**

1. The first four rows hold for both the 64DD and the SD card file, with tests
   that fail on today's code.
2. A new file keeps today's permissions, so that a frontend or a synced folder
   can still read it.
3. A killed write leaves at most one extra file, and a later save removes it
   without touching a file that Pinch64 didn't make.
4. A folder that can't be opened for reading still gets its save.
5. If the folder can't be flushed, the new file stays, the player is warned
   once, and unchanged data isn't written again every ten seconds. This also
   holds for the last write as the content closes. Test it on one file system
   that can't flush folders, such as shared storage on Android.
6. The added flush is timed on a slow disk. It runs inside the frontend's call.
7. The file format and names are unchanged, `Required` passes, and the change
   is checked on Windows.

**Depends on** nothing. No data is migrated.

**Stop if** points 2 to 5 need a change in `publish_state_file`, which the
player's own saves share, that weakens or complicates what it guarantees for
them. An option that only `write_state` uses is fine. Otherwise fix the first
four rows in libretro's own routine, which may turn out to be the smaller change.

The room work in #1964 is already under way and doesn't depend on this.

## 8. Checks and remaining uncertainty

Run on December 24, 2026 at `b91bb9fd`, Linux x86-64, 4 CPUs, Rust 1.100.1. All
passed unless the table says otherwise.

| Check | Kind | Result |
| --- | --- | --- |
| Core, native feature: tests on native execution, restore and resume | Executed | 287 passed |
| Host: restore, snapshot, cheats, mouse, contract and flush failures | Executed | 39 passed |
| Host with the software Vulkan renderer: restore and open submissions | Executed | 11 passed |
| Player: states, stale requests, failed writes, reopening | Executed | 11 passed |
| Libretro entry points: rewind, rollback, protected media, cheats | Executed | 7 passed |
| Headless: movie replay and refusal, save carried into a new run | Executed | 3 passed |
| File replacement, today's code | Experiment | 3 new tests **fail**, 1 trace shows no folder flush |
| File replacement, shared routine | Experiment | Same tests pass, the trace shows the flush, 2 save tests pass |
| Media list with one more medium | Experiment | Both surfaces refuse to compile |
| File replacement, leftovers and an unreadable folder | The reviewer's experiment | As in section 7 |
| Cost of past changes | Measured from history | Section 5 |
| Rollback and storage costs | The project's earlier measurements | Not repeated |

These are selections, not the full suites. A run of the whole libretro suite was
stopped by its time limit and is not counted. The experiments were not merged.

**Separate review.** Another agent tried to refute the first version of this
assessment, at `f89e9bca`. It supported "no broad redesign" and rejected the first
save fix, which was then changed. A third agent reviewed this version at
`147d3939`. "Don't restructure" held. It found six claims wrong or incomplete,
which are corrected here: the cost of recording devices, the direction for
other runtimes, what may change freely, the criteria and stop condition in
section 7, and what the tests in section 6 cover. Both agents were AI sessions,
as is the author.

**Not known:**

- Whether the design meets its full-speed targets. Nothing here measures that.
  The smallest useful step stays the [factory test](../DECISIONS.md#d33-delivery-boundaries).
- Behavior on Windows, on a slow disk and in a real power cut.
- Whether the player's large files hide a boundary worth having. One change to
  how a session ends was traced. The proposed `app` module and its table of
  allowed actions were not tried.
- Whether a path for late results was missed. A test that delays every worker
  result across a change of session would settle it.
- How many games write one save over seconds, as Hexen does.

## 9. What changed from the proposal

Kept: a synchronous machine without files, clock or network; one stream of
input; one writer for each save; results that say what they prove. The project
already works this way.

| Withdrawn or corrected | Why |
| --- | --- |
| New `session`, `progress`, `states`, `store` and `app` modules | Each already has an owner. The useful shared rules in section 5 don't need them |
| Commands inside a step with an early `Break`, and the word "field" for its unit | An effect could happen twice. The unit is a request |
| "GPU state is a cache" | The renderer's continuation is guest state |
| "On an error the live machine is untouched" | Hides the case where the renderer is lost |
| One `admit` for every surface, and revision numbers | The policies differ on purpose, and comparing contents refuses less |
| "A movie doesn't record its starting save" | It does. The gap was in the catalogue |
| "A new controller leaves sessions and movies untouched" | The history shows otherwise, though its single input stream points at a real cost |
| The host's wall clock in a room | The contract names the clock's contents |
| A separate storage thread | Deferred to the project's own condition |
| "Visible in the file" as the end of a save | A save must also be confirmed, whole and kept |
