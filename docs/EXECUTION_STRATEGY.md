# Generalized whole-game execution

Research and strategy assessment, December 13, 2026. The source audit uses
[Pinch64 `bcc417fb`](https://github.com/boburning/pinch64/tree/bcc417fbad6a9c75500ec18b47089273c8d63356).
Later deliveries retain their own evidence. [D29](DECISIONS.md#d29-delivery-boundaries)
owns the strategic objective; [Architecture](ARCHITECTURE.md#memory-code-and-execution)
owns execution contracts, [Testing](TESTING.md#whole-game-execution-qualification)
owns qualification, and the [implementation plan](IMPLEMENTATION_PLAN.md#generalized-whole-game-progression)
and existing issues own delivery. This assessment does not establish new game,
host or performance support.

The [December 23 status](IMPLEMENTATION_PLAN.md#december-23-status) sets the
current work under [D33](DECISIONS.md#d33-delivery-boundaries). E21 and the parallel
base runtime gate are headless research only, apart from the [December 26 amendment](DECISIONS.md#december-26-committed-direction).
The gate passed on December 28, and [D34](DECISIONS.md#d34-delivery-boundaries) makes the base runtime
the first beta's standalone default once its conditions are met. E20's December 20–22 checkpoints
closed as superseded, not as passed. Its comparisons below retain their original scope.

## Feasibility and intended outcome

Make increasingly automated whole-game recompilation and native execution a
first-class long-term objective. A user supplies an original ROM; Pinch64 runs
it through the best qualified combination of interpretation, compilation and
optional program knowledge. Players must not need to supply a decompilation,
symbols or manual annotations, or manage separately maintained native ports.
Validated imported, shipped and learned facts may assist preparation; record
their manual cost and separate them from behavioral patches. Improve execution
while preserving the intended game experience under the declared contract.
Bounded preparation was part of E20; library-wide closure and standalone
exports remain later capabilities. None adds a PC beta requirement.

**Generalized mixed execution is a credible engineering direction. Automatic,
complete, compiled-only conversion of every ROM, revision and modification is
not demonstrated by the reviewed projects or by Pinch64.** Existing emulators
demonstrate dynamic discovery, native translation and fallback; curated ports
demonstrate extensive preparation and native services. Combining those mechanisms
under declared, independently qualified contracts is the work. Machine-equivalent
engines retain faithful timing, visibility and continuation. A service-replacing
runtime needs its own behavior, state and feature evidence. No single compiler
supplies that qualification.

Incomplete knowledge must preserve ordinary supported launch. Inside a running
session, fallback must share that runtime's declared memory and service contract;
handoff to the exact emulator needs separate state-conversion evidence. A useful
platform may always interpret cold, unusual or modified code. Compiling that
last fraction can cost more startup time, memory, energy
and maintenance than it saves. Optimize complete workloads and the player
experience, not an instruction percentage.

Three claims need particular care:

- A game completing through mixed execution is a whole-game compatibility
  result for its tested revision, modes and host. It does not prove complete
  code discovery or that all instructions ran natively.
- Running with runtime compilation disabled can still use an interpreter.
  It is useful on restricted hosts, but does not mean compiled-only execution.
- A locally generated standalone package may include the shared machine,
  renderer and fallback. Packaging is independent of whether every reachable
  instruction has been compiled.

## Comparative evidence

The following are source/documentation findings, not reproduced performance
measurements. Pinch64 recommendations are inferences from them. Pinned source
links identify inspected implementations; dated reports retain their historical
scope. [Existing ecosystem research](ECOSYSTEM.md) contains earlier comparisons
and Pinch64 experiments, including rejected optimizations that remain relevant.

| Prior art | Demonstrated mechanism and useful lesson | Limit on transferring the result |
| --- | --- | --- |
| [N64Recomp](https://github.com/N64Recomp/N64Recomp/tree/598ce2080004a5672d604dceadbda436045307b7) | Translates identified functions to C, including delay slots, supported jump tables, indirect dispatch and supplied relocation information. [RSP source](https://github.com/N64Recomp/N64Recomp/blob/598ce2080004a5672d604dceadbda436045307b7/RSPRecomp/src/rsp_recomp.cpp) supports configured overlay permutations and continuation. | Function/section/relocation knowledge and compiler patterns constrain preparation. Its README's ELF-only and no-RSP-overlay descriptions lag the inspected implementation; do not turn those descriptions into current capability claims. |
| [N64ModernRuntime](https://github.com/N64Recomp/N64ModernRuntime/tree/e4342ae030a9d94aa97a81aafd3368ed7daa74df) | Replaces libultra facilities such as threads, queues, timers, VI and RSP task handling; bridges translated code, overlays, ROM access and saves. | Service replacement changes what is executed. Its success for ports does not qualify equivalent N64 hardware effects, scheduler behavior or ordinary-machine snapshots. |
| [Zelda 64: Recompiled configuration](https://github.com/Zelda64Recomp/Zelda64Recomp/blob/b65c482ed672258eb684ab94a4e8c8aa662615ee/us.rev1.toml) | A practical prepared-game workflow uses a decompressed ROM, symbol file, relocatable sections, stubs and patches. [Audio microcode configuration](https://github.com/Zelda64Recomp/Zelda64Recomp/blob/b65c482ed672258eb684ab94a4e8c8aa662615ee/aspMain.us.rev1.toml) supplies extra indirect targets. | Supplying a ROM to an already prepared port differs from automatically preparing an arbitrary ROM. RCP timeout and other title-specific adjustments cannot silently enter Pinch64's faithful path. |
| [Gopher64 CPU/cache](https://github.com/gopher64/gopher64/blob/be57a6cc83333660bb93b33a5dd257353e267528/src/device/cache.rs) and [RSP](https://github.com/gopher64/gopher64/blob/be57a6cc83333660bb93b33a5dd257353e267528/src/device/rsp_cpu.rs) | Cached decoded CPU handlers and predecoded/SIMD-backed RSP interpretation offer a smaller portable acceleration route. Guest I-cache words remain distinct from backing RAM. | This implementation is not a CPU/RSP JIT example. Its choices do not overturn Pinch64's measured predecode regressions or establish a speed advantage here. |
| [Mupen64Plus dynarec design](https://github.com/mupen64plus/mupen64plus-core/blob/master/doc/new_dynarec.mediawiki) | Historical design documents blocks, register allocation, direct/indirect dispatch, bounded cache management, virtual lookup and physical invalidation dependencies. | Historical write-triggered invalidation and ignored guest CACHE behavior are compatibility choices, not an independent instruction-visibility oracle. |
| [simple64](https://github.com/simple64/simple64) | Combines established Mupen64Plus, paraLLEl-RDP and paraLLEl-RSP components. Fixed internal component choices can retain upstream-friendly boundaries. | The archived project supplies integration lessons, not a new execution technique or a reason to add a public plugin framework. |
| [ares CPU](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/recompiler.cpp) and [RSP](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/rsp/recompiler.cpp) | Shares architectural state, specializes on relevant context, checks instruction visibility and retains precise fallback. RSP reuse includes IMEM, entry and pipeline context. | Those contracts need N64-specific qualification in Pinch64. Deferred state materialization does not authorize batching past a DMA or other memory observer. |
| [Project64 recompiler](https://github.com/project64/project64/blob/0cb25d1130a5ab4fa0754df2d05ef3a15f8c795c/Source/Project64-core/N64System/Recompiler/Recompiler.cpp) | Virtual/physical lookup variants, code validation, TLB-related invalidation and synchronized CPU comparisons are concrete debugging and lifetime precedents. | Comparing execution implementations can locate divergence but cannot prove that shared assumptions match hardware. Host-specific emitters have a continuing maintenance cost. |
| [Dolphin cached interpreter](https://github.com/dolphin-emu/dolphin/blob/master/Source/Core/Core/PowerPC/CachedInterpreter/CachedInterpreter.h) and [JITIL retirement](https://dolphin-emu.org/blog/2017/06/03/dolphin-progress-report-may-2017/) | Several execution paths can coexist; an IR-based backend was removed when it failed to earn its performance, compatibility and maintenance cost. | PowerPC assumptions do not transfer to R4300 timing or delay slots. More compiler infrastructure is not intrinsically better. |
| [PPSSPP IR execution](https://www.ppsspp.org/docs/development/developer-tools/) and [2.0 release](https://www.ppsspp.org/news/release-2.0/) | An optimized MIPS IR serves interpretation and native targets; 2.0 retired older JIT implementations. | PSP MIPS, VFPU and OS behavior differ from R4300/RSP and the N64 hardware model. Upstream performance reports are not Pinch64 measurements. |
| [RPCS3 configuration](https://github.com/RPCS3/rpcs3/blob/master/rpcs3/Emu/system_config.h) | Separate PPU/SPU compilation, cache, block-size, verification and accuracy controls illustrate distinct processor qualification. | PS3 executable metadata and Cell concurrency differ. The older wiki's proposed shared LLVM-generator interpreter must not be presented as a verified current implementation. |
| [QEMU TCG](https://www.qemu.org/docs/master/devel/tcg.html) | Context-keyed blocks, mandatory event exits, direct-link retirement, software MMU helpers and precise fault reconstruction are established DBT mechanisms. | Generic translation supplies no N64 cache, floating-point or RCP timing truth. Copy contracts selectively, not QEMU's machine assumptions. |
| [FEX AOT IR](https://skmp.dev/blog/fex-aotir/) and [2026 cache work](https://fex-emu.com/FEX-2601/) | Persisting IR and native objects are distinct choices; preparation exchanges time and storage for later compilation savings. | ELF symbols/unwind data provide discovery information an opaque ROM may lack. Historical single-workload results do not predict N64 cost or coverage. |

### Reuse inputs for the prepared-runtime proof

The December 20 ecosystem review broadened the candidate set for E20 without
selecting another production stack. [N64Recomp](https://github.com/N64Recomp/N64Recomp)
and [N64ModernRuntime](https://github.com/N64Recomp/N64ModernRuntime) are translator
and native-service integration candidates. [N64Recomp-X's analyzer](https://github.com/TechProGabe/N64Recomp-X/blob/main/docs/analyzer.md)
and [game inputs](https://github.com/TechProGabe/N64Recomp-X/blob/main/games/README.md)
provide concrete discovery/learning research: a ROM-only player workflow can
still depend on shipped facts and behavioral patches. Measure those separately;
its Xbox runtime and author-reported compatibility are not PC qualification.

[Killer Instinct Gold's state design](https://github.com/geno55/kigold-recomp/blob/main/docs/technical.md)
and [DKR-R's versioned architecture](https://github.com/ThatGuyMcd/DKR-R/blob/Version1.0.21/docs/ARCHITECTURE.md)
are inputs for native state and replay planning, with title/build-specific
assumptions. They neither make checkpoints impossible nor qualify them for
Pinch64. [World Driver Championship's BOSS translation](https://github.com/alondero/worlddriverchampionship-recomp/blob/main/src/boss_rsp.cpp)
and [renderer boundary](https://github.com/alondero/worlddriverchampionship-recomp/blob/main/src/renderer.cpp)
are examples to inspect when evaluating RSP-to-RDP integration. Reusing a CPU
translator does not require changing Pinch64's renderer or frontend. Inspect the
actual incorporated revisions, licensing, build cost and consumed interfaces.

## Execution techniques and disposition

These techniques are complementary choices. No row is an obligation to implement
a separate engine. CPU and RSP semantic operations remain distinct.

| Technique | Appropriate use | Recommendation and condition |
| --- | --- | --- |
| Reference interpretation | Correctness diagnosis, cold/uncovered instructions, restricted hosts, fallback | Permanent capability; continue independent conformance and ordinary performance work. |
| Cached or optimized IR interpretation | Reduce decode/dispatch without executable memory | Compare only against a measured decode/dispatch cost. Reuse semantic facts and honor fetch visibility; retain existing negative experiments. |
| Dynamic recompilation / DBT | Discover actual code and compile under current mapping/mode | Retain the qualified ordinary-machine path and exact exits. Its CPU speed campaign is [parked](#native-cpu-speed-parked); broader coverage alone did not pay for entry. A changed runtime was evaluated separately in E20. |
| Static/AOT recompilation | Prepare justified executable candidates before demand | M3-09 produces ordinary-machine guarded translations; E20 allowed an established translator under a declared runtime contract. Count preparation and manual facts, and qualify unprepared targets. Source recovery is not a player prerequisite. |
| Hybrid static/dynamic execution | Combine static candidates, runtime discovery and fallback | Historical E20 composition. Share knowledge and suitable product services; qualify native/interpreted transitions within the selected runtime without requiring the existing machine's live layout. |
| Persistent compiled-code reuse | Avoid repeated compilation across launches | E12 experiment after relevant lifetime qualification; adopt only with worthwhile cold/warm or frame-tail benefit and bounded storage/trust costs. |
| Tiered compilation | Cheap first execution, deeper optimization of repeatedly costly code | Prototype when a profile shows enough reusable hot work. Keep publication/cancellation safe; no general tier scheduler before a consumer. |
| Guest profile-guided optimization | Select hot regions, likely paths and preparation order | Profiles guide effort and guarded speculation; they never prove unseen paths impossible. Keep host Rust PGO, already documented in the benchmark guide, a separate measurement. |
| Blocks | Arbitrary valid entries with cheap discovery and precise dispatch | Natural generalization candidate; check cost against the existing loop path. |
| Traces and regions | Reduce dispatch/materialization across observed hot paths | Guard assumptions and retain side exits, exceptions and intermediate memory observers. Reconstruct exact partial guest continuation. |
| Functions / interprocedural optimization | Inline or optimize proved compatible calls and memory effects | Optional knowledge. Guest calls need not be well-nested host calls; interior entries, exceptions and indirect returns remain valid. |
| Whole-program optimization | Offline optimization when code and effects are sufficiently constrained | Later scoped experiment; large code coverage alone does not prove call targets, aliasing, effects or closed discovery. |
| RSP recompilation | Accelerate measured scalar/vector microcode costs | Block compiler under #32, default in x86-64 player builds ([RSP block compilation](#rsp-block-compilation)). Keep accumulators/flags, DMA, IMEM lifetime, status and CPU/RSP clocks exact. Unknown/custom microcode keeps generic low-level execution. |
| Native routine/service replacement | Remove emulated work with independently qualified effects | D30/E17/E18 retain their scope; E20 tested a reusable prepared runtime independently. Recognition alone cannot authorize replacement, and prior authored experiments do not prove full runtime benefit. |
| Decompilation-assisted analysis | Improve symbols, control-flow hypotheses, relocation and diagnostics | Optional, revision-scoped evidence. Do not require source recovery or port build systems during normal play. |
| Copy-and-patch, alternate IR/backend, bounded proof | Resolve demonstrated compiler latency, footprint or transformation uncertainty | Keep D11/D12/D15 experiments conditional; reject a permanent second stack without net benefit. |

### Compiler scheduling and promotion

E19 separates **when to compile** from **how much to optimize**. The
[Tetris 64 intervals](https://github.com/boburning/pinch64/issues/2#issuecomment-7735245778)
with compilation stopped retained 3.87% generated CPU coverage versus 64.03%
on demand at requests 601–628, but 74.24% versus 75.27% at 917–949.
Coverage alone cannot attribute an audio gap to compilation.

First correlate compile spans, ordinary fallback and first use with missed
presentation deadlines and audio gaps. Use the authored phase change and a
paced player route. Stop if neither compilation stalls nor frequently reused
expensive blocks justify the work. For a demonstrated cost, compare only
applicable variants against synchronous demand under equal resource limits:

- Queue initial compilation and run ordinary code while waiting.
- Compile a cheap first version synchronously and promote hot blocks in the
  background. Compare promotion of current blocks and a synchronous control
  at the same optimization settings to isolate scheduling from code quality.
- If E14 observations exist, compare preparation separately. Require neither
  persistent artifacts nor a general tier manager.

Bound queued inputs, outstanding work, code bytes and worker CPU. Deduplicate
requests. Force queue saturation, worker failure, cancellation, reset, restore
and a mapping or visible-code change between capture and publication. Use
immutable inputs and revalidate at publication and entry. Reject obsolete
results, keep active code alive and continue safely without a worker.
Compare guest observations across forced completion orders.

Record first usable output, median/p95/p99 and worst frame intervals, sustained
guest speed, audio underruns, CPU and peak memory. Count requests, queue waits,
duplicate, stale and never-used work, compilation time and actual retirements
per tier. Repeat cold and warm on a held-out scene and a constrained host
before generalizing. Keep the simpler baseline unless gains survive fallback
and contention within predeclared player budgets. Qualify Steam Deck separately.

### Compiler choice

E20 allowed reuse of an established translator/runtime integration to test its changed
execution premise. This was a bounded research candidate, not adoption of another
permanent production compiler. The following comparisons concern improving
ordinary-machine code generation under the same effects and helpers.

[Cranelift](https://cranelift.dev/) supports both JIT and AOT; its
[object module](https://docs.rs/cranelift-object/latest/cranelift_object/struct.ObjectModule.html)
can emit object files. Retain it as the production starting backend. Improving
which guest work is eligible, its memory/event helpers and its entry/exit costs
can matter more than replacing instruction selection. Keep guest operations and
effects outside CLIF-specific definitions without inventing another general IR.

[LLVM ORC](https://llvm.org/docs/ORCv2.html) and
[ThinLTO](https://clang.llvm.org/docs/ThinLTO.html) provide credible alternatives
for lazy compilation and deeper cross-module optimization. Trial them only for
a measured limitation, using the same region, effects, helpers and guest work.
Include compilation, guard/materialization cost, binary size, memory, deployment
and maintenance. A successful optional offline tier need not become the default
interactive compiler. MLIR is not a prerequisite to using LLVM; add it only if a
specific representation or transformation earns its cost. No backend change is
justified by the desire for AOT alone.

### RSP block compilation

[#32](https://github.com/boburning/pinch64/issues/32) evaluates RSP
compilation on the same Cranelift crate as the CPU loops (`pinch64-native`,
module `rsp`). The `native-rsp` feature is on by default in the desktop,
libretro and standalone player builds. Headless enables it only through
its own feature, even when a workspace build unifies it into the host, so reference
runs interpret unless asked. Blocks run by default only on x86-64:
retail runs measured them on Windows x86-64, and other x86-64 hosts rely on
the differential and session tests. `PINCH64_NATIVE_RSP` set to exactly `0` or
`1` overrides the default. Guest behavior is the same either way.

- **Scope.** A block starts at a PC with no pending delay slot. It runs
  straight-line local words and may end with one branch or jump and its delay
  slot. Prepared straight-line regions covered only about 4.5% of SM64
  local RSP clocks ([#32](https://github.com/boburning/pinch64/issues/32#issuecomment-7626879641)),
  so coverage must grow through control flow and vector work. Scalar ALU
  work, DMEM loads and stores, branch decisions, links and register
  targets run as generated code. A plain J needs only the block exit.
  The first plan calls the core for vector compute, LWC2, SWC2 and COP2
  moves, passing or receiving live scalar values. Vector compute can
  start a block immediately after another block in the same local
  window. This covers loops that jump back to vector work. At a new
  window or after falling back to the interpreter, vector runs keep
  their batching path so short windows do not compile many overlapping
  suffixes. A vector run charges each word's vector-register wait and
  stops before a word that would pair with the scalar word after it.
  COP0 cannot start a block. Inside one, including its delay slot, a
  canonical MFC0 from SP_STATUS reads a scalar input to generated
  code. A block stops before other COP0 moves, BREAK, a refused word or a
  branch whose delay slot it cannot carry. The interpreter runs that word.
- **Timing.** Blocks run only in local windows (`Rsp::run_local_clocks`),
  where the CPU and devices cannot observe intermediate changes. The
  [local window](../crates/pinch64-core/src/reference/rsp_lead.rs) excludes
  active DMA and single step and ends before a status change. Sample
  SP_STATUS once at entry to a chain of blocks. A CPU write during a lead
  discards future issues before applying the write. The next chain samples
  again, even if it reuses the same code. At build time the block runs the
  RSP pipeline model over its words from its entry pipeline, pairing
  words as ordinary issue does. This gives its exact clock count and its
  exit pipeline for each branch outcome. The block also keeps the word
  after a sequential exit, which decides whether its last word pairs. A
  block never ends inside a pair.
  Cache the next PC for each outcome except a register jump, which
  uses the target captured before the slot. Both entries for an
  unconditional jump include the taken-slot wait.
  A block runs only when all its clocks fit in the window. Otherwise the
  interpreter clocks the words one at a time.
- **Code lifetime.** The cache keys a block by entry PC, entry pipeline, the
  IMEM words it covers and the words that stopped it, so microcode swaps keep
  the blocks of each program. A block runs only while IMEM still holds those
  words. Every IMEM write, IMEM DMA beat and restore gives SP memory a new
  generation, so an entry compares its words again only after IMEM may have
  changed. Within one local window the runner can follow the most
  recently matched entry at the next PC directly. Its IMEM generation
  and entry pipeline must still match, its code must be ready and its
  entire clock cost must fit. Otherwise the local clock loop resumes
  with the exact PC and pipeline at the last block boundary.
  Pipeline variants share code, compiled the first time a block fits
  in a window. Past a fixed bound the cache drops all code.
  Count runs per plan and add their host work to the totals before
  replacement or eviction. Inspection includes all resident plans.
  Committed issue counts still follow execution and lead rollback.
- **Hot vector work.** The 2,048th run of the same code at the same PC
  can replace the handler plan with one that generates LBV, LSV, LLV,
  LDV and the corresponding stores directly. On x86-64 with SSSE3 and
  little-endian AArch64, the plan can also generate LQV, SQV, LRV, LPV and LUV.
  MFC2 and MTC2 can use live lanes on x86-64 even without SSSE3 and on
  little-endian AArch64. On both targets the same plan can generate
  CFC2, VMUDL/M/N/H, VMADL/M/N/H, VMULF, VMACF, VADD, VSUB,
  VADDC, VSUBC, VLT, VEQ, VNE, VGE, VCL, VCH, VCR, VMRG, VAND, VNAND, VOR, VNOR,
  VXOR, VNXOR, VMOV and VSAR.
  CTC2 still calls the core. RSP blocks remain opt-in on AArch64.
  Building larger code for seldom-used sequences can cost more than it saves.
  The threshold counts actual host runs, including discarded leads.
  Recompilation is synchronous after the usual IMEM and timing checks.
  A rejected promotion leaves the original plan callable. A lowering
  error affects only that plan. If the host refuses code allocation or
  finalization, the machine stops building new RSP entries and promoting
  plans. Existing entries still require matching IMEM, pipeline and clock
  budget. The interpreter handles misses. Clearing the cache or restoring
  guest state leaves [the refusal](TESTING.md#rsp-issue-attribution) in effect.
  Only one plan per key remains in the cache. No host code or counter is saved.
  Generated code borrows the scalar registers, DMEM, vector registers
  and accumulator plus VCO, VCC and VCE for one call. VMULF rounds the doubled
  signed product. VMACF adds the doubled product without rounding.
  Both keep the raw 48-bit result and saturate only the signed destination.
  VMULU and VMACU still call the core. VADDC and VSUBC write the
  wrapping result to the destination and low slice. Keep carry or
  borrow and the VSUBC nonzero bits as lane masks until VCO must be
  packed. VADD and VSUB consume the incoming low bits, keep the wrapping
  low slice, saturate the destination and clear VCO. A chain of sums
  needs at most one flag read. VLT and VGE return the signed minimum
  and maximum. VEQ returns routed VT and VNE returns VS. Ties can
  change the [condition bits](ARCHITECTURE.md#rsp-and-sp) even when
  the selected values coincide. All four clear VCO and write the low
  accumulator. VMRG reads the low VCC byte, preserves both bytes, clears
  VCO and writes the low accumulator.
  VCH can forward five masks to VCL, one per flag byte. VCL updates at
  most one VCC bit per lane, keeping the other half. VCR sets both halves
  with a one's-complement limit. CFC2 packs pending flags without
  consuming them. Only VCO and VCC can yield a negative scalar value.
  Bitwise operations write the result to both the destination and the
  low accumulator. VMOV replaces a single destination lane and all eight
  low accumulator lanes. VSAR can read any pending slice, including the
  upper slices of an earlier product after a new low write. These operations
  preserve the flags and divider.
  Publish pending lane and flag results before returning or calling a
  core handler. A transfer observes
  earlier arithmetic and a partial load preserves untouched bytes.
  Contiguous loads stop at the vector end and stores wrap their source.
  Short transfers wrap DMEM addresses at 4 KiB. LQV and SQV stop at
  the end of the current 16-byte DMEM row, even on the last row.
  LRV reads from the start of that row into the end of the vector.
  The destination starts at byte `16 + element - (address & 15)`.
  A start of 16 or more changes nothing. MFC2 reads a signed halfword
  and wraps its second byte. MTC2 writes only one byte at element 15.
  LPV and LUV read two separately wrapped eight-byte halves, select
  within the combined 16-byte window and replace the entire vector.
  If generated code can access any
  bank after a handler, every handler refreshes the bank
  pointers before returning. The divider stays with the core.
  See the [fixed-point](../tools/bench/README.md#rsp-product-check),
  [fractional](../tools/bench/README.md#rsp-fractional-product-check),
  [sum](../tools/bench/README.md#rsp-sum-check),
  [selection](../tools/bench/README.md#rsp-selection-check),
  [clipping](../tools/bench/README.md#rsp-clipping-check),
  [logic and move](../tools/bench/README.md#rsp-logic-and-move-check),
  [transfer](../tools/bench/README.md#rsp-transfer-check),
  [quad transfer](../tools/bench/README.md#rsp-quad-transfer-check),
  [vector byte](../tools/bench/README.md#rsp-vector-byte-check) and
  [packed load](../tools/bench/README.md#rsp-packed-load-check) checks.
- **Evidence.** A differential test runs generated scalar and vector
  microcode through local windows of random phase and length. It replays
  each program with eligible plans one run from promotion. After every
  window it compares the hashed RSP state and successful issue count
  with the single-word interpreter. The [benchmark](../tools/bench/README.md#compare-rsp-execution)
  separates executed host work from the RSP words that survived local
  run-ahead. On Windows x86-64, blocks made retail gameplay 9–14% faster
  with identical digests
  ([#32](https://github.com/boburning/pinch64/issues/32#issuecomment-7714547195)).
  Before the default changed, 279 retail titles ran 3600 fields with blocks
  off and on, with identical per-request output: the
  [save fixture list](SAVE_FIXTURES.md), earlier #39 problem titles and
  most of the #39 retail set
  ([#1140](https://github.com/boburning/pinch64/pull/1140)). Other host
  architectures need their own retail evidence before their default changes.

### Execution across boundaries

Use the [gameplay priorities](IMPLEMENTATION_PLAN.md#gameplay-efficiency)
to select an expensive transition. Keep the existing machine, timing rules
and ordinary continuation in every trial.

**CPU and RSP scheduling.** Both the [resident CPU path](../crates/pinch64-core/src/reference/resident.rs)
and [native entry](../crates/pinch64-core/src/reference/native.rs) can
refuse work during SP DMA or when the RSP is active without a lead. Measure
time spent stepping after each refusal, useful window lengths and replay
after an early observation. Separate projected idle work from instructions
actually stepped. If the cost is material, test independent cached arithmetic
or whole iterations of an invariant poll up to the next event. Preserve
each DMA beat before a due RSP fetch, including a write that changes the
next instruction. Stop on an uncertain dependency. Compare intermediate
interrupts, interlocks, publication, faults and restored retries with
stepped execution and independently timed cases.

**CPU regions.** Use recurring exits to select a hot path across blocks.
Compare direct links or a larger trace with the same compiler and guards.
Test whether keeping registers live across an edge and guarding common
memory accesses saves more than validation and state reconstruction cost.
A changed instruction view, unknown target, exception or deadline must
return the exact completed prefix. Include first-use compilation, code
size and invalidation in the [transfer trial](#decisions-unresolved-questions-and-next-result).
[D33](DECISIONS.md#d33-delivery-boundaries) freezes the native CPU path.
The [campaign results](#native-cpu-speed-parked) remain on record.

**RSP regions.** [Ready blocks already chain](../crates/pinch64-core/src/rsp/blocks.rs).
If returning to the host between them is expensive, test compiling a hot
pair or loop together. Use observed microcode to select it. Measure SIMD
shuffles, helper calls and vector, flag and accumulator traffic across
edges. Keep live values only while the instruction memory and pipeline
checks hold and the next segment fits the clock budget. Exercise a short
window, changed IMEM, an interrupted lead and unfamiliar microcode. Compare
state and committed issues against single stepping. Keep the portable path
available for every unsupported case.

## Pinch64 architectural assessment

At the audited revision, the shared `Machine`, executable semantic IR, guest
cache model and explicit unfinished operations provide strong foundations.
[The native owner](../crates/pinch64-core/src/reference/native.rs) discovers
bounded loops after observed backedges, validates live instruction words and
uses conservative event/data guards. It is an opt-in accelerator, not a general
whole-program compiler. [The backend](../crates/pinch64-native/src/lib.rs) already
keeps values in SSA and materializes results at exits. A rewrite justified by
an assumed per-instruction full-state spill would address the wrong problem.

The [hot block experiment](../crates/pinch64-core/src/reference/native/block.rs)
extends this approach beyond loop shapes. It counts recurring entry PCs after
completed branch slots and longer stalls, behind the existing accelerators.
The stall check can identify an entry even when a request or a restore
resumes partway through the wait. All outstanding clocks are still due.

In kernel mode, blocks start in cached KSEG0 or in a TLB-mapped 32-bit
segment: the user segment, or KSSEG and KSEG3 without KSEG3's last page,
so that no successor PC passes the top of the address space. Discovery
reads no word outside the entry's segment, except a delay slot, which can
occupy that last page. Their loads and stores use cached KSEG0, which
each access checks against Config K0 because entry checks K0 only for
KSEG0 code, or a valid cached TLB mapping for the current ASID, with
Dirty set for a store. A miss fills its line under the preconditions of a
resident fill: an identity RDRAM map, a dirty victim in RAM, and no
deferred RDP output that stepping would publish before the fill. It uses the
stepping path's line service and timing (`LineTiming`) at the issue tick of
its word. That tick follows from the block's schedule, the pass and the
step's exit position, which generated code passes to each transfer, plus the
fills and COP1 waits earlier in the run. In an alternate span the position
selects that path's own retired words and clocks. A timed fill must issue before the next device service
(`device_deadlines.next`). Runs end before any service other than a VI scanout
read, and apply those reads to the RDRAM row history only at their end, while
stepping applies them when they fall due. A fill whose word retires last stays
owed to the next issue, as after stepping. Each fill must fit the run's
unreserved clocks at its longest service (`MAX_DATA_LINE_STALL`); a repeating
block reserves room per pass for the fill clocks of its previous run. Two cases look past the
block's words in stepping, so the block refuses them: an LW miss whose
successor could be an SW (the Accu64 IRB1 refill), and an SW whose dirty
KSEG0 victim may share the successor's instruction line. Faults and uncached
accesses go to stepping. A TLB write or an ASID change can give a
mapped PC other words, or none, without changing the I-cache. So only a
complete KSEG0 block may skip its word checks while the I-cache view is
unchanged. A mapped block reads every word it will run again through the
live translation and the resident I-cache line at each entry.

Within the [resident interpreter](../crates/pinch64-core/src/reference/resident.rs),
a block miss can use the same entry history without returning to dispatch.
Record the miss here only if the whole wait and another resident entry
fit before the next observation. Leave idle probes, backward edges,
active slots and one-clock slot waits to dispatch. A paused block spends
one pause count. An unpaused block or a visit that would trigger discovery
returns to dispatch with its visit count intact. The next instruction
still needs a live fetch.

Discovery lowers a resident prefix through the shared decoder, including
integer operations, selected COP1 operations and memory accesses whose
addresses depend on earlier loads. A long path can use the backend's full
32-word block capacity. Both spans, including branch slots, share that
budget. An earlier cut can leave the rest of a hot sequence to ordinary
execution until the next eligible entry.

Integer transfers include aligned LD
and SD on cached KSEG0 hits. LWL and LWR can each retire independently.
The handler checks the original byte address and merges only the selected
lanes into the live register. Loading the word sign bit sign-extends the
result. A partial LWR preserves the upper bits. Each successful instruction
counts as one word read. A load returns all 64 bits independently of
the handler's success flag. The synchronous handler checks the live cache
and protection state on every transfer. A refusal leaves that instruction
to ordinary execution.
Generated register values are visible up to the completed prefix. Its timing
record distinguishes elapsed waits from an interlock still owed on exit.

MTC0 Status can retire here when the effective write preserves all bits
except IE and leaves no interrupt ready. Sample the RCP line at entry
even if IE starts clear. The timer, device and RSP bounds and the
exclusion of MMIO keep interrupt sources stable throughout the block.
Recheck the live source before each write. A successful write updates
Status and the full COP0 write latch. Later reads see that Status.
Charge the cartridge wait before the next issue or leave it pending
at an exit. A refused write stays at its own PC, including in a slot.

Discovery and compiled code are local to the native engine. Each site
tracks one PC. An alias during warmup cancels one visit, so a frequent PC
can survive occasional collisions. A different PC must earn its own visits.
Every reuse checks the current instruction view and observation boundaries.

After checking the complete block against the live instruction cache,
the engine can reuse that check for any prefix at the same PC in cached
kernel KSEG0. A shorter check covers only that call. A loop plan,
including a declined plan, can reuse a check for a direct KSEG0 caller
with no separate leaf. Mapped code still needs live translations. A
separate leaf still needs its own instruction and stop checks.

The [instruction cache](../crates/pinch64-core/src/icache.rs) assigns
a host identity on demand. Exact copies can share it. A fill, rollback,
invalidation or tag write discards it before touching the line. Fresh
and deserialized caches start without an identity. Identities never
wrap or enter guest hashes or snapshot bytes. An absent or different
identity requires the ordinary word checks. No identity can waive live
mode, timing, register or data guards.

The block cache charges a slot for each compilation attempt while retries
are possible. Failed plans keep their charges. An instruction mismatch
discards the block immediately but defers returning the slot. Otherwise
changing a single hot word could keep triggering compilation at the
warmup rate even after filling the cache.

Misses denied by capacity or by a resident at the same table index
share one counter. Every 65,536 denials can return at most one slot.
At capacity, return a discarded block's charge first. If none remain,
inspect at most one lap for a cold resident. With spare capacity, scan
only for residents that have blocked a competing PC since their last
inspection. This covers alternating collisions that always end a counter
cycle at the same index.
A block that retired work since its last inspection gets another turn.
Checking a competing resident when returning a discarded charge counts
as an inspection. All these misses still fall back to stepping. No other
block holds a link to released code, and compilation counters include
code that has since left the cache.

On reset or a successful state load in the same cartridge session, the
experimental native CPU paths in the standalone player and libretro keep
only resident blocks that retired work on the previous timeline.
Each keeps its PC and owned code and costs one slot. It must retire work
again to earn a second chance or survive another restart. Warmup counts,
failed attempts, loop plans and execution counters start over. The ordinary
entry and transfer checks still apply, including validation of the current
instruction words. Restored instruction-cache contents can differ from
backing RAM even at the same PC. A rejected state leaves the engine alone.
The cache holds no borrowed guest memory. It stays out of snapshots and
off disk. Opening a new session starts with an empty engine.

If Cranelift fails to allocate code for a CPU loop or block
or returns a finalization error, the engine retains the reason and
stops new CPU compilation for its lifetime. It
never obtains an entry for that code. There is no retry to charge against
the block budget. Validation and lowering errors remain local to the plan.
Previously published code still needs the usual guards. A transient
allocation or finalization failure can reduce coverage until the host creates
a new engine. A restart preserves the failure. The SDL desktop adapter
creates a new engine on reset or state load.
This handles returned errors only. The provider can still panic on some
instruction-cache synchronization failures.

The [headless CPU interval](TESTING.md#measure-a-native-cpu-interval) can
stop compilation on one engine. This decision lasts through restart.
Existing regions and blocks use their normal entry checks. Misses neither
compile nor compete for block slots. Changes to visible instructions still
invalidate stale entries. A cold engine without generated code can go directly
to ordinary execution. This experiment isolates continued use of local
CPU code, including the cost of fallback when the workload changes.
It imports no artifact and leaves the RSP policy independent.

Blocks can also retire MULT, MULTU, MFHI and MFLO. The loop and block
emitters share word-product arithmetic. Block calls borrow the live HI and
LO registers separately from the GPRs. A multiply writes both halves even
when the next transfer refuses or a branch leaves the block. An internal
multiply adds four wait clocks before the next issue. A prefix ending at
the multiply, including a completed branch slot, leaves those clocks due
in the machine. Other HI/LO operations still end discovery.

[COP1 effects](../crates/pinch64-core/src/reference/native/block/floating.rs)
include LWC1, SWC1, LDC1, SDC1, the word, doubleword and control register moves,
binary ADD, SUB, MUL and DIV, the decoded unary moves, sign operations,
square roots and conversions, and single and double comparisons.
A dependent comparison waits for its FPR input and updates the condition
without producing an FPR. With FR clear, odd doubleword transfers use
the even register of the pair. A double comparison with either operand
odd still stops before the operation.
Entry checks usability and takes the current register mode.
Generated code sequences the operations, calculates addresses,
routes GPR inputs and results and chooses exits. Transfers between registers
use no data cache. Arithmetic calls the core's software implementation with
the live FCSR. A trap leaves the destination unchanged and restores the
previous FCSR before ordinary delivery. This includes a faulting CTC1,
whose exception attribution can depend on a subsequent move. The core reserves the
longest allowed waits, charges the actual operand-dependent clocks and
preserves a final result's remaining wait and register dependency.

A block can end with an integer branch and its slot. The backend samples
a dynamic condition before the slot can change either input. It can also
use a constant condition from the shared decoder. The original instruction
still determines the wait for a preceding load in both cases. The
machine owns branch polarity and successor addresses. If a data guard refuses
the slot, the machine publishes the pending delay slot and resumes there,
including exception attribution to the branch. On return to dispatch, a
completed slot offers its successor to the same idle, loop and block paths
as an ordinary slot. A deadline or stop can leave the branch and slot to
ordinary execution.

A terminal non-link branch-likely tests that same predicate before
executing the slot. When untaken, it exits after the decision and
resumes at PC+8. The slot has no effects and does not retire. Its one
discard clock remains due even at a stop on the successor. A taken
branch still owes its slot if a transfer refuses. Neither path repeats
inside generated code.

A terminal BC1F, BC1T or either likely form takes its predicate from
the live FCSR through the synchronous handler. Sample it after earlier
comparisons and before the slot, even if the slot changes the condition.
The same slot, retry and annulment rules apply. These branches do not
repeat or extend the block.

A direct JAL can also end the block. Generated code writes PC+8 to register
31 before the slot, which can read or replace that link. The core uses the
same target calculation as the interpreter, with high bits from the slot PC.
A refused slot retains the link and the pending call target. A prefix ending
before the call leaves the link untouched.

On the main path, discovery continues at a direct callee in the same
segment, cached KSEG0, the mapped user segment or mapped KSSEG and
KSEG3. A call in an alternate span still ends it. Every piece needs live instruction checks. The
callee can precede or overlap the caller. Count the first visit to a stop
PC, and complete the call even if the first callee access refuses. Unlike
a guard, a followed call always offers cuts after its slot and, unless it
is the first word, before the call. A later JR through register 31
continues in the caller after the innermost followed call. Generated code
first compares the live register 31 with that link. On a mismatch the
block exits after the return's slot and resumes at the live link, as a
terminal return would.

An observed loop can combine straight-line register work, JAL, a
read-only leaf returning through JR 31, and the closing ordinary branch.
Include all three slots. The caller and leaf together fit in 32 words,
with at most 20 in the leaf. Only the JAL can write register 31. A path
without loads or divides uses the register loop runner. Each load base
must survive the whole loop, including the work before the call. Count
that work on early exits and use the actual call PC for the link and
target. This local proof requires neither symbols nor a host call stack.

A JR through register 31 with no followed call to return to ends the block.
It uses the live value produced by the
prefix. Only admit a slot proved to preserve register 31, so the value
at exit is also the target sampled before the slot. A refused slot owes
that same target. No call pairing or target alignment is assumed.
A block ending this way needs at least four words, including the return
and slot. This admits short leaves such as a cached COP1 store and
reload. Other blocks still need six words. Other register jumps and
conditional links remain outside this path.

A forward integer branch with a common slot can extend the block along
one successor. A successor is warm when its exact PC has a block or is at
least halfway through warmup. Looking it up counts no visit. After reaching
the threshold without a block, that PC awaits retry. Other edges can also
reach it, so the retry counter cannot rank the two paths.

Prefer a reachable warm fallthrough. Follow a taken target if the decoder
proves the branch taken or only the target is warm and the outcome is
unknown. A prefix shorter than six words can usually continue along a
reachable cold fallthrough. When only the target awaits retry and the
fallthrough is cold, check for a short tail that could not earn a block
by itself. Follow it if the two parts together meet the six-word floor.
The tail must consist of an ordinary non-link integer branch back to the
entry, a register write in its slot and optional register writes before
it. Those writes must be free of overflow checks and memory access.

Once the prefix has six words including the pair, only join a taken target
that starts with an ordinary non-link integer branch back to the block
entry. An unavailable or unsupported first successor word leaves the
branch terminal.

A block can join up to six nonsequential edges in all, counting followed
branches, calls and returns, within one of those segments. Check each
resident piece separately up to the selected prefix. Skipped words neither retire nor limit a pass. A stop
among those words still applies on an exit to the skipped path. Price a slot
interlock against its actual successor.

Generated code tests the saved predicate after the slot and returns on
the other outcome. Each exit records the sequential PC offset of its
last retirement. Apply the corresponding branch decision there, including
when the first target instruction refuses. The slot is then complete
and any exception belongs to the target. Earlier decisions cannot override
a later branch, even after several passes around a loop.

A block whose main path does not repeat can also compile up to four
alternate spans. Each starts on the other side of a main-path decision
whose other successor stays in the same segment. It is discovered like the
main path for at most 16 words, without joins, inner decisions or repeats,
and can end in one terminal branch. A run enters an alternate only with no
stop address, with budget and clocks for the longest path, and with COP1
usable if any span uses it. Otherwise the decision exits as before. Exits
are numbered by position across all spans and record the words their own
path retired. A COP1 result in the decision's slot still interlocks with
the alternate's first word. Entry checks each alternate's words at its own
address.

A block without COP1 operations or a Count read can hold a function
unit instead. Its main path holds up to 64 words, follows unconditional
jumps in its segment, and continues past other direct branches, with the
taken side as an alternate. Likely branches become annulling guards: the
slot runs only on the side that leaves the main path, and the other side
owes the discarded slot's clock. Up to 16 alternates may hold their own
decisions. An alternate that reaches a planned word, or a backward
branch to one, rejoins it. Generated code then adds the rejoining route's
retirements and clocks to runtime adjustments. Each rejoin checks them
against a slack: the instructions left beyond the longest exit position
and half the clocks left after its reservation. Without slack it exits at
the end of its span. A guard may end the main path when its side
continues in an alternate. If discovery finds a rejoin in a block with
COP1 operations or a Count read, it plans that block again without
rejoins, because their timing keys on static exit positions.

When extending a prefix that could already compile, keep exits immediately
before the decision and immediately after its slot. The core can select a
shorter prefix to respect a stop, budget or deadline. Every word in the
selected prefix must still pass the live instruction checks before entry.
Price the possible COP1 waits through that prefix. A joined decision can
still leave an integer prefix available when COP1 is disabled, provided
the selected prefix contains no COP1 operations, including transfers.
Only a complete block may repeat.

A direct branch back to the start of a block can stay in generated code
with a non-COP1 slot. Reserve the first pass and then bound further
passes by retirements and elapsed clocks, including the interlock from
the slot to the first instruction. A Count read at the head samples the
new issue clock each time. Its pass length must be fixed. COP1 slots
still return to dispatch.

Every pass uses the same guarded instructions and stop checks. Each
transfer still checks live data. Charge the wait between passes only
if the next pass retires its first instruction. If that instruction
refuses, the completed slot remains the last producer. Recheck its
successor at the current PC, leaving any interlock due. A final fallthrough
can have a different wait from the loop head. A full pass counter returns
control to dispatch.

General program discovery, persisted program knowledge, persisted native code
and autonomous preparation are not established by this source. Existing
[authored service experiments](https://github.com/boburning/pinch64/pull/792)
already exercise bounded receive substitutions and ordinary continuation;
their whole-machine benefit and broader lifecycle acceptance remain open.

Make three inexpensive directional corrections before implementation hardens:

1. Before adding another loop recognizer, [#3](https://github.com/boburning/pinch64/issues/3)
   and [#10](https://github.com/boburning/pinch64/issues/10) compare an extension
   of the common guarded-block path, with side exits and canonical helpers,
   against the existing specialized and ordinary paths. Use a useful current
   workload and one from a different game engine, withheld from tuning.
   Challenge events, aliases, changed instruction visibility, delay slots and restore; compare
   coverage, compile/dispatch costs and intermediate guest effects. Adopt only
   for lower recurring engineering cost or worthwhile complete-workload benefit.
   Keep each productive recognizer until the common path proves it redundant;
   stop an unsuccessful trial with the existing path and regressions intact.
2. Let bounded in-memory preparation proceed once its actual identity,
   publication and continuation dependencies exist. Persistence is an optional
   experiment, not a technical prerequisite. Include adopted reuse in later
   comparisons; do not duplicate its loader/lifetime owner.
3. Distinguish selecting equivalent execution strategies within the same
   machine from replacing its runtime. D22's prohibition on automatic runtime
   switching remains. It does not prohibit qualified interpretation/JIT tiering.

Preserve D31: persisted machine snapshots are currently bound to a core
build/feature fingerprint, or for the player's own states to a layout fingerprint. Continuing a compatible snapshot with generated
artifacts absent is required; arbitrary cross-build or cross-platform snapshot
portability is not delivered by this strategy.

### Recommended composition and knowledge flow

For ordinary-machine execution, the
[existing contract](ARCHITECTURE.md#shared-compiler-and-code-lifetime)
remains the center. Ordinary dispatch, runtime observations and optional static
analysis produce candidates for one semantic lowering/publication path. The
execution owner validates candidates, compiles eligible work, enters it under
live guards and returns exact continuation to the same machine. Hardware, memory
translation, events and debugging retain their existing owners. CPU and RSP
can share compiler utilities where useful while retaining different operations.

E20 instead declared a [prepared runtime](ARCHITECTURE.md#prepared-native-runtime)
and evaluated useful existing components. Shared content identity, validated
knowledge, diagnostics, tests, saves and suitable host services do not require
one live execution layout or scheduler. The long-term target is one original-ROM
application with reusable preparation and product services. Discovery method,
compilation timing, compiler backend and execution contract are independent
choices: more initial preparation can remove repeated analysis/compilation, but
does not by itself remove runtime entry, memory or scheduling costs. Use known
exact-revision inputs as an integration control when useful, then measure what
ROM analysis and execution learning supply without them. Keep manual descriptions
and behavioral patches visible through the frozen second-workload test.

Start program knowledge with a projection needed by a real diagnostic/compiler
consumer: content identity, executable span or loaded object, source/provenance,
observed entry/edge, relevant mapping/visibility dependencies, and its authority
as hypothesis, observation or validated candidate. Store only what that consumer
uses. An observed indirect target set remains open. Names and library signatures
are hints. Independently qualify transformations and service replacements.

Separate portable analysis/profile data, prepared guest representation, and
host-native artifacts. They have different invalidation and portability needs.
Track original content, transformed executable, loaded instance and native artifact
identity at the consumer boundary; a name or ROM revision alone does not validate
code currently mapped for execution. Preserve the distinction between descriptive
observations/hypotheses, validated executable candidates and behavioral replacements.
Add persistence only when repeated work or multiple consumers justify it; no
metadata server, universal knowledge graph, mandatory trace recorder or public
compiler ABI is required. Share only provenance-cleared non-executable metadata
by default. Ordinary play remains offline.

Compilation policy can use supported host capabilities, observed cost/hotness,
code stability, memory budget and the qualified fidelity envelope. A compiler
worker consumes immutable inputs and revalidates before publication. Profiles
cannot authorize missing effects. Failed preparation, cancellation, memory
pressure or a new target must preserve an available ordinary path. Deep analysis
and expensive preparation stay opt-in until measured budgets justify automation.
Preparation uses temporary outputs, publishes only validated results and releases
gameplay save locks before expensive work. An ordinary launch after rejected
preparation is distinct from fallback inside an active native session.

### Long-term adoption and maintenance

Prove a concrete headless prepared session before extracting common player
interfaces. Share suitable services at session/output boundaries; keep live
execution and memory accesses under each qualified contract's own owners. Validate
the actual RSP/device/renderer bridge early: raw RDP support does not resolve an
`OSTask` interface or the current machine's scheduling and visibility obligations.
Instruction fallback must run genuinely unprepared code and return to native
execution while preserving memory and pending effects; it cannot replace missing
service/device semantics.

After useful gameplay, require the bounded
[continuation proof](TESTING.md#native-continuation-before-adoption) before
substantial production commitment. Freeze reusable continuation machinery with
the runtime and preparation for the different-workload trial. Qualify full
checkpoint/replay/rewind/netplay and other features separately. One host persistence
owner handles ordinary saves; runtime-specific checkpoints and save interchange
remain separate compatibility claims.

Judge generalization across reusable execution, automatic discovery/preparation,
state reconstruction, product integration and ongoing maintenance. Report the
manual effort in each, including title facts encoded as data and compiler/runtime
fork upkeep. Separate cold and known-information controls, learned warm runs,
same-process reuse, persisted reuse, withheld scenes and changed revisions. A
frozen second workload supports the next bounded investment, not a library-wide
support claim. The adoption decision identifies what remains shared and which
engines or compiler forks coexist, converge or retire; it does not precommit to
two engines, a universal IR or a plugin framework. Useful observations, fixes,
knowledge and regressions return to the ordinary product even if a candidate is
rejected. Default-player performance, compatibility and beta delivery continue.

### Preparation across scene changes

This is the ordinary-machine E14/E15 protocol. Its local-observation-first
comparison and same-machine demand baseline were not entry gates for E20, whose
[gameplay and transfer evidence](TESTING.md#prepared-native-gameplay-and-transfer)
compared a declared runtime with the default player on equivalent routes.

The [compiler-stop experiment](https://github.com/boburning/pinch64/issues/3#issuecomment-7734702598)
lost all 17,492,296 generated retirements in the suffix after request 12
on the authored phases case. After request 16, both runs executed the same
13,694,042 generated instructions in the shorter suffix.
Use this diagnostic to locate transitions. Keep demand compilation available
in the ordinary-machine play comparisons under this protocol.

1. Use the existing phase change as a control. Train on one route and withhold
   a later scene or indirect target. Compare fresh demand compilation with
   bounded preparation from prior local observations on fresh engines. Report
   retained same-process code separately. Identify misses that cost time,
   separating new code from guard refusals, evictions and unsupported work.
2. Only for a costly discovery gap, try identifying executable spans after
   DMA, decompression or relocation. Repeat from independent clean starts.
   Record source, loaded generation, mapping, entry and visible instruction
   identity. Keep conflicting, rejected and unknown candidates visible.
   Agreement establishes repeatability only. Prioritize observed costly edges
   over speculative functions. Compare added hints at the same preparation
   budget and count useful, unused, missed and incorrect predictions.
3. Revalidate through normal entry guards. Exercise two images at one address,
   stale I-cache versus RAM, a modified revision, a withheld indirect target,
   a branch crossing a page with its delay slot and restore without hints.
   Reject invalid candidates before execution. Compare precise continuation,
   ordered device effects, scanout, audio and save outcomes with ordinary runs.
4. Freeze before trying a different engine family. Include training and
   validation time, first useful output, transition tail latency, audio gaps,
   actual generated work, fallback, peak memory and manual intervention.
   Retain preparation only for repeatable net benefit within declared budgets
   and unchanged guest results. A failed experiment can still identify a
   useful diagnostic. Defer a shared format until another consumer needs it.

### Learning from misses

For ordinary-machine E15 work, select one recurring expensive fallback from the scene-change trial.
Use a bounded local trace from the last relevant writer to the first visible
fetch. Distinguish ROM offset, PI DMA, CPU copy or generated code, transformed
output, relocation, physical mapping and instruction-cache state where known.
Record unknown links explicitly. A write alone cannot prove fetch visibility.
Keep traces private and out of snapshots, with collection disabled during
ordinary play. Retain the diagnostic only if it explains a miss or saves
investigation time.

For a new indirect target or overlay, resume ordinarily and record the
observed edge. Replay from a clean start, validate the current loaded instance
and try the observation as a hint on another run. Compare fresh demand, local
history and the added inference at equal budgets. Withhold another destination
and change the image at the same address. A stale hint must lose to the live
machine. Never infer complete control flow from successful replay.

Score candidate precision and recall against independently known entries in
the same revision and address space. Keep the answer key out of discovery.
Report unknowns separately when the key is incomplete. Also report executed
work covered, prepared work actually used, cost of bad predictions, manual
input and benefit on the frozen second workload. A higher symbol count alone
cannot justify a new preparation path.

## Technical challenges and research exits

Exact-state, instruction-visibility and continuation requirements below apply
to machine-equivalence claims. A separate runtime must declare how it handles these
challenges, unsupported content and external effects; it inherits no feature
qualification from the ordinary machine.

| Challenge | Credible approach and evidence needed |
| --- | --- |
| Indirect flow and function discovery | Permit entry at any valid guest PC. Use observed/static targets for guarded optimization, with generic dispatch for unseen targets and interior entries. Exercise nonstandard returns and a deliberately withheld target. |
| Compressed/relocated overlays | Identify the executable bytes after loading/transformation, their relocation context and loaded lifetime. Reuse one virtual address with different bytes; static ROM offsets alone cannot authorize entry. |
| Self-modifying code, aliases and caches | Validate the modeled instruction-fetch view, translation/mode and physical dependencies. Test stale I-cache versus changed RAM, cache maintenance, DMA and aliases separately. Do not equate a RAM write with immediate guest instruction visibility. |
| Invalidation and concurrency | Retire stale direct links and in-flight references; cancel or reject obsolete worker results after reset/restore/content change. Keep publication atomic under the existing code owner. |
| Exceptions, interrupts and delay slots | Preserve faulting PC, Cause/BD/EPC, partial effects, annulment and exact exposed stop. A hot path must not cross an unmodeled observer because interrupts happen to be masked. |
| Floating point | Reuse qualified R4300 rounding, NaN, FCSR/exception and register-mode behavior. Host fast-math and reassociation are not default substitutes. Check independent corner cases and relevant intermediate effects. |
| CPU/RSP/RCP synchronization | Account for active DMA and CPU-clocked RSP observations during memory stalls. Compare first divergence and ordering, not just end-state hashes. No universal event quantum is assumed. |
| Custom microcode | Execute generic low-level RSP semantics; use IMEM bytes, entry/pipeline context and DMA visibility for optimized reuse. Recognition may improve execution but cannot become a compatibility prerequisite. |
| Revisions, hacks, cheats and mods | Distinguish original and effective content, transformation provenance and live changed code. Revalidate dependent knowledge/artifacts; new code retains ordinary execution. Enhancements remain explicitly selected behavior. |
| Cross-strategy continuation and saves | Restore compatible canonical state with artifacts/substitutions disabled. Never serialize host code pointers or host stacks. Separate ordinary cartridge-save exchange from snapshot compatibility and separate-runtime features. |
| Trusted/reproducible artifacts | Use the trusted local compiler, complete publication and target/compiler/helper/contract identity. Record source inputs and flags; test deterministic regeneration where supported. A matching hash does not authorize externally supplied native code. |
| Host portability and restricted JIT | Qualify ABI, executable memory, instruction-cache synchronization and denial/failure on each host. AOT plus interpretation is a candidate without runtime generation. Platform signing/loading/distribution restrictions still apply; a local executable is not automatically installable everywhere. |

[Wasmtime's native module safety contract](https://docs.wasmtime.dev/api/wasmtime/struct.Module.html#method.deserialize)
is a useful precedent: compiled artifacts require a trusted producer, not merely
valid formatting. Pinch64 should prefer sharing validated descriptions and local
recompilation over importing executable bytes. Cache rejection must not alter
original media, saves, preferences or compatible canonical state.

## Capability levels

These describe scoped evidence, not a universal percentage or a mandatory linear
release ladder. Record CPU and RSP separately, along with title/revision, workload,
host/backend and fidelity scope. Higher optimization is optional; a complete game
can remain best served by mixed execution.

| Level | Capability claim | Required distinction |
| --- | --- | --- |
| G0 | Unprepared original-image execution | Launch and run the declared supported workload without source, symbols or a prepared map. Explicit unsupported hardware remains visible. |
| G1 | Qualified mixed native execution | Positive retired guest work in generated code; unchanged independently supported observations and ordinary continuation. Report all ordinary work and tested game extent. |
| G2 | Reusable understanding or compilation | Demonstrate useful validated knowledge/preparation or actual artifact reuse, stale-input rejection and absent-artifact continuation. Name which capability is present; metadata reuse is not native artifact reuse. |
| G3 | Generalized adaptive optimization | A frozen implementation improves a withheld engine/workload without new per-title code; bound startup, stutter, resources and manual preparation. Qualified game completion remains a separate compatibility record. |
| G4 | Execution without runtime compilation | Disable the runtime compiler and exercise declared content, including unknown/modified-code behavior. State whether interpretation remains; measure its costs on the claimed host. |
| G5 | Closed compiled execution for declared content | Supply an explicit discovery/closure argument and assumptions covering reachable dynamic code and control flow, with enforced admission limits. A long playthrough or 100% observed native retirements alone is insufficient. |

Standalone packaging is an independent later M6-02 capability, using M5-05's
provenance/reproduction and application services. State whether its payload
includes interpretation, prepared artifacts, game-derived bytes or a distinct
runtime. Keep owner-provided ROMs/assets and copyrighted generated output private;
review incorporated licenses and distribution requirements before publishing any
package. No automatic distribution is authorized here. A per-game factory is
authorized only as the headless research test of
[D33](DECISIONS.md#d33-delivery-boundaries), which publishes no code map, patch
or route derived from a commercial ROM. The [December 26 amendment](DECISIONS.md#december-26-committed-direction) does not change that.

## Validation corpus

Use the existing [compatibility inventory](compatibility.json),
[authored benchmark cartridges](../tools/bench/README.md),
[nemu64-test baseline](../conformance/nemu64-test/README.md), independent hardware
observations cited in Architecture, and [shared execution cases](TESTING.md#shared-execution-and-native-qualification).
Do not create a second compatibility database or a new recurring CI game matrix.
The obsolete n64-systemtest repository points to nemu64-test, which Pinch64
already uses. Retain its exact pinned inputs, enabled groups, failures and skips;
test-suite membership does not prove every expectation has hardware confirmation.

| Cohort | Purpose and initial selection |
| --- | --- |
| Controlled authored guests | Known literal arithmetic, FPU and event results; unseen indirect targets; reused overlays; changed code/cache views; mode/TLB changes; CPU/RSP synchronization; engine changes and restore without native artifacts. Extend existing fixtures only for a missing consumer boundary. |
| Hardware-grounded conformance | CPU/COP0/COP1, delay slots, caches/TLB, timing and RSP vectors/flags. Keep independently grounded expected results distinct from emulator comparisons and preserve blocked/failing tests. |
| Public homebrew | Existing compute/mapped/tone/idle images and pinned libdragon audio/RSPQ/RDPQ work; existing runnable homebrew such as VoidStrider64 and Free64Doom where provenance permits. Compare fixed work and declared input sequences. |
| Owner-supplied commercial candidates | Super Mario 64 and Mario Kart 64 for initial reusable engine/graphics/audio workloads; Ocarina of Time and Majora's Mask for a related-engine/overlay cohort; GoldenEye 007 and Banjo-Kazooie as different engine/runtime patterns; selected Factor 5 titles as a custom-microcode challenge. Verify each revision's actual mechanisms before claiming diversity. |
| Revision and modification controls | A second region/revision and an authored patch changing code/indirect flow. Stale symbols, near-match signatures and wrong artifacts must fail validation while the supported ordinary path continues. |

The commercial list is a selection plan, not evidence of supplied ROMs, complete
playability or permission to redistribute. Select the next workload by a missing
mechanism; a related Zelda pair is not by itself proof of independent engine
transfer. Hold out at least the mechanism needed to test the actual generality
claim, freeze implementation first, and report additional manual work. Use
owner-provided progress/checkpoints only in isolated local profiles with exact
revision and scenario identity. Record public reproducible aggregates without
publishing ROM bytes, proprietary recovered code, personal saves or raw traces.

## Decisions, unresolved questions and next result

Keep reference CPU execution, distinct CPU/RSP semantics and the ordinary
machine's correctness and lifetime guarantees. Continue measured RSP, audio
and graphics work that both engines share ([D34](DECISIONS.md#d34-delivery-boundaries)).
The CPU block/unit speed campaign remains [parked](#native-cpu-speed-parked); optional caching and scheduling need a useful
consumer and a changed measured premise.

From December 23 the current native work is the **per-game factory test** and
the base runtime's gate, which passed on December 28 ([D34](DECISIONS.md#d34-delivery-boundaries)), under [D33](DECISIONS.md#d33-delivery-boundaries) and
the [plan's status](IMPLEMENTATION_PLAN.md#december-23-status). No further
recognizers or compiled CPU units are added to the ordinary machine under #10,
and the native CPU path stays frozen with its coverage. The next two
paragraphs record the checkpoints it replaced. The limits in the third
paragraph still apply.

Until December 23 the native work was **E20 prepared gameplay and transfer**, owned by
[#3](https://github.com/boburning/pinch64/issues/3) and
[#4](https://github.com/boburning/pinch64/issues/4), with #10 measurement.
The superseded [delivery checkpoints](IMPLEMENTATION_PLAN.md#prepared-native-gameplay-and-transfer) called for this sequence:
select a reusable component integration and declare its contract; demonstrate
useful gameplay, preparation and internal fallback; prove bounded native
continuation; freeze for a materially different workload; then decide adoption
before Slint product qualification.
The first checkpoint sets a finite implementation budget and numerical
route-level success/stop criteria against the reproduced default-player baseline.
A longer preparation step is permitted when measured play or launch benefit
repays it. Record first and repeated launches, tails, memory and manual work.

Preserve E17/E18 and #792 as scoped evidence rather than prerequisites to repeat.
Freeze runtime, translator changes, integration bridge, recognizers, preparation
and reusable continuation machinery before the holdout. Declare allowable per-game
facts; behavioral patches and adapters carry separate maintenance costs and cannot
hide a port behind data files. If shared code changes, record the failed transfer
and use a fresh holdout for the next claim. A reusable runtime with manual
preparation is a partial result; a fast first game alone does not establish
generalization.

Reject unsupported authority from names or profiles, unvalidated artifacts,
unbounded preparation and changes to default machine fidelity within this
experiment. Candidate outcomes are reuse, adapt, narrow or reject, with useful
diagnostics retained. Neither research failure nor optional advanced features
add beta gates. Production adoption still needs the applicable owner decision,
host evidence and current save/audio/package qualification.

### Hybrid with the game's own kernel

The first E20 candidate replaced the game's system library with native services,
so it had to recognize that library in every game. It [failed its frozen
transfer](https://github.com/boburning/pinch64/issues/4#issuecomment-7917014279)
on a wrong boot entry address. An unscored follow-up with that fixed then
stopped at a device access from library code that it did not recognize. The
second candidate keeps the game's own kernel running and leaves devices, RSP,
RDP, audio, saves and snapshots to the existing machine. It replaces only
ordinary CPU instructions. An interpreter over live memory runs them by default.
Code that runs often is found, translated and compiled in the background, and
used when it is ready. No title, library or service is recognized. The research
branch in [#1832](https://github.com/boburning/pinch64/pull/1832) is not merged.

The [recorded
result](https://github.com/boburning/pinch64/issues/4#issuecomment-7939309313)
supports these claims for the frozen build, on one Linux cloud host with a
software renderer:

- Fully interpreted and prepared runs matched on every printed field and in
  final state, in the two development games and the untouched game. On a
  development build, withholding part or all of the prepared code also matched.
- The untouched game ran once from a cold start into interactive play. The
  runtime, input route and pass rule were fixed first. No code, setting or
  per-game fact was added afterwards.
- Input, audio frame production (counted, not listened to), an ordinary save
  with reload, the guest's pause menu, replaced code and snapshot continuation
  were each exercised in at least one game or test. Some of these checks used a
  development build. This is not a library-wide compatibility claim.
- The contract is not the exact machine's. Caches are not modeled, each
  instruction that this runtime runs costs two CPU ticks, and Inexact is not
  maintained. All 71 nemu64-test failures are tests of cache contents or
  Inexact.

The simpler CPU contract and its interpreter cut the emulation thread's CPU time
by 30 to 44% over whole routes in the three games, against the ordinary machine.
Their effects were not separated. That is a different contract, not a faster
version of the same machine, and no player speed was measured. Native code saved
a further 16% in the untouched game, which stands still for most of its play
window, and nothing clear in the other two, although at least 97% of the
engine's instructions were native. In single profiles of play, the RSP and its
DMA took 35 to 57% of the emulation thread. CPU interpretation took 10 to 30%,
which is about the most that native CPU code can remove. Speed therefore needs
cheaper RSP execution as well as CPU work. An [earlier
test](https://github.com/boburning/pinch64/issues/10#issuecomment-7920270826) of
looser RSP and DMA timing alone made the ordinary machine's emulation thread
about 1.13 times as fast in headless runs, and wall time about 1.07 times. The
[December 22 plan](IMPLEMENTATION_PLAN.md#december-22-status) proposed looser timing to
allow cheaper RSP code. Wider compiled coverage under the present contract does
not reopen the question.

### Native CPU speed (parked)

These historical rules governed the measured block, trace,
prepared-unit and resident-unit campaigns, including their tested relaxed
variants. They are not feasibility bounds or entry criteria for E20's prepared
runtimes, whether they replace services or keep the game's own kernel. Each has
its own declared behavior and cost model.

Decision of December 20, 2026, recorded on
[#3](https://github.com/boburning/pinch64/issues/3#issuecomment-7879290129)
with its independent evaluation, and extended by the
[prepared-unit outcome](https://github.com/boburning/pinch64/issues/3#issuecomment-7879688475).
A bounded native execution experiment
rejected its window and linking design and its prepared-unit design as
routes to the speed target
(native at or below 0.85 × reference emulation-thread CPU, about 15% lower),
and native CPU speed work is parked as the
[deferral rule above](#decisions-unresolved-questions-and-next-result) describes.
The reference CPU stays the default. The native CPU path, its correctness
tooling and its regression coverage remain.

- **Baseline.** On frozen `0f6ec6a0`, native ran 1.09 times reference
  emulation-thread CPU cold and 1.10 warm on Ocarina of Time, and 1.09 cold
  and warm on Banjo-Kazooie. Compilation does not explain the gap.
- **Where the time goes.** On Ocarina of Time, generated code is about 4% of
  the native thread, entry glue about 7%, integer memory and COP1 callbacks
  about 4% and miss fills about 1%. An entry costs about as much as the
  resident instructions it replaces, so more coverage alone does not help.
- **Measured prototype.** Running consecutive blocks inside one admitted
  window, in Rust, kept retail output identical. Instruction counts rose
  0.3% and CPU time was unchanged, because only about a third of block exits
  reach another compiled block. The experiment stopped there, before inline
  memory, preparation and the planned paired gate, because the bound below
  could not reach the target.
- **Coverage ceiling.** With capacity 16,384 blocks, 65,536 site slots and a
  threshold of 16 visits, the native share of Ocarina of Time's non-idle
  work rose from about 53% to 75%. Still, only 36% of block exits land on
  compiled code (45% on Banjo-Kazooie). Most of the rest end at stop words
  (instructions discovery cannot compile) or at exits that leave a block
  before completing a branch delay slot and land on a PC with no site, such
  as refusals and data guards. The remainder are cold, paused or aliased
  sites and backedges handed to loop regions.
- **Bound (projected).** The ratio is the warm ratio × (1 − share of
  native time removed). From the 1.10 warm ratio, removing all entry glue on
  every entry, inlining cached D-cache hits and adding the ceiling's coverage
  gives about 0.97–1.01. Even at an unrealistic floor, with every
  native-specific cost except compilation at zero and all moved resident
  cost removed, the ratio is about 0.92.
- **Prepared larger units (bounded, not built).** Unlike the floor above,
  which keeps today's unit formation, this bound lets every exit that better
  formation, stop-word support or COP1 support could fix land on compiled
  code. Even with perfect formation, linked units, inline D-cache hits and
  free exact timing, the most that Ocarina of Time could reach is about
  0.84–0.87 × reference. That is about at the target, with no margin. The
  bound used the cost figures of a hot microbenchmark that had no misses, so
  the retail ratio is likely higher (a smaller saving). A scratch exit
  classifier measured that preparation could keep at most 83% of block exits
  on compiled code (92% on Banjo-Kazooie). That share counts stop-word and
  COP1 discovery failures as fixable and counts exits, not time. The rest are
  data-guard refusals, budget prefixes, refused delay slots and paused sites.
  The declared design, profile-formed units without stop-word, COP1 or
  data-guard work, projects to 0.88–0.90 or worse. Its feasibility was not
  measured.
- **Preparation before play.** Compiling the same code earlier does not
  change sustained cost: the warm ratio is no better than the cold one. Its
  effect on first-use stalls was not measured and stays with
  [E19](#compiler-scheduling-and-promotion), the
  [scene-change protocol](#preparation-across-scene-changes) and
  [#7](https://github.com/boburning/pinch64/issues/7). Profile-formed
  larger units are bounded as above. Profile-specialized data guards remain
  untested. Persistent reuse ([#6](https://github.com/boburning/pinch64/issues/6))
  is not justified for sustained speed: it depends on earlier compilation or
  better prepared code earning its cost, and its earlier compile-cache bound
  was 0.1–0.5%.

**Earlier reopening rule (superseded).** The premise had to change through stop-word support, removal of data-guard
refusals, or COP1 arithmetic compiled inline. Then measure, at default
settings and at the ceiling settings above, the non-idle native share, the
share of exits that land on compiled code weighted by the resident time that
follows them, glue per entry, callback share, and retail per-instruction
cost of compiled and resident code. The landing classifier is the scratch
diagnostic described in the linked records. The rule required those inputs to
project a warm native/reference ratio at or below 0.85 on Ocarina of Time,
with Banjo-Kazooie not slower than reference. Paper Mario (USA) was
withheld for that evaluation.
Increased capacity, short blocks, compiler settings and lookup changes are
measured or bounded negative results. The long-term objective under
[D29](DECISIONS.md#d29-delivery-boundaries) is unchanged.

#### Relaxed timing contract (reopened and measured)

The owner reopened these questions on December 20, 2026, after the parking
above. The owner asked whether the surrounding machinery and the exact timing
contract limit native execution, and authorized isolated, declared
alternative contracts. The
[outcome](https://github.com/boburning/pinch64/issues/3#issuecomment-7884361989)
was reviewed independently (supported with changes, all applied), then
[corrected and extended](https://github.com/boburning/pinch64/issues/3#issuecomment-7885056604),
and [re-measured solo](https://github.com/boburning/pinch64/issues/3#issuecomment-7885697430).
A [larger solo sample](https://github.com/boburning/pinch64/issues/3#issuecomment-7887939385) then superseded the
exact native and R2 ratios. The reference CPU stays the default and native CPU speed stays
parked.

- **Experiment.** A research-only runtime ("contract R") runs relaxed
  traces that Cranelift compiles from RDRAM words. It charges 1 tick per
  instruction and a fixed fill cost per D-cache miss, inlines D-cache hits,
  and has no I-cache or stall model inside traces. Invalidation comes through
  guest I-cache operations. Writes by DMA, or by the CPU without an I-cache
  operation, are not caught. Contract R allows this. It keeps the resident
  entry gate and deadline, and it exits precisely before refused words. Its
  output was deterministic and reached the same scenes as reference, with a
  timing offset. It was not proposed for merge.
- **Follow-up (R2).** R2 adds three things to R. COP1 operations and COP1
  memory access run inside traces through host helpers. Each fill checks its
  own budget, replacing a worst-case reservation per block. Calls and
  returns link straight to the next trace within the same budget. R2 output
  was also deterministic and reached the same scenes.
- **Measured.** These are emulation-thread CPU ratios to reference on
  Ocarina of Time, window from field 1800 to 2999, against the mean of
  three reference runs (18.6 s). Each arm ran alone, one after another, two
  or three runs each. For the relaxed arms, trace
  formation was frozen at field 1800 and the existing traces kept running.
  The native arm compiled on demand, which costs about 1% when warm.

  | Arm | Ratio to reference |
  |---|---|
  | Exact native, compiling on demand | 1.02–1.04 |
  | R, prepared | 1.09–1.10 |
  | R2, prepared | 0.88–0.92 |
  | R2 with each guest word compiled once, prepared | 0.88–0.91 |

  With compilation on demand, R cost 1.46–1.69 on the development set and
  3.3 on the Paper Mario holdout (concurrent runs). All runs were in a
  4-vCPU cloud container, not on the owner's PC or a handheld.
  [Re-measured solo](https://github.com/boburning/pinch64/issues/3#issuecomment-7885697430);
  earlier figures came from arms run concurrently and are superseded.
  Sharing the host biased them, and it inflated the compiled arms' ratios
  more than the reference's.
  A [larger sample in a later session](https://github.com/boburning/pinch64/issues/3#issuecomment-7887939385)
  superseded the exact native and R2 rows. There, exact native was 1.15
  and R2 1.00, so both rows above came from too few runs, a session
  or binary effect, or both.
- **Interpretation.** Relaxing timing alone does not help: R is slower than
  exact native. R2's advantage over exact native, about 13% (10–16% across
  runs), comes from what it added inside units (COP1 in traces, linked
  calls and returns, per-fill budget), which an exact-contract compiler
  could add too.
  - R's units averaged about 10 instructions per entry. They ended mostly
    at calls and returns and at COP1, CACHE and COP0 words.
  - R2 moved most non-idle work into traces. In profiled runs its compiled
    path cost about 27 ns per guest instruction including entry (16 ns in
    generated code), against the interpreter's 33 ns.
  - Compiling each guest word only once cut live code from 99 MB to 12 MB.
    A profiled run put its compiled path at about 18–21 ns per guest
    instruction, about 8 ns of it in entry glue (about 110 ns per entry).
    Run alone without the profiler, it was no faster than R2, so the
    difference between the two profiles is within run-to-run variation.
  - Overshooting a scheduler deadline livelocked the run loop, so every
    budget check must stay exact.

  The timing contract is not the limit. Unit coverage and per-entry cost
  are, and no variant came near the 5 ns bar below.
- **Preparation.** Compiling the same code earlier removes compile time but
  creates no sustained win. Better code (cheap entry and coverage of FPU,
  CACHE and COP0 words inside units) is the lever, and it does
  not depend on the contract. Reuse across launches
  ([#6](https://github.com/boburning/pinch64/issues/6)) waits for that.
- **Faithful transfer follow-up.**
  The owner then authorized a bounded follow-up: can the existing exact
  native engine keep part of R2's result? The
  [scope and criteria](https://github.com/boburning/pinch64/issues/3#issuecomment-7887149947)
  were fixed before any measurement.
  - Classification. Exact native blocks already run COP1 inside units and
    follow calls and returns. Three more R2 mechanisms would fit the
    existing engine: chaining between blocks, inline D-cache hits and a
    per-fill budget. Their combined bound is at most 3.5–6% of current
    native. A fresh count on current main found the same chainable share,
    31% of block exits. R2's long multi-entry traces are a different unit
    architecture. Its missing I-cache model and its 1 tick per instruction
    are relaxed semantics.
  - Gate. A cost-only control gives a lower bound on the exact I-cache
    cost. It adds a tag compare per line that each basic block touches,
    against a shadow tag array, and a host call that only counts each miss.
    It does no line fill, fill stall, budget recheck or check of the filled
    words, and its tags ignore interpreted code and CACHE operations. It also does not change behavior. Exact static timing adds no
    runtime work, but it would change guest progress, so the control is not
    a faithful engine. R2 also does different guest work from reference and
    native.
  - Results. Ocarina of Time, same window, solo sequential runs in balanced
    order, with one binary for every arm. The design grew beyond the
    declared 3 runs per arm, adding a native arm and a second balanced
    round. Means with bootstrap 95% intervals:

    | Arms (runs) | Ratio |
    |---|---|
    | Exact native / reference (4 / 7) | 1.15 (1.10–1.20) |
    | R2 / reference (7) | 1.00 (0.92–1.08) |
    | R2 with I-cache checks / R2 (7) | 0.99 (0.93–1.07) |
    | R2 with I-cache checks / exact native | 0.87 (0.83–0.90) |

    Pooled with the earlier solo runs, which probably used a different
    binary, native/reference is 1.11 and R2/reference 0.98 (0.91–1.04).
    Reference windows spread from 16.4 to 19.5 s. A
    [later check](https://github.com/boburning/pinch64/issues/10#issuecomment-7888321333)
    found that the fastest and slowest layouts did not reproduce their
    times when repeated, so no controllable layout effect was found.
  - Decision: stop. No cost of the I-cache checks was resolved, but the
    interval allows up to about 7–8%. Against current native, about 12%
    is an upper bound on what a faithful trace engine could keep, and that
    only reaches parity with the interpreter. Getting it would mean
    replacing native block formation with trace units, which is not
    contained. The contained candidates cannot reach the 5% adoption bar,
    so nothing was built or merged. A faithful trace-unit program could
    be proposed, but its expected value is parity, not a speed-up.
  - Preparation. Compiling earlier would remove first-use stalls: R2
    compiled for 47–56 s of CPU on demand, all before field 1800. Against
    the interpreter there is no recurring gain to repay a longer load.
    Against current native, a 12% saving would repay that compile time
    after roughly 25,000 fields, about 7 minutes of play, but native is not
    the default. The player runs at fixed 1x, so this matters only on hosts
    that cannot keep up. Reuse across launches was not built, and its
    benefit is unmeasured.
  - Not tested: gameplay routes, a fresh holdout, the owner's PC and
    handhelds.
- **Ceiling.** The CPU is about 50–60% of the emulation thread and the RSP
  about a quarter. Even with CPU time near zero, the CPU-side ceiling is
  roughly 2–2.5 times faster. That figure is arithmetic, not a measurement.

**Historical reopening criteria.** [D33](DECISIONS.md#d33-delivery-boundaries) freezes the native CPU path and retains its tooling and tests.
The earlier rule allowed reopening under either measured contract when a prototype's compiled path costs at most
5 ns per guest instruction including entry, on Ocarina of Time warm play,
with Cranelift at `opt_level=speed`, the project's setting. The earlier
reopen premises above (stop-word support, removal of data-guard refusals,
inline COP1 without helper calls) applied. Adopting another production
runtime needs its applicable evidence and a product decision. These figures do
not gate E21. [D22](DECISIONS.md#d22-delivery-boundaries) cannot select a runtime;
any future automatic launch policy needs a separate product decision.

#### Compiled units inside resident windows (measured, stopped)

The owner authorized one bounded native architecture milestone on
December 20, 2026, which allowed a meaningful internal change. Its
[checkpoint](https://github.com/boburning/pinch64/issues/3#issuecomment-7891209281)
chose one hypothesis with a changed premise and was reviewed independently
(supported with changes, all applied). The result below was also reviewed
independently (supported with changes, all applied).

- **Hypothesis.** Native units fail because every entry pays for a separate
  admission, deadline check and return to the dispatch loop. So the units
  ran inside the reference interpreter's resident window instead. They
  shared its one admission, deadline and room. A unit that could not finish
  fell back in place to resident execution. Static timing and load-use
  interlocks were decided when the unit was formed, and a unit was valid
  while its I-cache line held the same words.
- **Gate A (declared before building).** The unit path costs at most 15 ns
  per guest instruction. Stage B, with inline D-cache hits, projects to at
  most 0.85 times reference. Reports stay identical. If the measured thread
  ratio misses the model by more than its noise, the model is wrong and the
  work stops.
- **Deviation.** The checkpoint's Stage A compiled the units with Cranelift.
  The first build (Stage A1) used a Rust executor for the same units
  instead, to isolate what preparation alone contributes. The stop rule
  still applies: the model's input, unit cost per instruction, was measured
  inside its assumed range, and compiling can only reduce the execution
  share.
- **Result.** Retail reports were byte-identical with units on and off. On
  Ocarina of Time (1,200 fields, 10 paired rounds in alternating order, one
  binary, 65,536-entry unit table), units made the emulation thread 1.036
  times as slow (bootstrap 95% interval 1.012–1.059). Callgrind agreed:
  300 fields took 2.9% more instructions on the emulation thread. One perf
  run attributes about 13–15 ns per guest instruction to the unit path, so
  its self cost passed. Units averaged only 3.2 words. Of 21.4 million
  entries in 600 fields, 11.4 million ended at a branch, 5.5 million at the
  end of an I-cache line, 4.0 million at a word they could not model and
  2.1 million at a load or store as the last word of the line. About half
  of the unit path was the table lookup, line fetch and word check, and
  about a third was execution. The profile does not show which resident
  words were displaced. The net loss shows that entry cost outweighed the
  work removed.
- **Decision: stop.** The model projected Stage A at 0.87–0.90, and the
  first stage measured a loss of about 0.13 against it. Unit execution was
  about 4–6% of the thread. Removing all of it would leave about 0.97–0.99
  of reference, and inline D-cache hits could not close the rest of the gap
  to 0.85. Nothing was merged except this record. The withheld titles
  (F-Zero X and Diddy Kong Racing) and the owner's PC belonged to Stage B,
  which the stop rule ruled out. A host difference is unlikely to turn a
  3.6% loss into a 15% gain. Scope: one title, one cloud x86-64 host and
  units-off as the baseline. The check that the candidate's reference path
  matches main was not run, since nothing merges.
- **Preparation.** Stage A1 was preparation alone. It decided timing and
  interlocks ahead of time and gave no benefit. There was no compile step to
  move earlier. Reuse across launches was not built and is unmeasured.

Across the window, prepared-unit, relaxed-contract, faithful-transfer and
resident-unit experiments, no native CPU design under the exact or the
relaxed contract has shown a clear gain over the reference interpreter on
retail play. In this design, the per-entry lookup and check cost more than
the resident work they replaced, because units were short. Native CPU speed
was parked under the earlier 5 ns rule. That campaign required evidence of
a large removable share of emulation-thread time before another exact-model
attempt. [D33](DECISIONS.md#d33-delivery-boundaries) now freezes the path.
E20's separate runtime results do not revise these measurements.
