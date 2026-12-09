# Pinch64 Implementation Plan

> Repository edition of the approved v1.5 plan, with the December 8, 2026
> [player-focused qualification update](#11-beta-acceptance-criteria) and
> [peripheral expansion](#m6--enhancement-and-hardware-expansion), with the December 9
> [product and ecosystem audit](PRODUCT_ROADMAP.md) and
> [common-enhancement roadmap](ENHANCEMENTS.md) and
> [production artwork plan](ARTWORK.md).
> Historical setup observations below describe the planning snapshot. The
> [repository README](../README.md) states implementation status; the
> [GitHub Project](https://github.com/users/boburning/projects/3) owns live work
> status. [AGENTS.md](../AGENTS.md) and [the development policy](DEVELOPMENT.md)
> govern review, verification, integration, and cleanup for every substantive PR.

**Version:** 1.5  
**Prepared:** December 6, 2026  
**Updated:** December 9, 2026  
**Status:** The product and engineering slate described as approved below has been accepted. D20 agent-control and investigation scope is approved for staged delivery; detailed interfaces remain design choices. Read live implementation and acceptance evidence in the Project.  
**Scope:** A new N64 emulator for Windows, Linux, and Android, with a first-class libretro core.

**Project identity:** Pinch64, selected by the user. Use `pinch64` for the repository and executable, `pinch64-` for project crate names, and `pinch64_libretro` for the libretro binary stem. The public repository is [boburning/pinch64](https://github.com/boburning/pinch64), and the live delivery board is [Pinch64 Project #3](https://github.com/users/boburning/projects/3). The application namespace is `io.github.boburning.pinch64`. Keep user-data paths independent of package versions and development runs isolated from ordinary user data.

**Approved project defaults:** A public repository under the user's GitHub account; GPL-3.0-or-later for original code with third-party terms preserved; one shared Rust machine core; Windows/Linux desktop and libretro targets; early portable ARM64/Android design; routine development and applicable verification on capable authorized local/cloud runners without owner-PC access; the owner's PC as the current hardware-specific product/performance reference; offline operation without automatic telemetry; proportionate CI and independent review.

**Version 1.5 tradeoff-policy update:** The user approved the engineering priorities/defaults and clarified the verification scope on December 7, 2026. D23 records one fidelity contract, sustained native-resolution intended-speed play before optional quality, measured resource/latency choices, and proportional decision authority. The owner's PC is the current hardware-specific product/performance reference; routine work can use applicable local/cloud execution evidence without access to it. The owned Steam Deck and owner-reported Xiaomi phones are optional test resources; H700/RK3566 and other unowned devices remain future candidates. The [host inventory](TESTING.md#development-targets-and-release-qualification) distinguishes availability from qualification. This supersedes earlier additional-device milestone gates while preserving all 40 work-package IDs and D21/D22 mechanism ordering. The [architecture policy](ARCHITECTURE.md#engineering-tradeoffs), [current host verification scope](TESTING.md#current-host-verification-scope), and [tradeoff workflow](DEVELOPMENT.md#resolving-tradeoffs) own the detailed rules. No implementation, minimum specification, or measured performance is implied.

**Optional Android development clarification — December 7, 2026:** Document [Android Studio/AVD development on the PC](TESTING.md#optional-android-development-on-the-pc) within M1-04 preparation and later M3-06/M4-05 integration. Its setup and execution may be deferred; neither AVD success nor testing an owned phone becomes a prerequisite for current PC development, merge, milestone progression, or release. This adds no work package, CI matrix, tooling installation, or implemented Android capability.

**Portable development clarification — December 7, 2026:** The owner approved [independent local/cloud development](DEVELOPMENT.md#portable-local-and-cloud-development) using shared instructions, repository-owned setup/commands, and evidence scoped to actual capabilities. M0-01 proves a fresh cloud headless build; M0-03/M0-04 add real public diagnostic execution, repeat/restore and a precise negative comparison, with inputs recorded by M0-05. This stages existing work without new dependency edges, provider matrices, or a PC connection. Specialized hardware and release claims still need relevant evidence; missing capabilities cannot be converted to passes.

**Limits and compatibility clarification — December 7, 2026:** The owner requested protection against early limits or coupling that would force costly later migration. Apply [limits and change boundaries](ARCHITECTURE.md#limits-and-change-boundaries): distinguish actual hardware/protocol constraints and protective bounds from host budgets and durable consumer contracts. Keep adjustable host choices and upstream representations out of canonical/persisted contracts; define explicit exhaustion and compatibility behavior when introduced. Existing packages own the corresponding checks, with no new dependency edges, generic framework, hardware gate or perpetual pre-release compatibility promise.

**Version 1.4 roadmap update:** The user approved automatic performance and quality control on December 7, 2026. D22 preserves guest behavior while adapting qualified host-side quality to sustain intended speed, healthy audio, stable presentation, and bounded latency. M0-02 adds only the guest/host measurement boundary; M3-04/M3-05 qualify available controls and transitions, M3-07 supplies measurements, and E16 evaluates live control without blocking the fixed-quality renderer. New M4-08 delivers the shared policy after pacing exists; M4-05/M4-06 integrate the applicable host behavior and M5-04 qualifies sustained results. Broader enhancements remain M6 work. All existing IDs and D21 staging are retained; no implementation or performance result is implied.

**Version 1.3 roadmap update:** The user approved the ctrnative-inspired compilation direction on December 7, 2026. D21 records the shared-machine contract; M0-02 defines its invariants, M3-02/M3-03 qualify native execution, M3-08/M3-09 stage optional persistent reuse and known-code preparation, and M6-01/M6-02 retain broader AOT research and native exports as later work. Existing work-package IDs are preserved. These are planned capabilities, not implementation or performance claims.

For the December 2026 ecosystem strategy, use [decompilation-assisted investigation](TESTING.md#decompilation-assisted-diagnostics)
in M2. D21 compares local history with optional exact-revision hints in M3 after
safe native execution and the persistent-reuse evaluation. M4 retains automatic
identity and hardware configuration. M5 qualifies benefits and fallback across
researched and under-researched workloads. M6 retains broader discovery, profile
guidance, enhancements and separately evaluated native exports. The [ecosystem
research](ECOSYSTEM.md) records reuse choices and evidence. Existing work-package
IDs, renderer ownership and beta gates remain in effect.

**Multiplayer roadmap update:** D24 and the [delivery contract](MULTIPLAYER.md)
assign four-port local play, frontend netplay qualification and standalone
online work to their owners. Preserve the beta sequence, active machine work,
and existing milestone/work-package identities. The
[source audit](MULTIPLAYER_RESEARCH.md) records gaps and technology choices
pending measured qualification.

**Agent-control roadmap update — December 9, 2026:** D20 now has an explicit
delivery owner, [M2-07 #454](https://github.com/boburning/pinch64/issues/454),
for local session control, coherent observations and reproducible failures.
The [agent testing roadmap](AGENT_TESTING.md) maps controller, persistence,
frontend, host-output and platform acceptance to the existing M4/M5 owners.
Reuse delivered diagnostics and virtual-controller tools. Start on runnable
slices without waiting for complete renderer restore, changing D13, reopening
closed M0/M1 work or blocking independent M2/M3 progress.

**Enhancement roadmap update — December 9, 2026:** D28 approves staged delivery
of common emulation enhancements. The [enhancement contract](ENHANCEMENTS.md)
owns per-feature scope and acceptance. Existing M3/M4 packages retain resolution,
pacing, input and progress contracts; M6-20 owns optional visual presentation
and capture, M6-19 supplies verified patch launches, and new
[M6-25 #499](https://github.com/boburning/pinch64/issues/499) owns scoped game
enhancements and cheats. Preserve all existing IDs and initial beta gates.
Approval records planned work, not implemented or qualified support.

## 1. Product goal

Build an emulator that opens supported N64 game images, configures the emulated hardware automatically, and runs them at the intended guest speed with dependable graphics, audio, controls, saves, and state restoration. Users should not need to select a CPU engine, RSP implementation, graphics plugin, timing mode, or game-specific compatibility settings.

The machine must execute ordinary cartridge programs and arbitrary RSP microcode. Running a game must not require decompilation, a manually recovered function map, or a separate compiled port. Native compilation is an execution technique inside the emulator.

The intended improvement over existing products is the combination of accurate behavior, predictable performance, automatic configuration, reliable state handling, and consistent standalone/libretro integration. Rust, a JIT, or Vulkan alone does not establish that improvement.

### Success means

- A shared core runs the same workload through standalone desktop, Android, libretro, and headless tools.
- Correctness claims identify their evidence and scope.
- Supported workloads run at the intended guest speed on qualified hardware without technical tuning.
- Automatic quality uses qualified host controls to preserve that experience, restores quality when capacity returns, and explains when the device cannot meet the target within safe settings.
- Compilation, rendering, and host scheduling do not change guest-visible results or event ordering.
- Ordinary open/play/save/suspend/resume workflows preserve user data.
- New fixes address reusable hardware behavior wherever possible.
- Over time, qualified support covers documented software-visible N64
  peripherals, unusual cartridge hardware and modern interfaces. Adopt shared
  guest models for proven equivalents and distinguish input mapping, media
  interchange, raw passthrough and preservation.
- Advanced optimization remains replaceable without rewriting the machine model.

### Delivery strategy

Deliver a sequence of runnable machines with increasing coverage and speed:

1. Deterministic execution harness and explicit contracts.
2. A portable diagnostic program with input, output, and restore.
3. A coherent machine using reference CPU/RSP execution and baseline paraLLEl-RDP integration with its existing shaders, reaching reproducible gameplay scenarios.
4. Selected CPU/RSP acceleration and refinement/qualification of graphics integration.
5. Complete the desktop/libretro workflows qualified on the PC; preserve Linux/ARM64/Android paths and qualify additional hosts separately without blocking the PC release.
6. Qualified releases for each declared host envelope, followed by optional enhancements and expanded hardware.

Architecture contracts are fixed early. Implementation candidates earn their place through bounded experiments. Numerical performance budgets are set from measured baselines and the chosen support floor, rather than invented before an implementation exists.

## 2. Product scope

### Initial release scope

| Area | Commitment |
| --- | --- |
| Hosts | Windows and Linux remain desktop targets. Capable authorized local/cloud runners can verify routine work without owner-PC access; scope each result to the actual OS/backend. The PC remains the current hardware-specific product/performance reference. ARM64/Android portability begins early; additional product-device qualification is deferred without blocking the qualified PC path. |
| Delivery | First complete product: the qualified PC standalone/libretro paths and headless tools. Prepare a thin Android adapter through suitable PC-based checks; native Android product qualification remains later, separately scoped work. |
| Software | Cartridge games, homebrew, and modified images using supported hardware |
| Console memory | Base and Expansion Pak configurations |
| Boot | Explicit reset, PIF/CIC behavior, and cartridge boot handling for declared supported variants |
| Cartridge persistence | Standard save hardware used by the supported cartridge scope |
| Input | Four controller ports for local multiplayer, practical analog mapping, Controller Pak and rumble support |
| Output | Correct guest video/field progression and audio production; host-side presentation and resampling |
| State | Reset, pause, persistent cartridge saves, versioned snapshots, deterministic replay for covered behavior |
| Configuration | Default automatic hardware selection for verified cartridge revisions, required memory and standard controller/Pak paths, with manual control and generic launch for unknown images. Automatic quality within qualified controls and user bounds, with startup-only selection where live changes are not qualified |
| Operation | Offline play, no account requirement or automatic telemetry, local settings and caches, explicit diagnostic export |

Windows is the primary desktop integration target and Linux remains a desktop target. Preserve ARM64/Android ownership and portability early through explicit boundaries, cross-builds, and useful simulated/emulated checks on the PC. Native execution, driver, storage, surface, and lifecycle claims on other hosts remain unverified until their own evidence exists; they do not block PC implementation, merge, milestone progression, or release. Initial host scope is 64-bit. See [current host verification scope](TESTING.md#current-host-verification-scope).

### Expansion scope

Retain these as explicit later work:

- Documented regional, licensed, unlicensed and modern N64 peripherals and
  cartridge interfaces, staged in M6. See the [hardware inventory](PERIPHERALS.md).
- Native 64DD, including its storage, timing, boot and state requirements.
- macOS qualification and its graphics backend requirements.
- A complete netplay product, beyond the deterministic state infrastructure.
- Generalized higher-frame-rate conversion and widescreen modifications.
- Broad precision/interpolation metadata across arbitrary RSP programs.
- GPU execution of arbitrary RSP microcode.
- Broader static code discovery, per-game native exports, or AOT distribution. Persistent reuse and preparation of known code are separately staged as optional late-M3 work after native execution qualification.
- Additional emulated systems.

Games requiring unsupported peripherals must be labeled accordingly. The first release must not claim complete catalog support while excluding hardware needed by particular titles.

## 3. Decision register

“Approved” means an accepted architectural or starting implementation choice. “Proposed” means an additional recommendation from the agent-development review. “Experiment” means conditional work with a decision rule. An approved initial backend can still be replaced when evidence justifies it; it is not a permanent public API.

| ID | Decision | Status | Rationale and completion rule |
| --- | --- | --- | --- |
| D01 | One instance-owned canonical guest machine | Approved | Frontends, execution engines, rendering, state restoration, and debugging refer to the same machine state. |
| D02 | Rust core with bounded unsafe and foreign-code boundaries | Approved | Keep state ownership explicit. Unsafe operations belong around executable memory, selected intrinsics, GPU interfaces, and narrow FFI. |
| D03 | Reference execution plus executable semantic IR | Approved | The reference aids diagnosis and IR supplies an inspectable acceleration path. Shared semantics establish backend agreement, not independent hardware truth. |
| D04 | Separate CPU and RSP semantics within shared execution infrastructure | Approved | Share useful machinery without forcing different processors into an inaccurate common instruction model. |
| D05 | Deterministic guest time and explicit unfinished operations | Approved | Host scheduling and wall-clock time cannot define device ordering. |
| D06 | Guest caches and memory views are distinct from host caches | Approved | Observable guest state is preserved; generated code and GPU resource caches remain rebuildable. |
| D07 | paraLLEl-RDP as the initial production RDP implementation | Approved starting choice | Reuse the established implementation and existing comparison infrastructure. Validate scheduling, memory visibility, VI, and complete state integration; add focused independent checks where they resolve a gap. |
| D08 | Current Vulkan tooling and an explicit runtime capability profile | Approved | Establish the current PC profile from the selected renderer and actual desktop/libretro integration; qualify additional host profiles separately. |
| D09 | Retain paraLLEl-RDP's existing shader pipeline initially | Approved starting choice | A shader-language migration or replacement renderer requires a demonstrated need. Slang is a conditional experiment, not initial delivery work. |
| D10 | Cranelift as the first CPU native backend | Approved starting choice | Measure its integrated correctness, execution/compilation cost, and host behavior. Compare another backend only to resolve a concrete limitation or question. |
| D11 | MLIR to LLVM, using ORC/JITLink if adopted | Conditional experiment | If a concrete limitation triggers the experiment, compare selected RSP workloads or representative CPU regions. Do not make it a universal runtime dependency first. |
| D12 | Copy-and-patch compilation | Conditional experiment | Investigate if compilation latency or compiler footprint is a demonstrated problem. |
| D13 | Qt Quick/QML product frontend with shared Rust services and native presentation | Approved direction; integration unqualified | Qualify the first integrated slice before broad UI work. Retain useful SDL/native services and diagnostics; shared Android QML is preferred subject to its own evidence. [Frontend plan](FRONTEND.md) |
| D14 | Thin libretro adapter using the same core | Approved | Include execution, serialization, input/audio, and graphics negotiation early. |
| D15 | Solver-assisted checks for selected transformations | Conditional experiment | Use bounded arithmetic/vector proofs where they resolve a real uncertainty; do not require a proof framework before useful execution or invoke a solver during ordinary play. |
| D16 | CPU rendering alongside GPU rendering | Experiment | Adopt only if reduced readback/state costs outweigh duplicated computation on measured workloads. |
| D17 | Parallel guest execution | Later experiment | Start with deterministic ordering; add overlap only when dependencies and equivalence are established. |
| D18 | Evaluate paraLLEl-RSP against our execution/state contracts | Approved for M2-03: comparator | Retain it as a comparator while accelerating our reference implementation. On a scalar probe program, the [bounded integration spike](DEPENDENCIES.md#bounded-integration-spike) showed that a small local patch can supply an exact retirement budget, a pending delay slot at the stop and pointer-free restore. It also found that upstream resolves a conditional branch in an unconditional jump's delay slot differently by code position. M3-01 reconsiders integration only if measured audio or graphics microcode needs more than the Pinch64 path provides. |
| D19 | Pinch64; public project; GPL-3.0-or-later original code | Approved | Keep exact dependency provenance and third-party terms. Review the files and revisions actually incorporated. Use the identity conventions recorded above. |
| D20 | Structured, reproducible agent investigation tools | Approved staged scope; detailed APIs open | M2-07 owns local session control, observations and reproducible failures; existing M4/M5 owners qualify their integrations. Reuse delivered cases/input tools. Stage richer divergence and reduction by demonstrated usefulness. [Delivery map](AGENT_TESTING.md). |
| D21 | Optional persistent compilation and AOT over the same N64 machine | Approved architecture and staged roadmap | Interpreter, IR, JIT, and cached/precompiled code obey one guest-state, time, memory, and device contract. Start with qualified demand compilation, then evaluate persistent reuse and known-code preparation. Missing compiled coverage returns safely to ordinary execution. Broader static discovery and native exports remain M6 work; a libultra-replacing host runtime requires a separate decision. |
| D22 | Automatic performance and quality control outside the guest machine | Approved architecture and staged roadmap | Preserve canonical state and intended guest timing; prioritize full-speed execution, healthy audio, presentation deadlines, and bounded latency before maximizing permitted quality. Use measured pressure, qualified backend-advertised controls, reversible trials, and slower recovery. No automatic guest clock/timing/accuracy changes or execution-runtime switching. Live resolution requires state/history and transition-cost qualification; otherwise select it at startup. Local hints, session adjustments, and manual preferences remain distinct. |
| D23 | Engineering tradeoffs, default experience, and development targets | Approved policy | Preserve data/safety and one guest-fidelity contract; target sustained native-resolution 1× play, stable audio/delivery and low added latency before optional quality. Choose measured, maintainable implementations and bounded resource costs. Applicable local/cloud execution evidence supports routine work without owner-PC access; the PC remains the hardware-specific product/performance reference and other-device claims stay separately scoped. Apply the [accepted defaults](ARCHITECTURE.md#engineering-tradeoffs), [host evidence boundaries](TESTING.md#current-host-verification-scope), and [decision authority](DEVELOPMENT.md#resolving-tradeoffs). |
| D24 | First-class multiplayer on one deterministic machine | Approved for staged delivery | Qualify local play on the existing release path. Use frontend-owned libretro input synchronization as the early online route when qualified. Stage standalone rollback, connectivity and recovery in M6. Keep original console networking under hardware expansion. [Multiplayer contract](MULTIPLAYER.md) |
| D25 | Documented N64 peripherals through the shared machine | Approved objective and staged roadmap | Qualify guest behavior at its bus and observation boundary. Default to evidence-based hardware selection through one shared resolver within the declared beta scope. Keep host capabilities and external effects separate. |
| D26 | Player-owned progress, effective content identity and staged product integration | Approved architecture and roadmap | Keep direct open, one save owner and one deterministic machine. Qualify host trust boundaries and integrations in the existing stages. [Product roadmap](PRODUCT_ROADMAP.md) |
| D27 | Evidence-based automatic player decisions | Approved product principle and staged roadmap | Keep normal play approachable and offline. Derive effective settings from the applicable owner, capability, user intent and qualified evidence. Protect progress through failure and expose meaningful override and recovery. [Automation contract](ARCHITECTURE.md#automatic-player-decisions) |
| D28 | Common enhancements through qualified presentation and opt-in game changes | Approved staged roadmap; implementation unqualified | Reuse existing resolution, pacing, input and progress owners. M6-20 owns visual enhancements; M6-25 owns scoped game changes and cheats, using M6-19 when content is patched. Preserve native defaults, frontend ownership and beta gates. [Scope and acceptance](ENHANCEMENTS.md) |

The project does not commit to shipping Cranelift, LLVM, a custom optimizing emitter, and copy-and-patch simultaneously. A small direct-emission kernel can be a useful comparison without becoming a permanent full backend.

Peripheral support follows [D25's shared-machine and host contract](ARCHITECTURE.md#peripheral-state-and-host-boundaries).
The existing beta hardware remains with M2–M5. Later modes and interfaces
advance under their own evidence, with research and scoped support claims
recorded in the [hardware inventory](PERIPHERALS.md).

Apply D27 through the existing stages and [automatic behavior qualification](TESTING.md#automatic-behavior-qualification).
The [Joey64 evidence inventory](JOEY64_RESEARCH.md) tracks the comparative
findings and their disposition. Current issues keep their package identities.

### Modern baseline

Use current stable toolchains, pinned versions, and current SDKs. Keep the SDK/tooling version separate from runtime GPU requirements. Establish the PC Vulkan feature/limit profile from actual paraLLEl-RDP and frontend integration, leaving other host profiles provisional until exercised. Do not impose a newer API floor solely because a newer SDK exists or require an Android GPU run to finish the PC profile.

Optional CPU instruction sets and GPU extensions are selected by capability and measured benefit. An AVX-512 or subgroup-specific optimization must retain a valid path for other supported hosts. Initial scope does not include 32-bit host JITs or legacy graphics backends.

## 4. Architecture and repository boundaries

Start with a small workspace. These are ownership boundaries, not a requirement to create a separate crate for every row.

| Component | Owns | Must not own |
| --- | --- | --- |
| Machine core | Canonical state, guest time, bus/device coordination, cartridge state, execution orchestration | Windows, swapchains, frontend sleeps, compiler-internal objects |
| CPU execution | Decode, reference semantics, CPU IR lowering, optimized interpretation, selected native lowering | Independent physical-memory copies or frontend configuration |
| RSP execution | Scalar/vector semantics, accumulator/flag state, execution, shared-device interactions | Per-game graphics/audio replacements as the required execution path |
| RDP/VI | Integration of paraLLEl-RDP, guest rendering/scanout state, required state materialization, existing command/test facilities and focused extensions | Authority over guest time based on host GPU completion |
| Host runtime | Work queues, compilation jobs, resource lifetime, platform-independent output delivery, and the shared adaptive-quality policy with acknowledged host-setting changes | A second guest scheduler, alternate compatibility model, or wall-clock authority over guest behavior |
| Desktop adapter | File access, controller mapping, audio device, window/presentation, user settings | Guest CPU/RSP behavior |
| Android adapter | Storage access, lifecycle, input/audio, surfaces, native-library integration | A forked machine implementation |
| Libretro adapter | C ABI, callbacks, capability negotiation, frontend synchronization and serialization | Standalone windows, pacing loops, or independent swapchain assumptions |
| Developer tools | Test runner, trace comparison, fixture reduction, benchmark capture, reproducible diagnostics | Hidden changes to machine behavior while inspecting it |

Recommended initial repository content:

- Core modules for state, time, bus, CPU, RSP, devices, cartridges, snapshots, and observation.
- A headless executable and a small set of redistributable diagnostics first.
- A paraLLEl-RDP integration boundary with its pinned upstream source and existing shader-build pipeline when graphics integration begins.
- Minimal desktop, Android, and libretro adapters as their integration milestones require them.
- Redistributable diagnostic programs and small fixtures.
- Short architecture decisions, evidence notes, and benchmark records.

Split additional crates when dependency or deployment boundaries justify it. Avoid a universal plugin framework or multi-console abstraction before the N64 requirements establish a need.

Use the [limits and change-boundary policy](ARCHITECTURE.md#limits-and-change-boundaries)
across these owners. A temporary host capacity must not determine guest widths,
durable identifiers, file encodings or unrelated frontend contracts. Honor external
ABI constraints in their adapters and define format compatibility at first actual
persistence/consumption; private internal structures remain refactorable.

### 4.1 Proposed architecture for agent development

The additional design recommendations in this subsection support the approved architecture; their detailed APIs and tools are not yet implemented or individually finalized. Optimize time to reproduce, localize, explain, and validate a failure. Agent agreement, lines of generated code, and the number of passing commands do not measure hardware correctness.

- Keep reference CPU/RSP diagnostic builds independent of Cranelift, Vulkan, desktop, and UI dependencies. A full-machine test that needs RDP results must use a valid renderer; a dummy renderer cannot qualify it. No `no_std` requirement or universal cycle-by-cycle model is introduced merely to aid agents.
- Use distinct types at error-prone boundaries: virtual/physical addresses, guest ticks/host durations, access widths, interrupt sources, transfer progress, and resource generations. Prefer explicit enums to contradictory collections of booleans. Avoid a generic type framework around every scalar.
- Use concrete modules and narrow borrow views for CPU, bus, scheduler, and devices. The whole machine should not become a shared interior-mutable object merely to make borrow errors disappear. Add traits where an actual substitution boundary needs them.
- Expose bounded advancement, time-stamped external input, side-effect-free inspection, and checkpoint/restore through one core interface. Checkpoint creation may synchronize required host work and must describe the guest boundary it represents.
- Keep semantic state and acceleration/resource state distinct. Canonical guest state may include explicitly owned state inside a reused C++ component; it need not all be physically stored in Rust. Capture and restore its complete required meaning.
- Retain inspectable mappings from guest PC/instruction through semantic IR and Cranelift IR to relevant host blocks, including exits and helper calls. Make intermediate dumps available on demand rather than filling every ordinary log.
- Keep traces off by default. Use selected observation classes, bounded buffers, explicit truncation markers, and a configurable output budget. Serialize selected excerpts for agents; avoid JSON allocation or global logging locks in instruction hot paths.

An illustrative interface offers `advance(RunLimit)`, `enqueue_input(TimedInput)`, `inspect(InspectRequest)`, `checkpoint()`, and `restore(Checkpoint)`. These names are explanatory, not a stable public ABI. Guest exceptions remain guest behavior; unsupported implementation paths produce explicit diagnostic outcomes instead of silently returning success.

### 4.2 Proposed investigation loop and replay artifacts

Start with a headless case runner and structured results. A case identifies content/configuration, a known initial state, expected observations with provenance, and explicit completion conditions. Failures identify the first observed difference, guest PC/time where applicable, expected and actual values, backend selection, executed-backend coverage, and a reproducible command.

Record external inputs at defined guest times and replay deterministic internal behavior from state. A replay artifact and a detailed execution trace serve different purposes. Input-only replay must identify the compatible initial state, content, and machine assumptions; it does not make incompatible builds interchangeable.

Add checkpoint interval comparison and first-divergence search after meaningful comparison cases exist. Compare canonical guest observations at compatible boundaries rather than compiler internals. On a differing interval, rerun with richer tracing. Add reducers only after repeated debugging work warrants them; reduction must preserve the failure predicate, branch targets, timing preconditions, resource history, and necessary initialization.

For graphics, first use paraLLEl-RDP's existing tests/capture facilities where suitable. Extend capture/replay to retain the RDP commands, memory inputs and updates, auxiliary/TMEM state, VI state, and history needed for the selected workload. A frame's commands alone may not reproduce feedback-dependent behavior. Captures may contain game-derived data and remain local unless the user deliberately exports them; public fixtures need separate redistribution provenance.

Use stable text/JSON diagnostic output and normal CLI commands. No schema DSL, agent-only emulator framework, custom agent orchestrator, MCP server, or dozens of empty crates are prerequisites. Existing emulators, including Gopher64 and RustyN64, already demonstrate relevant Rust or explicit-state/tooling approaches; this plan makes no novelty claim or proven claim of faster AI development.

### 4.3 Agent-control delivery and qualification

The [D20 delivery map](AGENT_TESTING.md#baseline-and-ownership) makes shared
session control, observable completion, isolated scenarios and bounded failure
reports explicit work. M2-07 provides the reusable mechanism. M4-02/03/04/05/06/09
qualify input, durable progress, actual host output, Android, libretro and UI
interaction through their production paths. M3 and M5 reuse their existing
backend/performance and regression evidence. M5-05 verifies packaged handoff.

Use the [agent qualification protocol](TESTING.md#agent-control-and-reproduction-qualification).
Separate direct guest scripts, SDL virtual devices, OS-visible input, actual UI
actions and physical hardware evidence. Basic control and cold-start reproductions
do not depend on optional M6 movie, debugger or launcher products. APIs illustrated
above remain explanatory; this scope selects no new transport or toolkit.

## 5. Contracts that every implementation must preserve

### 5.1 Canonical guest state

Include all modeled state that can change later guest observations:

- CPU architectural registers, control state, floating-point status, translation and cache state, and relevant control-flow progress.
- RSP scalar/vector state, accumulator/flags, local memories, DMA/status interactions, and execution progress.
- Physical memory, device registers, pending transfers, interrupts, and required auxiliary graphics state.
- RDP command progress, TMEM and relevant rendering state.
- VI field/output progression and AI audio-production state.
- Cartridge/save/accessory state and pending protocol operations.
- Guest timestamps and serializable event identities/payloads.

Do not serialize host pointers, JIT entry addresses, Vulkan handles, native thread stacks, or compiler IR objects as authoritative machine state.

State coverage grows with implemented hardware. Early snapshot tests establish correctness for the implemented subset; they do not establish complete-console rollback.

### 5.2 Time and interruption

Use exact integer/rational clock conversions and documented event-order conventions. Model guest timer wrapping separately from host bookkeeping.

Distinguish:

1. An operation being requested.
2. Its modeled resource access.
3. Its guest-visible effects becoming available.
4. Its emulated completion or interrupt.
5. The host computation finishing.

These are not necessarily the same moment.

An operation that can stall or be interrupted keeps enough explicit progress to resume without repeating externally visible effects. Use typed operation IDs and progress records rather than unsaved closures.

Implement detailed timing where N64 evidence requires it. Preserve interfaces for additional detail without requiring a universal cycle-by-cycle simulator before the first integrated build. Cross-system examples motivate resumability; they do not supply N64 timing constants or arbitration rules.

### 5.3 Memory and instruction visibility

Represent guest virtual addresses, physical addresses, register accesses, and host pointers distinctly.

Specify how CPU cached and uncached accesses, instruction fetches, DMA, RSP access, and graphics operations observe memory. Introduce direct host-memory fast paths only when they implement that contract.

Compiled-block identity and guards must reflect guest-visible instruction contents and relevant execution context. A physical RAM write is not a universal instruction-cache invalidation rule.

### 5.4 Deferred graphics work

Queued GPU work must consume the memory contents valid at its modeled guest access time. If CPU/DMA activity overwrites those contents before the host GPU executes, preserve the required version or enforce the correct dependency.

Host GPU completion cannot schedule a guest interrupt or make a future guest write visible early. If a required host result is late, the emulator may wait in host time while preserving the modeled guest order.

State restoration and resource rebuilding establish a new resource generation. Stop new submissions and quiesce or safely detach earlier work before restored resources can be targeted. Old callbacks must be rejected, and old GPU writes must be unable to reach restored memory. Callback generation checks alone are insufficient when old jobs can still write shared or mapped memory.

Start with conservative ownership/range tracking. Refine it when measurements identify false dependencies. Dirty-page flags alone do not preserve historical input contents.

### 5.5 Inspection and observations

Debugger and compiler inspection must be side-effect-free. A diagnostic peek is not a guest bus read.

Record selected observations with guest time, event kind, address/resource, and relevant payload. Compare these at documented boundaries as well as comparing registers and memory.

Before inspection or comparison of a stopped execution boundary, materialize relevant guest state held in JIT register caches and synchronize or explicitly represent pending renderer work. This may change reconstructible host bookkeeping but must not advance or perturb guest behavior. A hash of whichever fields happen to be in a serialized Rust struct is not sufficient evidence of canonical-state equality.

### 5.6 Execution engines

Every permitted exit must reconstruct the guest state needed by the scheduler, exception handling, snapshots, and another execution engine.

Optimizations preserve values, flags, accumulator state, memory effects, exceptions, and required observation ordering. Timing-sensitive boundaries cannot disappear merely because final register values agree.

Interpreter, optimized IR, demand-compiled code, and any cached or precompiled code advance the same canonical machine. Compiled coverage is optional. An unknown target, missing artifact, failed validity guard, or unsupported optimized operation returns at a valid guest boundary before an invalid effect occurs. Continue through an available correct backend; rebuilding and restarting the game is not the ordinary coverage fallback. Fallback cannot repair a compiler bug or incorrect side effect after it has occurred.

Bound native execution by the next required observable event and preserve ordered device accesses and precise exception/control-flow state. Checking time only after an arbitrarily long block is insufficient. Use shorter execution or reference handling where required. Guest registers may remain in host temporaries internally if every permitted exit reconstructs the full required state, including unfinished device work and guest time.

Compiled artifacts are disposable acceleration data. Portable machine state and ordinary play cannot depend on their presence, host pointers, or native call stacks. Rejecting or deleting a compiled cache must leave compatible snapshots usable through the ordinary execution path. A native-port runtime that replaces guest services with host threads or call stacks is outside this interchangeability contract until separately designed and qualified.

The reference stays simple. Optimized IR and native lowering carry most performance work. Shared decoding or helpers can be useful, but shared implementations do not count as independent evidence of hardware correctness.

### 5.7 Frontend ownership

The core advances guest execution and produces timestamped output. Host adapters provide input and perform presentation/audio-device management according to their own contracts.

Execution boundaries follow emulated output behavior, including field progression and region differences. Do not assume a universal fixed 60 Hz loop.

D22 measures host cost and output health without feeding wall-clock timing into canonical guest state or device ordering. The host/session policy may request only qualified host-quality changes; the adapter and renderer own safe application and report what actually took effect. Frontend pacing and audio synchronization remain separate from quality control.

### 5.8 Configuration and exceptions

Apply the [automatic hardware configuration contract](ARCHITECTURE.md#automatic-hardware-configuration)
through the shared cartridge session. M2 supplies the machine configuration
and its modeled behavior. M4-01 resolves hardware from exact identity,
validated claims, media, capabilities and user choices. Later hardware and host
support use the same contract.

Separate:

- Cartridge hardware facts and accessory selections.
- Host capability decisions.
- Verified equivalent optimizations.
- Temporary compatibility exceptions.
- Optional appearance/gameplay enhancements.
- User quality intent and bounds, temporary automatic session adjustments, and disposable locally learned startup hints.

A temporary exception records the exact trigger, reason, evidence, regression case, and removal condition. It must not become an unexplained branch in a hot path. Unknown images retain a generic execution path and are not rejected solely for lacking a database entry.

The [effective settings contract](ARCHITECTURE.md#authority-and-effective-settings)
assigns decisions by owner and purpose. A compatibility exception needs
exact applicability, provenance, reason, evidence, affected mode and build,
a focused regression, a reconsideration condition, and whether it changes
guest observations. Prefer correcting shared behavior. A behavioral exception
requires explicit scope and consent to enter the effective configuration and
replay/session agreement. The default fidelity contract remains common across
known, unknown and modified images.

## 6. Subsystem implementation specifications

### CPU and native execution

Implement reference instruction families in reviewable increments: integer/control flow; loads/stores and address exceptions; control registers, interrupts, and translation; floating point; guest cache behavior.

Represent exact floating-point operations in terms of guest bit patterns and status. Initially use tested helpers where ordinary compiler operations do not express the required semantics. Optimize common cases only when equivalence is established.

Introduce a small executable IR after its reference semantics and observation boundaries exist. Begin with pure-operation constant propagation, dead-result removal, known-bit simplification, and safe local sequence reductions.

For native compilation, measure state spills, helper calls, guards, block dispatch, and timing work. An arithmetic-only benchmark is not a sufficient selection criterion.

After basic native execution is correct, add block chaining, guarded memory access, bounded background compilation, safe code publication, invalidation, retirement, and host executable-memory/instruction-cache management.

Compilation workers receive immutable inputs. Revalidate assumptions before publishing generated code. Restoring a state or changing code visibility must not leave stale links executable.

### Persistent compiled code and optional precompilation

Reuse the selected guest-to-semantic-IR and Cranelift lowering path for demand compilation and preparation before execution. Keep instruction meaning and guest observation requirements explicit above the host compiler. Define only the private versioned execution boundary actually needed; a stable public module ABI, external compiler installation, or plugin ecosystem is not a prerequisite.

Distinguish three capabilities:

| Capability | Input and purpose | Roadmap |
| --- | --- | --- |
| Persistent compiled-code cache | Reuse compatible translations of previously observed and qualified blocks across launches. | M3-08 / E12, after M3-03 |
| Preparation of known code | Compile previously observed or reliably identified blocks before they are needed, without requiring complete static discovery. | M3-09 / E14, after safe lifetime and the persistent-reuse evaluation |
| Broader static recompilation | Investigate additional code discovery or larger translated regions without first observing every path execute. | M6-01 / E15, after a dependable core and relevant earlier findings |

ROM identity namespaces artifacts; it does not establish execution validity. Validate actual instruction contents visible to the guest, addresses/mappings, relevant CPU mode, code-changing patches, target architecture/features, compiler inputs/version, and Pinch64's execution contract. Cover overlays, CPU/DMA writes, guest cache operations, mapping changes, and direct compiled links according to the guest visibility model. A RAM write must neither leave stale code executable when visibility changes nor prematurely replace instructions the guest still sees through its cache.

Evaluate existing Cranelift object/JIT facilities and its experimental incremental-cache primitives before adding custom compiler-artifact serialization. They do not supply Pinch64's guest validity, relocation/loading, publication, lifetime, or restore rules. Publish complete validated artifacts, retain code while any execution can reference it, and safely reject incompatible or incomplete cache data. Keep generated host code independent of serialized guest snapshots.

Known-code preparation remains optional and uses explicit, adjustable resource budgets. Ordinary execution handles new or unprepared targets within the running session. Use idle resources when useful, preserve foreground responsiveness, and measure the preparation cost as part of time to first usable output. Users should not need a compiler toolchain installation or a CPU-backend choice to play. Existing frontend lifecycle/resource contracts apply; portable guest state does not make host code portable between desktop and ARM64.

These CPU capabilities retain the existing RSP semantics and paraLLEl-RDP renderer. Any future RSP code reuse must preserve its separate state, scheduling, DMA/status, and instruction-visibility contracts. Native graphics/audio task replacements and game-specific enhancement hooks are not introduced by this roadmap item. Higher refresh rates, wider aspect ratios, or a libultra-replacing runtime remain separate decisions.

### RSP

Execute arbitrary scalar/vector microcode through the machine's actual interfaces. Preserve full relevant accumulator, flag, local-memory, DMA, and status behavior.

Keep a reference execution path. D18 retains paraLLEl-RSP as an external comparator after the [bounded integration spike](DEPENDENCIES.md#bounded-integration-spike). Measure the reference path on actual audio and graphics microcode before proposing acceleration. Revisit reuse only if a measured need justifies qualifying execution exits, scheduling, DMA/status, state, instruction-memory invalidation and debugging.

Optimize proven instruction sequences and lane operations through SIMD/native lowering. Retain exact fallback execution when an optimization's guards fail.

CPU and RSP may share IR infrastructure, test tooling, and code-management mechanisms while retaining distinct semantic operations. RSP-specific compiler experiments can proceed without replacing the CPU backend.

### Memory, devices, and boot

Implement cartridge image validation, supported byte-order normalization, stable content/revision identity, and explicit reset behavior.

Define the boot/PIF/CIC strategy before claiming retail boot compatibility. The recommended default product experience launches supported cartridge images without asking the user to obtain an additional system-firmware file. Validate the implemented PIF/CIC behavior and supported variants as part of M2-02; a separately supplied firmware path may remain useful for research and comparison. Document whether each path executes supplied firmware or implements behavior directly. Test-only entry-point loading is allowed in the diagnostic harness and must remain distinguishable from ordinary boot.

Develop required device register behavior, DMA, interrupts, memory interfaces, controller protocols, and cartridge save hardware around measured or documented N64 behavior.

Use detailed continuation state where partial transfers or stalls matter. Add pipeline/cache/resource detail from evidence rather than copying another system's model.

### Graphics and VI

Integrate paraLLEl-RDP as the initial production renderer, preserving its existing shader pipeline and using its test/comparison infrastructure where suitable. Establish the source-memory, completion, auxiliary-state, VI, resource-lifetime, and snapshot boundaries before treating the integration as complete. Reuse does not by itself establish all timing or state requirements.

Use existing independent implementations and focused authored fixtures to investigate these behavior groups:

1. Basic fills and copies.
2. Texture transfers, formats, and sampling.
3. Triangle setup and rasterization.
4. Combiner/blender, depth, coverage, and required auxiliary state.
5. Feedback, overlap, and unusual transfer behavior.
6. VI output, fields, filtering, and presentation data.

Compare native guest-visible memory and state in addition to final images. Retain exact fixtures that isolate differences and record the source of each expected result. Add a small independent scalar operation only where it resolves a specific gap; a complete newly written software renderer is not an initial milestone requirement.

The proposed command-capture/replay extensions build on the existing integration, as described in Section 4.2. Validate the reused VI behavior against required scanout/timing cases; do not infer complete beam-racing fidelity or full serialization support from the renderer's existence.

Shader specialization, subgroup kernels, narrower arithmetic, device addresses, alternative queues, and Slang migration are conditional experiments. Preserve a correct supported execution path while optional specialized pipelines compile, and measure compilation/cache resource costs on the PC; mobile measurements follow when that host qualification is pursued. A replacement RDP implementation requires evidence that the existing integration cannot satisfy an important contract or product requirement at reasonable cost.

### Adaptive performance and quality

D22 makes automatic quality the default only within a qualified host/backend envelope. Its ordered objective is to preserve the machine contract, sustain the intended 1x guest speed with healthy audio and dependable presentation within the measured latency budget, and then maximize the quality permitted by the user. An FPS target cannot justify changing guest behavior. If the lowest permitted safe configuration cannot keep up, stop ineffective adjustments and explain the limiting resource. Full speed is a qualification target, not a guarantee on every device or workload.

#### Signals and ownership

Keep four measurements distinct:

| Measurement | Meaning and use |
| --- | --- |
| Guest speed | Emulated time advanced relative to eligible wall time and the intended guest timing; the primary indication that the machine is keeping up. Exclude paused/speculative intervals and identify deliberate non-1x modes. |
| VI cadence | Guest video/field progression under the current region and VI configuration; it is not a universal fixed 60 Hz loop. |
| Game-produced frames | New game rendering/output work, where observable; identify the measurement method and uncertainty. A game may produce fewer new frames than VI events while running at full speed. |
| Presented frames | Images submitted/displayed by the host, including repeats or skipped presentations; useful for pacing but not proof of full-speed execution or additional game updates. |

Derive workload and deadline budgets from actual guest/output behavior and the host presentation mode. A higher-refresh display or an enhanced-frame-rate target does not alter the guest clock; generalized frame-rate conversion remains M6 work.

Use a small pure Rust policy over explicit measurements, mode/context, capabilities, and prior decisions, outside canonical machine state. The host runtime samples CPU/RSP execution, submission/driver work, GPU work and waits, deadline misses, queue depth, audio occupancy/underruns, and available power/thermal signals. CPU and GPU work may overlap; do not sum their durations blindly or treat VSync sleep as compute pressure. Delayed GPU timestamp reads must not add synchronous waits to the frame path. Missing, stale, disjoint, or unsupported metrics reduce confidence and restrict eligible decisions; they do not establish a GPU bottleneck.

The policy requests a change; the owning adapter validates current capability and user bounds, applies it at a supported boundary, and acknowledges the effective value and application epoch/resource generation. Measure after the acknowledgement and settling interval, with at most one trial in flight. Reject obsolete pending requests before application as well as stale acknowledgements after restore, context recreation, or a newer user decision. The policy cannot mutate renderer internals or assume that requesting a value applied it. Resource generation checks supplement safe lifetime/retirement and cannot prevent an already submitted GPU write by themselves.

#### Qualified controls

Start with the smallest useful set already supported by the integration. The capability description names allowed values, current/effective value, application boundary, context restrictions, relevant cost/measurement signals, and safe rollback or startup-only status. A control becomes eligible only after its behavior and transition cost are qualified on the declared backend/host class.

| Control | Initial treatment |
| --- | --- |
| Optional host postprocessing | Adjust only effects owned by Pinch64 and included in the user's quality budget. Preserve native RDP/VI behavior. A frontend-owned shader chain is outside core control. |
| Existing paraLLEl-RDP internal scales | Qualify a small backend-advertised set; do not assume arbitrary or fractional scales. Live changes require the transition contract below. Otherwise choose a qualified scale at launch and keep it fixed during play. |
| Optional enhancement AA/filtering | Include only already implemented enhancements with proven guest-state separation and bounded application cost; native coverage, depth, filtering, and readback are not expendable effects. Broader enhancement work remains M6. |
| Speculative compilation budget | Throttle only optional preparation/specialization that competes with foreground work, retaining a correct ordinary path. Mandatory compilation needed for the next execution/output cannot be starved. This control does not require M3-08/M3-09 or make them dependencies. |
| Backend, CPU/RSP implementation, worker configuration | Select qualified startup configurations; do not switch the machine's execution runtime or compiler in response to a low FPS sample. |

The controller must not change guest clocks, Count Per Op, VI timing, intended speed, accuracy modes, required synchronization/readbacks, or CPU/RSP/RDP commands. It must not skip guest work to improve a counter. Presentation policy cannot discard rendering that the guest can observe through memory. Supersampled readback or another enhancement that changes guest-visible data is ineligible for automatic scaling unless separately designed and qualified under an explicit feature contract; it is outside the initial D22 control set.

#### State-preserving renderer transitions

The native framebuffer/RDRAM domain remains authoritative. A renderer-approved scale transition must preserve native RDRAM, hidden coverage/depth data, TMEM, RDP state, pending memory effects, and guest completion/event semantics. Games may reuse earlier framebuffer contents, so enhanced samples and image history must also be migrated or explicitly reconstructed/invalidated under a qualified visual-continuation policy. Native-state equality alone cannot prove that the displayed continuation remains sound.

Drain or safely retire the affected work at the renderer's supported boundary; preserve source versions and prevent obsolete work from writing into new resources. Keep the presented surface dimensions stable where supported, respecting libretro geometry and hardware-rendering negotiation. Prepare supported resources/pipelines where practical, account for memory pressure, and bound the latency of both change and rollback. A transition that repeatedly allocates, stalls, loses feedback history, or causes disruptive output is not an eligible live control. E16 can conclude that the existing backend supports startup-only scale selection; that does not require replacing paraLLEl-RDP or delaying the fixed-quality baseline.

#### Decision loop and recovery

Begin in observation mode, validate signal attribution, and then enable qualified controls. Reduce optional cost after sustained pressure on the affected resource; restore quality more slowly after sufficient stable headroom. Window sizes, thresholds, cooldowns, and transition budgets are empirical parameters set from measured workloads and host classes, not fixed acceptance constants or promises based on average FPS. Use hysteresis and longer upward backoff to avoid visible oscillation.

For imminent audio starvation, a bounded emergency request may select one already qualified, immediately available reduction. The real-time audio callback must never wait for the policy, renderer, allocation, or GPU. Emergency behavior cannot bypass correctness, user locks, or transition constraints; if no eligible reduction exists, report the limitation.

Apply one reversible step, allow it to settle, and compare relevant before/after windows. Roll back a change that adds cost or fails to help only when workload/context are comparable and rollback is safe. A scene change makes causal attribution inconclusive; do not reject a useful reduction merely because the next scene became more expensive. Keep failed-trial evidence scoped to its workload/context and retry only after meaningful conditions change. With uncertain bottleneck data, permit only a bounded qualified trial with explicit confidence and recovery; otherwise retain the current configuration.

Reset or suspend observation during pause, fast-forward, state loading, lifecycle transitions, and stale-resource periods. Identify shader/CPU compilation and asset loading separately from steady-state pressure. One cold interruption must not permanently train lower quality, while repeated compilation or streaming stalls remain visible and may justify temporary relief. Save/load cancels pending trials, invalidates old application acknowledgements, and restarts measurement after resources settle. Speculative/runahead execution must not pollute samples or emit permanent decisions. Freeze adaptation for deterministic validation, replay, and future netplay until the relevant guest-state and output ownership contract is demonstrated; deterministic visual replay also needs fixed quality or a recorded adjustment sequence.

#### Local learning and user experience

Treat learned settings as disposable startup hints keyed by exact content/revision and patches, relevant machine configuration, device/CPU/GPU, backend/build/driver identity, output configuration, and power mode. Invalidate incompatible hints and remeasure; a prior menu or quiet scene is not a guarantee for a later scene. Keep these hints separate from transient session values and explicit user preferences. Runtime changes must not overwrite a user's saved quality setting or become cartridge compatibility exceptions.

Expose Auto and understandable quality bounds/priorities with a manual option. User intent governs eligible quality choices within hard correctness constraints; report when a selected minimum prevents the target. Show the effective setting and a concise reason, such as reducing resolution during GPU pressure or reaching the device's safe limit. Provide reset-learning and a bounded local adjustment history with context, reason, acknowledged change, and result. Learning and operation remain offline; diagnostic export is deliberate and no remote telemetry or account is required.

#### Host integration and staging

Standalone adapters own their pacing and audio-device loops. Libretro retains frontend ownership of scheduling, presentation, audio buffering/resampling, and external shaders. Reuse the policy with core-owned controls and the frontend's available timing/audio/status callbacks; unsupported metrics restrict or disable the corresponding decisions. Do not add a second frame limiter or infer a compute bottleneck from callback cadence alone. Respect frontend geometry/resource negotiation and speculative-frame modes.

Android adds actual power/thermal and lifecycle evidence when its later product qualification is pursued. Early portability and suitable authorized build/model checks remain useful; no physical Android or additional product-device run is required for the current delivery path. M0 defines only the measurement/ownership seam. M3 identifies PC costs and qualified controls, M4-08 supplies the shared controller after pacing exists, M4-05/M4-06 integrate their respective host contracts, and M5-04 measures the declared release scope. D22 is independent of optional persistent CPU compilation/AOT and introduces no new required renderer or compiler.

### Launch, output and device continuity

M3-04 and M3-05 own capability and transition evidence. M4-08 owns the bounded
startup policy and its context-specific evidence, including known-good and
failed configurations. Use renderer/adapter health to distinguish a failed
initialization from an unreadable image, a cold compilation stall or valid
dark output. Keep a finite attempt sequence and stop with an actionable
outcome if no qualified fallback exists. Preserve the previous recovery route
through a retry. M4-09 owns explaining the effective choice and retry or reset.

M4-04 owns synchronization of guest-timestamped delivery with host clocks.
Account for refresh multiples, mismatches, irregular native cadence and the
active display's timing support. Bound added queueing and re-anchor after
mode or device changes. Qualify redundant host presentation suppression
against both continuity and latency, including interlace, repeated frames
with externally relevant presentation effects, and missing feedback. The
machine and renderer still complete all required commands and visibility.

### Audio

Implement audio production through RSP execution and AI timing. Keep guest PCM generation separate from host resampling, buffering, device changes, and underrun concealment.

Use guest-side output before host processing for deterministic comparisons. Handle PAL/NTSC and rate changes through the machine model, rather than stretching the guest clock to match the audio device.

Audio pacing and frontend behavior must not introduce accumulating drift. Android interruptions and device changes are adapter responsibilities.

Reuse host facilities for format and route negotiation and off-callback
reopen. Separate audio device buffering, app queue occupancy, guest burst
production and resampler drift. Qualify bounded recovery, degraded output
and clock rebasing after device loss, stalls or resume. A failed output
device cannot dictate guest timing. Keep these responsibilities in M4-04
and the affected adapter, sharing health observations with D22.

### Input and peripherals

Implement controller protocol behavior, four ports, usable analog mapping, dead-zone/range policy, hotplug, remapping, Controller Pak, and rumble within the declared initial scope.

Associate input with defined guest observation points. A host input-poll frequency must not silently change guest behavior.

Qualify original-stick center, cardinal and diagonal response, range and
recenter against hardware observations or documented traces. Translate modern
sticks with sensible defaults and adjustable deadzone/range where useful.
Make all four C-buttons usable, preserve distinct player assignments on
disconnect/reconnect, and demonstrate simultaneous local play through the
supported ports. Keyboard and modern gamepads support ordinary desktop play.
Keep ordinary mapping choices in the UI and technical timing choices internal.

Prefer SDL3 and OS mappings for known devices and physical positions. Keep
independent player identity, logical port assignment and persisted media
ownership across reconnect. Resolve ambiguity explicitly. Offer pausing
a solo session on assigned controller loss, with a recovery route usable
from the keyboard or supported touch/remote input. A local pause rule does
not grant unilateral multiplayer control. M4-05 qualifies touch visibility,
input-source switching and docking/remote behavior for its claimed devices.
Use the [hardware inventory](PERIPHERALS.md) to identify protocol-equivalent
controllers, planned modes and evidence gaps. M4 owns ordinary virtual Pak
selection, user-initiated swaps and recoverable media management. M6 owns
additional protocols, banked and combination accessories, and original
hardware access when supported by the selected adapter.

### Persistent data and snapshots

Keep cartridge saves and snapshots distinct. The core emulates save hardware and exposes its contents; each adapter defines exactly one persistence owner for cartridge and Controller Pak data.

Standalone adapters own file persistence, using stable documented formats or explicit import/export conversion, safe replacement, interruption recovery, and clear identity rules. The libretro adapter follows frontend-managed save-memory/file conventions and documents any adapter-managed accessory data. It must not run a competing standalone save writer for the same contents.

Version snapshots with the machine-state schema and behavioral assumptions needed for restoration. Support explicit migration where practical; report incompatible snapshots accurately. A snapshot from an old implementation must not silently restore into a materially different machine.

Preserve guest caches and unfinished operations. Materialize host-computed results needed for the selected guest boundary without completing future guest work merely to simplify saving.

Rebuild host-only resources after restore. Invalidate or revalidate compiled-code assumptions and discard obsolete speculative audio/video output. Quiesce or detach old GPU work and prevent its writes or callbacks from targeting restored state, using the frontend's permitted synchronization mechanisms where applicable.

Test restoring while graphics work is pending, then allowing the old host work to finish. Canonical memory and delivered output must remain unaffected by that obsolete work.

The [peripheral persistence contract](ARCHITECTURE.md#peripheral-state-and-host-boundaries)
applies to each introduced medium. When evaluating rewind or runahead,
verify commit-only external effects and restrict time travel on any
non-rewindable path that cannot provide the required observations.

Apply the [recovery and optional resource contract](ARCHITECTURE.md#recovery-and-optional-resources)
in M4-03 and its adapters. Baseline durable save protection is independent of
the continued-session feature. Gate periodic/background checkpoints, Continue
and optional history/undo on the applicable restore and storage evidence.
Verify failed transitions past media resolution into backend initialization
and state application, with recoverable progress belonging to the right owner.

### Desktop, Android, and libretro

Desktop: open an image, bind controllers, produce sound/video, pause/reset, preserve saves, restore snapshots, and export a useful diagnostic.

D13's December 9 revision selects Qt Quick/QML with shared Rust services and a
narrow native presentation boundary. Start M4-09's integration slice from
runnable M2/M3 behavior or representative renderer/session fixtures, without
waiting for all later service packages. Qualify the Qt/Rust bridge, intended
game view and overlay, input/audio/event ownership, resource recovery, basic
access/automation and a packaged launch before broad desktop UI work. Reuse
existing agent/session operations. See the [frontend sequence](FRONTEND.md#delivery-through-existing-work-packages)
and [qualification](TESTING.md#frontend-integration-qualification).

M4-09 owns the standalone journey across those services. Make common actions
and current status understandable without emulator terminology. Keep advanced
settings out of the normal path. Cover keyboard access, visible focus, readable
text under platform scaling, and status conveyed through text as well as color
where color is used. Exercise the accessibility available in the chosen toolkit
and disclose gaps. Use platform conventions and the
[host boundary](ARCHITECTURE.md#player-workflows-and-host-boundaries) when deciding
how to present controls, recovery choices and diagnostics.

Android: integrate system file access, surface recreation, background/resume, audio focus/device changes, controller/touch input, configuration changes, and recovery after process death. Recovery after process death is a persisted-session workflow, not preservation of an in-memory core.

Prefer shared QML components with platform-appropriate layouts and small native
services after the Android bridge/lifecycle path qualifies. Investigate those
boundaries early; the existing Kotlin diagnostic remains useful during delivery.
Missing Android evidence stays explicit and does not add a PC progression gate.

Prepare Android execution and platform boundaries early with suitable build/model checks on the PC or existing authorized test capacity. The [Android Emulator/AVD route](TESTING.md#optional-android-development-on-the-pc) can add integration coverage when useful and may be deferred without creating a new gate. Native Android/device qualification belongs to the later Android product scope and does not gate current PC delivery, including when an owned phone is available. An emulated or partial surface/lifecycle result does not qualify physical-device behavior or every Android recovery workflow.

Libretro: implement normal lifecycle, input/audio/video callbacks, serialization, controller devices, supported memory exposure, options with sensible defaults, and Vulkan negotiation. Respect frontend queue/synchronization, presentation, and save-persistence ownership. Probe required Vulkan capabilities through a real frontend before freezing the GPU feature profile.

Use an internal instance-owned core even if the external C ABI is callback-oriented. Test multiple machine instances in developer tools to expose accidental globals.

## 7. Milestone roadmap and work packages

Use the Project for live status. Milestone exits require the stated scope and
evidence. For the current phase, the relevant behavior qualified for the PC path
satisfies progression and downstream PC dependencies. Apply the
[host policy](TESTING.md#current-host-verification-scope) to local/cloud evidence
and track unfinished device qualification on its owning issue. Existing IDs are
preserved. The December 8 update adds M4-09 for the standalone workflow, bringing
the baseline to 41 packages before multiplayer and hardware expansion.
D21/D22 mechanism ordering, E16's optional live-transition
evaluation and D23's host scope continue to apply.

### M0 — Contracts, workspace, and measurement

**Outcome:** a buildable headless core with deterministic state and a usable investigation loop.

| ID | Work package | Depends on | Acceptance |
| --- | --- | --- | --- |
| M0-01 | Create the small workspace and host/core dependency boundaries | None | Demonstrate a documented noninteractive headless build from a fresh cloud checkout, without owner-PC access, GUI or native graphics dependencies. Exercise x86-64 and ARM64 compilation using authorized build capacity and identify target inputs. Equivalent hosted evidence needs no duplicate PC run; cross-compilation does not claim native ARM64 execution. Runtime/comparison proof follows M0-03/M0-04 without becoming a forward dependency of this workspace package. |
| M0-02 | Define guest-state, address, time, operation, observation, and execution-exit contracts | M0-01 | Reset state and selected event ordering are reproducible; host objects and compiled artifacts are absent from authoritative serialized state. Define common safe exits, optional compiled coverage, and preservation of unfinished operations for the implemented subset. Define the D22 seam between deterministic guest progression and host-side measurement/quality intent without adding a controller or performance probes. This is contract work; it does not require a compiler or cache implementation. Separate modeled numeric/count constraints from host capacities and dependency representations; define checked conversions and explicit exhaustion for the boundaries actually introduced. |
| M0-03 | Build a minimal reference CPU/memory stepping seed, bounded execution, input recording, state digest, and snapshot harness | M0-02 | A tiny public integer diagnostic actually executes in the cloud workflow, repeats identically and survives restore without owner-PC/private-file/device access; the implemented subset and independent expectations are explicit. |
| M0-04 | Create the minimal evidence/case manifest and structured result/comparison tools | M0-02 | Cases identify origin, required capabilities, expected observations, completion, compared fields and explicit outcomes; incomplete, skipped, unsupported, timed-out or fallback-only coverage cannot count as the requested pass. A deliberately mismatched expectation produces a precise failure; integrate the M0-03 cloud execution case as it becomes available. Define compatibility for consumed case/result formats and demonstrate budget exhaustion without hiding required incomplete work; optional trace truncation remains explicit. |
| M0-05 | Record source/dependency choices, licenses, and reproducible build inputs | M0-01 | Adopted components and public fixtures have explicit origin, redistribution scope, pinned/reproducible inputs and integration boundaries. Setup and required downloads are documented; ordinary diagnostic execution needs no online service, private file or cache-only input. No unexplained duplicate tooling. |

**Exit:** the core can load a small test program into a documented test environment, execute a bounded interval, inspect it without side effects, save/restore, and compare the resulting observations. Complete the [fresh cloud checkout workflow](DEVELOPMENT.md#m0-proof-from-a-fresh-cloud-checkout), including real execution and a deliberately mismatched expectation, using recorded public inputs without owner-PC or graphics/device access. Reuse applicable setup evidence; no provider matrix or repeated cold build per PR is required.

**Does not require:** full boot, complete CPU/RSP semantics, GPU acceleration, a retail game, JIT/AOT implementation, a persistent code cache, an adaptive controller or GPU profiling, or a public binary module ABI.

### M1 — Diagnostic execution and early host boundaries

**Outcome:** a redistributable diagnostic runs through the PC desktop and minimal libretro paths. Early ARM64/Android preparation checks portability without requiring native ARM64 or physical Android qualification.

| ID | Work package | Depends on | Acceptance |
| --- | --- | --- | --- |
| M1-01 | Expand the reference CPU and memory/device subset to support the diagnostic | M0 | Directed tests cover implemented instructions, exceptions, and accesses. |
| M1-02 | Add a minimal framebuffer/VI output path, input path, and audio path | M1-01 | The diagnostic changes visible output in response to input and emits expected audio. |
| M1-03 | Add minimal desktop and libretro adapters around the same core | M1-02 | Load, run, reset, input, output, and implemented-subset snapshot operations work through both adapters. |
| M1-04 | Prepare ARM64 diagnostic and minimal Android integration; retain later native qualification | M1-02 | Exercise suitable PC-based cross-build and loading/storage/surface/lifecycle model checks, reporting the actual environment/coverage. [Android Studio/AVD execution](TESTING.md#optional-android-development-on-the-pc) is an optional extension and may be deferred. Neither AVD setup/success nor native ARM64/physical Android runs are prerequisites for M1 exit or PC replay; missing coverage remains explicit. No complete Android product is required. |
| M1-05 | Record and replay a deterministic input sequence through covered adapters | M1-03; M1-04 only for its later host comparisons | Canonical observations match across the PC desktop/libretro paths for the covered case; restore reproduces continuation. Other-host comparisons remain pending without blocking PC acceptance. Report each adapter's covered observations and missing capabilities. |

Use a small authored diagnostic or a suitable redistributable program built with the current N64 homebrew toolchain. Keep any direct-to-test boot path explicitly marked.

D21 adds no compiler or cache requirement to M1. Thin adapters use the same core, and reference execution must not depend on precompiled artifacts. Demonstrate that reference contract on a capable authorized local/cloud runner; equivalent evidence needs no owner-PC rerun. Scope desktop/libretro input, output, audio, and replay evidence to the actual configuration exercised, and keep additional product-device qualification separate.

**Exit:** visible output, input, audio, reset, and subset restoration/replay work through the PC desktop/libretro paths. Record portable preparation and remaining M1-04 host evidence; optional AVD execution, native ARM64, and physical Android runs do not block progression. Real-time speed, complete Android recovery, a polished UI, and broad compatibility are later work.

### M2 — Coherent machine and reproducible gameplay

**Outcome:** representative programs exercise normal hardware interfaces and selected gameplay scenarios execute through the reference architecture. This milestone does not require real-time speed.

| ID | Work package | Depends on | Acceptance |
| --- | --- | --- | --- |
| M2-01 | Complete instruction-family coverage, translation, floating point, and cache semantics required by selected workloads | M1-01 | Directed and generated tests compare values, exception state, and relevant effects. |
| M2-02 | Implement normal reset/boot, required PIF/CIC behavior, cartridge configuration, and save hardware | M1-01 | Supported boot variants reach executable programs. Qualify supported SI/PIF preparation and reset rules, absent ports, inserted/absent accessories, cartridge save hardware and base/expansion memory. Use [#343](https://github.com/boburning/pinch64/issues/343) as scoped probe evidence. Persistent data survives restart. Supply validated boot configuration and board behavior for the M4-01 resolver. |
| M2-03 | Implement RSP reference execution, DMA/status behavior, and command delivery; evaluate paraLLEl-RSP integration fit | M1-01 | Arbitrary covered microcode runs without task-name or game-specific substitutes; a reuse decision identifies execution, state, scheduling, and debugging fit or concrete gaps. |
| M2-04 | Expand device timing and resumable transfers at observed N64 boundaries | Relevant M2-01/M2-03 semantics | Selected DMA/cache/interrupt interactions and interrupted operations resume correctly. Distinguish retired work from elapsed guest time, name the provisional clock and qualify timing claims against independent expectations for the selected workloads. Preserve event deadlines and unfinished operations across timing refinements; [timing qualification](TESTING.md#timing-model-qualification) does not require complete cycle simulation before a bounded native-backend experiment. |
| M2-05 | Integrate paraLLEl-RDP and VI output with existing comparison facilities | M1-02 | Command fixtures compare relevant memory, auxiliary state, and output; integration/state gaps are explicit. No complete new software RDP is required. |
| M2-06 | Integrate real audio, controller accessories, persistence, and complete modeled-state snapshots | M2-02 through M2-05 | A recorded gameplay scenario can execute, save, stop, restart, and restore deterministically for covered behavior, even below real-time speed. Preserve unfinished modeled operations and independent port, accessory and media state for the declared scope. Compare guest input and ordering around pending SI and Pak operations for later checkpoint consumers. Snapshots exclude host compiled artifacts. Cross-backend continuation is qualified when M3 supplies those backends. |
| [M2-07](https://github.com/boburning/pinch64/issues/454) | Deliver agent session control, observations and reproducible failures | Accepted M0/M1 contracts and runnable M2 host/session slices | Two isolated agents control the same public diagnostic and reproduce an intentional failure from documented inputs. Use production session operations, explicit readiness/completion and capabilities, coherent progress/freshness, cancellation/watchdog cleanup and bounded reports. Cold boot plus input is valid before qualified renderer restore. [Detailed acceptance](AGENT_TESTING.md). |

**Exit:** a coherent machine with reference CPU/RSP execution and the integrated renderer runs selected real workloads and targeted hardware tests with documented limitations. Use source evidence to investigate mismatches instead of immediately adding title-specific patches.

Use Super Mario 64 as the first retail gameplay target because its matching decompilation can assist investigation. The emulator still executes the user's cartridge image through normal boot and machine behavior; a decompilation or separately compiled port is not an execution dependency. Then choose a harder slice that crosses CPU/cache, DMA/RSP, rendering, and restoration boundaries to test whether the development process can explain real discrepancies.

Record normal boot, title/menu and interactive gameplay as distinct observations.
The selected gameplay cases reach declared objectives with input and a valid
renderer. Exercise the persistence and restore boundaries required by M2-06. Record guest video/audio and the first useful divergence
when it fails. Use the [compatibility evidence levels](TESTING.md#compatibility-evidence-levels).

Use [local symbols and source-assisted traces](TESTING.md#decompilation-assisted-diagnostics)
when they shorten a hardware investigation. Pair game evidence with independent
probes and an ordinary unknown-content path. Keep diagnostic work available while
native execution and persistent reuse are being evaluated.

M2 is not a demand to finish every obscure timing case before acceleration starts. M3 begins per subsystem once a meaningful reference and comparison fixture exist.
M2-07 also advances by available session slices and is not a prerequisite for
independent M2/M3 implementation. Existing M4/M5 owners qualify the delivered
control and evidence mechanisms when their corresponding features ship.

### M3 — Select and integrate accelerated execution and rendering

**Outcome:** a measured native execution path and qualified paraLLEl-RDP integration, preserving the established machine contract.

| ID | Work package | Depends on | Acceptance |
| --- | --- | --- | --- |
| M3-01 | Implement executable CPU IR and optimized interpretation; accelerate RSP through the selected sound integration | Relevant M2 semantics and RSP reuse decision | Reference/accelerated agreement includes effects, exceptions, and defined observation boundaries. Shared semantic behavior is distinguished from independent hardware evidence. |
| M3-02 | Integrate and qualify Cranelift as the initial demand-compiled native CPU backend | M3-01 | Native code actually executes the declared semantic/exit corpus on the PC backend. Compare guest effects, event ordering, and precise exceptions against reference execution and independently specified cases; record actual backend coverage, fallback reasons, performance, cold latency, memory, and deployment cost. AArch64 build/emulated checks and later native qualification remain distinct; unavailable non-PC evidence does not block the qualified PC path. |
| M3-03 | Complete the selected native-code lifecycle, guarded fast paths, and safe engine transitions | M3-02 for the relevant host backend | Exercise publication, invalidation, retirement, restore, helper ABI, and reconstruction on the PC native backend. Overlay/code-visibility changes, unknown targets, timer/exception exits, and cross-backend restore preserve observations without stale execution, duplicate effects, or a coverage-induced restart. AArch64 native qualification stays separate; PC acceptance satisfies downstream PC dependencies. Capacity pressure and eviction preserve live-code lifetime and required effects; use a safe fallback/defer/failure path instead of silent loss or unbounded growth. |
| M3-04 | Qualify paraLLEl-RDP's existing Vulkan/shader pipeline on PC desktop/libretro; prepare other hosts | M2-05 and relevant fixtures | Covered PC results match the declared independent reference/comparison policy, with actual frontend capability negotiation. Record other-host integration work and unverified native behavior separately. For D22/E16, describe only implemented quality controls, supported values, measurement availability, and live versus startup-only restrictions. Missing Android evidence or live-scale support does not block the qualified PC baseline. |
| M3-05 | Integrate GPU work with conservative source-version, completion, and resource-generation dependencies | M3-04, M2 memory/timing | CPU/DMA/GPU overlap preserves source versions and visibility; old GPU work cannot overwrite restored state. Any D22 live control must preserve native/hidden/TMEM state, pending effects, and enhanced feedback/history, with an acknowledged application boundary and bounded change/rollback cost. Unqualified changes remain startup-only; E16 findings do not require a replacement renderer. Demonstrate renderer-backed continuation including TMEM, feedback/readback, imported/mirrored memory and generation-safe restore before claiming that path for netplay. |
| M3-06 | Complete PC Vulkan libretro integration and prepare Android resource rebuilding | M3-05 for the relevant host path | One renderer operates through the PC desktop/libretro paths; covered restore/recreation cases retire or detach obsolete host work. Android preparation uses suitable PC-based checks; AVD execution is optional, with native resource-recreation evidence pending separately. PC acceptance requires neither an AVD renderer pass nor phone testing; full Android product qualification remains M4-05. |
| M3-07 | Measure and remove dispatch, compilation, upload/readback, and synchronization costs; expose D22 host measurements | Baseline profiling: runnable M2/host/renderer slices. Final native/integrated claims: relevant PC-qualified M3-03/M3-06 behavior. | A reproducible end-to-end PC benefit appears without observation mismatches or disproportionate memory/cold-start regressions. Distinguish guest speed, VI, game-produced frames where observable, presented frames, CPU/RSP/GPU work, waits, and cold/recurrent compilation. Apply D23's native-resolution baseline, including first-use and bounded-resource costs when affected. Measurements identify overlap, mode, validity, and missing capabilities without adding frame-path waits; paced/sustained PC qualification follows M4/M5. |
| M3-08 | Evaluate and qualify persistent reuse of compiled CPU blocks | M3-03, E12 | Reuse actually executed blocks across process launches; reject incompatible/incomplete artifacts and changed guest-visible code. Validate mapping/visibility, compiler/target/contract identity, loading/publication/retirement, and restore with caches absent. Compare cold/warm compilation, frame-time, memory, and disk costs against the qualified demand-JIT baseline. Optional late-M3 work: record adopt, narrow, defer, or reject without blocking M3 or beta. Changing cache capacity or artifact version preserves ordinary saves and compatible snapshots; bound storage and safely evict or rebuild disposable artifacts. |
| M3-09 | Evaluate optional preparation of known CPU code before execution | M3-03 qualified lifetime, M3-08 disposition; E14 | Compare bounded preparation from local observations with ordinary demand execution and any qualified reuse. Test exact-revision metadata only for a gap in local coverage, against the same preparation budget. Preserve ordinary execution for unknown, modified and rejected inputs. Include first-use cost, unused work, compile-related frame-time tails and foreground pressure. Record a disposition without gating M3 or beta. |

**Exit:** establish the smallest useful backend combination while retaining the existing production shader pipeline. Supported benchmark workloads demonstrate meaningful performance gains over the reference/IR baseline with actual native/backend execution coverage. Record the runtime GPU capability profile and remaining integration limitations, including D22 eligible controls and E16 live-transition findings. An observation-only policy prototype or startup-only quality selection is sufficient at M3; automatic live control waits for M4 pacing and qualification.

M3-08 and M3-09 are explicitly optional follow-on evaluations after the first native backend and code lifecycle are qualified. They may proceed during late M3 or be deferred beyond the initial release. Neither becomes an implicit dependency of M3-07, M4, M5, or beta acceptance. The required fallback, timing, and snapshot contracts apply to the ordinary JIT regardless of whether either optional capability ships.

If Cranelift exposes a material limitation, preserve the machine and IR contracts while testing a bounded alternative. If paraLLEl-RDP exposes a material integration limitation, identify whether a focused adaptation can resolve it before proposing a replacement. Alternative compilers, a new renderer, and shader-language migration are not automatic M3 requirements. Remove unsuccessful experiments rather than maintaining permanent user-facing engine choices.

### M4 — Complete desktop/libretro workflows, then Android

**Outcome:** users can open, play, save, suspend, and return without understanding emulator internals. Complete the desktop/libretro paths qualified on the PC first; retain other desktop OS and Android product qualification as separately scoped work without requiring another native device now.

| ID | Work package | Depends on | Acceptance |
| --- | --- | --- | --- |
| M4-01 | Complete offline automatic image and hardware configuration, and narrow exception records | M2-02 and M2-06 usable boot/device slices. Qualify on the selected M3 paths as they become available. | One default Rust resolver serves all adapters. Verify exact-revision boot memory/save and independent port/Pak choices, selected modes, safe fallback, conflicts and explicit overrides. Preserve existing progress and hold the session stable through catalog changes. Bound ordinary Open and keep it independent of an optional library. [Configuration cohorts](TESTING.md#automatic-hardware-qualification). |
| M4-02 | Deliver input defaults, remapping, hotplug, local multiplayer and accessory persistence | Runnable M2 input/accessory/session slices; M4-01 for automatic choices. Qualify the declared delivered host paths. | Default controls pass the stick and C-button checks. Distinguish absent from connected-neutral input on each of the four ports before durable product settings depend on the shared contract. Verify two-, three- and four-player assignments, identical devices, keyboard/controller mixes, title-specific dual-controller layouts and reconnects. Preserve per-port Pak ownership and verify standard virtual Pak selection, note/format and safe interchange for the declared scope. Preserve media ownership and progress through restart, physical reconnect and qualified guest-timed manual swaps. Route independent rumble and stop it on pause or detach. Consume M4-01 for automatic choices. |
| M4-03 | Complete durable save writes, snapshot compatibility behavior, and recovery | Ordinary saves: usable M2 media/session slices. Rendered snapshots: M2-06/M3-05; native continuation: relevant M3-03 behavior. | Interrupted writes preserve recoverable data; incompatible states fail clearly. State each introduced format's identity and supported conversion/import/rejection policy; failed decoding, conversion or media replacement preserves active state and recoverable originals. Keep one writer per medium, qualify conflicts/replacement on the supported storage scope, verify the effect of older snapshot loads on later commits, validate effective hardware and media during restore and migration, protect separate cartridge/Pak owners and provide a confirmed-progress export and recovery policy for any online integration that consumes these APIs. |
| M4-04 | Implement host pacing, audio resampling/buffering, and latency instrumentation | Runnable M2 audio/video/session slices for implementation; qualify final budgets on the declared M3/host paths. | No accumulating drift; field timing remains correct; latency and stalls are measured. Choose the smallest reliably sustainable buffering/queue margins with measured stability margin, minimizing avoidable host delay while respecting frontend ownership. Supply D22 with valid deadline, queue, audio-health, and mode signals; separate clock synchronization from quality control and exclude pause/speculation from normal measurements. |
| M4-05 | Complete Android surface/audio/lifecycle, process-death recovery, and adaptive-policy integration | Early build/bridge/model slices: existing M1/M2 interfaces. Android product completion: relevant M3 resource behavior, M4-03 and M4-08; follows initial desktop/libretro qualification. | Qualify D13's preferred shared QML/Rust path and platform services; investigate build/model boundaries early without a new PC gate. Ordinary background/return workflows recover without resetting unrelated guest state or losing saves. Qualify per-device multiport input and reassignment and continued or recoverable storage access after removal or suspend for Android. Consume M4-01 and recover saved effective hardware and media bindings across lifecycle changes. Integrate available thermal/power signals and qualified controls, cancel obsolete changes on resource recreation, and restrict adaptation when signals are absent. Required for the Android release, not for the first desktop/libretro beta. |
| M4-06 | Complete libretro options, serialization, memory/device interfaces, and adaptive-policy integration | Basic options/input/memory: runnable M2/host slices. Final graphics/restore: M3-06 and applicable M4-03; M4-08 for adaptive integration. | Consume M4-01 for automatic defaults and respect frontend selections. Frontend execution and standalone execution preserve equivalent guest behavior for matching effective configuration. Verify negotiated input/device and save ownership with real frontend support or refusal, including independently absent/connected ports and correct region/rate reporting for the claimed NTSC/PAL scope. Apply only qualified core-owned controls; respect frontend pacing/audio/shaders/geometry and available metrics, with no competing limiter. Verify startup-only or restricted operation where live controls/measurements are unavailable and freeze unqualified speculative adaptation. Honor actual frontend serialization size/buffer/lifetime constraints in the adapter without freezing the internal Rust layout or standalone format. Qualify real frontend multiplayer with four ports, persistence ownership, repeated state restore and the tested rendering context. Record actual rollback or lockstep; online remains optional for the first beta. |
| M4-07 | Conditionally add opt-in rewind/runahead integration after restore correctness and measured benefit are demonstrated | M4-03, M4-06, E10 | Nonblocking for M4 and beta: repeated restoration is stable, speculative side effects are controlled, and resource costs justify adoption. Enable only for paths whose writes, output and external reads can be safely contained. Reuse qualified checkpoint and output-isolation behavior without making rewind/runahead a netplay dependency. |
| M4-08 | Deliver the shared automatic performance/quality policy and its standalone controls | M3-07, M4-04; qualified-control findings from M3-04/M3-05 and E16 | Use a pure Rust host/session policy, acknowledged changes, comparable-window trials, bounded emergency requests, hysteresis, and slower quality recovery. Keep local startup hints, session changes, and user intent separate; show effective settings/reasons and reset learning. Default Auto over one fidelity contract, conservatively starting new devices at qualified native settings and adapting only within qualified controls; startup-only scale selection remains valid when live transition is unqualified. Preserve guest state/timing and manual bounds; verify real paced benefit, rollback/lifecycle behavior, and honest resource limits. No universal enhancement ceiling or dependency on M3-08/M3-09 or completed Android/libretro product integration. Freeze unqualified controls during multiplayer and take any future adaptive networking inputs outside the guest and the frontend-owned pacing loop. |
| M4-09 | Qualify the Qt frontend integration, then complete the standalone player journey | Early slice: runnable M2/M3 session/renderer behavior; full journey: usable M4-01/02/03/04 and M4-08 slices | Pass the scoped [frontend qualification](TESTING.md#frontend-integration-qualification) before broad desktop UI work. From clean settings, open and play a supported image with a default controller or keyboard, pause and return, and manage progress and accessories. Show effective automatic and manual per-port selections, explain conflicts and unavailable modes with practical next actions, and provide accessory changes and return to Auto. A player can finish the journey using documented accessible controls and recover from representative failures using the explanation shown. Exercise accessible seat assignment, reconnect, accessories and progress ownership for local play. Exercise the documented standalone launch, focus/exit and recoverable failures. Record interventions and the affected host/backend. |

**Exit:** demonstrate the default journey through M4-09 and equivalent guest
behavior plus frontend-owned workflows through M4-06 on the qualified PC paths.
M4-02, M4-03 and M4-04 qualify local play, data integrity and paced output.
M4-01, M4-02 and M4-03 can advance against accepted slices of their shared
interfaces. M4-05, M4-06 and M4-09 consume the resolver and qualify its
adapter-specific behavior.
M4-08 owns the policy and its standalone controls. M4-06 and later M4-05 consume
that policy for their hosts. Android completion requires M4-05. Qualified fixed
or startup-only resolution remains valid. M4-07 is optional.

### M5 — Compatibility expansion and beta qualification

**Outcome:** an evidence-backed release with a clear support envelope.

| ID | Work package | Depends on | Acceptance |
| --- | --- | --- | --- |
| M5-01 | Expand regression coverage by hardware behavior and failure mechanism | M2 onward | Fixes improve shared behavior; new regressions have reusable reproductions. Peripheral cases cover their distinct protocol, persistence, timing or host failure mechanisms. |
| M5-02 | Maintain a compatibility inventory with exact image revisions and evidence levels | M2 onward | Record the [evidence level](TESTING.md#compatibility-evidence-levels), defaults and interventions, requirements and limitations by mode, and changes since comparable evidence. Maintain a machine-readable source for the release inventory with independently scoped evidence origins. Reference M4-01 hardware claims by exact revision and mode. |
| M5-03 | Compare against appropriate existing emulators and subsystem implementations | Relevant workloads from M2/M3 | Use hardware evidence for guest expectations where available. Compare current alternatives at equivalent accuracy/settings, and test the default player workflow separately. |
| M5-04 | Qualify sustained performance, automatic quality, and workflow reliability for the declared release scope | Applicable PC M4 workflows including M4-08; M4-05 only for a later Android release | Demonstrate that the declared PC host/workload scope meets measured product budgets and disclose unsupported capabilities. Compare Auto with fixed qualified settings under actual pacing using guest speed, deadline/tail behavior, audio health, latency, transition cost/frequency, quality recovery, memory, and relevant sustained conditions. Preserve canonical state and visual continuation; report restricted controls honestly. Steam Deck and other-device runs are optional for now, with no mandatory handheld floor or implied support. |
| M5-05 | Produce reproducible packages, diagnostics, release notes, and recovery instructions | Applicable M4 host workflows, including M4-09 for desktop; M4-05 only for Android | Repeat the qualified journey from the delivered package. Extend M4-09's early Qt packaging proof to pinned runtime/plugin deployment, clean setup and applicable component notices without requiring users to install a development SDK. Where existing data is applicable, verify the supported upgrade or explicit incompatibility and recovery path. Preserve progress and manual preferences across disposable cache or hint rebuilds. Verify recovery guidance and deliberate diagnostic export for shipped behavior. Disclose unsupported modes and accepted media interchange paths. Record integrity, provenance, redistributed-component obligations and symbol identity for each release artifact. |

**Exit:** the beta criteria in Section 11 are met. Claims follow observed coverage. A finite test list does not establish universal perfection.

### M6 — Enhancement and hardware expansion

Integrate newly qualified protocols and media through the existing shared
hardware resolver and save/transition contracts. Keep staged hardware scope
in the [inventory](PERIPHERALS.md#configuration-entry-points).

Revisit optional work after the relevant core and host path is dependable. Use
measured benefit, user demand and ongoing support cost to decide which extensions
merit a work package.

| Candidate | Qualification before adoption |
| --- | --- |
| Further rendering and presentation options | D28 stages explicit scaling, filtering/VI appearance, shader and capture controls in M6-20 over qualified D22 capabilities. Preserve native memory, feedback/history, depth and VI. [Visual scope](ENHANCEMENTS.md#visual-enhancements) |
| Widescreen, frame-rate conversion and texture replacement | M6-25 plans scoped opt-in game widescreen/FPS changes; M6-20 owns texture-pack pilots and separate interpolation evaluation. Native game widescreen, host crop/stretch and wider game geometry remain distinct. Broad compatibility/catalog coverage remains later work. [Game scope](ENHANCEMENTS.md#game-enhancements-and-cheats) |
| Fast-forward, slow motion, capture and replay | Reuse M4-04 pacing/audio/input and M4-09 controls for optional speed modes; M6-20 owns capture and M6-21 deterministic replay/frame advance. These additions do not expand beta gates. [Speed and progress scope](ENHANCEMENTS.md#speed-input-and-progress) |
| Rewind, run-ahead and input-latency enhancements | M4-07 evaluates these after restore/state correctness and measured latency and resource cost. Scope support to the actual host/frontend and contain irreversible save, audio and rumble effects. |
| Cheats and debugging | M6-25 plans a scoped player-facing cheat pilot with explicit compatibility, activation/removal and state/replay identity. Existing diagnostics and M6-22 retain developer tooling. [Game scope](ENHANCEMENTS.md#game-enhancements-and-cheats) |
| RetroAchievements | Consider a supported libretro frontend first once memory exposure, content identity and safe inspection qualify. Validate supported-game and hardcore behavior with the service. Ordinary play remains offline and account-free. |
| Standalone netplay | M6-03 through M6-05 stage deterministic simulation, LAN/direct play and optional online connectivity and recovery. [Multiplayer contract](MULTIPLAYER.md) |
| macOS | Qualify the additional host, graphics, input and storage paths for the declared product scope. |
| Peripheral hardware | Advance the packages below independently when their machine and host dependencies are ready. Qualify game modes, media and hosts actually exercised. |
| Broader AOT, native exports, parallel guest execution and GPU RSP | Continue only for a measured correctness-preserving gain and a maintainable fallback. Keep native exports separate as specified below. |

The tracked expansion packages are:

| ID | Work package | Depends on | Acceptance |
| --- | --- | --- | --- |
| M6-01 | Investigate broader static code discovery and AOT acceleration | Dependable core/relevant M5 host qualification; available M3-08/M3-09 findings; E15 | Compare deeper discovery or larger compiled regions with qualified demand compilation and available cache/preparation paths. Evaluate local profile guidance, exact and relocation-aware cross-game recognition, and broader discovery separately. Exercise overlays, indirect targets, changed code and a held-out workload; unknown coverage retains ordinary execution. Continue only for measured correctness-preserving benefit that justifies complexity. No universal-ROM conversion or automatic steady-state speedup is claimed. |
| M6-02 | Evaluate native exports and any alternate native-port runtime separately | Dependable core/relevant M5 host qualification; separate architecture and distribution decision | Record supported content/host scope, runtime ownership, packaging, and ordinary-save compatibility. A runtime replacing guest services or using host threads/call stacks receives its own feature contract; mid-game engine switching, portable snapshots, rewind, deterministic replay, and libretro integration are independently qualified rather than inherited from D21. This is later optional work and does not authorize task-specific graphics/audio replacements in the main machine core. |
| M6-03 | Qualify standalone deterministic input sync and rollback | Relevant M2 restore, M3 renderer/engine and M4 port behavior | Compare independent delay-only and bounded rollback runs, including confirmed effects, hashes, measured resource cost and reproducible first divergence. Evaluate GGRS and record the supported envelope and fallback. |
| M6-04 | Deliver standalone LAN and direct multiplayer | Qualified M6-03 behavior and local player assignment | Authenticate two- to four-player sessions with mixed seats, joint pause/reset, bounded disconnect behavior, save protection and accessible room UX. Compare direct connectivity/topologies and qualify the actual transport on the declared hosts. |
| M6-05 | Qualify private internet rooms, adaptive latency and recovery | Relevant M6-04 behavior and measured operating costs | Compare traversal/relay with self-host options, qualify connection failures, recovery and negotiated delay, and record prerequisites for advanced features. No hosted service commitment. |
| M6-06 | Evaluate original N64 communications preservation | Evidence and relevant cartridge/64DD/peripheral behavior | Inventory devices and service evidence, identify lawful fixtures and establish a scoped preservation decision on test endpoints, hardware and any later service work. Independent of modern netplay. |

Delivery: [M6-03](https://github.com/boburning/pinch64/issues/411) · [M6-04](https://github.com/boburning/pinch64/issues/412) · [M6-05](https://github.com/boburning/pinch64/issues/413) · [M6-06](https://github.com/boburning/pinch64/issues/414).

The peripheral packages can stage evidence collection separately from product
qualification. Dependencies
below refer to the demonstrated behavior of the named packages unless the
entire package is a prerequisite. No M6 package gates the initial PC beta.

| ID | Work package | Depends on | Acceptance |
| --- | --- | --- | --- |
| [M6-07](https://github.com/boburning/pinch64/issues/398) | Virtual Transfer Pak and Game Boy cartridge integration | M2-06, M4-02/03 | Qualify independent ports, bank/power/reset/error behavior, mapper and RTC semantics, ROM/save identity and safe writeback. Demonstrate Stadium 2 base play separately from trading and GB Tower; scope golf/tennis, Perfect Dark and camera reads by actual mode. |
| [M6-08](https://github.com/boburning/pinch64/issues/399) | Voice Recognition Unit and local vocabulary input | M2-06, applicable M4-02/06 paths | Qualify VRU vocabulary/status/error/timing with English and Japanese game revisions. Compare local recognition and an accessible vocabulary selector. Replay recognized events deterministically; keep recordings, accounts and network services out of the required path. |
| [M6-09](https://github.com/boburning/pinch64/issues/400) | Native N64 Mouse and specialized controller profiles | M2-06, M4-02, applicable M4-06 paths | Qualify native relative mouse identity, deltas and reset in representative software. Probe specialized devices and implement distinct behavior only for observed differences. Use shared mapping for equivalent devices and verify safe fallbacks when host input is unavailable. |
| [M6-10](https://github.com/boburning/pinch64/issues/401) | Additional Joybus accessories and banked memory | M2-06, M4-02/03 | Record verified bank and mode selection per revision, save isolation and continuation for representative banked/combination Paks. Qualify deterministic Bio Sensor pulses with a hardware-derived probe and Tetris 64 Bio mode; leave unverified tilt/combination variants unclaimed. |
| [M6-11](https://github.com/boburning/pinch64/issues/402) | Pokémon Snap Station and virtual printing | Observed kiosk topology, M2-06, M4-03 | Identify kiosk revision, controller board, printer messages and game-visible handshakes. Use documented traces or a lawful probe to demonstrate virtual sticker output. Qualify job completion and export with zero duplicate prints after restore/speculation; physical printing is optional. |
| [M6-12](https://github.com/boburning/pinch64/issues/403) | Original hardware adapters and safe save interchange | M4-02/03 and each applicable qualified device protocol | Compare standard HID, offline save interchange and raw Joybus on exact adapter firmware/host combinations. Verify exclusive ownership, reconnect, read-first recovery and denied writes on speculative paths. Cap claims to verified devices and disable time travel where transactions cannot be rewound. |
| [M6-13](https://github.com/boburning/pinch64/issues/404) | Modern flashcart and homebrew device interfaces | M2-02/04/06, M4-03 | Qualify one documented SC64 interface with redistributable software, mounted SD data and reproducible USB/RTC behavior where adopted. Stage the cartridge-channel Joybus RTC as an independent outcome with clock persistence and an Animal Forest mode or authored probe. Scope additional flashcart interfaces by model and firmware, and verify documented homebrew bus behavior such as the PixelFX Game ID notification. Preserve opt-in diagnostics and file boundaries. |
| [M6-14](https://github.com/boburning/pinch64/issues/405) | 64DD reference controller, IPL and disk execution | M2-02/04/06 | Demonstrate authenticated user-supplied IPL and compatible disk boot, native register/IRQ/DMA/reset and disk-domain RTC behavior, resumable transfers, media errors and compatible cartridge-plus-disk operation. State retail, development and regional evidence separately. |
| [M6-15](https://github.com/boburning/pinch64/issues/406) | 64DD media workflows and host qualification | M6-14, applicable M3 and M4-03/06 | Qualify disk image formats, writable regions, overlays and atomic/recoverable writes, eject/swap, combined media, and snapshot/replay continuation on declared hosts/backends. Demonstrate a disk-only title and an applicable cartridge/disk combination. Retain user-supplied media ownership. |
| [M6-16](https://github.com/boburning/pinch64/issues/407) | Multimedia capture, camera, keyboard and SmartMedia | M4-03, M6-07 for Transfer Pak camera, M6-14/15 for disk workflows | Verify distinct keyboard and cartridge interfaces; qualify Japanese key events, virtual fixtures for supported captures, controlled removable-media import/export, and separate Mario Artist base, capture and camera evidence. Scope Mario no Photopi to the observed SmartMedia controller and filesystem. |
| [M6-17](https://github.com/boburning/pinch64/issues/409) | Preserve development, backup and unusual hardware evidence | Independent research, relevant M6-12/13 behavior if reused | Identify commercial, development and prototype revisions and primary evidence. Determine where import/export, an ordinary guest cartridge, a separate machine or further research is appropriate; publish a disposition with evidence and qualify any format conversion on recoverable copies. |

[M5-01 and M5-02](#m5--compatibility-expansion-and-beta-qualification) supply
the regression and mode-level compatibility conventions. Apply them as each
package becomes runnable. [M6-06](https://github.com/boburning/pinch64/issues/414)
owns original communications research, including the relevant 64DD and
cartridge interfaces. Use the [hardware inventory](PERIPHERALS.md) for
device names, variants, sources and strategy, and [qualification](TESTING.md#peripheral-qualification)
for the evidence required to claim a mode. Keep discontinued services and
undocumented hardware research separate from ordinary offline play.

The product expansion packages below follow the [product delivery sequence](PRODUCT_ROADMAP.md#delivery-sequence).
Each is optional for the initial beta. A dependency means the named usable
behavior on the relevant path.

| ID | Work package | Depends on | Acceptance |
| --- | --- | --- | --- |
| [M6-18](https://github.com/boburning/pinch64/issues/418) | Software-emulator save migration | M4-03 and applicable M4-02/06 behavior | Qualify named source formats and safe conversions. Verify actual cold reload, recoverable originals and conflicts, with a declared lossless round-trip scope. |
| [M6-19](https://github.com/boburning/pinch64/issues/419) | Optional local library, artwork and verified patch launches | Applicable M4-01/03/09 behavior | Independently qualify local indexing with direct open/relink, staged local/provider artwork with protected overrides and offline cache, and an exact-base patch launch with isolated progress and verified effective identity. [Artwork stages](ARTWORK.md#delivery-sequence-and-ownership) qualify source access and later catalog updates without requiring every provider, patch or capture feature. |
| [M6-20](https://github.com/boburning/pinch64/issues/420) | Optional presentation, visual enhancements and capture | Applicable M3-04/05, M4-04/08 and M5-04 | Independently qualify display/appearance controls, shader and texture-pack pilots, and capture across actual host modes, guest effects, visual history, cadence, latency and recovery. Stage interpolation/HDR/VRR evaluation separately. [Feature acceptance](ENHANCEMENTS.md#visual-enhancements) |
| [M6-21](https://github.com/boburning/pinch64/issues/421) | Deterministic movies and headless verification | Applicable M2-06, M3-05, M4-02/03 and D24 boundaries | Demonstrate a versioned movie and explicit first-divergence/completion result with isolated effects on the declared renderer and guest configuration. |
| [M6-22](https://github.com/boburning/pinch64/issues/422) | Homebrew and developer workflow | Applicable M2 normal execution and M5-01 tools | Reproduce a pinned libdragon workflow, verify bounded diagnostics and local symbol identity, and evaluate an existing debugger against real use. |
| [M6-23](https://github.com/boburning/pinch64/issues/423) | Standalone accessibility and localization | M4-02/09 and M4-05 for Android claims | Verify full navigation and recovery, input accessibility, assistive technology, scaled text and localization behavior on the claimed hosts. |
| [M6-24](https://github.com/boburning/pinch64/issues/424) | Launcher integration pilot | M4-09, M5-05 and M6-19 only for patch/profile use | Demonstrate one external integration using ordinary launch, storage and process contracts with no competing settings owner. |
| [M6-25](https://github.com/boburning/pinch64/issues/499) | Qualify opt-in game enhancements and cheats | Applicable M6-19 content preparation and M3/M4 renderer, input, progress and session behavior | Deliver scoped widescreen/FPS/control enhancements and a cheat pilot with exact applicability, baseline recovery and explicit state/replay/session compatibility. Qualify each independently; broad catalogs are not required. [Feature acceptance](ENHANCEMENTS.md#game-enhancements-and-cheats) |

D28's [delivery map](ENHANCEMENTS.md#delivery-map) keeps correct baseline
geometry and supported game-native widescreen in existing M3/M4 scope.
Optional display preferences and speed additions are later slices, with no new
mandatory beta gate. Each feature completes against its own
[qualification](ENHANCEMENTS.md#qualification-and-completion); initial aspect or
capture delivery need not wait for texture packs, interpolation or game patches.

## 8. Parallel work and sequencing

The critical path is the evidence that connects a coherent reference workload,
useful acceleration and graphics continuation to a qualified packaged player
journey. Keep M0–M6 and their work-package IDs. They describe acceptance phases,
not a requirement to finish every package before starting the next phase.

### Near-term evidence and parallel work

| Outcome to demonstrate | Existing owners | Work that can start from current interfaces |
| --- | --- | --- |
| A repeatable normal-boot gameplay objective, useful video/audio and durable progress | M2-01/02/04/05/06, M5-02 | Finish the selected M2 scenario and one harder cross-subsystem case. Record boot/menu/gameplay separately, exact inputs, timing scope and first divergence. Keep public diagnostics as reusable baseline evidence. |
| A useful native path with attributable cost | M3-01/02/03/07, M5-03 | Execute a bounded native slice while profiling the current reference/IR/renderer path. Separate actual native work, fallback, compilation, memory copies and waits. Compare a matched current emulator; final native benefit still needs qualified native execution/lifetime. |
| Correct rendered continuation and frontend ownership | M2-06, M3-04/05/06, M4-03/06 | Qualify hidden/TMEM/VI history, pending effects, obsolete work and failure atomicity. Renderer rebuilding, libretro serialization and actual frontend Vulkan negotiation are separate claims. |
| A small packaged product frontend | M4-09, coordinated with M3-04/06 and M4-01/02/03/04 | Exercise real renderer/session output, an overlay, focus/input ownership, resource recreation, accessible controls and a launch outside the development SDK. Report CPU transfers versus native sharing. Advance usable input, ordinary-save and pacing services in parallel. |
| An evidence-backed release envelope | M5-01/02/03/04/05 and applicable M4 owners | Reuse scenarios and comparator records as they become runnable. Final claims require the delivered artifact, named OS/backend/frontend/workloads, sustained budgets and recovery evidence. |

These are concrete applications of existing acceptance, not new work packages,
per-PR benchmark gates or a second status system. The [December 9 audit](audits/2026-12-09-roadmap.md)
records the evidence and limitations behind this emphasis. Early-slice readiness
does not close a package or waive its later integration evidence. M3-07 baseline
profiling and M4-04 pacing need not wait for whole-M3 completion. Retain current
slice ownership and integrate shared session changes through the existing claims.


Dependencies identify required behavior on the current PC path rather than full issue/milestone closure across hosts. In particular, M1-05 PC replay does not wait for M1-04's later native ARM64/Android checks, and M3-07 consumes the relevant qualified portions of M3-03/M3-06. Preserve early portable design and useful cross-build/model checks; Android Studio/AVD use is an optional preparation method. Keep additional product-device qualification pending without blocking implementation, merge, shared progression, or PC release. Applicable local/cloud execution evidence can satisfy the covered behavior; a cross-build remains compilation evidence and no missing check becomes a pass.

After M0 contracts exist, three workstreams can proceed:

| Workstream | Owns | Coordination point |
| --- | --- | --- |
| Machine and execution | CPU/RSP, memory, devices, timing, IR/native execution | Changes to guest state, observation boundaries, and memory visibility |
| Graphics | paraLLEl-RDP integration, existing comparison/capture facilities, VI, dependency tracking | Source-memory versions, guest completion, and snapshot materialization |
| Host and product | Desktop/Android/libretro, input/audio services, persistence UX, packaging | Core execution/output API and resource rebuilding |

Use one primary implementation/integration agent and follow the [coordination policy](DEVELOPMENT.md#coordinate-delegated-work). Keep one integration owner for shared contracts and preserve the common memory and timing rules across workstreams. With one implementer, follow the same dependency order serially. Review existing Rust implementations and their tooling where relevant; avoid claiming the new project is the first to use these techniques.

M3 experiments can overlap M2 implementation on already validated subsets. M5-01
and M5-02 begin with runnable M2 workloads. M5-03 can collect current comparator
evidence as corresponding workloads become measurable. M4-09 can exercise
available host services early and qualifies their integrated behavior before
M5-05 verifies the package. M5-04 supplies measured qualification before
M5-05 publishes release claims. Packaging preparation can proceed in parallel.

For D21, qualify reference semantics and state, demand JIT (M3-02), and code
lifetime and safe transitions (M3-03). Evaluate persistent reuse (M3-08) before
optional known-code preparation (M3-09). Its disposition determines the available
baselines. M3-09 can evaluate in-memory preparation if persistent reuse is declined.
Broader discovery (M6-01) and native exports (M6-02) follow later. CPU and GPU
pipeline preparation share measurement concerns and use separate artifact owners.

For D22, M0-02 fixes only the guest/host measurement boundary. M3-04/M3-05 identify and qualify renderer controls and transitions; M3-07 exposes costs, and E16 records live versus startup-only findings. M4-04 establishes pacing/audio signals before M4-08 enables the shared controller and its standalone controls. M4-06 and M4-05 then integrate the policy for their own frontend contracts, followed by M5-04 sustained qualification. M4-08 does not wait for completed M4-05/M4-06, M3-08/M3-09, or new M6 enhancements. PC libretro checks remain on the current path; Android preparation and deferred native qualification follow D23's host scope. A missing safe live-resolution path narrows the controls rather than expanding the baseline renderer project.

For D24, keep the current reference and renderer slices moving. Local
multiplayer builds on the covered device behaviors and qualifies in the
existing M4/M5 path. Run frontend-owned netplay qualification when supported
restore, serialization, devices and rendering are ready. M6 proceeds from
offline multi-instance evidence to LAN/direct qualification, then optional
internet connectivity and recovery. No full milestone closures or publication
of the first beta are prerequisites for bounded experiments on usable slices.
Treat M6 as an opportunity pool: retain its research and IDs, and activate a
slice when a concrete benefit, available dependency and maintenance owner justify
it. Its breadth is not a commitment to advance every optional package at once.

## 9. Experiment register

Each experiment starts with a written question, comparison workload, correctness condition, metrics, and a bounded engineering allocation. End it with adopt, narrow, defer, or reject. Retain the findings and remove abandoned runtime code.

| ID | Experiment | Baseline | Adopt or continue when |
| --- | --- | --- | --- |
| E01 | Measure and qualify the initial Cranelift backend | Optimized IR interpreter | Total execution/compilation cost materially improves with preserved observations, demonstrated native execution coverage, and manageable memory/deployment cost. |
| E02 | MLIR/LLVM RSP and hot-region lowering | Same semantic workloads through the simpler path | Better code or development value justifies added complexity. |
| E03 | Copy-and-patch | Selected backend on cold-code workloads | A demonstrated latency/footprint problem improves after realistic helpers, exits, and guards are included. |
| E04 | Conditional shader-language migration, including Slang | paraLLEl-RDP's existing shader pipeline and declared independent comparisons | A demonstrated maintenance, portability, or performance problem improves enough to justify migration while required behavior and device coverage are preserved. |
| E05 | Finer memory-dependency tracking | Correct coarse tracking | Reduced waiting exceeds bookkeeping costs and historical inputs remain correct. |
| E06 | CPU rendering alongside GPU rendering | GPU readback/state-materialization path | Reduced synchronization and snapshot costs outweigh duplicated CPU work on the relevant device/workload class. |
| E07 | Generic plus specialized shaders | Generic compute implementation | Runtime benefit exceeds compilation/cache costs without cold-start correctness gaps. |
| E08 | Subgroups, device addresses, descriptor facilities, pipeline binaries | Simpler portable kernels and bindings | A measured bottleneck improves on declared capable hosts and a valid supported path remains. |
| E09 | Parallel CPU/RSP or additional GPU queues | Deterministically ordered baseline | Real overlap exceeds synchronization cost and event/state equivalence remains established. |
| E10 | Rewind/runahead/preemptive execution | Ordinary presentation | Measured recovery or latency benefit justifies the cost. Repeated restore is sound and speculative side effects are controlled. |
| E11 | Precision/interpolation metadata | Original guest execution/output | Metadata validity can be checked and safely discarded without corrupting guest behavior. |
| E12 | Persistent compiled-block reuse (M3-08) | Qualified in-memory demand JIT from M3-02/M3-03 | Reduced repeated compilation or gameplay stalls justifies versioning, validation, storage, loading, and lifetime costs. Existing Cranelift facilities are evaluated first; cold/warm results include actual native execution and unchanged guest observations. |
| E13 | paraLLEl-RSP integration fit | Our reference state, scheduling, and observation contracts | Existing execution can preserve required exits, DMA/status interactions, state, invalidation, and debugging with a practical adaptation. Otherwise retain it as a comparator. |
| E14 | Optional preparation of known code (M3-09) | Qualified demand JIT with any adopted persistent reuse, then preparation from local observations | Compare first usable output and compile-related stalls with equal budgets. Metadata must add useful prepared coverage beyond local history and repay validation, latency, memory and maintenance costs. Missing coverage and foreground pressure preserve ordinary execution. |
| E15 | Broader static discovery and AOT regions (M6-01) | Qualified demand JIT and available persistent/preparation paths | Additional discovery or optimization materially helps representative workloads without compromising event, state, visibility, or fallback contracts; maintenance and per-content analysis costs are justified. |
| E16 | Safe adaptive controls and live scale transitions (M3-04/M3-05, M4-08) | Fixed qualified renderer/settings; paced fixed-quality sessions after M4-04 exists | Native/hidden/TMEM state, pending effects, and visual history survive transitions; change and rollback costs are bounded. Comparable paced trials improve sustained output health or usable quality without guest divergence, latency regression, or oscillation. Record supported controls/hosts and live versus startup-only findings; a defer/reject result does not block baseline rendering or require a replacement. |

E01 measures the approved initial CPU backend and E13 resolves the approved RSP reuse question early. E02–E11 are triggered by concrete evidence or product readiness. E12 and E14 are staged optional late-M3 evaluations; E15 belongs to M6. A defer or reject decision remains valid when the measured benefit does not justify implementation. E16 begins with renderer capability/state/cost evidence in M3 and validates policy outcomes under actual pacing in M4; it can narrow live control to existing safe effects or startup-only scale selection. Neither a second compiler comparison, E04 shader migration, persistent caching, AOT, nor live internal-resolution switching is an initial delivery gate.

## 10. Verification and performance policy

### Evidence hierarchy

Record whether an expectation is hardware-measured, documentation-derived, independently cross-checked, inferred, or only a regression expectation. State hardware variants and test conditions where they matter.

The reference interpreter and renderer are diagnostic implementations, not automatic hardware oracles. A common bug can survive every execution engine if they share the same assumption.

Use existing N64 work as evidence and comparators: ares, CEN64, paraLLEl-RDP, paraLLEl-RSP, relevant hardware tests, and homebrew diagnostics. Record exact revisions when executing comparisons.

### Proposed diagnostic result contract

Every automated case declares its completion condition, required capabilities, expected observations, comparison policy, and provenance before execution. The proposed structured result contains one explicit terminal outcome:

| Outcome | Meaning |
| --- | --- |
| `pass` | The declared completion condition was reached, required observations were produced, and all applicable required comparisons passed. |
| `fail` | A required observation or invariant disagreed with its declared expectation, including an expected workload that did not reach its required completion condition. |
| `skip` | An explicit selection or environment policy omitted execution; this does not establish any behavior. |
| `unsupported` | A required emulated feature, host capability, backend operation, or comparison field is unavailable. |
| `timed_out` | The execution or inspection budget expired; this is not successful completion. |
| `error` | Harness failure, malformed case, crash, or another execution failure prevented a valid result. |

Report completion separately from comparison: declared stop condition, actual stop reason, guest work reached, expected checks, checks performed, and unavailable/skipped fields. Empty comparison sets cannot establish equivalence. A process exit code of zero, a displayed frame, or the absence of logged mismatches does not replace the declared completion condition. Keep known failures visible with their provenance; do not automatically bless new expected outputs to make a regression pass.

An aggregate report exposes all outcomes and the coverage denominator. A required GPU case marked unsupported cannot qualify a renderer release, and a skipped ARM64 run cannot qualify native ARM64 execution. Resource budgets must be explicit and adjustable; traces report truncation. A deliberate performance-only limit must not be confused with a semantic completion condition.

For execution-engine comparisons, report actual work performed by each backend: selected backend, entered/executed native blocks and attributable guest work, reference/IR execution, helper or interpreter fallbacks, and fallback reasons. Compilation or native-code allocation alone does not demonstrate native execution. A case intended to exercise a JIT operation must meet its declared backend-coverage condition; running entirely through fallback cannot produce a JIT-coverage pass. Record equivalent renderer/backend activity where a test intends to exercise a particular graphics path.

At comparison/checkpoint boundaries, reconstruct guest state from JIT register caches and correctly materialize or represent pending graphics state. Compare the declared canonical fields and event order at compatible boundaries, with missing coverage explicit. Final register values, memory digests, or total elapsed cycles alone may miss earlier differences in exceptions, visibility, or event placement. Floating-point, pixel, and image comparison rules must be declared per case and supported by the behavior being tested; broad tolerance or NaN normalization must not hide guest-visible differences.

The [headless case runner](../cases/README.md#command) supplies the M0-04
reference result format and bounded PC excerpts. Under M2-04 and M2-06, use
deterministic device/snapshot reproductions to decide which event, memory and
register observations merit bounded traces. Under M3-01 through M3-03, use
paired reference/optimized observations at shared stops to qualify backend
attribution and prioritize checkpoint-based first-divergence search. Use the
existing cases, snapshots and renderer captures before adding replay formats
or automated reduction.

### Test layers

| Layer | Primary purpose |
| --- | --- |
| Directed semantic tests | Instruction, vector, exception, register, and format behavior |
| Interaction tests | DMA, cache, interrupt, bus/resource, and CPU/RSP/RDP ordering |
| Engine differential tests | Reference versus IR/native results and selected observations |
| Graphics command replay | Memory, auxiliary state, and VI/output differences |
| Snapshot/replay tests | Repeated restore, in-progress operations, engine changes, and frontend independence |
| Hardware-running diagnostics | Independent evidence for otherwise ambiguous behavior |
| Integration smoke tests | Real host APIs, libretro negotiation, Android lifecycle, persistence |
| Performance workloads | Cold/warm behavior, latency, memory, synchronization, sustained speed |

Use generated inputs and fuzzing for difficult corners and fixture reduction for useful reproductions. Add bounded Kani/SMT/Alive2 checks when a selected transformation warrants them; these are conditional tools, not universal gates. Use HDL/Verilator models for a component when an independent hardware-style model would resolve an actual uncertainty.

### Compiled-code reuse and transition evidence

Add focused redistributable cases as M3-02/M3-03 and the optional M3-08/M3-09 implementations become available:

- Load different executable overlays at the same address and exercise indirect targets absent from compiled coverage.
- Change executable memory through CPU/DMA paths and vary mappings/cache operations; check the instructions the guest can actually see, including cases where a RAM write is not yet instruction-visible.
- Deliver timer/device events and precise exceptions during native execution, comparing ordered effects as well as endpoint state.
- Force allowed transitions among reference, demand-JIT, and cached/precompiled paths; reconstruct required state before fallback and avoid repeated partial side effects.
- Save under one qualified backend and restore under another, including with the compiled cache deleted or rejected. Compare continuation and unfinished operations for the declared supported snapshot contract.
- Reject incomplete, stale, wrong-target, or incompatible compiled artifacts before execution; revalidate publication against guest changes and retire code safely after active references are gone.

Report actual reuse/native execution, cache acceptance/rejection, fallback reasons, and the first meaningful divergence. Preserve independently specified instruction cases and hardware-derived evidence because engines sharing IR can share a mistake. These are staged behavioral acceptance cases, not new compiler requirements for M0/M1 or a mandatory every-title/every-host matrix for each PR.

### Adaptive-quality evidence

Stage D22 tests with the functionality they qualify, using the existing case/trace and renderer facilities:

- Replay deterministic measurement traces through the pure policy: GPU pressure, CPU pressure with no resolution benefit, unavailable/stale metrics, pause/fast-forward, cold and recurrent compilation, scene changes, thermal decline, emergency audio pressure, recovery, and noisy thresholds. Check bounded decisions, one trial in flight, context-aware attribution, hysteresis, and user bounds. Do not write tests that merely reproduce hard-coded thresholds.
- Exercise each enabled renderer transition and rollback against fixed qualified rendering with identical guest inputs. Compare declared canonical state and ordered effects, native framebuffer/readbacks, hidden coverage/depth, TMEM, pending work, and audio production. Separately verify enhanced feedback/history and displayed continuation using focused fixtures and declared image expectations; guest hashes alone do not qualify visuals.
- Compare Auto and fixed settings under actual host pacing on representative bottlenecks. Record sustained guest speed, deadline misses/tail distributions, audio health, input latency, quality level and recovery, adjustment frequency, and transition/rollback overhead. Average FPS or a faster uncapped microbenchmark alone does not establish improvement.
- Verify save/load, pause/resume, context loss/recreation, manual changes during pending application, rejected/stale acknowledgements, and safe startup when hints are missing or incompatible. Keep speculative/runahead/replay adaptation frozen until its contract is qualified, and verify frontend ownership rather than introducing a second limiter.
- Include sustained Android thermal/power behavior for the Android release and representative libretro capability/missing-metric paths for the libretro release. A missing host capability is an explicit restriction, not a silent pass or a reason to lower correctness.

Run cheap policy traces in ordinary affected-change checks; run renderer/state fixtures when their controls or lifetime paths change. Use device performance and sustained comparisons for milestone qualification or a concrete regression risk, not an every-PR Cartesian matrix. Initial M0 diagnostics acquire no controller, GPU, or real-time performance gate from D22.

### Compatibility cohorts

M5-01 grows reusable regressions by hardware behavior. M5-02 tracks evidence
and limitations for shipped defaults at each covered image revision and host
configuration. See the [evidence levels and validation cohorts](TESTING.md#compatibility-and-regressions)
for how to build, qualify and compare the cohort.

### Practical CI

For ordinary changes, run formatting/static checks, affected subsystem tests, a small deterministic regression set, and the relevant builds.

Add engine differential tests for execution changes; graphics replay for shader/rendering changes; restore/replay for state changes; and applicable actual PC checks for affected platform, driver, lifecycle, or packaging behavior. Other-device native checks qualify their later host claims and do not gate current PC work; contain an unverified affected path when necessary.

Broader compatibility and actual PC qualification run at relevant milestones or for a concrete risk. Non-PC device qualification remains future work for the corresponding support claim. Do not require a Cartesian product of every title, frontend, GPU, architecture, and engine for every PR.

Use ordinary build/test tooling and a small number of documented commands. Keep custom orchestration limited to emulator-specific conformance and benchmark needs.

### Performance measures

Record build/toolchain revisions, image/fixture identity, device capabilities, settings, and whether caches are cold or warm.

Measure:

- Time to first usable output.
- Guest speed relative to the intended guest timing, reported separately from VI cadence, observed game-produced frames, and host-presented frames.
- Frame-time distributions and visible compilation interruptions.
- Compilation latency, background CPU cost, and code-cache memory.
- For E12/E14/E15, cold versus warm launches, compilation work remaining during play, preparation time, cache disk size, and rejection/rebuild cost against the same qualified demand-JIT workload. Include foreground responsiveness and sustained mobile resource cost where applicable. AOT and JIT both execute host machine code; earlier compilation alone does not establish a steady-state speedup.
- Time waiting on memory transfers, GPU synchronization, or state materialization.
- Peak and sustained memory consumption.
- Input-to-output latency.
- Snapshot/restore/rollback cost.
- Sustained warmed-up Android behavior when its later host qualification is pursued; no Android run gates the current PC scope.
- For D22/E16, acknowledged quality settings and changes, supported/absent metrics, transition and rollback cost, deadline/tail behavior, audio health, quality recovery, and comparable Auto versus fixed-quality results. Record power/mode and scene changes so cold/transient pressure is not confused with steady-state capacity.

For developer tooling, measure the time and information needed to reproduce, localize, explain, and validate actual failures, along with subsystem build latency and diagnostic usefulness. An AI-development speedup remains a hypothesis until measured. Preserve correctness coverage when comparing workflows; faster runs achieved by skipping comparisons or silently using fallback are not improvements in the claimed task.

The owner's PC is the current hardware-specific product/performance reference: the reported configuration is Ryzen 7 5700X, 32 GB RAM, and Radeon RX 9070 XT with 16 GB graphics memory. Routine development and applicable verification may use capable authorized local/cloud runners without PC access; cloud results do not establish this PC's hardware or performance results. Record actual OS/driver/runtime and workload settings per run. The Steam Deck and owner-reported Xiaomi phones are available for optional tests; their [inventory and unverified scope](TESTING.md#development-targets-and-release-qualification) do not create support claims. H700/RK3566 and other unowned devices remain possible future targets. No device name establishes a published minimum or a compulsory performance floor. Use [current host verification scope](TESTING.md#current-host-verification-scope) for progression and [optional Android-on-PC development](TESTING.md#optional-android-development-on-the-pc) for AVD evidence boundaries.

Set explicit numerical budgets from relevant implementation baselines and the proposed support envelope, then qualify the declared floor. M1/M2 supply early baselines; paced and sustained evidence follows M4/M5. Audio/cache margins, safe batching and enhancement levels need their own relevant evidence. Do not silently alter guest speed or hardware timing to satisfy a performance target. Reduce optional enhancement cost or report the limitation; a proposed change to an accepted promise follows the [tradeoff workflow](DEVELOPMENT.md#resolving-tradeoffs).

## 11. Beta acceptance criteria

Apply these gates to the declared PC standalone and libretro envelope. Windows
and Linux remain desktop targets. Scope claims to actual OS, backend, driver,
frontend and workload evidence under the [host policy](TESTING.md#current-host-verification-scope).
Additional device qualification belongs to its host release, including
Android lifecycle, resource rebuilding, recovery, thermals and power.

| Outcome | Release evidence |
| --- | --- |
| Open and play with defaults | From the delivered package and clean settings, load each supported cohort case by the normal cartridge path and reach its declared playable session. With Auto enabled by default, demonstrate required memory, cartridge save boards, standard controller ports, Controller Pak and qualified Rumble Pak selection across the declared cohorts. Verify offline defaults, generic launch, user overrides and recovery on the shipped standalone and libretro paths. Use baseline rendering and supported input. Record interventions and unavailable modes. Zero required per-title technical changes for the declared default cohort. |
| Faithful and consistent guest behavior | Pass focused hardware-derived and renderer cases, including native framebuffer/depth/coverage effects and VI, device order and timing. Compare identical guest inputs at declared boundaries across the qualified paths. Preserve hardware slowdown and non-uniform native game cadence while sustaining 1× guest time. Publish reproducible evidence and known differences. |
| Smooth, responsive play | Meet the scoped budgets defined with the [measurement protocol](TESTING.md#player-experience-measurement-and-release-budgets). Record first usable output, deadline/tail behavior, audio underruns and sync, input-to-output latency, peak/sustained memory and session continuity for representative loads. Keep compiler and renderer stalls distinguishable. |
| Controls and local multiplayer | Exercise documented defaults, remapping, C-buttons, analog movement, two-, three- and four-player play, controller reconnect, per-port Controller Pak ownership and rumble on the declared host paths. See [M4 input coverage](#input-and-peripherals). |
| Progress and recovery | Protect previously committed cartridge and Controller Pak data at the applicable interruption boundaries. Verify a cold restart and an update over representative existing data. Versioned snapshots reproduce continuation across the paths claimed; a failed restore leaves the session and save data intact. Verify libretro handoff with a single save owner. |
| Standalone and libretro journeys | Verify accessible standalone controls and recovery, plus real libretro negotiation, lifecycle, callbacks, supported devices, save memory and serialization. Each host owns its documented integration and presents supported capabilities clearly. |
| Safe performance controls | Verify correct fallback at execution boundaries, bounded resources and compatible restore without compiled artifacts. Auto preserves guest behavior and user bounds and reports its effective settings and limits. Compare with qualified fixed operation. Qualify any shipped live transition, or retain a qualified fixed or startup-only path under D22. |
| Compatibility and updates | M5-02 reports scoped compatibility and changes against comparable releases. Resolve blockers in the declared default workflows and conformance cases, including regressions and defects that threaten progress. If an unresolved defect requires containment, qualify only the explicitly bounded scope with the affected claim removed under the tradeoff policy. |
| Diagnostic completion | Each required case reaches its declared completion, passes its required comparisons, and exercises the actual selected backend. Failures, unsupported cases, timeouts, harness errors, skips and fallback-only runs leave the affected requirement pending. |
| A reproducible, explainable release | M5-05 verifies install, play, save, applicable upgrade or incompatibility handling, and recovery from the shipped artifact. Test whether representative failures let a player identify an action without editing technical settings. Supply accessible local guidance, deliberate privacy-preserving diagnostic export, and documented package inputs. |
| Measured product value | M5-03 and M5-04 show where Pinch64 improves or falls short on matched player journeys and on like-for-like accuracy/performance workloads. Record concrete differences in settings, stalls, timing, persistence or control behavior, including remaining limitations. |

Persistent compiled caches, AOT, rewind, netplay and live internal-resolution
switching remain outside the first beta requirements. Online mode claims use the
[multiplayer qualification](TESTING.md#multiplayer-qualification) envelope.
A published evidence level is scoped to the tested scenario and configuration. See
[compatibility evidence levels](TESTING.md#compatibility-evidence-levels).

## 12. Development workflow and clean architecture policy

Keep short documents for the architecture, decisions, test evidence, supported capabilities, and benchmark procedures. The plan is the master roadmap; implementation issues reference its work-package IDs.

Use one authoritative shared agent policy in `AGENTS.md`, with a thin `CLAUDE.md` entry point that loads or directs Claude to it. Verify both agents actually read the shared policy. Keep source-adjacent evidence notes for unusual hardware behavior: observation, provenance, reproducing case, and unresolved assumptions. Avoid divergent copied instruction sets or a separate agent-memory database.

Accept human and AI-assisted contributions under the same responsibility, provenance, review, and evidence expectations. Respect an upstream project's contribution policy when submitting there. The [development guide](DEVELOPMENT.md#independent-review) owns review depth and the review lifecycle. Hardware claims follow the [evidence policy](TESTING.md#evidence-and-independent-expectations).

Implement cohesive behavior changes. Each change explains the problem, resulting behavior, evidence, and any remaining limitation.

Do not make every PR wait for unrelated platform qualification. Broaden checks only for a concrete remaining risk or release requirement.

A temporary workaround needs an owner, reason, regression case, and removal condition. A failed experiment should leave a decision record rather than a dormant production backend.

Reuse mature libraries where they fit these contracts. Keep compiler and graphics choices behind narrow internal boundaries; avoid wrappers that only rename a dependency's API or a general framework that the N64 does not need.

Keep source and dependency revisions pinned for reproducibility, then update deliberately with the affected conformance cases. Current technology should simplify the project and increase its capabilities, not create permanent dependence on unverified experimental behavior.

Do not embed proprietary game content in the public regression corpus. Use redistributable diagnostics and small authored fixtures; identify external game runs by exact image/revision identity. Diagnostic exports should be explicit and describe what they contain.

## 13. Risk register

| Risk | First mitigation | Escalation trigger |
| --- | --- | --- |
| Hardware behavior remains uncertain | Evidence labels, focused hardware diagnostics, independent comparisons | Competing implementations agree differently or a title depends on the disputed behavior |
| Detailed timing overwhelms performance | Resumable contract with measured safe batching | Integrated profiles show timing work dominating |
| General compiler produces poor emulator code | Executable IR baseline and bounded backend comparison | Helpers, spills, guards, or compilation dominate |
| Guest cache correctness invalidates naive fast paths | Specify views before fastmem and code chaining | Instruction/data visibility tests diverge |
| Persistent artifacts or preparation select stale native code | Bind execution to guest-visible code, mappings, target/compiler/contract identity; revalidate publication and safely retire old links | Overlay, restore, cache rejection, or code-visibility cases diverge or reach obsolete code |
| Optional compilation becomes a second runtime or delays the baseline | Stage M3-08/M3-09 after native qualification; keep M6 exports and service replacements separate | Ordinary play depends on complete static discovery, per-game native hooks, or prepared artifacts |
| GPU work uses overwritten source memory | Version/dependency contract from the first integration | CPU/DMA/GPU overlap produces nondeterministic differences |
| GPU synchronization dominates | Instrument waits; refine coarse tracking | Readback-heavy scenarios miss intended speed |
| Other hosts expose portability, driver, or thermal problems late | Preserve portable contracts and PC-based cross-build/emulated checks early; keep native claims unverified until later host qualification | Actual later host runs expose divergence, driver failure, or unsustained behavior; investigate that scope without blocking independent PC work |
| Automatic quality chases the wrong signal or oscillates | Separate guest/VI/game/presentation rates, identify work versus waits, acknowledge actual changes, compare scene-compatible windows, and use hysteresis | Quality drops without relevant benefit, delayed application corrupts attribution, or transitions dominate frame-time tails |
| Resolution adaptation corrupts feedback or guest-visible state | Backend-advertised transitions preserve native/hidden/TMEM state, pending work, and enhanced history; startup-only fallback remains valid | Readback/state comparisons diverge, feedback history breaks, or change/rollback exceeds the declared budget |
| Host adaptation interferes with frontend scheduling, replay, or user intent | Keep policy outside canonical state; honor frontend ownership, freeze unqualified speculative adaptation, and separate hints/session/preferences | Audio/pacing loops compete, speculative samples train settings, or automatic values overwrite manual preferences |
| Snapshots omit hidden state | Start serialization early; restore mid-operation | Repeated rollback or engine changes diverge |
| Automatic configuration becomes a patch catalog | Hardware cohorts and narrow exception records | Similar exceptions accumulate across titles |
| Research branches consume the project | Explicit comparisons and stopping decisions | An experiment cannot demonstrate a relevant benefit |
| The rewrite adds little value | Measure against existing products and workflow goals | New code fails to improve the intended experience or architectural constraints |
| Reused RDP/RSP interfaces cannot preserve required timing or state | Evaluate execution, memory, snapshot, and debugging fit before relying on the integration | Correctness needs an invasive adaptation or required state cannot be captured |
| Diagnostics report false confidence | Explicit completion, outcomes, comparison fields, provenance, and actual backend execution | A pass can occur through empty comparisons, fallback-only execution, skipped work, or stale guest state |
| Agent tooling becomes a second product | Start with normal CLI results and real failing cases; measure investigation cost | New infrastructure lacks a demonstrated debugging or integration benefit |

## 14. First implementation assignment

The first runner assignment is M0 only. M1 is the next objective, so the initial task does not become a simultaneous core, audio, graphics, desktop, libretro, and Android project:

> Establish the small Pinch64 Rust workspace and shared machine contracts, keeping reference diagnostic execution buildable without Cranelift, Vulkan, or UI dependencies. Demonstrate documented setup and a headless build from a fresh cloud checkout. As execution/comparison becomes available, execute a tiny redistributable program there with independently defined expected outcomes, explicit completion, side-effect-free inspection, and repeatable subset restoration, without owner-PC or private-file access. Demonstrate that an intentionally mismatched expectation produces a precise failure report. Document the implemented subset and test-only loading. Finish with concise decisions and reproducible commands. Add only the diagnostic infrastructure this working slice needs.

Then implement M1's PC desktop/libretro input/output integration, with early ARM64/Android portability preparation and suitable checks on capable authorized runners. Additional product-device qualification is optional for the current phase; routine native cloud evidence retains its actual scope. Begin normal boot/gameplay coverage in M2, integrate paraLLEl-RDP with its existing shaders, and start Cranelift on reference-covered subsets. Apply the D18 comparator decision. Complete qualified PC workflows while other-host qualification remains separately pending. D21 adds invariants to M0; optional persistent reuse/preparation follows the relevant PC native qualification, and broader AOT/native exports remain M6. D22 adds only the measurement seam to M0, control qualification/measurements in M3, and policy after M4 pacing. It does not add a controller or GPU project to the first assignment. Proposed diagnostic interfaces remain open; repository existence does not establish machine behavior.

### 14.1 Bootstrap considerations and early decisions

There is sufficient agreement to begin. Resolve these through bootstrap or small implementation checks rather than extending the planning phase:

- **Agent execution environment:** follow the [portable local/cloud workflow](DEVELOPMENT.md#portable-local-and-cloud-development), prove the public diagnostic in a GPU-free cloud environment, and keep a documented native PC/graphics path. Capable authorized runners can provide applicable native execution evidence without owner-PC access. Cross-builds and optional emulated checks retain their actual scope; no native ARM64/Android, Steam Deck, or SBC run is a current prerequisite. Keep missing host evidence explicit and development worktrees/data isolated from ordinary player saves.
- **Dependency fit:** the first renderer integration exercises real command processing, memory visibility, completion, restore, and resource ownership. The RSP evaluation checks execution/scheduling/state access. The first Cranelift comparison includes helpers, exits, and guest-state reconstruction. These checks resolve assumptions before substantial code relies on them; they do not require building replacement components first.
- **Evidence sources:** pin current upstream revisions and verify redistribution terms for diagnostics before including them. The original `lemmy-64/n64-systemtest` repository directs users to `thelemmy/nemu64-test`; evaluate that current upstream rather than assuming an old test-ROM reference remains the preferred dependency. Add relevant cases as implemented behavior permits. Hardware access is valuable when resolving disputed behavior, but is not required to start the authored diagnostic.
- **Progression:** after the initial diagnostic, require normal boot and an actual gameplay scenario, then investigate one harder case crossing CPU/cache, DMA/RSP, rendering, or restoration boundaries. Compare against existing products when meaningful measurements are possible. A scaffold, test count, or title screen alone does not establish product value.
- **Future RetroAchievements integration:** preserve side-effect-free memory access, appropriate libretro memory exposure, content identity, defined update boundaries, and host lifecycle/reset/state operations. Let compatible libretro frontends provide achievement services initially; a future standalone integration can use rcheevos outside the guest machine. Service-specific content identification must remain distinct from Pinch64's internal content hash. Keep restricted user operations centralized so a later hardcore-mode integration can apply the current rules consistently. This is a proposed integration direction, not an initial-release requirement or claim of RetroAchievements approval.

Logo/domain work, advanced reducers, a custom agent server, permanent snapshot compatibility, full standalone achievements, netplay, 64DD, and macOS qualification do not block bootstrap.

## 15. Research basis and primary references

These sources informed the plan. They demonstrate techniques or constraints; the N64 adaptations above are design proposals. Pin exact source revisions when converting them into implementation evidence.

Use the [ecosystem research record](ECOSYSTEM.md#primary-source-comparison)
for the pinned source evidence on recompilers, decompilations, metadata tools,
hardware tests, emulator comparators, and enhancements.

### Execution and compilers

- [PPSSPP developer tools](https://www.ppsspp.org/docs/development/developer-tools/) — execution engine and IR architecture.
- [PPSSPP CPU equivalence testing](https://github.com/hrydgard/ppsspp/blob/master/docs/cpu-equivalence.md) — generated comparisons and event-boundary limitations.
- [RPCS3 known-bit optimization work](https://github.com/RPCS3/rpcs3/pull/18945) and [normalization provenance work](https://github.com/RPCS3/rpcs3/pull/19245) — semantic optimization examples.
- [Cranelift](https://cranelift.dev/) and [IR reference](https://github.com/bytecodealliance/wasmtime/blob/main/cranelift/docs/ir.md) — initial compiler choice and documented floating-point constraints.
- [Cranelift JIT/object facilities](https://github.com/bytecodealliance/wasmtime/blob/main/cranelift/docs/index.md), [experimental incremental-cache primitives](https://docs.wasmtime.dev/api/cranelift_codegen/incremental_cache/index.html), and [JITModule lifetime requirements](https://docs.wasmtime.dev/api/cranelift_jit/struct.JITModule.html) — reuse candidates for E12/E14; these do not implement Pinch64's guest validity or state contract.
- [ctrnative launcher at reviewed revision e2c262e](https://github.com/zeranemesis/ctrnative/blob/e2c262e6897df9f79d763e3a5ebc065046a4723a/tools/ctrn.py), [module validation](https://github.com/zeranemesis/ctrnative/blob/e2c262e6897df9f79d763e3a5ebc065046a4723a/src/host/module.cpp), and [kernel](https://github.com/zeranemesis/ctrnative/blob/e2c262e6897df9f79d763e3a5ebc065046a4723a/src/host/kernel.cpp) — inspiration for shared runtime, preparation, identity, and reuse. Its missing-code rebuild/restart path is distinct from Pinch64's required in-session fallback. Source inspection does not independently verify its compatibility or performance claims.
- [N64Recomp](https://github.com/N64Recomp/N64Recomp), [N64ModernRuntime](https://github.com/N64Recomp/N64ModernRuntime), and [native thread implementation](https://github.com/N64Recomp/N64ModernRuntime/blob/main/ultramodern/src/threads.cpp) — native recompilation precedents and the distinction between shared-machine acceleration and a service-replacing runtime. These are research inputs, not adopted Pinch64 dependencies.
- [Current RSPRecomp implementation](https://github.com/N64Recomp/N64Recomp/blob/main/RSPRecomp/src/rsp_recomp.cpp) — inspect current overlay support and DMA/status/yield assumptions before treating native-task translation as equivalent to Pinch64 RSP execution.
- [Cranelift VeriISLE](https://github.com/bytecodealliance/wasmtime/blob/main/cranelift/isle/veri/README.md) — scoped instruction-selection/optimization verification, explicit coverage limits, and floating-point contracts; it does not verify our guest-to-IR translation.
- [MLIR progressive lowering](https://mlir.llvm.org/docs/Tutorials/Toy/Ch-5/) and [side effects](https://mlir.llvm.org/docs/Rationale/SideEffectsAndSpeculation/) — useful representation tools and limitations.
- [LLVM ORCv2](https://llvm.org/docs/ORCv2.html) — JIT infrastructure.
- [CPython JIT design](https://peps.python.org/pep-0744/) — copy-and-patch precedent, not an N64 performance result.

### Timing and state

- [mGBA accuracy discussion](https://mgba.io/2017/04/30/emulation-accuracy/) — timing granularity and operation interaction.
- [melonDS timing development](https://melonds.kuribo64.net/comments.php?id=256) — current timing research and an interpreter/JIT hypothesis.
- [QEMU instruction counting](https://www.qemu.org/docs/master/devel/tcg-icount.html) and [replay](https://www.qemu.org/docs/master/system/replay.html) — deterministic execution infrastructure and its limits.
- [QEMU execution record/replay development](https://www.qemu.org/docs/master/devel/replay.html) — separating external nondeterminism from deterministic device behavior and explicit synchronization; its timing mechanism is not an N64 timing specification.
- [Beetle PSX state-restoration correction](https://github.com/libretro/beetle-psx-libretro/pull/1029) — guest caches as state.

### Graphics and presentation

- [paraLLEl-RDP](https://github.com/Themaister/parallel-rdp) — existing N64 compute rendering and conformance work.
- [paraLLEl-RSP](https://github.com/libretro/parallel-rsp) — existing RSP implementation and test infrastructure.
- [paraLLEl-GS design](https://themaister.net/blog/2024/07/03/playstation-2-gs-emulation-the-final-frontier-of-vulkan-compute-emulation/) — graphics dependency tracking.
- [PCSX2 2.8 development report](https://pcsx2.net/blog/2026/pcsx2-2.8/) — operation-dependent renderer strategies.
- [DuckStation hardware renderer](https://github.com/stenzek/duckstation/blob/master/src/core/gpu_hw.cpp) and [PGXP](https://github.com/stenzek/duckstation/blob/master/src/core/cpu_pgxp.cpp) — software/GPU cooperation and validated enhancement metadata.
- [Vulkan versions and features](https://docs.vulkan.org/guide/latest/versions.html) — capability-based API selection.
- [Slang compilation targets](https://docs.shader-slang.org/en/stable/external/slang/docs/user-guide/09-targets.html) — shader toolchain capabilities.
- [Dolphin presentation work](https://dolphin-emu.org/blog/2025/12/22/dolphin-progress-report-release-2512/) and [audio work](https://dolphin-emu.org/blog/2025/06/04/dolphin-progress-report-release-2506/) — host-side latency, pacing, and audio handling.
- [Dolphin FIFO Player](https://github.com/dolphin-emu/dolphin/wiki/FIFO-Player-Overview) — graphics-command capture/replay and inspection, with resource-history and reproduction caveats.

### Automatic performance and quality

- [ARMSX2 AutoTuneController at reviewed revision ec01139](https://github.com/ARMSX2/ARMSX2/blob/ec011393b185471573a1a03c6c71fba5efcf0f63/pcsx2/AutoTune/AutoTuneController.h) and [AutoTuneSampler](https://github.com/ARMSX2/ARMSX2/blob/ec011393b185471573a1a03c6c71fba5efcf0f63/pcsx2/AutoTune/AutoTuneSampler.cpp) — primary implementation references for sampling, guarded trials, and retained changes. Their PS2 controls and observed source behavior do not establish safe N64 controls or prove Pinch64 performance; D22's bidirectional quality recovery requires its own implementation and evidence.
- [ARMSX2 EE cycle-rate controller at the same revision](https://github.com/ARMSX2/ARMSX2/blob/ec011393b185471573a1a03c6c71fba5efcf0f63/pcsx2/EECycleRateController.h) and [official 2.9 release notes](https://armsx2.net/updates/2.9) — distinguish the separate adaptive guest-CPU-rate mechanism from the general auto-tuner. Pinch64 does not adopt automatic guest-clock adjustment.
- [paraLLEl-RDP upscaling design](https://www.libretro.com/index.php/parallel-rdp-how-the-upscaled-rendering-works/) — native versus enhanced rendering domains, CPU-visible unified memory, and framebuffer history explain why state-preserving scale changes require qualification rather than a blind resolution setter.
- [Libretro API header](https://github.com/libretro/libretro-common/blob/master/include/libretro.h) — frontend timing/audio/video callbacks, optional capability negotiation, and the requirement that suppressed presentation preserve guest graphics state. Pin the header actually used during integration.
- [Libretro dynamic rate control](https://docs.libretro.com/development/cores/dynamic-rate-control/) — audio/video clock reconciliation is distinct from adaptive quality and remains owned by the applicable frontend/host integration.

### Verification, integration, and N64 development

- [nemu64-test](https://github.com/thelemmy/nemu64-test) and the [original n64-systemtest migration notice](https://github.com/lemmy-64/n64-systemtest) — current test-suite candidate and upstream provenance; pin and review the selected revision before incorporation.
- [rcheevos client integration](https://github.com/RetroAchievements/rcheevos/wiki/rc_client-integration), [libretro memory monitoring](https://docs.libretro.com/guides/memorymonitoring/), and [RetroAchievements hardcore requirements](https://docs.retroachievements.org/general/hardcore-compliance-requirements.html) — future achievement integration boundaries and qualification requirements, not a statement that Pinch64 is supported or approved.
- [Mooneye test suite](https://github.com/Gekkio/mooneye-test-suite) — hardware-test provenance and result conventions.
- [GateBoy/LogicBoy](https://github.com/aappleby/metroboy) — reference-model comparison and its limits.
- [Kani](https://model-checking.github.io/kani/), [Alive2](https://github.com/AliveToolkit/alive2), and [Verilator](https://verilator.org/guide/latest/overview.html) — bounded verification and independent component models.
- [Libretro core development](https://docs.libretro.com/development/cores/developing-cores/) and [Vulkan interface](https://github.com/libretro/RetroArch/blob/master/libretro-common/include/libretro_vulkan.h) — frontend contracts.
- [RetroArch preemptive frames](https://www.libretro.com/index.php/retroarch-1-15-0-release/) — an optional latency strategy.
- [n64brew/libdragon](https://github.com/n64brew/libdragon) — current community repository for a homebrew SDK, tests, and examples. The older DragonMinded repository was observed archived during this review; resolve current upstream and pin the chosen revision when establishing the diagnostic build.
- [CEN64](https://github.com/n64dev/cen64), [ares](https://github.com/ares-emulator/ares), and [MiSTer N64](https://github.com/MiSTer-devel/N64_MiSTer) — additional N64 implementations and comparison material.
- [Gopher64](https://github.com/gopher64/gopher64) — an existing Rust N64 emulator and relevant comparison point; do not claim Rust alone is novel or submit contributions contrary to its contribution policy.
- [RustyN64](https://github.com/doublegate/RustyN64) — another existing Rust N64 project with relevant explicit-state and developer-tooling work. Its published status is project-reported evidence, not a qualification run performed for this plan.
- [Super Mario 64 matching decompilation](https://github.com/n64decomp/sm64) — investigation material for an initial retail gameplay target; the emulator still executes the user's image normally.
- [paraLLEl-RDP license](https://github.com/Themaister/parallel-rdp/blob/master/LICENSE) and [paraLLEl-RSP license](https://github.com/libretro/parallel-rsp/blob/master/LICENSE) — starting points for per-revision dependency/license review, not substitutes for checking incorporated files and transitive components.

### N64 player experience and comparator selection

December 8, 2026 source and issue review. Use reports to pick reproducible
scenarios. Issue state alone does not show a fix, and issue counts do not
measure prevalence. Pin the build and frontend when reproducing a report or
making a comparison. These observations do not qualify Pinch64 or a comparator.

| Project | Established approach and remaining questions |
| --- | --- |
| Gopher64 and simple64 | Gopher64 already ships default mappings, integrated presentation, packages, rollback and achievements. Flathub's simple64 package is end-of-life and redirects to Gopher64. Use simple64 as a historical Mupen-based baseline, and simple64X for a current fork's controller/Pak workflows. Gopher64's reported device-specific controller assignment and Transfer Pak commit issues motivate reconnect and interruption tests. The closed GoldenEye audio report concerns Android at 2× and records no general fix. [Gopher64 v1.2.4](https://github.com/gopher64/gopher64/releases/tag/v1.2.4) · [simple64 packaging](https://github.com/flathub/io.github.simple64.simple64/blob/master/flathub.json) · [simple64X](https://github.com/GamesExObscura/simple64X) · [Controller](https://github.com/gopher64/gopher64/issues/1282) · [Transfer Pak](https://github.com/gopher64/gopher64/issues/1442) · [Audio](https://github.com/gopher64/gopher64/issues/1468) |
| ares | A strong accuracy/guest-behavior comparator with scoped compatibility observations. DK64's old report mixes a surviving demo timing question with a new-game softlock the reporter later could no longer reproduce. A closed graphics case reports success with a newer driver. Use these as scene and host-selection evidence. [N64 compatibility](https://ares-emu.net/compatibility/nintendo-nintendo-64) · [DK64](https://github.com/ares-emulator/ares/issues/1652) · [Driver follow-up](https://github.com/ares-emulator/ares/issues/2205) |
| Mupen64Plus, Project64 and RMG | Mupen64Plus exposes composable core/plugins and netplay. Project64 offers GLideN64, software Angrylion and Vulkan paraLLEl paths. RMG wraps a Mupen stack with a standalone frontend and netplay. Assess normal packaged defaults before measuring choice burden. Project64's accented-path plugin report cites a nightly fix. RMG's fullscreen stutter/audio, port reassignment and multiple-Pak reports are configuration-specific test leads. [Mupen64Plus core](https://github.com/mupen64plus/mupen64plus-core) · [Project64](https://github.com/project64/project64) · [Nightly fix](https://github.com/project64/project64/issues/2504) · [RMG v0.9.1](https://github.com/Rosalie241/RMG/releases/tag/v0.9.1) · [Pacing](https://github.com/Rosalie241/RMG/issues/519) · [Ports](https://github.com/Rosalie241/RMG/issues/329) · [Paks](https://github.com/Rosalie241/RMG/issues/499) |
| paraLLEl-RDP, Angrylion and GLideN64 | Vulkan compute makes low-level RDP rendering practical on suitable GPUs. Reuse its conformance tools and Angrylion comparisons. Native software rendering is useful for focused reference work. GLideN64 offers an established enhancement/compatibility path with settings and game-specific behavior. Its Jet Force Gemini crosshair issue has a linked fix, while native memory-coverage work shows why a plausible image can hide incorrect guest state. Compare actual native results, GPU resources/sync and first-use cost before considering another renderer. [paraLLEl-RDP](https://github.com/Themaister/parallel-rdp) · [Angrylion-Plus](https://github.com/ata4/angrylion-rdp-plus) · [GLideN64 settings](https://github.com/gonetz/GLideN64/wiki/Game-specific-settings) · [Crosshair fix](https://github.com/gonetz/GLideN64/issues/2653) · [Coverage](https://github.com/gonetz/GLideN64/issues/2982) |
| Libretro cores | Mupen64Plus-Next and ParaLLEl N64 expose established ways to select backends and use frontend features. The frontend and core version, renderer and options are integral to a reproduction. Reported OoT stalls and threaded-video input/state failures motivate first-use and lifecycle checks with real RetroArch. Compare the declared supported paths without duplicating the frontend's limiter, save writer or presentation policy. [Mupen64Plus-Next](https://docs.libretro.com/library/mupen64plus/) · [ParaLLEl N64](https://docs.libretro.com/library/parallel_n64/) · [Stall](https://github.com/libretro/mupen64plus-libretro-nx/issues/665) · [Threaded video](https://github.com/libretro/mupen64plus-libretro-nx/issues/677) |
| N64Recomp, decompilations and native ports | Matching source can locate a guest workload and independently explain observed behavior. N64Recomp and Zelda64Recomp show the responsiveness and presentation possible for selected releases with recovered program information and a native runtime. They are useful product comparisons for those games. Their content/setup, runtime and enhancement choices differ from emulating an arbitrary cartridge. Measure D21 candidates against equivalent guest execution before claiming a throughput or startup gain. [N64Recomp](https://github.com/N64Recomp/N64Recomp) · [Zelda64Recomp](https://github.com/Zelda64Recomp/Zelda64Recomp) · [OoT source](https://github.com/zeldaret/oot) · [MM source](https://github.com/zeldaret/mm) |

Pinch64's target is to make dependable defaults repeatable across standalone and
libretro with one guest contract and scoped, comparable evidence. Existing
emulators already supply many individual features. Judge the improvement using
M5-03 and M5-04 results for the settings a player needs, continuity of play,
progress protection, responsiveness and recovery.
