# Native builds proposal — December 22, 2026

**Proposal for the owner. Nothing here is accepted.** This record changes no
[decision](../DECISIONS.md), contract or issue scope. The
[implementation plan](../IMPLEMENTATION_PLAN.md), the linked subsystem guides,
[#3](https://github.com/boburning/pinch64/issues/3),
[#4](https://github.com/boburning/pinch64/issues/4) and
[Project #3](https://github.com/users/boburning/projects/3) keep ownership of
accepted work until the owner records the decisions in
[section 5](#5-decisions-for-the-owner). It was written against
[`99152b66`](https://github.com/boburning/pinch64/tree/99152b66) after the owner
stated the end goal: something like
[Peanuts Native](https://github.com/igawa6/peanuts-native), for N64 games and
not limited to Android.

## 1. Outcome

A player picks an N64 ROM they own and presses **Build**. The app prepares the game once and from then on starts it as a prepared, enhanced game: high resolution, and widescreen and higher frame rates where a kit supports them. A game with no kit still builds and plays at original quality. This works on Windows, Linux and Steam Deck first, then Android and macOS.

What must still work:

- Offline, account-free play of original ROMs and existing saves.
- The exact machine, unchanged, as the reference for every other mode.
- One instance-owned machine and deterministic guest time inside each declared timing contract.
- No game code, ROM-derived output or private catalogue result in Git. Built games stay on the player's device.
- No paid capacity, hosted backend or telemetry.

Not goals: cycle-exact timing in native builds, converting every ROM to compiled-only code, and an iOS or console release.

## 2. What the evidence says to build first

1. **The fast runtime passed a narrow speed test.** The [hybrid](../EXECUTION_STRATEGY.md#hybrid-with-the-games-own-kernel) speed test ([#1838](https://github.com/boburning/pinch64/pull/1838), [result](https://github.com/boburning/pinch64/issues/4#issuecomment-7956803824)) scored 1.54–2.01× the ordinary player on five games, including 1.84× on an untuned one. The score is emulation-thread CPU on one cloud host over one route per game, not frame rate. It includes native CPU code and a warm cache. It rests on one reading of the "same named actions" check; read literally, Mario Kart 64 fails that check. With a correction for the extra set of rounds the outcome would be unclear.
2. **The gain came from simpler timing and compiled RSP code.** Native CPU code added nothing reliable (0.93–1.09×) at 21–32 instructions per entry, and cost 9–27 CPU minutes per game to prepare with clang. The arm without native CPU code scored 1.65–2.05× over seven rounds and has not passed by itself.
3. **Graphics is where the product is.** Enhancements come from rendering the display list, not from CPU speed. Rendering it at a high level should also remove most RSP work; that is an expectation, not a measurement.
4. **ROM-only builds are demonstrated elsewhere, and quality is per game.** [N64Recomp-X](https://github.com/TechProGabe/N64Recomp-X) reports that 246 games build from the ROM alone, and rates 9 of them playable on its target. Two of those nine ratings come from builds that also used its learning rounds.

So the order is: fast runtime, then display-list rendering, then the Build flow and kits, then function-level CPU translation behind its own gate.

## 3. Architecture

| Part | What it does | Starts from |
|---|---|---|
| Exact machine | Reference, oracle, boot ROM, fallback of last resort | `pinch64-core`, unchanged |
| Fast runtime | Guest keeps its own kernel. Declared coarse timing (contract C2, from the [speed-test plan](https://github.com/boburning/pinch64/issues/4#issuecomment-7939511874) and the hybrid README on the #1838 branch). Interpreter plus prepared RSP code | `research/pinch64-hybrid` and `reference/flat.rs` on the #1838 branch |
| Task-level graphics | Graphics tasks with a known microcode go to a display-list renderer. Audio tasks and unknown microcode stay on the RSP | New. [RT64](https://github.com/rt64/rt64) behind a shim crate, as `pinch64-rdp` does for paraLLEl-RDP |
| Translator | Whole guest functions to host code with Cranelift, written as cached objects. No C toolchain on the device | New. Reuses `integer_ir.rs` decoding and the Cranelift code in `pinch64-native` |
| Analyser | Finds functions, code segments, microcode and save type from the ROM, plus facts learned while the game runs | New. The first input exists: the opt-in code record of instruction-cache fills and cartridge DMA ([`Machine::enable_code_record`](../ARCHITECTURE.md#ownership)). C2 models no caches, so the fast runtime needs its own record |
| Built game | Per-ROM folder on the device: manifest, analysis, prepared code per host, renderer caches, learned facts | New. Follows D31: bound to the build that made it, with the ROM named by digest |
| Kit | Project-shipped, signed, data only: identity, fixes, renderer hints, enhancement options, tier. Its smoke route stays private under the current rule | New. Needs the kit decision in [section 5](#5-decisions-for-the-owner) |
| Oracle harness | Plays a scripted route on the exact machine and on the built game, then compares pictures, audio, saves and named actions | `tools/bench`, headless runner, existing route controls |
| Player | Library, Build queue, per-game page, tiers | `pinch64-player`, `pinch64-slint` |

Two rules hold the design together:

- **Every layer falls back to the one below it.** Unknown code runs in the interpreter. Unknown microcode runs on the RSP and paraLLEl-RDP. A game with no kit uses defaults.
- **A kit never contains game code or data.** It holds addresses, guarded patches and settings. Prepared code, caches and learned facts are made on the player's device and stay there. The current [publication rule](../TESTING.md#compatibility-evidence-levels) does not cover distributing patches, recipes or input recordings, so shipping kits needs an owner decision first.

## 4. Phases

Agents design, implement and check this work. So every gate and stop rule below is a scripted check with these properties:

- An agent can run it on a host that agents can reach today: a cloud x86-64 Linux session with software Vulkan, or the hosted `ubuntu-24.04-arm` runner. It needs no owner hardware and no person.
- A check on a hosted public runner uses public cartridges only. A check that needs an authorized private game runs in an agent's cloud session under the [private-input rules](../../tools/bench/README.md#private-test-inputs).
- It is declared and frozen before the scored run, and a fresh reviewing agent can recompute the result from the raw output.
- Speed is a paired ratio on one host, not a frame rate. Agents cannot measure the owner's hardware, and cloud hosts drift. So a gate makes no hardware-specific performance claim; the [host scope](../TESTING.md#current-host-verification-scope) keeps those for the owner's PC.
- Pictures are compared by a stated measure and then by an independent agent review, as the speed test did.

Checks that need the owner or a device the owner holds are listed in [owner confirmations](#owner-confirmations). They add evidence when they happen. They block nothing. Durations are estimates of agent and CI time.

### Phase 0 — Decide and set up (days)

- Record the decisions in section 5.
- Move the hybrid crate into the workspace behind a feature, with its contract document.
- Licence review under the [provenance rules](../../CONTRIBUTING.md#files-privacy-costs-and-license): RT64 and N64Recomp publish an MIT licence and N64ModernRuntime GPL-3.0. N64Recomp-X publishes `LICENSE.md`: MIT for its own code, with third-party parts under their own terms. Review those parts before any reuse.

### Phase 1 — Fast runtime in the player (1–2 weeks)

- Productise C2 with compiled RSP code only. Drop the clang path for CPU code. This arm has not passed by itself; this phase must show that it does.
- Prepare RSP code through the Cranelift RSP compiler that `pinch64-native` already has, so that no C compiler ships. The hybrid's interpreters are C and its prepared RSP code needs AVX2; decide what replaces each, and keep the C version as a test comparison.
- Add a per-game "Exact / Fast" setting. On the #1838 branch a snapshot records whether the fast runtime has taken over; state what a save state made in one mode does in the other.
- Add an agent-run scripted route for a sixth game that no earlier tuning used, written and frozen before any run of it on the fast runtime.

**Gate:** paired runs in one cloud session over six games: the five speed-test games and the sixth game. For each game the ordinary runtime's emulation-thread CPU per field divided by the fast runtime's is at least 1.5, and the lower end of its 95% interval is at least 1.3. After the two runs are aligned at the first action in play, each later named action happens within 30 fields of the Exact run; boot and menus may be earlier. The fast runtime and its tests also build and pass on the hosted Windows runner. Audio in play is within 1%, a save made in play reloads in the exact machine, and repeat, request-size and snapshot-reload controls end in the same state. nemu64-test fails only tests of cache contents or of the Inexact flag.
**Stop rule:** any miss fails the gate. If two or more games miss the ratio, attribute the fast runtime's time before any later phase.

Whether Fast may be a default, or the beta's mode, stays the owner's decision. D23's one guest-fidelity contract does not allow it today. No phase waits for that decision, because Fast stays opt-in until it is made.

### Phase 2 — Display-list rendering, one game (2–3 weeks)

- Spike first (2–3 days): link RT64 on Linux, hand it memory and one graphics task from Super Mario 64, get a picture. Settle the memory layout it expects and how it returns frame buffer contents to the game.
- Classify each RSP task. Graphics tasks with a recognised microcode skip the RSP; the renderer reads the display list from guest memory. Everything else takes the existing path.
- Declare the contract (C3): what guest state a skipped task leaves, when its completion interrupts arrive, and how frame buffer reads behave.
- Extend the oracle harness: same route on both renderers at 1×, pictures compared with a stated tolerance and reviewed.

**Gate:** an agent-run route in Super Mario 64 from boot to a collected star, on software Vulkan. At 1× the stated picture measure against paraLLEl-RDP stays inside its declared tolerance on every compared field, and an independent agent review of at least 24 fields finds no drawing fault that only the new renderer has. The same route at 4× completes with the same named actions, audio and save.
**Stop rule:** if RT64 cannot be embedded, or cannot draw the route on software Vulkan, within two weeks, evaluate one alternative renderer before writing one. Renderer time on software Vulkan is recorded, not judged, because it measures a CPU rasteriser.

### Phase 3 — Build flow, built-game format and kits (2–3 weeks, overlaps phase 2)

- Define the built-game folder and the kit format. Sign kits; refuse unsigned ones. Development builds accept a test key that agents hold. The release key is an owner item.
- Build pipeline: identify the ROM by hash, analyse it, prepare RSP code, warm renderer caches, write the folder. Resumable, with a progress report and a shareable log.
- Player: library with tiers, Build and Rebuild, a queue, per-game page.
- Tiers: **Builds**, **Plays** (an agent-run smoke route passes the oracle) and **Checked** (an agent-run route of at least 10 minutes in play passes, with an independent agent picture review). An owner or community device run adds a "confirmed on" note with the device; it is not a tier and nothing waits for it. Map these to the existing [compatibility evidence levels](../TESTING.md#compatibility-evidence-levels) instead of adding a second scale.
- First kits: the five speed-test games.

**Gate:** a fresh agent session that has not read the flow's code or documentation drives the player through the [Slint headless automation](../SLINT_MIGRATION.md#5-work-packages-and-execution-order) with an injected file picker, in a cloud session, from a clean profile to building and starting two authorized games. The session record shows both games reaching their smoke-route actions. A rebuild after an interrupted build ends with the same manifest and prepared-code digests. The player and the Build flow also build and pass their tests on the hosted Windows runner. Native dialogs and GPU presentation are outside this gate.

### Phase 4 — Kit factory (3–4 weeks, then continuous)

- Automatic bring-up: for each ROM, build, run a boot route, classify the result, and propose a kit. Agents do this across the corpus; results from private ROMs stay private.
- Measure the cost of bringing five games on different engines to Plays, in agent hours and CI minutes.
- Enhancement options per kit: resolution first, then widescreen, then frame rate. Each needs a measured note, as the Peanuts contributing guide requires for its frame-rate rows. Widescreen stays under [M6-25 / #499](https://github.com/boburning/pinch64/issues/499) and frame-rate work under the [enhancement owners](../ENHANCEMENTS.md).

**Gate:** 20 games at Plays and 10 at Checked, each from an agent-written route, and a measured median cost per game.
**Rule for the next step:** that cost sets the catalogue target. If the median is above four agent hours per game, improve the bring-up tooling before widening the catalogue.

### Phase 5 — Function-level CPU translation (3–4 weeks, gated)

The earlier native CPU work lost because its units were short and every entry was expensive. This design changes both:

- A unit is a whole function. Calls between translated functions are direct.
- Loads and stores are inline for ordinary memory. Device addresses, COP0 and exceptions leave to the interpreter.
- Time is added per basic block. Slice ends are checked at loop back-edges and calls. At a check, the code writes back guest state and the interpreter continues from that instruction until the next function entry.
- Functions come from the analyser and from addresses the interpreter saw. Translation happens at Build and in the background, and is cached in the built game.

**Gate:** paired runs of the sixth game in a cloud x86-64 session: the phase 1 runtime's emulation-thread CPU time divided by the translated runtime's is at least 1.3, with the lower end of its 95% interval at least 1.15. Final state is identical when translated code is withheld, which requires the interpreter to end slices at the same points as translated code. On the `ubuntu-24.04-arm` runner, translated code for the public cartridges runs with identical final state; no ratio is claimed there.
**Stop rule:** a miss parks CPU translation again. Nothing else in this plan depends on it.

### Phase 6 — Android and macOS (starts after phase 3)

- ARM64 first, on the hosted runner, because agents can run it. Android: extend the existing Kotlin diagnostic and `pinch64-android` to the player's session, audio and input. Confirm the renderer runs on Vulkan there; RT64 lists only Windows, Linux and macOS, so this is the largest unknown.
- macOS: the renderer supports Metal; the fast runtime needs an ARM64 pass of the prepared RSP code.

**Gate:** three public cartridges build and pass their routes against the exact machine on the `ubuntu-24.04-arm` runner. The Android libraries and app cross-build, and the adapter's host tests pass with the player session. This is an ARM64 portability gate. Android and macOS stay "not run" until an emulator, a no-cost runner or a device executes them.

### Phase 7 — Service replacement and deeper enhancement (optional)

Behaviour-based libultra recognition, checked against the exact machine and enabled per kit. It is useful for games where frame-rate work needs control of the game's scheduler. Do it only after phase 4 shows which games need it.

## 5. Decisions for the owner

These are decisions, not gates: each is a yes or no on an issue, and none needs owner hardware or play. Headless, isolated research (the phase 1 measurement, the phase 2 spike and phase 5) proceeds under #3 and #4 once the owner accepts replacing the E20 sequence. The Exact / Fast setting, the Build flow, kits and a second renderer in any player build wait for their rows, because D30 claims no production runtime adoption and [reconsidering a choice](../DECISIONS.md#reconsidering-a-choice) asks for owner approval after the experiment.

| Decision | Recommendation |
|---|---|
| New goal statement | Adopt [section 1](#1-outcome) as the product goal; record as a new decision |
| [D29](../DECISIONS.md#d29-delivery-boundaries): per-game facts | Allow project-shipped kits as product inputs. Keep "the player supplies only a ROM" |
| Kits and the publication rule | Decide whether the project may ship per-title addresses, guarded patches and routes. Until then kits hold identity and settings only |
| D23 and D30: coarse timing in the player | Allow Fast as a named, opt-in mode after the phase 1 gate. The speed-test result says looser timing needs the owner's decision. D30 claims no production runtime adoption today |
| D23: the beta's mode | Decide separately whether the beta may ship Fast. This proposal does not assume it |
| D07 and D09: renderer | Allow the phase 2 experiment. Decide on a second production renderer after its gate |
| D28 and [D32](../DECISIONS.md#d32-delivery-boundaries): enhancements and native 1× | Keep both for Exact. Decide on higher scales for built games after phase 2; keep M6-20 and M6-25 as the enhancement owners |
| E20 checkpoints on #3 and #4 | Close them as superseded, not as passed. Replace them with the phase gates here |
| [#10](https://github.com/boburning/pinch64/issues/10): compiled CPU units in the ordinary machine | Stop further recognizers and units there. Keep the measured results |

### Owner confirmations

Optional. Each adds evidence that agents cannot produce. None is a gate.

| Confirmation | What it adds |
|---|---|
| Paired Fast against ordinary run on the Steam Deck and the owner's PC | Real frame rate and pacing on a real GPU |
| Playing a built game | Feel, input latency and sound that scripted routes do not judge |
| An enhancement at the wider aspect or higher frame rate | Whether it looks right in motion |
| A run on an Android phone or a Mac | Device evidence for that host |

## 6. What stops and what continues

- **Stop, if the owner agrees to the #10 row:** new compiled CPU blocks and loop regions inside the ordinary machine (32 words at most on main). The beta's speed stays with #10 until the owner decides whether Fast may serve it.
- **Continue:** the Slint player, saves, input, audio, conformance, and beta work at 1×.
- **Keep as is:** the exact machine and its tests. It is the reference for every gate above.

## 7. Risks

| Risk | Sign | Response |
|---|---|---|
| The fast contract breaks games outside the five | Bring-up failures cluster on timing | Per-kit timing settings; fall back to Exact for that game |
| RT64 does not fit (Android, embedding, frame buffer effects) | Phase 2 spike or phase 6 fails | One alternative renderer evaluated; paraLLEl-RDP remains the fallback |
| Per-game cost is too high | Phase 4 median above target | Better bring-up tooling first, then a smaller catalogue with tiers shown honestly |
| CPU translation misses again | Phase 5 gate | Park it; no other phase depends on it |
| Agents cannot judge how an enhancement feels | A fault that picture checks miss reaches players | Enhancements are opt-in and say what checked them. Per-kit picture checks cover HUD placement and culling at the wider aspect. An owner or community note adds to that label |

## 8. First issues to open

1. Record the goal and the decisions in section 5.
2. Move the hybrid runtime into the workspace behind a feature.
3. Prepared RSP code through Cranelift, compared with the C version.
4. Fast mode in the player, with the Exact / Fast setting.
5. Scripted route for a sixth, untuned game, and the paired Fast against ordinary run on six games.
6. RT64 embedding spike on Linux.
7. Task classification and the C3 contract.
8. Oracle harness: route comparison across renderers.
9. Built-game folder and kit format, with signing.
10. Build flow and library tiers in the player.

## 9. Not verified

- RT64, N64Recomp and N64Recomp-X were not built or run. Their capabilities are from their own documentation, read on December 22.
- Whether RT64 runs on Android or on software Vulkan, and what memory layout it expects, are open until the phase 2 spike. Its README says emulator support is "not available in this repository yet" and that widescreen and frame interpolation have "limited game support"; [the enhancement guide](../ENHANCEMENTS.md) already records that caution.
- Durations are estimates. The project has no measured cost for bringing a game to a checked state.
- The fast runtime's result comes from one cloud host and one route per game, and from the arm that includes native CPU code.
