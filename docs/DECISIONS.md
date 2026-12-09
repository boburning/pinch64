# Decisions

This is a navigation summary of the accepted [Implementation Plan v1.5 decision register](IMPLEMENTATION_PLAN.md#3-decision-register), including the December 7, 2026 compilation, automatic-quality, and tradeoff-policy updates and the December 8, 2026 D18 outcome for M2-03. It records design decisions, not delivered features. GitHub issues and the [Project](https://github.com/users/boburning/projects/3) track implementation and evidence.

**Approved** means an accepted contract or starting choice. A starting implementation may be replaced when evidence justifies it. **Proposed** recommendations have not become individually finalized APIs. **Experiments** require a concrete question and an adopt, narrow, defer or reject result; they are not an obligation to ship every candidate.

## Register

| ID | Decision | Status | Key constraint |
| --- | --- | --- | --- |
| D01 | One instance-owned canonical guest machine | Approved | All hosts, engines, rendering and state restoration use the same machine. |
| D02 | Rust core with bounded unsafe/foreign boundaries | Approved | Keep ownership explicit and unsafe/FFI obligations localized. |
| D03 | Reference execution plus executable semantic IR | Approved | Shared semantics show agreement, not independent hardware truth. |
| D04 | Separate CPU and RSP semantics within shared infrastructure | Approved | Share useful mechanisms without conflating processor behavior. |
| D05 | Deterministic guest time and explicit unfinished operations | Approved | Host scheduling does not define guest event ordering. |
| D06 | Guest caches/memory views distinct from host caches | Approved | Preserve observable guest state; acceleration caches are rebuildable. |
| D07 | paraLLEl-RDP as initial production RDP implementation | Approved starting choice | Qualify the integration's timing, state, visibility and VI contracts. |
| D08 | Current Vulkan tooling with explicit runtime capabilities | Approved | Qualify features/limits per actual host integration, starting with the PC; other-host evidence remains separate. |
| D09 | Retain paraLLEl-RDP's existing shader pipeline | Approved starting choice | Slang migration or replacement rendering needs a demonstrated reason. |
| D10 | Cranelift as first native CPU backend | Approved starting choice | Measure actual execution, reconstruction, compilation, memory and host behavior. |
| D11 | MLIR to LLVM, with ORC/JITLink if adopted | Conditional experiment | Evaluate selected workloads only after a concrete limitation warrants it. |
| D12 | Copy-and-patch compilation | Conditional experiment | Investigate a demonstrated compilation-latency or footprint problem. |
| D13 | Qt Quick/QML product frontend with shared Rust services and native presentation | Approved direction; integration unqualified | Qualify the first integrated slice before broad UI work. Retain useful SDL/native services and diagnostics; shared Android QML is preferred subject to its own evidence. [Frontend plan](FRONTEND.md) |
| D14 | Thin libretro adapter over the same core | Approved | Exercise lifecycle, input/output, serialization and graphics negotiation early. |
| D15 | Solver-assisted checks for selected transformations | Conditional experiment | Scoped arithmetic/vector proofs; no ordinary-play solver or prerequisite proof framework. |
| D16 | CPU rendering alongside GPU rendering | Experiment | Adoption requires benefits exceeding duplicated computation. |
| D17 | Parallel guest execution | Later experiment | Establish deterministic ordering and equivalence before overlap. |
| D18 | Evaluate paraLLEl-RSP against execution/state contracts | Approved for M2-03: comparator | Keep it as an external comparator. A bounded spike showed a local patch can add an instruction budget and pointer-free restore on a scalar probe, and found one upstream delay-slot divergence; reconsider integration in M3-01 only when measured microcode needs it. |
| D19 | Pinch64, public project, GPL-3.0-or-later original code | Approved | Preserve third-party terms and exact incorporated-source provenance. |
| D20 | Structured, reproducible agent investigation tools | Approved staged scope; detailed APIs open | M2-07 owns local control, observations and reproductions. Existing M4/M5 owners qualify their paths; stage richer divergence/reducers by demonstrated usefulness. [Delivery map](AGENT_TESTING.md) |
| D21 | Optional persistent compilation/AOT over the shared machine | Approved architecture and staged roadmap | Common state/time/memory/device contracts; safe in-session fallback; native exports separately evaluated. |
| D22 | Automatic performance and quality outside the guest machine | Approved architecture and staged roadmap | Adapt only qualified host quality; preserve guest timing, correctness and user intent. |
| D23 | Engineering tradeoffs, default experience, and development targets | Approved policy | One fidelity contract; sustained native-resolution 1× target before optional quality. Applicable local/cloud execution evidence supports routine work without owner-PC access; the PC remains the hardware-specific product/performance reference and other-device claims remain separately scoped. |
| D24 | First-class multiplayer on one deterministic machine | Approved for staged delivery | Qualify local play on the existing release path. Use frontend-owned libretro input synchronization as the early online route when qualified. Stage standalone rollback, connectivity and recovery in M6. Keep original console networking under hardware expansion. [Multiplayer contract](MULTIPLAYER.md) |
| D25 | Documented N64 peripherals in the shared guest machine | Approved objective and staged roadmap | Use observed bus/device behavior, explicit media/state and host commit boundaries. Qualify by game mode. Default to shared evidence-based hardware selection within the declared beta scope. |
| D26 | Player-owned progress, effective content identity and staged product integration | Approved architecture and roadmap | Keep direct open, one save owner and one deterministic machine. Qualify host trust boundaries and integrations in the existing stages. [Product roadmap](PRODUCT_ROADMAP.md) |
| D27 | Evidence-based automatic player decisions | Approved product principle and staged roadmap | Resolve by owner and scope. Explain effective behavior and protect progress. Reuse D22 and D24–D26, preserve the beta scope, and qualify claims at the affected adapter. [Automation contract](ARCHITECTURE.md#automatic-player-decisions) |
| D28 | Common enhancements through qualified presentation and opt-in game changes | Approved staged roadmap; implementation unqualified | Reuse existing resolution, pacing, input and progress owners. M6-20 owns visual enhancements; M6-25 owns scoped game changes and cheats, using M6-19 when content is patched. Preserve native defaults, frontend ownership and beta gates. [Scope and acceptance](ENHANCEMENTS.md) |

## D13 frontend delivery boundaries

The December 9, 2026 [frontend decision](FRONTEND.md) supersedes the planned
egui product UI and separate Kotlin product-shell assumption. Existing SDL3
desktop and Kotlin Android diagnostics remain implemented paths, not evidence
of a delivered Qt frontend. Keep application/session policy in Rust and use a
narrow bridge and native presentation adapter. Qt's documented Vulkan adoption
fits the existing renderer more directly; SDK/bridge, native-interface update
costs and Android behavior still need qualification.

M4-09 starts with an integrated renderer/session slice and an early packaging
proof, then completes the player journey. M4-05 owns Android product acceptance;
prepare its build/storage/lifecycle boundaries early under D23 without a new
AVD/phone or all-host PC gate. M5-05 owns delivered packages and recovery.
Slint is the strongest alternative if concrete integration evidence favors it;
do not maintain parallel complete product frontends. The [qualification](TESTING.md#frontend-integration-qualification)
and [reconsideration conditions](FRONTEND.md#decision-checkpoint) distinguish the
accepted direction from an implemented or measured result.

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

| Stage | Work packages | Evidence boundary |
| --- | --- | --- |
| Common contracts | M0-02 | Define exits, state and unfinished operations for the implemented diagnostic subset. |
| Demand JIT and safe lifetime | M3-02/M3-03 | Actual native execution, correct observations, visibility and transitions on the qualified PC backend; AArch64 native qualification proceeds separately when available. |
| Persistent reuse | M3-08 / E12 | Optional late-M3 evaluation after safe lifetime; validate artifacts and measure cold/warm benefit. |
| Preparation of known code | M3-09 / E14 | Optional after safe lifetime and the M3-08 disposition. Measure local observed code first. Qualify the incremental value of exact-revision hints before adoption. |
| Broader static discovery | M6-01 / E15 | Later evaluation after a dependable core and relevant host qualification. |
| Native exports/alternate runtimes | M6-02 | Separate architecture, runtime ownership, distribution and feature contract. |

Portable state cannot depend on generated host code. ROM identity alone does not validate a translation: guest-visible instructions, mapping/mode, target features and compiler/contract identity matter. A service-replacing native-port runtime does not automatically inherit snapshots, deterministic replay, rewind or libretro support. Persistent caching and preparation can be deferred without blocking M3 or beta.

Reuse research through established diagnostic, loader and compilation boundaries.
Use external metadata as scoped evidence and preparation hints, with local
validation against the observed guest instruction view. Avoid a separate
knowledge runtime. A negative persistent-code result can still leave a viable
in-memory preparation path through the same scheduler and compiler. Broad
recognition, profile-guided compilation and enhancements remain qualified
experiments. See the [ecosystem strategy](ECOSYSTEM.md).

## D22 delivery boundaries

M0-02 defines the guest/host measurement seam. M3-04/M3-05 and E16 establish available controls, state/history preservation and transition costs; M3-07 measures attributable costs. M4-04 supplies pacing and audio/deadline observations before M4-08 implements the shared policy. M4-05/M4-06 integrate Android/libretro, and M5-04 qualifies sustained behavior.

Live resolution changes remain conditional on renderer evidence. A fixed-scale or launch-only configuration is a valid baseline. Automatic mode cannot change guest clocks, timing/accuracy, required graphics behavior, or execution runtime. It separates temporary settings and learned hints from manual preferences, respects frontend ownership, and explains insufficient resources. It neither requires optional D21 caching nor adds another renderer/compiler prerequisite.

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
and latency margins; M4-08 applies conservative qualified Auto defaults; M5-04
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
services, with QML consuming local results. Source access and distribution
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

## Reconsidering a choice

Record the actual limitation, applicable contract, candidates, reproducible evidence, costs and decision in a focused change. Update this summary and the full plan when the decision changes. Retain the provenance of the old decision and remove failed experimental production paths rather than accumulating dormant backends. No benchmark count, compiler count or AI productivity claim substitutes for measured product behavior.

For details, read [architecture](ARCHITECTURE.md), [dependencies](DEPENDENCIES.md), and the [experiment register](IMPLEMENTATION_PLAN.md#9-experiment-register).
