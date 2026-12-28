# Reuse audit for the native builds proposal — December 22, 2026

**A dated record for the owner. It changes no decision, contract or issue scope.**
It reads the repository at
[`e24f574b`](https://github.com/boburning/pinch64/tree/e24f574b) against the
[native builds proposal](2026-12-22-native-builds-proposal.md) and sorts what
exists into reuse, extend, freeze and remove. Nothing was built, run or changed.
Three independent read-only reviews covered the tree, the research branches and
the open issues; their main size and status claims were spot-checked. Every
verdict below is a recommendation. The one removal needs its own owner
decision, listed in the proposal's
[section 9](2026-12-22-native-builds-proposal.md#9-decisions-for-the-owner),
because it reverses a recorded choice.

## 0. Verdict

**Almost all of the project carries over. About a tenth of the code could go, and it is one thing: the compiled CPU path inside the exact machine.**

- **Remove, if the owner decides so:** about 28,000 lines of roughly 285,000 lines of Rust. All of it is the opt-in native CPU compiler and its tests.
- **Freeze:** the exact machine's speed layers, the libretro core, the Android shell, two netplay trials and the Slint research archive. They stay in place and get no new investment from this direction.
- **Extend:** the observation hooks, the headless runner, the bench tools, the player and the compatibility inventory. This is where the new work goes.
- **Port from research branches:** two branches, both marked not for merge, contain first versions of a code map builder, a library recogniser and the base runtime.

The largest gaps are not in what exists but in what is missing: a record of calls and indirect jumps, a route format with named actions, and any boundary for a second renderer.

## 1. Reuse as is

| What | Where | Why it matters now |
|---|---|---|
| Exact machine and its conformance tests | `pinch64-core`, about 44,000 lines of hardware tests | The oracle. Every gate compares against it |
| Typed run exits and stop-at-PC | `execution.rs` | Lets a harness stop both runs at the same point |
| Code capture and replay | `code_replay.rs` | Replays one code range on a bare machine; useful for checking translated code |
| Host-visible outputs | audio batches, video frames, RDP capture, save accessors, controller polls | The only things two different runtimes can be compared on today |
| Compiled RSP code | `pinch64-native/src/rsp.rs` and `rsp/` | It assumes no timing, so a coarse-timing runtime can use it. Always built into the player; compiled blocks are on by default on x86-64 |
| paraLLEl-RDP shim | `pinch64-rdp`, `third_party/` | Reference renderer, and the build pattern for a second C++ renderer |
| Stepwise agent control | `pinch64-desktop`, `tools/desktop-control` | The only agent control of the exact machine one step at a time |
| Public cartridges and test suites | `cases/`, `conformance/` | Inputs for checks on public runners |
| Input, audio and library stores | `pinch64-sdl` | Inside the player; unchanged |
| Site and catalogue tools | `site/`, `tools/site`, `tools/catalog`, `tools/graphics` | Publish the inventory; unchanged |
| Process tools and workflows | `tools/ci`, `tools/hooks`, `tools/skills`, `.github/workflows` | Unchanged, apart from the CI lines listed under the removal. Add a bring-up skill |

## 2. Extend

| What | Has today | Needs |
|---|---|---|
| Code record (`code_record.rs`) | Instruction-cache fills, cartridge-to-RAM requests, the store that wrote each fetched word, ROM origin per word | Calls, returns and indirect targets; device-register access by calling PC; RSP task type and microcode identity; grouping of ROM-to-RAM words into segments and overlays; ROM origin for relocated words |
| Integer decoder (`integer_ir.rs`) | A pure decode from instruction word to operation | To be public, so an analyser or translator can use it outside the machine |
| Headless runner | `cartridge run` with controller scripts, movies, traces, per-field picture and audio digests, memory and output stops | An analyser subcommand, a route file, per-field picture files |
| Bench tools | Paired medians, save export, a cold-reload save check, a two-route boot survey | Named actions (the term exists only in the proposal and in issue comments), comparison with tolerance, a picture distance, confidence intervals, emulation-thread CPU time, a way to drive a runtime other than the exact machine |
| Host session (`pinch64-host`) | Hardware tables keyed by ROM hash; BPS patches and cheats | Kit lookup by the same hash; a renderer boundary (rendering is concrete over paraLLEl-RDP today) |
| Player and Slint app | A games-folder library keyed by content hash, favourites, artwork, per-game setup and saves; headless automation for agents | A per-game page, a Build queue, starting a built game, an injectable file picker |
| [Compatibility inventory](../compatibility.json) | 28 games, 345 revisions, 449 observations with host, adapter, scenario and outcome | A new adapter value for native builds. Factory results fit without a second database |
| Packaging | Release packaging | Kits, a code generator and new licence notices, later |

## 3. Already built on research branches

Both branches are marked not for merge. Port from them; they are the fastest route into phase A.

| Piece | Branch | State |
|---|---|---|
| Symbol-file builder | [#1771](https://github.com/boburning/pinch64/pull/1771), `research/pinch64-e20/tools/synthesize.py` | Turns a learning run into a symbol file for the recompiler. Super Mario 64: 1,393 functions, 37 sections, 79 jump tables. A first map for one game and one route, unscored, with overlays untested |
| Library recogniser | #1771, `tools/recognize.py` | Masked-word signatures with a call-graph tie-break. Super Mario 64: 106 of 115, against signatures built from that game's own decompilation ELF, so it is not a transfer result. Banjo-Kazooie's 40 of 115 is the only transfer result. The signature file holds SDK code bytes and stays private; signatures made from an ELF fall under the proposal's answer-key rule |
| Learning capture | #1771, `cpp/e20_interp.cpp` | Records call targets and jump-table targets, but inside an interpreter that cannot boot without recognised services. Move the idea onto main's code record |
| Opcode tests | #1771, `tests/opcodes` | Interpreter against recompiler output; no game data. They need the patched upstream trees |
| Coarse timing contract | [#1838](https://github.com/boburning/pinch64/pull/1838), `reference/flat.rs` | The base runtime's contract, behind a feature |
| C interpreter and its controls | #1838, `research/pinch64-hybrid` | Gave 1.45–1.92× with everything interpreted. Its withhold, request-size and reload controls are the right tests |

Drop from those branches: the service-replacement host and runtime (#1771), and compiling CPU regions with clang at run time (#1838). The proposal replaces the second with whole functions compiled ahead of time on the same runtime. The hybrid's RSP code is x86-only and its CPU code is built for x86-64-v2, so the ARM64 phase cannot use either as written.

## 4. Freeze

| What | Size | Why not remove |
|---|---|---|
| Speed layers in the exact machine: resident runs, idle and stall skips, poll proofs, store loops, RSP lead | About 2,400 lines of code and 9,800 of tests | They are on the default path of every host. They exist only for speed, but oracle runs and today's player depend on that speed. They are separable later if the base runtime replaces them for play |
| libretro core | About 19,000 lines | Shipped and approved, but exact-machine only and off this path |
| Android shell | Kotlin shell and a small adapter | It runs only the first diagnostic program: no cartridge, renderer or audio. Keep the scaffolding until the ARM64 phase |
| Virtual gamepad check | About 1,000 lines | Optional Linux input check |
| `tools/quic-trial`, `tools/ggrs-trial` | About 10,000 and 1,500 lines | Unrelated to this direction. They are evidence for the open multiplayer issues [#411](https://github.com/boburning/pinch64/issues/411) and [#412](https://github.com/boburning/pinch64/issues/412). Leave in place |
| `frontend/` | 24 files, no code | Already kept as the Slint research archive. Leave in place |

Do not port the exactness-only models into any new runtime: hidden RDRAM bits, the RI chip map, cache contents, the store buffer and interlocks, the RSP pipeline, PI open-bus behaviour, and the flashcart and disk-drive models. They stay in the reference.

## 5. Remove, if the owner decides so

| What | Size | Note |
|---|---|---|
| Native CPU compiler inside the exact machine | About 24,000 lines in `pinch64-core/src/reference/native*` (about 6,000 code, the rest tests), plus about 3,700 in `pinch64-native` (`block.rs` and most of `lib.rs`) | Opt-in everywhere, and measured at no gain |

- **This reverses a recorded choice.** The [parked native CPU record](https://github.com/boburning/pinch64/blob/85353869/docs/EXECUTION_STRATEGY.md#native-cpu-speed-parked) says the native CPU path, its correctness tooling and its regression coverage remain, and D10 is approved. Stopping new units, which the proposal's #10 row asks for, is not the same as removing the path. Removal needs its own decision.
- **What it touches:** about 185 lines in 40 Rust files, 16 CI command lines in five jobs, and the headless and bench options built on it (`--engine native`, `--cpu-interval`). Tests of shared paths that run with the feature today must keep running without it. About 120 shared lines stay, because the RSP compiler uses them.
- **It is not a start for the proposal's translator.** Its units are at most 32 words and call back into the machine for every load, store and floating-point operation. The proposal's translator works on whole functions with inline memory access.
- **It does not depend on the factory test.** If the bet fails, the fallback is the base runtime, and the in-loop CPU compiler is not part of that either.
- **Keep the measured results.** They are the evidence for stopping.

Nothing else is recommended for removal or archiving. The repository's instruction to preserve prior evidence covers the trials and the research archive.

## 6. Issues and documents

**Open issues: 45.** If the owner accepts the proposal, two would be superseded and three retargeted. The freezes would also pause [#12](https://github.com/boburning/pinch64/issues/12) (Android) and libretro work under [#973](https://github.com/boburning/pinch64/issues/973). The rest continue.

- **Would be superseded:** [#6](https://github.com/boburning/pinch64/issues/6) and [#7](https://github.com/boburning/pinch64/issues/7), compiled-code reuse and preparation inside the exact machine. The idea moves to the Build cache.
- **Would be retargeted:** #3 to the code map and its scoring; #4 to the factory test's native build and the base runtime; #10 keeps measurement and drops CPU units.
- **Would gain work:** [#499](https://github.com/boburning/pinch64/issues/499) (enhancement methods), [#39](https://github.com/boburning/pinch64/issues/39) (the store for factory results), [#421](https://github.com/boburning/pinch64/issues/421) (its replay verifier feeds the oracle harness).

**Documents.** About 190 KB mainly governs what stops: the Cranelift CPU diagnostic in `TESTING.md` (about 54 KB of a 92 KB native section), the parked native-CPU record and in-machine assessment in `EXECUTION_STRATEGY.md` (about 45 KB), the E12–E20 sequences in `IMPLEMENTATION_PLAN.md`, and the D10, D21 and D30 boundaries. Keep them as dated history rather than deleting them; the measurements are the evidence for this direction.

Directly reusable: the knowledge-flow rules, the answer-key rule, the validation corpus, the headless field-run guide, the compatibility evidence levels, the ecosystem survey, the enhancement guide and the dependency adoption process.

## 7. One process point

Per-game bring-up at volume would strain three [delivery rules](../DEVELOPMENT.md#independent-review): a fresh independent review for every substantive change, one claim per slice with a single editor on long-lived issues, and the CI wait and cleanup between deliveries. Most bring-up produces no pull request, because results from private ROMs cannot enter Git. Whether kit-only changes get a lighter route is a policy question for the owner; this record does not propose one.

## 8. What this changed in the proposal

The proposal was corrected with these findings, and then revised again:

- **The game's own kernel comes first.** The #1838 runtime is the base for every game, and the recompilation stack that #1771 needed patched copies of is a later, optional switch.
- **Phase A starts with something to port.** A first code map builder and a recogniser exist on a research branch.
- **The oracle harness is more work than it implied.** Named actions, comparison with a tolerance and CPU-time measurement do not exist in the tree.
- **A second renderer needs a new host boundary**, not just a second shim.
- **Android starts from the first diagnostic program only.**

## 9. Not verified

- Nothing was built or run. Line counts come from `wc`; the split between code and tests is an estimate.
- The speed of the exact machine without its speed layers was not measured, which is why they are frozen and not removed.
- Project #3 could not be read. The other remote branches were not inspected.
- Whether removing the native CPU path is clean in practice is untested; the counts of touched lines are from a search.
- The split of the speed layers into code and tests, the 120 shared lines and the 190 KB total were not rechecked.
