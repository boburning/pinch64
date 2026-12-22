# Native builds proposal — December 22, 2026

**Proposal for the owner. Nothing here is accepted.** This record changes no
[decision](../DECISIONS.md), contract or issue scope. The
[implementation plan](../IMPLEMENTATION_PLAN.md), the linked subsystem guides,
[#3](https://github.com/boburning/pinch64/issues/3),
[#4](https://github.com/boburning/pinch64/issues/4) and
[Project #3](https://github.com/users/boburning/projects/3) keep ownership of
accepted work until the owner records the decisions in
[section 9](#9-decisions-for-the-owner). It was written against
[`668570e0`](https://github.com/boburning/pinch64/tree/668570e0) after the owner
stated the end goal: something like
[Peanuts Native](https://github.com/igawa6/peanuts-native), for N64 games and
not limited to Android.

## 1. Outcome

A player picks an N64 ROM they own and presses **Build**. Where the project has a kit for that game, the app prepares it once and from then on starts it as a prepared, enhanced game. Every other game plays in the same app through the emulator. The catalogue of kits keeps growing.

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

- A faster emulator, a high-resolution renderer and a Build button do not by themselves give a player more than existing N64 emulators do. N64 emulation is not slow, so the Peanuts form does not carry its value over. What an emulator cannot give is a game that is known: checked against a reference, with enhancements that need knowledge of that game.
- The recompilation projects get that knowledge from human decompilation, one game at a time. The [ecosystem survey](../ECOSYSTEM.md#recompilation-and-native-ports) lists a handful of shipped ports.
- Peanuts scales the same kind of work with profiles and agents. Its release lists 197 games, each with a project-shipped profile. It publishes an agent bring-up guide, a symptom index and a catalogue of frame-rate methods, and its contributing guide has a section on AI agents.
- Pinch64 has three assets together that no other project has: an exact, instrumented machine; agents that design, implement and check; and a large private corpus.
- The tools to consume the knowledge exist. [N64Recomp](https://github.com/N64Recomp/N64Recomp) takes a ROM and a symbol file, without an ELF. [N64Recomp-X](https://github.com/TechProGabe/N64Recomp-X) reports a ROM-only analyser that names 56–75 library functions per game with none wrong against five decompilations.

Two earlier results set the limits of the bet:

- The first prepared-runtime candidate replaced the system library and had to recognize it in every game, with no per-game facts allowed. It [failed its transfer](../EXECUTION_STRATEGY.md#hybrid-with-the-games-own-kernel) on a wrong boot entry address, and an unscored follow-up then stopped at library code it did not recognize. The factory removes the rule: an agent may bring each game up, and the kit records every fact used.
- The [hybrid](../EXECUTION_STRATEGY.md#hybrid-with-the-games-own-kernel) keeps the game's own kernel and recognizes nothing. It passed a transfer and a narrow [speed test](https://github.com/boburning/pinch64/issues/4#issuecomment-7956803824), in which native CPU code added nothing reliable. So a build never has to recognize the library to run, and CPU translation has to earn its place.

The bet can fail. [Section 5](#5-phase-a--the-factory-test) tests it first and cheaply, and [section 8](#8-if-the-test-fails) says what remains.

## 3. How gates work

Agents design, implement and check this work. So every gate and stop rule below is a scripted check with these properties:

- An agent can run it on a host that agents can reach today: a cloud x86-64 Linux session with software Vulkan, the hosted `ubuntu-24.04-arm` runner or the hosted Windows runner. It needs no owner hardware and no person.
- A check on a hosted public runner uses public cartridges only. A check that needs an authorized private game runs in an agent's cloud session under the [private-input rules](../../tools/bench/README.md#private-test-inputs).
- It is declared and frozen before the scored run, and a fresh reviewing agent can recompute the result from the raw output.
- Speed is a paired ratio on one host, not a frame rate. A gate makes no hardware-specific performance claim; the [host scope](../TESTING.md#current-host-verification-scope) keeps those for the owner's PC.
- Pictures are compared by a stated measure and then by an independent agent review, as the speed test did.

Checks that need the owner or a device the owner holds are listed in [owner confirmations](#owner-confirmations). They add evidence when they happen. They block nothing.

This proposal sets no dates. Work is ordered by what depends on what: each phase starts when the gate it depends on has passed, and independent work runs alongside.

## 4. Architecture

| Part | What it does | Starts from |
|---|---|---|
| Exact machine | Reference and oracle. It also observes: its opt-in code record holds fetched code lines and each word's ROM origin. Calls, indirect targets and device access by calling PC are new work | `pinch64-core`. The opt-in code record exists ([`Machine::enable_code_record`](../ARCHITECTURE.md#ownership)) |
| Factory | Per game: survey, code map, bring-up, routes, enhancement methods, kit. Run by agents from a written guide and a symptom index | New. Uses `tools/bench`, the headless runner and the [knowledge-flow rules](../EXECUTION_STRATEGY.md#recommended-composition-and-knowledge-flow) |
| Code map | Functions, loaded segments and overlays, indirect targets, library names where known. Each entry says whether it is observed, inferred or validated | First versions exist on the [#1771](https://github.com/boburning/pinch64/pull/1771) branch: a symbol-file builder, run on one game and one route, and a library recogniser whose only transfer result is 40 of 115 functions. Written in N64Recomp's symbol format, so that existing tools read it. A map made from a commercial ROM stays in private sessions unless the owner allows publishing it; the analyser that makes it is ordinary code and ships |
| Kit | Project-shipped, signed, data only: identity, renderer and timing settings, enhancement options. It carries the code map only if the owner allows that in [section 9](#9-decisions-for-the-owner) | New |
| Native path | Translated game code with a runtime and a display-list renderer | Adopt first: N64Recomp, [N64ModernRuntime](https://github.com/N64Recomp/N64ModernRuntime) and [RT64](https://github.com/rt64/rt64), pinned, and patched only where needed with each patch recorded. The first research branch needed such patches. The hybrid runtime is the second candidate. A second renderer needs a new host boundary, because rendering is written directly against paraLLEl-RDP today |
| Fallback path | Every game without a kit, and every game whose native build fails | The player and the ordinary machine. The fast runtime improves it on a [parallel track](#7-parallel-track--the-fallback-player) |
| Oracle harness | Plays a scripted route on the exact machine and on the built game, then compares named actions, audio, saves and pictures | `tools/bench` and the headless runner have controller scripts, movies, digests and paired medians. Named actions, comparison with a tolerance, a picture distance and emulation-thread CPU time are new work |
| Player | Library with labels from the compatibility inventory, Build queue, per-game page | `pinch64-player`, `pinch64-slint` |

Three rules hold the design together:

- **Knowledge is the product; mechanisms are replaceable.** A kit must not depend on which translator or runtime reads it.
- **Every layer falls back to the one below it.** A game with no kit, or a failed build, plays through the emulator.
- **A kit never contains game code or data.** Prepared code, caches and learned facts are made on the player's device and stay there. Shipping patches or routes needs an owner decision first, because the current [publication rule](../TESTING.md#compatibility-evidence-levels) does not cover them.

## 5. Phase A — the factory test

It comes first because everything in [section 6](#6-if-the-test-passes) depends on its result. It needs no player change and no new product code. It answers four questions on five games.

**Games.** Three with a public decompilation to score against, and two without one. Choose the three keyed games from the [owner-supplied candidates](../EXECUTION_STRATEGY.md#validation-corpus), for different engines. Choose the two unkeyed games from the authorized library, and record that no public decompilation or symbol map was found for them. Fix the order of the five before the first run. Use each answer key for scoring only: keep it out of discovery, out of Git and out of the kit, as the [existing scoring rule](../EXECUTION_STRATEGY.md#learning-from-misses) requires. Check each key's terms before use.

| Question | What an agent does | Frozen measure |
|---|---|---|
| A1. Can agents derive the code map without a decompilation? | Static analysis of the ROM, plus what the exact machine observed on a scripted route | Against each key, in the segments the frozen route loads: precision and recall of function start addresses, and library names right, wrong and unknown |
| A2. Does the map make a working native build? | Give the map to a pinned N64Recomp, recording any patch it needs. Run its output on N64ModernRuntime with RT64. Where that does not boot, give the same functions to the hybrid runtime as its regions | The route's named actions, audio and save, compared with the exact machine |
| A3. Can an agent add an enhancement from the map alone? | In one game, raise the frame rate by a method from a written catalogue, with no decompilation | On the frozen route, in guest time, against the unpatched run on the same runtime: distinct game-drawn frames per guest second, and the interval of a guest event named before the run |
| A4. What does a game cost? | Record agent session hours, CI minutes, and every manual fact and patch, per game. Count work on shared tools separately | Median over the five, and the fifth against the first in the fixed order |

**Gate.** All of:

- A1: a found function is one whose start address matches the key. On the three keyed games recall is at least 90%, and at least 95% on two of them. At most 5% of reported starts are absent from the key. No library function has a wrong name, and each game meets a floor of named library functions that is frozen before the run. Unknowns are reported separately.
- A2: at least three of the five games reach play and pass their route on one of the two runtimes. At least one of the three has no decompilation.
- A3: in one game the patched run draws at least 2.0 times the unpatched run's distinct frames per guest second, with no generated or interpolated frames. The named guest event recurs within 1% of its unpatched interval, and the route's named actions still pass.
- A4: the median is at most 12 agent session hours per game, and the fifth game cost less than the first.

**What each outcome means.** Read from the top; the first row that matches decides.

| Outcome | Next step |
|---|---|
| A1 fails | The bet is wrong as stated. Take the [fallback](#8-if-the-test-fails) |
| A1 passes; fewer than three games pass A2 on any runtime | The map is good and the runtimes are not. Keep the map for enhancement and diagnosis; take the [fallback](#8-if-the-test-fails) for execution |
| A1 passes; three games pass A2 but none is unkeyed | Not a pass: the result may depend on knowledge of the keyed games. Run A2 again on two new unkeyed games before deciding |
| A1 and A2 pass; A3 fails | The factory plan for execution only. Enhancements stay with their existing owners until a method passes |
| A1, A2 and A3 pass; A4 misses either limit | One more round on five new games after improving the guide. A second miss means a small, hand-picked catalogue |
| All four pass | The factory plan in [section 6](#6-if-the-test-passes). Use the runtime that passed the most games; if both runtimes were needed, keep both until phase C's comparison |
| Anything else | Not a pass. Take the [fallback](#8-if-the-test-fails) |

## 6. If the test passes

### Phase B — the factory at scale

Starts when phase A passes, and then continues for as long as the catalogue grows.

- Write the agent bring-up guide and the symptom index from the five games. Each new failure adds one line to the index.
- Define the kit format and its signing. Development builds accept a test key that agents hold; the release key is an owner item.
- Do not store a tier in a kit. Record each result as an observation in the existing [compatibility inventory](../TESTING.md#compatibility-evidence-levels) and derive labels from it. An agent-run route establishes at most Gameplay demonstrated; a player judgment needs human review under the existing rule. Two route lengths are used below: a smoke route, and a long route of at least 10 minutes in play with an independent agent picture review.
- Run bring-up across the corpus. Results from private ROMs stay private; a published kit holds only what the owner has cleared.

**Gate:** 20 games pass a smoke route against the oracle and 10 of them pass a long route, each route written by an agent. The median cost of the last ten is lower than that of the first ten.
**Stop rule:** if cost per game does not fall, improve the guide and tools before adding games.

### Phase C — Build in the app

Starts when phase A passes. It can run alongside phase B, because it needs only the kit format and one working game.

- Choose the code generator that runs on the player's machine. Compare three in paired agent runs: a bundled C compiler, as N64Recomp-X ships; N64Recomp's in-memory generator; and a Cranelift translator that reads the same map. Measure build time, equal final state on the routes, and emulation-thread CPU.
- Build pipeline: identify the ROM by hash, fetch or read its kit, generate code, warm renderer caches, write the built-game folder. Resumable, with a progress report and a shareable log.
- Player: library, Build and Rebuild, a queue, a per-game page, and the emulator for everything else.

**Gate:** a fresh agent session that has not read the flow's code or documentation drives the player through the [Slint headless automation](../SLINT_MIGRATION.md#5-work-packages-and-execution-order) with an injected file picker, in a cloud session, from a clean profile to building and starting two authorized games. The session record shows both reaching their smoke-route actions. A rebuild after an interrupted build ends with the same manifest and prepared-code digests. The player and the Build flow also build and pass their tests on the hosted Windows runner. Native dialogs and GPU presentation are outside this gate.

### Phase D — enhancement methods

Starts when phase B's gate passes, and then continues.

- Keep one catalogue of methods, cheapest and most general first, as Peanuts does for frame rate. Each kit names the method it uses and carries its measurement.
- Order: resolution, then frame rate, then widescreen. Frame-rate patches and widescreen stay under [M6-25 / #499](https://github.com/boburning/pinch64/issues/499) and visual work under the [enhancement owners](../ENHANCEMENTS.md).

**Gate, per method:** it passes its measure on three games, one of which did not shape it.

### Phase E — ARM64, Android and macOS

Starts when phase C's gate passes.

- The survey records recompiled ports that ship Android ARM64 and Linux ARM64 builds with RT64, so the renderer is not the unknown it first appeared to be. Confirm it on the hosted ARM64 runner.
- The Android shell runs only the first diagnostic program today, with no cartridge, renderer or audio. The hybrid's RSP code is x86-only. Both are new work here.

**Gate:** three public cartridges build and pass their routes against the exact machine on the `ubuntu-24.04-arm` runner. The public cartridges are small authored guests without the system library or display lists, so if the selected stack cannot run one, the gate is that the stack builds and passes its own tests there, and RT64 on ARM64 stays "not run". The Android libraries and app cross-build, and the adapter's host tests pass with the player session. This is an ARM64 portability gate. Android and macOS stay "not run" until an emulator, a no-cost runner or a device executes them.

### An early release

Once two games pass a long route with an enhancement that no emulator offers for them, propose a preview. It would start feedback that does not depend on the owner's time. Releasing is the owner's decision and is not a gate.

## 7. Parallel track — the fallback player

This serves every game without a kit, and the beta. It is not on the path to the bet and depends on nothing in it, so it can run at any time.

- **Fast runtime.** Productise contract C2 from the [speed-test plan](https://github.com/boburning/pinch64/issues/4#issuecomment-7939511874) with compiled RSP code only, through the Cranelift RSP compiler that `pinch64-native` already has. This arm has not passed by itself.
  **Gate:** paired runs in one cloud session over six games: the five speed-test games and one that no earlier tuning used. For each, the ordinary runtime's emulation-thread CPU per field divided by the fast runtime's is at least 1.5, with the lower end of its 95% interval at least 1.3. After the runs are aligned at the first action in play, each later named action happens within 30 fields of the Exact run. Audio in play is within 1%, and a save made in play reloads in the exact machine.
  **Stop rule:** any miss fails the gate. After one miss, fix that game or record why it is outside the contract, then rerun. If two or more games miss, attribute the time before more work. The optional Deck run in [owner confirmations](#owner-confirmations) replaces the speed plan's adoption proposal that starts with a Deck check.
- **Display-list rendering in the emulator.** Only if phase A adopts RT64: graphics tasks with a recognized microcode go to it, and everything else keeps the current path.
  **Gate:** an agent-run route in Super Mario 64 from boot to a collected star on software Vulkan. At 1× the stated picture measure against paraLLEl-RDP stays inside its declared tolerance, and an independent agent review of at least 24 fields finds no fault that only the new renderer has.

Whether Fast may be a default, or the beta's mode, stays the owner's decision. D23's one guest-fidelity contract does not allow it today.

## 8. If the test fails

The project still has a coherent product: the fallback player above, with a Build step that prepares RSP code and renderer caches, and kits that hold settings only. That is a good emulator with a verified reference. It should be described as that, and not as native builds.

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
| Adopted native stack | After phase A, decide on N64Recomp, N64ModernRuntime and RT64 as [dependencies](../DEPENDENCIES.md#planned-adoption), or on the hybrid runtime instead |
| D07 and D09: renderer | Decide on a second production renderer after its gate |
| D23 and D30: coarse timing in the player | Allow Fast as a named, opt-in mode after its gate. Decide separately whether the beta may ship it |
| D28 and [D32](../DECISIONS.md#d32-delivery-boundaries): enhancements and native 1× | Keep both for Exact. Decide on built games after phase D's first method passes |
| [#10](https://github.com/boburning/pinch64/issues/10): compiled CPU units in the ordinary machine | Stop further recognizers and units there. Keep the measured results |
| Removing the native CPU path | A separate decision from the row above. The [reuse audit](2026-12-22-reuse-audit.md#5-remove-if-the-owner-decides-so) recommends it and lists what it touches. It reverses the record that the path and its regression coverage remain |

### Owner confirmations

Optional. Each adds evidence that agents cannot produce. None is a gate.

| Confirmation | What it adds |
|---|---|
| Playing a built game | Feel, input latency and sound that scripted routes do not judge |
| An enhancement in motion | Whether it looks right |
| Paired Fast against ordinary run on the Steam Deck and the owner's PC | Real frame rate and pacing on a real GPU |
| A run on an Android phone or a Mac | Device evidence for that host |

## 10. What stops and what continues

The [reuse audit](2026-12-22-reuse-audit.md) sorts the whole repository into reuse, extend, freeze and remove for this direction.

- **Stop, if the owner agrees to the #10 row:** new compiled CPU blocks and loop regions inside the ordinary machine. The beta's speed stays with #10 until the owner decides whether Fast may serve it.
- **Continue:** the Slint player, saves, input, audio, conformance, and beta work at 1×.
- **Keep as is:** the exact machine and its tests. It is the reference for every gate above.

## 11. Risks

| Risk | Sign | Response |
|---|---|---|
| The adopted runtime needs per-game glue | A2 passes only on the hybrid | Use the hybrid; record the finding |
| Cost per game does not fall | Phase B stop rule | Better guide and tools, then a smaller catalogue |
| Agent-only gates pass and nobody wants the result | No interest after a preview | The early release and community notes; the owner confirmations |
| Agents cannot judge how an enhancement feels | A fault that picture checks miss reaches players | Enhancements are opt-in and say what checked them |
| Answer keys leak into discovery | A1 scores that do not transfer to the unkeyed games | The A2 requirement for an unkeyed game; keys held by the scoring agent only |
| The fast contract breaks games outside the six | Bring-up failures cluster on timing | Per-kit timing settings; fall back to Exact for that game |

## 12. First issues to open

1. Record the two decisions that phase A needs.
2. Choose and freeze the five games, their routes and the measures.
3. Code map from static analysis and the exact machine's observations, in N64Recomp's symbol format: move the #1771 builder and recogniser onto main's code record, and add calls, indirect targets and device access by calling PC to that record.
4. Scoring tool against a decompilation key, with the key kept out of discovery.
5. Build pinned N64Recomp, N64ModernRuntime and RT64 in a cloud session; record what each needs and every patch.
6. Hybrid runtime that takes the map's functions as its regions.
7. Frame-rate method catalogue and the A3 measurement.
8. Oracle harness: a route format with named actions, comparison with a tolerance, and emulation-thread CPU time, between the exact machine and a native build.
9. Phase A result, recomputed by an independent agent.
10. Parallel track: prepared RSP code through Cranelift, and the six-game paired run.

## 13. Not verified

- N64Recomp, N64ModernRuntime, RT64 and N64Recomp-X were not built or run for this proposal. Their capabilities are from their own documentation and source, read on December 22, and from the [ecosystem survey](../ECOSYSTEM.md#recompilation-and-native-ports).
- Published ports built on N64ModernRuntime are per-game projects, and the first research branch needed patched copies of the recompiler and runtime. How much of that is general is unknown until A2.
- RT64's README says emulator support is "not available in this repository yet" and that widescreen and frame interpolation have "limited game support". Whether it draws on software Vulkan is unknown.
- N64Recomp's in-memory generator exists in its source. Whether it suits whole games is not established.
- The thresholds in section 5 are proposals. N64Recomp-X reports 91% to nearly 100% of functions found on five games, counted in the segments it found; it missed one game's compressed main segment, and its documents mention a patched recompiler. That is why 90% and 95% were chosen.
- The project has no measured cost for bringing a game to a checked state. Phase A's fourth question measures it.
- The fast runtime's speed-test result comes from one cloud host and one route per game, and from the arm that includes native CPU code.
