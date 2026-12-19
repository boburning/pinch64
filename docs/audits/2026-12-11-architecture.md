# Architecture, portability, and sustainability assessment

**Frontend direction superseded — December 18, 2026.** The recommendations to
retain Qt and investigate its Android kits are historical. Future standalone
UI and platform integration follow the approved [Rust/Slint direction](../SLINT_MIGRATION.md#future-roadmap-work)
under their existing owners. The implementation observations, measurements and
original findings below retain their recorded scope.

## Executive assessment

Keep one instance-owned guest machine, the independent reference execution
path, Cranelift as the first optional CPU compiler, paraLLEl-RDP/Vulkan for guest
rendering, and Qt Quick for the standalone player. The foundations support
meaningful evolution. The most expensive mistakes now would be to stabilize
provisional timing, treat a successful component check as a complete player
path, or let an execution or resource transition select which progress gets
written. The strongest next work is a truthful continuation outcome, durable
progress isolation, and better evidence at the first guest observer and the
actual player boundary. [Architecture][architecture] · [Decisions][decisions]
· [Audit issue #564][audit]

The current JIT proves useful compilation on a guarded subset. Some measured
steady scenes execute little or no generated code. Extending eligibility and
reducing total guard, transfer, and compilation costs comes before a compiler
change. Likewise, source-version and completion work has reduced rendering
cost without changing the renderer choice. Measure the integrated Qt and
libretro journeys with the fastest qualified implementations and an independent
guest baseline. [CPU evidence #2][jit] · [Integrated performance #10][perf]
· [Graphics strategy #563][graphics]

D21, D29 and D30 are technically compatible when their shared assets are
portable facts, semantic operations, timed observations, and a usable
continuation. Static discovery can improve diagnosis by itself. An exact known
region can enter the same guarded demand-compilation path. A native substitute
earns authority through independently checked visible effects and a continuation
at each exposed boundary. A service that cannot hand off its pending work to
ordinary execution has a distinct runtime contract and needs separate
approval for adoption. Two demonstrations from one engine can prove an
integration, while a withheld materially different workload tests transfer.
[Shared-execution roadmap][execution-plan] · [M6-01 #3][analysis]
· [M6-02 #4][services]

## Evidence scope and coordination

Source findings were established at [main 70a8e00][base], including the
December 10 documentation reconciliation, the optional compiler integration,
and the first Qt player. The [previous roadmap audit][previous] and
[shared-execution integration #526][shared-pr] retain their dated evidence.
Issue bodies can predate code changes. In particular #497's original
one-tick claim predates #509 and #428's full-copy description predates dirty
tracking and bounded readback. The remaining timing calibration and renderer
movement work are tracked under their original owners.
[Timing #497][timing-regression] · [RDRAM movement #428][rdp-copy]

The original graphics assignment named `263c6ac` based on `0375710`. The
short object did not resolve from this checkout or the GitHub commit API.
[PR #563][graphics] explicitly identifies it as its input and publishes the
rebased strategy, squash-merged as [644bc38][graphics-main]. Independent
High review and Required approved its exact candidate `9a05436`. Its
companion issue [#562][restore] and the evidence on
[#8][capability] establish the scope of the three findings. The inspected
baseline still ranks a device before RDP qualification without trying another,
tests external-host alignment before mirror selection, and returns success
after failed renderer rebuild. The first two remain #8 qualification/repair
work. The third has its own #562 implementation slice with #36. Successful
same-backend dither continuation in #544 covers the positive path only.
Per-instance dispatch evidence on #8 limits staging overlapping Vulkan
contexts. The #10 stall-batching attempt in #560 was deferred after matching
the full Windows Radeon guest report and regressing the no-stall compute and
active-RSP controls. Its isolated polling gain did not establish a retail gain.
#561 retains separate guarded texture-load publication work.
[Stall trial disposition][stall-trial]
[Rebuild source][session] · [Shim][shim] · [Dispatch probe][dispatch]
· [Graphics strategy](../GRAPHICS_STRATEGY.md)

Integrated dependency audit deliveries include all-feature Cargo policy
(#547), shared SDL without the CLI graph (#550), grouped Cranelift pins (#551),
locked Android resolution (#552), the pinned renderer correction (#554), the
public Qt SDK (#555), and Maven artifact verification (#557). The policy scan
covers the Cargo graph across targets and features. Qt packages, native tool
and system libraries, shader assets and Android artifacts have their own
provenance and execution scope. #43 and applicable upstream records remain
the maintenance entry points. GitHub denied this session direct Dependabot
alert access with HTTP 403. Open Renovate trials #329 and #340 stayed with
their own owners. [Dependency guide][dependencies] · [Dashboard][renovate]
· [#547][dep-policy] · [#550][sdl-pr] · [#557][maven-pr]

## Coverage and disposition register

Severity is **S1** for potential loss of player data or an unsafe published
state, **S2** for material correctness, compatibility, performance or delivery
limitations, and **S3** for cost and later options. Confidence is high for an
observed or directly traced path and medium for a conditional failure or
unmeasured use. Migration effort describes the recommended slice. A **Keep**
or **Defer** entry records the evidence that would change its disposition.
Issue links identify delivery owners. The [delivery sequence](#delivery-and-experiments)
supplies additional acceptance and prerequisites for the actionable entries.

| Coverage and decision | Disposition and evidence | Owner, action and decision gate |
| --- | --- | --- |
| CPU interpreter, executable semantic IR, decode, exceptions and debugging | **Protect · S2 · high · moderate.** Reference and IR use one run/step loop. IR handles a typed subset and shares machine helpers. The native region decoder also interprets raw instruction shapes and duplicates some arithmetic, branch and cached-access assumptions. Compare agreements and independently expected faults and intermediate effects. [Dispatch][reference] · [IR][ir] · [Native selection][native-select] | [#26][cpu] / [#32][ir-owner] / [#2][jit]. For each added compiled operation, make its semantic and timing source identifiable and compare exact faults, delay slots, data visibility and exits. Share semantics where there is a real second consumer. Keep local region proofs and target lowering private. Revisit the IR shape when duplicated facts repeatedly diverge or measured coverage needs richer control flow. |
| Demand compilation, publication, optimization tiers and executable memory | **Protect · S2 · high for current path, medium for policy denial · moderate.** Native CPU compiles guarded cached loops synchronously, holds code through its JIT module and falls back to reference. Modest fixed slots and caps are policies. Upstream publication has fallible cache/coherence operations behind `.expect`, outside the ordinary returned-error fallback. [Selection][native-select] · [Lowering and code owner][native] · [Cranelift memory][cl-memory] | [#2][jit] / [#5][lifetime]. Retain opt-in scope. Prove denied executable memory or unavailable synchronization leaves a usable reference path and no published code on claimed hosts. Record refusal separately from a successfully entered block. Add late publication, incoming links and reclamation cases only if they become real mechanisms. |
| LLVM/ORC, MLIR, direct emission and copy-and-patch | **Defer · S3 · medium.** Current guard/coverage and total-cost evidence gives no selection case for a second production compiler. LLVM/ORC can support richer optimization and object/JIT lifetimes with a larger tool/target surface. MLIR can pay for independently useful IR transformations. Copy-and-patch can lower compile latency with stencil/relocation maintenance. Direct emission gives control but duplicates register, ABI and instruction-cache work across hosts. [LLVM ORC][orc] · [MLIR rationale][mlir] · [Copy-and-patch][copy-patch] | [#2][jit] / [#10][perf]. Reconsider one bounded kernel when the qualified Cranelift path misses a declared compile-latency, footprint, host or generated-code budget and attribution locates the cause. Use the same semantic input, exits, correctness checks and cold/warm/player accounting. |
| RSP scalar/vector, pipeline, DMA and microcode | **Keep · S2 · high.** Separate ISA, IMEM/DMEM, wrapped addresses, vector lanes/flags and timing. Pinch64's reference and authored vector tests exist. Decode/selector and bounded scheduling improvements can advance without borrowing a CPU IR or relying on recognized graphics/audio tasks. ParaLLEl-RSP remains a comparator under D18. [RSP][rsp] · [Vector operations][vector] · [Comparator evidence][dependencies] | [#32][ir-owner] / [#10][perf]. Reconsider targeted SIMD or native lowering after representative stock microcode profiles show material cost. Match scalar/vector results, delay-slot and DMA timing, IMEM rewrite, pending checkpoints and actual x86-64/ARM64 target behavior. |
| Program discovery, symbolic knowledge, overlays and trust | **Protect · S2 · high for current boundaries, medium for payoff · moderate.** Runtime JIT derives regions from the visible instruction stream. Imported analysis and whole-binary discovery are planned. Upstream N64Recomp uses symbols/functions and explicit overlay/relocation lookup. Its supported content demonstrates known-code techniques. Its runtime supplies a different scheduler and service environment. [Native region selection][native-select] · [N64Recomp][n64recomp] · [N64ModernRuntime][modern-runtime] | [#3][analysis]. Begin with exact effective revision, provenance, address-space and loaded lifetime. Measure diagnostic value first. Separate descriptive annotation, validated compilation hint, and independently qualified replacement. Reject stale bytes, overlay reuse and unsupported relocations before entry and execute unknown targets normally. |
| Persistent compiled cache, ahead-of-time preparation and exports | **Investigate conditionally · S3 · medium · moderate.** The current cache is private in-memory code. A portable code/mapping hint can avoid repeated discovery. Persisted machine code adds ISA/ABI/OS, lowering, visible-code, mapping and behavior identities, relocation and integrity checks. Treat executable artifacts as local, derived, disposable outputs. [D21][d21] · [Native backend][native] | [#6][cache] / [#7][prepare]. Compare demand, warm validated reuse, and bounded local preparation before external hints. Require deletion, stale and corrupt inputs to preserve ordinary play and report foreground stalls, useful coverage, memory, and disk. Price native artifacts only if cheaper hints or portable semantic inputs leave a measured gap. |
| Native substitutions, time, callbacks and shared continuation | **Investigate · S2 · medium · moderate for authored pilot, large for product export.** Known code and an equivalent pure routine have a lower integration cost than timers, blocked threads, callbacks, asynchronous hardware and external effects. Continuation needs canonical PC/registers/caches, guest-resident queue and thread effects, pending time and ownership. A private host stack or pointer cannot carry essential guest progress. [D30][d30] · [Native services][architecture] | [#4][services]. E17 can start with an equivalent routine on a qualified executable subset. E18 can start independently with authored timer/message/yield behavior and a qualified compiled callback. Check restore and ordinary fallback at each exposed boundary. Distinct runtime needs a distinct compatibility, progress, isolation, licensing and distribution contract. Require shared implementation on withheld workloads before broad adoption. |
| Guest time, CPU stalls and deadline boundaries | **Protect · S2 · high · moderate.** Cartridge time advances in nominal PClock ticks, including non-retiring stalls. Device/timer checks and RSP follow a defined order, with explicit DPC tail handling. The scalar cost table and which side of a transfer an observer sees remain provisional. ares and CEN64 supply different interlock assumptions. [Clock][machine] · [Scheduler][reference] · [#497][timing-regression] · [ares timing][ares] | [#29][timing] / [#2][jit] / [#11][pacing]. Split retirement, modeled ticks, host elapsed time and output cadence in every consequential comparison. Test first observer and adjacent/coincident events across CPU, RSP, RDP, VI, AI, PI, SP and SI DMA, Count/Compare and interrupts. Improve access/stall ordering only where observations justify it. Use #560's deferred experiment to set controls for a later timing optimization. |
| RDRAM, caches, TLB, MMIO, DMA and code visibility | **Protect · S2 · high · moderate.** RDRAM bytes, auxiliary hidden bits, CPU caches and device-local state have different guest visibility. Renderer synchronization uses the submitting store's RI view and single-consumer dirty tracking. JIT cached accesses borrow guarded line state. Host/native endian and pointers are implementation details. [Machine][machine] · [DPC interface][dp] · [Renderer sync][render] | [#29][timing] / [#5][lifetime] / [#9][ordering]. Preserve distinct backing-memory, instruction/cache, DMA, texture and native-output observations. Prioritize measured dirty-range and locality improvements. Keep range/version evidence at existing owners. Compare aliases, wrap, self-modifying code, cache writeback and restore before adding fast maps or incremental snapshots. |
| RDP/VI renderer, presentation and capability selection | **Keep** the direction. **Change · S2 · high · moderate** for preferred GPU rejection and optional import alignment. Candidate failure may hide a usable device. CPU delivery survives an unavailable sharing path with a healthy renderer. [Graphics strategy #563][graphics] · [Capability #8][capability] · [Shim][shim] | [#8][capability] / [#30][rdp] / [#33][retro-graphics]. Derive actual requirements, test selected/alternate/all-refused and imported/mirrored modes. Produce the same native effects on qualified paths. Disallow overlapping-instance assumptions until dispatch and resource retirement evidence exists. CPU comparator, Apple translation and native-image exchange remain scoped and conditional. |
| Restore/reset result, obsolete effects and renderer failure | **Change · S1 · high · moderate/large.** Host restore installs guest state before rebuilding and returns success on failure. Cold reset has an analogous outcome. SDL F7 can proceed to ordinary save/Pak writes after apparent success. Dither state fixed by #544 says nothing about this failure. [Host session][session] · [SDL caller][desktop] | [#562][restore] / [#9][ordering] / [#36][progress]. Validate candidate, isolate or quiesce, publish only after success. A contained halt needs a visible failure and a way to recover pre-attempt guest state and confirmed progress, including accepted bytes still in memory. Inject creation/rehydration failure after identity checks, assert old or recoverable state and unchanged durable bytes, and prove no stale callbacks or GPU writes take effect. Trace reset separately through its real caller. |
| Durable progress, export, import and media owners | **Change · S1 · high · moderate.** Qt locks its canonical-digest cartridge save. SDL checks some local paths. Headless compares canonical path strings, missing hard links. Explicit outputs use truncating writes. The shared replace helper truncates a fixed staging path, which can alias protected media. It also reports success when parent-directory sync fails. [Qt progress][qt-progress] · [Headless export][headless-save] · [Writer][storage] · [SDL diagnostic][desktop] | [#36][progress] / [#454][agent-control]. Preflight all diagnostic destinations before writing, including trace/record and aliases to source ROM or progress. Reuse replacement and ownership policy at real save callers. Distinguish successful replacement and confirmed durability, retain recovery data on refusal, and preserve diagnostic sources. Test positive, alias, contention, rename/flush failure and cold reload on each claimed filesystem. |
| Snapshots, replay, rollback and persistence schemas | **Protect · S2 · high · moderate.** Bounded direct-load codecs and in-memory rendered cartridge snapshots exist. Cartridge libretro serialization remains unavailable. Digests name a scoped encoding, and agreement alone leaves uncovered frame, PCM and external effects. Whole-memory checkpoints carry meaningful costs. [Machine snapshot][snapshot] · [M1 codec][codec] · [Libretro ABI][retro] | [#31][continuation] / [#36][progress] / [#13][retro-owner]. Stabilize raw board/Pak interchange and ordinary identity first. Declare only supported snapshot continuations and versions, reject inapplicable state before mutation and test retained outputs. Evaluate incremental snapshots when measured capacity warrants them. Existing rewind, replay and rollback issues own further adoption. |
| Host CPU, SIMD and floating point | **Protect · S2 · high for dependency isolation, medium for unqualified targets · moderate.** Reference uses explicit guest width/endian and APFloat in selected COP1 numerical paths. Renderer uses host-oriented copies. Compiled code uses the compiler's target ABI, host ISA and executable-memory APIs. The default headless build carries neither JIT nor Vulkan/Qt/SDL. [Build graph][cargo] · [COP1][cop1] · [Native owner][native] | [#5][lifetime] / [#24][arm] / [#40][comparison]. Keep 64-bit host scope and portable scalar/explicit numerical baseline. Test signed zeros, subnormal/exception/rounding behavior and exact lane/order before fast paths. Avoid global `target-cpu=native`. Verify runtime CPU capabilities, ABI, page size and permissions on each claimed target. |
| Standalone, Qt bridge, event loops and deployment | **Keep** Qt direction. **Protect · S2 · high · moderate.** Qt GUI and SDL event/audio work stay outside the worker-owned session. Owned bounded CPU frame exchange exists. Adapter Rust lint leaves CMake/QML, platform plugins and actual packaged journeys to specific evidence. [Player worker][qt] · [CMake owner][cmake] · [SDK #555][qt-sdk] | [#370][player] / [#41][package]. Preserve one GUI/presentation owner and shared Rust services. Test normal interactive workflow, accessible focus/keyboard/controller actions, localizable status, stale frames and actual package launch from unrelated cwd without SDK. Consider a second complete frontend only for a demonstrated unmet product constraint. |
| Libretro negotiation, audio/video, input and progress | **Change · S2 · high · moderate.** Intermediate core-owned Vulkan delivers CPU frames. All advertised regions are NTSC and port 1 always supplies a pad although the core has PAL timing and four logical ports. The frontend owns the fixed save-memory buffer. No private file writer is needed. [Adapter][retro] · [Save memory][retro-save] · [Core VI][vi] | [#33][retro-graphics] / [#13][retro-owner] / [#35][input]. Match the actual frontend's negotiated capabilities, timing, geometry, device events, audio and lifecycle. Exercise PAL/NTSC, absent/neutral ports, save-memory coherency and old-buffer lifetime. Verify resizes, reset and refused serialization with real RetroArch. |
| Audio timing, buffering and recovery | **Protect · S2 · high · moderate.** Guest AI clock/rate segments are distinct from host playback. Qt coalesces availability and caps queued input but lacks the diagnostic path's underrun/drop counters and has a narrow restart path. The libretro direct-load path may be refused a rate change. Libretro callbacks can consume only part of a batch. [Qt audio][qt-audio] · [SDL audio][sdl-audio] · [Libretro adapter][retro] | [#11][pacing] / [#13][retro-owner] / [#370][player]. Qualify underflow/overflow, rate changes, device loss/reopen, pause and restore with measurable continuity. Distinguish host resampling/device latency from guest PCM. Make recovery bounded and report loss of optional output without altering guest time. |
| Input, adapter identity, peripherals and replay | **Change · S2 · high · moderate.** SDL assigns currently connected devices to the lowest free slot. Qt feeds optional later-port device states into a guest hotplug API, coupling temporary host loss to guest presence. Core Paks and Transfer Pak/replay policies already own guest media. [SDL gamepad][gamepad] · [Qt worker][qt] · [Host session][session] | [#35][input] / [#34][auto] / [#370][player]. Separate device, player/seat, guest port and medium. Test two identical devices, removal while held or SI transfer pending, rejoin/reordered IDs, and independent Pak bytes/rumble. Compare direct guest scripts, OS virtual events and real devices at their actual observation stages. Later peripherals need explicit writable-medium ownership and safe replay/rollback behavior. |
| Auto configuration, identity and fallback | **Protect · S2 · high · moderate.** Loader/boot is shared but adapter policies still select board/accessory topology and persistence separately. Qt derives a save location before a full shared resolved launch exists. Performance Auto has useful policy boundaries and limited implementation acceptance. [Qt progress][qt-progress] · [Launch contract][architecture] · [Hardware research][hardware] | [#34][auto] / [#14][quality] with [#36][progress]. Resolve effective identity/board/region/ports and authority before opening a writable profile. Keep ordinary absence distinct from malformed or inaccessible media. Use qualified capability and reversible policy action with a reason. Return a usable alternative only within the claimed fidelity envelope. |
| Concurrency, resource generations, cancellation and lifecycle | **Protect · S2 · high · moderate.** Single guest owner and bounded worker/frame/audio exchanges are appropriate. Libretro releases core locks around callbacks for observed reentry. GPU instances, save ownership, reset transactions and stale results have distinct lifetime boundaries. [Qt worker][qt] · [Libretro callbacks][retro] · [Dispatch evidence][dispatch] | [#9][ordering] / [#36][progress] / [#12][android] / [#454][agent-control]. Preserve per-session ownership, bound queues and teardown, cancel or discard obsolete background work, and verify shutdown/relaunch and two isolated sessions. Keep guest CPU/RSP parallelism deferred until an independently justified dependency window improves an actual budget. |
| Android diagnostic, future mobile integration and filesystem | **Protect · S2 · high for current code, medium for actual devices · moderate.** The current Android diagnostic uses direct-load JNI/Kotlin and serialized native ownership. It reads programs from selected document URIs and stores direct-load checkpoints in the app-private directory. The product cartridge path is later work. Android `AtomicFile.finishWrite` can log sync/rename failures and return normally. APK ABI/alignment evidence is separate from page-size/runtime and device performance. [Android guide][android-guide] · [Storage adapter][android-storage] · [AOSP AtomicFile][aosp] | [#12][android] / [#24][arm] with [#36][progress]. Check reported commit/refusal independently. Qualify ARM64, 16 KiB runtime, scoped permissions, process loss, suspension, audio focus, touch/pad reattachment and named graphics driver. Price Qt Android against real JNI/storage/lifecycle and kit constraints before adopting a product path. |
| Dependencies, language, ABI, firmware and contributor cost | **Protect · S2 · high · low/moderate.** Rust keeps semantics local. Cranelift, C++ renderer, Qt, JNI, SDL and libretro reach separate package/ABI boundaries. Pins and patch provenance are present. Existing firmware exception is narrow and does not license additional assets. [Dependency guide][dependencies] · [Policies][development] | Integration owners plus [#43][renovate] / [#41][package]. Maintain minimal FFI lifetime/error and ABI obligations, per-boundary upgrade tests and provenance. Use native toolchain/supported upstream upgrade path before owning new low-level code. Record notices and matching source for actual shipped files, regenerate only from controlled inputs, and keep ordinary gameplay independent of installed SDKs or services. |
| Independent testing, evidence automation and diagnosis | **Protect · S2 · high · low/moderate.** Authored fixtures, real generated-code tests, pinned differential suite and scoped device reports coexist. Conformance walker remains unbounded at subprocess edges. Shared interpreter/JIT semantics, related renderer comparators and synthetic host scaffolds cannot settle hardware behavior. [Testing][testing] · [Walker][walker] | [#38][regression] / [#39][compat] / [#454][agent-control]. Check declared stop and actual work, retain first divergence, bind claims to exact inputs and expected sources. Bound the existing walker and add a negative control. Add fuzz/property checks at risky codecs or transformations when they expose failures ordinary cases miss. Use D15 solver work on bounded arithmetic equivalence when a transformation warrants it. |
| CI, release, ecosystem, privacy and operations | **Keep · S2 · high for workflow, medium for release · moderate.** A stable Required gate plus focused opt-in/device evidence fits present cost. Verified builds do not establish signed packages, update and rollback, permissions, save continuity or libretro distribution. Metadata, artwork, achievements and online play are optional consumers. [CI][ci] · [Release criteria][beta] · [Product roadmap][product] | [#41][package] / [#39][compat] and existing M6 owners. Reproduce a clean package, record toolchain and runtime closure, test update and recovery over existing saves. Verify external launch and optional services cannot become progress or gameplay authorities. Keep no-account/offline use, intentional exports, and existing cost controls. |

## Design consequences

- **Machine and time.** N64 register widths, address and instruction
  visibility, hardware event order, bus side effects and external observations
  are the target behavior. Pinch64's stable contracts are instance ownership,
  independently observable effects, explicit unfinished guest work, and a
  continuation at the boundaries it advertises. Nominal PClock calibration,
  host frame pacing, storage layout, number of cache slots and renderer
  delivery are implementation choices. Keep machine-owned event ordering.
  Elapsed ticks may grow through non-retiring work. A region that cannot
  reproduce a relevant interleave should return before the access, use a
  shared paced helper, or expose a resumable operation. An after-the-fact
  restart cannot undo an observed MMIO write or interrupt.
- **Memory and rendering.** Preserve canonical RDRAM and hidden/native
  effects together with the guest cache, TLB, RI and pending-transfer view.
  A published write is visible to its qualified first observer. A durable
  checkpoint can omit host-owned dirty bitmaps or caches when rebuilding
  reconstructs their effects. Retain serial completion as the simplest
  justified comparison for new overlap. Separate RDP guest work, host
  completion/fences, VI output and copies into a presenter. Keep GPU
  handles, allocation alignment and endianness conversions in the owning
  integration.
- **Execution and analysis.** Share operations, effect authority, code
  visibility and observations at existing ownership boundaries. Region
  formation, register allocation, compiler IR, cache layout and native ABI
  are replaceable. Keep distinct CPU/RSP semantics and use shared code or
  tools where there are actual consumers. A compiler, prefetched analysis,
  alternative renderer or frontend may fail independently. A recoverable
  refusal returns before the rejected operation's guest effects or publication.
  An unrecoverable transition halts visibly with recoverable confirmed progress.
- **Output and host effects.** The host can discard an obsolete unpresented
  frame, stop a rumble route, or reconstruct an audio device. It cannot undo
  already played PCM, emitted accessory/network traffic or overwritten
  media. Checkpoint restore and predicted execution therefore need an
  explicit frontier for which effects are eligible to leave the session.
  Preserve previous progress before intervening in ordinary save paths.
  Use existing session ownership and freshness checks at callbacks and
  candidate publication.
- **Practical checkpoint bounds.** RAM plus hidden bytes alone carry
  6 MiB for a 4 MiB cartridge machine and 12 MiB for an 8 MiB machine. Full
  copies at 60 checkpoints per second imply 360 or 720 MiB/s before devices,
  compression and restoration. The five Rust renderer mirror/scratch
  volumes alone account for about 14 or 28 MiB per renderer. These are
  arithmetic floors. Measure peak memory, pause tails
  and retained window before assuming staging two renderers, rewind or
  rollback needs a page journal. [Machine][machine] · [Renderer][render]
  · [Multiplayer][multiplayer]

### Decision coverage

The register above uses the accepted decision IDs and experiment scope.
These groups cover the [decision register](../DECISIONS.md#register) and
[existing experiments](../IMPLEMENTATION_PLAN.md#9-experiment-register).

| Decisions | Disposition and experiment boundary |
| --- | --- |
| D01–D06 | Keep machine, ownership and distinct processor semantics. Protect effect ordering, timing refinement, exact exits and guest memory views before growing generated work or deferred publication. |
| D07–D09, D16 | Keep the graphics strategy. Use E04/E06–E08 only for the named shader, CPU comparison or capability trigger. E05 can extend demonstrated memory dependency improvements with serial comparison. |
| D10–D12, D15, D18 | Keep the selected first backend and independent RSP comparator. Continue E01. Defer E02/E03 and renewed E13 integration until the corresponding code, compile-cost or microcode evidence warrants them. |
| D13–D14, D19–D20 | Keep thin native adapters, source/provenance policy and redistributable scoped evidence. Protect frontend lifecycle, delivery and unattended isolation in their current owners. |
| D17, D22–D23, D27–D28 | Defer E09 guest parallelism. Protect one guest contract and explainable, bounded host decisions. E11/E16 depend on independently qualified state, cost and destination behavior for the actual enhancement or control. |
| D24–D26 | Protect the independent identities of content, guest topology and durable progress. E10 and rollback depend on continuation and suppression of unconfirmed effects. Keep original adapters and unusual media under their separately qualified M6 owners. |
| D21, D29–D30 | Investigate E12/E14–E15 and E17–E18 as staged and conditional. Require actual incremental benefit, precise continuation and sustainable cross-workload reuse before adopting results as product paths. |

## Data to preserve

| Class | Contract and evolution |
| --- | --- |
| Cartridge and accessory progress | Treat raw save board and Controller Pak data as durable player-owned media. Verify known sizes, byte order, identity and external format claims. Own one writable instance per mounted medium. Preserve an existing file through malformed import, interruption or failed recovery. Libretro's frontend-owned buffer and combined legacy layout use an adapter contract, including an explicit scope for appended larger boards. |
| Checkpoints and save states | Internal snapshots are replaceable representations. An advertised external state needs bounded, versioned decoding, strong identity and a tested continuation envelope. Include unfinished guest operations, mode/topology/media and timing/visibility behavior where material. Validate before installing resources. Accept safe rejection of incompatible pre-release schemas. Keep UI, native executable resources and adapter handles derived. |
| Replay and multiplayer records | Preserve content identity, qualified input sample boundaries, deterministic options, seed/materialization, relevant device events and initial-state contract. Output hashes are useful diagnostics. Verify interesting boundaries with real observations and submit speculative effects only after confirmation. Encode recordings or network messages only when an actual feature qualifies their scope. |
| Config, mappings and patch recipes | Preserve intent, explicit overrides, stable profile associations and explainable migration. Keep transient device IDs, machine handles and vendor strings out of durable identity. Verify normalized input and effective result of each content-changing recipe. Keep the original image and ordinary saves separate from derived content. |
| Program annotations and compatibility records | Record version/build/platform, reproduction, expectation provenance, address mapping, scope and confidence. Maintain the most useful small redistributable evidence. Local private input can inform aggregate findings without becoming a reproduction prerequisite. Metadata and remote sources remain optional. |
| Code, shader and derived asset caches | Private, bounded, versioned and reconstructable. A bad key, lost cache, unavailable driver or obsolete result triggers recompute, conservative fallback or a scoped refusal. Avoid accepting third-party machine code as a cache. Native exports, if adopted, are separately packaged application artifacts with their own provenance and lifecycle. |

## Portability and release

| Stage and environment | Qualify the real boundary |
| --- | --- |
| Cloud/headless | Build and run the reference path from a clean checkout with locked inputs and case evidence. Distinguish CPU-only diagnostics, software Vulkan, virtual GPU and native driver. Maintain bounded local process recovery and useful negative outcomes. |
| PC beta | Keep the accepted PC scope and verify Windows x86-64 and each claimed Linux x86-64 package separately. Use the exact graphics and UI paths, suitable physical devices, relevant input/audio and filesystem, and supported RetroArch configuration. Qt 6.12.1 workflows in #555 give specific integration evidence. CMake currently selects Linux or MSVC and carries its native link closure. Verify standalone and core installs, safe update/save compatibility, useful symbols/notices and recovery without SDKs or an account. |
| ARM64 Windows and Linux | Test a linked ARM64 reference executable, then native guest execution, then actual target JIT, driver and user paths as applicable. A Linux musl cross-link or QEMU run is a different result from ARM64 native execution. Exercise correct ABI widths, unaligned and endian-sensitive cases, host page sizes, executable memory and instruction-cache publication. Include Windows dynamic-code policy and loader/packager differences. |
| SteamOS and other lower-power PC devices | First qualify a named Steam Deck/Gamescope/RADV path when scoped. Cover dock, controller duplication/hotplug, suspend and the intended package or installed core. Measure sustained warm pacing, audio headroom, memory/energy and fan/thermal behavior at the native renderer preset. Windows handhelds and older integrated GPUs have independent envelope evidence. |
| Android ARM64 | Existing x86-64 AVD startup and two-ABI APK/16 KiB alignment evidence are preparation. Require actual 16 KiB device/runtime behavior, main/worker lifecycle across background and process loss, safe Storage Access Framework grants/writes, audio focus, input and real system Vulkan on scoped devices. Verify the Qt public Android kit matrix before sharing UI. Its SDK/Gradle/AGP choices differ from the diagnostic shell. |
| Apple Silicon / macOS | Start with reference CPU and cold/warm package lifecycle, then the graphics strategy's translation and mirrored-memory feasibility. Compare sustained contention on unified memory. Test executable memory under actual signing and Hardened Runtime policy if selecting native CPU, and separately qualify framework deployment and notarization. A real host result and owner support decision precede a product claim. |

The PC beta contract is in the [implementation plan][beta]. Distribution,
platform-support and fidelity changes continue through the accepted decision
authority. Broader platform work remains staged. Source claims about OS
capabilities use the official [Android page-size][android-pages],
[Qt Android matrix][qt-android], [Windows dynamic code][windows-jit] and
[Apple JIT entitlement][apple-jit] documentation.

## Delivery and experiments

The sequence prioritizes current risks. Ready independent slices can run in
parallel. Optional experiments and later device evidence do not gate PC beta.

| Stage | Existing owner and entry point | Measurable acceptance or decision |
| --- | --- | --- |
| 1. Correct failures with progress consequences | [#562][restore] and [#36][progress]. Use the affected SDL restore caller and authored cartridge. Scope the cold-reset cousin with lifecycle consumers. | After identity validation, inject renderer failure. Rejected snapshot bytes, output and stale writes stay ineligible. Check distinguishable pre-attempt live, target and durable bytes. Retain the caller's prior usable view or recover its confirmed state after an explicit halt. Preserve a later successful flush of accepted live bytes and verify cold relaunch. On success, match next native effects, frame and PCM. Exercise aliased destinations, unowned staging collisions, two writers, and before/after-replacement failure on qualified filesystems. |
| 2. Add low-cost safeguards before expansion | [#454][agent-control] and [#36][progress] for source/destination isolation, [#5][lifetime] for recoverable code refusal, [#34][auto]/[#35][input] for identity and exclusive media. | Same-file and hard-linked export refuse before source mutation. Trace/record at an aliased input cannot change originals. Standalone reports resolved board, selected capability and refusal/override reason before writable ownership. Device disconnect neutralizes its assigned controls, with the logical port/Pak outcome explicit. Denied native publication leaves ordinary execution and no eligible code. |
| 3. Continue timing, graphics and performance | [#29][timing], [#497][timing-regression], [#8][capability], [#9][ordering], [#10][perf], [#2][jit], [#32][ir-owner]. | Use authored or hardware-backed Count/Compare, cached/uncached PI/SI/SP/DMA and VI/AI cases. Start with adjacent-tick and equal-tick observers and a pending-operation restore transcript. Vary NTSC/PAL and compare software models as secondary evidence. Profile cold/warm and paced/unpaced controls with guest progress unchanged. Admit only useful regions or batches with exact observed results and no unacceptable loss of a same-base control. |
| 4. Run bounded optional experiments | [#6][cache], [#7][prepare], [#3][analysis], [#4][services], [#40][comparison], [#8][capability]. | For static facts, freeze one exact span/overlay and one consumer, then a withheld workload. Record rejected near matches, unknown dispatch, maintenance and independent observations. E17 exercises one equivalent routine. E18 separately exercises an authored timer/queue service and compiled callback. Measure every exposed continuation. Compare demand and preparation at equal budgets and count actual work. Compiler or presentation substitutions need targeted attribution and a fixed valid baseline. Predeclare budgets from named workloads and variability, then adopt, narrow, defer or reject on the measured increment. |
| 5. Qualify the scoped PC beta | [#11][pacing], [#13][retro-owner], [#15][sustained], [#36][progress], [#39][compat], [#41][package], [#370][player]. | Run ordinary packaged and clean-profile Open, play, pause, controller/reconnect, save, return, restart and update journeys. Verify sustained 1× on the qualified guest profile, VI/AI cadence, host latency and audio tails, resource usage, effective defaults and relevant negative cases. Label provisional diagnostic timing separately. Keep independent claims for native GPU and real frontend negotiation. |
| 6. Expand platform evidence deliberately | [#24][arm], [#12][android], [#40][comparison], [#15][sustained] and scoped graphics owners. | Progress from build to simulated or native execution to named device and sustained package evidence. Adopt the evidence-backed support envelope after lifecycle, storage, input/audio, graphics and cost checks. |
| 7. Consider later research | Existing M6 replay, multiplayer, enhancement, peripheral and ecosystem owners. | Require qualified continuation and effect ownership for speculative execution. Adoption needs transfer across workloads, deliberate distribution and maintenance ownership. Explicit approvals remain for a separate native runtime, an additional shipping renderer/compiler, broader support, and altered beta or default fidelity. |

## Audit validation

- Debian 13 x86-64 and pinned Rust 1.100.1 built the locked headless
  target. Subsequent offline version and M0 runs passed, with 26/26 expected
  observations. The deliberate mismatch exited 1 and reported `gpr.r10`
  expected `0x38`, actual `0x37`. All 144 selected default-feature Rust tests
  across headless, host, Android and libretro passed. The Android tests
  exercised the Rust host adapter. All 13 selected core native CPU tests
  passed on x86-64 and exercised the compiled path. All six conformance
  parser tests passed. These tests exclude device and packaged Qt claims.
- The locked reference headless target linked for
  `aarch64-unknown-linux-musl`. `readelf` showed little-endian ELF64,
  machine AArch64. No guest executed on this cross-linked artifact.
  The locked normal/build dependency graph contained 31 package versions
  for headless, 69 with `native-cpu`, and 28 for Qt `player`. The headless
  graph keeps compiler, renderer and UI dependencies optional or separate.
- An isolated Linux headless CLI probe used the authored
  [SRAM-counter fixture][sram-fixture] and a synthetic save with first word 7.
  Input and output were distinct paths to the same inode. Running
  `pinch64 cartridge run --fields 2 --format json --save INPUT --save-out OUTPUT counter.z64`
  exited 0 with `save_written: true`, and rereading INPUT returned 8.
  A positive export to a distinct file and a same-path refusal remain
  covered by the existing tests. This establishes a real input-overwrite
  path for hard-linked destinations. A separate synthetic marker test of
  the shared writer reproduced overwrite through an already aliased staging
  file even with distinct intended input and output.
- An isolated Linux libretro callback harness loaded authored EDE and EDP
  cartridge fixtures. Both returned NTSC, 59.82610523004171 fps and
  serialize size zero. Setting all four frontend devices to None still
  caused an input-state callback query for port index 0 on the PAL fixture.
  This is direct ABI evidence. Real frontend timing, graphics negotiation and physical
  input remain separately qualified. [Libretro entry points][retro]
- A controlled walker mock produced three rounds with the same blocked
  name, with skip sets empty, one name, and the same one name. The shim
  stopped the probe. This identifies a no-progress path in the existing
  harness without asserting that the actual ROM currently repeats one.

## Evidence still needed

Applicable source traces and diagnostics identify failure and improvement
boundaries. They leave physical N64 calibration, wider retail coverage,
real RetroArch negotiation, sustained PC/audio/device measurements,
native ARM64/16 KiB Android gameplay, Apple translation and active executable
memory policies to their owning qualification work. No private cartridge,
save, firmware or owner PC was used by this audit. Reproduce future comparisons
with documented public inputs where feasible. Use existing compatibility
and affected-host evidence records for scoped private observations.

[audit]: https://github.com/boburning/pinch64/issues/564
[base]: https://github.com/boburning/pinch64/tree/70a8e00067b0880e6047469790e21c931bc2937a
[previous]: 2026-12-09-roadmap.md
[architecture]: ../ARCHITECTURE.md
[decisions]: ../DECISIONS.md
[testing]: ../TESTING.md
[development]: ../DEVELOPMENT.md
[dependencies]: ../DEPENDENCIES.md
[execution-plan]: ../IMPLEMENTATION_PLAN.md#unified-execution-delivery
[product]: ../PRODUCT_ROADMAP.md
[hardware]: ../HARDWARE_RESEARCH.md
[multiplayer]: ../MULTIPLAYER.md
[d21]: ../DECISIONS.md#d21-delivery-boundaries
[d30]: ../DECISIONS.md#d30-delivery-boundaries
[beta]: ../IMPLEMENTATION_PLAN.md#11-beta-acceptance-criteria
[android-guide]: ../../android/README.md
[shared-pr]: https://github.com/boburning/pinch64/pull/526
[graphics]: https://github.com/boburning/pinch64/pull/563
[graphics-main]: https://github.com/boburning/pinch64/commit/644bc3860c4558ea32036b619e0efac7b58d300a
[qt-sdk]: https://github.com/boburning/pinch64/pull/555
[dep-policy]: https://github.com/boburning/pinch64/pull/547
[sdl-pr]: https://github.com/boburning/pinch64/pull/550
[maven-pr]: https://github.com/boburning/pinch64/pull/557
[jit]: https://github.com/boburning/pinch64/issues/2
[analysis]: https://github.com/boburning/pinch64/issues/3
[services]: https://github.com/boburning/pinch64/issues/4
[lifetime]: https://github.com/boburning/pinch64/issues/5
[cache]: https://github.com/boburning/pinch64/issues/6
[prepare]: https://github.com/boburning/pinch64/issues/7
[capability]: https://github.com/boburning/pinch64/issues/8
[ordering]: https://github.com/boburning/pinch64/issues/9
[perf]: https://github.com/boburning/pinch64/issues/10
[pacing]: https://github.com/boburning/pinch64/issues/11
[android]: https://github.com/boburning/pinch64/issues/12
[retro-owner]: https://github.com/boburning/pinch64/issues/13
[quality]: https://github.com/boburning/pinch64/issues/14
[sustained]: https://github.com/boburning/pinch64/issues/15
[arm]: https://github.com/boburning/pinch64/issues/24
[cpu]: https://github.com/boburning/pinch64/issues/26
[timing]: https://github.com/boburning/pinch64/issues/29
[rdp]: https://github.com/boburning/pinch64/issues/30
[continuation]: https://github.com/boburning/pinch64/issues/31
[ir-owner]: https://github.com/boburning/pinch64/issues/32
[retro-graphics]: https://github.com/boburning/pinch64/issues/33
[auto]: https://github.com/boburning/pinch64/issues/34
[input]: https://github.com/boburning/pinch64/issues/35
[progress]: https://github.com/boburning/pinch64/issues/36
[regression]: https://github.com/boburning/pinch64/issues/38
[compat]: https://github.com/boburning/pinch64/issues/39
[comparison]: https://github.com/boburning/pinch64/issues/40
[package]: https://github.com/boburning/pinch64/issues/41
[renovate]: https://github.com/boburning/pinch64/issues/43
[player]: https://github.com/boburning/pinch64/issues/370
[rdp-copy]: https://github.com/boburning/pinch64/issues/428
[agent-control]: https://github.com/boburning/pinch64/issues/454
[timing-regression]: https://github.com/boburning/pinch64/issues/497
[stall-trial]: https://github.com/boburning/pinch64/pull/560#issuecomment-7606677272
[restore]: https://github.com/boburning/pinch64/issues/562
[dispatch]: https://github.com/boburning/pinch64/issues/8#issuecomment-7605487404
[machine]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-core/src/machine.rs#L38-L144
[reference]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-core/src/reference.rs#L50-L235
[ir]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-core/src/integer_ir.rs#L445-L474
[native-select]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-core/src/reference/native.rs#L98-L335
[native]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-native/src/lib.rs#L331-L417
[rsp]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-core/src/rsp.rs#L240-L286
[vector]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-core/src/rsp_vector.rs#L304-L373
[dp]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-core/src/dp.rs#L911-L957
[render]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-host/src/render.rs#L108-L198
[vi]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-core/src/vi.rs#L47-L60
[shim]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-rdp/native/shim.cpp
[session]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-host/src/cartridge.rs#L656-L706
[desktop]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-desktop/src/cartridge.rs
[storage]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-host/src/storage.rs#L14-L72
[sram-fixture]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-headless/tests/cartridge_run.rs#L724-L815
[headless-save]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-headless/src/run.rs#L654-L667
[snapshot]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-core/src/diagnostic.rs#L466-L534
[codec]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-core/src/m1/codec.rs#L31-L72
[cop1]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-core/src/cop1.rs
[cargo]: https://github.com/boburning/pinch64/blob/70a8e00/Cargo.toml
[qt]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-qt/src/player.rs
[qt-progress]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-qt/src/progress.rs#L21-L82
[qt-audio]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-qt/src/audio.rs
[sdl-audio]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-sdl/src/sound.rs
[gamepad]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-sdl/src/gamepad.rs#L160-L229
[cmake]: https://github.com/boburning/pinch64/blob/70a8e00/frontend/qt/CMakeLists.txt
[retro]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-libretro/src/frontend.rs
[retro-save]: https://github.com/boburning/pinch64/blob/70a8e00/crates/pinch64-libretro/src/save.rs
[android-storage]: https://github.com/boburning/pinch64/blob/70a8e00/android/app/src/main/kotlin/io/github/boburning/pinch64/Storage.kt#L39-L62
[ci]: https://github.com/boburning/pinch64/blob/70a8e00/.github/workflows/ci.yml
[walker]: https://github.com/boburning/pinch64/blob/70a8e00/conformance/nemu64-test/walk.py#L164-L196
[ares]: https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/memory/io.hpp
[cl-memory]: https://github.com/bytecodealliance/wasmtime/blob/af889753ac9218cb98eb0ed3ffd5e26ee8650c3e/cranelift/jit/src/memory/system.rs#L95-L110
[n64recomp]: https://github.com/N64Recomp/N64Recomp/tree/598ce2080004a5672d604dceadbda436045307b7
[modern-runtime]: https://github.com/N64Recomp/N64ModernRuntime/tree/e4342ae030a9d94aa97a81aafd3368ed7daa74df
[orc]: https://llvm.org/docs/ORCv2.html
[mlir]: https://mlir.llvm.org/docs/Rationale/Rationale/
[copy-patch]: https://arxiv.org/abs/2011.13127
[aosp]: https://github.com/aosp-mirror/platform_frameworks_base/blob/android-15.0.0_r1/core/java/android/util/AtomicFile.java#L172-L187
[android-pages]: https://developer.android.com/guide/practices/page-sizes
[qt-android]: https://doc.qt.io/qt-6.12/supported-platforms.html#android
[windows-jit]: https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-process_mitigation_dynamic_code_policy
[apple-jit]: https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.cs.allow-jit
