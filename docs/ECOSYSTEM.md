# Using N64 ecosystem research

December 2026 strategy and research record. [D21](DECISIONS.md#d21-delivery-boundaries)
owns common-machine delivery; [D29](DECISIONS.md#d29-delivery-boundaries) and
[D30](DECISIONS.md#d30-delivery-boundaries) extend shared execution and native
research. [Testing](TESTING.md#decompilation-assisted-diagnostics) owns
qualification, and [dependency policy](DEPENDENCIES.md#research-data-and-generated-artifacts)
owns provenance. The [implementation plan](IMPLEMENTATION_PLAN.md#7-milestone-roadmap-and-work-packages)
and GitHub own delivery. The demonstrations below are scoped to their cited
inputs. Pinch64 performance and compatibility hypotheses remain open until measured.

The December 13 [whole-game execution assessment](EXECUTION_STRATEGY.md)
extends this research across interpretation, DBT, AOT, preparation, tiering and
native services. It distinguishes demonstrated mechanisms from arbitrary-ROM
automation and maps them to existing owners and qualification levels. Earlier
dated measurements and rejected experiments below retain their original scope.

The implementation goal is homegrown N64 execution technology whose emulation,
analysis, dynamic/static compilation and qualified native services improve one
another. Ecosystem projects supply research, comparisons and eligible inputs.
Pinch64 owns the shared semantics, code lifetime and service integration, using
the selected general-purpose compiler and rendering dependencies. Native exports
should grow from these components and their evidence.

The [peripheral audit](PERIPHERALS.md#sources-and-reuse) extends this research
to hardware and adapter interfaces. It records pinned software comparators,
hardware observations and prospective reuse by family. Peripheral acceptance
uses the [device and mode qualification policy](TESTING.md#peripheral-qualification).

For save, content, presentation, deterministic-tooling and distribution
comparisons, see [product and interoperability research](PRODUCT_RESEARCH.md).

## Pinch64 baseline and opportunity

Refreshed against [main `b6c67cc6`](https://github.com/boburning/pinch64/tree/b6c67cc6b41843f4d044da15b73871e90dcb1406)
on December 11, 2026, then reconciled with [the #614 integration at `333937a5`](https://github.com/boburning/pinch64/commit/333937a5d5e916acb1c41188c1faf1ea0cc4d137).
Earlier dated investigations retain their original scope;
issue/PR evidence below identifies subsequent changes. In particular, the
pre-production Cranelift/license experiment is historical, not the current
backend status.

| Boundary | Evidence at the investigation base | Next useful result |
| --- | --- | --- |
| Guest execution | Reference CPU, executable integer IR and arbitrary RSP instruction execution within modeled coverage. Deadline caching, cached translation, CPU idle projection, local RSP batching and vector-run batching already exist. D18 keeps paraLLEl-RSP as a comparator after a delay-slot divergence. [Current execution](https://github.com/boburning/pinch64/tree/b6c67cc6b41843f4d044da15b73871e90dcb1406/crates/pinch64-core/src/reference) · [Vector batching #604](https://github.com/boburning/pinch64/pull/604) | Preserve the existing optimizations and negative experiments. Continue hardware-led timing calibration and use an emitted-code census to select further RSP work under [#29](https://github.com/boburning/pinch64/issues/29)/[#32](https://github.com/boburning/pinch64/issues/32). |
| Native CPU | [Removed](EXECUTION_STRATEGY.md#native-cpu-speed-measured-and-removed) on December 28, 2026. The opt-in Cranelift backend compiled guarded loops, keeps values in SSA and reconstructs written state at exits. Recent successor/width/multiple-base censuses found little additional eligible work under the current RSP, DMA, cache and event guards. [Lowering](https://github.com/boburning/pinch64/blob/b6c67cc6b41843f4d044da15b73871e90dcb1406/crates/pinch64-native/src/lib.rs) · [Latest coverage](https://github.com/boburning/pinch64/issues/2#issuecomment-7622223851) | Keep Cranelift and measure jointly eligible execution and all guard/transfer costs before widening the decoder, changing compilers or preparing more code. Preserve [#2](https://github.com/boburning/pinch64/issues/2)/[#5](https://github.com/boburning/pinch64/issues/5) ownership. |
| Identity and preparation | Canonical SHA-256 already covers every normalized byte for the three recognized cartridge byte orders. M4-01 owns automatic hardware selection. D21 stages code lifetime, persistent reuse and known-code preparation; D29/D30 extend the planned analysis/native direction. | Keep those owners. Compare with locally observed code, define outside-hint authority, and qualify native behavior separately from recognition. |
| Diagnostics, rendering and persistence | Dirty tracking and bounded readbacks already exist. Failed renderer restore now retains the live guest state; diagnostic destinations and save staging were repaired; incompatible host-memory alignment can use mirroring; Vulkan dispatch is instance-owned. [#573](https://github.com/boburning/pinch64/pull/573) · [#577](https://github.com/boburning/pinch64/pull/577) · [#580](https://github.com/boburning/pinch64/pull/580) · [#594](https://github.com/boburning/pinch64/pull/594) | Do not reopen those repaired defects from the earlier architecture audit. Continue first-observer ordering, deferred publication, complete continuation and actual adapter/package qualification. |
| Compatibility and performance | Public diagnostics, private retail report comparisons and a first matched ares RDPQ background comparison are recorded. The latter covers texture placement, not equivalent guest times or throughput. Native Windows profiling and publicly trained PGO holdouts now distinguish reference execution, renderer waits and actual host cost. [Comparator](https://github.com/boburning/pinch64/issues/40#issuecomment-7620698804) · [Profile](https://github.com/boburning/pinch64/issues/10#issuecomment-7629187206) · [PGO holdouts](https://github.com/boburning/pinch64/issues/10#issuecomment-7631879017) | Broaden by mechanism with the same workload and qualified outputs. Headless throughput, paced player delivery and physical latency remain different claims; no overall playability conclusion follows from these comparisons. |

A useful first result is a shorter hardware investigation. A symbol or overlay
map can identify the wait loop, register exchange or DMA consumer at a divergence.
Execution observations can then establish loaded code and candidate entries for
the common compiler. Exact maps may fill gaps in local preparation; qualified
native work can expose a shared machine correction or compiler optimization.
Each result should enter the existing implementation or regression owner where
it can benefit another workload.

Conventional JIT improvements and local history may already deliver most of the
preparation benefit. Faster launches, broader compatibility and native speedups
remain hypotheses until measured. Preserve useful diagnostic knowledge even
when a proposed optimization is declined. Unknown content retains ordinary
execution within the machine's coverage, without research files or a per-game
build workflow.

## Comparative engineering findings

The December 11 comparative audit is a source/history review against the baseline
above and the live [M5-03 claim](https://github.com/boburning/pinch64/issues/40#issuecomment-7632726485).
It incorporates the existing ecosystem, hardware, product and Joey64 research
rather than starting another roadmap. Source observations below establish what a
particular revision does. Developer explanations are identified explicitly;
applicability to Pinch64 is engineering inference. Existing Pinch64 measurements
remain attributed to their original runners. This audit adds no cross-emulator
speed measurement, emulator implementation code, upstream contribution or new
dependency.

### What the current evidence prioritizes

The Windows/Radeon steady-play stack sample found 12.635 weighted elapsed
stack-seconds in named renderer waits during a 20.031-second sample, mostly under
`Renderer::complete` → `Rdp::rdram`. These are sampled elapsed stacks, including
blocked states, not CPU utilization or an estimate of removable time. The RSP and
ordinary CPU paths still account for substantial work. The separate graphics
census recorded 680,359 publication opens over the qualified 4,020-request SM64
route and 968,709 over the 3,025-request MK64 route. Publication opens, actual
submissions and expensive waits are different quantities.
[Stack sample](https://github.com/boburning/pinch64/issues/10#issuecomment-7629187206) ·
[SM64 census](https://github.com/boburning/pinch64/issues/9#issuecomment-7632056039) ·
[MK64 census](https://github.com/boburning/pinch64/issues/9#issuecomment-7632277021)

This keeps publication and its observers relevant to profiling, but the local
experiments below have already tested broader windows and several synchronization
designs. Their sustained-runtime results take precedence over passive opportunity
counts or another emulator's architecture. The evidence does not establish a
replacement renderer, a CPU JIT rewrite, a universal event quantum, or a particular
speedup. The existing native
loop already retains register values in SSA and writes its outputs at exits;
per-instruction full-state spilling is not its current problem.
[Native exits](https://github.com/boburning/pinch64/blob/b6c67cc6b41843f4d044da15b73871e90dcb1406/crates/pinch64-native/src/lib.rs#L220-L347)

Keep the active runners' negative results available when choosing an experiment:

| Tested Pinch64 approach | Disposition and what would justify revisiting it |
| --- | --- |
| Prepared RSP issue shapes, a host-word I-cache layout and removing a duplicate pending-stage check | Native comparisons regressed. Another emulator's use of predecode does not invalidate these results; a different emitted-code or dispatch hypothesis needs its own evidence. [Prepared issue](https://github.com/boburning/pinch64/issues/32#issuecomment-7609949808) · [Cache layout](https://github.com/boburning/pinch64/issues/10#issuecomment-7607917997) · [Stage check](https://github.com/boburning/pinch64/issues/10#issuecomment-7629269794) |
| Wider RSP contiguous copies; single prepared regions; scalar bridges | The exact production copy candidate and prepared-region executor were slower on retail. Scalar bridges projected under 1% of local clocks; a second prepared region added 1.03% under its existing limits. Revisit only with a materially different admission cost or useful span, preserving these controls. [#605](https://github.com/boburning/pinch64/pull/605) · [Prepared regions](https://github.com/boburning/pinch64/issues/32#issuecomment-7626879641) · [Scalar reach](https://github.com/boburning/pinch64/issues/32#issuecomment-7614718424) · [Second region](https://github.com/boburning/pinch64/issues/32#issuecomment-7627117396) |
| Six partial-product opcode specializations and split accumulator arithmetic | Kernel gains did not establish an integrated win; code size or unrelated controls regressed. These are distinct from a future measured SIMD design. [Specialization](https://github.com/boburning/pinch64/issues/32#issuecomment-7629855901) · [Accumulator](https://github.com/boburning/pinch64/issues/32#issuecomment-7630493828) |
| Extra native CPU widths, terminal jumps and multiple invariant bases | Current guarded cohorts offered little additional one-pass work: narrow accesses estimated 0.17% of the reported reference scope, and the multi-base follow-up 0.0010%. These are sampled, workload-specific bounds, excluding protected renderer windows; they are not a limit on all possible JIT coverage. [Width/jump](https://github.com/boburning/pinch64/issues/2#issuecomment-7621936663) · [Multi-base](https://github.com/boburning/pinch64/issues/2#issuecomment-7622223851) |
| Moving compute work to another Vulkan queue family | Both clean retail full-loop comparisons slowed. Retain the selected queue; different stage timings alone did not justify deployment. [Disposition](https://github.com/boburning/pinch64/issues/9#issuecomment-7630432923) |

Publicly trained host PGO is already a measured, general-purpose toolchain option:
the recorded headless holdouts improved across two retail routes, with full guest
reports preserved. Its recipe landed in #612. Paced retail, packaging and release
defaults remain separate qualification. The guarded texture Block and Tile paths
landed in #614 and #617 with focused correctness and native retail evidence.
Combined Windows pacing and renderer-rebuild qualification supports their
default use on the measured Radeon configuration. See the
[device selection and overrides](DEPENDENCIES.md#parallel-rdp-integration).
[PGO recipe](../tools/bench/README.md) ·
[Holdouts](https://github.com/boburning/pinch64/issues/10#issuecomment-7631879017) ·
[#614](https://github.com/boburning/pinch64/pull/614)

### Executed comparisons for beta

This summary collects the executed #40 comparisons and their follow-ups as of December 17, 2026, for
the beta write-up. Each row keeps the revision, host and scope of its own
result. A later Pinch64 change does not update an older row. No fresh external
timing was collected for this summary, because no named decision depended on
one. Speed work is decided with matched Pinch64 controls under
[#10](https://github.com/boburning/pinch64/issues/10), and the installed player
under [#1264](https://github.com/boburning/pinch64/issues/1264), part of #15.
Another emulator is a reference for these results, not hardware truth. "PC"
below is the owner's Windows 11 Ryzen 7 5700X with an RX 9070 XT.

| Area and comparator | Where Pinch64 matches or improves | Where Pinch64 falls short or the result is open |
| --- | --- | --- |
| Static RDPQ texture placement: ares v148 and Gopher64 1.2.4, public libdragon demo, PC | Pinch64 `a02e89bc` placed all 73 classifiable tiles as the independent source atlas predicts. All tiles classifiable in both captures agreed with ares and with Gopher64. Mupen64Plus-Next 2.8 in RetroArch 1.22.2 did not reach a first frame. [ares](https://github.com/boburning/pinch64/issues/40#issuecomment-7620698804) · [Gopher64](https://github.com/boburning/pinch64/issues/40#issuecomment-7634745472) | Placement only. Captures used different guest times, so there is no whole-frame or timing equivalence. |
| Fixed-work renderer cost: Gopher64 1.2.4, 240-draw RDPQ marker ROM, PC | Both passed the framebuffer literal checks at READY and DONE. | Pinch64 `97ce7229` took 10.20–10.27 s between the markers. Gopher64 took 4.00 s, but it was paced: 4.00 s is its 60 Hz limit for 240 draws, so its own cost is unmeasured ([paced rate](https://github.com/boburning/pinch64/issues/40#issuecomment-7636699719)). Pinch64 issued about 33.5 times as many Vulkan submits. [Result](https://github.com/boburning/pinch64/issues/40#issuecomment-7648484397) · [24-draw census](https://github.com/boburning/pinch64/issues/40#issuecomment-7648568554) |
| Retail speed on comparable work: Gopher64 1.2.4 with a local observer patch, SM64, MK64 and OoT attract sequences, PC, unpaced | MK64 and OoT did the same game frames (new graphics tasks 899/901 and 600/600, audio 1,800 each). Pinch64 output was identical across repeated runs. | Gopher64 ran 2.74–2.81 times as many fields per second as Pinch64 `158f7e0a`. Pinch64's native CPU engine made no difference beyond noise. Pinch64 ran headless with readback; Gopher64 presented to a window. SM64 drew 3.8% more frames in Pinch64. This predates [#1410](https://github.com/boburning/pinch64/pull/1410) and [#1426](https://github.com/boburning/pinch64/pull/1426). The stricter speed claim stays open as #40 describes. [Result](https://github.com/boburning/pinch64/issues/40#issuecomment-7759800013) |
| RSP graphics timing: Pinch64 `9cc9361` on WSL llvmpipe, against the Gopher64 counts above | Audio task counts matched. Pinch64 observation: the RDP had already caught up at every yield request. | Pinch64 resumes more yielded graphics tasks (SM64 1,437 against about 1,027). The resume ratio suggests about 20–25% longer guest RSP graphics time. This is inferred; Gopher64's RSP time was not measured. Deciding which is right needs a hardware or Accu64 reference. [Result](https://github.com/boburning/pinch64/issues/10#issuecomment-7786346216) |
| EEPROM bursts: ParaLLEl-N64 on a synthetic guest repeating Game Jam's three-write burst (Pinch64 `7274b638`), and Gopher64 1.2.4 on JUIC'N 64 v1.0 (Pinch64 `61f7d16d`); both on Linux llvmpipe | Pinch64 models busy replies and keeps every write when the guest polls status. Opening JUIC'N 64 in buffered mode keeps its score across a fresh process. [Known save limit](ARCHITECTURE.md#supported-cartridge-boot-variants) | Without polling, Pinch64's default Timed mode loses writes that each comparator kept in its own case, because both accept each write at once. Real chip behavior is unmeasured. [Game Jam](https://github.com/boburning/pinch64/issues/40#issuecomment-7655934684) · [JUIC'N 64](https://github.com/boburning/pinch64/issues/40#issuecomment-7669082715) |
| Homebrew: Gopher64 1.2.4, Legend of Blob 64 (Pinch64 `4e3cd6e`) and Superbounce64 (`328535b`), Linux llvmpipe | Both show the same Blob landmarks without the four enemies (no phase match). Pinch64's observed guest inputs, matched by an independent prediction from the game's source, trace that to transforms in the released game. [Comparison](https://github.com/boburning/pinch64/issues/40#issuecomment-7665356075) · [Cause](https://github.com/boburning/pinch64/issues/40#issuecomment-7724097506) (`ac2ac254`) | Gopher64 was not instrumented, both share paraLLEl-RDP and there is no hardware confirmation. Superbounce64: both show BEST 0 from a valid saved score, so the reload is unresolved in both. [Superbounce64](https://github.com/boburning/pinch64/issues/40#issuecomment-7675598823) Mupen64Plus-Next did not reach a comparable scene. |
| Ordinary save and cold return: Gopher64 1.2.4 and the installed Pinch64 `641d3f64` Qt player, SM64 first star, PC, default profiles | Both earned the star, saved, quit and reopened File A ×1 without intervention in storage. [Result](https://github.com/boburning/pinch64/issues/40#issuecomment-7752313433) | The Pinch64 run predates compiled RSP blocks by default ([#1140](https://github.com/boburning/pinch64/pull/1140)). No speed or audio claim. |
| Save states: Gopher64 1.2.4 and the staged Pinch64 `5ffa5bf8` Qt player, SM64, PC, each app's own state | Both continued correctly after a load. Pinch64 refused an older state after newer ordinary progress, so the newer save survived. Pinch64 audio resumed at once after a load; Gopher64 had about 0.5 s of near-silence. [Result](https://github.com/boburning/pinch64/issues/40#issuecomment-7820615557) | Gopher64 treats a load as a deliberate rollback that includes saves: loading the older state and then saving in the game reverted the save on disk. The comparison does not decide which policy is right. Gopher64 states survive a restart; the Pinch64 standalone state is a temporary session slot. No audio quality claim. |

The beta position from these results:

- Pinch64 matches the comparators on the placement, save and state
  continuation checks above. It protects ordinary progress more strictly than
  Gopher64 when a state is loaded.
- In the recorded runs (Pinch64 `158f7e0a` and `97ce7229`, Gopher64 1.2.4, PC),
  Gopher64 did comparable guest work about 2.8 times as fast unpaced. In the
  fixed-work case it finished at least 2.5 times sooner while held to its 60 Hz
  limit. These are distances on comparable work, not a matched speed claim,
  and they predate #1410 and #1426. The installed player still falls below 1×
  in demanding Kart
  [#1264](https://github.com/boburning/pinch64/issues/1264) intervals on `288d957d`. That gap belongs to #10 and #15.
- The open accuracy leads need independent references, not another emulator:
  RSP graphics time, and EEPROM busy behavior without status polling.

### Gopher64's interpreter economics

At `c1175d49034bfdf2f8380a18a736dd3b5bc06d19`, Gopher64 combines several mechanisms
whose costs should be considered together:

- CPU guest I-cache lines contain the original words and decoded handler pointers.
  A fill decodes eight words; a hit dispatches through the saved handler. This
  respects a cached instruction stream that can differ from backing RDRAM.
  The CPU still translates and checks the next event during ordinary instruction
  execution. This is function-pointer dispatch, not evidence of direct threading.
  [Caches](https://github.com/gopher64/gopher64/blob/c1175d49034bfdf2f8380a18a736dd3b5bc06d19/src/device/cache.rs) ·
  [CPU loop](https://github.com/gopher64/gopher64/blob/c1175d49034bfdf2f8380a18a736dd3b5bc06d19/src/device/cpu.rs#L261-L328)
- RSP IMEM has 1,024 decoded entries updated by writes/DMA. Native SIMD vector
  registers, accumulator slices and flags avoid repeatedly expressing all vector
  work as scalar byte operations. Bursts end at meaningful synchronization points.
  These mechanisms support arbitrary covered microcode, without requiring known
  graphics-task substitution. [RSP execution](https://github.com/gopher64/gopher64/blob/c1175d49034bfdf2f8380a18a736dd3b5bc06d19/src/device/rsp_cpu.rs) ·
  [Vectors](https://github.com/gopher64/gopher64/blob/c1175d49034bfdf2f8380a18a736dd3b5bc06d19/src/device/rsp_vu_instructions.rs)
- Direct segments, physical dispatch tables, small TLB front caches, a cached
  next-event deadline and narrow idle-loop recognition reduce common-path work.
  Pinch64 already has counterparts for several of these. The useful comparison
  is their observed cost and interaction, not whether the feature name exists.
  [Memory](https://github.com/gopher64/gopher64/blob/c1175d49034bfdf2f8380a18a736dd3b5bc06d19/src/device/memory.rs) ·
  [TLB](https://github.com/gopher64/gopher64/blob/c1175d49034bfdf2f8380a18a736dd3b5bc06d19/src/device/tlb.rs) ·
  [Events](https://github.com/gopher64/gopher64/blob/c1175d49034bfdf2f8380a18a736dd3b5bc06d19/src/device/events.rs)

There is no isolated benchmark establishing how much each mechanism contributes.
Gopher64 also uses different scheduling approximations, compatibility adjustments
and host targets. Its inspected build selects x86-64-v3 and specific ARM CPU
targets and uses an sse2neon bridge. Those conditions belong in a comparison;
Pinch64's supported host floor does not change with them.
[Target settings](https://github.com/gopher64/gopher64/blob/c1175d49034bfdf2f8380a18a736dd3b5bc06d19/.cargo/config.toml) ·
[ARM bridge](https://github.com/gopher64/gopher64/blob/c1175d49034bfdf2f8380a18a736dd3b5bc06d19/src/compat/aarch64.c)

History prevents overly simple conclusions. Gopher64 replaced dense TLB maps
with hash maps, then added small front caches; the code changes are clear, but
their inspected PRs provide no quantitative speed or memory result. More
consequentially, its burst scheduler later needed pending SP-status publication
and elapsed RSP time in DMA deadlines. Its hardware-benchmark-based timing
revision distinguishes target, access width, DMA direction and row count.
These are questions for Pinch64's #29/#497 calibration, not constants to copy.
[TLB change](https://github.com/gopher64/gopher64/commit/19432f33bab4e9423b2d970e4c9c3bc7cb5b86c4) ·
[Front cache](https://github.com/gopher64/gopher64/commit/7523c6afa85fb66585b906c190dfd36b4c97baee) ·
[Burst ordering repair](https://github.com/gopher64/gopher64/commit/7071e90579fb2ef5bece3adb2b89c3a50a60751d) ·
[Timing probes](https://github.com/gopher64/gopher64/commit/3ee52c6b6a95abf5d5c37c31ab55bb91f1c0e8d3)

**Decision:** retain Pinch64's reference/IR and current successful batching.
Evaluate a targeted original RSP SIMD path only after the existing opcode and
linked-code censuses, supplemented where necessary, show a gap. Scalar Rust source does not prove LLVM emitted
scalar instructions. Count conversion, selector, flag/accumulator, dispatch and
code-size costs, and retain portable continuation.
[Existing native opcode census](https://github.com/boburning/pinch64/issues/10#issuecomment-7605591751) ·
[Linked-loop inspection](https://github.com/boburning/pinch64/issues/32#issuecomment-7629357586)

The [December 16 Windows comparison](https://github.com/boburning/pinch64/issues/40#issuecomment-7759800013)
reported that Gopher64 v1.2.4 processed about 2.8 times as many fields
per second as Pinch64 `158f7e0a` with its shipping CPU selection across
three attract sequences.
Switching CPU engines made little difference there. Pinch64 read back and
hashed fields headlessly and used the difference between two runs.
Gopher64 presented to a window and timed the interval in process. Mario
had different graphics task counts, and the Gopher64 visual check was
missing. This suggests room to improve across games. It cannot isolate a
cause, establish like-for-like speed or predict installed gameplay.
Use [Pinch64 measurements](IMPLEMENTATION_PLAN.md#gameplay-efficiency)
to choose what to optimize.

### Graphics publication and historical source bytes

Gopher64's inspected integration tracks pending GPU reads/writes by timeline.
CPU/DMA reads wait on overlapping GPU writes; writes wait on overlapping reads
or writes. `SyncFull` signals work and schedules a modeled DP event without an
unconditional host wait at that point. Its renderer fork can snapshot CPU-owned
texture source bytes at enqueue, while retaining GPU dependencies for rendered
sources. That enqueue-time capture is available only with single-threaded command
processing in the inspected fork; Pinch64's command worker cannot inherit that
assumption. Delaying a load without preserving its source version would let a later
CPU write alter an earlier texture transfer.
[Integration and access checks](https://github.com/gopher64/gopher64/blob/c1175d49034bfdf2f8380a18a736dd3b5bc06d19/parallel-rdp/interface.cpp) ·
[Range tracker](https://github.com/gopher64/gopher64/blob/c1175d49034bfdf2f8380a18a736dd3b5bc06d19/parallel-rdp/rdram_tracker.hpp) ·
[Source-snapshot interface and worker restriction](https://github.com/gopher64/parallel-rdp-standalone/blob/c2d02a6c140775f34eca86b4c7c9af83598eac46/parallel-rdp/rdp_device.hpp#L144-L153)

The development history contains useful counterexamples. A once-per-VI full-sync
shortcut was removed after Custom Robo black screens. Reintroduced tracking
initially acknowledged intermittent text corruption. Later mirrored-memory
tracking had to account for retained GPU write masks: an old GPU write could be
replayed by a subsequent page download until an upload cleared the mask. A newer
change narrowed tracked rows to the scissor top to avoid unrelated live data.
This is an evolving correctness problem, not a ready-made tracker to translate.
[Full-sync repair](https://github.com/gopher64/gopher64/commit/7b8c549e8eee04284afeb7e62f84f2b33da55428) ·
[Tracking reintroduction](https://github.com/gopher64/gopher64/pull/573) ·
[Retained masks](https://github.com/gopher64/gopher64/pull/1414) ·
[Scissored rows](https://github.com/gopher64/gopher64/pull/1472)

paraLLEl-RDP's author documented related lessons in 2020. The rewrite replaced a
difficult framebuffer-coherency design with direct RDRAM compute access, while
retaining synchronization for CPU feedback. A later update explained that
starting frame contexts too frequently destroyed overlap, and that submitting
each small render pass separately performed poorly; tiny passes needed grouping
and large passes useful earlier submission. This is documented developer
rationale. Pinch64 already reuses the renderer's pass and hazard machinery and
should avoid recreating it inside the core.
[Rewrite rationale](https://www.libretro.com/index.php/reviving-and-rewriting-parallel-rdp-fast-and-accurate-low-level-n64-rdp-emulation/) ·
[Submission history](https://www.libretro.com/index.php/parallel-rdp-update/) ·
[Pinned device operations](https://github.com/Themaister/parallel-rdp/blob/1cecd042b2619bc505c12bfdc713808386f2b54d/parallel-rdp/rdp_device.cpp)

Pinch64 currently publishes native/hidden changes and a complete TMEM copy through
a synchronous host boundary. Its zero-guest-time DPC model and deferred tick tail
are explicit provisional choices. Dirty ranges and clipped readbacks already
exist; the problem is not an unconditional full-RDRAM copy. The bounded
load/draw window already demonstrates that host completion can move while the
qualified guest observations remain fixed.
[DPC model](https://github.com/boburning/pinch64/blob/b6c67cc6b41843f4d044da15b73871e90dcb1406/crates/pinch64-core/src/dp.rs) ·
[Publication](https://github.com/boburning/pinch64/blob/b6c67cc6b41843f4d044da15b73871e90dcb1406/crates/pinch64-host/src/render.rs#L379-L480) ·
[Existing window](https://github.com/boburning/pinch64/blob/b6c67cc6b41843f4d044da15b73871e90dcb1406/crates/pinch64-core/src/reference/rdp_window.rs)

The complete local experiment history changes the disposition of the apparent
opportunities. These are already tested alternatives, not new audit proposals:

| Existing graphics experiment | Evidence and retained disposition |
| --- | --- |
| Broader cache/COP1 admission | The first refusal census, complete I-cache-line proof, clean D-cache/COP1 transfers and later dirty-victim/source-write accounting already exist. The newer one-cold-I-cache-fill trial preserved literal 48-clock stalls, last-byte overlap, refusal boundaries and both actual memory modes, but steady retail regressed in both launch orders. Keep the qualified guard; another full-line-fill experiment would duplicate this work. [Initial census](https://github.com/boburning/pinch64/issues/9#issuecomment-7607986161) · [Dirty-victim proof](https://github.com/boburning/pinch64/issues/9#issuecomment-7614083173) · [One-fill disposition](https://github.com/boburning/pinch64/issues/9#issuecomment-7628974837) |
| Owned source versions, bounded epochs/readback and CPU/AI/VI continuation | Source mutation, hidden/TMEM/VI effects, bounded lifecycle/injected-failure cases and actual imported/mirrored execution were exercised. Full host restore, device loss and other unexecuted failures remained pending. A passive 49.83% pairing ceiling shrank under executable guards. The broader candidate removed 21,004 steady publications but slowed steady play by 1.250 seconds and the complete loop by about 3.917 seconds. Preserve the measured deferral. [Passive versus guarded reach](https://github.com/boburning/pinch64/issues/9#issuecomment-7612553690) · [Executable proof](https://github.com/boburning/pinch64/issues/9#issuecomment-7613756901) · [Full-route result](https://github.com/boburning/pinch64/issues/9#issuecomment-7615123838) |
| Direct imported writes and Draw→Load joining | Direct imported source writes improved a full-loop measure but worsened steady play. The separate version-preserving Draw→Load path also regressed. These are existing negative comparisons, not missing zero-copy or ordering designs. [Direct writes](https://github.com/boburning/pinch64/issues/9#issuecomment-7620093525) · [Draw→Load](https://github.com/boburning/pinch64/issues/9#issuecomment-7620466267) |
| Co-submission and compatible native-pass retention | Both unconditional and successor-confirmed co-submit candidates lost retail throughput despite short/public gains. An 18.2% native-pass reduction also failed to transfer to runtime benefit. Fewer submissions/passes alone do not justify adoption. [Co-submit](https://github.com/boburning/pinch64/issues/9#issuecomment-7623470611) · [Confirmed successor](https://github.com/boburning/pinch64/issues/9#issuecomment-7623958455) · [Pass-retention result](https://github.com/boburning/pinch64/issues/9#issuecomment-7625389156) |
| Unchanged-TMEM omission and larger numeric windows | Conditional TMEM readback failed to establish a native gain; draw-only omission also failed its software-Vulkan screen. A later duplicate claim was closed without rerunning it. Cap-three found zero additional eligible draws under existing bounds; the broad-cap screen found only a 1.57% optimistic additional-publication ceiling. Retain these dispositions. [Native TMEM result](https://github.com/boburning/pinch64/issues/9#issuecomment-7599255905) · [Draw-only result](https://github.com/boburning/pinch64/issues/9#issuecomment-7607509041) · [Duplicate closed](https://github.com/boburning/pinch64/issues/10#issuecomment-7622558523) · [Cap three](https://github.com/boburning/pinch64/issues/9#issuecomment-7606942323) · [Broad-cap ceiling](https://github.com/boburning/pinch64/issues/9#issuecomment-7607835422) |

**Decision:** retain paraLLEl-RDP/Vulkan and the qualified bounded publication
design; defer the tested broader alternatives. This audit establishes no new
graphics redesign premise. Reopening E05 needs a materially changed mechanism,
host/workload condition or independently supported missing assumption, explaining
why the prior results no longer decide it. #614's isolated host Load Block path
is distinct and remains under its existing owner. Changing modeled DPC completion
timing still requires separate #29 hardware evidence. Imported host-coherent
memory does not permit host/GPU races; every actual observer, source version,
pending operation and failure generation remains part of the contract.

**E05 reopened by #716 (deferred publication).** The mechanism differs from
the ledger above: no source versions, staging or guard windows. The core keeps
a conservative page footprint of unpublished output and checks it on every
guest RDRAM access path and device DMA start, so the host publishes a whole
batch at the first possible observer, a few times per field. The merged
implementation preserves the renderer pass at each original submission so later
draws can reload the earlier pass's stores.

In 3,600-field Windows headless runs on the RX 9070 XT, the merged implementation
reached 39.0 Mario Kart 64, 44.5 Ocarina of Time and 22.4 Super Mario 64 fields per
second over requests 300–3,600. The recorded gains over immediate publication
were 1.64×, 1.46× and 1.90× respectively, with matching guest ticks, field
outcomes, scanout, audio and final state digests. The earlier, faster prototype
flattened the render passes and failed the framebuffer witnesses reviewed in
#716. On the normal paced Windows Ocarina of Time route, the merged implementation
improved the 1,200 outdoor fields from 0.416× to 0.625× guest speed and reduced
WASAPI underruns from 404 to 249.
[Merged headless measurements](https://github.com/boburning/pinch64/issues/10#issuecomment-7655910431) ·
[Pass-boundary witnesses](https://github.com/boburning/pinch64/pull/716) ·
[Paced Windows measurements](https://github.com/boburning/pinch64/issues/10#issuecomment-7655534460)

The transferable coverage questions are historical source mutation, retained
mirrored write masks, scissor-clipped live data and offset feedback. Existing
Pinch64 tests already cover many of them; establish a missing expectation before
adding another test. Avoid optimizing transferred bytes in isolation: PCSX2's
developers explicitly found cases where one larger download beats several smaller
readbacks. The objective is total submission, wait, copy and observation cost.
[PCSX2 rationale and measured scope](https://github.com/PCSX2/pcsx2/pull/14541) ·
[Merged change](https://github.com/PCSX2/pcsx2/commit/4b76157b9e0be3b7a8937d93e981c4380cce35b4)

### Broader engineering lessons and limits

| Source and inspected mechanism | Pinch64 disposition |
| --- | --- |
| **ares** bounds CPU regions by event/clock targets; **Mupen64Plus** prepares cached interpreter records and branch forms. **Project64** recently repaired interrupt/timer exits after COP0 changes and reverted an RSP cache-size choice that caused excessive rebuilding. [ares](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/cpu.cpp#L56-L184) · [Mupen](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/src/device/r4300/cached_interp.c) · [Project64 exits](https://github.com/project64/project64/commit/382c1a26b19057f87972c1eb9e9211533ff638c7) · [Cache churn](https://github.com/project64/project64/commit/922ced1cd9dcc54aa1830ba53de8b17b7bf03e09) | **Retain/refine** bounded execution and exact exits. A timer deadline does not cover an intervening DMA memory observer. Bigger caches and more prepared fields are hypotheses, not inherently better designs. |
| **CEN64** models pipeline/interlock/fault timing; its v0.3 maintainer described the limit of continuing small interpreter optimizations. **MiSTer N64** models hardware concurrency but also has FPGA timing compromises and software-derived subsystems. [CEN64 pipeline](https://github.com/n64dev/cen64/blob/e0641c8452a3ae8edcd2bf4e46794bb4eaafc076/vr4300/pipeline.c#L484-L540) · [Historical rationale](https://github.com/n64dev/cen64/releases/tag/v0.3) · [MiSTer source](https://github.com/MiSTer-devel/N64_MiSTer/tree/5725381706e0710c1eb6d38b46f6675fc05a12ce/rtl) | **Retain** hardware-led calibration without making a complete cycle simulator a beta prerequisite. FPGA implementation is useful comparison evidence, not original-console truth by definition. |
| **PPSSPP** consolidated CPU native backends around shared IR, moved optimization metadata out of guest memory, and added bounded interpreter block chaining. Its compile-cost work separates analysis, optimization, code generation and publication. [IR consolidation](https://github.com/hrydgard/ppsspp/pull/22563) · [Shadow metadata](https://github.com/hrydgard/ppsspp/commit/f70df399ab3fd58ac36aae79622f55717d137d13) · [Chaining](https://github.com/hrydgard/ppsspp/commit/9df6ba203141520f2747dbc5afe9981478ece4ab) · [Compile stages](https://github.com/hrydgard/ppsspp/commit/5108c39cec5321c27710f591a4fe0f6c1c41da84) | **Reaffirm** D03/D29 shared semantic facts for real consumers and metadata outside guest bytes. Inspect linked code on each claimed host before choosing dispatch. PSP/HLE scheduling and upstream speed reports do not establish N64 behavior or Pinch64 gains. |
| **Dolphin** reconstructs pre-fault state and unlinks incoming/outgoing native edges; **QEMU** documents state-specialized blocks, precise recovery and dispatcher returns when changes may unmask interrupts. [Dolphin faults](https://github.com/dolphin-emu/dolphin/blob/18e22a31290c16bbe7d313c43f0eb8f9bed6ec9d/Source/Core/Core/PowerPC/Jit64/Jit.cpp#L1213-L1251) · [Link retirement](https://github.com/dolphin-emu/dolphin/blob/18e22a31290c16bbe7d313c43f0eb8f9bed6ec9d/Source/Core/Core/PowerPC/JitCommon/JitCache.cpp#L478-L523) · [QEMU rationale](https://github.com/qemu/qemu/blob/20c0565dea3cafee2ac9f1e9e28b4ee2b1df7746/docs/devel/tcg.rst) | **Retain** Cranelift and current owned synchronous calls. Add incoming-link retirement and stale-job publication checks if those mechanisms are introduced; do not prebuild them. Keep delay-slot faults and instruction-cache visibility independently tested. |
| **DuckStation** and **PCSX2** vary write protection, code comparison/revalidation and fallback for frequently changing or mixed code/data pages. Their comments explain churn and policy costs. [DuckStation](https://github.com/stenzek/duckstation/blob/ada62605141b8847e8d85d90ff978ba9c5228a1d/src/core/cpu_code_cache.cpp#L646-L716) · [PCSX2](https://github.com/PCSX2/pcsx2/blob/cf68d519363259a07ac114a8aecb4bf9080fcd50/pcsx2/x86/ix86-32/iR5900.cpp#L2020-L2103) | **Defer** fastmem/page-protection machinery until current validation cost warrants it. N64 cached instructions can remain old after backing RAM changes. Exact guest fetch visibility remains authoritative. DuckStation is a design comparator; its inspected [license](https://github.com/stenzek/duckstation/blob/ada62605141b8847e8d85d90ff978ba9c5228a1d/LICENSE) is CC-BY-NC-ND-4.0, not a reusable GPL dependency. |
| **RPCS3** stores observed SPU guest code and reanalyzes/compiles it locally with managed workers. [Observed programs](https://github.com/RPCS3/rpcs3/blob/33afa21ffc9df88724b54fe610661dff569353ef/rpcs3/Emu/Cell/SPUCommonRecompiler.cpp#L731-L833) · [Preparation](https://github.com/RPCS3/rpcs3/blob/33afa21ffc9df88724b54fe610661dff569353ef/rpcs3/Emu/Cell/SPUCommonRecompiler.cpp#L970-L1061) | **Retain** D21's staged comparison: demand execution, local portable hints, useful preparation, then native artifacts only if justified. Measure startup plus play, unused preparation and foreground contention. |
| **N64Recomp/N64ModernRuntime/RSPRecomp** use known function/overlay structure and host services; configured static RSP handling simplifies DMA/status. **RT64** separates native RAM effects from enhanced/interpolated presentation. The [pinned comparison below](#recompilation-and-native-ports) records these assumptions and their history. | **Reaffirm** D29/D30. Use symbols and control-flow recovery for diagnosis/preparation; prove an equivalent routine or service can return to ordinary execution at each exposed boundary. Full decompilation is unnecessary, but recognized code is not proof of an equivalent replacement. Defer a separate port runtime and dual authoritative renderers. |
| **Mupen64Plus-Next** fixed EGL integration by using the frontend-owned current display rather than opening another default display. **simple64X** continues a Windows/Mupen-derived product branch; **Joey64** has the existing pinned Android automation audit. [EGL repair](https://github.com/libretro/mupen64plus-libretro-nx/commit/8623e490a8773fcb6c10f424cebbdb0ac44e88ea) · [simple64X](https://github.com/GamesExObscura/simple64X/tree/59673bdcea962732c981fb8610c65ffe224554e9) · [Joey64](JOEY64_RESEARCH.md) | **Retain** frontend ownership, shared Rust/SDL services and shared machine policy. New standalone integration follows [Slint](SLINT_MIGRATION.md#future-roadmap-work); recorded Qt journeys remain baseline evidence. Compare exact recovery/input/package journeys, not marketing feature parity. No new settings database or plugin/backend selection layer is justified. |

### fn64 discovery and verification

December 15, 2026 source comparison at [fn64 59a90ebd](https://github.com/fn64/fn64/tree/59a90ebd0241a9c341663fdd0f2b31cf06e6f680).
The [three experiments](IMPLEMENTATION_PLAN.md#fn64-follow-through) use existing
owners. External game and performance results were not reproduced here.

- **Discovery.** [Owner proof](https://github.com/fn64/fn64/blob/59a90ebd0241a9c341663fdd0f2b31cf06e6f680/crates/fn64-discover-core/src/owner_proof/mod.rs) separates a candidate
  function from a justified extent. [Block packs](https://github.com/fn64/fn64/blob/59a90ebd0241a9c341663fdd0f2b31cf06e6f680/crates/fn64-discover-core/src/block_pack/mod.rs)
  can describe spans without complete functions or embedded instructions.
  [Boot capture](https://github.com/fn64/fn64/blob/59a90ebd0241a9c341663fdd0f2b31cf06e6f680/crates/fn64-discover-core/src/boot_capture.rs) repeats early execution to recover
  transformed code. Borrow the distinction between predictions and validated
  inputs. Repeated boot leaves unseen paths open. Skip full ROM reconstruction,
  mandatory function recovery and generated per-game builds.
- **Execution.** [Fallback](https://github.com/fn64/fn64/blob/59a90ebd0241a9c341663fdd0f2b31cf06e6f680/crates/fn64-cpu-runtime/src/fallback.rs) pairs generated runners with
  interpreted MIPS behind common exits. [Dynamic storage](https://github.com/fn64/fn64/blob/59a90ebd0241a9c341663fdd0f2b31cf06e6f680/crates/fn64-cpu-runtime/src/dynamic_store.rs)
  caches decoded work. Neither proves a faster native backend for Pinch64.
  Keep Cranelift, guest-visible instruction checks, low-level RSP execution
  and canonical restore. Recognized services still need D30 equivalence.
  Compare a loaded block at a time before considering broader preparation.
- **Verification.** [Input probes](https://github.com/fn64/fn64/blob/59a90ebd0241a9c341663fdd0f2b31cf06e6f680/docs/STAGE-D.md) can detect a response in
  a menu. The [ledger reconciliation](https://github.com/fn64/fn64/blob/59a90ebd0241a9c341663fdd0f2b31cf06e6f680/docs/CORPUS-LEDGER.md#reconciliation-at-first-ingest-2026-12-14)
  found duplicate images and missing per-ROM evidence. Keep cold discovery,
  capture-assisted preparation, actual execution and completed objectives
  separate. Use [timing checks](https://github.com/fn64/fn64/blob/59a90ebd0241a9c341663fdd0f2b31cf06e6f680/docs/TIMING-FIDELITY.md) and bounded
  [unmodeled-path counts](https://github.com/fn64/fn64/blob/59a90ebd0241a9c341663fdd0f2b31cf06e6f680/docs/UNMODELED-CENSUS.md) to investigate silent errors.
  Avoid a second database, private-ROM CI or stage-based playability ratings.
- **Graphics and performance.** [Synthetic replay](https://github.com/fn64/fn64/blob/59a90ebd0241a9c341663fdd0f2b31cf06e6f680/docs/RENDERER-TASK-REPLAY.md)
  and [raw DPC vectors](https://github.com/fn64/fn64/blob/59a90ebd0241a9c341663fdd0f2b31cf06e6f680/docs/RDP-SILICON-VECTORS.md) suggest exchanging authored
  cases for disputed results such as [one-cycle LOD](https://github.com/boburning/pinch64/issues/1214).
  Record initial state, commands and affected color, depth and coverage.
  Separate VI presentation and independent hardware evidence. Prefer existing
  #30 fixtures. Check shared source assumptions before treating agreement as
  corroboration. The [performance baseline](https://github.com/fn64/fn64/blob/59a90ebd0241a9c341663fdd0f2b31cf06e6f680/docs/PERF-BASELINE.md) illustrates
  how short logo runs miss later stalls. Keep paced gameplay and live audio
  under existing M5 qualification. No renderer switch follows.
- **Reuse and collaboration.** The [discovery manifest](https://github.com/fn64/fn64/blob/59a90ebd0241a9c341663fdd0f2b31cf06e6f680/crates/fn64-discover-core/Cargo.toml)
  pulls in runtime, ABI and code generation. Prefer a development-only
  comparison on authored overlays or delay slots. Consider the dependency-free
  [diff crate](https://github.com/fn64/fn64/blob/59a90ebd0241a9c341663fdd0f2b31cf06e6f680/crates/fn64-diff/Cargo.toml) only if its checkpoint semantics fit a
  missing comparison. Check file licenses, notices and provenance before reuse.
  Respect [fn64's clean-room rules](https://github.com/fn64/fn64/blob/59a90ebd0241a9c341663fdd0f2b31cf06e6f680/AGENTS.md) by exchanging independently
  authored permissive fixtures and observations without GPL implementation
  material, private traces or game-derived code.
- **Existing scope.** Poll-indexed [lockstep tests](https://github.com/fn64/fn64/blob/59a90ebd0241a9c341663fdd0f2b31cf06e6f680/docs/NETPLAY.md) inform
  M6-03 and replay after local multiplayer. They establish no retail session
  here. Keep archive selection, progress protection, presentation enhancements
  and frontend delivery with M4–M6. No new shell, relay, hosted service,
  orchestration framework or review policy is needed for these experiments.

### Execution references beyond fn64

December 15, 2026. These source observations inform the
[execution research priorities](IMPLEMENTATION_PLAN.md#execution-research-priorities).
No comparator benchmarks or game claims were reproduced.

- [Vibe64](https://github.com/MarkMcCaskey/vibe64/blob/8309907e09e2e0eb433a5bdc864946d4e5d5b1ae/crates/n64-core/src/jit/dynarec.rs) queues initial and
  promoted Cranelift jobs from snapshots, checks page generations and counts
  stale results. Test scheduling separately from optimization. Its thresholds
  and physical page checks cannot establish Pinch64's fetch visibility.
- Plaid's [repair observations](https://github.com/sting-raider/Plaid/blob/cacfcc3085eaa0b7328aa8c58fcbd29960abd09d/crates/plaid-core/src/repair.rs) and
  [symbol recall](https://github.com/sting-raider/Plaid/blob/cacfcc3085eaa0b7328aa8c58fcbd29960abd09d/crates/plaid-core/src/recall.rs) suggest measuring
  discovery with a withheld answer key. Its [partial RSP overlay](https://github.com/sting-raider/Plaid/blob/cacfcc3085eaa0b7328aa8c58fcbd29960abd09d/research/rsp-scalar-prefix-overlays.md)
  motivates a synthetic regression. Keep ordinary fallback for unknown code.
- n64js varies [active invalidation](https://github.com/hulkholden/n64js/blob/bb5b61cf4302a4d5a61d374b476cc33bf7a77cb0/src/cpu/r4300_cache_active_fragment.test.js)
  across slots and profiling states. Its [failure capture](https://github.com/hulkholden/n64js/blob/bb5b61cf4302a4d5a61d374b476cc33bf7a77cb0/src/inventory/failure.js)
  and [report replay](https://github.com/hulkholden/n64js/blob/bb5b61cf4302a4d5a61d374b476cc33bf7a77cb0/src/inventory/replay.js) separate original evidence
  from later classification. Use existing case reports and native block tests.
- v64recomp checks [routine bodies and callees](https://github.com/polaco1782/v64recomp/blob/90f8d4364cd516dedeb95d3bab1e5a96958a395e/tools/native_hooks.py)
  and generates [RSP entries](https://github.com/polaco1782/v64recomp/blob/90f8d4364cd516dedeb95d3bab1e5a96958a395e/tools/rsp_recompile.py) from declared images.
  Test contextual recognition without requiring profiles, a separate static
  RSP backend, per-title builds or [live module replacement](https://github.com/polaco1782/v64recomp/blob/90f8d4364cd516dedeb95d3bab1e5a96958a395e/docs/live-repair.md).
- sarchar/n64 offers [x86 vector examples](https://github.com/sarchar/n64/blob/c0bb65791778455b244caa14a87d279d53ecf561/src/rsp.rs) and
  [debugger watchpoints](https://github.com/sarchar/n64/blob/c0bb65791778455b244caa14a87d279d53ecf561/src/debugger.rs). Consult these for a measured
  operation or M6-22 use case. The [Pinch64 profile](https://github.com/boburning/pinch64/issues/32#issuecomment-7738539732)
  points to dispatch costs. Keep portable arithmetic and measure before adding
  intrinsics or another debugger.

Keep branch fusion and register facts under M3-02. These comparisons supply
no basis to replace Cranelift or paraLLEl-RDP, require complete discovery,
add a browser target or expand the existing enhancement and handheld scope.

### PPSSPP 2.0 applicability

The [December 9 release](https://www.ppsspp.org/news/release-2.0/) is useful prior
art, with different hardware and product boundaries. PSP's 32-bit Allegrex CPU
includes a VFPU and has no MMU; its [GE is fixed-function](https://www.ppsspp.org/docs/psp-hardware/gpu/ge-overview/).
N64 execution includes VR4300 translation/cache visibility, arbitrary RSP
microcode and RDP/VI observations. PPSSPP's existing HLE operating-system boundary
also differs from Pinch64's shared guest machine and optional native equivalents.
[Allegrex](https://www.ppsspp.org/docs/psp-hardware/cpu/allegrex-overview/) ·
[PPSSPP boundary](https://www.ppsspp.org/docs/development/getting-started/) ·
[N64 execution resources](https://ultra64.ca/files/documentation/online-manuals/man-v5-2/allman52/pro-man/pro04/04-02.htm) ·
[N64 linked kernel](https://ultra64.ca/files/documentation/online-manuals/man/pro-man/pro06/06-01.html)

| Lesson and source | Applicable disposition |
| --- | --- |
| Generated [CPU equivalence comparisons](https://github.com/hrydgard/ppsspp/pull/22551), with [documented limits](https://github.com/hrydgard/ppsspp/blob/v2.0/docs/cpu-equivalence.md) | **Evaluate narrowly** under M3-02/#2 and M5-01/#38. Vary an already-supported native family, prove generated execution and observe relevant intermediate boundaries. Reuse current fixtures and independent expectations; backend agreement alone cannot validate N64 timing. No general CPU/RSP fuzzing or second hardware-oracle initiative. |
| [Background save work](https://github.com/hrydgard/ppsspp/pull/22667) and its [follow-up](https://github.com/hrydgard/ppsspp/pull/22668) | **Measure first** under M4-03/#36 and M4-04/#11 with the Slint standalone integration in #370. Distinguish small ordinary saves from snapshots and capture from encoding/storage. Add bounded host work only for measured stalls, preserving ordered durable commits and restored-session identity. Libretro retains its own frontend contract. |
| Shared IR and metadata outside guest bytes; [compile-cost attribution](https://github.com/hrydgard/ppsspp/pull/23035) | **Reaffirm** existing CPU/RSP separation, Cranelift and code-lifetime owners. Prioritize the measured whole-session bottleneck. E12/E14 cache/preparation remains conditional; equal restored RAM alone does not establish instruction-view, mapping, mode, contract or link validity. No compiler migration or new shadow-map project. |
| [Selective LLE of original media modules above HLE codecs](https://www.ppsspp.org/docs/development/ppsspp-internals/media-engine/) | **Retain E17/E18's own experiments**, including their early executable entry points. Reintroducing PSP modules above an existing HLE boundary does not prove benefit from replacing an N64 statically linked service with host behavior. Recognition still needs independently qualified effects and ordinary continuation. No firmware/HLE expansion follows from this release. |
| [Qt removal](https://github.com/hrydgard/ppsspp/pull/22053), [GE tessellation](https://github.com/hrydgard/ppsspp/pull/21844) and [skinning changes](https://github.com/hrydgard/ppsspp/pull/21921) | **Apply the approved Slint product direction and retain the graphics strategy.** The planned Slint player, SDL diagnostic and libretro adapter have distinct consumers. Moving hardwired PSP GE work between host CPU/GPU does not select an implementation for arbitrary RSP code or compute-based RDP. Reuse paraLLEl-RDP's replay/conformance tools plus whole-machine observations; a different GPU API needs Pinch64-specific evidence. |
| [Low-latency pacing](https://github.com/hrydgard/ppsspp/pull/23026), [headless tools](https://github.com/hrydgard/ppsspp/pull/22975) and [oracle-led VFPU research](https://www.ppsspp.org/news/vfpu-math-re/) | **Use existing owners and methods.** M4-04 preserves guest AI DMA/PCM/event timing while reducing avoidable host delay; upstream sleep/buffer numbers are not targets. #454/#38/#41 package useful existing diagnostics when a consumer needs them. Hardware-derived expectations and scoped host qualification already apply; no new debugger, governance layer or required device matrix. |
| [Cheat management](https://github.com/hrydgard/ppsspp/pull/21682), [save export](https://github.com/hrydgard/ppsspp/pull/23040) and [named states](https://github.com/hrydgard/ppsspp/pull/22290) | **Reuse product scope.** M6-25 owns N64 cheat semantics, revision identity and invalidation before optional catalog breadth. M4-03 and the Slint journey under #370 own safe progress export and state usability; the existing Qt player's Copy saves behavior is a porting baseline. Auto/navigation and compressed loading keep their current owners. These lessons do not add another settings inventory or expand beta scope. |

The [follow-through plan](IMPLEMENTATION_PLAN.md#comparative-engineering-follow-through)
owns the two
refinements. Neither is an implementation or performance claim, and neither
reopens repaired restore defects or previously rejected optimization experiments.

### Independence, coverage and remaining uncertainty

Gopher64's maintainer explicitly describes the CPU/cache implementation as
original and most RSP opcodes as derived from ares. ModernRuntime's RSP vector
headers also credit ares. paraLLEl-RDP integrations share renderer lineage and
its Angrylion comparison history; paraLLEl-RSP credits CEN64 and other work.
Mupen64Plus, Next, simple64 descendants and Joey64 are related implementations.
Agreement must be attributed at the specific subsystem. Use discrepancies to
select hardware or independently authored probes; do not count related projects
as independent votes.
[Gopher developer explanation](https://github.com/gopher64/gopher64/discussions/386) ·
[ModernRuntime attribution](https://github.com/N64Recomp/N64ModernRuntime/blob/e4342ae030a9d94aa97a81aafd3368ed7daa74df/librecomp/include/librecomp/rsp_vu.hpp) ·
[RSP credits](https://github.com/libretro/parallel-rsp/blob/9ab776a2ce28899769c4f911403234cac62fc799/CREDITS.txt)

Angrylion and GLideN64 remain useful external raster/feedback and texture-format
comparators. Their global state, compatibility modes, HLE assumptions or legacy
terms do not justify adding shipping backends. The [primary-source inventory](#emulation-graphics-and-performance-counterexamples)
and [hardware fixtures](#hardware-and-independently-authored-fixtures) retain
their exact references. Product, cartridge identity, peripherals, persistence,
input, diagnostics, libretro and packaging use the existing
[product research](PRODUCT_RESEARCH.md), [hardware research](HARDWARE_RESEARCH.md),
[peripheral inventory](PERIPHERALS.md) and [dependency policy](DEPENDENCIES.md).
The [follow-through table](IMPLEMENTATION_PLAN.md#comparative-engineering-follow-through)
maps the additional questions to existing acceptance and owners.

Prioritize the payoff of a distinct RSP SIMD design and actual paced-player
gains. Apply the [comparison criteria](TESTING.md#external-performance-comparisons)
before spending more time on another emulator. Revisit broader graphics
windows only when a proposal accounts for previous results. The source
review leaves these experiments open. Missing rationale remains unknown. Upstream
contribution restrictions are respected, and the inspected source or a public
repository license does not authorize incorporating reconstructed game data.

## Where research enters the machine

Use the content loader and diagnostic tools already in place. Any later
preparation uses the demand path and scheduler qualified under M3-02/M3-03.
Keep descriptive inputs outside canonical state and ordinary play independent of
research files, services and connectivity. A debugger may display a verified name
or a labeled tentative match. Preparation may propose a bounded list of entries
for the ordinary decoder and compiler to inspect. The machine still determines
which instructions and addresses are executable at each dispatch.

| Input | What it establishes | Allowed first use |
| --- | --- | --- |
| Actual fetches, guest state and event observations | What the measured run saw, in its declared execution and hardware envelope | Replay alignment, validation and profile collection. Hardware-derived observations have separate provenance and scope. |
| Locally verified revision, bytes, mappings and load events | Facts about the specified image and observed code generation | Bind diagnostics or candidate entries to that context. An exact image validates identity only. |
| External labels, inferred extent, code/data and control-flow guesses | Hypotheses, scoped to the source or signature | Annotate or prioritize investigation. Preserve ambiguities and unknown targets. |
| Verified candidate locations, ranges and observed edges | Possible work for the ordinary decoder and compiler | Prepare under the same lifetime, guards, event limits, and exit rules as demand execution. Edges may bias layout or prediction. |
| Independently qualified native equivalent | Behavioral evidence for declared code, state and observation conditions | A scoped substitution under D30 and the ordinary continuation contract, or an explicitly separate runtime contract. |
| Proposed substitutions, patches and rendering tags | A candidate change with its own qualification boundary | Identify and validate it separately from recognition and preparation; game modifications require explicit intent. |

Start with ELF symbols and section information where available. Use `readelf`,
`nm` or `addr2line` on an explicitly selected local build. N64Recomp symbol TOML
is a candidate when exact ROM offsets, VRAM, lengths and relocation fields add
value beyond ELF. Splat splits and symbol syntax are useful at development time;
project-specific YAML, Python segment handlers and patch configuration stay out
of the runtime. Formats express different claims. An ELF section can include
padding or data, and a reconstructed map can be incomplete or address a different
revision. CPU virtual address, ROM offset, physical address, overlay identity
and instruction-cache generation have different meanings.

A future importer should accept only the demonstrated subset of one upstream
format, with deterministic generation, bounded input and an explicit supported
version or pinned source convention. Record revision, input digest, generator
version, applicable address space and source provenance. Use the existing
normalized SHA-256 identity with its exact size and normalization semantics.
External CRC, header IDs and database hashes are lookup keys. Map them only to
verified local identities, without implicitly trimming padding, repairing dumps,
or aliasing mods or regions. A patch or changed executable produces different
identity or runtime code visibility. Unknown images can still use local
observations. [M4-01 owns hardware defaults](https://github.com/boburning/pinch64/issues/34).

A candidate is checked against the bytes it claims to describe. For relocated or
decompressed code, use the loaded words and mapping at the guest visibility
boundary. Exact input digests and reproducible decode matter more than an upstream
label. Check extent, arithmetic, instruction alignment, overlap, format and
resource bounds. Skip unsupported versions and invalid data, leave disputed
ranges unprepared when the evidence cannot disambiguate them, and keep unrelated
valid data usable when the format permits independent validation. Diagnostics
retain raw addresses and show provenance for ambiguous names. Observed edges and
jump tables remain incomplete until guards and fallback cover other targets. Use
a private versioned result only when a consumer actually needs a persisted result.
A database, service, plugin system or new package manager has no demonstrated
role. Unsupported optional data leaves ordinary play available offline.

Project the demonstrated fields into a small internal representation only when
a consumer needs them. Begin with sections, loaded mappings, observed entries,
candidate ranges and relevant relocations; add richer types or engine context
for an identified use. Selective local counters may supply useful observations
at measured cost. Expensive inference and detailed tracing remain explicit
analysis work. Runtime collection does not imply automatic export.

## Execution and cross-game reuse

Use the reference path, semantic IR and qualified native lowering under one
machine contract. Demand execution, local preparation and static discovery
feed the same qualified compiler and code owner. Measure block formation,
dispatch, guarded direct linking, indirect target prediction, register use,
helper memory traffic and event exits
with ordinary JIT first. Pinch64 can move work earlier after qualifying code
lifetime. Scheduling, register allocation and instruction selection should use
the selected compiler unless a measured limitation warrants another experiment.

1. Compare demand native execution with the fastest qualified reference/IR
   baseline. Count actual native execution, fallback causes and boundary exits.
2. Evaluate persistent code for compatible local artifacts only. A hash and
   format check can detect mismatches or corruption. A supplied native artifact
   still lacks trust. Load locally generated code through the qualified code
   owner, including target/ABI, guest-visible words, patches, mapping and mode,
   compiler and lowering versions, rebuildable storage, and safe relocation.
3. Compare bounded preparation from prior local observations with the same
   scheduler/compiler and with preparation disabled. Persistent reuse changes
   how often compilation runs. Preparation changes when and what it compiles.
4. Add one metadata-assisted arm only for an observed gap in local preparation.
   Prefer an exact-revision candidate that resolves an unobserved useful target
   or an overlay. Compare the increment against local preparation under the
   same budgets. Revalidate before publish and at execution according to M3-03.
5. M6-01 can compare broader discovery or profile-guided regions. Use local block
   and edge counts to prioritize work, keeping valid alternate exits and full
   state reconstruction. Ask separately whether static reach, optimization or
   scheduling earned the benefit. Ahead-of-time emission alone predicts no
   steady-state speedup.

These experiments consume their relevant lifetime and publication contracts.
In-memory preparation can proceed without waiting for a persistent-cache
disposition; include adopted reuse in later comparisons. Diagnostic analysis and
bounded native-service experiments can start once their own consumer/callback
contracts exist. Cache adoption and whole-milestone closure are unnecessary for
those research results.

Background work reads immutable data and never mutates the guest. Bound CPU,
RAM, storage and contention. Keep native code under the owning host lifecycle,
including executable-memory policy, teardown and suspend/resume. Hosts lacking
a qualified native backend retain reference or IR execution within their supported
scope. libretro continues to own pacing, presentation and save delivery. Invalidation follows actual CPU fetch visibility,
including aliases, cache operations and CPU or DMA writes. Restore retires or
rejects stale work. Do not skip precise exceptions, interrupt checks, pending
DMA/device completions or observation boundaries. Publish only complete valid
code, and retain it while active work can reach it. Missing or rejected work
falls through within the running session at the same canonical state. The RSP
retains its own instruction and IMEM visibility, DMA, status, vector accumulator
and flag contract. Known RSP microcode identities may help profiling or fixture
selection without displacing arbitrary LLE execution.

For libultra, libc, math, compression, audio, middleware, shared engines and
compiler idioms, begin with exact spans or explicit relocation-aware signatures
from eligible sources. Confirm context using adjacent calls, constants, overlay
loader provenance, or full loaded bytes. Toolchain, optimizer, code folding,
region, SDK revision and hack differences cause misses and ambiguities. Measure
precision with positive examples, near matches from different builds and a held-out
title. Prefer the correct unknown result over accepting ambiguous matches. A
useful cross-game result means less diagnostic work or better preparation in a
title whose exact map was unavailable. A match never proves that a native equivalent
preserves timing, overflow/FPU flags, memory faults and aliasing, MMIO/DMA,
interrupts, synchronization, or calls into modified code. D30 stages behavioral
substitution as a separate experiment with independently qualified applicability,
effects and continuation, under the [native contract](ARCHITECTURE.md#native-specialization-and-services).

### Native specialization and service research

M6-02/E17 compares a bounded homegrown native routine with the best ordinary
compiled implementation, including recognition, guards, state transfer and
maintenance cost. Establish mechanics on authored code, then value on a relevant
workload. Use the same implementation in independently linked programs and reject
deliberately similar incompatible code. A failed replacement experiment can still
yield a useful recognition rule or ordinary compiler transformation.

Its separate E18 feasibility slice uses a timer, message queue, yield/resume and
compiled callback, with a supported dynamic-code or indirect-call boundary. An
authored guest implementation and independently specified observations provide
the baseline. It starts when the consumed execution contracts are available,
without waiting for retail compatibility, all caches or beta delivery. Measure
removed emulation work, host costs, deterministic behavior, lifecycle burden and
actual reuse in a second independently built fixture.

First try explicit Pinch64-owned state with ordinary machine ownership. Every
exposed stop, yield, event and restore boundary must materialize ordinary guest
continuation, including when native substitutions and artifacts are disabled.
Explicit Rust service state can still need a separate runtime contract if the
reference/IR paths cannot resume it. Record that boundary and the affected
progress and feature claims. A negative result can close the feasibility question
without satisfying an unmet product requirement.

A positive result supports a selected-game slice using Pinch64's compiler and
services, followed by a different engine or service pattern at the same shared
implementation revision. Record common code, per-game data, adapters and required
changes. Bring a native-side discovery back into the shared machine, compiler,
analysis or regression cases, and demonstrate an emulator observation improving
native preparation or diagnosis. This bidirectional transfer is the expansion
criterion; counting separately maintained runtime forks is insufficient.

## Enhancements and user workflows

Keep the selected paraLLEl-RDP rendering and shader path. M3/M4 can learn from
upstream pipeline warmup and local, disposable pipeline caches if a measured
compile stall motivates them. Preserve separate identities and budgets for GPU
and CPU preparation. Host pacing, queued audio and input sampling have higher
priority than interpolation. Assess guest-produced frames, VI fields and displayed
frames independently. Measure added latency and unequal cadence before adopting
higher-refresh presentation.

M6-20 stages presentation-only texture replacement, more precise transforms,
interpolation and widescreen after qualifying renderer feedback, native readback,
depth, history and transitions. The RDP command stream often lacks object and
camera identity. Title and microcode-specific interpolation tags and matrix
origins cannot be inferred from every draw. A shared program-information consumer
can supply verified object/matrix/camera relationships with explicit loaded-code
and scene validity. Rendering that writes guest-visible
results must pass the normal guest contract. Preserve known reproducibility
boundaries in exports, and reset or reconstruct disposable visual history on
scene/overlay changes, camera cuts and restore. Presentation interpolation and
changed simulation rates require different evidence. Widescreen that changes
camera/culling behavior belongs to M6-25. Deliberate guest mods, gameplay patches,
model hooks and accessibility changes inside the game require exact revision and explicit intent;
qualify replay/snapshot identity and future netplay peers with the same changes.
Keep compatibility/achievement integrity requirements explicit before enabling any
such mode with RetroAchievements. Presentation-only claims need evidence that
observed memory and timing stay unchanged. Host input remapping, UI accessibility
and pacing can proceed under existing work packages. Native mod ABI compatibility
and network services are not prerequisites for these improvements.

## Sustainable research and acceptance

At related implementation, dependency or qualification boundaries, follow the
owning upstream commits, tests, release artifacts, and issue/PR references.
Use directories to discover leads and verify the actual code and releases on
adoption. Record relevant evidence in existing issues and provenance beside any
adopted input. Follow shared-library and dependency revisions when they change a
worked case. Re-run focused accepted checks on affected revisions and retire
superseded assumptions. Contribute small rights-cleared hardware probes or fixes
upstream when useful, following [contribution authority and policies](../CONTRIBUTING.md#contributing-upstream)
and the [disposition guidance](DEPENDENCIES.md#upstream-findings).
Existing dependency automation covers adopted inputs;
manual, pinned research is enough for other references. Local profiling remains
local and disposable. Diagnostic sharing requires deliberate export.

For diagnostic reuse, compare a real open investigation with the raw-trace
baseline before adopting a reusable importer. Record what the map adds, where
it misleads, and its acquisition and validation cost. The
[diagnostic method](TESTING.md#decompilation-assisted-diagnostics) distinguishes
an illustrative trace from an independently supported diagnosis benefit.

For transfer claims, freeze the implementation before testing a relevant held-out
workload. Use a related program to test family reuse and an unrelated program
where broader applicability is claimed. Include changed instructions, wrong
revisions and near matches that must be rejected. A small question-specific
cohort is sufficient. Record what transferred unchanged, new annotations or
adapters, shared-code changes, exceptions, investigation effort and negative
results in the existing issue/result record.

Carry accepted cases through a relevant content revision and compiler or timing
upgrade. Retire invalid assumptions/artifacts, rerun the affected existing cases
and record maintenance effort, retained duplicate code and regressions. A common
hardware fix, faster diagnosis, useful preparation and a native optimization are
different benefits; state which the held-out workload actually received. Use
that evidence when deciding whether another game or service should be added.

For each experiment compare the same workload, exact image and host settings.
Run timing separately from intrusive tracing. For performance, alternate or
randomize launch order and establish comparable cold inputs and warmed states.
Capture the first player-visible output and first responsive input separately from
boot milestones. Before claiming a gain, show repeat measurements, variation and
host conditions. Compare disabled/empty caches, warm compatible artifacts and
rebuild after invalidation when applicable. Record useful output and
input response, frame-time tails and compilation time attributed to the frame,
steady speed, native work and fallback, memory, preparation that never runs,
cache size and invalidation/rebuild, and foreground interference. For mobile
claims use a sustained native-device run with power, thermal state and audio/frame
output; cross-builds cannot supply it. Keep estimated maintenance cost visible,
including new upstream schema breaks, time to localize a failure and the share of
candidate work that actually executes. Establish a useful practical outcome and
acceptable tradeoffs before choosing numeric budgets. Adopt when independently
checked behavior holds and the gain survives ordinary play. Narrow to the useful
host or workload class, defer when a needed baseline is absent, or reject if the
increment cannot repay its measured or ongoing cost. Fallback-only runs establish
only what the fallback delivered.

## Primary-source comparison


### Decompilations, analyzers and identity data

- **n64decomp** SM64 and Mario Kart 64 support matching and nonmatching builds.
  MK64 documents a TKMK00 matching limitation. Banjo-Kazooie separately
  verifies decompressed and compressed output. The GoldenEye project records
  partial matching, and Perfect Dark specifies six distinct revision hashes.
  **ZeldaRET** maps exact DMA tables and overlays; inspected OoT and MM revision
  workflows completed. **Paper Mario** is WIP with several named versions and
  Splat VRAM classes whose overlays can occupy the same address. These maps
  help localize DMA, decompression, relocations, RSP handoff and save activity.
  A matching executable still requires hardware-derived expectations. Map local
  output only to the revision, byte domain and loaded segment it describes.
  [SM64 build modes](https://github.com/n64decomp/sm64/blob/9921382a68bb0c865e5e45eb594d9c64db59b1af/README.md#L91-L103) · [MK64 constraints](https://github.com/n64decomp/mk64/blob/58cfcb022e10f83bc3b889d7e97508cae6837098/README.md#L40-L44) · [Banjo verification](https://github.com/n64decomp/banjo-kazooie/blob/158b6e160fc8bec8d31d2bd5115687e0f3d187be/Makefile#L237-L247) · [GoldenEye](https://github.com/n64decomp/007/blob/c4356466796c697dfd298010b9bed261f9ed8c6a/readme.md#L15-L26) · [Perfect Dark](https://github.com/n64decomp/perfect_dark/blob/169ed48bdcbfb3b568b028bd5bebb27680073514/README.md#L27-L58) · [OoT workflow](https://github.com/zeldaret/oot/actions/runs/46366010627) · [MM workflow](https://github.com/zeldaret/mm/actions/runs/46083201773) · [Paper Mario layout](https://github.com/pmret/papermario/blob/222af07f2ce4250c1eb70f751fefe8a8476fae96/ver/us/splat.yaml#L1-L45)
- **Conker** has a successful matching gate for four inner/outer ROM hash
  pairs at the inspected December revision. One release target fills remaining
  unmatched assembly locally from its ROM. The source also records names
  transferred from Perfect Dark, GoldenEye and Banjo into Rare's related audio
  library. This demonstrates useful cross-game research, with room for wrong
  matches and no automatic substitution rights. Audit microcode and other
  embedded data separately. A second Conker project states its redistribution
  limits explicitly. A partial Rogue Squadron decompilation has already been
  used to supply an ELF to a recompilation project with a separate symbol set.
  [Conker gate](https://github.com/sholdee/conker-decomp/actions/runs/47702269817) · [Conker accounting and Rare transfer](https://github.com/sholdee/conker-decomp/blob/20a059bd66cd80f77c58eba743a79821d236afb4/README.md) · [Conker provenance warning](https://github.com/DevOldSchool/conkers-bfd-decomp/blob/5728f1bb648b85dba50d873f34f243832b7a153d/LEGAL.md) · [Rogue ELF preparation](https://github.com/MikeSemicolonD/RogueSquadron64Recomp/blob/85d0d1a539d22d244bca86f3002d0c2d3e8dc9e3/README.md#L368-L407)
- **Splat** (MIT) records sections, explicit labels and relocation overrides.
  Its full YAML can invoke project extensions. Reuse only eligible data from
  a reviewed export. **spimdisasm** handles Zelda-format overlay relocations
  in a real OoT disassembly path. **Rabbitizer** has VR4300/RSP decoding and
  Rust bindings over C. A recent HI/LO pairing fix illustrates why locally
  verifying code and relocations matters. **decomp-permuter**, **m2c**,
  **asm-differ**, **objdiff** and **decomp.me** help reconstruct or match code.
  Use these as optional development tools, with no runtime decoder dependency.
  [Splat relocations](https://github.com/ethteck/splat/blob/b35a4414b31725c3b3f423829427b08ccde119dc/docs/Advanced-Reloc.md) · [OoT call site](https://github.com/zeldaret/oot/blob/62a67e2fecc66386f054973d9557dc327da90e30/tools/disasm/disasm.py#L20-L69) · [spimdisasm relocation section](https://github.com/Decompollaborate/spimdisasm/blob/999252b56aa8c40a2da51626d30cff22a5a03692/spimdisasm/mips/sections/MipsSectionRelocZ64.py) · [Rabbitizer fix](https://github.com/Decompollaborate/rabbitizer/commit/724a49a5b4dbfb99f1a9e6992e63964fd29c90c8) · [Permuter scorer](https://github.com/simonlindholm/decomp-permuter/blob/860b6d95b5350c2677c89b0c195c7bf3bb6bad0b/src/scorer.py) · [m2c](https://github.com/matt-kempster/m2c/tree/c632946b8cfbe8fce442b522dba92dfa72f1f317) · [objdiff](https://github.com/encounter/objdiff/tree/9aeec9cbab1a056ade7dc1f1625aacc41b0f8511) · [decomp.me](https://github.com/decompme/decomp.me/tree/5967b856e3fb7eb839630483cc14fb01194e6490)
- **libreultra** and **ultralib** expose SDK revisions and toolchain variants
  for reference. **ultra64** shows coarse opcode search and relocation-masked
  verification, but its schema carries SDK `.text` bytes. **Ghidra Function ID**
  uses two forms of hashing and neighbor context to handle ambiguous matches.
  **N64LoaderWV** supports load context and wildcard patterns. Study these
  designs for a later small, local experiment on eligible inputs. Avoid SDK
  databases or redistributed byte patterns of uncertain provenance. Even the
  ZeldaRET MM tree includes an explicit SGI notice on an SDK-derived header.
  [libreultra](https://github.com/n64decomp/libreultra/commit/1aca5c13ca041cef86f8dc194b727361dad9c09b) · [ultralib variants](https://github.com/decompals/ultralib/blob/e24c836796df4bf520ff8b11a5c9d2cea3a66cbd/README.md#L5-L27) · [SDK-byte schema](https://github.com/marijnvdwerf/ultra64/blob/1351682e105435ea124e13c21163c44c2eabe976/packages/schema/signatures.fbs#L44-L57) · [Function ID](https://github.com/NationalSecurityAgency/ghidra/blob/22a486da46cb5c5a5404e2264c3fbc6e0e36b76e/Ghidra/Features/FunctionID/src/main/help/help/topics/FunctionID/FunctionID.html#L52-L93) · [N64LoaderWV](https://github.com/zeroKilo/N64LoaderWV/blob/44a59c8885bf42029505cd8400c9c537a2a6a8d9/README.md#L5-L28) · [SGI notice](https://github.com/zeldaret/mm/blob/c632c7afa7c1501e44cff42e5f45f8ef14d40b69/include/PR/mbi.h#L1-L19)
- **No-Intro** catalogs provide exact dump labels, sizes and byte-order-specific
  hashes. The inspected libretro DAT lists European Mario Kart 64 original and
  Rev 1 with the same size and serial but distinct full-image digests. Adopt
  only eligible fields with reproducible source and data terms, once M4-01 has
  a real lookup use case. The mirror aggregates data and the source terms have
  dataset and third-party provisions. **RetroReversing**, **decomp.dev**, and
  the unofficial ports directory help discover projects, with capabilities and
  status checked from the linked repositories and release assets.
  [Exact DAT rows](https://github.com/libretro/libretro-database/blob/493bd57d76085920649f3e2e07fb14c766fc638b/metadat/no-intro/Nintendo%20-%20Nintendo%2064.dat#L6228-L6251) · [No-Intro data terms](https://datomatic.no-intro.org/terms.html#Data) · [Mupen64Plus lookup](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/src/main/rom.c#L73-L188) · [RetroReversing](https://github.com/RetroReversing/retroReversing/blob/76922c8d50cd44fec54c4c6625b9858074abc655/pages/consoles/n64/N64DecompilationProjects.md) · [decomp.dev](https://github.com/robojumper/decomp.dev/tree/98701f886e282f9fb25f7d4c250ec70b18470909) · [Ports directory](https://github.com/Sebastrion/awesome-unofficial-pc-ports/tree/ddb558b67bdb6c0f06b7fb2d75a50fb962eddf45)

### Recompilation and native ports

- **N64Recomp** (MIT) consumes ELF or ROM plus symbol TOML and emits C functions
  with MIPS delay-slot handling, pattern-based jump tables, host calls and
  configured overlays. November 2026 merged work handles another PIC jump-table
  pattern, with matching runtime changes. Use the symbol/section conventions and
  study the recognizer. Treat configured patches, stubs, known indirect targets
  and generated whole-function calls as assumptions requiring their own evidence
  against Pinch64's observation, code-lifetime and continuation contracts.
  [Generator and configuration](https://github.com/N64Recomp/N64Recomp/tree/598ce2080004a5672d604dceadbda436045307b7/src) · [Compiler change](https://github.com/N64Recomp/N64Recomp/pull/187) · [Runtime change](https://github.com/N64Recomp/N64ModernRuntime/pull/150)
- **N64ModernRuntime** supplies host libultra services, including guest thread
  entrypoints run through `std::thread`. Its mod system can generate native
  functions and hook known base functions. It has overlay and save support,
  normalizes and hashes the ROM under its own padding policy, and ignores
  SP yield requests. Study ROM validation, overlays, mod interfaces and service
  intent. Keep its runtime, host stacks and thread scheduler outside the
  canonical machine. D30 uses these lessons to test a homegrown service layer.
  A separate native export needs its own feature, platform, performance,
  distribution and state evidence; explicit Rust service state does not remove
  that requirement when ordinary guest continuation is unavailable.
  [Threads](https://github.com/N64Recomp/N64ModernRuntime/blob/e4342ae030a9d94aa97a81aafd3368ed7daa74df/ultramodern/src/threads.cpp#L234-L267) · [SP yield](https://github.com/N64Recomp/N64ModernRuntime/blob/e4342ae030a9d94aa97a81aafd3368ed7daa74df/librecomp/src/sp.cpp#L39-L45) · [Mod hooks](https://github.com/N64Recomp/N64ModernRuntime/blob/e4342ae030a9d94aa97a81aafd3368ed7daa74df/librecomp/src/mods.cpp#L481-L522) · [Image validation](https://github.com/N64Recomp/N64ModernRuntime/blob/e4342ae030a9d94aa97a81aafd3368ed7daa74df/librecomp/src/recomp.cpp#L360-L410)
- **RSPRecomp**, inside N64Recomp, can generate configured IMEM overlay
  permutations and resume the selected path. Its scalar/vector work and manual
  indirect targets are useful comparison inputs. Its instantaneous DMA and
  simplified status and semaphore behavior make direct use unsuitable for
  arbitrary scheduled tasks. Validate IMEM generation, status, instructions and
  exact resume points independently.
  [Overlay generation](https://github.com/N64Recomp/N64Recomp/blob/598ce2080004a5672d604dceadbda436045307b7/RSPRecomp/src/rsp_recomp.cpp#L745-L999) · [Status assumptions](https://github.com/N64Recomp/N64Recomp/blob/598ce2080004a5672d604dceadbda436045307b7/RSPRecomp/src/rsp_recomp.cpp#L124-L163)
- **Zelda64Recomp** ships Majora's Mask v1.2.2. Its inspected code registers one
  US MM hash, with OoT support announced. Its map repository includes generated
  functions, relocations and data labels along with hand-curated symbols. The
  input ROM offsets apply to the decompressed build image, and the inspected
  map repository carried no license file. It is a local diagnostic candidate
  subject to provenance. **Banjo: Recompiled** v1.0.2 ships desktop binaries,
  including Linux ARM64. Its equivalent map repository declares CC0 and pins
  the decompilation source. It is a useful second format candidate if file
  provenance and loaded code check out.
  [Zelda release](https://github.com/Zelda64Recomp/Zelda64Recomp/releases/tag/v1.2.2) · [Registered game](https://github.com/Zelda64Recomp/Zelda64Recomp/blob/b65c482ed672258eb684ab94a4e8c8aa662615ee/src/main/main.cpp#L350-L365) · [MM input](https://github.com/Zelda64Recomp/Zelda64Recomp/blob/b65c482ed672258eb684ab94a4e8c8aa662615ee/us.rev1.toml) · [MM maps](https://github.com/Zelda64Recomp/Zelda64RecompSyms/tree/5815f864c3bc75a582ca9c73496ab455264fdde9) · [Banjo release](https://github.com/BanjoRecomp/BanjoRecomp/releases/tag/v1.0.2) · [Banjo maps](https://github.com/BanjoRecomp/BanjoRecompSyms/tree/6820055ca076e94e30e53d917bd9e5f71c28ca20)
- **Rogue Squadron 64 Recomp** v1.0.2 has Android ARM64 and desktop release
  artifacts. Its code pins RT64 and ModernRuntime forks and implements known
  Factor 5 dispatch, MusyX audio and unsupported stubs. That is useful evidence
  for selecting a custom microcode workload. It supplies no general RSP or
  hardware-accuracy result. An independent Rogue recomp also publishes Windows
  builds. Other projects such as GoldenRecomp have inspectable source with no
  stable release found in this survey.
  [Rogue release and assets](https://github.com/MikeSemicolonD/RogueSquadron64Recomp/releases/tag/v1.0.2) · [Factor 5 dispatch](https://github.com/MikeSemicolonD/RogueSquadron64Recomp/blob/85d0d1a539d22d244bca86f3002d0c2d3e8dc9e3/docs/reference/factor5-ucode-dispatch.md) · [Other Rogue release](https://github.com/Imadynamo/RogueSquadronRecomp/releases/tag/v1.0.1) · [GoldenRecomp](https://github.com/kholdfuzion/GoldenRecomp)
- **Source ports** such as Ship of Harkinian (OoT), 2 Ship 2 Harkinian (MM),
  SpaghettiKart (MK64), Starship (Star Fox 64), and the Perfect Dark port show
  release packaging, accessibility and title-aware improvements. The Perfect
  Dark port uses game fixes for 60 FPS, with higher rates experimental. Study
  UX and scenario behavior. These pipelines and games have distinct runtime,
  data, save and rendering contracts. A rewrite or nonmatching reconstruction
  helps explain game design but can diverge from the cartridge implementation.
  [Shipwright release](https://github.com/HarbourMasters/Shipwright/releases/tag/9.3.2) · [2 Ship](https://github.com/2ship2harkinian/2ship2harkinian) · [SpaghettiKart release](https://github.com/HarbourMasters/SpaghettiKart/releases/tag/1.0.0) · [Starship release](https://github.com/HarbourMasters/Starship/releases/tag/v2.0.0) · [Perfect Dark port](https://github.com/perfect-dark-pc-port/perfect_dark/blob/a4b58e6dd14d5842d588e9841efa8bceb8b86fc3/README.md)

### Emulation, graphics and performance counterexamples

- **emuforge/n64emu** is a close comparator. The inspected source uses a
  Cranelift RSP JIT keyed by locally observed microcode and exact covered
  instruction words, with timed interpreter fallback. A hot list prepares the
  same units on later runs. The project reports 96.7% compiled RSP cycles on
  SM64 and 42.9% on Banjo-Kazooie. It shifted 2.25 s to startup in one reported
  warm SM64 comparison, with more total user cycles than interpretation even
  as in-play work decreased. Its earlier CPU Cranelift design was removed
  after measuring about 56 host cycles per compiled guest instruction versus
  46 for interpretation in a warmed SM64 scenario. Those are project-reported
  comparisons of particular implementations. Compare its guards, scheduling
  and local profiles with M3 work before assuming a metadata or CPU JIT advantage.
  The source and limited host smoke evidence do not establish release-wide support.
  Its reported Arc A750/OoT example also compares pipeline requests with an empty
  driver cache, moving waits out of play. This motivates a scoped present-time
  measurement without changing renderer ownership.
  [Pipeline report](https://github.com/emuforge/n64emu/blob/acbedacd9635c42c221f25145d3de708c4599c08/docs/hw/rdp.md#L94-L103)
  [RSP results](https://github.com/emuforge/n64emu/blob/acbedacd9635c42c221f25145d3de708c4599c08/docs/hw/rsp.md#L107-L188) · [Removed CPU JIT](https://github.com/emuforge/n64emu/blob/acbedacd9635c42c221f25145d3de708c4599c08/docs/hw/cpu.md#L205-L225) · [Hardware probes](https://github.com/emuforge/n64emu/tree/acbedacd9635c42c221f25145d3de708c4599c08/tools/console) · [Host status](https://github.com/emuforge/n64emu/blob/acbedacd9635c42c221f25145d3de708c4599c08/docs/status.md#L48-L89)
- **ares** v148 ships JIT improvements. Its pinned source demonstrates bounded
  regions, state-specialized virtual/physical keys and guest I-cache guards
  using conventional runtime discovery. New fixes for `COUNT`/`COMPARE` and
  Windows nonvolatile SSE registers show why checking executed event boundaries
  and host ABIs matters. **Dillonb/n64** has Rust SSA CPU/RSP translation inside
  a C machine using `dgbir`. Learn from both before adopting data import.
  [ares source](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/recompiler.cpp#L111-L219) · [v148](https://github.com/ares-emulator/ares/releases/tag/v148) · [Timer fix](https://github.com/ares-emulator/ares/pull/2614) · [ABI fix](https://github.com/ares-emulator/ares/pull/2611) · [Dillonb source](https://github.com/Dillonb/n64/blob/cd84737b6a1b83e8fef1edc2bd3562954df44300/src/jit/src/lib.rs#L27-L74)
- **Mupen64Plus** core and plugins, **Project64**, **RMG** and **Mupen64Plus-Next**
  supply comparators and a long record of per-image settings and compatibility
  reports. Mupen64Plus's AI snapshot fix reports a first resumed frame differing
  in 1,632 RDRAM bytes before preserving both queued DMA addresses, followed by
  ten matching frames in the author's test. Use the workload and the observable
  boundary. Compare **Angrylion** or eligible RDP fixtures for raster behavior
  and **cxd4** for RSP semantics. Track shared lineage when claiming independence.
  **simple64** was sunset and its Flatpak entry moved to **Gopher64**. The latter
  ships desktop and Android builds and retains title-specific timing decisions.
  [Mupen64Plus restore](https://github.com/mupen64plus/mupen64plus-core/pull/1210) · [Project64](https://github.com/project64/project64) · [RMG](https://github.com/Rosalie241/RMG) · [Next](https://github.com/libretro/mupen64plus-libretro-nx) · [simple64 rebase](https://github.com/flathub/io.github.simple64.simple64/pull/93) · [Gopher64 release](https://github.com/gopher64/gopher64/releases/tag/v1.2.4)
- **paraLLEl-RDP** remains the selected renderer, and **paraLLEl-RSP** remains
  D18's external comparator. **paraLLEl-N64** gives practical graphics examples.
  Its pipeline records distinguish workload requests from a driver-compatible
  native cache and check damaged, foreign and cross-ROM inputs. A targeted wait
  for an overlapping PI DMA and pending framebuffer identified a Killer Instinct
  Gold load hazard in software Vulkan. Study the affected memory dependency and
  replay the scenario before adding blanket synchronization.
  [Pinch64 integration](DEPENDENCIES.md#parallel-rdp-integration) · [RSP evaluation](DEPENDENCIES.md#rsp-upstream-reuse-evaluation) · [Pipeline preparation](https://github.com/libretro/parallel-n64/commit/4f7fde3774dec52e65fa2ada159ccd71a7e13e9e) · [PI/RDP interaction](https://github.com/libretro/parallel-n64/commit/0539446e6a4e5139de216c99405e13198af7be22)
- **RT64** demonstrates ubershaders, background specialization and native/high
  resolution results in shipped recompilation projects. Source contains
  experimental ray tracing, with general emulator plugin, ray tracing and model
  replacement outside the main tree's reported ordinary-use feature set. The
  versioned texture format converts Rice naming through an offline mapping.
  Native runtime mods, including Archipelago, demonstrate game-specific hooks.
  RT64 extensions and MM's actor-specific transform tags expose the data cost
  of game-aware interpolation. Study the measurement and format precedents.
  Defer format adoption and patches until a concrete, qualified feature needs
  them. Respect each upstream contribution policy, including Zelda64Recomp's
  restriction on AI-assisted contributions.
  [RT64 source and scope](https://github.com/rt64/rt64/tree/d9817c68ffd7328cd0af383af124971489366e18) · [Texture format](https://github.com/rt64/rt64/blob/d9817c68ffd7328cd0af383af124971489366e18/TEXTURE-PACKS.md) · [Present wait](https://github.com/rt64/rt64/pull/281) · [Interpolation tags](https://github.com/Zelda64Recomp/Zelda64Recomp/blob/b65c482ed672258eb684ab94a4e8c8aa662615ee/patches/specific_actor_transform_tagging.c) · [MM mod template](https://github.com/Zelda64Recomp/MMRecompModTemplate) · [Archipelago mod](https://github.com/RecompRando/MMRecompRando) · [Contribution policy](https://github.com/Zelda64Recomp/Zelda64Recomp/blob/b65c482ed672258eb684ab94a4e8c8aa662615ee/CONTRIBUTING.md)
- **Dolphin RecompCore** showed shared-machine static dispatch and bounded
  fallback for Super Mario Strikers in a one-title prototype. The v0.1.0 author
  reports 99.908% native dispatch and about 3.8× more dispatch headroom from
  Dolphin's demand JIT. Optional lockstep excluded some fallback cases. The
  original fork ended in favor of other work. **ExpansionPak/DolRecomp** exposes
  range profiles and C/LLVM backends. **RPCS3** uses PPU object reuse and can
  prepare observed SPU code with low-priority workers. **QEMU TCG** documents
  guarded linking and interrupt-eligible dispatcher returns. **XenonRecomp**
  demonstrates pattern-based switch discovery and shared instruction tests, in
  the context of its own host-call ABI. These are implementation precedents and
  sources of controls for experiments. None measures Pinch64's payoff.
  [Dolphin prototype](https://github.com/aharonahdoot/RecompCore/releases/tag/v0.1.0) · [Lockstep source](https://github.com/aharonahdoot/RecompCore/blob/283baee01e54b6c3f71e441bb78fc77b260512fa/Source/Core/Core/PowerPC/StaticRecomp/StaticRecompCore.cpp) · [DolRecomp](https://github.com/ExpansionPak/DolRecomp/tree/02e27aca1c408cfcb2a4079a3a5b5ab3ae39d340) · [RPCS3](https://github.com/RPCS3/rpcs3/blob/b42e424bfda29b12c35a9f7f704d5a4edb304e01/rpcs3/Emu/Cell/SPUCommonRecompiler.cpp#L880-L995) · [QEMU](https://github.com/qemu/qemu/blob/7223ad1c9ba358d5ead37c5b536061dfe2b3257c/docs/devel/tcg.rst) · [XenonRecomp](https://github.com/hedge-dev/XenonRecomp/blob/ddd128bcca99fe8bfbb99bea583c972351fa6ace/README.md)

### Joey64 app and core

The [automation audit](JOEY64_RESEARCH.md) compares the Android host, its
Mupen64Plus-Next fork and companion data by exact revision. Its strongest
research leads are bounded startup recovery, attributable output-cost
measurements, burst-aware audio, exact failure reproductions and scoped
game investigations. Treat externally authored compatibility rules and
benchmark settings as evidence leads. Reuse the selected SDL and renderer
interfaces, shared Pinch64 policy, and existing M2/M3 correctness work before
adding backends or an independent compatibility layer.

### Hardware and independently authored fixtures

- **libdragon** moved from the archived DragonMinded repository to n64brew.
  Installed homebrew and SDK tooling already provide reproducible source-level
  symbols, standard IPL3, ISViewer/USB output, and dynamic shared object tests
  for imports, relocations and load/unload. Start with an eligible DSO example
  for same-address changed code and a hardware cache/DMA probe. A homebrew DSO
  establishes a useful workload and has its own format. Confirm exact rights
  for fixtures, fonts, assets and toolchain inputs.
  [Migration](https://github.com/n64brew/libdragon/commit/481d6fe7b48d58bfc57bbfe2507ec9660de69303) · [Overlay examples](https://github.com/n64brew/libdragon/tree/98154dafd5ac50e74ee09a5de1035d24a53f54f0/examples/overlays) · [DSO writer](https://github.com/n64brew/libdragon/blob/98154dafd5ac50e74ee09a5de1035d24a53f54f0/tools/n64dso/n64dso.c#L34-L103)
- **nemu64-test**, the successor of **n64-systemtest**, complements N64brew
  hardware pages, NEC manuals and first-party tests for CPU/FPU, RSP vector
  state, MMIO and exceptions. Its own TLB hazard was corrected in #24. An
  open timing report distinguishes cache warmup and NTSC/PAL differences.
  **n64-systembench** and **PeterLemon/N64** offer additional probe designs.
  Pin hardware variant, reset, cache and clock conditions, and separate
  original hardware evidence from expectations inherited from emulators.
  [Pinned test suite](https://github.com/thelemmy/nemu64-test/tree/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c) · [Test correction](https://github.com/thelemmy/nemu64-test/pull/24) · [Open timing investigation](https://github.com/thelemmy/nemu64-test/pull/27) · [Systembench](https://github.com/rasky/n64-systembench/blob/845635c68c759c92595edaf5369e76332ebb321d/src/main.c#L569-L604) · [Assembly tests](https://github.com/PeterLemon/N64/tree/7085543e4a) · [N64brew Joybus](https://n64brew.dev/wiki/Joybus_Protocol)
- **Snapper64** (MIT at the reviewed root) documents dumping RDP color and
  coverage references from real hardware. Evaluate those test inputs for
  graphics and feedback evidence. **MiSTer N64** fixed access to the DPS
  probe range so a test could finish, with hardware-mode failures still
  reported. **CEN64** provides another CPU/device model and debugger. Parts
  of its RSP lineage are shared by the paraLLEl tools. Track lineage alongside
  results and keep original-console expectations where available.
  [Snapper64 references](https://github.com/HailToDodongo/snapper64/blob/e1cd8a61fc43e87915c5f6b5cceb3493ef0a030f/Readme.md#dumping-references) · [MiSTer DPS](https://github.com/MiSTer-devel/N64_MiSTer/pull/112) · [CEN64 CPU](https://github.com/n64dev/cen64/tree/e0641c8452a3ae8edcd2bf4e46794bb4eaafc076/vr4300) · [paraLLEl-RSP lineage and terms](https://github.com/libretro/parallel-rsp/blob/9ab776a2ce28899769c4f911403234cac62fc799/CREDITS.txt)
- **Project64** still has active source, including a December 2026 x86 delay-slot
  PC fix. Its SyncCores diagnostic compares fields including CPU, TLB, memory
  and device state. Use the field choices as a comparison reference without
  giving a diagnostic clone a production role. **GLideN64** uses CRC and
  microcode strings for supported graphics decoders and implements Rice-derived
  texture replacement. The labels are useful investigation hints and its texture
  implementation is a later interoperability reference. Replacing SDK behavior
  can be observably wrong even on a known title. The paraLLEl-N64 SM64 optimizer
  bypasses D-cache writebacks explicitly because its own core lacks D-cache.
  [Project64 sync](https://github.com/project64/project64/blob/1e78614f1621b683e39633068897a8f65b6473d8/Source/Project64-core/N64System/N64System.cpp#L1087-L1252) · [Delay-slot fix](https://github.com/project64/project64/commit/1e78614f1621b683e39633068897a8f65b6473d8) · [GLideN64 detection](https://github.com/gonetz/GLideN64/blob/a04081ad6a966a9413bea63a55f502e0dc98bb18/src/GBI.cpp#L62-L98) · [SM64 patch assumptions](https://github.com/libretro/parallel-n64/blob/0539446e6a4e5139de216c99405e13198af7be22/docs/sm64-patches.md#code-optimizations)
