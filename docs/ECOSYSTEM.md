# Using N64 ecosystem research

December 2026 strategy and research record. [D21](DECISIONS.md#d21-delivery-boundaries)
owns common-machine delivery; [D29](DECISIONS.md#d29-delivery-boundaries) and
[D30](DECISIONS.md#d30-delivery-boundaries) extend shared execution and native
research. [Testing](TESTING.md#decompilation-assisted-diagnostics) owns
qualification, and [dependency policy](DEPENDENCIES.md#research-data-and-generated-artifacts)
owns provenance. The [implementation plan](IMPLEMENTATION_PLAN.md#7-milestone-roadmap-and-work-packages)
and GitHub own delivery. The demonstrations below are scoped to their cited
inputs. Pinch64 performance and compatibility hypotheses remain open until measured.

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

| Boundary | Evidence at the investigation base | Next useful result |
| --- | --- | --- |
| Guest execution | Reference CPU and arbitrary RSP instruction execution within modeled coverage. Executable CPU IR expands as directed cases qualify the operations. D18 selected paraLLEl-RSP as an external comparator after testing a bounded adaptation and finding a delay-slot divergence. | Use decompilation and hardware probes to localize general behavior gaps. Continue the existing [CPU/RSP work](https://github.com/boburning/pinch64/issues/32). |
| Native CPU | [M3-02's disposable Cranelift probes](https://github.com/boburning/pinch64/issues/2) entered generated code during boot. The four-instruction guarded probe matched continuation and fingerprints; timing overlapped and the current dependency policy rejected exact license expressions in the experimental graph. Main had no production Cranelift backend at the [reviewed baseline](https://github.com/boburning/pinch64/tree/1c4d55eb6ac49b97c9154925a186d4e1addcd7e3). | Qualify block execution, event exits and visibility first. Attribute costs to dispatch, helpers, memory and compilation before spending effort on earlier discovery. |
| Identity and preparation | Canonical SHA-256 already covers every normalized byte for the three recognized cartridge byte orders. M4-01 owns automatic hardware selection. D21 stages code lifetime, persistent reuse and known-code preparation; D29/D30 extend the planned analysis/native direction. | Keep those owners. Compare with locally observed code, define outside-hint authority, and qualify native behavior separately from recognition. |
| Diagnostics and rendering | Bounded case traces, headless cartridge field reports, and desktop input replay already exist. Renderer-backed cartridge restore has outstanding state work. Pinned paraLLEl-RDP and existing shaders are the selected rendering path. Desktop, Android and libretro have different ownership and qualification envelopes. | Exercise existing traces and independent fixtures. Retain the existing renderer, pacing, state and host owners. |
| Compatibility | [Private retail smoke evidence](https://github.com/boburning/pinch64/issues/39) reaches common hardware boundaries, with limited execution and no playability claim. [Joybus](https://github.com/boburning/pinch64/issues/343) provides an example of matching an SDK-shaped probe to general PIF/accessory behavior. | Compare matched and unresearched content by mechanism. Carry confirmed cases into M5 without publishing private inputs. |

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

This production sequence consumes the persistent-cache experiment's disposition,
including a decision to keep preparation in memory. Diagnostic analysis can
start earlier, as can the bounded native-service experiment once its actual
callback and service contracts exist. Cache adoption and whole-milestone closure
are unnecessary for those research results.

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
upstream when useful. Existing dependency automation covers adopted inputs;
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
