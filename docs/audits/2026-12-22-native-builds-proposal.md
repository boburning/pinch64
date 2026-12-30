# Native builds proposal — December 22, 2026

**Proposal for the owner, accepted in part.** [D33](../DECISIONS.md#d33-delivery-boundaries)
accepts phase A and work on the base runtime's gate as headless research, and
records the owner's other answers. On December 26 the owner made native builds
the [committed direction](../DECISIONS.md#december-26-committed-direction) and
started two pieces of work in `main`. Everything else here is still a proposal:
this record itself changes no
[decision](../DECISIONS.md), contract or issue scope. The
[implementation plan](../IMPLEMENTATION_PLAN.md), the linked subsystem guides,
[#3](https://github.com/boburning/pinch64/issues/3),
[#4](https://github.com/boburning/pinch64/issues/4) and
[Project #3](https://github.com/users/boburning/projects/3) keep ownership of
accepted work. It was written against
[`668570e0`](https://github.com/boburning/pinch64/tree/668570e0) after the owner
stated the end goal: something like
[Peanuts Native](https://github.com/igawa6/peanuts-native), for N64 games and
not limited to Android. It was revised after the
[reuse audit](2026-12-22-reuse-audit.md) and after two independent checks tried
to falsify its central claims.

## 1. Outcome

A player picks an N64 ROM they own and presses **Build**. Where the project has a kit for that game, the app prepares it once and from then on starts it as a prepared, enhanced game. Every other game plays in the same app, on the same runtime, without a kit. The catalogue of kits keeps growing.

The long-term product is that catalogue and the process that makes it. The runtime and the renderer are means, adopted where an existing one fits.

What must still work:

- Offline, account-free play of original ROMs and existing saves.
- The exact machine, unchanged, as the reference for every other mode.
- One instance-owned machine and deterministic guest time inside each declared timing contract.
- No ROM bytes, translated code, assets or private catalogue result in Git. Built games stay on the player's device.
- No paid capacity, hosted backend or telemetry.

Not goals: cycle-exact timing in native builds, converting every ROM to compiled-only code, and an iOS or console release.

## 2. The bet

**Per-game understanding is the scarce thing, and Pinch64 can manufacture it.**

- A faster emulator, a high-resolution renderer and a Build button do not by themselves give a player more than existing N64 emulators do. N64 emulation is not slow, so the Peanuts form does not carry its value over. What an emulator cannot give is a game that is known: checked against a reference, with settings and enhancements that were proved on that game.
- The recompilation projects get that knowledge from human decompilation, one game at a time. The [ecosystem survey](../ECOSYSTEM.md#recompilation-and-native-ports) lists a handful of shipped ports.
- Peanuts scales the same kind of work with profiles and agents. Its release lists 197 games, each with a project-shipped profile. It publishes an agent bring-up guide, a symptom index and a catalogue of frame-rate methods, and its contributing guide has a section on AI agents.
- Pinch64 has three assets together that no other project has: an exact, instrumented machine; agents that design, implement and check; and a large private corpus.

Two earlier results decide what the bet tries first:

- The first prepared-runtime candidate replaced the system library and had to recognize it in every game. It [failed its transfer](../EXECUTION_STRATEGY.md#hybrid-with-the-games-own-kernel) on a wrong boot entry address, and an unscored follow-up then stopped at library code it did not recognize.
- The [hybrid](../EXECUTION_STRATEGY.md#hybrid-with-the-games-own-kernel) keeps the game's own kernel and recognizes nothing. It passed a transfer and a narrow [speed test](https://github.com/boburning/pinch64/issues/4#issuecomment-7956803824).

So the game's own kernel comes first, and replacing library services is a later, optional step. The same speed test, on one cloud host with a software GPU, found that compiled CPU code added nothing reliable and said it "needs a new design". CPU translation therefore has to earn its place, and the gain a player sees has to come from somewhere else. [Section 4](#4-architecture) and question A3 deal with that.

The bet can fail. [Section 5](#5-phase-a--the-factory-test) tests it first and cheaply, and [section 8](#8-if-the-test-fails) says what remains.

## 3. How gates work

Agents design, implement and check this work. So every gate and stop rule below is a scripted check with these properties:

- An agent can run it on a host that agents can reach today: a cloud x86-64 Linux session with software Vulkan, the hosted `ubuntu-24.04-arm` runner or the hosted Windows runner. It needs no owner hardware and no person.
- A check on a hosted public runner uses public cartridges only. A check that needs an authorized private game runs in an agent's cloud session under the [private-input rules](../../tools/bench/README.md#private-test-inputs). A log recorded from a private game is private too.
- It is declared and frozen before the scored run, and a fresh reviewing agent can recompute the result from the raw output.
- Speed is a paired ratio on one host, not a frame rate. A gate makes no hardware-specific performance claim; the [host scope](../TESTING.md#current-host-verification-scope) keeps those for the owner's PC.
- Pictures are compared by a measure declared with the gate before the run, and then by an independent agent review, as the speed test did.

Checks that need the owner or a device the owner holds are listed in [owner confirmations](#owner-confirmations). They add evidence when they happen. They block nothing.

This proposal sets no dates. Work is ordered by what depends on what: each phase starts when the gate it depends on has passed, and independent work runs alongside.

## 4. Architecture

**One runtime plays every game. A kit turns on switches.** Each switch is checked against the setting below it, and a switch that fails its check stays off while the game keeps working. This is the proposed design. Until the owner decides the D23 and D30 row in [section 9](#9-decisions-for-the-owner), Exact stays the player's default and the base runtime stays research. The owner decided on December 28: [D34](../DECISIONS.md#d34-delivery-boundaries).

| Switch | Off: always works | On: from a kit | Needs | Checked by |
|---|---|---|---|---|
| Timing | The base runtime's defaults | Per-game settings, including how much of the console's slowdown to remove | A route | Route comparison with the exact machine |
| CPU code | Interpreter | Whole functions compiled ahead of time. The game's own kernel is compiled like any other code, and the interpreter covers anything unmapped | A code map | Checkpointed replay |
| Kernel | The game's own, against modelled hardware | Replaced library services | Recognized library functions | Route comparison |
| Graphics | The exact renderer | A display-list renderer: widescreen, interpolation, less work on weak GPUs | The microcode identified | Picture measure against the exact renderer |
| Game patches | None | Frame-rate and similar patches | Per-game work | Route comparison |

A **native build** is a game with the CPU switch on and a stated share of its instructions compiled. It needs nothing recognized.

| Part | What it does | Starts from |
|---|---|---|
| Exact machine | Reference and oracle. Its opt-in code record holds fetched code lines, and its store record holds each word's ROM origin | `pinch64-core` ([`Machine::enable_code_record`](../ARCHITECTURE.md#ownership) and `enable_code_store_record`) |
| Base runtime | Plays every game under the coarse timing contract, with the game's own kernel and compiled RSP code | The [#1838](https://github.com/boburning/pinch64/pull/1838) research branch. [Section 7](#7-the-base-runtime) gives its gate |
| Bus log and replay | Records everything the CPU receives from outside: device, timer and cartridge reads; interrupts and resets with their instruction count; device writes into RAM with their count. Replays the log into a CPU engine with no devices, and compares RAM and registers at checkpoints | New. The core has no running instruction counter and no bus-read hook. The existing code replay covers one code range and cannot take an exception |
| Code map | Functions, loaded segments and overlays, indirect targets, library names where known. Each entry says whether it is observed, inferred or validated | First versions on the [#1771](https://github.com/boburning/pinch64/pull/1771) branch: a symbol-file builder, run on one game and one route, and a library recogniser whose only transfer result is 40 of 115 functions. Written in [N64Recomp](https://github.com/N64Recomp/N64Recomp)'s symbol format, so that existing tools read it. The bus log supplies calls, indirect targets and device access by calling address |
| Machine play | Explores a game from snapshots: tries inputs, keeps those that reach code not seen before, and repeats from there. Produces routes and feeds the code map | New. Snapshots and input scripts exist |
| Factory | Per game: survey, code map, bring-up, routes, switches, kit. Run by agents from a written guide and a symptom index | New. Uses `tools/bench`, the headless runner and the [knowledge-flow rules](../EXECUTION_STRATEGY.md#recommended-composition-and-knowledge-flow) |
| Kit | Project-shipped, signed, data only: identity, which switches are on, their settings and what checked each one. It carries the code map only if the owner allows that in [section 9](#9-decisions-for-the-owner) | New |
| Oracle harness | Plays a scripted route on the exact machine and on the runtime under test, then compares named actions, audio, saves and pictures | `tools/bench` and the headless runner have controller scripts, movies, digests and paired medians. Named actions, comparison with a tolerance, a picture distance and emulation-thread CPU time are new work |
| Player | Library with labels from the compatibility inventory, Build queue, per-game page | `pinch64-player`, `pinch64-slint` |

Four rules hold the design together:

- **Knowledge is the product; mechanisms are replaceable.** A kit must not depend on which translator or renderer reads it.
- **Every switch has a fallback.** A game with no kit, a failed build or a failed switch still plays.
- **Two kinds of check.** Compiled code against interpreted code is exact: same log, same RAM and registers at every checkpoint. Everything that changes timing, the kernel, the picture or the game is a route comparison with a tolerance. The replay log cannot be recorded from the exact machine, whose modelled caches make its RAM lag its own stores, and it cannot check a build that replaces the kernel.
- **A kit never contains game code or data.** Prepared code, caches, logs and learned facts are made on the player's device or in private sessions and stay there. Shipping patches or routes needs an owner decision first, because the current [publication rule](../TESTING.md#compatibility-evidence-levels) does not cover them.

### Curated data and a finite catalogue

Wikipedia lists 388 official N64 games across all regions, without the 64DD ([list](https://en.wikipedia.org/wiki/List_of_Nintendo_64_games)), and a released game does not change. Regions and revisions make more ROM images than titles; that number was not counted here. Both facts make per-game data cheaper to keep than on a platform that still grows:

- A checked fact about a ROM image stays true. It needs a new check only when this project's own runtime changes, and agents can rerun those checks.
- The work is bounded, and the most-played games can come first.

So per-game data is a complement to automatic preparation and not a rival to it. The three kinds differ in what curation adds and what it costs to keep:

| Kind | Automatic preparation gives | Curation adds | Cost to keep |
|---|---|---|---|
| Settings: timing, renderer | Safe defaults, and a sweep that finds a game's setting | The stored, checked result, so that no player repeats the sweep | Low. Data only, rechecked by a route |
| Code map | What analysis and observation find on the player's device | Entries that an agent or a person has validated: overlays, indirect targets, names | Medium. One map per ROM image; how much carries over between revisions is not measured. Publishing one needs the decision in [section 9](#9-decisions-for-the-owner). [Zelda64RecompSyms](https://github.com/Zelda64Recomp/Zelda64RecompSyms) publishes such files, generated from a decompilation |
| Patches | Nothing | Frame rate, widescreen and similar gains | Highest. Work per game and per revision |

Three rules keep the cost manageable:

- Curated data may improve a game. It is never needed to run one, which is the fallback rule above.
- Each entry records what checked it. An entry that fails its check is dropped, not worked around.
- Curate where a measurement shows a gain. Phase A reports each game's A1 and A2 measures twice: for the automatic map alone, and for the map after the manual facts that A4 counts. Both are scored after discovery ends, so the scoring route and the coverage script stay hidden from it. The difference, set against the cost per fact, says whether curated maps are worth shipping. It is reported and is not a gate.

This is an option to explore. Nothing else in this proposal waits for it.

## 5. Phase A — the factory test

It comes first because everything in [section 6](#6-if-the-test-passes) depends on its result. It needs no player change and no product code. It runs on the research branch's runtime.

**Two measurements were taken before the test,** on December 22: where emulation-thread CPU time goes under the coarse timing contract with compiled RSP code, and how that splits between graphics and audio work. They used the #1838 branch with timers added in a scratch copy, on seven authorized games (the five speed-test games and two more), over 2,700 fields of each attract sequence with no input, on one cloud host with software Vulkan. Each game ran with the timers on and off, and guest results were identical in every field. A reviewing agent recomputed both from the raw output. Per-game figures stay in private session evidence.

| Part of emulation-thread CPU time | Range | Median |
|---|---|---|
| CPU interpreter | 18–35% | 28% |
| Burst overhead and instructions that take the reference step | 4–10% | |
| RSP time in graphics tasks, compiled code and outside it | 16–53% | 27% |
| RSP time in audio tasks | 3–15% | 10% |
| Host drawing on the emulation thread: completing and publishing RDP output | 8–20% | |
| Other host work per field | 8–15% | |
| **Graphics path: graphics RSP time plus host drawing** | **32–62%** | **43%** |

The parts of one game sum to 102–112%, because the timers cost 9–19% of thread time and the correction for it is uneven. Without the correction the graphics path is 34–72%.

They decide three things:

- **The CPU switch is worth testing and is not the main speed lever.** If compiled CPU code cost nothing, the gain in emulation-thread CPU time on this host would be at most 1.23 to 1.53 times.
- **More of the thread goes to the graphics path than to the CPU interpreter,** in six of the seven games over the whole window, and slightly less in the seventh. That holds with and without the timer correction. So work on the graphics path goes ahead of the code generator comparison. That order was provisional until the split was measured on a hardware GPU with idle waits passed. That result is further down this list, and the owner confirmed the order after it. This ranks where time goes; it is not a saving. A display-list renderer replaces that time with its own display-list parsing, transforms, texture handling and draw submission, and it leaves display-list building in the CPU interpreter, scan-out and frame-buffer write-back.
- **There is a cheaper first target for some games.** In two of the seven, compiled RSP code returns to the core about 45,000 times per field, and 85–90% of those returns are reads of `DPC_CURRENT` in a short loop that waits for the RDP. A second loop shape holds most of a third game's returns. [#1856](https://github.com/boburning/pinch64/pull/1856) passes the idle laps of such waits at once on the research path. It looks for no loop shape: after the read, the core's own step runs the next words ahead, and the lap is idle if they return to the read with nothing changed. In all seven games, every field's guest time, picture hash, audio hash and state hash over 3,000 fields is the same as when every lap runs. Emulation-thread CPU time fell by 31–39% in one game, 20–32% in a second and between −1% and 12% in a third, over three rounds on a host that other work shared. A fourth game passes few laps, and three pass none; those four moved between −9% and +5% over two rounds, which is the noise of the comparison.

  The idle waits were part of the graphics path above, so its share is smaller in those games with the waits passed. The split was measured again with them passed, on a Steam Deck; the result is further down this list.

- **A hardware GPU gives the same picture in totals.** A separate session ran three of the games on a Steam Deck OLED at commit `92135ae7` of #1856, in two rounds with one process at a time. Times here are means of the two rounds. Its raw logs were not read here.
  - With idle waits passed, the research runtime took 11.7–15.1 ms of wall time per field. The ordinary machine took 26.8–33.1 ms, which is 2.1 to 2.7 times as much, and 2.5 to 3.4 times as much emulation-thread CPU time. A field lasts 16.7 ms.
  - With every lap run, the research runtime took 12.8–20.7 ms per field, over a field's time in two of the three games. The ordinary machine took 1.6 to 2.1 times as much wall time and 1.7 to 2.4 times as much thread time.
  - Passing idle waits took 37%, 33% and 9% off the thread, against cloud medians of 37%, 25% and 8%; the second is above its cloud range. Reports were byte-identical with laps passed and with every lap run.
  - With laps passed, the emulation thread used 66–71% of wall time and all other threads under 1 ms per field. For 3.7–4.4 ms per field the thread was not on a CPU; how much of that is a wait for the GPU was not measured.

  So on that device the emulation thread's CPU time is about two thirds of wall time and no other thread is busy. The rest is not attributed here. A later run on the same device split the thread's time, one more located its wait, and an experiment then tried to overlap it; they are the last three items of this list.

- **A Windows PC gives the same picture in totals.** A separate session ran all seven games on the owner's development PC, a Ryzen 7 5700X with a Radeon RX 9070 XT, with a patched native Windows build of commit `92135ae7`, in two rounds. Its raw logs were not read here.
  - With idle waits passed, the research runtime took 4.1–6.3 ms of wall time per field. The ordinary machine took 9.8–16.9 ms, which is 2.1 to 3.0 times as much, and 2.3 to 3.3 times as much emulation-thread CPU time.
  - Passing idle waits took 39%, 33% and 10% off the thread in the three games that pass many laps. The other four ran 0.7–1.9% slower with the check, with the same sign in both rounds. That is the check's cost where no wait passes.
  - Reports were byte-identical with laps passed and with every lap run, in all seven games.
  - The emulation thread used 79–93% of wall time, and was off a CPU for 0.7–1.3 ms per field.

- **The split on a hardware GPU: neither side leads in CPU time, and the graphics path leads in wall time.** The Steam Deck session ran six of the games at commit `e0b8724f`, which is the research branch with the wait change merged and the timers of [#1868](https://github.com/boburning/pinch64/pull/1868) added. Idle waits were passed. Each game had a warm-up and then two rounds of a timed and an untimed run over 2,699 fields, one process at a time, on the RADV driver with the power settings of the earlier run. Timed and untimed reports were byte-identical in every game and round. The shares are the output of that branch's `split.py`, as that session reported them; its raw logs were not read here. The two rounds agree within half a point on every share.

  | Part of emulation-thread CPU time | Range |
  |---|---|
  | CPU interpreter and compiled CPU code | 27–36% |
  | Other stepping on the CPU side | 4–14% |
  | RSP time in graphics tasks, compiled code and outside it | 17–30% |
  | RSP time in audio tasks | 5–11% |
  | Host drawing on the emulation thread: completing and publishing RDP output | 8–11% |
  | Loop bookkeeping | 8–13% |
  | Other host work per field and outside fields | 9–17% |
  | **Graphics path: graphics RSP time plus host drawing** | **29–40%** |

  The parts of one game sum to 105–108%, and the timers cost 9–11% of thread time, so a gap of a few points means nothing.

  - **CPU time.** The graphics path is 29–40% of the thread and the interpreter is 27–36%. With the other stepping on the CPU side, the interpreter's side is 37–42%. Neither leads. The graphics path is above the interpreter alone by 2 to 9 points in five of the six games and 7 points below it in the sixth.
  - **Wall time.** In the untimed runs the thread was on a CPU for 67–71% of wall time. In the timed runs it was off a CPU for 3.0–4.3 ms per field. The machine loop was off a CPU for about 1% of its own time. Drawing and publishing held 58–89% of the time off a CPU, and publishing alone 0.7–3.4 ms per field.
  - **Both together.** This is arithmetic done here on that session's figures: shares from the untimed runs, times the thread's time, plus the waits from the timed runs. It is approximate. With its waits, the graphics path is 36–50% of a field's wall time. The interpreter is 19–25%, or 26–30% with the other stepping.
  - One game took 17.5 ms of wall time per field, which is over a field's 16.7 ms. The other five took 11.1–15.3 ms.
  - What the thread waits for while it publishes was not measured in this run. The next bullet records it.

  So on that device the order of graphics work before CPU work holds in wall time. The wait in publishing is the largest part of the time off a CPU in five of the six games, and what it waits for was the first thing to measure; the next bullet records it. [D33](../DECISIONS.md#d33-delivery-boundaries) called the order provisional until this split. The owner confirmed the order on December 23 and agreed to that one measurement, on the throwaway timing branch. Confirming the order authorizes no graphics work.

- **What the thread waits for: the renderer finishing the drawing that was just submitted.** The Steam Deck session ran the same six games once more at commit `1aa513ce`, which adds timers inside the host's renderer calls to the build above. It ran one round of 3,000 fields a game on the same device, driver and power settings, and guest output was byte-identical with the timers on and off. The raw logs were not read here; the derived figures below were recomputed here from that session's per-game tables.
  - **One step holds the wait.** Before the host reads drawn output back into guest memory, it asks the renderer for access to that memory, and the renderer first finishes all submitted work. That step held 1.6–3.3 ms off a CPU per field. That is 87–92% of the wait in drawing and publishing, 51–79% of all the thread's time off a CPU in a field, and 13–20% of the timed runs' wall time. Where the host asks for the same access to send guest memory to the renderer, before any new commands, it held about 0.1 ms per field in all.
  - **The host submits and then waits at once.** A publication hands the renderer its commands and asks for access in the same call. The wait came to about 2–4 ms a call, at 0.6–1.1 calls a field; the call counts are rounded, so this is approximate. The machine holds its commands until publication by default, which is why the two fall together. So the thread is idle while the renderer finishes what it was given a moment before.
  - **The rest is small or elsewhere.** Submitting the commands held 0.15–0.29 ms off a CPU per field. Scan-out held 0.4–1.2 ms, after its own memory step and so in producing the picture. These headless runs read the picture back. The player hands an image to its window instead and waits for none of it there, so neither figure may carry over as it stands. The access wait and the scan-out wait together are about 90% of the thread's time off a CPU in a field.
  - **Not separated.** How much of the wait is the GPU drawing, and how much is submission, fence and worker-thread latency. GPU clock speed was not recorded. Whether the wait can overlap guest execution was not tried in this run; the experiment in the next bullet tries it.
  - This build's untimed thread time was 1–3% above the mean of the earlier build's two rounds, and its waits per field agree with both within 0.2 ms. Its shares of CPU time are not used: the added timers cost more than the correction removes.

  So the wait is the emulation thread waiting for the renderer to finish drawing it has just been given. How much of that is drawing, and how much is overhead around it, is not separated. If that work could proceed while the guest runs, part of the 13–20% of the timed runs' wall time could be recovered on that device. That was an inference from where the time is. The owner then authorized one research-only experiment on that wait, which [D33](../DECISIONS.md#d33-delivery-boundaries) bounds. The next bullet records it.

- **The experiment: handing commands over early recovers about half of the wait at one setting, and wall time falls by 5%.** The throwaway branch of draft pull request [#1879](https://github.com/boburning/pinch64/pull/1879), at commit `25383380`, adds a switch to the timing build. While the machine defers drawing output, it ends the request once a set number of commands is captured. The host hands them to the renderer and starts its work without waiting for it to finish, and the guest runs on. The machine's own rule still stops the guest before it could read what those commands write or change what they touch. The Steam Deck session ran the same six games with the switch off, at 64 commands, at 512 commands, and off again, each timed and untimed, one round of 3,000 fields. The scoring rule was fixed in the request before the run. The raw logs were not read here; every figure below was recomputed here from that session's per-game tables.
  - **Guest output did not change.** In each game the output of all eight runs was byte-identical. Short runs of the same six games under software Vulkan showed the same here.
  - **The rule.** The wait is the thread's time off a CPU in drawing, publishing and the early hand-offs, per field, in the timed run. The experiment is kept for a proposal if the six-game mean recovers at least a third of it at either setting and untimed wall time does not rise in the mean. Choosing the better of two settings is a known weakness of the rule.
  - **At 64 commands it passes.** It recovered 34–78% of the wait per game, 51% in the mean. Untimed wall time per field fell in five games, by 3–15%, and rose 0.4% in the sixth; the six-game mean fell 5.4%, from 13.68 ms to 12.94 ms. The thread's time off a CPU in a whole field fell 20–59%, 36% in the mean.
  - **At 512 commands it misses.** It recovered 23–42% per game and 33.0% in the mean. That is 0.3 points under the bar of one third and inside the noise below. Wall time fell 1–7%, 3.7% in the mean.
  - **Noise is small against that.** The two runs with the switch off differ by 0.5–4.5% of the wait and by under 0.5% of untimed wall time.
  - **It costs CPU time.** The emulation thread's untimed CPU time rose 2–9% at 64 commands, 5.7% in the mean, so the wall-time gain is about half of the recovered wait. Where that time goes was not split; the hand-offs' own CPU time was 0.3–0.7 ms a field in the timed runs. At 64 commands the hand-offs came to 6–15 a field, and about nine in ten or more needed no memory sync.
  - **Part of the wait moves.** At 64 commands the hand-offs themselves kept the thread off a CPU for up to 0.5 ms a field, and the rule counts that. It does not count scan-out, whose wait grew by about 0.1 ms in two games and doubled to 1.1 ms in a third. The whole-field figure above counts both.
  - One game still took 16.8 ms of wall time per field, down from 17.6 ms and still just over a field's 16.7 ms.

  By the rule fixed before the run, the experiment is worth a proposal at the lower setting. This is one round of attract sequences on one device, in headless runs of the research runtime, and the hook that gives the host its turn lives in that runtime's loop. Nothing here is adopted or merged. The owner has since parked the early hand-off; [section 7](#7-the-base-runtime) records that. Adopting anything needs its own decision.

A third, smaller measurement counted frames against the exact machine. **Slowdown removal is real but narrow in attract sequences.** The coarse contract drew up to 1.1% more frames in five games, and half the CPU cost brought that to 0.2–2.7%. Two of the seven are known to follow frame time. One drew 13% more frames under the coarse contract and 15% more at half the CPU cost; one stretch went from about 300 frames per 600 fields to about 590. The other drew 0.0% and 1.2% more. Heavy scenes in play were not measured.

Native builds are still tested, because they are the goal and because some hosts forbid runtime code generation.

**Games.** Three with a public decompilation to score against, and two without one. Choose the three keyed games from the [owner-supplied candidates](../EXECUTION_STRATEGY.md#validation-corpus), for different engines. Choose the two unkeyed games from the authorized library, and record privately which they are and that no public decompilation or symbol map was found for them. Draw the order of the five at random and record it before the first run. Use each answer key for scoring only: keep it out of discovery, out of Git and out of the kit, as the [existing scoring rule](../EXECUTION_STRATEGY.md#learning-from-misses) requires. Check each key's terms before use.

**Routes.** Each game has a scoring route, written and frozen before discovery starts and kept from the agents and tools that build the map. Discovery uses its own routes and machine play.

**Coverage scripts.** Each game also has a coverage script, frozen with its route and kept from discovery in the same way. The owner agreed to this on December 23, as [recorded on #1887](https://github.com/boburning/pinch64/issues/1887#issuecomment-8010158577). No route was frozen and discovery had not started when A1 changed.

- **Why.** A scoring route must give the same play on two machines whose timing differs. It therefore cannot hold a fight, or anything else that runs on its own clock. A draft of the first route showed this: it passed every check but the one that adds idle requests, where play on its own clock no longer met the fixed input. A route alone would show A1 less of a game's code than a player reaches.
- **What it is.** Fixed input with no waits, written on the exact machine to include the play that the route leaves out, with a list of the events that play reaches. The list, and how each event is recognised, are frozen with the script.
- **How it is used.** A1 runs it on the interpreted base runtime. Its play there may differ from its play on the exact machine, and the share counts what that run retires. The scoring agent reports which of the script's listed events the scored run reached; that is not gated. The script is never compared across machines. A2 and A3 do not use it. On December 25 the owner accepted the exact machine's records for A1; see [the owner's answers](#owners-answers-so-far).

**Scene routes.** A game may also have scene routes, frozen with its scoring route and kept from discovery in the same way. Only A3 uses them. On December 24 the owner agreed to a trial of one scene and to a draft that lets A3's span lie in a scene route, as [recorded on #1893](https://github.com/boburning/pinch64/issues/1893#issuecomment-8034364671). The owner accepted that draft on December 24, as [recorded on #1893](https://github.com/boburning/pinch64/issues/1893#issuecomment-8035112507). No route was frozen, discovery had not started and no kit had been scored when A3 changed.

- **Why.** A scoring route has to stay calm to give the same play on two machines, and a gain shows where a game is busiest. With all five routes written, no route and no coverage script had a second of play at or under 85% of its steady rate, by a count of flips to another frame buffer on the exact machine. Every slow second was a load or a menu, where a kit has nothing to remove.
- **What it is.** A route that each machine plays by itself from boot to a scene named before the run, with two marks that bound a span there. The marks are frozen with the route. The game's own demo, played with no input, is one source. A save and scripted input is another. A saved machine state is not used: a state written by one build is refused by another.
- **How it is used.** A3 counts frames between the two marks on the exact machine, on the base runtime and on the kit run, all built from one commit. The kit run still has to pass the game's scoring route with the same setting or patch, and the picture review confirms that its span shows the same scene. The result reports every scene route frozen for a game, and says for each span whether it lies in play on the scoring route, in a demo, or in play from a save. A1, A2 and A4 do not use scene routes.
- **The trial.** One of the five games plays a demo with no input in which the exact machine flips 178 times in a span of 442 fields, about 24 a guest second against a steady 30. The base runtime of [#1838](https://github.com/boburning/pinch64/pull/1838), merged locally with the same public commit `a7db53b0`, flips 179 times in 444 fields there. The frame counter measured both from a route with no input and two marks. Part of that span stands still, so its count of flips to a different picture was 68 and 70. A span for A3 therefore has to be one where the picture moves, and this span does not qualify. A second game's opening, which also plays with no input, meets A3's floors on length and motion: between two marks the exact machine flips 1,031 times in 3,120 fields, each time to a different scanout, about 19.8 a guest second against a steady 30 in play. Pictures taken every 120 requests through the span all differ. That does not rule out a short still that the game draws again with RDP noise dither, which the counter cannot tell from motion, so a finished scene route needs its pictures checked. That game sets VI gamma dither, which gives a still different noise at every scanout, so the count comes from a run recorded with `--no-vi-gamma-dither`. That run ended in the same guest state as one without the option, with the same ticks at every field. The base runtime, recorded the same way, flips 1,031 times in 3,110 fields there. A later clip of the first game's demo reel meets those floors too, and that game sets no gamma dither: the exact machine flips 175 times in 481 fields, each time to a different scanout, about 21.8 a guest second against a steady 30, and the base runtime 180 times in 481 fields. These trials after the first continue the work the owner asked to go on with on December 24.
- **The settings stand-in.** Both of those spans became draft scene routes. They were then run on the base runtime with its cost settings lowered, as a stand-in for a kit's slowdown removal: no kit, no score, and no audio or save check. Counts are frames between a route's two marks, recorded [on #1893](https://github.com/boburning/pinch64/issues/1893#issuecomment-8043746368) and [on #1838](https://github.com/boburning/pinch64/pull/1838#issuecomment-8043746053).
  - **Two states of the branch ran.** `a2475e3c` carries public `main` to `f89e9bca` and charges one tick an instruction, the setting's floor, with cache fills and the core's own instruction delays. `1abe2542`, a day older, charged 1.5 ticks an instruction, with instruction cache fills and none of those delays. Both charge 3 half ticks for an RSP word.
  - **The slowed clip**, the first game's later one. At `a2475e3c` it draws 169 frames in 469 fields at the defaults, where the exact machine draws 169 in 470. With the RSP cost at 1 half tick it draws 182, about 8% more: 23.2 a guest second, 23% under the steady 30. A3's first way, slowdown removed, asks for within 5%. That game's scoring route still completes there with its named actions within 8 requests of the exact run, in a window of 30. At `1abe2542` the clip drew 174 frames at the defaults, 176 with the CPU cost at one tick, 195 with the RSP cost lowered and 198 with both, 25.2 a guest second. On this clip the RSP cost moves the count and the CPU cost barely does.
  - **The opening**, the second game's. It draws 661 frames in every run: in 2,009 fields on the exact machine, 2,007 at `a2475e3c`, 1,999 at `1abe2542` and 1,983 there with both costs lowered. [#1906](https://github.com/boburning/pinch64/pull/1906) gave triangles and rectangles their drawing time. An exact build from before it plays the opening at the same rate. So that rate is very likely the game's own for the sequence; cartridge transfer time was not varied and the game's frame interval was not read. If it is, the sequence is not slowed down and cannot serve the first way.
  - **The marks.** Each route's two marks are armed from the start of the run, so only a picture places them. Every run matched both. At `a2475e3c` they came within 7 requests of the exact machine's, at no distance from their pictures. At `1abe2542` with the costs lowered they came up to 157 requests earlier, at a largest distance of 0.34 against a tolerance of 2.00.
- **The scoring routes at that head.** At `a2475e3c` all five scoring routes complete with their named actions within 30 requests of the exact run, the largest differences 0 to 5. Audio and save were not checked there, and no route is frozen. One route failed at first. It tapped a button from the first request, and the game opens a menu if a button is down when it first reads the pad. The base runtime reads one request earlier. A copy with the taps one request later failed the same way on the exact machine alone, the only ground on which a route may change. The route now waits for the first picture; its later actions are unchanged and its exact-machine checks were redone.

| Question | What an agent does | Frozen measure |
|---|---|---|
| A1. Can agents derive the code map without a decompilation? | Static analysis of the ROM, plus what the machine observed on discovery routes and machine play | Two shares per game, one on the scoring route's run and one on the coverage script's run, both on the interpreted base runtime: the share of that run's retired instructions that lie inside mapped functions. The route's run counts after its first action in play. The script's run counts from a request number frozen with the script. A function counts only if its range holds no other call target retired on that run. Against each key: reported function starts that are absent from it, and library names right, wrong and unknown |
| A2. Does the map make a working native build? | Generate code from the map and the ROM before the run. Run it with the game's own kernel on the base runtime, with the interpreter covering the rest | Replay of the scoring route's bus log, with a checkpoint at every field: RAM and registers against the interpreter. The share of retired instructions that ran inside a compiled mapped function. The final state of a live run of the scoring route |
| A3. Can a kit carry a gain that a player sees, checked on that game? | Find the highest slowdown-removal setting that passes the game's scoring route. Or raise the frame rate by a method from a written catalogue, with no decompilation. A [first catalogue](2026-12-24-frame-rate-methods.md) is drafted and untried | Distinct game-drawn frames per guest second, in guest time. A frame is a flip to a picture that differs from the one before. The span lies between two named actions chosen before the run, in play on the scoring route or in a scene route |
| A4. What does a game cost? | Record agent session hours, machine hours, CI minutes, and every manual fact and patch, per game. An agent session hour is an hour of wall time in which an agent session works on that game. Count work on shared tools separately. Keep a copy of the map from before the first manual fact. The scoring agent scores both maps after discovery. The gates use the final map | Median over the five, and the fifth against the first in the fixed order |

**Gate.** All of:

- A1: on each of the five games, the share on the scoring route and the share on the coverage script are each at least 95%. On the three keyed games at most 5% of reported function starts are absent from the key, and no library function has a wrong name. Recall of function starts against each key, and unknown names, are reported and not gated.
- A2: on at least three of the five games, every checkpoint matches, at least 95% of retired instructions ran inside a compiled mapped function, and the live native build ends the scoring route in the interpreted run's final state. Each of those games first passes its scoring route on the base runtime against the exact machine: named actions, audio and save. At least one of the three has no decompilation. The paired thread-CPU ratio of compiled against interpreted is reported and not gated.
- A3, by either way, with the scoring route's named actions, audio and save still passing under the same setting or patch, and no generated or interpolated frames. A span lies in play on the scoring route or in a scene route, which may be a demo that the game plays by itself. On the exact machine it lasts at least three guest seconds and at least nine in ten of its flips go to a different picture. On a scene route the picture review confirms that the kit run's span shows the same scene:
  - **Slowdown removed.** The steady rate is the most common count of frames per guest second on the exact machine in play on the scoring route. A scene with another target rate freezes its own steady interval, between two further marks outside the span, with the reason. In each of two games there is a span where the exact machine and the base runtime without the setting both draw at least 15% fewer frames than the steady rate, and the kit run draws within 5% of it. Named actions keep their order and may come earlier.
  - **Rate raised.** In one game the kit run draws at least 2.0 times the distinct frames per guest second of the run without the setting or patch, and a guest event named before the run recurs within 1% of its interval.
- A4: the median is at most 12 agent session hours per game, and the fifth game cost less than the first.

**What each outcome means.** Read from the top; the first row that matches decides.

| Outcome | Next step |
|---|---|
| A1 fails | The bet is wrong as stated. Take the [fallback](#8-if-the-test-fails) |
| A1 passes; fewer than three games pass their scoring route on the base runtime | The fault is timing, not compiling. Fix or tune the base runtime first; A2 is not scored |
| A1 passes; fewer than three games pass A2 | The map is good and compiling against the game's own kernel is not. Try the kernel switch once on the same five games: a pinned N64Recomp and [N64ModernRuntime](https://github.com/N64Recomp/N64ModernRuntime), with each patch recorded, scored by route. If at least three pass, one of them unkeyed, continue to A3 and A4 with that as the native build. If not, keep the map for enhancement and diagnosis and take the [fallback](#8-if-the-test-fails) |
| A1 passes; at least three games pass A2 but none is unkeyed | Not a pass: the result may depend on knowledge of the keyed games. Run A2 again on two new unkeyed games before deciding |
| A1 and A2 pass; A3 fails both ways | If A4 passes, the factory plan for execution only: kits carry no claimed gain until a method passes. If A4 also misses, the next row applies first |
| A1, A2 and A3 pass; A4 misses either limit | One more round on five new games after improving the guide. A second miss means a small, hand-picked catalogue |
| All four pass | The factory plan in [section 6](#6-if-the-test-passes) |
| Anything else | Not a pass. Take the [fallback](#8-if-the-test-fails) |

## 6. If the test passes

### Phase B — the factory at scale

Starts when phase A passes, and then continues for as long as the catalogue grows. The owner's [December 26 decision](../DECISIONS.md#december-26-committed-direction) starts none of it early. The second round ended on December 27: the catalogue [starts small and hand-picked and may grow](../DECISIONS.md#december-27-catalogue-scope), and that decision authorizes bringing up further games one at a time. A corpus-wide run waits for the evidence that decision names. The rest of phase B still needs its own decision.

- Write the agent bring-up guide and the symptom index from the five games. Each new failure adds one line to the index. A [first guide](2026-12-26-bring-up-guide.md) was written after the first round.
- Define the kit format and its signing. Development builds accept a test key that agents hold; the release key is an owner item.
- Do not store a tier in a kit. Record each result as an observation in the existing [compatibility inventory](../TESTING.md#compatibility-evidence-levels) and derive labels from it. The evidence determines the level under [validation operators](../TESTING.md#validation-operators), whether a person or an agent runs the route. Route completion alone does not establish Playable. Two route lengths are used below: a smoke route, and a long route of at least 10 minutes in play with an independent agent picture review.
- Use machine play for discovery and for extra routes, so that agent hours go to faults and not to route writing.
- Run bring-up across the corpus. Results from private ROMs stay private; a published kit holds only what the owner has cleared.
- Score a sample of [N64Recomp-X](https://github.com/TechProGabe/N64Recomp-X) builds by route. It reports 246 games building from a ROM alone, and nobody has scored those builds against a reference. The result is a baseline for the catalogue and is reported, not gated.

**Gate:** 20 games pass a smoke route against the oracle as native builds within A2's limits, and 10 of them pass a long route. A smoke route reaches play and three named actions, and is written by an agent that did not do the bring-up. Machine play may extend a route but does not replace its named actions. Each game's cost is reported, with the order and basis of choice and the game's route depth. On December 28, 2026 the owner removed the comparison of the last ten games' median cost with the first ten's from this gate ([December 28 direction](../DECISIONS.md#december-28-speed-direction-for-native-builds)).
**Working rules** (the project's policy, [December 28 direction](../DECISIONS.md#december-28-speed-direction-for-native-builds)): each game's bring-up cost is reported and has no limit in hours. Until December 30, 2026 a game that passed 12 agent session hours was stopped. If the cost log shows the same main cause in two or more games, improve the guide or the tools before starting another.

### Phase C — Build in the app

Starts when phase A passes, [section 7](#7-the-base-runtime)'s gate passes and the owner has decided the D23 and D30 row. It can run alongside phase B, because it needs only the kit format and one working game.

- Choose the code generator that runs on the player's machine, after the graphics switch's first result. Compare in paired agent runs: a C emitter with a bundled compiler, as N64Recomp-X ships; a Cranelift translator that reads the same map; and N64Recomp's in-memory generator, if it can host the game's own kernel. Measure build time, replay equality and emulation-thread CPU.
- Build pipeline: identify the ROM by hash, fetch or read its kit, generate code, warm renderer caches, write the built-game folder. Resumable, with a progress report and a shareable log.
- Player: library, Build and Rebuild, a queue, a per-game page that says which switches are on and what checked them, and plain play for everything else.

**Gate:** a fresh agent session that has not read the flow's code or documentation drives the player through the [Slint headless automation](../SLINT_MIGRATION.md#5-work-packages-and-execution-order) with an injected file picker, in a cloud session, from a clean profile to building and starting two authorized games. The session record shows both reaching their smoke-route actions. A rebuild after an interrupted build ends with the same manifest and prepared-code digests. The player and the Build flow also build and pass their tests on the hosted Windows runner. Native dialogs and GPU presentation are outside this gate.

### Phase D — gains and later switches

Starts when phase B's gate passes, and then continues. The graphics switch needs no code map, so it may start earlier, alongside phase A: the measurements in [section 5](#5-phase-a--the-factory-test) put more of the thread on the graphics path than on the CPU interpreter.

Keep one catalogue of methods, ordered by how little per-game knowledge each needs. Frame-rate methods have a [first draft](2026-12-24-frame-rate-methods.md). Each kit names the method it uses and carries its measurement.

1. **Slowdown removal.** A timing setting, checked per game. Other emulators offer it as a global overclock; none checks it on each game.
2. **Higher internal resolution.** 2× is wired in the renderer and is a development setting in the player. It has known limits above native scale, listed in [section 13](#13-not-verified).
3. **Existing community codes,** each turned from untrusted to checked by its route. Reuse depends on a licence decision in [section 9](#9-decisions-for-the-owner).
4. **Frame-rate and widescreen patches,** under [M6-25 / #499](https://github.com/boburning/pinch64/issues/499), and visual work under the [enhancement owners](../ENHANCEMENTS.md).
5. **The graphics switch.** Graphics tasks with a recognized microcode go to a display-list renderer such as [RT64](https://github.com/rt64/rt64); everything else keeps the exact renderer. It needs a new host boundary, because rendering is written directly against paraLLEl-RDP today.
6. **The kernel switch.** Replaced library services through a pinned N64Recomp and N64ModernRuntime, with each patch recorded.

**Gate, per method or switch:** it passes its measure on three games, one of which did not shape it. For the graphics switch the measure at 1× is the stated picture measure against the exact renderer inside its declared tolerance, with an independent agent review of at least 24 fields per game that finds no fault only the new renderer has.

### Phase E — ARM64, Android and macOS

Starts when phase C's gate passes.

- A replay log needs no devices and no renderer, so a build on another architecture can check its compiled code without a reference machine beside it.
- The Android shell runs only the first diagnostic program today, with no cartridge, renderer or audio. The research branch's RSP code is x86-only and its CPU code is built for x86-64-v2. All of that is new work here.
- Recompiled ports already ship on hosts without runtime code generation: one iOS port states that it needs no JIT, and Android ports have releases.

**Gate:** three public cartridges build as native builds and pass replay and their recorded results against the exact machine on the `ubuntu-24.04-arm` runner. Public cartridges are test programs with no play and no game kernel, and private logs cannot go to a public runner, so no commercial game is checked on ARM64 by this gate. The Android libraries and app cross-build, and the adapter's host tests pass with the player session. This is an ARM64 portability gate. Android and macOS stay "not run" until an emulator, a no-cost runner or a device executes them.

### An early release

Once two games pass a long route with a checked gain that no emulator offers for them, propose a preview. It would start feedback that does not depend on the owner's time. Releasing is the owner's decision and is not a gate.

## 7. The base runtime

Every game runs on it, with or without a kit, so it is no longer a side track. Phase A can run on the research branch. Anything that reaches a player needs this gate first. Since the owner's [December 26 decision](../DECISIONS.md#december-26-committed-direction) the runtime is also being landed in `main` as an opt-in headless mode; that does not replace the gate.

- **Coarse timing with compiled RSP code.** Productise contract C2 from the [speed-test plan](https://github.com/boburning/pinch64/issues/4#issuecomment-7939511874) through the Cranelift RSP compiler that `pinch64-native` already has. This arm has not passed by itself.
  **Gate:** paired runs in one cloud session over six games: the five speed-test games and one that no earlier tuning used. They are measured as the speed-test plan states: seven rounds, one process at a time, the geometric mean of per-round ratios with a 95% t interval, and its equal-work rule, without its Deck term. For each game, the ordinary runtime's emulation-thread CPU per field divided by the base runtime's is at least 1.5, with the lower end of the interval at least 1.3. After the runs are aligned at the first action in play, each later named action happens within 30 fields of the Exact run. Audio in play is within 1%, and a save made in play reloads in the exact machine.
  **Stop rule:** any miss fails the gate, and no game is excluded. After a change to the runtime, replace the sixth game with one that no tuning used, then rerun. If two or more games miss, attribute the time before more work. The optional Deck run in [owner confirmations](#owner-confirmations) replaces the speed plan's adoption proposal that starts with a Deck check.
- **Parked: early hand-off of drawing commands.** The experiment in [section 5](#5-phase-a--the-factory-test) recovered about half of the publishing wait at one setting on the owner's Steam Deck, in one round of headless attract sequences in the research runtime. In the six-game mean, wall time fell 5% there, for about 6% more emulation-thread CPU time. The owner agreed on December 23 to park it, as [recorded on #4](https://github.com/boburning/pinch64/issues/4#issuecomment-7990284919): no more work on it now, and nothing is adopted. It is a candidate to weigh when the base runtime is proposed for the player, where wall time on a hardware GPU counts. The gate above does not score it. The gate's speed measure is emulation-thread CPU time per field in a cloud session. The hand-off raised that time on the Deck, and its effect in a cloud session was not measured. Adopting it needs its own decision, as [D33](../DECISIONS.md#d33-delivery-boundaries) says.
- **CPU cost as a setting.** The contract fixed it at two ticks per instruction for every title when this was written. Since `f437ff7a` the branch charges one tick and the core's own instruction delays, still for every title. Make it a kit setting. It is one of the costs slowdown removal changes; on the one slowed clip measured in [section 5](#5-phase-a--the-factory-test), the RSP cost moved the frame count and the CPU cost barely did. The speed-test record already shows the need: one game fell short of audio in a level load at two ticks and not at one.
- **A timing record across the corpus.** Coarse timing is the one link that no exact check covers. Run each timing setting over the authorized library on scripted input and record which games change in task sequence, audio, saves or named actions. The result bounds the risk and seeds each kit's timing settings. It is mostly machine time, and it is reported, not gated.

**Order.** Work on this gate runs alongside phase A, not after it. The Steam Deck totals in [section 5](#5-phase-a--the-factory-test) put the research runtime, with idle waits passed, at 11.7–15.1 ms per field in three attract sequences, under a field's 16.7 ms, where the ordinary machine took 1.6 to 2.0 times a field. A later run of six attract sequences there took 11.1–15.3 ms in five and 17.5 ms in the sixth. So this gate is the nearest gain a player would see. That is a reason for the order, not evidence that the gate passes: the first run was three games without play, and the gate is six games in play, measured in the cloud.

Whether the base runtime may be a default, or the beta's mode, stays the owner's decision. D23's one guest-fidelity contract does not allow it today. The gate passed on December 28, and the owner then decided: [D34](../DECISIONS.md#d34-delivery-boundaries).

## 8. If the test fails

The project still has a coherent product: the base runtime above, with a Build step that prepares RSP code and renderer caches, and kits that hold checked timing and renderer settings. That is a good emulator with a verified reference and per-game settings nobody else checks. It should be described as that, and not as native builds.

The code map keeps its value either way, for diagnosis and for enhancement patches.

## 9. Decisions for the owner

These are decisions, not gates: each is a yes or no on an issue, and none needs owner hardware or play. Phase A is headless research and can start once the owner accepts the first two rows. Anything that reaches a player build waits for its own row, because D30 claims no production runtime adoption and [reconsidering a choice](../DECISIONS.md#reconsidering-a-choice) asks for owner approval after the experiment.

| Decision | Recommendation |
|---|---|
| E20 checkpoints on #3 and #4 | Close them as superseded, not as passed. Replace them with phase A |
| A per-game factory | Authorize it. The [capability levels](../EXECUTION_STRATEGY.md#capability-levels) say no per-game port factory is authorized today |
| New goal statement | Adopt [section 1](#1-outcome) if phase A passes; record as a new decision |
| [D29](../DECISIONS.md#d29-delivery-boundaries): shipped facts | D29 already allows shipped and learned facts to assist. Confirm that kit settings are such facts |
| Kits and the publication rule | Decide whether a kit may publish a code map derived from a commercial ROM, and guarded patches and routes. The current publication list names none of them. Until then such maps stay in private sessions and a published kit holds identity and settings. If the answer is no, the Build step derives the map on the player's device with the same analyser, as N64Recomp-X does |
| D23 and D30: coarse timing in the player | Allow the base runtime as a named, opt-in mode after its gate. Decide separately whether the beta may ship it. Every native build runs under it |
| The base runtime's work | [Section 7](#7-the-base-runtime) replaces the speed-test plan's next step, an adoption proposal that starts with a Deck check. Accept that change, and that the Deck run is a confirmation and not a gate. An agent session on the owner's Deck has since run the totals in [section 5](#5-phase-a--the-factory-test) |
| D07 and D09: a second renderer | Decide after the graphics switch passes its gate |
| Adopted recompilation stack | Decide on N64Recomp and N64ModernRuntime as [dependencies](../DEPENDENCIES.md#planned-adoption) only if the kernel switch passes its gate, or if phase A falls back to it |
| D28 and [D32](../DECISIONS.md#d32-delivery-boundaries): enhancements and native 1× | Keep both for Exact. Decide on built games after phase D's first method passes |
| Community codes | Project64's enhancement files are GPLv2 and this project is GPL-3.0-or-later. Decide whether and how they may be reused before any is shipped |
| Review of kit-only changes | Decide whether a change that adds only a kit, and passes its checks, may take a lighter route than the [independent review](../DEVELOPMENT.md#independent-review) every substantive change needs today |
| [#10](https://github.com/boburning/pinch64/issues/10): compiled CPU units in the ordinary machine | Stop further recognizers and units there. Keep the measured results |
| Removing the native CPU path | A separate decision from the row above. The [reuse audit](2026-12-22-reuse-audit.md#5-remove-if-the-owner-decides-so) recommends it and lists what it touches. It reverses the record that the path and its regression coverage remain |

### Owner's answers so far

The owner gave these answers in the planning session on 2026-12-22 and 2026-12-23 and in the scoring session on 2026-12-24, 2026-12-25 and 2026-12-26. They take effect when they are recorded on the issues, which the owner asked for once this proposal merges. Merging this file alone changes no decision. [D33](../DECISIONS.md#d33-delivery-boundaries) records those through December 24, and the December 26 decision on direction, in the decision register. Rows not listed here are still open.

| Decision | Answer |
|---|---|
| A per-game factory | Authorized as headless research. Phase A may start once that is recorded |
| E20 checkpoints on #3 and #4 | Close as superseded, not as passed |
| [#10](https://github.com/boburning/pinch64/issues/10): compiled CPU units in the ordinary machine | Stop further recognizers and units. Keep the measured results |
| Kits and the publication rule | No published code maps for now. Maps stay in private sessions and the Build step derives them on the player's device. Revisit if that proves too slow, or if phase A shows that [curated entries](#curated-data-and-a-finite-catalogue) improve builds enough to be worth shipping. Guarded patches and routes are not answered yet |
| D23 and D30: coarse timing in the player | Intended: allowed only as a named, opt-in mode after its gate. Approval is recorded after the gate's result, as [reconsidering a choice](../DECISIONS.md#reconsidering-a-choice) requires. Whether the beta ships it stays open. Exact stays the default. Decided on December 28: [D34](../DECISIONS.md#d34-delivery-boundaries) |
| Removing the native CPU path | Not yet. Freeze it, and decide after the code generator comparison. On 2026-12-28 the owner decided to remove it without waiting, as [D33](../DECISIONS.md#d33-delivery-boundaries) records |
| The wait-loop change in [#1856](https://github.com/boburning/pinch64/pull/1856) | Accept into the research branch after a review of its final head. Done: a third reviewer read the review fixes, the one sentence it required was changed, and the change was merged as `e97f7495` |
| Paired base-runtime against ordinary run on a real GPU | Wanted before the order of graphics work and CPU work is treated as settled. It is not a gate: the order in [section 5](#5-phase-a--the-factory-test) stands as provisional until then. An agent session on the owner's Steam Deck runs it, so it needs no action by the owner. That session has given totals and the split inside the emulation thread, both in section 5. In wall time the order holds on that device. Confirmed by the owner on December 23: graphics work stays ahead of CPU work, and one more measurement, of what the publishing wait is, was agreed. That session has since reported it, also in section 5. The owner then authorized one research-only experiment on that wait, as D33 bounds it. That session ran it, and section 5 records the result: by the rule fixed before the run it is worth a proposal at one of two settings. The owner then parked it, as [section 7](#7-the-base-runtime) records. Nothing is adopted, and this authorizes no other graphics work |
| Coverage scripts in phase A | December 23: each game also has a coverage script, and A1 applies on it as well as on the route. [Recorded on #1887](https://github.com/boburning/pinch64/issues/1887#issuecomment-8010158577) |
| Scene routes for A3 | December 24: the owner agreed to a trial of one scene and to a draft that lets A3's span lie in a scene route. A span may still lie in play on the scoring route, and the kit has to pass the scoring route either way. [Recorded on #1893](https://github.com/boburning/pinch64/issues/1893#issuecomment-8034364671). The owner accepted that draft on December 24, as [recorded on #1893](https://github.com/boburning/pinch64/issues/1893#issuecomment-8035112507). After the settings stand-in in [section 5](#5-phase-a--the-factory-test) the owner agreed the same day to leave A3's gate as written, and to further runs of a finished route on the base runtime at any setting, on condition that no route changes in response unless a check on the exact machine alone shows it weak. [Recorded on #1893](https://github.com/boburning/pinch64/issues/1893#issuecomment-8041695965). |
| Order of the base runtime's gate | Work on it alongside phase A, not after. See [section 7](#7-the-base-runtime) |
| The base runtime's work | Accepted: [section 7](#7-the-base-runtime) replaces the speed-test plan's next step, and a run on the owner's devices is a confirmation and not a gate |
| Community codes | Lean: re-derive effects, do not copy Project64's files. Decide before any is shipped |
| How A1's share is read | Accepted on December 25, as [recorded on #1891](https://github.com/boburning/pinch64/issues/1891#issuecomment-8052574491): an instruction counts only where the map's image holds its word, apart from the fields a relocation of the right kind covers; instructions skipped while idle count in neither part; a function is excluded when a retired call went inside it after its first instruction. Later on December 25 the owner accepted that the exclusion needs the instruction that retired at the call's target to be the function's code, as [recorded on #1891](https://github.com/boburning/pinch64/issues/1891#issuecomment-8070765562). [The reader](../../tools/bench/README.md#measure-the-share-of-a-run-inside-a-code-map) states the limits |
| How A1's key check is read | Accepted on December 25, as [recorded on #1891](https://github.com/boburning/pinch64/issues/1891#issuecomment-8066820295): a reported start is compared by place and not by address alone; every start a map lists counts toward the gated figure, swept starts included; the figure for each kind of start is reported and not gated. A1's gate stays as written. [The check](../../tools/bench/README.md#check-a-code-map-against-a-decompilation-key) states the limits |
| How A1's key check reads code loaded at run time | Accepted on December 25, as [recorded on #1891](https://github.com/boburning/pinch64/issues/1891#issuecomment-8072375844): a start that no fixed-address key function matches is compared with the key's modules, allowing a difference only in the field a module's own relocation table rewrites. It is found only when the image holds every function of that module at one base. One place in the image counts once: a further start that fits there is neither found nor absent. |
| Which machine A1's records come from | Accepted on December 25, as [recorded on #1891](https://github.com/boburning/pinch64/issues/1891#issuecomment-8072667937): the exact machine's records for the five games stand as A1's result. The gate's text names the interpreted base runtime, which does not feed the retire record. The exact machine is the reference for what a game executes, and A2 measures the share inside compiled mapped functions on the base runtime, on the scoring route. |
| Derived images for A1 | Accepted on December 25, in the same record: a map may point into an image made of the cartridge and memory snapshots, when the image is rebuilt from the cartridge alone by a published recipe with public tools and the scorer rebuilds it and matches every digest before scoring. The cost of making it is reported under A4 |
| Keys without a licence | Accepted on December 25, in the same record: a key may come from a decompilation that publishes no licence, as addresses and first instruction words only, kept private. No source and no names from it go into a repository or a kit |
| Early actions under slowdown removal | Accepted on December 26, as [recorded on #1893](https://github.com/boburning/pinch64/issues/1893#issuecomment-8094314631): under a slowdown-removal setting a scoring route passes when every named action matches in order and none comes later than the window, however much earlier some come. That is A3's own rule; `cargo xtask bench route compare --earlier` applies it |
| A steady interval added after a span was measured | Accepted on December 26 for one game of the first round, as [recorded on #1893](https://github.com/boburning/pinch64/issues/1893#issuecomment-8092889399): its scoring route could not show the rate it plays at, so two marks were added in the same clip, chosen from the exact machine's run alone. From the second round on, a steady rate or interval is measured before any kit run, as [recorded on #1891](https://github.com/boburning/pinch64/issues/1891#issuecomment-8093162808) |
| A4's fifth-against-first clause in the first round | Decided on December 26, as [recorded on #1891](https://github.com/boburning/pinch64/issues/1891#issuecomment-8093162808): treated as missed. It held or failed with what was counted, and the five games were not worked in order. A1, A2, A3 and A4's median stand. A second round on five new games follows, worked in the drawn order one at a time, with a game's cost defined beforehand as every agent session hour spent bringing it up in any role; answer keys and the scoring runs are logged apart beside it, as [clarified on #1891](https://github.com/boburning/pinch64/issues/1891#issuecomment-8094314789) |
| Review of kit-only changes | Full review for now. Revisit when several kits exist; the number is not set |
| Native builds on the roadmap | Decided on 2026-12-26, before A4's second round ended: native builds are the committed direction. Landing the research runtime in `main` as an opt-in headless mode and attributing a native build's time start now. The second round continues and decides catalogue scope; work that assumes the whole catalogue waits for it. [D33](../DECISIONS.md#december-26-committed-direction), [recorded on #4](https://github.com/boburning/pinch64/issues/4#issuecomment-8105372913) |
| A4's second round and catalogue scope | Decided on 2026-12-27, after the [second round's result](https://github.com/boburning/pinch64/issues/1891#issuecomment-8123701359), as [recorded on #4](https://github.com/boburning/pinch64/issues/4#issuecomment-8124730762): A4's fifth-against-first clause missed again and phase A has not passed. The outcome row's small, hand-picked catalogue is read by the owner as the starting scope, which may grow one game at a time with cost logged. Cost is judged by phase B's measure, the last ten games against the first ten. Whole-catalogue work waits for deeper routes and a real speed gain. The third keyed game's key clause stays partly scored, not passed. [D33](../DECISIONS.md#december-27-catalogue-scope) The next row replaces this measure. |
| Phase B's cost condition | Decided on 2026-12-28, as [recorded on #4](https://github.com/boburning/pinch64/issues/4#issuecomment-8166048833): bring-up cost for catalogue games is reported and is not a gate. The comparison of the last ten games with the first ten, and the stop rule that depended on it, are removed, because the ratio mixes the choice of games with any change in the work. The stop rules now in [phase B](#phase-b--the-factory-at-scale) are the project's working policy and not part of this answer ([December 28 direction](../DECISIONS.md#december-28-speed-direction-for-native-builds)) |

The new goal statement, a second renderer, the adopted recompilation stack and enhancements for built games wait for their evidence, as the decisions table says.

### Owner confirmations

Optional. These checks can add observations missing from the scored headless
routes. A capable person or agent may collect them with access to the required
host and endpoints under [validation operators](../TESTING.md#validation-operators).
None is a gate.

| Confirmation | What it adds |
|---|---|
| Playing a built game | Visible control response, input-to-output latency at the measured endpoints, and sound from the actual output device. Record subjective preferences separately from measured playability. |
| A gain in motion | Whether slowdown removal or an enhancement looks right |
| Paired base-runtime against ordinary run on the Steam Deck and the owner's PC | Real frame rate and pacing on a real GPU. Agent sessions have run totals on the Deck and the PC, and the time split on the Deck, in [section 5](#5-phase-a--the-factory-test). Play is open |
| A run on an Android phone or a Mac | Device evidence for that host |

## 10. What stops and what continues

The [reuse audit](2026-12-22-reuse-audit.md) sorts the whole repository into reuse, extend, freeze and remove for this direction.

- **Stop, if the owner agrees to the #10 row:** new compiled CPU blocks and loop regions inside the ordinary machine. The beta's speed stays with #10 until the owner decides whether the base runtime may serve it.
- **Continue:** the Slint player, saves, input, audio, conformance, and beta work at 1×.
- **Keep as is:** the exact machine and its tests. It is the reference for every gate above.

## 11. Risks

| Risk | Sign | Response |
|---|---|---|
| Compiled CPU code is not visible to a player | Measured: the interpreter takes 18–35% of thread CPU time, so the most it can give is 1.23 to 1.53 times | Native builds stay for hosts without runtime code generation and as the base for later switches; the graphics switch moves ahead |
| Whole functions cannot run with the game's own kernel | A2 fails on interrupts or resumed threads | The A2 fallback row: the kernel switch, once |
| A game does not tolerate coarse timing | Its route fails on the base runtime | Per-kit timing settings; the timing record; Exact for that game |
| Slowdown removal changes little | Measured in attract sequences: large in one of two games whose logic follows frame time, 3% or less in the other six. On December 24 no scoring route or coverage script had a slow second in play. Of three spans tried in sequences two games play by themselves, two meet A3's floors on the exact machine and one does not. The base runtime was as slow as the exact machine on all three. One of the two very likely plays at a rate the game sets, not slowed down. On the other, the base runtime with its RSP cost at a third reaches 23% under the steady rate, against the 5% the first way asks; its CPU cost is already at the setting's floor. So on those settings and with no kit, the first way has one game of the two it needs, and that one short | A3's second way; then kits claim no gain |
| Cost per game stays high | The reported cost log and the phase B working rules | Better guide and tools, machine play, then a smaller catalogue |
| Agent-only gates pass and nobody wants the result | No interest after a preview | The early release and community notes; the owner confirmations |
| Limited observations miss a player-facing fault | A fault that picture checks miss reaches players | Every switch is opt-in and says what checked it |
| Answer keys, scoring routes, coverage scripts or scene routes leak into discovery | A1 scores that do not transfer to the unkeyed games | The A2 requirement for an unkeyed game; keys, scoring routes, coverage scripts and scene routes held by the scoring agent only |

## 12. First issues to open

1. Record the two decisions that phase A needs.
2. Pass idle `DPC_CURRENT` waits on the base runtime. [#1856](https://github.com/boburning/pinch64/pull/1856) added this to the research branch with tests and the measurements in [section 5](#5-phase-a--the-factory-test). A Steam Deck run has given totals and the time split on a hardware GPU. Repeat the split in play when a host allows.
3. Make CPU cost a setting and sweep it in heavy scenes in play; the attract-sequence sweep is done.
4. Choose and freeze the five games, their scoring routes, their coverage scripts, any scene routes and the measures.
5. Bus log and checkpointed replay under the coarse contract, with a running instruction counter and a bus-read hook.
6. Code map in N64Recomp's symbol format: move the #1771 builder and recogniser onto the bus log and main's code record.
7. Scoring tools: the share on the scoring route and on the coverage script, and the check against a decompilation key, with keys, scoring routes, coverage scripts and scene routes kept out of discovery.
8. Whole functions compiled ahead of time with the game's own kernel, on one game.
9. Oracle harness: a route format with named actions, comparison with a tolerance, distinct-frame counting and emulation-thread CPU time.
10. Machine play from snapshots.
11. Phase A result, recomputed by an independent agent.
12. Base runtime: compiled RSP code through Cranelift, the six-game paired run, and the timing record. This item does not wait for items 4 to 11.

## 13. Not verified

- Apart from the measurement in section 5, nothing in this proposal was built or run.
- **Whole functions compiled ahead of time with the game's own kernel are untested.** The research branch compiles short regions at run time from live RAM, on x86-64 only, ending at every call. A2 tests the new design.
- **Slowdown removal was measured in attract sequences only,** by counting flips to another frame buffer, in one run per game at two ticks and at one. Windows were not aligned in guest time, and pictures were not compared. Heavy scenes in play are unmeasured. The contract's CPU cost was a constant then; the sweep changed it in a scratch copy. The branch has had settings for it and for the RSP cost since. The core charged no time per triangle then, so only CPU-bound slowdown remained to remove; since [#1906](https://github.com/boburning/pinch64/pull/1906) it gives triangles and rectangles their drawing time, and the measurement was not repeated.
- **The rate rises above the original target only where game logic follows frame time.** That was confirmed for two games from outside sources: GoldenEye 007, for which Project64 ships an overclock as a default enhancement, and Perfect Dark, whose decompilation scales its update by frame time. Most games have a fixed step.
- The time shares in section 5 are of emulation-thread CPU only, on one cloud host with a software rasterizer, in attract sequences. They are not wall time: wall time was 2.7 to 4.5 times the thread's CPU time, and the host-drawing shares may not transfer to a hardware GPU. Each figure is one run per game; two runs with the timers off differed by up to 7%. The timer correction is uneven, which is why both corrected and uncorrected graphics-path figures are given. The ranking of graphics path over interpreter holds over the whole window and not in every part of it. The timers were read by the reviewing agent and are not in Git.
- The wait change in section 5 was compared in attract sequences only: seven games on one cloud host with a software rasterizer, and three on a Steam Deck in a separate session whose raw logs were not read here. Four of the seven games exercise it. It was not run in play or with other microcode. The cloud timing rounds shared the host with other work, so their ranges are wide. The research crate's tests, which cover it, are not part of CI.
- The first Steam Deck figures in section 5 are totals for three games in attract sequences, with the device's default power settings and its clock speed not recorded. One of the three is a different revision from the cloud run's.
- The hardware-GPU split in section 5 is six games in attract sequences on one Steam Deck, from a separate session whose raw logs were not read here. Its wall-time shares combine shares from untimed runs with waits from timed runs. The phase figures there are one round on the same device, also from that session's report: they locate the wait in one step and do not say how much of it is GPU drawing time. The experiment's figures are one round too, with the configurations run in a fixed order and not interleaved, and a rule that scores the better of two settings. The PC totals are from another separate session with a patched build, and its raw logs were not read here either.
- The replay design was reviewed against the core and not built. Its log must also carry Count, Random and Cause reads, and floating-point Inexact must be masked.
- 2× rendering has limits above native scale that are separate from D32: host Block and Tile uploads are off, interlaced fields keep native height, and scaled samples are lost on restore.
- The thresholds in section 5 are proposals. No project result yet shows what share of play a map covers on a route or script it never saw.
- Scene routes were tried on two games, each in a sequence the game plays by itself, with no kit. One span does not meet A3's own floor: 68 of its 178 flips went to a different picture. A later span in the same game does, and so does the other game's, which very likely plays at a rate the game sets. The other three games showed no slow stretch in 22,000 requests with no input. A second slowed span would have to come from play, or from a sequence not yet looked at. Both demos still reached both of their marks with the base runtime's CPU and RSP costs lowered; its other settings and any larger change are untested. The trial routes took their marks from pictures 20 to 120 requests apart, one mark matched at the edge of its tolerance, and none is a route for a freeze. The count of slow seconds used flips to another frame buffer and ignored picture digests. The frame counter refused the games that set VI gamma dither, the one whose opening meets the floors among them. It now counts them from a run recorded without the noise. One game is interlaced and stays refused.
- A coverage script is written on the exact machine and scored on the base runtime. Nothing gates that its play there still reaches what it was written for; the reported events show it.
- N64Recomp, N64ModernRuntime, RT64 and N64Recomp-X were not built or run. Their capabilities are from their own documentation and source, read on December 22, and from the [ecosystem survey](../ECOSYSTEM.md#recompilation-and-native-ports). The first research branch needed patched copies of the recompiler and runtime.
- RT64's README says emulator support is "not available in this repository yet" and that widescreen and frame interpolation have "limited game support". Whether it draws on software Vulkan is unknown. That a display-list renderer saves most of the graphics work is from general knowledge of such renderers, not from a measurement.
- Community code counts are from a reading of Project64's files on December 22: about 28 titles with frame-rate or lag fixes and about 39 with widescreen.
- The project has no measured cost for bringing a game to a checked state. Phase A's fourth question measures it.
- The base runtime's speed-test result comes from one cloud host and one route per game, and from the arm that includes native CPU code.
