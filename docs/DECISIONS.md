# Decisions

This guide owns the current architectural decisions, their rationale and
delivery boundaries. The [implementation plan](IMPLEMENTATION_PLAN.md) owns
scope, sequencing and acceptance. GitHub issues and the
[Project](https://github.com/users/boburning/projects/3) track implementation
and evidence; an approved decision does not establish delivered support.

**Approved** means an accepted contract or starting implementation choice, which
may be replaced when evidence justifies it; it is not a permanent public API.
**Proposed** recommendations from the agent-development review have not become
individually finalized APIs.
**Experiments** require a concrete question and an adopt, narrow, defer or reject
result; they are not an obligation to ship every candidate.

## Register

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
| D10 | Cranelift as the first CPU native backend | Approved starting choice. The exact machine's path built on it is [removed](EXECUTION_STRATEGY.md#native-cpu-speed-measured-and-removed). Cranelift compiles RSP blocks and the Fast engine's [busy CPU functions](ARCHITECTURE.md#compiled-cpu-functions) | Measure integrated correctness, reconstruction, execution/compilation cost, memory and host behavior. Compare another backend only to resolve a concrete limitation or question. |
| D11 | Complementary optimizing backend; LLVM and MLIR remain conditional | Conditional experiment | For a measured compiler limitation, compare representative CPU regions or selected RSP workloads under the same guest effects and continuation. LLVM AOT/ORC is a candidate; MLIR needs its own representation or transformation benefit. Neither is a prerequisite to AOT or a universal runtime dependency. |
| D12 | Copy-and-patch compilation | Conditional experiment | Investigate if compilation latency or compiler footprint is a demonstrated problem. |
| D13 | Slint product frontend with a Slint-independent Rust player library and narrow presentation adapter | Owner approved December 18, 2026 | [Desktop cutover and acceptance](#d13-frontend-delivery-boundaries) completed under #370. Android has separate platform acceptance. [Frontend direction](FRONTEND.md) |
| D14 | Thin libretro adapter using the same core | Approved | Exercise lifecycle, execution, serialization, input, audio/video and graphics negotiation early. |
| D15 | Solver-assisted checks for selected transformations | Conditional experiment | Use bounded arithmetic/vector proofs where they resolve a real uncertainty; do not require a proof framework before useful execution or invoke a solver during ordinary play. |
| D16 | CPU rendering alongside GPU rendering | Experiment | Adopt only if reduced readback/state costs outweigh duplicated computation on measured workloads. |
| D17 | Parallel guest execution | Later experiment | Start with deterministic ordering; add overlap only when dependencies and equivalence are established. |
| D18 | Evaluate paraLLEl-RSP against our execution/state contracts | Approved for M2-03: comparator | Retain it as a comparator while accelerating our reference implementation. On a scalar probe program, the [bounded integration spike](DEPENDENCIES.md#bounded-integration-spike) showed that a small local patch can supply an exact retirement budget, a pending delay slot at the stop and pointer-free restore. It also found that upstream resolves a conditional branch in an unconditional jump's delay slot differently by code position. M3-01 reconsiders integration only if measured audio or graphics microcode needs more than the Pinch64 path provides. |
| D19 | Pinch64; public project; GPL-3.0-or-later original code | Approved | Keep exact dependency provenance and third-party terms. Review the files and revisions actually incorporated. Use the identity conventions in [AGENTS.md](../AGENTS.md). |
| D20 | Structured, reproducible agent investigation tools | Approved staged scope; detailed APIs open | M2-07 owns local session control, observations and reproducible failures; existing M4/M5 owners qualify their integrations. Reuse delivered cases/input tools. Stage richer divergence and reduction by demonstrated usefulness. [Delivery map](AGENT_TESTING.md). |
| D21 | Optional persistent compilation and AOT over the same N64 machine | Approved architecture and staged roadmap | Interpreter, IR, JIT, and cached/precompiled code obey one guest-state, time, memory, and device contract. Start with qualified demand compilation, then evaluate persistent reuse and known-code preparation. Missing compiled coverage returns safely to ordinary execution. M6-01/02 retain broader analysis and native delivery; D29/D30 define their early research entry points and runtime ownership. |
| D22 | Automatic performance and quality control outside the guest machine | Approved architecture and staged roadmap | Preserve canonical state and intended guest timing; prioritize full-speed execution, healthy audio, presentation deadlines, and bounded latency before maximizing permitted quality. Use measured pressure, qualified backend-advertised controls, reversible trials, and slower recovery. No automatic guest clock/timing/accuracy changes or execution-runtime switching. Live resolution requires state/history and transition-cost qualification; otherwise select it at startup. Local hints, session adjustments, and manual preferences remain distinct. |
| D23 | Engineering tradeoffs, default experience, and development targets | Approved policy | Preserve data/safety and one guest-fidelity contract, kept by the exact machine ([D34](#d34-delivery-boundaries) lets the first beta's default runtime declare coarser timing); target sustained native-resolution 1× play, stable audio/delivery and low added latency before optional quality. Choose measured, maintainable implementations and bounded resource costs. Applicable local/cloud execution evidence supports routine work without owner-PC access; the PC remains the hardware-specific product/performance reference and other-device claims stay separately scoped. Apply the [accepted defaults](ARCHITECTURE.md#engineering-tradeoffs), [host evidence boundaries](TESTING.md#current-host-verification-scope), and [decision authority](DEVELOPMENT.md#resolving-tradeoffs). |
| D24 | First-class multiplayer on one deterministic machine | Approved for staged delivery | Qualify local play on the existing release path. Use frontend-owned libretro input synchronization as the early online route when qualified. Stage standalone rollback, connectivity and recovery in M6. Keep original console networking under hardware expansion. [Multiplayer contract](MULTIPLAYER.md) |
| D25 | Documented N64 peripherals through the shared machine | Approved objective and staged roadmap | Qualify observed guest behavior by game mode at its bus and observation boundary, with explicit media/state and host commit boundaries. Default to evidence-based hardware selection through one shared resolver within the declared beta scope. Keep host capabilities and external effects separate. |
| D26 | Player-owned progress, effective content identity and staged product integration | Approved architecture and roadmap | Keep direct open, one save owner and one deterministic machine. Qualify host trust boundaries and integrations in the existing stages. [Product roadmap](PRODUCT_ROADMAP.md) |
| D27 | Evidence-based automatic player decisions | Approved product principle and staged roadmap | Keep normal play approachable and offline. Derive and explain effective settings from the applicable owner, capability, user intent and qualified evidence. Protect progress through failure and expose meaningful override and recovery. Reuse D22 and D24–D26, preserve beta scope, and qualify claims at the affected adapter. [Automation contract](ARCHITECTURE.md#automatic-player-decisions) |
| D28 | Common enhancements through qualified presentation and opt-in game changes | Approved staged roadmap; implementation unqualified | Reuse existing resolution, pacing, input and progress owners. M6-20 owns visual enhancements; M6-25 owns scoped game changes and cheats, using M6-19 when content is patched. Preserve native defaults, frontend ownership and beta gates. [Scope and acceptance](ENHANCEMENTS.md) |
| D29 | [Generalized whole-game execution](#d29-delivery-boundaries) | Approved long-term objective | Automatic preparation and mixed execution from original ROMs, without requiring symbols or per-game ports from players. Developer-maintained adaptations through shared machinery are [legitimate](#january-1-2027-maintained-adaptations). A transfer claim needs a frozen test. Account separately for manual facts and behavioral patches. Complete compiled-only conversion remains unproved and outside beta gates. |
| D30 | [Native specialization, services and prepared runtimes](#d30-delivery-boundaries) | Experiments and adoption conditions | Retain E17/E18 findings. Shared-machine substitutions require ordinary guest continuation with substitutions disabled. A separate runtime must qualify its own contract. [E20](IMPLEMENTATION_PLAN.md#december-22-status) was superseded. [D34](#d34-delivery-boundaries) separately adopts the base runtime. |
| D31 | Persistent machine snapshots in the core, bound to one core build or, for the player's own states and ordinary libretro loads, one layout | Approved; first use libretro cartridge states ([#13](https://github.com/boburning/pinch64/issues/13)), then the desktop player's kept state ([#1853](https://github.com/boburning/pinch64/issues/1853)). Amended December 26, 2026 for states after an update ([#2082](https://github.com/boburning/pinch64/issues/2082)) and December 27 for libretro ([#2236](https://github.com/boburning/pinch64/issues/2236)) | The core owns snapshot contents, so it owns their bytes: Serde derives on the snapshot types and Postcard (`alloc` only) encode every field, so new state is persisted without hand-written codecs. The layout follows the Rust types, so a fingerprint of the core sources and features rejects states from any other build instead of claiming cross-version compatibility. The standalone player, and libretro when the frontend reports an ordinary load, also load a state from another build when a second fingerprint, of the definitions that decide the layout, is the same: most updates change the core but not what a state holds. That is best effort for one person's own files and no promise ([boundaries](#d31-delivery-boundaries)). The derived layout is the stated exception to the explicit-encoding rule in [Architecture](ARCHITECTURE.md). Cartridge, PIF and Game Boy ROMs are named by digest, not copied. Decoding checks parts and sizes against the restoring machine and trusts values inside them to come from an encoder of the same layout. Revisit with a versioned schema when states must survive every update or come from untrusted peers. |
| D32 | The first PC beta renders at fixed native 1× by default without automatic quality | Approved by the owner, December 18, 2026, and amended December 26, 2026 | Native 1× is the only qualified scale, so Auto has no eligible control. The standalone player may offer a fixed 2× launch, off by default. The beta reports the effective setting and when no setting can help ([#1425](https://github.com/boburning/pinch64/pull/1425)). The automatic controller and its Auto versus fixed comparison move to M6-27 ([#1520](https://github.com/boburning/pinch64/issues/1520)). Revisit when a higher scale or live control qualifies. [Boundaries](#d32-delivery-boundaries) |
| D33 | [Per-game native builds](#d33-delivery-boundaries) | Native execution is the commitment. Per-game native builds are research since December 31 | Phase A missed its cost gate. On December 31 the owner made automatic compilation in the Fast engine the [current main route](#december-31-automatic-compilation-is-the-current-main-route) and deferred routine expansion of the CPU-only prepared-build catalogue. The [hand-picked catalogue](#december-27-catalogue-scope) and its [speed and cost rules](#december-28-speed-direction-for-native-builds) remain for research on prepared builds. [One replaced-service experiment](#december-29-one-replaced-service-experiment) has a bounded exception. No product adoption here. |
| D34 | The first PC beta's standalone player runs games on the base runtime by default | Default approved by the owner, December 28, 2026. Simplified the same day by the project, to which the owner left that choice. Amended December 29 for bounded accurate-machine performance work and December 30 for rooms and the Android game activity. On in `main` for previews ([#2304](https://github.com/boburning/pinch64/issues/2304)). The beta also needs its [own conditions](#condition-for-switching-it-on). The conditions are the project's policy | Games run faster from the first start. A fault reaches every player, so a wider check of games comes before the beta. The player has no engine setting. The libretro core has one, with the same default on x86-64 since December 29. The exact machine stays the reference, and runs what the runtime doesn't cover, such as network play other than rooms. #4 owns the runtime and #15 the qualified release. [Boundaries](#d34-delivery-boundaries) |
| D35 | Standing authority to explore; adoption stays a separate decision | Approved by the owner, December 29, 2026 ([record](https://github.com/boburning/pinch64/issues/2430#issuecomment-8203616231)). Amended December 30, 2026 with the landing rule ([record](https://github.com/boburning/pinch64/issues/2430#issuecomment-8204304082)) and seven clarifications ([record](https://github.com/boburning/pinch64/issues/2430#issuecomment-8206833273)), by removing the limit on the number of open explorations ([record](https://github.com/boburning/pinch64/issues/2546#issuecomment-8229852033)), and by replacing the limit of 36 hours with a checkpoint at every 12 ([record](https://github.com/boburning/pinch64/issues/2546#issuecomment-8230213979)) | Isolated, unmerged and budgeted exploration under a ranked objective needs a statement of intent and no decision for each experiment. A verified result may land in `main` switched off, through review. What a player runs, what is adopted and what is claimed as verified keep their existing authority. Reviewed after five explorations. [Boundaries](#d35-delivery-boundaries) |

The project does not commit to shipping Cranelift, LLVM, a custom optimizing
emitter and copy-and-patch simultaneously. A small direct-emission kernel can
be a useful comparison without becoming a permanent full backend.

The December 11 [comparative engineering review](ECOSYSTEM.md#comparative-engineering-findings)
reaffirms D01/D03–D07, D10, D13/D14, D18 and D21/D29/D30. Mature emulators
support shared semantic facts, exact exits, explicit code lifetime and measured
host boundaries; their different scheduling assumptions are not a substitute
for N64 evidence. Local sustained-runtime failures keep the tested broader
graphics designs deferred. Gopher64 comparison and conditional RSP SIMD work
refine existing owners in the [follow-through plan](IMPLEMENTATION_PLAN.md#comparative-engineering-follow-through).
This revalidation adds no backend, runtime, universal effect abstraction or beta
prerequisite. Existing alternatives remain open when new evidence warrants them.

## D13 frontend delivery boundaries

The December 18, 2026 owner decision selects the [Slint big-bang migration](SLINT_MIGRATION.md),
superseding the December 9 Qt direction and December 14 retain-Qt checkpoint.
The [Rust player service](../crates/pinch64-player/README.md) owns commands,
observations, lifetime and recovery. The [Slint frontend](../crates/pinch64-slint/README.md)
owns the executable, native input and dialogs, and presentation. SDL3
desktop and Kotlin Android diagnostics retain their roles.

[M4-09 / #370](https://github.com/boburning/pinch64/issues/370) delivered
the single desktop cutover in [#1577](https://github.com/boburning/pinch64/pull/1577).
Keep the application C ABI, active Qt application and delivery wiring retired
together. Preserve historical behavior and evidence. Keep the
[W0–W6 plan](SLINT_MIGRATION.md#5-work-packages-and-execution-order) and the
[completion record](https://github.com/boburning/pinch64/issues/370#issuecomment-7881362762)
for [A01–A20](SLINT_MIGRATION.md#6-final-acceptance-matrix). Release acceptance
remains separate.

M5-05 owns packages/source/notices, including historical Qt source obligations.
M4-05 owns later Android acceptance of the shared Rust/Slint direction, with its
own native lifecycle/storage/input requirements. Android/macOS and direct GPU
image sharing do not become desktop migration gates. The
[frontend checkpoint](FRONTEND.md#decision-checkpoint) and
[qualification record](TESTING.md#frontend-integration-qualification) distinguish
approved direction from implementation and measured results.

## D20 delivery boundaries

The December 9, 2026 owner request makes the [agent-control and testing scope](AGENT_TESTING.md)
explicit roadmap work. [M2-07 #454](https://github.com/boburning/pinch64/issues/454)
starts on accepted diagnostic contracts and runnable session slices. Existing
M4/M5 owners retain controller, persistence, frontend, output, platform and
release qualification. Reuse current cases, four-port scripts/recordings, SDL
virtual devices and the Linux uinput verifier; do not reopen closed M0/M1 work.

Detailed APIs and transport remain implementation choices. Basic cold-start
control/reproduction can ship before renderer-backed checkpoints, richer reducers
or optional M6 products. Keep automation outside canonical guest state, scoped
to local opt-in use, with no toolkit replacement, mandatory MCP service, recurring
test matrix or implicit physical-device qualification.

## D21 delivery boundaries

The shared lowering, scheduler and lifetime requirements here govern compilation
that preserves the ordinary machine contract. M3-08/09 retain that scope. A D30
prepared-runtime experiment declares its own execution and artifact boundaries;
its initial preparation belongs to M6-01/02, not implicitly to M3-08/09.

| Stage | Work packages | Evidence boundary |
| --- | --- | --- |
| Common contracts | M0-02 | Define exits, state and unfinished operations for the implemented diagnostic subset. |
| Demand JIT and safe lifetime | M3-02/M3-03 | Actual native execution, correct observations, visibility and transitions on the qualified PC backend; AArch64 native qualification proceeds separately when available. |
| Persistent reuse | M3-08 / E12 | Optional late-M3 evaluation after safe lifetime; validate artifacts and measure cold/warm benefit. |
| Preparation of known code | M3-09 / E14 | Optional after relevant safe lifetime. In-memory preparation does not wait for a persistent-cache decision; include adopted reuse in the comparison when available. Measure local observed code first, then the incremental value of exact-revision hints. |
| Broader static discovery | M6-01 / E15 | Start useful diagnostic/offline analysis on runnable slices; execution experiments consume the relevant compiler and code-lifetime behavior. Qualify later product claims on their actual host/runtime. |
| Native specialization, services and prepared runtimes | M6-02 with M6-01 | [D30](#d30-delivery-boundaries) retains adoption conditions. Follow the [native-build order](IMPLEMENTATION_PLAN.md#december-23-status) after E20 and Phase A. Research need not wait for whole-M5 completion, a production JIT speedup or cache adoption. |

Portable state cannot depend on generated host code. ROM identity alone does not validate a translation: guest-visible instructions, mapping/mode, target features and compiler/contract identity matter. A service-replacing native-port runtime does not automatically inherit snapshots, deterministic replay, rewind or libretro support. Persistent caching and preparation can be deferred without blocking M3 or beta.

Reuse research through established diagnostic, loader and compilation boundaries.
Use external metadata as scoped evidence and preparation hints, with local
validation against the observed guest instruction view. Avoid a separate
knowledge runtime. A negative persistent-code result can still leave a viable
in-memory preparation path through the same scheduler and compiler. Broad
recognition, profile-guided compilation and enhancements remain qualified
experiments. See the [ecosystem strategy](ECOSYSTEM.md).

## D22 delivery boundaries

M0-02 defines the guest/host measurement seam. M3-04/M3-05 and E16 establish available controls, state/history preservation and transition costs; M3-07 measures attributable costs. M4-04 supplies pacing and audio/deadline observations before the shared policy is implemented. Under D32 the first beta ships without it: M4-08 delivers the fixed native setting and M6-27 implements the policy later. M4-05/M4-06 integrate Android/libretro, and M5-04 qualifies sustained behavior.

Live resolution changes remain conditional on renderer evidence. A fixed-scale or launch-only configuration is a valid baseline. Automatic mode cannot change guest clocks, timing/accuracy, required graphics behavior, or execution runtime. It separates temporary settings and learned hints from manual preferences, respects frontend ownership, and explains insufficient resources. It neither requires optional D21 caching nor adds another renderer/compiler prerequisite.

Any future automatic runtime selection at launch needs a separate product
decision covering content, features, progress and recovery. It is not D22 quality
control; experimental native sessions are selected explicitly. [D34](#d34-delivery-boundaries) is that decision
for the first beta's base runtime.

## D23 delivery boundaries

The accepted [engineering tradeoffs](ARCHITECTURE.md#engineering-tradeoffs) define
priorities, baseline experience, resources and implementation defaults. The
[development-target policy](TESTING.md#development-targets-and-release-qualification)
assigns concrete host roles and separates targets from measured support claims;
the [tradeoff workflow](DEVELOPMENT.md#resolving-tradeoffs) defines delegated choices
and changes that require an owner decision.

The owner's clarification keeps the PC as the current hardware-specific product
and performance reference without requiring PC access for routine development,
review, or merge. Capable authorized local/cloud runners can supply applicable
build and execution evidence. The owned Steam Deck and owner-reported Xiaomi phones are
optional test resources; the [host inventory](TESTING.md#development-targets-and-release-qualification)
records their unverified scope. H700/RK3566 and other unowned devices remain
future candidates. This replaces earlier additional-device milestone gates,
including M1 replay dependencies, dual-host M3 qualification, and first-beta
ARM64/Android prerequisites. Preserve early portable design and suitable
build/execution checks; record untested host claims as unverified and let relevant
qualified behavior for the PC path satisfy downstream
dependencies. See [current host verification scope](TESTING.md#current-host-verification-scope).

The December 7, 2026 clarification also records
[Android development on the PC](TESTING.md#optional-android-development-on-the-pc)
as an optional roadmap route. Android Studio/AVD setup or success is not a new
requirement; it may be deferred without blocking the current PC path. AVD, build,
and optional phone evidence retain their actual scope.

The approved [portable local/cloud workflow](DEVELOPMENT.md#portable-local-and-cloud-development)
keeps one shared agent policy and repository-owned setup/commands. M0 proves a
fresh cloud checkout and headless build, then actual public diagnostic execution,
restoration, and a deliberately mismatched expectation as the existing packages
implement those behaviors. Provider-specific capabilities and delivery tools do
not waive review, required checks, or the scope of hardware evidence. No new work
package, provider matrix, paid capacity, or implemented runtime is implied.

The December 7, 2026 [limits and change-boundary policy](ARCHITECTURE.md#limits-and-change-boundaries)
keeps host resource choices and upstream representations from becoming accidental
guest, persisted-format or public-interface constraints. It preserves actual
hardware/protocol and protective bounds, requires explicit exhaustion and
compatibility behavior when introduced, and stages checks in the existing work
packages. It does not authorize unbounded resources, speculative abstraction,
new support promises or perpetual pre-release snapshot compatibility.

M3-07 applies tradeoffs to integrated PC costs; M4-04 chooses sustainable buffering
and latency margins; the first beta renders at fixed native 1× by default (D32) and M6-27 later applies conservative qualified Auto defaults; M5-04
qualifies sustained results for the actual release scope. The 40 work-package IDs present when D23 was accepted
and D21/D22 mechanism ordering were retained. Later Android product qualification
stays separate. Policy acceptance does not imply implemented capability.

## D24 delivery boundaries

Put four-port local play on the existing M4/M5 release path. Qualify
frontend-owned input-sync netplay in M4-06 when relevant restore and adapter
behavior is ready. Track standalone sessions as the M6-03 through M6-05
workstream. Treat authentic communications under M6-06 hardware expansion.
Keep all session and networking policies outside the single guest machine.
[Multiplayer delivery contract](MULTIPLAYER.md) ·
[Evidence and candidate dispositions](MULTIPLAYER_RESEARCH.md)

## D25 delivery boundaries

The [peripheral architecture](ARCHITECTURE.md#peripheral-state-and-host-boundaries)
applies D01, D05, D14 and D23 to independent ports and devices, recorded
observations, removable media and committed output. Reuse an existing
controller or accessory model when guest-observable operations agree. Retain
specialized inputs and capabilities at host boundaries. Introduce a distinct
guest device for distinct observed behavior.

Staged support separates virtual devices, host controls, media interchange,
physical device access and historical service research. This keeps original
media recoverable, ordinary play offline and state portable where qualified.
A proven unsafe speculative or non-rewindable path restricts that feature on
the affected session. [M6](IMPLEMENTATION_PLAN.md#m6--enhancement-and-hardware-expansion)
stages expanded device families, with native 64DD reference and product work
having different acceptance. The [inventory](PERIPHERALS.md) records source
confidence, and [testing](TESTING.md#peripheral-qualification) owns support claims.

M4-01 owns the [automatic hardware configuration contract](ARCHITECTURE.md#automatic-hardware-configuration)
and one normalized-identity launch policy for all adapters. The first PC beta
requires that default experience for its declared cartridge, memory, controller
and standard Pak paths. Preserve user overrides, progress and deterministic
continuation. M2 owns boot/device behavior and the existing M6 packages add
qualified capabilities to the same resolver. The [hardware research](HARDWARE_RESEARCH.md)
records evidence and open questions.

## D26 delivery boundaries

Maintain one effective content identity, one persistence owner per adapter and
one deterministic session contract. An optional library or metadata lookup
cannot become a prerequisite for opening content. Use the [host contracts](ARCHITECTURE.md#content-progress-and-external-consumers)
and [trust model](ARCHITECTURE.md#untrusted-inputs-and-recoverable-failures) for
durable progress, shareable workflows and externally controlled inputs.

The existing M4/M5 packages apply the contract to the claimed PC player
journey, compatibility record and release. M6-18 through M6-24 stage
expansion with independent acceptance. Use the [product roadmap](PRODUCT_ROADMAP.md)
for delivery choices and the conditions for reconsidering deferred features.
No optional dependency or new platform is required for the first beta.

The December 9, 2026 [production artwork direction](ARTWORK.md) extends M6-19
within this boundary. Start with local images and a qualified libretro pilot;
prefer SteamGridDB for later richer art and add other sources only for measured
gaps. Keep provider mappings, cache and explicit selections in Rust host
services, with Slint consuming local results under D13. Source access and distribution
rights must qualify; neither confidential client credentials nor a mandatory
hosted proxy belongs in the baseline. Library, artwork and patch slices remain
independent, with no change to effective content or save ownership.

## D27 delivery boundaries

Use the [automatic player decisions contract](ARCHITECTURE.md#automatic-player-decisions)
for authority, lifecycle and progress. D22 remains the single shared performance
policy. D25 owns guest hardware requirements. D26 owns effective content and
persistence identity. D24 owns session agreement and confirmed multiplayer
effects. Each adapter reports its effective behavior within its authority.

M3 measures and qualifies controls. M4 sharpens existing configuration, input,
persistence, pacing and player workflows. M5 records outcome, comparator and
release evidence. Optional library, migration, enhancements, connectivity and
other expansion stay with their existing M6 packages. Source leads and
reconsideration criteria are in the [Joey64 audit](JOEY64_RESEARCH.md).

## D28 delivery boundaries

The December 9, 2026 owner approval makes the [enhancement delivery map](ENHANCEMENTS.md#delivery-map)
explicit staged work. Existing M3/M4 owners retain correct geometry, supported
game-native widescreen, resolution, pacing, input and progress. Optional display
preferences and speed controls add no mandatory beta gate. M6-20 stages visual
enhancements and capture; M6-19 supplies exact-content patch preparation; new
[M6-25 #499](https://github.com/boburning/pinch64/issues/499) owns scoped opt-in
widescreen/FPS/control modifications and cheats. Broad coverage and catalogs
remain later work, and renderer adoption does not qualify an enhancement.

Keep original play available, D22 within its existing guest-preserving controls,
and libretro presentation under frontend ownership. Scope feature identity,
restore, replay, persistence and session restrictions to the actual behavior.
The [per-feature qualification](ENHANCEMENTS.md#qualification-and-completion)
distinguishes roadmap approval from implemented support and lets independently
qualified slices ship without waiting for every optional enhancement.

## D29 delivery boundaries

The December 10, 2026 shared-execution direction and December 13 whole-game
initiative establish increasingly automated analysis, recompilation and native
execution of original ROMs. [D33](#d33-delivery-boundaries) superseded
the December 20 sequence of prepared gameplay followed by frozen transfer.
See the [outcomes and delivery order](IMPLEMENTATION_PLAN.md#december-23-status).
The long-term objective and transfer-claim requirements below remain in force.
Static, dynamic and hybrid
compilation, interpretation and native services remain techniques to evaluate.
Retain the ordinary Rust machine, separate CPU/RSP semantics, Cranelift starting
choice, paraLLEl-RDP and the Slint product. A bounded D30 experiment may adopt or
adapt established translator/runtime components without using the current
Cranelift hot path. Pinch64 owns the integrated contracts; the experiment does
not select another permanent production compiler or runtime.

The long-term product is one original-ROM application with shared preparation,
program knowledge and suitable product services. Qualified execution contracts
may use different live layouts and schedulers. Evidence must decide whether
production implementations coexist, converge or retire; two permanent engines,
one universal IR and a general plugin framework are not prerequisites. Earlier
negative results constrain the measured designs, not every faithful native
implementation.

Players must not need to supply symbols, source or manual annotations, or manage
separate per-game ports. Validated imported, shipped, inferred and
execution-learned facts may assist preparation. Record provenance, applicability,
manual work and revalidation cost separately from title-specific behavioral
patches. Known exact-revision information may bootstrap an integration control;
that result alone does not demonstrate automatic preparation. Missing or rejected
optional knowledge preserves ordinary supported launch; any fallback within an
active native session must obey that runtime's declared contract.

Use recovered symbols, sections, load lifetimes and observed execution first for
a concrete diagnostic or compiler consumer. Descriptive evidence does not
authorize a code replacement. Validate executable candidates against the current
guest instruction view and give behavioral substitutions their own D30 evidence.
Start with small local records and existing diagnostic/import boundaries. Add a
durable format or shared analysis service only for a demonstrated consumer;
neither a general decompiler nor a metadata server is an initial requirement.

The [execution strategy assessment](EXECUTION_STRATEGY.md) distinguishes practical
mixed execution, reusable preparation, runtime-compilation-free execution and
closed compiled execution. Its capability levels require scoped evidence;
observed native coverage is not complete discovery. Optional local native packages
remain a later D30 product with explicit runtime and distribution requirements.
Cranelift remains the first backend and already supports AOT; another compiler
must demonstrate a useful net benefit. Qualified strategy selection inside one
machine contract is distinct from D22's prohibited automatic runtime replacement.

Within the ordinary machine, demand JIT, preparation and broader translated
regions share semantic lowering and code lifetime. Separate runtimes can share
validated knowledge, diagnostics, tests and suitable application services without
sharing live execution layout, helper boundaries or scheduling. Research succeeds
when fixes, knowledge or mechanisms transfer: freeze the runtime, translator
changes, integration bridge, generic recognizers and preparation implementation
before a withheld workload. Record allowed per-game facts, behavioral patches,
rejected near matches and revision/compiler/timing revalidation cost. A shared
implementation change after the freeze requires a new holdout for a transfer claim.
Native findings must improve shared analysis, compilation, machine behavior or
regressions, and machine observations must improve native preparation or diagnosis.

The [delivery sequence](IMPLEMENTATION_PLAN.md#unified-execution-delivery) retains
M0–M6 and current owners. Product input, saves, pacing, the Slint player and libretro
advance alongside research. Optional analysis/cache/native outcomes do not change
beta scope, D23 host qualification, D22 quality authority or offline operation.

### January 1, 2027: maintained adaptations

On January 1, 2027 the owner clarified, as [recorded on #4](https://github.com/boburning/pinch64/issues/4#issuecomment-8287105374):

- **A hybrid is an acceptable successful end state.** Developer-maintained adaptations, including
  title- and revision-specific ones, are legitimate ways to deliver useful capabilities through
  shared machinery. Reusable understanding and the game-catalog goal stay the aim. The player's
  side is as stated above: supply the ROM and play, without managing annotations or separate ports.
- **Publication follows the content.** When a proposed adaptation contains material that
  [D33's publication rule](#d33-delivery-boundaries) restricts, its publication must be resolved
  before it ships. An adaptation is not automatically such an artifact. An authored shared fix,
  scoped integration knowledge, information derived privately on the user's machine and a
  distributed game-derived payload are different cases. Assess the actual content and
  provenance. This gives no blanket approval to publish restricted material, and the publication
  rule is not a general prohibition on maintained adaptations.
- **No proof of impossibility first.** An agent may use an adaptation when justified without
  proving that every general approach is impossible, and may later generalize or replace it.
- **Claims stay precise.** A result that required new title-specific code does not meet
  [G3](EXECUTION_STRATEGY.md#capability-levels). It can still be a useful product result and
  evidence that shared machinery reduces the work needed for another game. Record what was
  reused, what had to be added, and the material validation and maintenance work. The number
  of adaptations alone is neither a success threshold nor a limit.
- **Adoption.** Tradeoffs are addressed when there is a concrete candidate. If useful scoped
  delivery is held up by an existing condition, bring the evidence and the proposed change to
  the owner, and do not treat the condition as permanently unquestionable. A separate optimized
  execution contract remains available when a specific benefit justifies it and the supported
  behavior is understood.

Kept: reliable ordinary saves and progression, correctness within the declared scope, honest
applicability, a useful ordinary execution path, and visible counts of manual work and
maintenance.

This adds no experiment approval, no arbitrary limit and no requirement to demonstrate broad
transfer before every useful improvement. Unchanged by this note: [D33](#d33-delivery-boundaries)'s
publication rule, which has its [own amendment](#january-1-2027-publishing-technical-knowledge), [D30](#d30-delivery-boundaries)'s adoption conditions, beta scope and defaults. The
[product roadmap](PRODUCT_ROADMAP.md)'s row that leaves per-title default fidelity workarounds
unsupported is unchanged too: a fault in ordinary execution is still diagnosed as a defect.

### January 1, 2027: investment priority and release designation

The owner [authorized this change](https://github.com/boburning/pinch64/issues/2718)
to prioritize the long-term product. Native execution and reusable program
understanding remain the primary investment. Useful capabilities, consequential
learning, reuse and less repeated work across games are the outcomes; issue
closures and release-checklist completion do not substitute for them. The
[current investment direction](PRODUCT_ROADMAP.md#current-investment-priority)
and live issue priorities govern the next work, using the existing claims and
checkpoints. Supporting work earns its place through a concrete current consumer
or demonstrated failure. No scoring formula, fixed effort allocation or new
approval process is introduced.

Beta is retired as an active development objective. Continue qualified previews.
The owner may later nominate an actual build and its supported scope for beta,
judging its usefulness and dependability from the product and evidence then
available. No named enhancement, native result, transfer demonstration or other
precommitted differentiator unlocks that designation. In particular, smoother
motion under [#420](https://github.com/boburning/pinch64/issues/420) is no longer
a beta prerequisite. The [release criteria](IMPLEMENTATION_PLAN.md#11-beta-acceptance-criteria)
apply to a nominated candidate; they do not create an ongoing beta campaign or
restrict which authorized work may proceed.

This supersedes sequencing whose sole reason was being before or after beta.
Technical dependencies, explicit owner pauses and adoption authority remain.
Existing correctness, progress protection, review, CI, publication and feature or
default qualification still apply, including D32 and D34. Research may investigate
an uncertain benefit under the existing authority without first demonstrating it.
No compiler, renderer, runtime or experimental default is adopted by this decision.

## D30 delivery boundaries

Exploration that meets [D35](#d35-delivery-boundaries)'s conditions, and landing under its rule,
are governed by D35. The limits in this section govern what a player runs, what is adopted and
what is claimed as verified.

M6-02 retains the scoped findings from the shared-machine native routine (E17)
and authored native-service feasibility (E18). E20's
[delivery checkpoints](IMPLEMENTATION_PLAN.md#superseded-e20-checkpoints)
closed as superseded under [D33](#d33-delivery-boundaries). Neither
[candidate](IMPLEMENTATION_PLAN.md#december-22-status) passed them.
The ownership, continuation and adoption conditions below remain in force,
with their [evidence requirements](TESTING.md#prepared-native-gameplay-and-transfer).
They do not authorize a new experiment or product path. Entry to the earlier
E20 proof depended on the behavior it consumed, not a positive E17/E18 result,
all-M2/all-M5 closure, optional persistence, whole-game support or a production
JIT speedup. Existing fixtures needed only the additional cases the candidate used.

A specialization must refuse unsupported cases before effects and preserve
aliasing, faults, relevant flags, memory observers, timing and debug boundaries.
Where an operation spans observations, qualify smaller portions or resumable
execution. Compare the best ordinary compiled implementation, an improved
compiled form and the native equivalent, including guards and reconstruction.

The service experiment uses an authored guest baseline, independent expected
blocking/wake/order behavior, translated callbacks, one supported dynamic-code
or indirect-call boundary, and a second independently built fixture. Shared
machine ownership requires materializing ordinary guest state at every exposed
stop, event, yield and restore boundary. Reference/IR must continue with native
artifacts and substitutions disabled, including pending timers, queues and
callbacks. Explicit Rust continuation state alone is insufficient. If necessary
state cannot be represented by ordinary guest execution, record a separate
experimental runtime contract even without host stacks or threads.

For a separate runtime, assign each service, memory view, scheduler and external
effect one owner. Demonstrate the RSP, renderer and device/output bridge consumed
by the selected route; an available translator or raw RDP renderer alone does not
supply that integration. Record fallback/re-entry boundaries and independently qualify
progress, checkpoints, replay, rewind, netplay, achievements, libretro and host
lifecycle before advertising them. Ordinary-save compatibility is a separate
claim from checkpoint compatibility. D22 never changes runtime to reach a target.

Plan state ownership and resumability before implementation, including pending
work, callbacks and host stacks/threads. First prove useful gameplay, then perform
the bounded [native continuation proof](TESTING.md#native-continuation-before-adoption)
before substantial production commitment. Capture logical state, destroy and
recreate execution objects, and resume meaningful pending work with correct
external effects. A same-build, runtime-specific payload is sufficient. Include
the shared continuation mechanism in the frozen transfer experiment and count
new title adaptations. This does not require shipping checkpoints, rewind,
netplay or other advanced features before the first gameplay result or beta.
Exercise native to genuinely unprepared/interpreted to native execution inside
the declared runtime; instruction fallback does not supply missing device/service
semantics. Transferring a running session to the exact emulator requires separate
conversion evidence.

E20's evidence rules measure gameplay, input, audio, ordinary save/reload, preparation and
fallback costs, resource bounds and manual intervention. A longer initial
preparation is permitted when its benefit is demonstrated. The second workload
uses the frozen shared implementation and the declared knowledge interface;
separate runtime forks or uncounted behavioral patches do not prove reuse.
Record feedback in both directions between machine observations and native work.
Only after that evidence and an adoption decision does the existing Slint/player,
save, audio and package ownership qualify an explicitly selected optional product
path. Record runtime identity and supported capabilities separately from compiler
selection; retain one persistence owner and verify ordinary-save interchange.
The adoption decision includes ongoing engine/compiler-fork maintenance,
coexistence/convergence/retirement and measurable benefit to ordinary play or
shared preparation. D22 is unchanged. Broad service/task substitutions in the
default machine, new beta gates, paid capacity and production runtime adoption
are not authorized here.
An API stub, first frames or preparation alone cannot close the gameplay proof.

## D31 delivery boundaries

The core-build-bound snapshot encoding governs the current machine's persisted
state. It does not prescribe a separate runtime's live execution layout or require
per-instruction state materialization. A D30 runtime must identify its own
checkpoint state, version/identity and restoration contract before claiming that
feature. Current machine snapshots retain their completeness and independence
from generated artifacts; no cross-runtime compatibility is implied
([D34](#d34-delivery-boundaries) says what the base runtime must show), and
between builds only the exception below.

The player, and libretro for a load that the frontend reports as ordinary,
accept a state from another build with the same layout fingerprint
and name it as such. This commits no later version to anything: a changed
layout still ends the use of older states, and nothing is migrated. The
fingerprint follows the definitions behind the stored types, and the build
fails where it can't. It doesn't see a stored value that changes its meaning or
its valid range, or a new format of Postcard itself. Whoever makes such a
change raises the version in the core snapshot's tag, which refuses every
earlier state. A state can go on
with other timing than in the build that saved it, because the machine changed.
Rooms, movies, headless state files and libretro's other loads (netplay,
run-ahead or an unreported purpose) need the same machine on both sides and stay
bound to the exact build. RetroArch reports the states in its own input recordings
as ordinary loads, so those can start in another build and diverge.

## D32 delivery boundaries

The first PC beta, standalone and libretro, renders at fixed native 1× by default. It has no Auto quality mode, no
live scale change and no learned hints. On December 26, 2026 the owner added one launch-time choice to the
standalone player: a fixed 2× scale, off by default, for every game or one, that takes effect when a game opens
and falls back to 1× with a message if it cannot start
([#1520](https://github.com/boburning/pinch64/issues/1520#issuecomment-8092642007)). It is an optional
appearance and qualifies nothing by itself. A game with another player stays at 1×. M4-08 ([#14](https://github.com/boburning/pinch64/issues/14))
meets its beta scope by reporting, in the standalone player, the effective setting, its reason and the
sustained limit when no picture setting can help. It keeps the bounded startup policy, which is
failure recovery rather than quality selection. M5-04 ([#15](https://github.com/boburning/pinch64/issues/15)) qualifies that
fixed configuration and drops the Auto versus fixed comparison for this release. Libretro keeps
frontend-owned pacing with no core-owned quality control and reports no core-owned setting.
Any other internal scale, including supersampling behind an optional M6-20 appearance option, waits
for the revisit in the register.

The D22 and D23 decisions are unchanged and govern the later controller. M6-27
([#1520](https://github.com/boburning/pinch64/issues/1520)) owns that controller, its hints and bounds
and the Auto versus fixed comparison, with no beta gate. A 2× or higher scale is not a beta gate under
D28. Enabling Auto in a later release restores the matching M5-04 comparison for that release.

## D33 delivery boundaries

Exploration that meets [D35](#d35-delivery-boundaries)'s conditions, and landing under its rule,
are governed by D35. The limits in this section govern what a player runs, what is adopted and
what is claimed as verified.

Use the [committed direction](#december-26-committed-direction),
[catalogue scope](#december-27-catalogue-scope) and [device, timing and
cost rules](#december-28-speed-direction-for-native-builds) for native work.
[#2394](#december-29-one-replaced-service-experiment) has its own scope.
The [December 31 amendment](#december-31-automatic-compilation-is-the-current-main-route) changed the
main development route to automatic compilation, deferred routine expansion of the prepared-build
catalogue and set the rule for adopting compiled CPU code. Where an earlier section differs
from the owner's decisions in that amendment, those decisions govern.
[D34](#d34-delivery-boundaries) governs what ships on the base runtime.
The original gates below explain those decisions.

### Phase A and the parallel runtime gate

The owner gave these answers in the planning session for the
[native builds proposal](audits/2026-12-22-native-builds-proposal.md) on December 22 and 23, 2026, and in the scoring
session on December 24. They are
recorded on [#3](https://github.com/boburning/pinch64/issues/3#issuecomment-7975484688),
[#4](https://github.com/boburning/pinch64/issues/4#issuecomment-7975484935) and
[#10](https://github.com/boburning/pinch64/issues/10#issuecomment-7975485236), and in the proposal's
[section 9](audits/2026-12-22-native-builds-proposal.md#owners-answers-so-far). This section is what they change. The rest of the
proposal stays a proposal.

The original authorization covered two headless research gates. Agents
could run every check without the owner or owner hardware.

- [Phase A](audits/2026-12-22-native-builds-proposal.md#5-phase-a--the-factory-test)
  under #3 and #4 used its [frozen gates](audits/2026-12-22-native-builds-proposal.md#3-how-gates-work),
  games, routes and outcome table. The owner added [A1 coverage scripts](https://github.com/boburning/pinch64/issues/1887#issuecomment-8010158577)
  and approved an [A3 scene trial](https://github.com/boburning/pinch64/issues/1893#issuecomment-8034364671)
  and [scene routes](https://github.com/boburning/pinch64/issues/1893#issuecomment-8035112507)
  frozen with the scoring route. A kit still had to pass the scoring route.
  The outcome determined what to propose. Later phases require separate decisions.
- The [base runtime gate](audits/2026-12-22-native-builds-proposal.md#7-the-base-runtime)
  ran in parallel, replacing the earlier adoption proposal. A device run
  was confirmation here. [Later native speed gates](#december-28-speed-direction-for-native-builds)
  require a named device.

Closed or stopped:

- **E20's delivery checkpoints** are closed as superseded, not as passed. The
  [candidate results](IMPLEMENTATION_PLAN.md#december-22-status) and
  [checkpoint table](IMPLEMENTATION_PLAN.md#superseded-e20-checkpoints) stay as a record.
- **Compiled CPU units in the ordinary machine** ([#10](https://github.com/boburning/pinch64/issues/10)):
  no further recognizers or units. The measured results stay.
- **The native CPU path** was frozen here, and its removal was to be decided after the proposal's code
  generator comparison. On December 28, 2026 the owner decided to remove it without waiting for that
  comparison. Nothing shipped uses it, compiled-code work continues on the
  [base runtime](#d34-delivery-boundaries), and the comparison would reuse little of it: it compiled
  short pieces that call back into the machine for memory and floating point, where the comparison is
  about whole functions. Commit
  [`499d59dd`](https://github.com/boburning/pinch64/tree/499d59dd764be6f14f6d3f9b3826501f5c0f5213)
  contains its last version. Its [measurements](EXECUTION_STRATEGY.md#native-cpu-speed-measured-and-removed) stay.

Unchanged:

- **D23 and D30.** Nothing here adopts a production runtime or changes the guest-fidelity contract.
  On December 23 the owner intended coarse timing in the player only as a named, opt-in mode, to be
  approved after its gate's result, as [reconsidering a choice](#reconsidering-a-choice) requires, and
  left open whether the beta may ship it. [D34](#d34-delivery-boundaries) decided that on December 28.
- **Publication.** No kit publishes a code map, a patch or a route derived from a commercial ROM.
  Such maps stay in private sessions under the [private-input rules](../tools/bench/README.md#private-test-inputs).
  Revisit if deriving the map on the player's device proves too slow, or if phase A shows that
  [curated entries](audits/2026-12-22-native-builds-proposal.md#curated-data-and-a-finite-catalogue) improve builds enough to be worth
  shipping. Whether a kit may carry guarded patches and routes is not answered.
  The [January 1, 2027 amendment](#january-1-2027-publishing-technical-knowledge) replaces this rule for technical knowledge.
- **Review.** A change that adds only a kit takes the same [independent review](DEVELOPMENT.md#independent-review)
  as any substantive change. Revisit when several kits exist.
- **Beta scope.** This adds no beta gate, and ordinary-player delivery continues alongside it.

The [later beta designation](IMPLEMENTATION_PLAN.md#11-beta-acceptance-criteria)
is separate from these research authorizations, under the
[investment decision](#january-1-2027-investment-priority-and-release-designation).
It requires no named research result or precommitted differentiator. This changes
no recorded result, experiment stop rule or adoption approval.

Open until their evidence exists: a new goal statement ([D29](#d29-delivery-boundaries) changes only
by a separate decision), a second renderer (D07, D09), an adopted recompilation stack, enhancements
for built games (D28, [D32](#d32-delivery-boundaries)), whether kit settings count as D29's shipped
facts, and reuse of community codes, where the owner leans to re-deriving effects and not copying
Project64's files and decides before any is shipped. Phases B to E of the proposal
are not authorized here, apart from what the [December 26](#december-26-committed-direction) and
[December 27](#december-27-catalogue-scope) amendments name.

### Early graphics hand-off

The December 23 Steam Deck time split confirmed graphics before CPU
work. [Section 5](audits/2026-12-22-native-builds-proposal.md#5-phase-a--the-factory-test)
records the split, publishing wait and the one authorized headless
[experiment](https://github.com/boburning/pinch64/issues/4#issuecomment-7977941146)
with its [limits](https://github.com/boburning/pinch64/issues/4#issuecomment-7979494425).
Submitting commands early and waiting at publication preserved identical
output in six games. One of two settings recovered at least a third of
the wait on the six-game mean, enough to propose adoption. The owner
[parked it](https://github.com/boburning/pinch64/issues/4#issuecomment-7990284919).
It stays off. Neither measurement authorized further graphics work.

### December 26: committed direction

On December 26, 2026 the owner decided that native builds are the project's committed long-term
direction and that work on them starts alongside the rest of phase A, as
[recorded on #4](https://github.com/boburning/pinch64/issues/4#issuecomment-8105372913). The first
round had passed A1, A2 and A3. A4's median was met and its fifth-against-first clause was
[treated as missed](https://github.com/boburning/pinch64/issues/1891#issuecomment-8093162808), so a
second round was running. By the proposal's [outcome table](audits/2026-12-22-native-builds-proposal.md#5-phase-a--the-factory-test)
A4 chooses between the factory at scale and a small, hand-picked catalogue. So phase A's remaining
question is scope, and the second round answers it. It did on December 27
([scope](#december-27-catalogue-scope)). The base runtime's gate and the D23 and D30
approval were separate and still open then. Both came on December 28 ([D34](#d34-delivery-boundaries)).

Authorized from that date, as ordinary reviewed work in `main`:

- **Landing the research runtime.** The base runtime, its bus log and replay, and the whole-function
  native build move from the research branches into `main` as an opt-in headless mode that no
  default build or player setting selects. Each slice takes [independent review](DEVELOPMENT.md#independent-review)
  and shows the exact machine unchanged. Landing adopts nothing. D23's guest-fidelity contract and
  D30's adoption conditions, including its continuation proof, are unchanged. It approves no
  permanent additional compiler or production runtime. If the direction is dropped or the runtime
  fails its gate, its removal from `main` is decided then.
- **Attributing a native build's time.** Attribute the emulation-thread time of a native build on
  the phase A games, then propose what speed work to build first. No trial up to that date showed a reliable saving in thread CPU time over the interpreted
  base runtime: in the first round's A2 runs the ratio was
  [0.93 to 1.12](https://github.com/boburning/pinch64/issues/1891#issuecomment-8078957206) over the
  five games. Those runs were not a controlled paired comparison and are not a speed result. What
  is built after the attribution needs a proposal accepted by the owner on its issue.

A corpus-wide run and automatic player preparation still require the
[December 27 evidence](#december-27-catalogue-scope). Kit format,
Build in the app, a second renderer and a recompilation stack require
separate decisions. The owner approved the base runtime separately
under [D34](#d34-delivery-boundaries).

Publication, review of kit-only changes, beta scope and [D29](#d29-delivery-boundaries)'s goal
statement are unchanged.

On December 31 the owner [changed the main development route](#december-31-automatic-compilation-is-the-current-main-route).
This section stays as the record of December 26.

### December 27: catalogue scope

Phase A's second round ended on December 27, 2026 ([result on #1891](https://github.com/boburning/pinch64/issues/1891#issuecomment-8123701359)). An independent
recompute found no gated figure that differs from its source. It could not verify the session
clocks, and A4 rests on those.

Phase A has not passed. A4's median was met, at about 7.5 agent session hours against a limit of
12. The fifth game cost more than the first, so A4's second clause missed a second time. A2 passed
on four of five new games, one of them with no decompilation. The remaining game passed only on a route
whose marks were changed after a base-runtime run, which the guide does not allow, so it is not
counted. A1's shares were met on all five games, and its absent-starts clause was shown on two of
the three keyed games. A3 had one qualifying span where its gate needs two games, and that span is
in the game with the changed route. The first round's A3 result stands. By the proposal's
[outcome table](audits/2026-12-22-native-builds-proposal.md#5-phase-a--the-factory-test) a second
A4 miss means a small, hand-picked catalogue.

The owner accepted that result on December 27 and decided, as [recorded on #4](https://github.com/boburning/pinch64/issues/4#issuecomment-8124730762):

- **Starting scope.** The table does not say whether that scope is permanent. The owner reads it
  as the starting scope, which may grow. The gate and its miss are unchanged. On December 30, 2026
  the owner [confirmed](https://github.com/boburning/pinch64/issues/2546#issuecomment-8230213979) that A4's second
  clause, which compared the fifth game's cost with the first's, no longer limits the scope.
- **Growth.** Further catalogue games are chosen by how cheaply they can be brought up, with each
  game's cost logged as in the second round. This is headless research under the same privacy
  rules. It does not start the rest of phase B. Until December 30, 2026 they were brought up one
  at a time. No reason was recorded for that count, and the owner
  [removed it](https://github.com/boburning/pinch64/issues/2546#issuecomment-8230213979). When the cost log shows the same
  main cause in two or more games, the
  [repeated-cause rule](#december-28-speed-direction-for-native-builds) still holds the next game
  back until the guide or the tools are improved.
- **Cost reporting.** Log each game's cost, order, basis of choice and
  route depth. The [December 28 decision](#december-28-speed-direction-for-native-builds)
  retired the median comparison and its stop rule for catalogue work.
- **No claim for the whole catalogue.** A corpus-wide bring-up run and automatic preparation in
  the player wait until two things are shown on catalogue games: a route that reaches well past
  each game's opening area passes, and a native build shows a real speed gain. The second round's
  explorations and coverage scripts mostly stayed in opening areas. Its trials showed no reliable
  saving in thread CPU time: interpreted over compiled was 0.98 to 1.15, where above 1 favours the
  native build.
- **The third keyed game's key clause stays partly scored.** Its key gave addresses for only about
  a third of the map's starts, because the decompilation was not built. None of those was absent.
  The clause is not shown for the rest of that map, so it is recorded as partly scored and not as
  passed. The decompilation is not built to complete it.

Since [December 31](#december-31-automatic-compilation-is-the-current-main-route) the conditions
above on a real speed gain apply to the prepared-build programme, and routine expansion of this
catalogue is deferred.

This extended the [December 26 authorization](#december-26-committed-direction)
only for the stated catalogue scope. [D34](#d34-delivery-boundaries)
subsequently settled the base runtime default.

### December 28: speed direction for native builds

The time split of the native build ([#2128](https://github.com/boburning/pinch64/issues/2128)) and the
first stage of the speed item ([#2299](https://github.com/boburning/pinch64/issues/2299)) were measured
on a cloud machine with software drawing, at one pinned research revision. In three games of five
the native build used more emulation-thread time than the interpreted base runtime. All game CPU
code was about a third to a half of the native build's emulation-thread time. A second host, which
ran two of the games, did not show the loss in one of those three, so the result depends on the
host.

The owner decided on December 28, 2026, as recorded on
[#2299](https://github.com/boburning/pinch64/issues/2299#issuecomment-8160437389) and after it:

- **Timing.** Compiled code keeps the interpreted base runtime's timing for now. No second, looser
  timing mode is added. A mark set the same day for revisiting that, about 1.5 times the
  interpreter's emulation-thread speed on at least three of the five games, was
  [withdrawn](https://github.com/boburning/pinch64/issues/2299#issuecomment-8164803592): with
  software drawing, even CPU code that cost nothing would give at most 1.43 to 2.23 times across
  the five games, and one game could not reach the mark. A new mark is set after the base runtime's
  time split is measured on the target device.
- **Target device.** Speed gates for that speed item are stated on a named device with a hardware GPU.
  The first is the owner's Steam Deck. It has an x86-64 processor, so it says nothing about ARM
  hosts. The cloud machine stays in use for equal-result checks and for screening. For these gates
  a run on the owner's device is now a gate, unlike the confirmation runs in the December 23
  boundaries above.
  They add no release or beta gate: the PC stays D23's hardware reference, and Steam Deck support
  stays separately qualified.
- **What is measured.** For runs predeclared from now on: a speed result reports headroom at full
  speed beside emulation-thread CPU time, with renderer threads shown. A speed claim includes at
  least one route per game that goes beyond the opening area. A threshold is read on the estimate
  with its interval, not only on the interval's lower end.
- **Order.** The base runtime is checked for full speed on the target device before any rewrite of
  the code generator.
- **Port-like profile.** The way to one is kept open, and none is built or authorized, apart from
  the [December 29 experiment](#december-29-one-replaced-service-experiment):
  [#2338](https://github.com/boburning/pinch64/issues/2338). The
  [architecture guide](ARCHITECTURE.md#keep-a-port-like-profile-possible) holds the rules for work in
  progress and what the first measurement of library names showed. A native build still needs
  nothing recognized. The design question that the owner agreed to look at, where a native build is
  made and with what compiler, has a
  [paper comparison](https://github.com/boburning/pinch64/issues/2338#issuecomment-8176784191). It
  recommends making the build on the player's own machine with Cranelift, after one bounded research
  test, and starting neither before the Steam Deck check. That is a recommendation and not a
  decision, and nothing is built for it.
- **Catalogue cost**
  ([recorded on #4](https://github.com/boburning/pinch64/issues/4#issuecomment-8166048833)).
  Bring-up cost for catalogue games is reported and is not a gate. The comparison of the last ten
  games' median cost with the first ten's, which the December 27 scope took from phase B's gate,
  is removed, and so is the stop rule that depended on it. Games are chosen by how cheaply they can
  be brought up, so later games are expected to be harder in themselves. The ratio mixes that with
  any change in the bring-up work, and a ratio that does not fall would not show that the work is
  no cheaper. Each game's cost is still logged and reported with the order and basis of choice and
  the game's route depth. The rest of phase B's gate is unchanged.

Not recorded as an owner decision: the current target for CPU code is to build every function
ahead of time and to enter a function's compiled form only after enough recent visits. It is a
working reading and not an end state. The [December 31 amendment](#december-31-automatic-compilation-is-the-current-main-route)
replaces it.

Not recorded as an owner decision: the project's working rules that take the place of the removed
one. Ordinary review can tighten them. Review can also loosen a number that only an agent set,
with the reason recorded; loosening a limit that the owner set or approved returns to the owner
([record](https://github.com/boburning/pinch64/issues/2546#issuecomment-8230213979)).

- **One game.** A game's bring-up has no limit in hours. Its cost is logged on the
  [guide's clock](audits/2026-12-26-bring-up-guide.md#3-the-clock) and reported. When a game costs
  clearly more than the ones before it, an unnamed note on
  [#3](https://github.com/boburning/pinch64/issues/3) gives the cost, the kind of cause and whether
  going on is worthwhile, and the working agent decides on that. Until December 30, 2026 a game that
  passed 12 agent session hours was stopped. That number was phase A's limit on the median of five
  games, and no reason was recorded for using it on each game. About another limit, the owner
  [said that day](https://github.com/boburning/pinch64/issues/2394#issuecomment-8224083839):
  "I don't want any arbitrary limits set". The project
  [reads this as covering the 12 hours](https://github.com/boburning/pinch64/issues/4#issuecomment-8224913605),
  so the number no longer stops work. Phase A's own gate and its results are unchanged.
- **Repeated cause.** If the cost log shows the same main cause in two or more games, the guide or
  the tools are improved before another game is started.

Nothing else is authorized.

Results of December 29, not an owner decision. The base runtime was
[measured on the Steam Deck](https://github.com/boburning/pinch64/issues/2299#issuecomment-8178082225):
with the speed limiter off it averages above full speed on four of the five routes and reaches
about half speed on the fifth. A pacing model, not a measurement, has two of the five hold full speed throughout. The gate
of #2299 was then
[restated for that device](https://github.com/boburning/pinch64/issues/2299#issuecomment-8178713435).
Three changes were tried, none of them on the device. Smaller code and compiling fewer functions,
both tried before the gate was restated, gave some savings but did not reach the gate. A direct
hand-off between functions, screened on the cloud machine, showed no gain worth a run on the
device. The item therefore
[stopped by its own rule](https://github.com/boburning/pinch64/issues/2299#issuecomment-8183422876).
No new mark for a looser timing profile has been set. What follows for compiled code is the owner's
choice.

### December 29: one replaced-service experiment

On December 29, 2026 the owner authorized one bounded research experiment,
[#2394](https://github.com/boburning/pinch64/issues/2394), to answer this question: does running RSP
sound and graphics tasks as whole native services, optionally on a second host thread, give the
shared engine a worthwhile speed gain, at what cost in complexity, resources and behavior, and does
it transfer to other games?

#2394 closed on December 30, 2026, after the owner
[deferred the second thread](https://github.com/boburning/pinch64/issues/2394#issuecomment-8229623186).
Its budget of hours ended with the experiment and binds no later work. The other boundaries stand as written for
anything that takes the experiment up again.

The boundaries are:

- **Budget.** The approved total of 24 agent session hours, first check and Steam Deck runs included.
- **Isolation.** Off by default, separate from `main`'s runtime and the
  product, with a separately named experimental timing profile. Only
  the [December 30 exception below](#test-build-for-2394) permits a player build.
  No production runtime, default, timing or publication changes.
- **Scope.** Only RSP sound and graphics tasks: what such a task sees of the machine, when its
  effects appear, and when the CPU's memory traffic during it is charged to drawing. The CPU's own
  timing rules and the rules for a task's length are the base runtime's. No other library service,
  display-list renderer, game patch or timing profile is authorized.
- **No game-specific rule.** No rule, setting or exception is for one game.
- **Separate adoption.** No result authorizes adoption, which needs its own decision. A speed result
  with unresolved changes in behavior is not qualified for it.
- **Two kinds of benefit.** A gain from the service also helps interpreted CPU code, so it is a
  shared-engine benefit. It is reported apart from any gain of compiled CPU code and does not count
  towards the condition that wider rollout needs a real speed gain from a native build. That
  condition is unchanged, and the result of
  [#2384](https://github.com/boburning/pinch64/issues/2384#issuecomment-8190022479) stands.
  Since [December 31](#december-31-automatic-compilation-is-the-current-main-route) that condition
  applies to the prepared-build programme.

The owner [approved the
experiment](https://github.com/boburning/pinch64/issues/2394#issuecomment-8199193423) in stages,
then [freed the order and replaced the automatic
stop](https://github.com/boburning/pinch64/issues/2394#issuecomment-8199307823) with an
evidence-based checkpoint. Later that day the owner [asked for this statement by question and
boundaries](https://github.com/boburning/pinch64/issues/2394#issuecomment-8200225693). It replaces
the earlier condition that the experiment stops when the architecture proves unpromising with the
recommendation below, and leaves the provisional rules of the profile to the issue. The stop rules
of the original proposal are targets and checkpoints now. The budget and the boundaries above bind.

Within the boundaries the [research rules](WORK_SELECTION.md#research-and-effectiveness) apply. The
issue holds the experiment record: the profile's current rules, comparison requirements, targets,
changes and results. Threaded execution must equal single-thread execution under the same rules, and
differences from current gameplay are reported separately.

The experiment ends with the measured result and an evidence-based recommendation to adopt, continue
narrowly, defer or stop. The recommendation says whether further investment in this design is
worthwhile, under which tested conditions. Using up the budget ends the authorized spending, not the
question. Any further work then needs the owner's decision.

#### Test build for #2394

The [first result](https://github.com/boburning/pinch64/issues/2394#issuecomment-8209218596)
recommended deferring. On December 30 the owner [chose to continue narrowly](https://github.com/boburning/pinch64/issues/2394#issuecomment-8221378430).
Update the experiment to current `main` without merging it and test the
finished player in a separate, never-published build within the remaining
24-hour budget. Every other boundary still applies. Adoption needs
its own decision.

### December 31: automatic compilation is the current main route

On December 31, 2026 the owner decided, as recorded on #4
([direction](https://github.com/boburning/pinch64/issues/4#issuecomment-8266301794),
[further points](https://github.com/boburning/pinch64/issues/4#issuecomment-8266428965),
[answers](https://github.com/boburning/pinch64/issues/4#issuecomment-8267244984)).
It is a change of direction. The [December 26 decision](#december-26-committed-direction) and its
results stay as the record of that date.

- **Commitment.** The long-term commitment is to scalable, correct, performant native execution
  and reusable program understanding. This decision supersedes per-game native builds as the
  main development route.
- **Current main route.** Pinch64's main route for developing native execution of game CPU code
  is the Fast engine compiling busy functions automatically, with no per-game preparation
  required. "Required" is meant as written: optional preparation, caching, learned metadata or
  better generated code can complement automatic execution. These and alternative execution
  architectures remain open under [D35](#d35-delivery-boundaries). This does not make today's
  Fast implementation or compiler design the permanent endpoint.
- **Prepared builds.** Routine expansion of the CPU-only prepared-build catalogue is deferred
  now, as an investment decision. It does not wait for equivalence to be established game by
  game. It is not a finding that prepared builds are inferior, or that their equivalence with
  automatic compilation has been demonstrated. An additional prepared build serves a meaningful
  research question or consumer. Being unmeasured is not reason enough.
- **What continues.** Compatibility testing across the game catalog and useful gameplay
  routes. Reusable program knowledge, discovery, validation and cost records. Preparation
  research that addresses a specific uncertainty, and comparisons that could establish where
  prepared execution deserves further investment. Research remains open to establish whether
  preparation improves particular workloads or hosts. Scene transitions and hosts that restrict
  compiling while a game runs are examples, and start-up, resource use and the quality of the
  code are possible benefits too. Whether preparation adds value counts compilation and other
  resource costs beside speed. Research does not need to show a benefit before it can
  investigate one.
  [#3](https://github.com/boburning/pinch64/issues/3) and
  [#4](https://github.com/boburning/pinch64/issues/4) stay active. Further games are chosen
  for the information, capability or reusable knowledge they can contribute.
- **Exploration.** [D35](#d35-delivery-boundaries)'s standing authority is unchanged and needs
  no new approval for each experiment. It covers research into better compilation, memory
  access, service boundaries and alternative execution architectures.
- **Earlier speed conditions.** The [December 27](#december-27-catalogue-scope) and
  [December 29](#december-29-one-replaced-service-experiment) conditions that a native build
  show a real speed gain apply to the prepared-build programme. Automatic CPU compilation
  follows the adoption rule below.
- **Adopted for previews.** On January 1, 2027 the owner chose to switch compiled CPU code on for
  everyone on Windows and Linux, after a check of a current build on a Windows PC
  ([record](https://github.com/boburning/pinch64/issues/2584#issuecomment-8280625089)). The rule
  below led to that choice and stays the rule for other systems.
- **Adoption of compiled CPU code** is a separate decision. It remains off for players until
  qualification demonstrates useful player benefit within the proposed shipping scope, with no
  unresolved material correctness or pacing regressions. Meaningful lower power, steadier
  delivery or another demonstrated player benefit can justify enabling it without a particular
  increase in throughput, even when it is not a release's leading benefit. Qualification keeps
  representative real play, correctness and continuation. Start-up, memory, processor use and
  power tradeoffs are reported explicitly. A lower instruction count alone does not establish
  player benefit, and an inconclusive comparison does not establish harmlessness. The
  [known pacing regression](https://github.com/boburning/pinch64/issues/2584#issuecomment-8260275560)
  is addressed, or the shipping scope is limited accordingly. No universal "never worse" rule
  applies: measurement noise or a single resource tradeoff must not become an indefinite
  blocker. This rests on the existing measurement policy, with no new approval framework and no
  arbitrary threshold. Enabling it remains the owner's decision.

Not recorded as an owner decision. Ordinary review can tighten these.

- **How qualification is run.** It includes a claim verified as the
  [research rules](WORK_SELECTION.md#exploration-verification-and-adoption) already describe.
  Those rules say what is declared before a run and
  [when a result is inconclusive](WORK_SELECTION.md#stopping-or-parking-research). This
  note adds nothing to them. Within the adoption rule above, the runner chooses the scenes,
  measures and method.
  [D30](#d30-delivery-boundaries)'s and [D34](#d34-delivery-boundaries)'s conditions for what is
  switched on still apply.
- **Revisiting.** Take this up again under [reconsidering a choice](#reconsidering-a-choice)
  whenever the evidence warrants. Prepared code shown to be worth more than what the engine
  compiles by itself on a workload or host, or another route to native execution showing more,
  are examples and not the only reasons.

Unchanged: [D29](#d29-delivery-boundaries)'s goal statement, publication, review, beta scope and
[D34](#d34-delivery-boundaries)'s defaults.

Results on record when the owner decided. They are not an owner decision, and each covers the
games, device and measure it names and no more.

- **The engine's own choice against a trained choice.** On six games on the Steam Deck, the
  functions the engine chose by itself came within 4% of a choice made from a training run, in
  emulation-thread cycles in play. Both sides compiled while the game ran, so no prepared build
  was compared. With the compiling thread counted, the engine's own choice used 8 to 11% more
  processor time than the trained choice in five games and the same in the sixth, over runs of
  32 to 123 seconds of play
  ([#2558](https://github.com/boburning/pinch64/issues/2558#issuecomment-8235797766)).
- **What compiling more functions can reach.** In four heavy games on the Steam Deck, 7 to 11%
  of the emulation thread's cycles in play were game code still interpreted. In those games
  that is what compiling more functions could reach directly. The 14 to 32% spent around
  compiled functions in memory helpers, other helpers and entry is separate from it
  ([#2584](https://github.com/boburning/pinch64/issues/2584#issuecomment-8265207122)).
- **Heavy games with compiled code.** In six heavy games in the finished player on the Steam
  Deck the process used 2 to 13% less time a field in play, and power fell by about 30% and 20%
  in two of them. One game lost about 0.27 s once in each run, where lateness passed the point
  at which the player resets its clock
  ([#2584](https://github.com/boburning/pinch64/issues/2584#issuecomment-8260275560)).
  A later [reading of the kept data](https://github.com/boburning/pinch64/issues/2584#issuecomment-8266923405)
  found no stall there, less slow play with compiled code over that game's whole play, and
  more slow one-second windows and more repeated sound in the ten seconds around the lapse. Its
  measures were chosen after seeing
  the results, so it is a reading and no qualification.
  In six other games on the owner's Windows PC it changed nothing a player would notice and
  did 4 to 12% less work a field
  ([#2584](https://github.com/boburning/pinch64/issues/2584#issuecomment-8260710440)).
- **Another emulator.** On the Steam Deck, in the same RetroArch, a preview core with
  interpreted CPU code needed 1.7 to 2.5 times the main-thread time of another emulator that
  used the same drawing library, in three opening scenes without input
  ([#1264](https://github.com/boburning/pinch64/issues/1264#issuecomment-8265675609)).
  So that preview shows no speed lead in those scenes. It sets no ceiling on better native
  execution. A [cost split](https://github.com/boburning/pinch64/issues/4#issuecomment-8267048154)
  of the same three games puts most of the difference in the cost of each CPU instruction: about
  2 to 4 ns in the other core, which compiles them with memory access inline, against about 10
  to 13 ns interpreted here. Compiled CPU code as it is on `main` did not close that gap in
  those games: turned on, it saved 5, 6 and 3% of the thread, because loads, stores and other
  operations still call helpers. Trials that gave up timing accuracy saved 7 to 22% of the
  thread and left most of the gap, and the RSP cost about the same on both sides. That split is
  one timing run a side on a cloud host, without input.
- **Learned plans.** With the research runtime, plans learned from one input ran 98.48 to 99.97%
  of retired instructions as compiled code in held-out play of the same eight games
  ([#3](https://github.com/boburning/pinch64/issues/3#issuecomment-8264802676)). That is coverage
  by preparation within a game. It is not the Fast engine's own coverage, a speed result or
  transfer between games.

### January 1, 2027: publishing technical knowledge

On January 1, 2027 the owner revisited the [December 23 publication rule](#phase-a-and-the-parallel-runtime-gate),
as [recorded on #3](https://github.com/boburning/pinch64/issues/3#issuecomment-8287442691), and
[approved this amendment](https://github.com/boburning/pinch64/issues/3#issuecomment-8288100706).

- **What may be published.** Technical metadata, code maps, original adapters and preparation
  recipes, with appropriate provenance and compatible terms. Useful technical knowledge is not
  withheld solely because it was learned from a commercial game.
- **How.** Through normal [contribution review](../CONTRIBUTING.md#files-privacy-costs-and-license),
  with no separate owner decision for each map or adaptation.
- **What stays apart.** Factual and functional information is distinguished from copied assets,
  proprietary code and substantial translated game code. Those three are not covered here.
- **The player's ROM.** Requiring the player's ROM remains part of the product model. It does
  not by itself resolve every distribution question.
- **An unresolved case** is described by the artifact's actual contents and the specific
  concern. "Game-derived" is no blanket reason to keep knowledge private or to make every player
  rediscover it.
- **Knowledge learned using private inputs.** Separately reviewed technical facts and original
  adaptations learned using authorized private inputs may be published, subject to this rule's
  provenance, applicable terms and ordinary contribution review. The private input files, raw
  dumps and captures, personal saves, collection inventory, local availability, paths and other
  private information remain private under the
  [existing rules](../tools/bench/README.md#private-test-inputs). Public applicability may
  identify a game revision without publishing or claiming the owner's collection or acquisition
  history. The existing permission for reviewed canonical content identities and scoped
  compatibility observations is preserved.
- **A standing authorization.** Within that scope, eligible maps, metadata and adaptations need
  no separate owner decision each time.
- **Not approved by this decision:** guarded patches, input routes and recordings, and
  distribution of substantial translated game code. Each can be considered separately when a
  concrete proposal warrants it. The exclusions below remain in place.

The project's wording, approved by the owner with this amendment. It says how the direction
meets rules that already exist. Ordinary review can clarify it, and loosening an exclusion
returns to the owner. This is project policy and no legal clearance for any artifact. It adds
no format, byte count, fingerprint rule or approval process.

- **Assess the contents.** Publication depends on what the proposed contribution and the
  distributed artifact actually contain, on their provenance and on the terms that apply. An
  independently obtained address map or an original compatibility rule differs from a file that
  contains copied game assets, recovered game implementation, substantial translated game code
  or third-party material without an established basis for reuse. Calling a file a map, patch,
  recipe, cache or generated output does not settle that.
- **Examples, not a format.** Names, boundaries, overlays, relocations, call targets and
  observations scoped to a stated route are examples of technical metadata. No map schema or
  validation method is selected here. Carrying an address and a hash in place of a function's
  words is one way to check applicability without embedding them.
- **Not permitted by this rule:** copied assets, recovered game implementation such as
  instruction words and dumps, disassembly and decompiled source, and substantial translated
  game code. A file called a map is no exception when it embeds a game's words.
  Distributing translated game code needs the owner's decision on the proposed package. The
  exclusion is scoped to this permission. It does not rescind the handling of first-party or
  appropriately licensed fixtures, or redistribution rights established separately.
- **Provenance.** Each contribution records what it applies to, how the knowledge was obtained
  and, for imported material, its source and terms. Imported code and data are taken only where
  their terms and notices allow it. A public repository alone does not show that.
- **Adapters and patches.** Where an adapter executes and how a change is applied do not decide
  the publication question. An independently authored guest-side hook and a copied decompiled
  game function are different content. A hook that is a guarded patch waits for the decision
  below. Original-input, behavioral qualification under
  [D30](#d30-delivery-boundaries) and the enhancement rules, and product adoption keep their
  requirements.
- **Guarded patches** remain a separate owner decision, as above. That is a question of product
  policy and no finding that such work is copied game content.
- **Recipes.** A preparation recipe is judged by its contents like anything else. The
  unpublished reproduction artifacts of private runs that the
  [testing guide](TESTING.md#compatibility-evidence-levels) keeps private stay private.
- **Input routes and recordings** are not approved here, as above, and the testing guide keeps
  input recordings private.
- **Working files of private inputs.** The rules that keep working files and outputs of private
  inputs private or local are unchanged. Only a separately reviewed contribution is published,
  and of the compatibility observations the private and raw run records stay private.
- **An unresolved artifact waits** until its concern is resolved.
- **Transfer claims.** A published fact that a withheld test uses is counted as an allowed
  per-game fact, as [D29](#d29-delivery-boundaries) asks.
- **No metadata service** is added.
- **Local derivation** stays available for whatever the project chooses not to distribute.

## D34 delivery boundaries

Exploration that meets [D35](#d35-delivery-boundaries)'s conditions, and landing under its rule,
are governed by D35. The limits in this section govern what a player runs, what is adopted and
what is claimed as verified.

**Defaults.** On x86-64 the standalone player and libretro start games
on the base runtime where supported. The standalone player has no engine
selector. Libretro offers the accurate machine as a core option. See
[engine and save behavior](#player-behavior) for exceptions and
[release conditions](#condition-for-switching-it-on) for what remains
before beta. This is the D23 and D30 approval for the base runtime only.
Ordinary review may tighten the working policy. Loosening what the owner
set or approved, and any condition on what players run, returns to the
owner. A number that only an agent set, and that is no such condition, can
be loosened through review with the reason recorded
([record](https://github.com/boburning/pinch64/issues/2546#issuecomment-8230213979)).

After the [headless gate](audits/2026-12-22-native-builds-proposal.md#7-the-base-runtime)
[passed in the cloud](https://github.com/boburning/pinch64/issues/1896#issuecomment-8136579349)
on December 28, the owner [chose the faster default](https://github.com/boburning/pinch64/issues/4#issuecomment-8149921067)
over an opt-in or omission. The owner then [delegated simplification](https://github.com/boburning/pinch64/issues/4#issuecomment-8155178483).
The project removed the proposed setting, accepting that a player cannot
switch engines to diagnose a fault. Reconsider if testing shows a need.
Previews could switch before the wider check and hardware Windows run.
Neither moving a live game between engines nor a libretro offering was a
condition. The later libretro decision is below.

The owner [confirmed two limits](https://github.com/boburning/pinch64/issues/4#issuecomment-8160831607):

- **A test for the engine setting.** If the wider check of games finds a game that fails on the
  runtime and works on the exact machine, a switch that lets the player choose the exact machine
  for that game is proposed to the owner before the beta. The fault is still a defect to repair,
  and the proposal does not change what the check or the beta requires.
- **Hosts other than x86-64.** Until a port of the runtime is approved and qualified, these hosts
  stay on the exact machine. One exception is approved: on December 30 the owner
  [let the optional Android game activity switch](https://github.com/boburning/pinch64/issues/12#issuecomment-8238712545)
  once a check inside the app showed right results and saves and a faster app, and [it did on one phone](https://github.com/boburning/pinch64/issues/12#issuecomment-8239737010).
  It remains a development build. The player and libretro core on ARM64 stay on the exact machine. [#2337](https://github.com/boburning/pinch64/issues/2337)
  is optional research on RK3566 ARM64 handhelds, outside PC beta acceptance. The December 29
  amendment below governs performance work on their current engine.

### Performance priorities

The owner [replaced the December 28 pause on accurate-only speed work](https://github.com/boburning/pinch64/issues/4#issuecomment-8190109612)
on December 29.
Prioritize performance work on the base runtime and shared components. A bounded optimization that
only benefits the exact machine may proceed when a measured need on ARM/Android, libretro, input
recordings or network play justifies its cost. In the existing owning issue, name the affected
host/feature, measured bottleneck, baseline, intended benefit, bounded scope and stop rule before
implementation. Use matched before/after evidence to preserve guest observations, deterministic
timing, continuation and saves, and account for relevant cold-start, memory and maintenance costs.
Record an adopt, narrow, defer or reject result through ordinary independent review.

[#4](https://github.com/boburning/pinch64/issues/4) coordinates runtime decisions; the affected
implementation owner carries the work. Reuse completed [#10](https://github.com/boburning/pinch64/issues/10)'s
measurement guidance without reopening it. Correctness repairs and performance-regression fixes
continue. This amendment adds no recurring benchmark matrix or beta gate, approves no ARM runtime
port or new backend, and does not reopen stopped recognizer or compiled-CPU experiments. D33's
native-build sequence, the engine-setting trigger and the release conditions below remain unchanged.

### Player behavior

**What is adopted** is the base runtime: the game's own code on an interpreted CPU with coarser
timing, and RSP code compiled by the Cranelift compiler that the player and the libretro core already
ship. It needs no per-game knowledge. The research version's interpreters are C, built with Clang.
The product's are Rust, so its packages need no Clang. Both engines are kept, and #4 owns the upkeep of the
runtime. Compiled CPU code, kits, native builds and enhancements stay where D33 put them.

**Two contracts, named.** D23's guest-fidelity contract still governs the exact machine, which stays
the reference for tests, diagnostics and disputed behavior. The base runtime declares its own
coarser timing as a named, versioned profile ([#2230](https://github.com/boburning/pinch64/issues/2230)), so a
game may take a slightly different course on it. A guest fault on it is a defect and not an accepted
cost of speed.

**Moving a running game.** If the player supports it, a game may start on the exact machine, move to
the runtime, and move back. The rule for that follows whether the runtime can run what the game does,
never how fast the host is, and holds no list of titles. D22 does not switch engines. What the player reports follows each move.

**The exact machine** aims at the console's timing and is the closest match the project has. It is not a
perfect one, so the interface and the guide call it accurate, never exact. Repairs of its correctness,
and of speed it loses, go on.

**What a player gets once it is on.**

- Every game on the runtime. The player itself takes the exact machine where the runtime doesn't cover
  the host or a feature. The runtime covers x86-64 at first.
- The engine that really runs a game, and why if it is the exact machine, in the diagnostics report. A
  developer can force either engine to compare a fault. That is no setting, and the guide doesn't
  offer it.
- Cartridge saves that work with both engines.
- Save states that name the engine and timing profile that made them. One that names neither comes from
  the exact machine. Loading one on the other engine,
  or under another timing profile, works once that case is qualified. Otherwise it is refused with a reason before
  anything changes. States of an earlier timing profile whose stored values mean the same are
  [qualified](https://github.com/boburning/pinch64/issues/2634).
- The same engine in rooms as in a game alone. The owner
  [decided this on December 30, 2026](https://github.com/boburning/pinch64/issues/411#issuecomment-8221091091),
  on condition of a check at real time with the installed Windows and Linux players. The session contract
  names the timing profile, so a room never mixes engines or profiles.
- The exact machine for any other network play and input recordings.

**Libretro.** The libretro core uses the runtime by default on x86-64 too, and offers the exact
machine as a core option. The owner
[decided this on December 29, 2026](https://github.com/boburning/pinch64/issues/2304#issuecomment-8201908883)
after a [check in RetroArch on the reference PC](https://github.com/boburning/pinch64/issues/15#issuecomment-8201523610).
That check covered three games for about a minute each. Longer play, a real gamepad, other GPUs, a
Steam Deck and sound by ear are not checked yet. The conditions below cover the standalone player, but
a fault that threatens progress is handled in the same way for both.

**Early drawing** is not part of this decision. The [early hand-off of drawing commands](audits/2026-12-22-native-builds-proposal.md#7-the-base-runtime)
stays parked and off until the owner decides on it, as [D33](#d33-delivery-boundaries) says. If it is
adopted for the beta, the wider check of games runs with it.

### Condition for switching it on

The runtime moved into the product in reviewed slices that left the exact machine the default. A last
slice changed only the default, with the evidence for the previews' conditions in
[its pull request](https://github.com/boburning/pinch64/pull/2323).

**Previews** switch on when all of this holds:

1. **The engine and its use in the player are in `main`** and pass the normal checks and review. The
   slices leave the exact machine's results unchanged.
2. **Progress is safe.** Checks in `main` cover save states, Continue, Switch games, rewind, cartridge
   saves and reset on the runtime. The rules above are tested: states between the engines in both
   directions, states under another timing profile, states from earlier previews, cartridge saves
   carried between the engines, and the exact machine for other network play and input
   recordings. If a running game can move between the engines, it does so without losing input, sound,
   pending work or save data, and the reported engine follows. Capture and restore include pending
   work, as D30's [continuation proof](TESTING.md#native-continuation-before-adoption) asks.
3. **The Windows and Linux packages** contain the same runtime, and a game really runs on it from each
   package.
4. **The diagnostics report names the engine that runs**, and why if it is the exact machine.
5. **A rewrite of an interpreter is not slower than the one it replaces.** The research version,
   with C interpreters, [met the gate's speed limits](https://github.com/boburning/pinch64/issues/1896#issuecomment-8136579349)
   then in force, and the Rust version
   [met them too](https://github.com/boburning/pinch64/issues/1896#issuecomment-8158283009).
   A later rewrite of an interpreter is compared with the one it would replace, before it replaces
   it, by the [headless gate](audits/2026-12-22-native-builds-proposal.md#7-the-base-runtime)'s
   method: its games, with none excluded, its paired rounds and equal-work rule, and its rules for
   the sixth game and for reruns. The comparison is declared before its run, with the rounds
   planned and the smallest difference they can show. For each game the ratio of the old time over
   the new is read on the estimate with its interval, as the
   [December 28 direction](#december-28-speed-direction-for-native-builds) describes. The
   declaration says how a game is read as slower, and such a game fails the condition. The rewrite's speed against the exact
   machine is reported for each game. Until December 30, 2026 the speed limits were at least 1.5
   times the exact machine for each game, with the interval's lower end at 1.3. No reason was
   recorded for those values, and the owner
   [replaced them](https://github.com/boburning/pinch64/issues/2546#issuecomment-8230213979) for later rewrites.
   The gate's other marks, for named actions, sound and saves, are unchanged.

**The beta** also needs:

1. **The wider check of games passes** on one frozen `main` commit, with the features and defaults
   that ship. At least 90 different games count as checked, more than in the [earlier check of 89
   games and scenes](https://github.com/boburning/pinch64/issues/4#issuecomment-8142508180). Editions
   of one game count once. A game counts when it has run for more than two minutes of guest time on
   the runtime and did not run mostly on the exact machine. Before the scored run, the number of
   games, a digest of the private list, the pass rule and the rerun rule are posted on
   [#4](https://github.com/boburning/pinch64/issues/4) and independently reviewed. The result reports
   the time spent on the exact machine. After a change to the runtime, the rerun rule decides what is
   checked again.
2. **The Windows package runs a game on the runtime with a hardware graphics driver.**

Speed on real hardware is evidence for the release under
[#15](https://github.com/boburning/pinch64/issues/15) and not part of these conditions.

If the check of games does not pass and the faults cannot be repaired, the beta does not ship with the
runtime as its default, and the choice returns to the owner. A fault that threatens progress in a
preview is repaired before the next preview, or the next preview goes back to the exact machine.

These conditions qualify the runtime's use in a release. The owner may later
nominate a concrete beta candidate under the
[release criteria](IMPLEMENTATION_PLAN.md#11-beta-acceptance-criteria), judging
the actual build's usefulness and dependability within its supported scope.
Neither this runtime check nor a named native or enhancement result starts a beta
campaign or automatically nominates a candidate.

## D35 delivery boundaries

The owner approved D35 on December 29, 2026, as drafted in the
[assessment of that day](audits/2026-12-29-agent-autonomy.md#the-decision-for-the-owner) and
[recorded on #2430](https://github.com/boburning/pinch64/issues/2430#issuecomment-8203616231). On
December 30 the owner
[added the landing rule](https://github.com/boburning/pinch64/issues/2430#issuecomment-8204304082)
and
[seven clarifications](https://github.com/boburning/pinch64/issues/2430#issuecomment-8206833273),
and later that day
[removed the limit on the number of open explorations](https://github.com/boburning/pinch64/issues/2546#issuecomment-8229852033).
D35 gives agents standing authority to explore.

**What needs no decision of its own.** An agent may start, change and continue exploration when all
of this holds:

- **Objective.** The question serves an open issue whose effective priority is `now` or `next` and
  that is not paused. That holds for [#3](https://github.com/boburning/pinch64/issues/3) and
  [#4](https://github.com/boburning/pinch64/issues/4) as for any other issue. That issue, or a
  sub-issue of it, holds the record.
- **Isolation.** The work is a throwaway branch, worktree or draft that is not merged. Nothing
  lands in `main` while it is exploration; the landing rule below says when it may. The exact
  machine, the base runtime, defaults, shipped timing profiles, saves and packages stay as they
  are.
- **Nothing leaves.** Nothing is published, private inputs and results stay under the
  [private-input rules](../tools/bench/README.md#private-test-inputs), and there is no paid
  capacity, new service or contact with another project.
- **Budget.** One line of inquiry counts its agent session hours on the
  [bring-up guide's clock](audits/2026-12-26-bring-up-guide.md#3-the-clock) and reaches a
  checkpoint at every 12, as **Continuing** below describes. The hours of a verification run
  count, runs on a device included, as #2394 counted them. A follow-up question on the same
  approach continues that count. So does an approach that was parked and is taken up again, unless
  a fresh agent that took no part agrees that it is a new line of inquiry. Neither the number of
  open explorations nor the total hours of a line has a limit. An experiment the owner approved
  by name keeps the budget it was given.
- **Intent first.** Before the first hour the agent posts on the owning issue the question, the
  decision it informs, the comparison, the budget and what it expects to see. That statement is
  its claim. It does not wait for an answer. The
  owner stops or redirects the work with a comment or `work:paused`.

**What it may question.** An accepted choice in this register, a stopped or parked approach,
including one the owner stopped or parked, and a boundary that an earlier experiment was given,
as exploration that meets the conditions above. For a stopped approach the agent links the earlier
result and says what is different this time. Statements in D30, D33 and D34 that something is not
authorized, not reopened or returns to the owner still govern what a player runs, what is adopted
and what is claimed as verified.

**Continuing.** At every 12 hours since the last checkpoint, or earlier at a missed target, the
agent posts the checkpoint that the
[research rules](WORK_SELECTION.md#research-and-effectiveness) ask for. A discarded try is not a
missed target. A fresh agent that took no part reviews it. It extends the line to the
next checkpoint when the last tests changed what is known and the next test names a result that
could change a decision, and as often as that holds. Otherwise the line is parked with the
condition for revisiting it.

Until December 30, 2026 a line could be extended once, to 36 hours in total, and more was the
owner's decision. Twelve was the limit then used for one catalogue game, which was removed that
day because no reason was recorded for it, and 36 came from an agent's proposal. The owner
[replaced the stop with the checkpoint](https://github.com/boburning/pinch64/issues/2546#issuecomment-8230213979). The 12 hours now say when to
report and not when to stop.

**Landing.** A line of inquiry that succeeds may land in `main` by ordinary delivery, with no
further decision, when all of this holds:

- **Verified.** The claim that the work met the target it declared was verified as the research
  rules describe: the comparison fixed before the run, on the device the claim names, and
  recomputed by a fresh agent.
- **Off by default.** It is not offered to players. No default build, player, core option or
  release selects or offers it; only a developer or headless switch turns it on. Existing checks
  show the results of the exact machine and the base runtime unchanged.
- **Reviewed.** It takes the [independent review](DEVELOPMENT.md#independent-review) its risk calls
  for and `Required`.
- **Removable.** Its PR names the owning issue and the condition under which the code is removed.
  The session that lands it owns that removal until it hands the duty over on the issue. It is
  removed if no verified result supports it when this decision is reviewed.

Landing adopts nothing. Switching it on for players is the owner's decision.

**The owner's devices.** A run on a device the owner holds uses the access the owner has set up
and the [quiet-interval rules](DEVELOPMENT.md#shared-host-quiet-intervals). Where a run needs the
owner to do something, the agent asks once for the whole predeclared batch.

**What stays with the owner.** The objective and its priority. Anything that lands in `main`'s
runtime other than under the landing rule above, anything that a player runs, a default, a shipped
timing profile, a production compiler, renderer or runtime, and release support. A stop rule,
budget or condition that the owner set or approved for a named experiment or for the catalogue,
D33's working rules among them: D35 extends none of them, and a new line of inquiry runs
under its own count of hours. Publication, spending and the limits in [AGENTS.md](../AGENTS.md). A step
that cannot be undone.

**What stays as it is.** A result of exploration ranks what to verify and qualifies nothing. A
claim that a decision rests on needs verification as the research rules describe it. D30's
adoption conditions and [D34's conditions](#condition-for-switching-it-on) are unchanged.

**Review of this decision.** The agent that ends the fifth exploration under D35 posts on #4 the
owner decisions asked for, by kind, the explorations that led to a verified result or a changed
decision, the hours used, what landed under the rule above and any boundary that was crossed. The
owner then keeps, narrows or withdraws D35.

## Graphics portability

D07–D09 and D13–D14 remain the PC direction. D15/D16 and E04 remain bounded
experiments. CPU comparison can inform M2-05. Apple translation and
cross-renderer restore are conditional feasibility work. Preserve D21–D23 and
D29–D30 for guest execution and recovery. A second production renderer, a
different product support envelope or altered default fidelity needs owner
approval after evidence. See [renderer dispositions](GRAPHICS_STRATEGY.md#api-and-renderer-dispositions).

## Reconsidering a choice

The [December 11 assessment](audits/2026-12-11-architecture.md)
evaluated the choices at that revision. Use the [register](#register)
for their current scope. Evidence of
useful native entry or a recognized exact revision qualifies that claim.
Widening default execution requires the ordinary workload and recovery evidence.
Changing the production compiler, adding a production renderer or separate
native runtime, or broadening release support requires project-owner approval
after the applicable experiment and evidence.

Record the actual limitation, applicable contract, candidates, reproducible evidence, costs and decision in a focused change. Update this register and affected contracts; change the plan when scope, sequencing or acceptance changes. Retain the provenance of the old decision and remove failed experimental production paths rather than accumulating dormant backends. No benchmark count, compiler count or AI productivity claim substitutes for measured product behavior.

For details, read [architecture](ARCHITECTURE.md), [dependencies](DEPENDENCIES.md), and the [experiment register](IMPLEMENTATION_PLAN.md#9-experiment-register).
