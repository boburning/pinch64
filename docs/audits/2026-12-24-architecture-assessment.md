# Comparison with an idealized architecture — December 24, 2026

**Dated assessment.** It authorizes no work and changes no
[decision](../DECISIONS.md). The [architecture guide](../ARCHITECTURE.md) owns the
contracts. The author of the proposal wrote it, so it is a self-review.
[Section 8](#8-checks-and-remaining-uncertainty) says what was reviewed separately.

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
- Tracing real changes through both designs showed no saving from new crates.
- Three small improvements came out of it. The first is
  [merged](https://github.com/boburning/pinch64/pull/1959). The next is small
  and has a working trial ([section 7](#7-next-slice)). The third waits for
  the next save medium.

The target is therefore today's crates and dependencies, with the contracts in
section 3 stated plainly and one shared owner for two rules that are now
written twice. A finding that the design is sound is not proof that it is
fast enough. No change here affects the speed of emulation.

## 2. What a redesign must keep

| Kind | Items |
| --- | --- |
| **Requirements.** Losing one is a defect | The same contract and input give the same run. Unfinished work survives a snapshot and takes effect once. A refused load changes nothing. A save that couldn't be written is never dropped silently. A renderer's writes to guest memory are part of the run. Libretro's frontend owns pacing and cartridge save files. The reference machine needs no compiler, GPU or UI. Play works offline |
| **Accepted policies.** The owner can change them | A state older than your progress is refused. Play with cheats uses its own files. A state fits one exact build. Rooms use a visible delay and don't predict. One process. A save is written on the session worker |
| **Incidental.** Free to change | The 2,000,000-retirement request budget, five state slots, the number of recovery copies, the 30, 300 and 600 request waits, file names, file sizes such as `player.rs` at about 7,100 lines |
| **Known limits and defects.** Not to be copied | A state from somebody else is trusted input. Libretro's own file replacement ([section 7](#7-next-slice)). If the disk fails, a room's host can be told of a lost save only after the end ([#1964](https://github.com/boburning/pinch64/pull/1964)) |

**The proposal would have changed behavior** in ways its text didn't announce:

- The desktop would refuse a state after a cheat change. Today it loads with
  the state's cheats and then goes on with the current ones.
- A state would stay refused after the save's bytes returned to what they
  were. Today contents are compared, so it loads again.
- A movie or room would count fields. Today both count requests, and a request
  can end without a field.

## 3. Target architecture

Keep the crates. `core` depends on nothing but the optional code generator,
`host` owns the shared session, and each surface owns its policy.

| Contract | Statement | Status |
| --- | --- | --- |
| Unit of execution | One *request* takes one input entry and ends as a field, no field, or halted | Exists |
| Exactly once | Buttons and sticks are levels, set again for each request. A Pak change, disk change, mouse movement or restart is applied once, by the call that names it. An interrupted request is resumed, never issued again | Exists. The guide doesn't say it in one place |
| Snapshot | Holds unfinished DMA, programming, interrupts and drawing. Not offered while a renderer submission is open | Exists |
| Restore | Can end in two failures: refused, with nothing changed, or renderer lost, which needs `recover_renderer` | Exists |
| Renderer | Its continuation is guest state. Images and swapchains are not | Exists |
| Generated code | Checks live memory on entry and falls back in the same request. Forgetting to clear it costs speed, not correctness | Exists |
| A runtime with other timing | A separate runtime with its own contract, not an engine behind a shared interface. Matches the [December 23 direction](2026-12-23-execution-architecture.md#9-session-interface) | Direction |
| Progress | In memory, visible, confirmed on disk, whole, kept as a copy. Each step fails differently | Exists since #1959 |
| Replacing a file | One routine in `host` | **Written twice.** Section 7 |
| Protected media | One list that every surface must answer for | **Written twice.** With the next medium |

## 4. The critical contracts under realistic conditions

| Question | Finding | Evidence |
| --- | --- | --- |
| Can an interrupted request repeat an effect? | Not in the project. **The proposal could:** its `Break` result ended a step early and left the caller to repeat it, with the Pak swap inside. Withdrawn | Existing tests cut requests inside stalls, DMA, flash programming and native loops, then restore: 287 core tests passed |
| Can a late result reach the wrong session? | No path found. One action is pending at a time, results carry a request number, and a confirmation is checked again before it replaces a card | Player tests for rejected requests and stale confirmations passed. The search for paths was by reading |
| Is renderer state safe to drop? | No. The proposal called it a cache. A restore must rebuild it, and rebuilding can fail | 11 restore tests passed with the software Vulkan renderer. A failed rebuild and its recovery are tested with a stand-in |
| Does native execution need another boundary? | No. Exact fallback inside a request already works. A shared interface would hide that the runtime under research has other timing | The native tests above, and reading |
| Does a save survive an interruption? | It didn't. A game can write one save over several seconds, and every kept copy could be partial. Fixed for solo play | #1959, with its tests and limits. Rooms: #1964, reviewed and passing CI, not merged |

## 5. Ranked comparison

| # | Change | Benefit | Cost | Evidence | Recommendation |
| --- | --- | --- | --- | --- | --- |
| 1 | Keep the last whole save | An interrupted save no longer costs the session's earlier ones | Up to nine small files per medium, briefly ten | Reproduced loss with a real game; #1959 | **Done** |
| 2 | One routine for replacing a file | Libretro's 64DD and SD card files stop deleting or breaking what is around them, and are confirmed on disk | A few lines fewer. Permissions and unflushable folders need a decision | Trial, section 7 | **Next** |
| 3 | One list of protected media | A listed medium doesn't compile until each surface decides about it | As much code as now | Trial: adding a medium broke the player and libretro at one place each | **With the next medium** |
| 4 | One call that applies cheats and runs a request | A rule that can't be forgotten | Four callers, one of which needs the counts | Reading. Nothing is broken | Leave |
| 5 | A storage thread | Fewer stalls, if they are ever heard | Ordering, late failures, closing | The project measured and declined it for now | Defer to its own condition |
| 6 | Prediction in rooms | No input delay | A correction cost about 170 ms where a request took 33 ms | [One existing measurement](../MULTIPLAYER.md#measure-rollback-before-optimizing) | No change |
| 7 | New kernel, domain and application crates | None found | Every open branch and test | The exercise below | Withdraw |
| 8 | One policy for loading states; one engine interface | None: the differences are deliberate | Breaks rewind, undo or research | Reading | Withdraw |

### Two changes traced through both designs

**A new input device.** The proposal said that sessions and movies would stay
untouched. The project's history says otherwise. These are the lines added
outside test files when each device first landed:

| Change | `core` | `host` | Surface |
| --- | ---: | ---: | --- |
| [N64 Mouse](https://github.com/boburning/pinch64/commit/c76c60757264ececca06abafda6c8e68085c9e55) | 264 | 46 | headless 73 |
| [Bio Sensor](https://github.com/boburning/pinch64/commit/017df9476f53371f1186475100da437c953e49bf) | 125 | 10 | headless 41 |
| [Voice unit](https://github.com/boburning/pinch64/commit/b204d624a84399146abbcb598d3b9dcd487ce64a) | 620 | 33 | headless 233 |
| [Cartridge clock](https://github.com/boburning/pinch64/commit/e7040ce9c349ec740212e7c1870b8cf07b8c752a) | 662 | 9 | none |
| [SD card in libretro](https://github.com/boburning/pinch64/commit/bac818dac8e71b9364abc519eb887702fcb2d523) | 178 | 15 | libretro 317 |

The work is in the device and the surface. The shared seam cost 9 to 46 lines,
so there is little left to save. In the proposal, a mouse would touch `vocab`,
`machine`, `session`, `hardware`, `libretro` and `tools`: six modules where
three crates changed. Files with unit tests inside them are counted whole, and
later follow-ups are not included.

**A new save medium.** Today it needs a comparison in `host`, then a refusal in
libretro and in the player that nobody is reminded to write. With change 3 the
compiler asks for both. The proposal's `Medium` type does the same, but needs a
publisher, a binding and a store in three new modules first. The list gets the
benefit without them. Neither can force a new medium onto the list.

## 6. The Gherkin catalogue

**Keep it whole, as a dated snapshot.** Its [README](../spec/README.md) now says
that it may differ from current behavior, that the guides own the contracts,
and that ordinary changes don't have to update it. The first version asked for
the opposite, and was out of date within hours when #1959 landed.

**Don't promote any scenario yet.** These were the best candidates. Each already
has an owning contract and tests that fail when it breaks, so a maintained
copy would add upkeep and no check:

| Scenario | Contract | Existing tests, all run for this assessment |
| --- | --- | --- |
| Save, close and open again | [Player](../../crates/pinch64-player/README.md) | `dedicated_card_survives_relaunch_and_copies_without_using_a_numbered_slot`, `a_memory_objective_carries_progress_into_a_cold_scripted_run` |
| Refuse a state that doesn't fit and keep playing | [Restore](../ARCHITECTURE.md#graphics-restore-and-persistence) | `a_kept_state_that_does_not_fit_changes_nothing`, `protected_state_loads_check_the_board_and_each_mounted_pak` |
| Recover from a failed write | [Player](../../crates/pinch64-player/README.md) | `a_failed_write_blocks_and_is_retried`, `sync_saves_each_changed_medium_and_retries_failed_writes` |
| Replay a recording | [Testing](../TESTING.md) | `a_movie_records_a_run_and_verifies_its_replay` |
| Ignore a result meant for something else | [Player](../../crates/pinch64-player/README.md) | `rejected_requests_do_not_replace_a_completed_result_or_consume_a_revision`, `confirmation_for_an_earlier_recovery_cannot_replace_a_different_card` |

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
| Permissions of the existing file | Reset | Kept |
| The folder is flushed after the rename | **No**, so a power cut can undo a save already reported as done | Yes |
| Permissions of a new file | The system's default | **Owner only (`0600`)** |

The existing tests that keep disk and card writes between sessions also pass
with the change. I haven't seen a player lose anything this way.

**Accept it when:**

1. The first four rows hold for both the 64DD and the SD card file, with tests
   that fail on today's code.
2. A new file keeps today's permissions, so that a frontend or a synced folder
   can still read it. The shared routine needs a way to ask for that.
3. If the folder can't be flushed, the new file stays, the player is warned
   once, and the write is tried again at the next save point.
4. A file system that can't flush a folder at all doesn't cause a warning in
   every session. Decide this from a test on one such system.
5. The added flush is timed on a slow disk. It runs inside the frontend's call.
6. The file format and names are unchanged, `Required` passes, and the change
   is checked on Windows.

**Depends on** nothing. [#1965](https://github.com/boburning/pinch64/pull/1965)
changes when the *player* retries a write and doesn't touch this code. No data
is migrated.

**Stop if** points 2 to 4 need a second policy inside `write_state` that makes
the player's saves harder to reason about. Then fix the four rows in place.

Two open items are not architecture and don't depend on this: merging #1964,
and its follow-up, which tries the last write before a room ends.

## 8. Checks and remaining uncertainty

Run on December 24, 2026 at `b91bb9fd`, Linux x86-64, 4 CPUs, Rust 1.100.1. All
passed unless the table says otherwise.

| Check | Kind | Result |
| --- | --- | --- |
| Core, native feature: tests on native execution, restore and resume | Executed | 287 passed |
| Host: restore, snapshot, cheats, mouse, contract and flush failures | Executed | 39 passed |
| Host with the software Vulkan renderer: restore and open submissions | Executed | 11 passed |
| Player: states, late results, failed writes, reopening | Executed | 11 passed |
| Libretro entry points: rewind, rollback, protected media, cheats | Executed | 7 passed |
| Headless: movie replay and refusal, save carried into a new run | Executed | 3 passed |
| File replacement, today's code | Experiment | 3 new tests **fail**, 1 trace shows no folder flush |
| File replacement, shared routine | Experiment | Same tests pass, the trace shows the flush, 2 save tests pass |
| Media list with one more medium | Experiment | Both surfaces refuse to compile |
| Cost of past changes | Measured from history | Section 5 |
| Rollback and storage costs | The project's earlier measurements | Not repeated |

These are selections, not the full suites. A run of the whole libretro suite was
stopped by its time limit and is not counted. The experiments were not merged.

**Separate review.** Another agent tried to refute the first version of this
assessment, at `f89e9bca`. It supported "no broad redesign" and rejected the first
save fix, which was then changed. #1959 and #1964 each had their own review.
Sections 6 and 7 are new and have not been reviewed.

**Not known:**

- Whether the design meets its full-speed targets. Nothing here measures that.
  The smallest useful step stays the [factory test](../DECISIONS.md#d33-delivery-boundaries).
- Behavior on Windows, on a slow disk and in a real power cut.
- Whether a path for late results was missed. A test that delays every worker
  result across a change of session would settle it.
- How many games write one save over seconds, as Hexen does.

## 9. What changed from the proposal

Kept: a synchronous machine without files, clock or network; one stream of
input; one writer for each save; results that say what they prove. The project
already works this way.

| Withdrawn or corrected | Why |
| --- | --- |
| New `session`, `progress`, `states`, `store` and `app` modules | Each already has an owner. No saving in section 5 |
| One entry per field, and commands with an early `Break` | Wrong unit, and an effect could happen twice |
| "GPU state is a cache" | The renderer's continuation is guest state |
| "On an error the live machine is untouched" | Hides the case where the renderer is lost |
| One `admit` for every surface, and revision numbers | The policies differ on purpose, and comparing contents refuses less |
| "A movie doesn't record its starting save" | It does. The gap was in the catalogue |
| "A new controller leaves sessions and movies untouched" | The history shows otherwise |
| The host's wall clock in a room | The contract names the clock's contents |
| A separate storage thread | Deferred to the project's own condition |
| "Visible in the file" as the end of a save | A save must also be confirmed, whole and kept |
