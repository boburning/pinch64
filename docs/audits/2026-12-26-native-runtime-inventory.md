# Landing the headless native runtime

December 26, 2026 · [#2127](https://github.com/boburning/pinch64/issues/2127) under [#4](https://github.com/boburning/pinch64/issues/4#issuecomment-8105372913) · [D33](../DECISIONS.md#december-26-committed-direction)

**Start with the plan writer and its tests.** They already have their parser on
main. Before touching shared Rust code, demonstrate a feature-off build that
preserves the ordinary binary. The [December 22 reuse audit](2026-12-22-reuse-audit.md#3-already-built-on-research-branches)
still applies to the interpreter, controls and exclusion of adaptive CPU
compilation. The second draft now supplies replay and whole functions.

## What was compared

Against main [`e5fd9381`](https://github.com/boburning/pinch64/commit/e5fd93812a645f3548783ea5994fdddc93221e07), use the merge base with each draft.
Both drafts remain research only. Coordinate with their owners again before
taking code or changing either draft's disposition.

| Source | Tip | Base | Changed paths |
| --- | --- | --- | ---: |
| A · [#1838](https://github.com/boburning/pinch64/pull/1838) | [`b9d06ec7`](https://github.com/boburning/pinch64/commit/b9d06ec7d8b8f1dee7cfacf7cf14e90e3b29ed2c) | [`96d319f2`](https://github.com/boburning/pinch64/commit/96d319f29950d9cf1ebc10a7568642aca6227742) with main | 72 |
| [#2040](https://github.com/boburning/pinch64/pull/2040) including its base runtime | [`35781b48`](https://github.com/boburning/pinch64/commit/35781b487da861ce306771c62aa0811cd43d353a) | [`16e3344e`](https://github.com/boburning/pinch64/commit/16e3344ebddb2ea665b27ac4be04567846db4b4c) with main | 93 |
| B · additions and edits on top of the older #1838 | [`35781b48`](https://github.com/boburning/pinch64/commit/35781b487da861ce306771c62aa0811cd43d353a) | [`9bbcf5a3`](https://github.com/boburning/pinch64/commit/9bbcf5a360ec8f3f8008dfa6fe2e29a675d91d40) shared with A | 42 |

Reproduce with `git merge-base` and `git diff --no-renames --name-status BASE TIP`.
A and B overlap on 19 paths, giving **95 distinct paths**. Using both main
comparisons gives the same set. Only A includes the newer core build script
change and player readback hook. A tip-to-tip diff would also pick up intervening
main work. In a dry `git merge-tree --write-tree --name-only` comparison, main
and #2040 conflict in core's `src/lib.rs` and player's `src/player.rs` and
`src/states.rs`. Main with A and A with #2040 merge textually. Neither result
establishes build or runtime compatibility.

## Order and evidence

1. **Plan writer.** Copy B's two planner files. Main and B have the same
   [map reader](https://github.com/boburning/pinch64/blob/b9ee4dff1c5ad963d82145a48764ead99ed5f8c6/tools/bench/map_share.py). Test big-endian words, allowed
   relocation fields, duplicate lines versus distinct variants at one address,
   out-of-image counts, malformed input and refusal to overwrite. Add explicit
   Python discovery under `research/pinch64-hybrid/tools` to
   [CI](../../.github/workflows/ci.yml). Its current named suites miss this directory.
2. **Build isolation.** Prove explicit Cargo opt-in through headless only.
   Compare clean base and candidate builds at the same path with the same
   compiler, flags and inputs. Compare actual feature-off binaries, feature
   graphs, core schema, snapshot layout and host identity. Retain the ordinary
   conformance, interpreter, native CPU, RSP and continuation checks throughout.
   Explain and review shared edits at high effort. If byte identity cannot be
   met, stop that slice for a decision. Keep D31 intact.
3. **Interpreted base.** Bring the guest kernel, CPU fallback, RSP interpreter,
   cartridge session and [timing contract](https://github.com/boburning/pinch64/blob/35781b487da861ce306771c62aa0811cd43d353a/research/pinch64-hybrid/README.md#L54-L73)
   together in testable steps. Preserve exact boot and explicit takeover.
   Check coherent memory, cache charges, Inexact handling, device ordering,
   DMA, deferred RDP retries and drawing costs. Vary requests across delay
   slots, deadlines and interrupts. Test two sessions, reset and restore.
4. **Compiled RSP.** Add the Cranelift path used by the trial. Compare each
   word budget with the interpreter, including IMEM replacement, vector flags,
   transfers, polls and runs with preparation withheld. Check stale code after
   restore. Verify the same guest results across host compilation schedules.
5. **Log and device-free replay.** This can follow step 3 independently of
   compilation. Record outside inputs in retirement order. Check CPU, COP0,
   TLB and RDRAM at field boundaries. Require the [separate identity](https://github.com/boburning/pinch64/blob/35781b487da861ce306771c62aa0811cd43d353a/research/pinch64-hybrid/src/bus.rs#L69-L90)
   through EOF, in addition to the log tag and schema. A [recorded restore](https://github.com/boburning/pinch64/blob/35781b487da861ce306771c62aa0811cd43d353a/research/pinch64-hybrid/tests/replay.rs#L293-L317)
   can start a second segment. Reject truncation and [unrecorded restarts](https://github.com/boburning/pinch64/blob/35781b487da861ce306771c62aa0811cd43d353a/research/pinch64-hybrid/tests/replay.rs#L489-L558)
   even when the altered log is internally consistent. Check faults and first
   divergence. Checkpoints alone can miss changes undone between them.
6. **Whole functions.** Use steps 1 and 3. Reconcile the C context, mapped
   KSEG0 words, relocations and interpreter exits before loading a local build.
   Check modified words, replaced mappings, stale modules, branches, refused
   slots and per-instruction retirement against the interpreted base. Reuse
   the seeded comparisons and replay with compiled code once step 5 lands.
7. **Public trial.** Join the previous paths in Required or a named native
   check. Run the tools' tests and explicitly test the excluded Rust crate
   with its own manifest and lock. Run the real trial described below.
   After it passes from main, agree with both owners on closing their drafts
   as superseded or narrowing them to the remaining research.

### Why isolation comes first for Rust

Both [core](https://github.com/boburning/pinch64/blob/e5fd93812a645f3548783ea5994fdddc93221e07/crates/pinch64-core/build.rs#L34-L75) and
[host](https://github.com/boburning/pinch64/blob/e5fd93812a645f3548783ea5994fdddc93221e07/crates/pinch64-host/build.rs#L24-L60) hash source files.
An unused, comment-only Rust file in either source tree changed the ordinary
headless executable in the [four-build control](https://github.com/boburning/pinch64/issues/2127#issuecomment-8106562156).
The snapshot layout stayed constant. Removing both markers restored the
original bytes. [A's layout filter](https://github.com/boburning/pinch64/blob/b9d06ec7d8b8f1dee7cfacf7cf14e90e3b29ed2c/crates/pinch64-core/build.rs#L46-L58) runs after
the core hash. Keep research sources outside the ordinary fingerprints and
verify what Cargo actually builds. A disabled feature alone is insufficient.

Check three more interactions before porting.

- [Already engaged execution](https://github.com/boburning/pinch64/blob/35781b487da861ce306771c62aa0811cd43d353a/crates/pinch64-core/src/reference.rs#L166-L180) precedes
  the [first engagement checks](https://github.com/boburning/pinch64/blob/35781b487da861ce306771c62aa0811cd43d353a/crates/pinch64-core/src/reference.rs#L303-L311).
  Reject mixed engine use. Keep the exact path's VI equality and budget
  arithmetic. Cover zero-sized [host requests](https://github.com/boburning/pinch64/blob/35781b487da861ce306771c62aa0811cd43d353a/crates/pinch64-host/src/cartridge.rs#L1850-L1915)
  and stop or finish a log before replacing its machine.
- [RSP compilation](https://github.com/boburning/pinch64/blob/35781b487da861ce306771c62aa0811cd43d353a/research/pinch64-hybrid/src/lib.rs#L799-L808) currently depends on the
  CPU preparer. Extract the root and decoder it needs. Remove the
  `learned_rsp` to `expect_program` handoff to the ordinary compiler.
  The hybrid manifest enables core's `native-rsp` independently of host's.
- Start on a compatible Linux x86-64-v2 host. The [function compiler](https://github.com/boburning/pinch64/blob/35781b487da861ce306771c62aa0811cd43d353a/research/pinch64-hybrid/src/native.rs#L30-L43)
  uses clang with contraction disabled and the [loader](https://github.com/boburning/pinch64/blob/35781b487da861ce306771c62aa0811cd43d353a/research/pinch64-hybrid/src/cache.rs#L42-L56)
  opens local shared objects. Keep those requirements off ordinary builds.

## Public trial acceptance

Build a public cartridge from authored guest code and the existing
[libdragon fixture](../../crates/pinch64-core/tests/fixtures/README.md#libdragon-ipl3-production-image).
Generate its symbol map and plan locally. Keep images, maps, routes, logs,
identities and modules out of Git. Exercise the real CLI with a fixed workload,
an isolated environment and fresh output. A stub checks the verdict only.
The [reported public attempt](https://github.com/boburning/pinch64/pull/2040#issuecomment-8106212855)
reached 5.4% compiled and missed both compiled execution checks.

[The trial](https://github.com/boburning/pinch64/blob/35781b487da861ce306771c62aa0811cd43d353a/research/pinch64-hybrid/tools/native_trial.py#L194-L225) compares an
interpreted CPU with a compiled one, both on the coarse base with Cranelift RSP.
Check both reported contracts against the request. Defaults are 100% drawing,
3 half ticks per RSP word, 44 instructions per instruction or data fill and
4 quarter ticks per CPU instruction. Clear unrelated picture and runtime
switches and use stable replay counters in place of parsing Rust debug text.

Preserve [all nine conditions](https://github.com/boburning/pinch64/blob/35781b487da861ce306771c62aa0811cd43d353a/research/pinch64-hybrid/tools/native_trial.py#L117-L141).
Both live runs must succeed, a nonempty final state digest must agree, the
complete reports must agree, and retired and fault counts must agree with
the recording. Replay must succeed with at least one checkpoint, its native
counter must exceed its interpreted counter, and the recording must have
one start. The four parts (compiled, stepped inside, stepped outside,
interpreted) must sum to a positive retirement count. Live compiled share
must reach 95% without rounding. Keep the unlogged timing control separate.

Exact-machine regressions and speed require separate evidence. [#1896](https://github.com/boburning/pinch64/issues/1896),
D23, D30 and the owner's timing decision still govern adoption. No player
change, kit, catalogue, new ordinary CPU unit or beta gate follows from this work.

## Path inventory

Each row classifies the **draft delta** only. AB means both A and B changed
those files. Directories start at the repository root (`.`), with `core`,
`native`, `host`, `headless`, `player` and `slint` short for
`crates/pinch64-<name>`, and `hybrid` for `research/pinch64-hybrid`.
For mixed files the last column separates what to extract from what to omit.

### Land as is

| Source | Directory | Files | Disposition |
| --- | --- | --- | --- |
| B | `hybrid/tools` | `native_plan.py`, `test_native_plan.py` | Use main's existing `tools/bench/map_share.py` reader. Add coverage beside the two tests and wire them into CI. |
| A | `hybrid/tests/image` | `mod.rs` | The small synthetic guest builder uses the existing public libdragon IPL3 fixture. Bring it with its first test. |

### Rework first

| Source | Directory | Files | Disposition |
| --- | --- | --- | --- |
| A | `.` | `Cargo.lock`, `Cargo.toml` | Keep a separate research build. Resolve the lock against current main and verify the ordinary dependency graph. |
| A | `crates` | `pinch64-core/Cargo.toml`, `pinch64-headless/Cargo.toml`, `pinch64-host/Cargo.toml` | Require explicit headless opt-in. Keep feature propagation out of ordinary core, host and player builds. |
| A | `hybrid` | `Cargo.lock`, `Cargo.toml` | Resolve the excluded crate independently. Check which crate actually enables `native-rsp`. |
| AB | `hybrid` | `README.md`, `build.rs` | Keep the declared contract and C build with their tests. Strip unrelated switches and update supported host and CLI instructions. |
| A | `core/src` | `lib.rs` | Expose only the research entry points and required RSP operations in the isolated build. |
| AB | `core/src` | `machine.rs`, `reference/flat.rs` | Keep instance-owned state, takeover, time accounting and engine handoff. Add bus state with replay. Drop background preparation for the ordinary machine. |
| AB | `core/src` | `reference.rs` | Separate engagement, mapping, CPU fallback and logging. Keep main's exact dispatch, loads and stores. |
| AB | `core/src` | `cop0.rs`, `diagnostic.rs` | Keep timer passage and explicit log boundaries, then COP0 replay inputs. Test stop, restart and restore. |
| A | `core/src` | `cop1.rs`, `dcache.rs`, `m1/ai.rs` | Isolate COP1 access, transfer of dirty lines and the next audio edge. Cover pending work across takeover. |
| AB | `core/src` | `dp.rs`, `hidden_rdram.rs` | Keep guarded access, DPC timing and outside writes. Separate drawing cost from recording and test each. |
| A | `core/src` | `dp/intake.rs`, `rdp_footprint.rs` | Retain intake history and output hazards for the coarse engine. Check deferred reads and retries. |
| B | `core/src/dp` | `raster.rs`, `texture.rs` | Keep the declared drawing percentage only inside the coarse contract. Preserve exact costs and fill timing. |
| A | `core/src` | `vi.rs` | Confine late fields and budget overshoot to the coarse path. Preserve exact deadlines. |
| A | `core/src` | `rsp.rs`, `rsp_divider.rs`, `rsp_vector.rs`, `sp_dma.rs`, `sp_memory.rs` | Extract RSP state, divider, vector and memory access and the declared DMA model. Verify IMEM changes and pending transfers. |
| A | `core/src/rsp` | `blocks.rs` | Keep `word_operations` for the research compiler. Leave exact block planning and the background queue alone. |
| B | `core/src` | `reference/flat/bus.rs`, `reference/flat/replay.rs`, `tlb.rs` | Port recording, CPU/RAM replay and TLB inputs after the contract. Bind logs to the right schema. |
| B | `core/src` | `retire_record.rs` | Move the coarse retirement notes alongside the implementation when its counts are checked. |
| AB | `host/src` | `cartridge.rs` | Own engine selection, request bounds and log lifetime per cartridge session. Check reset and zero budget. |
| B | `headless/src` | `main.rs` | Expose build and replay subcommands only with the feature. |
| AB | `headless/src` | `run.rs` | Keep selection, contract reports, log and share output. Drop picture experiments and unrelated timing controls. |
| A | `native/src` | `rsp.rs`, `rsp/file.rs`, `rsp/region.rs`, `rsp/vectors.rs`, `rsp/vectors/clip.rs` | Isolate the Cranelift region compiler and its file, vector and flag lowering from ordinary `native-rsp` code. |
| AB | `hybrid/csrc` | `interp.c`, `sem.h` | Keep CPU fallback and timing. Reconcile the Rust/C context, observed variant and AOT dispatch. Strip adaptive CPU compilation and widening. |
| A | `hybrid/csrc` | `rsp.h`, `rsp_interp.c` | Keep the live IMEM interpreter and helper semantics. Check target instructions, C layout and compiler flags. |
| B | `hybrid/csrc` | `native.h`, `observed.c` | Take the observation shim with retirement checks and the function helpers with the ahead-of-time compiler. |
| AB | `hybrid/src` | `lib.rs` | Split the engine, callbacks, counters and options by consumer. Avoid process-wide selection and state. |
| A | `hybrid/src` | `cache.rs`, `prepare.rs` | Extract module loading, the cache root and installed code ownership. Omit the CPU preparation worker. |
| AB | `hybrid/src` | `region.rs` | Keep decode and emission helpers used by whole functions. Drop discovery of hot CPU regions. |
| A | `hybrid/src` | `rsp.rs`, `rsp_blocks.rs`, `rsp_code.rs` | Keep the RSP bridge, word actions and Cranelift code. Untie them from CPU preparation, learned-program handoff and pacing probes. |
| B | `hybrid/src` | `bus.rs` | Pair recording identity with complete replay. Require the independent identity in the trial. |
| B | `hybrid/src` | `native.rs`, `share.rs` | Compile whole mapped functions with guest-word guards and account for every retirement. Verify module reuse and refusal. |
| AB | `hybrid/tests` | `host.rs`, `machine.rs`, `semantics.rs` | Keep host timing, continuation, fallback and reference comparisons. Split off adaptive CPU and automatic switching cases. |
| A | `hybrid/tests` | `polls.rs`, `rsp.rs` | Retain word budgets, poll and compiled RSP comparisons. Run with compilation withheld as a control. |
| B | `hybrid/tests` | `image/replaying.rs`, `image/switching.rs`, `replay.rs`, `replay_inputs.rs`, `retire.rs` | Bring log inputs, switching guest, replay and retirement checks with their respective paths. Keep malformed and changed-log controls. |
| B | `hybrid/tests` | `functions.rs`, `native_fuzz.rs` | Keep end-to-end function and seeded differential tests. Exercise partial coverage, refused slots and changed code. |
| B | `hybrid/tools` | `native_trial.py`, `test_native_trial.py` | Keep the verdict and stub tests. Isolate the environment, replace diagnostic parsing and add a real public run. |

### Leave behind

| Source | Directory | Files | Disposition |
| --- | --- | --- | --- |
| A | `core` | `build.rs` | The layout filter targets the draft's source arrangement. It cannot preserve the ordinary source fingerprint. |
| A | `core/src/rsp/blocks` | `background.rs`, `tests.rs`, `tests/background.rs` | Background compilation of ordinary RSP blocks and its tests serve a different path. |
| A | `player` | `Cargo.toml`, `examples/play_script.rs`, `src/lib.rs`, `src/measure.rs`, `src/player.rs`, `src/player/progress_tests.rs`, `src/player/readback.rs`, `src/states.rs` | Exclude the entire player delta, including scripted play, measurement, readback and saved progress hooks. |
| A | `slint` | `Cargo.toml`, `src/startup.rs` | Exclude test player features and startup changes. |
| A | `hybrid` | `examples/rsp_kernel.rs`, `src/auto.rs`, `src/shape.rs`, `tests/wide.rs` | The kernel benchmark, automatic switching, picture reshaping and widening tests serve other experiments. |
| AB | `hybrid/src` | `wide.rs` | Exclude widening signatures and their later adjustment. |
