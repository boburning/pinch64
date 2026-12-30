# Pinch64 Implementation Plan

This is the repository edition of the approved v2 unified-execution plan,
prepared December 6, 2026 and revised December 10. The [PC qualification sequence](#near-term-evidence-and-parallel-work)
was revised December 15. The plan defines product scope, milestone outcomes and
stable work-package IDs for Windows/Linux and Android, with a first-class
libretro core. Historical setup observations retain their planning-snapshot scope.

The [decision register](DECISIONS.md#register) owns current architectural
choices and delivery boundaries. The [README](../README.md) describes
implemented behavior; [issues](https://github.com/boburning/pinch64/issues)
and [Project #3](https://github.com/users/boburning/projects/3) own live status,
assignment and acceptance evidence. Planned capabilities do not imply delivered
support or measured performance.

Apply the current [host verification scope](TESTING.md#current-host-verification-scope)
and [D23 delivery boundaries](DECISIONS.md#d23-delivery-boundaries), which
supersede earlier additional-device milestone gates. [AGENTS.md](../AGENTS.md)
and [development policy](DEVELOPMENT.md) govern authorized work, review,
verification, integration and cleanup.

## Desktop player

The December 18 [D13 decision](DECISIONS.md#d13-frontend-delivery-boundaries)
selects a single Slint desktop player for Windows and Linux.
Keep the game view, window input and native dialogs in the
[Slint frontend](../crates/pinch64-slint/README.md) and session, progress and
recovery policy in the [Rust player service](../crates/pinch64-player/README.md).
[M4-09 / #370](https://github.com/boburning/pinch64/issues/370) records the
completed [cutover](SLINT_MIGRATION.md#5-work-packages-and-execution-order)
and [acceptance checks](SLINT_MIGRATION.md#6-final-acceptance-matrix).

M5-05 owns verification of the [delivered packages](../tools/package/README.md#standalone-player-candidate).
M4-05 owns later Android integration. Coordinate changes to the shared service
with the other adapters. Preserve earlier Qt results with their original
artifacts and keep published Qt and ICU sources available for those releases.
Repeat affected checks on the Slint player before claiming coverage.

## 1. Product goal

Open supported N64 images at intended guest speed with automatic hardware
configuration, dependable video/audio and controls, and safe saves and
restoration. Preserve ordinary cartridge execution and arbitrary supported RSP
microcode across standalone, libretro, Android and headless adapters. The
[initial scope](#initial-release-scope) and [beta gates](#11-beta-acceptance-criteria)
define the first product.

Establish generalized, increasingly automated whole-game recompilation and
native execution as a first-class long-term objective. Users supply original
ROMs; shared machine observations, program understanding and the best qualified
combination of interpretation, dynamic/static compilation and native work improve
execution without requiring per-game ports. The [strategy assessment](EXECUTION_STRATEGY.md)
defines feasibility and distinct capability claims; the
[unified execution sequence](#unified-execution-delivery) stages investment on
runnable slices. Whole-game preparation is not a beta gate. Expanding hardware
coverage follows the [peripheral inventory](PERIPHERALS.md).

Under [D33](DECISIONS.md#d33-delivery-boundaries), M6-01/02 own the
[factory test (E21) and parallel base runtime gate](#december-23-status).
These are headless research only, apart from the [December 26 amendment](DECISIONS.md#december-26-committed-direction).
The runtime gate passed on December 28, and [D34](DECISIONS.md#d34-delivery-boundaries) takes the base
runtime into the first beta. The December 20 [E20 checkpoints](#prepared-native-gameplay-and-transfer)
closed as superseded on December 23. The [candidate results](#december-22-status)
remain evidence within their original scope.
Ordinary-player delivery continues alongside this bounded research.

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
| Configuration | Default automatic hardware selection for verified cartridge revisions, required memory and standard controller/Pak paths, with manual control and generic launch for unknown images. Fixed rendering, native 1× by default with an optional 2× launch choice, that reports its effective setting and limits, with no automatic quality mode in the first beta ([D32](DECISIONS.md#d32-delivery-boundaries)). The standalone player runs games on the base runtime by default, once its [conditions](DECISIONS.md#condition-for-switching-it-on) are met, without an engine setting. The libretro core defaults to it on x86-64 too, with the accurate engine as an option |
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
- Product adoption of broader static discovery, native exports or AOT
  distribution. Useful analysis and authored native-service feasibility begin
  earlier under D29/D30. Persistent reuse and preparation of known code remain
  optional late-M3 work after the relevant native execution qualification.
- Additional emulated systems.

Games requiring unsupported peripherals must be labeled accordingly. The first release must not claim complete catalog support while excluding hardware needed by particular titles.

## 3. Decision register

The [decision register](DECISIONS.md#register) owns architectural choices,
statuses, rationale and delivery boundaries. Use it with the
[experiment register](#9-experiment-register) when evaluating a candidate.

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

Apply the [component ownership](ARCHITECTURE.md#ownership) and
[change boundaries](ARCHITECTURE.md#limits-and-change-boundaries). Split crates
when dependencies or deployment require it.

### 4.1 Proposed architecture for agent development

Use the [observation contract](ARCHITECTURE.md#investigation-and-evidence) to
advance to bounded stops, enqueue timed input, inspect state without side effects
and restore checkpoints. Keep selectively enabled mappings from guest PC through
semantic IR and Cranelift IR to host blocks, exits and helpers. Bound trace
buffers, output and truncation reporting, and keep formatting and allocation out
of instruction hot paths.

### 4.2 Proposed investigation loop and replay artifacts

Start from a [headless case](../cases/README.md) or existing renderer
capture. Reproduce to a shared guest boundary and compare canonical observations.
When a divergence needs more detail, narrow the interval with compatible
checkpoints and enable a bounded trace there. An input replay needs its initial
state, content and machine assumptions. Add reducers only for recurring work and
retain the fault, target, timing, resource history and initialization that
reproduce it.

For graphics capture, retain commands, source memory and updates, hidden state,
TMEM, VI and any feedback history used by the workload. Apply
[fixture and publication rules](TESTING.md#fixtures-reports-and-completion) to
captures containing game-derived data.

### 4.3 Agent-control delivery and qualification

[M2-07](https://github.com/boburning/pinch64/issues/454) provides reusable session
control, observable completion, isolation and bounded failure reports. Follow the
[delivery map](AGENT_TESTING.md#baseline-and-ownership) and
[qualification protocol](TESTING.md#agent-control-and-reproduction-qualification)
for each production adapter and packaged handoff.

## 5. Machine contracts and declared runtime boundaries

[Architecture](ARCHITECTURE.md) owns the contracts. The canonical machine
requirements below govern ordinary execution and every engine claiming machine
equivalence. A D30 [prepared runtime](ARCHITECTURE.md#prepared-native-runtime)
declares the shared services it consumes and its own execution, state and
artifact boundaries. It need not reuse the current live layout, helpers or
scheduler, and inherits no production feature qualification. Ownership, progress
protection, valid code lifetime, honest evidence, offline play and cost limits
remain common obligations. The ordinary machine's guarantees are unchanged.

### 5.1 Canonical guest state

See [canonical state](ARCHITECTURE.md#canonical-state-and-guest-time).

### 5.2 Time and interruption

See [guest time and resumable operations](ARCHITECTURE.md#canonical-state-and-guest-time).

### 5.3 Memory and instruction visibility

See [memory, code and execution](ARCHITECTURE.md#memory-code-and-execution).

### 5.4 Deferred graphics work

See [graphics, restore and persistence](ARCHITECTURE.md#graphics-restore-and-persistence).

### 5.5 Inspection and observations

See [observation contracts](ARCHITECTURE.md#investigation-and-evidence) and
[testing at an observable boundary](TESTING.md#observe-the-real-contract).

### 5.6 Execution engines

See [execution boundaries](ARCHITECTURE.md#memory-code-and-execution),
[code lifetime](ARCHITECTURE.md#shared-compiler-and-code-lifetime), and
[native services](ARCHITECTURE.md#native-specialization-and-services).

### 5.7 Frontend ownership

See [adapter ownership](ARCHITECTURE.md#ownership) and
[host quality control](ARCHITECTURE.md#automatic-quality-outside-the-machine).

### 5.8 Configuration and exceptions

M2 supplies the machine configuration and its modeled behavior. M4-01 resolves
hardware through the [shared launch contract](ARCHITECTURE.md#automatic-hardware-configuration).
Later hardware and host support use that same boundary. See
[effective settings and ownership](ARCHITECTURE.md#authority-and-effective-settings).

## 6. Subsystem implementation specifications

### CPU and native execution

Implement reference instruction families in reviewable increments: integer/control flow; loads/stores and address exceptions; control registers, interrupts, and translation; floating point; guest cache behavior.

Represent exact floating-point operations in terms of guest bit patterns and status. Initially use tested helpers where ordinary compiler operations do not express the required semantics. Optimize common cases only when equivalence is established.

Introduce a small executable IR after its reference semantics and observation boundaries exist. Begin with pure-operation constant propagation, dead-result removal, known-bit simplification, and safe local sequence reductions.

For native compilation, measure state spills, helper calls, guards, block dispatch, and timing work. An arithmetic-only benchmark is not a sufficient selection criterion.

If compile spans reveal material recoverable cost, [M3-07 / #10](https://github.com/boburning/pinch64/issues/10)
can compare fresh contexts with reusable Cranelift `Context` and
`FunctionBuilderContext` scratch on one compile path. Keep scratch with its
compilation owner and preserve each `JITModule`'s executable allocation,
publication and retirement. Discard unfinished scratch after an early failure
when the selected API cannot safely reset it. Compare the same corpus and flags,
cold/warm compilation, allocations, retained memory and affected player first-use
or frame tails. Exercise repeated success, failure then success, independent
modules/machines and eviction with unchanged exits and fallback. Retain fresh
contexts if the saving is immaterial or retained capacity and cleanup costs
outweigh it. A compile-time saving alone does not establish faster guest execution.

Choose a useful mixed region from measured work: arithmetic, ordinary memory
access and control flow. Reduce repeated mode checks, dispatch and state transfer
only where the memory, device and time contracts permit it. Batching must account
for every relevant observer, including active DMA and code visibility; a single
next-event value or a matching final state does not establish safe intermediate
behavior. Retain focused direct/independent stepping expectations for optimized
scheduling and report the provisional timing model used by the comparison.

After basic native execution is correct, add block chaining, guarded memory access, bounded background compilation, safe code publication, invalidation, retirement, and host executable-memory/instruction-cache management.

Compilation workers receive immutable inputs. Revalidate assumptions before publishing generated code. Restoring a state or changing code visibility must not leave stale links executable.

### Persistent compiled code and optional precompilation

For ordinary-machine compilation, reuse the selected guest-to-semantic-IR and Cranelift lowering path for demand compilation and preparation before execution. Keep instruction meaning and guest observation requirements explicit above the host compiler. Define only the private versioned execution boundary actually needed; a stable public module ABI, external compiler installation, or plugin ecosystem is not a prerequisite.

Distinguish three capabilities:

| Capability | Input and purpose | Roadmap |
| --- | --- | --- |
| Persistent compiled-code cache | Reuse compatible translations of previously observed and qualified blocks across launches. | M3-08 / E12, after M3-03 |
| Preparation of known code | Compile previously observed or reliably identified blocks before they are needed, without requiring complete static discovery. | M3-09 / E14, after relevant safe lifetime; in-memory preparation can proceed independently of persistence |
| Broader static recompilation | Investigate additional code discovery or larger translated regions without first observing every path execute. | M6-01 / E15; consume the chosen contract's decoding/loading/lifetime behavior. E20 separately evaluated preparation for a declared native runtime; later delivery needs its own qualification |

M3-08/09 and the validity/lowering requirements below retain their existing
machine scope. E20's initial preparation and runtime artifacts belonged to #3/#4;
extend a shared facility only for a demonstrated consumer and an explicit scope
decision. The E20 plan required neither cache adoption nor a faster CPU JIT.
Its integration control did not establish automatic discovery.

ROM identity namespaces artifacts; it does not establish execution validity. Validate actual instruction contents visible to the guest, addresses/mappings, relevant CPU mode, code-changing patches, target architecture/features, compiler inputs/version, and Pinch64's execution contract. Cover overlays, CPU/DMA writes, guest cache operations, mapping changes, and direct compiled links according to the guest visibility model. A RAM write must neither leave stale code executable when visibility changes nor prematurely replace instructions the guest still sees through its cache.

Evaluate existing Cranelift object/JIT facilities and its experimental incremental-cache primitives before adding custom compiler-artifact serialization. They do not supply Pinch64's guest validity, relocation/loading, publication, lifetime, or restore rules. Publish complete validated artifacts, retain code while any execution can reference it, and safely reject incompatible or incomplete cache data. Keep generated host code independent of serialized guest snapshots.

Known-code preparation remains optional and uses explicit, adjustable resource budgets. Ordinary execution handles new or unprepared targets within the running session. Use idle resources when useful, preserve foreground responsiveness, and measure the preparation cost as part of time to first usable output. Users should not need a compiler toolchain installation or a CPU-backend choice to play. Existing frontend lifecycle/resource contracts apply; portable guest state does not make host code portable between desktop and ARM64.

These CPU capabilities retain the existing RSP semantics and paraLLEl-RDP renderer. Any future RSP code reuse must preserve its separate state, scheduling, DMA/status, and instruction-visibility contracts. Native graphics/audio task replacements and game-specific enhancement hooks are not introduced by the cache/preparation packages. D28 owns enhancements and D30 owns native-service feasibility and any later separate runtime.

### Program understanding and native services

Start from one exact-revision source and one observed execution record needed by
a real investigation or compiler consumer. Resolve ROM offsets, virtual addresses,
loaded objects and code lifetimes explicitly. Scoped decompilation/IR recovery
can improve diagnosis, candidate discovery or existing semantic transformations;
add broader recovery or persistent storage only when a consumer justifies it.
Absent or rejected metadata leaves ordinary execution available. Selective
observations must account for collection cost; expensive tracing remains an
explicit analysis/development activity.

Descriptive records, validated execution candidates and behavioral substitutions
have different authority. Exact or relocation-aware recognition first supplies
diagnostic/preparation/optimization candidates. Current guest-visible instructions,
context and lifetime must validate execution. A similar function or SDK label
alone cannot enable a replacement. For machine-preserving substitutions, qualify
one native routine under E17 before expanding; E18 separately tests timer/message/yield services with
translated callbacks and an ordinary authored guest baseline.

Use the [D30 boundaries](DECISIONS.md#d30-delivery-boundaries) to classify the
result. The December 20 E20 plan called for evaluating qualified compiler/runtime components
integrated into Pinch64, consuming E17/E18 findings without requiring their
completion. It called for ownership, internal fallback, feature limits and early
state/resumption design, useful gameplay and transfer on a
different game using the frozen shared implementation. Track imported and learned
facts, manual descriptions and behavioral patches separately. Ordinary saves
and machine checkpoints are distinct compatibility claims.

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

See the [graphics strategy work-package map](GRAPHICS_STRATEGY.md#delivery-and-work-package-owners)
for the next capability, rebuild and portability slices.

### Adaptive performance and quality

The first PC beta renders at fixed native 1× by default ([D32](DECISIONS.md#d32-delivery-boundaries)).
When a later release enables Auto, D22 makes it the default only within a
qualified host/backend envelope. Its ordered objective is to preserve the machine contract, sustain the intended 1x guest speed with healthy audio and dependable presentation within the measured latency budget, and then maximize the quality permitted by the user. An FPS target cannot justify changing guest behavior. If the lowest permitted safe configuration cannot keep up, stop ineffective adjustments and explain the limiting resource. Full speed is a qualification target, not a guarantee on every device or workload.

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

Android adds actual power/thermal and lifecycle evidence when its later product qualification is pursued. Early portability and suitable authorized build/model checks remain useful; no physical Android or additional product-device run is required for the current delivery path. M0 defines only the measurement/ownership seam. M3 identifies PC costs and qualified controls, M6-27 supplies the shared controller after the first beta (D32), M4-05/M4-06 integrate their respective host contracts, and M5-04 measures the declared release scope. D22 is independent of optional persistent CPU compilation/AOT and introduces no new required renderer or compiler.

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

Retain the shared converter until a demonstrated quality, latency or recurring
maintenance problem warrants a comparison in [M4-04 / #11](https://github.com/boburning/pinch64/issues/11).
Compare conversion alone with the [existing SDL facilities](PRODUCT_RESEARCH.md#audio-and-progress-use-existing-host-facilities-deliberately),
keeping device and queue ownership fixed. Account for SDL's frequency-ratio
direction, inverse to the shared output-count multiplier, and consumption of
queued input after ratio/format changes. Check rational rates, impulse/sweep
quality, chunk splits, alternating queued rates, pause/restore and drift; compare
CPU cost and delay with unchanged guest PCM and time. Libretro keeps frontend
rate control and the shared portable path. Stop if there is no useful benefit
or maintaining two converters costs more than the demonstrated improvement.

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

M4-02 keeps [physical correction and logical player/port settings](MULTIPLAYER.md#local-player-experience)
at their declared scopes. M4-06 qualifies
[frontend/core analog conditioning](MULTIPLAYER.md#libretro-qualification-path)
without unintended stacked dead zones.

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

- **Desktop.** M4-09 qualifies ordinary play on the integrated Slint player
  with the shared session, save and settings owners. Follow
  the [player guide](../crates/pinch64-slint/README.md), [frontend stages](FRONTEND.md#delivery-through-existing-work-packages)
  and [player-facing and host boundaries](ARCHITECTURE.md#player-workflows-and-host-boundaries).
- **Android.** Prepare the bridge, loading, renderer and lifecycle boundaries
  under M1-04/M3-06/M4-05. Qualify file grants, input/touch, surface recreation,
  configuration and audio device/focus changes, background/resume and recovery
  after process death through the actual Android path. Process death recovery
  uses persisted progress. See the [optional AVD route](TESTING.md#optional-android-development-on-the-pc)
  and separate [host qualification](TESTING.md#current-host-verification-scope).
- **Libretro.** M4-06 owns the real frontend lifecycle, input/audio/video and
  serialization, controller choices, memory exposure and Vulkan negotiation.
  Qualify required Vulkan capabilities in a real frontend and keep queue,
  synchronization, presentation, pacing and save ownership with its adapter
  contract. See the [current core path](../crates/pinch64-libretro/README.md).

Use the [typed Rust interface](../crates/pinch64-player/README.md) between
the service and the window. Retire the proposed `cbindgen` comparison with the
old application C ABI. The renderer and other foreign interfaces keep their
own lifetime, layout and verification contracts.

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
| M2-06 | Integrate real audio, controller accessories, persistence, and complete modeled-state snapshots | M2-02 through M2-05 | A recorded gameplay scenario can execute, save, stop, restart, and restore deterministically for covered behavior, even below real-time speed. Preserve unfinished modeled operations and independent port, accessory and media state for the declared scope. Check sampled input, guest PCM and AI timing against independent expectations and compare effect ordering and continuation across pending SI, Pak and audio operations. M4/M5 qualify actual input and audible delivery on the shipped paths. Snapshots exclude host compiled artifacts. Cross-backend continuation is qualified when M3 supplies those backends. |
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
| M3-02 | Integrate and qualify Cranelift as the initial demand-compiled native CPU backend | M3-01 | Native code actually executes the declared semantic/exit corpus and a useful workload-selected mixed arithmetic/memory/control-flow region on the PC backend. Compare guest effects, event ordering, and precise exceptions against reference execution and independently specified cases, including intermediate exits. Attribute dispatch, guards, state reconstruction, fallback, compilation, memory and useful-output cost; qualify the production compiler dependency/unsafe boundary separately from a disposable probe. AArch64 build/emulated checks and later native qualification remain distinct; unavailable non-PC evidence does not block the qualified PC path. |
| M3-03 | Complete the selected native-code lifecycle, guarded fast paths, and safe engine transitions | M3-02 for the relevant host backend | Exercise publication, invalidation, active references, restore, helper ABI and reconstruction on the PC native backend. Exercise retirement of every implemented link type. Direct linking is optional. Overlay/code-visibility changes, unknown targets, timer/exception exits, active DMA and cross-backend restore preserve intermediate observations without stale execution, duplicate effects, or a coverage-induced restart. Share the owner with later prepared/recognized consumers; restore with generated artifacts absent. AArch64 native qualification stays separate; PC acceptance satisfies downstream PC dependencies. Capacity pressure and eviction preserve live-code lifetime and required effects; use a safe fallback/defer/failure path instead of silent loss or unbounded growth. |
| M3-04 | Qualify paraLLEl-RDP's existing Vulkan/shader pipeline on PC desktop/libretro; prepare other hosts | M2-05 and relevant fixtures | Covered PC results match the declared independent reference/comparison policy, with actual frontend capability negotiation. Record other-host integration work and unverified native behavior separately. For D22/E16, describe only implemented quality controls, supported values, measurement availability, and live versus startup-only restrictions. Missing Android evidence or live-scale support does not block the qualified PC baseline. |
| M3-05 | Integrate GPU work with conservative source-version, completion, and resource-generation dependencies | M3-04, M2 memory/timing | CPU/DMA/GPU overlap preserves source versions and visibility; old GPU work cannot overwrite restored state. Any D22 live control must preserve native/hidden/TMEM state, pending effects, and enhanced feedback/history, with an acknowledged application boundary and bounded change/rollback cost. Unqualified changes remain startup-only; E16 findings do not require a replacement renderer. Demonstrate renderer-backed continuation including TMEM, feedback/readback, imported/mirrored memory and generation-safe restore before claiming that path for netplay. |
| M3-06 | Complete PC Vulkan libretro integration and prepare Android resource rebuilding | M3-05 for the relevant host path | One renderer operates through the PC desktop/libretro paths; covered restore/recreation cases retire or detach obsolete host work. Android preparation uses suitable PC-based checks; AVD execution is optional, with native resource-recreation evidence pending separately. PC acceptance requires neither an AVD renderer pass nor phone testing; full Android product qualification remains M4-05. |
| M3-07 | Measure and remove dispatch, compilation, upload/readback, and synchronization costs; expose D22 host measurements | Profile runnable M2/host/renderer slices. Final claims consume qualified M3-03 execution and M3-04/05/06 integration as applicable to the measured path. Libretro negotiation gates its own claim. | A reproducible end-to-end PC benefit appears without observation mismatches or disproportionate memory/cold-start regressions. Distinguish guest speed, VI, game-produced frames where observable, presented frames, CPU/RSP/GPU work, waits, and cold/recurrent compilation. Compare controlled variants with common optimizations such as idle handling accounted for, then compare the fastest qualified complete path. Prioritize the measured bottleneck. Apply D23's native-resolution baseline, including first-use and bounded-resource costs when affected. Measurements identify overlap, mode, validity, and missing capabilities without adding frame-path waits; paced/sustained PC qualification follows M4/M5. |
| M3-08 | Evaluate and qualify persistent reuse of compiled CPU blocks | M3-03, E12 | If eliminating all repeated compilation would save too little time for the workload studied, the evaluation can stop before building a cache. Record the measured upper bound, open questions and what would warrant another trial. To qualify reuse, execute compatible cached native blocks across process launches. Reject incompatible/incomplete artifacts and changed guest-visible code. Validate mapping/visibility, compiler/target/contract identity, loading/publication/retirement, and restore with caches absent. Compare cold/warm compilation, frame-time, memory, and disk costs against the qualified demand-JIT baseline. Optional late-M3 work: record adopt, narrow, defer, or reject without blocking M3 or beta. Changing cache capacity or artifact version preserves ordinary saves and compatible snapshots; bound storage and safely evict or rebuild disposable artifacts. |
| M3-09 | Evaluate optional preparation of known CPU code before execution | Relevant M3-03 qualified lifetime; E14. Include adopted M3-08 reuse when available, without making its disposition a gate. | Compare bounded preparation from local observations with ordinary demand execution and any qualified reuse. Test exact-revision metadata only for a gap in local coverage, against the same preparation budget. Preserve ordinary execution for unknown, modified and rejected inputs. Include first-use cost, unused work, compile-related frame-time tails and foreground pressure. Record a disposition without gating M3 or beta. |

**Exit:** qualify the smallest useful production backend combination while retaining the existing shader pipeline. Demonstrate meaningful, reproducible integrated gains from the selected accelerators, with actual execution coverage and attributable CPU, RSP and rendering costs reported separately. The combination may retain the reference CPU; native CPU superiority is not an M3 or beta prerequisite. A correct but slower CPU backend may remain experimental without a performance-adoption claim. Record the runtime GPU capability profile and remaining integration limits, including D22 eligible controls and E16 findings. Under D32, the first beta retains fixed native 1×; later automatic control needs its own pacing and qualification.

This selection preserves correctness, code lifetime and restoration requirements.
It does not complete M3-07/#10 or waive #1264 and the applicable M4/M5 installed
player speed, audio, latency or delivery budgets. Missing integrated evidence
remains open; RSP or renderer gains are not native-CPU gains.

M3-08 and M3-09 are explicitly optional follow-on evaluations after the first native backend and code lifecycle are qualified. They may proceed during late M3 or be deferred beyond the initial release. Neither becomes an implicit dependency of M3-07, M4, M5, or beta acceptance. The required fallback, timing, and snapshot contracts apply to the ordinary JIT regardless of whether either optional capability ships.

If Cranelift exposes a material limitation, preserve the machine and IR contracts while testing a bounded alternative. If paraLLEl-RDP exposes a material integration limitation, identify whether a focused adaptation can resolve it before proposing a replacement. Alternative compilers, a new renderer, and shader-language migration are not automatic M3 requirements. Remove unsuccessful experiments rather than maintaining permanent user-facing engine choices.

### M4 — Complete desktop/libretro workflows, then Android

**Outcome:** users can open, play, save, suspend, and return without understanding emulator internals. Complete the desktop/libretro paths qualified on the PC first; retain other desktop OS and Android product qualification as separately scoped work without requiring another native device now.

| ID | Work package | Depends on | Acceptance |
| --- | --- | --- | --- |
| M4-01 | Complete offline automatic image and hardware configuration, and narrow exception records | M2-02 and M2-06 usable boot/device slices. Qualify on the selected M3 paths as they become available. | One default Rust resolver serves all adapters. Verify exact-revision boot memory/save and independent port/Pak choices, selected modes, safe fallback, conflicts and explicit overrides. Preserve existing progress and hold the session stable through catalog changes. Own bounded raw/ZIP content preparation for ordinary Open, independent of an optional library. Keep canonical identity and hardware inputs equal across wrappers. Evaluate 7-Zip for PC beta under the same resource and correctness contract. [Loading qualification](TESTING.md#compressed-cartridge-qualification). [Configuration cohorts](TESTING.md#automatic-hardware-qualification). |
| M4-02 | Deliver input defaults, remapping, hotplug, local multiplayer and accessory persistence | Runnable M2 input/accessory/session slices; M4-01 for automatic choices. Qualify the declared delivered host paths. | Default controls pass the stick and C-button checks. Distinguish absent from connected-neutral input on each of the four ports before durable product settings depend on the shared contract. Verify two-, three- and four-player assignments, identical devices, keyboard/controller mixes, title-specific dual-controller layouts and reconnects. Preserve per-port Pak ownership and verify standard virtual Pak selection, note/format and safe interchange for the declared scope. Preserve media ownership and progress through restart, physical reconnect and qualified guest-timed manual swaps. Route independent rumble and stop it on pause or detach. Consume M4-01 for automatic choices. |
| M4-03 | Complete durable save writes, snapshot compatibility behavior, and recovery | Ordinary saves: usable M2 media/session slices. Rendered snapshots: M2-06/M3-05; native continuation: relevant M3-03 behavior. | Interrupted writes preserve recoverable data; incompatible states fail clearly. State each introduced format's identity and supported conversion/import/rejection policy; failed decoding, conversion or media replacement preserves active state and recoverable originals. Keep one writer per medium, qualify conflicts/replacement on the supported storage scope, verify the effect of older snapshot loads on later commits, validate effective hardware and media during restore and migration, protect separate cartridge/Pak owners and provide a confirmed-progress export and recovery policy for any online integration that consumes these APIs. |
| M4-04 | Implement host pacing, audio resampling/buffering, and latency instrumentation | Runnable M2 audio/video/session slices for implementation; qualify final budgets on the declared M3/host paths. | No accumulating drift; field timing remains correct; latency and stalls are measured. Choose the smallest reliably sustainable buffering/queue margins with measured stability margin, minimizing avoidable host delay while respecting frontend ownership. Supply D22 with valid deadline, queue, audio-health, and mode signals; separate clock synchronization from quality control and exclude pause/speculation from normal measurements. |
| M4-05 | Complete Android surface/audio/lifecycle, process-death recovery, and adaptive-policy integration | Early build/bridge/model slices: existing M1/M2 interfaces. Android product completion: relevant M3 resource behavior, M4-03, M4-08 and M6-27 for adaptive integration; follows initial desktop/libretro qualification. | Qualify D13's shared Rust/Slint direction with the Android-native adapter and platform services; investigate build/model boundaries early without a new PC gate. Preserve the Kotlin diagnostic until its useful behavior has a verified replacement. Ordinary background/return workflows recover without resetting unrelated guest state or losing saves. Qualify per-device multiport input and reassignment and continued or recoverable storage access after removal or suspend for Android. Consume M4-01 and recover saved effective hardware and media bindings across lifecycle changes. Integrate available thermal/power signals and qualified controls, cancel obsolete changes on resource recreation, and restrict adaptation when signals are absent. Required for the Android release, not for the first desktop/libretro beta. |
| M4-06 | Complete libretro options, serialization, memory/device interfaces, and adaptive-policy integration | Basic options/input/memory: runnable M2/host slices. Final graphics/restore: M3-06 and applicable M4-03; M6-27 for later adaptive integration. | Consume M4-01 for automatic defaults and respect frontend selections. Frontend execution and standalone execution preserve equivalent guest behavior for matching effective configuration. Verify negotiated input/device and save ownership with real frontend support or refusal, including independently absent/connected ports and correct region/rate reporting for the claimed NTSC/PAL scope. Apply only qualified core-owned controls; respect frontend pacing/audio/shaders/geometry and available metrics, with no competing limiter. Verify startup-only or restricted operation where live controls/measurements are unavailable and freeze unqualified speculative adaptation. Honor actual frontend serialization size/buffer/lifetime constraints in the adapter without freezing the internal Rust layout or standalone format. Qualify real frontend multiplayer with four ports, persistence ownership, repeated state restore and the tested rendering context. Record actual rollback or lockstep; online remains optional for the first beta. |
| M4-07 | Conditionally add opt-in rewind/runahead integration after restore correctness and measured benefit are demonstrated | M4-03, M4-06, E10 | Nonblocking for M4 and beta: repeated restoration is stable, speculative side effects are controlled, and resource costs justify adoption. Enable only for paths whose writes, output and external reads can be safely contained. Reuse qualified checkpoint and output-isolation behavior without making rewind/runahead a netplay dependency. |
| M4-08 | Deliver the beta's fixed native quality setting, its explanation and bounded startup recovery | M4-04 sustained observations; qualified native configuration and capability evidence from M3-04/M3-05 | Under [D32](DECISIONS.md#d32-delivery-boundaries) the first beta renders at fixed native 1× by default with no Auto mode. In the standalone player, show the effective setting and its reason, and explain when sustained pressure persists and no picture setting can help. Keep the bounded startup policy in [Launch, output and device continuity](#launch-output-and-device-continuity). Change no guest timing, rendering or pacing. The shared automatic policy moves to M6-27. |
| M4-09 | Replace Qt with Slint and complete the standalone player journey | Early slice: runnable M2/M3 session/renderer behavior; full journey: usable M4-01/02/03/04 and M4-08 slices | Verify the [single Slint cutover and A01–A20](SLINT_MIGRATION.md#6-final-acceptance-matrix) against the integrated revision. Keep the evidence for integrated gameplay from W2 with the affected build. Use the scoped [frontend qualification](TESTING.md#frontend-integration-qualification). From clean settings, open and play a supported image with a default controller or keyboard, pause and return, and manage progress and accessories. Show effective automatic and manual per-port selections, explain conflicts and unavailable modes with practical next actions, and provide accessory changes and return to Auto. A player can finish the journey using documented accessible controls and recover from representative failures using the explanation shown. Exercise accessible seat assignment, reconnect, accessories and progress ownership for local play. Exercise ordinary Open, drag-and-drop and positional launch with raw and ZIP games, explicit selection for multiple members, cancellation and retry. Exercise focus/exit and recoverable failures. Record interventions and the affected host/backend. |

**Exit:** demonstrate the default journey through M4-09 and equivalent guest
behavior plus frontend-owned workflows through M4-06 on the qualified PC paths.
M4-02, M4-03 and M4-04 qualify local play, data integrity and paced output.
M4-01, M4-02 and M4-03 can advance against accepted slices of their shared
interfaces. M4-05, M4-06 and M4-09 consume the resolver and qualify its
adapter-specific behavior.
M4-08 owns the beta's fixed native setting, its explanation and the bounded
startup policy (D32). For the first beta, M4-06 keeps fixed native rendering with
no core-owned quality control. For a release that enables Auto, M6-27 owns the
automatic policy, which M4-06 and M4-05 then consume for their hosts, and
qualified fixed or startup-only resolution remains valid. Android completion
requires M4-05. M4-07 is optional.

### M5 — Compatibility expansion and beta qualification

**Outcome:** a coherent, dependable beta with demonstrated useful product value
and a clear support envelope under the [beta criteria](#11-beta-acceptance-criteria).

| ID | Work package | Depends on | Acceptance |
| --- | --- | --- | --- |
| M5-01 | Expand regression coverage by hardware behavior and failure mechanism | M2 onward | Fixes improve shared behavior and new regressions have reusable reproductions. Use [optional TAS controls](../tools/bench/README.md#test-gameplay-with-a-tas-recording) for input-dependent gameplay. Peripheral cases cover their distinct protocol, persistence, timing or host failure mechanisms. |
| M5-02 | Maintain a compatibility inventory with exact image revisions and evidence levels | M2 onward | Record the [evidence level](TESTING.md#compatibility-evidence-levels), defaults and interventions, requirements and limitations by mode, and changes since comparable evidence. Maintain a machine-readable source for the release inventory with independently scoped evidence origins. Reference M4-01 hardware claims by exact revision and mode. |
| M5-03 | Compare against appropriate existing emulators and subsystem implementations | Relevant workloads from M2/M3 | Use hardware evidence for guest expectations where available. Compare current alternatives at equivalent accuracy and settings and test the default player workflow separately. [Reuse applicable evidence](TESTING.md#external-performance-comparisons). |
| M5-04 | Qualify sustained performance, any enabled automatic quality, and workflow reliability for the declared release scope | Applicable PC M4 workflows including M4-08; M4-05 only for a later Android release | Demonstrate that the declared PC host/workload scope meets measured product budgets and disclose unsupported capabilities. The first beta qualifies fixed native 1× only ([D32](DECISIONS.md#d32-delivery-boundaries)), with the engine it ships as default ([D34](DECISIONS.md#d34-delivery-boundaries)). For a release that enables Auto, compare it with fixed qualified settings under actual pacing using guest speed, deadline/tail behavior, audio health, latency, transition cost/frequency, quality recovery, memory, and relevant sustained conditions. Preserve canonical state and visual continuation; report restricted controls honestly. Steam Deck and other-device runs are optional for now, with no mandatory handheld floor or implied support. |
| M5-05 | Produce reproducible packages, diagnostics, release notes, and recovery instructions | Applicable M4 host workflows, including M4-09 for desktop; M4-05 only for Android | Repeat the qualified journey from the delivered package, including standalone ZIP Open. Deliver M4-09's Slint player with pinned native/runtime inputs, embedded UI resources, clean setup and applicable source/notices without a Qt SDK or checkout. Retain historical Qt source obligations for published builds. Where existing data is applicable, verify the supported upgrade or explicit incompatibility and recovery path. Preserve progress and manual preferences across disposable cache or hint rebuilds. Verify recovery guidance and deliberate diagnostic export for shipped behavior. Disclose unsupported modes and accepted media interchange paths. Record integrity, provenance, redistributed-component obligations and symbol identity for each release artifact. Stage [release channels and updates](#release-channels-and-updates) and [optional portable mode](#optional-portable-mode) against the acceptance for each enabled route. |

**Exit:** the beta criteria in Section 11 are met. Claims follow observed coverage. A finite test list does not establish universal perfection.

[Optional gameplay research](#gameplay-research) can run alongside M5-01.
Its results add no beta requirement.

#### Release channels and updates

M5-05 [#41](https://github.com/boburning/pinch64/issues/41) owns the
[approved Preview/Stable model](PRODUCT_ROADMAP.md#preview-and-stable-updates).
This is staged roadmap work. The [current release procedure](DEVELOPMENT.md#preview-releases)
publishes previews from `main`; Stable publication, release-branch eligibility
and an in-app updater that installs still need implementation and qualification. In-app
updating adds no prerequisite to the existing preview announcement or PC beta.

Keep one normal integration branch, `main`, with versioned release branches
when stabilization or supported maintenance needs a separate line. Preview can
carry a candidate from that line as well as development builds. Qualify the
exact source and delivered package before selecting it for Stable. Preserve
immutable version, commit and artifact identities; repeat affected checks if
changing the embedded version requires a rebuilt package. Stable publication
does not depend on completing every update convenience below.

| Delivery boundary | Acceptance before enabling it |
| --- | --- |
| Stable or release-branch publication | Extend tag validation, branch protection, integrated `Required` evidence and release gates to the intended source line before using it. Preserve independent review and verification of the delivered package. Record the supported series and fix/backport owner. Publish and verify complete assets before advancing a channel; a failed publication leaves the previous complete release available. Keep the website and updater tied to the canonical release record. |
| Update discovery and channel selection | Offer bounded automatic checks, a manual check, release notes and skip/disable controls. Identify channel, build, target and package type. Keep an unavailable Stable channel explicit. Verify update authenticity using an established signing mechanism and a trusted key, with key replacement and withdrawal/recovery documented. A checksum beside an archive alone is insufficient. Failed or unavailable checks leave offline play usable. |
| Automatic installation | Start with the supported Windows distribution and qualify the Linux route according to its packaging owner. Stage and verify the complete application bundle before replacement, using a separate updater where required. Apply only after normal shutdown and save handling for every player instance sharing that installation. Verify interrupted downloads, invalid signatures, wrong targets, insufficient space, locked files and failed startup leave a usable installation or an explicit recovery route. Package managers and libretro frontends retain their own update ownership. |
| Quieter update behavior | After installation and recovery qualify, offer opt-in automatic download and installation at the next launch. Keep control of update timing with the player and avoid interrupting a running game. Add delta downloads or other conveniences only when their benefit justifies maintenance. |

For Preview to Stable, default to following Stable when it catches up; an
immediate downgrade is explicit and must pass data-compatibility checks or
provide a safe refusal/recovery route. Do not silently send Preview users to an
older release candidate. Preserve cartridge/Pak progress and manual preferences
outside the replaced application, retain recoverable originals for migrations,
and distinguish binary recovery from restoring user data. Never automatically
replace newer game progress with an older backup. Explain rejected snapshots
under [D31's state contract](DECISIONS.md); cross-version snapshot
migration is not promised. Reuse [shipped-artifact qualification](TESTING.md#product-boundary-qualification)
with representative existing profiles, including channel changes and recovery.

The Slint player has a first part of update discovery: a manual check that names
the newest published release and opens its page in the browser. It trusts GitHub
over HTTPS, builds the page's address from the checked tag and downloads
nothing. Automatic checks, a channel choice, skipping a version and signed
updates keep the acceptance above.

Use the existing GitHub release/site infrastructure and authorized capacity.
Keep updater-library and package-format choices open until the actual bundle,
authentication and recovery path is demonstrated. Preserve the existing
cost/privacy limits and qualify Android separately.

##### Optional portable mode

M5-05 [#41](https://github.com/boburning/pinch64/issues/41) owns this optional
package/profile route. Reuse [#419](https://github.com/boburning/pinch64/issues/419)
for remembered content paths and [#36](https://github.com/boburning/pinch64/issues/36)
for progress safety; require the relevant behavior, not closure of those packages.
This adds no preview-announcement or first-PC-beta gate. Qualify portable mode
before offering a download labelled Portable; the ordinary ZIP/default-profile
updater trial can proceed independently.

The [preview.13 player guide](https://github.com/boburning/pinch64/blob/e30e12660e1003ffa4d5834b2ce6706ae72a1731/tools/package/PLAYER.md)
describes an install-free Windows ZIP and an explicit `--profile` directory.
That is a foundation, not evidence that moving a complete portable setup works.
Plan the same executable and existing package formats with two storage modes:

- **Ordinary:** retain the existing per-user profile locations and launch behavior.
  Replacing or deleting the application folder leaves that separate profile intact.
- **Portable:** add an explicit persistent marker and a launch option. A supplied
  `--profile` takes precedence; otherwise portable selection uses a named profile
  directory beside the application. Derive the root from the package location,
  independent of the working directory. For AppImage, use the outer image's
  location, not the temporary mounted executable directory.

Keep Pinch64-owned persistent data under the selected profile: saves, Paks,
compatible states, preferences, mappings, durable selections/history and managed
caches or logs. Show the active location and provide an Open profile folder action.
Explain an unavailable or unwritable selected profile; never silently switch to
AppData or another profile. A writable user location is the normal remedy, not
administrator execution. Keep ordinary OS temporary/runtime facilities separate;
do not promise that the host leaves no traces.

Persist in-tree games-folder, recent-game, patch and cheat references relative
to a stable portable root. Keep deliberately external files external, explain
missing locations and never copy a collection automatically. Revalidate
machine-specific device choices and cache compatibility after a move; rebuilding
indexes or native/graphics caches must preserve progress and manual preferences.
Same-OS relocation is the initial promise. Cross-OS path/history portability and
cross-version state compatibility require separate evidence.

Keep replaceable application payloads separate from the portable profile.
Switching modes or adopting an existing profile is deliberate, preserves the
original and does not silently merge profiles. Updates preserve the selected mode
and newest progress under the [existing update contract](#release-channels-and-updates);
binary rollback never restores older saves automatically. Preserve recoverable
originals for format migrations and refuse incompatible data safely.

Label the current Windows download as an install-free ZIP. Any download explicitly
labelled Portable must enable the qualified mode already. Use the same build and
packaging pipeline; no separate installer, mandatory first-run storage question,
paid service or external-launcher pilot is required. Keep shell integration opt-in.
Maintain bundled runtime dependencies and state the actual OS/architecture/driver
requirements. Removal guidance distinguishes application files from profiles:
deleting the whole portable tree also deletes its data. A future conventional
uninstaller preserves user progress by default and offers data deletion separately.

**Acceptance for a download labelled Portable:**

| Check on the delivered package | Required observation |
| --- | --- |
| Selection and isolation | Ordinary default, explicit profile and portable selection use their documented roots; an ordinary and a portable copy coexist without switching or merging profiles. |
| Relocation and cold return | Rename/move a folder with spaces and Unicode, change a Windows drive letter and launch from an unrelated working directory. Earned cartridge/Pak progress, preferences and in-tree game/patch/cheat references survive a cold restart. Test each advertised ZIP/AppImage route, including the outer AppImage path. |
| Missing content and write failure | Missing external content, an unwritable profile and insufficient space produce actionable failures without another profile being used or existing progress being damaged. |
| Adoption, upgrade and recovery | Copy an existing profile deliberately, preserve the original, update a declared real package pair and reuse applicable interruption/recovery checks. Retain mode and newest progress through binary recovery or explicit incompatibility. Verify documented backup and removal behavior with disposable copies. |
| Clean host and scope | Run as an ordinary user outside development paths, with runtime/driver prerequisites recorded and Windows runtime deployment checked without relying on a developer installation. Retain exact package identities, observations and untested limits; documentation or a parsed flag alone does not qualify portability. |

**Player guide.** [#2041](https://github.com/boburning/pinch64/pull/2041)
added portable mode to the guide. The owner dropped the clean Windows start
as a condition for the guide.

[Windows Preview 16](https://github.com/boburning/pinch64/issues/41#issuecomment-8104192951)
kept ordinary and portable progress separate. In both launch orders the
returning game accepted fresh keys without a click or manual resume.
A deliberate pause survived the switch. Keep the pause and resume
workaround for [Preview 15](https://github.com/boburning/pinch64/issues/41#issuecomment-8087213524).
On a [full Windows memory drive](https://github.com/boburning/pinch64/issues/41#issuecomment-8092753205),
the Preview 15 ZIP protected both cartridge and Controller Pak saves,
copied current progress to another drive and recovered after space was
freed. A clean Windows start and moves between computers remain untested.
Linux passed the [full disk](https://github.com/boburning/pinch64/issues/41#issuecomment-8041096512)
and [profile isolation](https://github.com/boburning/pinch64/issues/41#issuecomment-8044189796)
checks. A download labelled Portable still needs the whole table.

Use [Windows Terminal's explicit portable mode](https://learn.microsoft.com/en-us/windows/terminal/distributions#windows-terminal-portable),
[VS Code's profile migration and update guidance](https://code.visualstudio.com/docs/setup/portable)
and [AppImage's data-location distinction](https://docs.appimage.org/user-guide/portable-mode.html)
as precedents. They do not establish Pinch64's runtime acceptance.

##### Package and updater qualification

Keep the complete delivery path within the [**$0 upfront and $0 recurring** budget](../CONTRIBUTING.md#files-privacy-costs-and-license).
Use an established updater's package/feed facilities and existing release hosting.
The delivery boundaries above remain the acceptance contract.

**First, Windows ZIP.** Trial one maintained updater on the
[Slint ZIP player](../tools/package/README.md#make-a-candidate).
The ordinary profile route can qualify independently; apply
[portable-mode acceptance](#optional-portable-mode) when supporting that route.
Declare a supported pair of versions. Play and save on the older package,
update, relaunch from a cold start and resume the newest cartridge and Pak
progress with the same preferences. Current archives need one documented manual move to an
update-capable package that preserves or deliberately adopts the existing profile.
Qualify authenticity, normal shutdown of all instances, failure recovery and
offline launch before enabling the relevant update behavior.

**Then, Linux AppImage.** Prefer AppImage as the single direct Linux format for
Stable and Preview, retaining the existing tarball until the replacement passes.
Target the Slint player, with first launch, bundled UI/native resources, host
graphics compatibility, existing profile adoption and authenticated updates on
the declared Linux targets.
Apply the same real-package upgrade proof to this route.
AppImage alone does not supply an updater or universal host compatibility.
Steam Deck support remains separately qualified.

Keep the UI in Slint and channel/progress policy in shared Rust services. Reuse the
chosen updater on Linux if it qualifies; introduce only the integration each
route needs. A custom protocol, server, launcher or multi-engine framework is
unnecessary. The [distribution research](PRODUCT_RESEARCH.md#release-and-update-evidence)
retains candidates and evidence without selecting a dependency.

**Expand only with the supported promise.** Qualify skipped-version upgrades,
changed/removed runtimes and any bridge release when those paths enter scope.
Full-bundle updates and explicit recovery are sufficient initially. Installers,
Flatpak, additional formats, deltas and automatic health rollback remain deferred
until an observed benefit justifies their maintenance. Package managers and
libretro frontends retain update ownership.

Android's later baseline remains a release-signed direct APK under M4-05, with
application/signing identity, key backup and version ordering established before
publication. Apple Silicon remains a no-fee feasibility track under the existing
graphics/product acceptance before direct app delivery. M5-05 owns their eventual
package updates; a separate Mac updater project is not scheduled now. Qualify
actual OS approval and Android verification requirements before promising quiet
updates. These tracks add no prerequisite to the existing PC preview or beta.

### M6 — Enhancement and hardware expansion

Integrate newly qualified protocols and media through the existing shared
hardware resolver and save/transition contracts. Keep staged hardware scope
in the [inventory](PERIPHERALS.md#configuration-entry-points).

M6 also owns execution and native research. Begin bounded slices when their
consumed interfaces exist; qualify product adoption after the relevant core and
host path is dependable. Use measured benefit, user demand and ongoing support
cost to decide which extensions merit continued work.

| Candidate | Qualification before adoption |
| --- | --- |
| Further rendering and presentation options | D28 stages explicit scaling, filtering/VI appearance, shader and capture controls in M6-20 over qualified D22 capabilities. Preserve native memory, feedback/history, depth and VI. [Visual scope](ENHANCEMENTS.md#visual-enhancements) |
| Widescreen, frame-rate conversion and texture replacement | M6-25 plans scoped opt-in game widescreen/FPS changes; M6-20 owns texture-pack pilots and separate interpolation evaluation. Native game widescreen, host crop/stretch and wider game geometry remain distinct. Broad compatibility/catalog coverage remains later work. [Game scope](ENHANCEMENTS.md#game-enhancements-and-cheats) |
| Fast-forward, slow motion, capture and replay | Reuse M4-04 pacing/audio/input and M4-09 controls for optional speed modes; M6-20 owns capture and M6-21 deterministic replay/frame advance. These additions do not expand beta gates. [Speed and progress scope](ENHANCEMENTS.md#speed-input-and-progress) |
| Rewind, run-ahead and input-latency enhancements | M4-07 evaluates these after restore/state correctness and measured latency and resource cost. Scope support to the actual host/frontend and contain irreversible save, audio and rumble effects. |
| Cheats and debugging | M6-25 plans a scoped player-facing cheat pilot with explicit compatibility, activation/removal and state/replay identity. Existing diagnostics and M6-22 retain developer tooling. [Game scope](ENHANCEMENTS.md#game-enhancements-and-cheats) |
| RetroAchievements | [M6-26](https://github.com/boburning/pinch64/issues/973) qualifies a supported libretro frontend first, then stages optional standalone integration. Verify memory exposure, content identity, lifecycle and service eligibility; qualify Casual and Hardcore separately. Ordinary play remains offline and account-free. |
| Standalone netplay | M6-03 through M6-05 stage deterministic simulation, LAN/direct play and optional online connectivity and recovery. [Multiplayer contract](MULTIPLAYER.md) |
| macOS | Qualify the additional host, graphics, input and storage paths for the declared product scope. |
| Peripheral hardware | Advance the packages below independently when their machine and host dependencies are ready. Qualify game modes, media and hosts actually exercised. |
| Program understanding, broader AOT, native services and exports | D29/D30 permit early bounded research. Qualify equivalent optimizations under the machine contract and any separate runtime under its declared features; continue for measured benefit and reusable implementation. |
| Parallel guest execution and GPU RSP | Continue only for a measured correctness-preserving gain and a maintainable fallback. |

The tracked expansion packages are:

| ID | Work package | Depends on | Acceptance |
| --- | --- | --- | --- |
| [M6-01](https://github.com/boburning/pinch64/issues/3) | Advance reusable program understanding, preparation and execution generalization | A runnable consumer and the chosen contract's decoding/loading/lifetime behavior; E15 and E20, and from December 23 E21 under [D33](DECISIONS.md#d33-delivery-boundaries) in place of E20's checkpoints. Product claims need applicable runtime/host qualification. | Own E21’s code map and preparation with #4 as runtime owner. The earlier E20 transfer plan required distinguishing ROM analysis, learned/imported facts, manual descriptions and behavioral patches. Known exact-revision inputs may bootstrap integration without establishing automation. E20 called for freezing shared implementation before a different engine/service workload and testing relevant indirect targets, loaded/changed code and rejected knowledge. Ordinary play remains independent of complete discovery, player-supplied source and per-game projects. No production JIT speedup, old E18 success, optional cache or whole-M5 gate. |
| [M6-02](https://github.com/boburning/pinch64/issues/4) | Qualify reusable native runtimes, services and game delivery | E17/E18 consume their selected semantics and fixtures. E20 independently consumed a real route and declared runtime boundaries, with #3 preparation and #10 measurement. From December 23, E21 under [D33](DECISIONS.md#d33-delivery-boundaries) replaces E20's checkpoints, and this issue also owns the base runtime's gate. Product adoption needs its own decision and qualification; [D34](DECISIONS.md#d34-delivery-boundaries) is that decision for the base runtime. | Preserve scoped E17/E18 findings. E20 called for component selection and useful gameplay with preparation, internal fallback, input/audio/save/relaunch, then a freeze for a different-engine/service workload. Record actual state/effect ownership, full cost and per-game work. Prove ordinary continuation for shared-machine claims or declare a separate contract. Qualify an adopted optional Slint path and advanced features through existing owners; no beta expansion or automatic runtime switch, apart from [D34](DECISIONS.md#d34-delivery-boundaries). |
| M6-03 | Qualify standalone deterministic input sync and rollback | Relevant M2 restore, M3 renderer/engine and M4 port behavior | Compare independent delay-only and bounded rollback runs, including confirmed effects, hashes, measured resource cost and reproducible first divergence. Evaluate GGRS and record the supported envelope and fallback. |
| M6-04 | Deliver standalone LAN and direct multiplayer | Qualified M6-03 behavior and local player assignment | Authenticate two- to four-player sessions with mixed seats, joint pause/reset, bounded disconnect behavior, save protection and accessible room UX. Compare direct connectivity/topologies and qualify the actual transport on the declared hosts. |
| M6-05 | Qualify private internet rooms, adaptive latency and recovery | Relevant M6-04 behavior and measured operating costs | Compare traversal/relay with self-host options, qualify connection failures, recovery and negotiated delay, and record prerequisites for advanced features. No hosted service commitment. |
| M6-06 | Evaluate original N64 communications preservation | Evidence and relevant cartridge/64DD/peripheral behavior | Inventory devices and service evidence, identify lawful fixtures and establish a scoped preservation decision on test endpoints, hardware and any later service work. Independent of modern netplay. |

Delivery: [M6-03](https://github.com/boburning/pinch64/issues/411) · [M6-04](https://github.com/boburning/pinch64/issues/412) · [M6-05](https://github.com/boburning/pinch64/issues/413) · [M6-06](https://github.com/boburning/pinch64/issues/414).

The peripheral packages can stage evidence collection separately from product
qualification. Dependencies
below refer to the demonstrated behavior of the named packages unless the
entire package is a prerequisite. No M6 package gates the initial PC beta, apart from the
base runtime that [D34](DECISIONS.md#d34-delivery-boundaries) ships in it.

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
| [M6-19](https://github.com/boburning/pinch64/issues/419) | Optional local library, artwork and verified patch launches | Applicable M4-01/03/09 behavior | Independently qualify local indexing with optional archive discovery and direct open/relink using M4-01 preparation, staged local/provider artwork with protected overrides and offline cache, and an exact-base patch launch with isolated progress and verified effective identity. Compare a small SQLite index with the simplest adequate local store only for an actual query or transaction requirement; retain the simpler store if SQLite adds no useful benefit. Deleting/rebuilding the index preserves saves, durable selections and offline direct Open. [Artwork stages](ARTWORK.md#delivery-sequence-and-ownership) qualify source access and later catalog updates without requiring every provider, patch or capture feature. |
| [M6-20](https://github.com/boburning/pinch64/issues/420) | Optional presentation, visual enhancements and capture | Applicable M3-04/05, M4-04/08 and M5-04 | Independently qualify display/appearance controls, shader and texture-pack pilots, and capture across actual host modes, guest effects, visual history, cadence, latency and recovery. Stage interpolation/HDR/VRR evaluation separately. [Feature acceptance](ENHANCEMENTS.md#visual-enhancements) |
| [M6-21](https://github.com/boburning/pinch64/issues/421) | Deterministic movies and headless verification | Applicable M2-06, M3-05, M4-02/03 and D24 boundaries | Demonstrate a versioned movie and explicit first-divergence/completion result with isolated effects on the declared renderer and guest configuration. |
| [M6-22](https://github.com/boburning/pinch64/issues/422) | Homebrew and developer workflow | Applicable M2 normal execution and M5-01 tools | Reproduce a pinned libdragon workflow, verify bounded diagnostics and local symbol identity, and evaluate an existing debugger against real use. |
| [M6-23](https://github.com/boburning/pinch64/issues/423) | Standalone accessibility and localization | M4-02/09 and M4-05 for Android claims | Verify full navigation and recovery, input accessibility, assistive technology, scaled text and localization behavior on the claimed hosts. |
| [M6-24](https://github.com/boburning/pinch64/issues/424) | Launcher integration pilot | M4-09, M5-05 and M6-19 only for patch/profile use | Demonstrate one external integration using ordinary launch, storage and process contracts with no competing settings owner. |
| [M6-25](https://github.com/boburning/pinch64/issues/499) | Qualify opt-in game enhancements and cheats | Applicable M6-19 content preparation and M3/M4 renderer, input, progress and session behavior | Deliver scoped widescreen/FPS/control enhancements and a cheat pilot with exact applicability, baseline recovery and explicit state/replay/session compatibility. Qualify each independently; broad catalogs are not required. [Feature acceptance](ENHANCEMENTS.md#game-enhancements-and-cheats) |
| [M6-26](https://github.com/boburning/pinch64/issues/973) | Qualify RetroAchievements through libretro, then standalone | Applicable M4-06 memory/content/lifecycle; M4-09 session/UI for standalone; M6-19/25 and M6-02 only for claimed modified-content/native paths | Demonstrate accurate N64 memory and game identity through a supported frontend, then stage an optional client in shared standalone session services. Qualify Casual, Hardcore and each execution/runtime path separately, including reset/restore, frame cadence and service failures. Preserve offline account-free play; external approval adds no beta gate. |
| [M6-27](https://github.com/boburning/pinch64/issues/1520) | Deliver the shared automatic performance/quality policy and its standalone controls after the first beta | M3-07, M4-04, M4-08; qualified-control findings from M3-04/M3-05 and E16 | Use a pure Rust host/session policy with Auto as the default under one guest fidelity contract once a release enables it. Start new devices at qualified native settings. Keep local startup hints, session changes and user intent separate. Show effective settings, reasons and resource limits. Respect manual bounds and let users reset learning. Test missing signals and lifecycle recovery. Verify benefit against fixed settings under actual pacing with guest state, timing and fidelity preserved. A fixed scale selected at launch is valid. Keep unqualified live changes disabled. Apply [D22](DECISIONS.md#d22-delivery-boundaries) and the [staged checks](#adaptive-quality-evidence) to each enabled control. For live changes verify comparable windows, one acknowledged trial at a time, bounded emergency requests, hysteresis, slower quality recovery and safe rollback. No universal enhancement ceiling or dependency on M3-08/M3-09 or completed Android/libretro product integration. Freeze unqualified controls during multiplayer and take any future adaptive networking inputs outside the guest and the frontend-owned pacing loop. Adds no beta gate under [D32](DECISIONS.md#d32-delivery-boundaries). |
| [M6-28](https://github.com/boburning/pinch64/issues/1946) | Retry a recorded moment and compare alternate inputs after beta | M6-21 replay checks, M4-03 restore and M6-03 effect isolation as applicable | Keep the original replay intact. Take control on a disposable branch without changing ordinary progress or sending side effects. Compare retry speed, unaided success and retention against restarting and a ghost. Keep only the simplest useful aid. |
| [M6-29](https://github.com/boburning/pinch64/issues/1947) | Make differences between editions and execution modes playable after beta | Applicable M6-19 identity, M6-21 verification, M6-25 enhancements and M6-28 takeover capabilities | Verify each example independently. Distinguish a changed move from timing and display controls. Let another operator reproduce and try either example offline. Keep incompatible starts separate and test the benefit over video and written steps. |
| [M6-30](https://github.com/boburning/pinch64/issues/1957) | Show remapped controls only where they apply | M4-02 bindings, M4-09 player and M6-20 presentation | Distinguish a prompt from identical art in menus and other seats. Preserve the original on uncertainty. Beat a legend or a hand-written rule on held-out scenes without off-target edits or guest effects. |
| [M6-31](https://github.com/boburning/pinch64/issues/1958) | Check a copy of progress before an import or update | Useful E23 evidence, M4-03 persistence and applicable M6-18 or M5-05 behavior | On isolated copies test recovery and continued play separately. Show what survived and what remains unknown. Preserve originals and normal confirmation. Keep the preview alone if it works as well. |

D28's [delivery map](ENHANCEMENTS.md#delivery-map) keeps correct baseline
geometry and supported game-native widescreen in existing M3/M4 scope.
Optional speed controls remain separate. M6-20 can deliver a useful
[appearance option](ENHANCEMENTS.md#resolution-and-appearance)
through M4-09 as soon as its own checks pass. M4-04 supplies pacing and audio
evidence. After the beta, M6-27 may select proven quality settings within the chosen appearance.
M5-03 compares the player experience and M5-04 checks sustained costs against
fixed choices. Optional enhancements add no beta gate.
[Qualify features independently](ENHANCEMENTS.md#qualification-and-completion)
so presentation and capture can ship ahead of packs, interpolation or patches.

## 8. Parallel work and sequencing

The critical path is the evidence that connects a coherent reference workload,
useful acceleration and graphics continuation to a qualified packaged player
journey. Keep M0–M6 and their work-package IDs. They describe acceptance phases,
not a requirement to finish every package before starting the next phase.

### Generalized whole-game progression

[D29](DECISIONS.md#d29-delivery-boundaries) establishes the long-term objective.
The [assessment](EXECUTION_STRATEGY.md) records prior art, alternatives, unresolved
challenges and rejected approaches; [Testing](TESTING.md#whole-game-execution-qualification)
owns the evidence. Keep the existing milestones and issues below. Capability
levels describe verified scope, not a new release calendar or parallel board.

The ordinary-machine levels describe capabilities. The native CPU path was
[removed](DECISIONS.md#d33-delivery-boundaries) on December 28. The
[December 23 status](#december-23-status) governs current research.

| Outcome | Existing owners and prerequisites | Measurable exit or disposition |
| --- | --- | --- |
| Honest mixed-execution evidence, G0/G1 | #10 with #2/#32 and #38/#40; runnable ordinary/native workloads | Compare identical guest work while retaining actual native/ordinary CPU measurements, compilation cost and unavailable RSP metrics explicitly. The existing benchmark tool supplies per-run evidence; independent semantic expectations remain required. |
| Reusable native regions and continuation | #32/#2/#5; qualified operations, memory observers and exits | Trial a general guarded region against specialized and ordinary paths on a measured bottleneck. Demonstrate precise partial exits, unknown-target fallback and restore without artifacts; retain only worthwhile net benefit or reduced recurring engineering. RSP acceleration is a separate #32 experiment. |
| Useful program knowledge and preparation, G2 | #3/#7, #454 for diagnostic consumers; relevant #5 lifetime. #6 independently evaluates persistence | One observed-code consumer before a general format. Compare local discovery/preparation, then optional metadata at equal budgets. Verify absent/stale/revision-mismatched hints, reused overlay addresses and changed code. A measured deferral under M3-08 applies only to the workload studied. A #6 reuse claim requires executing cached native blocks across process launches and safe rejection of invalid artifacts. Portable profiles alone cannot demonstrate native reuse. |
| Adaptive and broader optimization, G3 | #3 with #2/#10; enough measured reusable work and qualified entry/exit/publication | Compare blocks, traces/regions or function-level optimization for a concrete workload. Freeze implementation before a withheld engine/mechanism; report actual coverage, manual work, total cost and negative results. Trial LLVM only for an evidenced compiler limitation, not because AOT is desired. |
| Prepared execution without runtime compilation, G4 | #3/#7/#5; validated preparation, generic fallback and the relevant host's loading policy | Run with the compiler disabled, exercise missing/modified targets, state restore and a declared scenario campaign. Report interpreter use and performance separately. Platform signing/installation and CPU/RSP qualification remain explicit prerequisites. |
| Closed compiled execution and optional local packages, G5 | #3 owns closure research; #4 owns later native delivery, with #41 packaging/provenance and consumed application services | An exact-revision closure argument and admitted dynamic-code assumptions are stronger than traces. Package only the supported capability, identify fallback/runtime and rights boundaries, and show second-game reuse without maintaining independent ports. Defer when benefits do not repay complexity. |

All stages preserve ordinary original-image launch and the existing Windows/Linux
beta requirements. Follow the [current investment priority](PRODUCT_ROADMAP.md#current-investment-priority)
when selecting work. The D30/E17/E18 findings and E20 record remain available.
The delivered authored receive-window proof is a starting input, not a
reason to repeat the same prototype. Qualification must distinguish full-game
compatibility, observed native coverage, complete discovery and package delivery.
Deeper static analysis, persisted artifacts, a second compiler, compiled-only
execution and standalone native exports are not release prerequisites.

### Prepared-native gameplay and transfer

E20 was the current native research work until [December 23](#december-23-status), using existing M6-01 [#3](https://github.com/boburning/pinch64/issues/3)
for knowledge, preparation and generalization, M6-02 [#4](https://github.com/boburning/pinch64/issues/4)
for runtime integration and gameplay, and M3-07 [#10](https://github.com/boburning/pinch64/issues/10)
for measurements. Preserve the completed compiler/lifetime/diagnostic foundations
and earlier negative results. The parked CPU campaign's reopening figures do not
gate this changed execution premise. E17/E18 findings are inputs, not required
positive results or a reason to repeat completed fixtures.

#### December 22 status

Two candidates have been measured. Neither is adopted, and neither changes the
player, its defaults or its timing.

| Candidate | Outcome |
| --- | --- |
| Prepared code with native services (N1, [#1771](https://github.com/boburning/pinch64/pull/1771)) | [Deferred](https://github.com/boburning/pinch64/issues/4#issuecomment-7917014279). It played one game and failed its frozen transfer on a boot-entry error. An unscored follow-up then stopped where unrecognized library code reached a device. |
| Hybrid with the game's own kernel ([#1832](https://github.com/boburning/pinch64/pull/1832)) | [Passed its own declared transfer test](https://github.com/boburning/pinch64/issues/4#issuecomment-7939309313) on one untouched game with nothing recognized or configured. Its simpler CPU contract cut emulation cost; prepared code added little. The [strategy record](EXECUTION_STRATEGY.md#hybrid-with-the-games-own-kernel) has the scope and limits. |

The December 22 plan called for a speed test of the second candidate, owned by #4 with #10
measurement. It proposed a looser declared timing contract, cheaper compiled RSP
code and larger native regions, isolated from the player. The owner's pass mark
was 1.5 times the ordinary player on several games, including one it was not
tuned on. The games, contract, measurement and budget were to be declared on #4 and
independently reviewed before tuning. A pass would have led to shared preparation
knowledge and then the adoption checkpoint below. A clear miss would have ended this native
speed goal and kept the finding. [D29's](DECISIONS.md#d29-delivery-boundaries)
long-term objective changes only by a separate recorded decision. Using looser
timing in anything the owner plays needs a separate product decision.

#### December 23 status

The owner's decision recorded on this date closed the E20 checkpoints as
superseded, not as passed, and approved a per-game factory as headless research ([D33](DECISIONS.md#d33-delivery-boundaries)).
Neither candidate above is adopted, and the player, its defaults and its timing
do not change.

- **Authorized factory gate:** [phase A, the factory test](audits/2026-12-22-native-builds-proposal.md#5-phase-a--the-factory-test),
  owned by #3 for the code map and preparation and by #4 for the native build and
  its runtime. It asks whether agents can derive a game's code map without a
  decompilation, build working native code from it, carry a gain a player sees,
  and do so at a bounded cost per game. Its gate and outcome table are frozen in
  that record.
- **Parallel runtime gate:** the [base runtime's gate](audits/2026-12-22-native-builds-proposal.md#7-the-base-runtime),
  owned by #4. It replaces the adoption proposal that the speed-test plan named
  as its next step. Using coarse timing in anything the owner plays still needs
  the separate decision that [D33](DECISIONS.md#d33-delivery-boundaries) describes.
- **Frozen scope:** further recognizers and compiled CPU units in the ordinary machine
  under #10. The native CPU path was [removed](DECISIONS.md#d33-delivery-boundaries) on December 28.
  [D35](DECISIONS.md#d35-delivery-boundaries) governs exploration and landing under its rule.

Current preparation, claims, evidence and next checks remain on
[#3](https://github.com/boburning/pinch64/issues/3) and
[#4](https://github.com/boburning/pinch64/issues/4). Their live dispositions
do not require a second progress update in this plan.

The [five games and their order](https://github.com/boburning/pinch64/issues/4#issuecomment-7991280994)
were fixed on December 23. Each game has a scoring route and, by the owner's
answer of December 23, a coverage script that A1 also counts; the proposal's
[section 5](audits/2026-12-22-native-builds-proposal.md#5-phase-a--the-factory-test)
says why. By the owner's answer of December 24 a game may also have scene
routes, which only A3 uses. Discovery waits for all five routes
and scripts, and any scene routes, to be frozen. Keep scoring routes, coverage
scripts, scene routes and answer keys out of discovery.

Beyond phase A, the owner confirmed graphics before compiled CPU work after
the hardware GPU time split. [D33](DECISIONS.md#d33-delivery-boundaries) records
the publishing-wait disposition, authorizes no further graphics work and
adopts nothing. #4 retains the scoped measurements and follow-up decisions.

The checkpoint table below stays as the record of what E20 asked. It is no longer
the delivery sequence. Closing the checkpoints does not remove
[D30's](DECISIONS.md#d30-delivery-boundaries) conditions for adoption; its
continuation proof and evidence rules still apply to any runtime that asks for
it. Phases after phase A are not authorized, apart from what the December 26
and [December 27](DECISIONS.md#december-27-catalogue-scope) amendments name; each needs phase A's result and its own decision.
[D35](DECISIONS.md#d35-delivery-boundaries) governs exploration and landing under its rule.

**December 26 amendment.** The owner made native builds the committed direction
([D33](DECISIONS.md#december-26-committed-direction), [recorded on #4](https://github.com/boburning/pinch64/issues/4#issuecomment-8105372913)).
Two pieces of work start in `main` under #4: landing the research runtime as an
opt-in headless mode, and attributing a native build's emulation-thread time
before any speed work is chosen. Phase A's second round ended on December 27. The
catalogue [starts small and hand-picked and may grow](DECISIONS.md#december-27-catalogue-scope)
one game at a time. The player, its defaults and its timing still do not change.

**December 28 decision.** The [base runtime's gate passed](https://github.com/boburning/pinch64/issues/1896#issuecomment-8136579349),
and the owner chose the base runtime as the first beta's standalone default ([D34](DECISIONS.md#d34-delivery-boundaries)). Under #4
it moves from research into the product crates in reviewed slices, and is the player's default for previews. The player has no engine setting. Libretro's default stayed exact until December 29, when it followed on x86-64. The
[wider check of games](DECISIONS.md#condition-for-switching-it-on) on a frozen commit comes before the beta. M5-04
then qualifies the release with it.

**Order of native-build work after phase A**, agreed by the owner on December 27
([recorded on #4](https://github.com/boburning/pinch64/issues/4#issuecomment-8124987982)):

1. [#2128](https://github.com/boburning/pinch64/issues/2128) first: where a
   native build's time goes. No trial has shown a reliable CPU saving. Its
   answer informs what the catalogue is for. Within that, games are still
   chosen by how cheaply they can be brought up.
   Done on December 28: at the pinned revision the native build used more
   emulation-thread time than the interpreted base runtime in three games of
   five.
   The first speed item,
   [#2299](https://github.com/boburning/pinch64/issues/2299), tried to make
   compiled game code cheaper than interpreting it, with guest-visible results
   unchanged. It
   [stopped by its own rule](https://github.com/boburning/pinch64/issues/2299#issuecomment-8183422876)
   on December 29 without reaching its gate. No speed claim is made for native
   builds.
   [Enhancements for built games](ENHANCEMENTS.md#native-builds) remain open
   under D33.
   The base runtime was checked for full speed on the target device, the
   owner's Steam Deck, before any rewrite of the code generator
   ([result](https://github.com/boburning/pinch64/issues/2299#issuecomment-8178082225),
   [December 28 direction](DECISIONS.md#december-28-speed-direction-for-native-builds)).
2. [#2127](https://github.com/boburning/pinch64/issues/2127): land the runtime
   in `main` with a trial in CI on a public test cartridge, before more
   catalogue games are brought up.
3. Then grow the catalogue one game at a time.

Four design points are to be settled alongside, each on its own issue: a named and
versioned timing profile ([#2230](https://github.com/boburning/pinch64/issues/2230)),
one source of instruction behaviour across engines
([#2231](https://github.com/boburning/pinch64/issues/2231)), interpreter
fallback kept as a feature with a local-only record
([#2232](https://github.com/boburning/pinch64/issues/2232)), and cheaper
exploration ([#2233](https://github.com/boburning/pinch64/issues/2233)).
A fifth issue keeps the way open to a port-like profile and builds none
([#2338](https://github.com/boburning/pinch64/issues/2338)).
Catalogue bring-up keeps the route comparison against the exact machine and
drops the isolation between route writer, map builder and scorer that phase A
needed as a test. This order authorizes nothing beyond the December 26,
December 27 and December 28 amendments.

The [runtime inventory](audits/2026-12-26-native-runtime-inventory.md) records
which parts of both drafts to bring over for [#2127](https://github.com/boburning/pinch64/issues/2127)
and the proposed order and checks for each slice.

The table below describes the whole E20 progression as it was approved on
December 20.

| Checkpoint | Entry and owners | Acceptance and next decision |
| --- | --- | --- |
| Component and contract selection | #4 with #3/#10; a runnable original-ROM route and an identified different-engine/service holdout | Compare a small set of reusable components for the actual route. Name concrete memory, scheduler, callback, service/effect, input/output and save owners; verify the consumed RSP/renderer bridge. Declare fallback, loading/lifetime and early resumption design. Reproduce the default-player baseline and set a finite implementation budget plus numerical route-level success/stop criteria before tuning. |
| Useful prepared-native gameplay | #4 execution, #3 preparation; implement only the consumed boundaries | Build a concrete headless session. Demonstrate controlled gameplay, intended game progression, audio, ordinary save/reload and stop/relaunch. Exercise native → genuinely unprepared/interpreted → native execution, including memory and pending effects, within the declared runtime. Report preparation, first play, repeat launch, stalls, memory and all additional inputs/manual work. State which indirect or loaded/changed-code cases are exercised. |
| Native continuation before adoption | #4 with #3/#10; useful first-route gameplay | Demonstrate bounded capture → destruction/recreation of execution objects → resume, including meaningful pending work and the native/unprepared transition. Measure safe-boundary latency and capture/restore cost; prevent stale work and duplicate external effects. Use the [continuation evidence](TESTING.md#native-continuation-before-adoption); same-build runtime-specific state is sufficient. This is a production viability check, not delivery of all state features. |
| Frozen transfer | #3/#4; first route has useful gameplay and bounded continuation evidence | Freeze runtime, translator changes, integration bridge, continuation mechanism, generic recognizers and preparation before the withheld different workload. Declare allowable knowledge inputs. Record automatic/learned/imported facts, manual descriptions, adapters and behavioral patches separately, including new continuation adaptations. A shared-code repair invalidates the frozen pass and needs a fresh holdout for another transfer claim. |
| Adoption and player qualification | #4 and existing player owners; measured gameplay, continuation and transfer evidence | Decide reuse, adapt, narrow or reject, including maintenance cost and which engines/compiler forks coexist, converge or retire. Then qualify an explicitly selected optional Slint path through existing #36 saves, #11 audio, #15 sustained performance and #41 packaging. Declare runtime capabilities and one persistence owner; verify ordinary-save interchange separately from runtime checkpoints. Initial preparation must not require a player-installed compiler or per-game project. Advanced features and additional hosts qualify separately. |

Known exact-revision information may bootstrap the first integration; report
execution reuse separately from automatic preparation. Separate cold preparation,
known-information controls, learned warm execution, same-process and persisted
reuse, withheld scenes and changed revisions/code. Count manual descriptions even
when supplied as data. Longer preparation is permitted when its measured
play/launch benefit and resource cost justify it. Preparation is cancellable,
stages outputs temporarily and publishes them only after validation, without
holding gameplay save locks during expensive work. Portable facts, prepared guest
representations and native artifacts retain separate identities and invalidation
rules; persistence needs a useful consumer.
Missing knowledge preserves ordinary supported launch. A running native session
uses its own fallback contract; transfer to the exact emulator requires separate
state-conversion evidence. No runtime is selected automatically by D22. The base
runtime's place in the first beta follows [D34](DECISIONS.md#d34-delivery-boundaries).

Share content identity, validated knowledge, diagnostics, tests and suitable
application services within one original-ROM product. Qualified runtimes may use
different live layouts and scheduling; do not preselect two permanent engines or
one universal IR. Extract narrow session/output interfaces from the concrete
second consumer, without adding dispatch to individual instructions or memory
accesses. M3-08/09 retain their optional existing-machine scope. State/checkpoint
ownership is designed early and bounded reconstruction precedes adoption, but
complete snapshots, rewind, replay, netplay, achievements and libretro do not gate
the first gameplay proof. Each needs evidence before it is advertised on the new
path. The ordinary player, RSP/renderer and beta work continue alongside this
experiment.

Use one integration owner and an independent reviewer within existing capacity.
Other runners continue player, RSP, graphics and release work. Defer speculative
cache frameworks, broad decompilation, permanent extra compiler integrations and
standalone exports until a consumer earns them. A failed candidate retains useful
findings and leaves the unmet native objective visible; a fast first game or a
runtime with manual preparation is only its demonstrated partial result.
[Testing](TESTING.md#prepared-native-gameplay-and-transfer) owns the evidence and
[D30](DECISIONS.md#d30-delivery-boundaries) owns the execution/adoption boundary.

### Unified execution delivery

The December 10, 2026 revision integrates the approved shared execution plan
under D29/D30. The December 13 [whole-game progression](#generalized-whole-game-progression)
and December 20 [E20 plan](#prepared-native-gameplay-and-transfer)
extended that objective without adding beta gates. Existing package IDs, claims and implementation status remain
authoritative. Read the slices below subject to the [December 23 status](#december-23-status).

| Slice and outcome | Existing owner | Entry and decision |
| --- | --- | --- |
| Current costs and independent cases | M3-07 #10, M5-01/03 #38/#40, relevant M2-04 behavior | Use a runnable scenario and existing measurements. Separate boot, sustained guest work and presentation; account for common scheduling optimizations and select the measured bottleneck. |
| Useful mixed native regions and lifetime | M3-01/02/03 #32/#2/#5 | Qualified semantics for the selected region. Demonstrate actual arithmetic/memory/control-flow execution, safe intermediate exits, publication/retirement and fallback. Production dependency/unsafe acceptance remains required. |
| Minimal program information | M2-07 #454, M6-01 #3, M5-01 #38 | One investigation/compiler consumer, one exact-revision source and one observed record. Prove useful diagnostic context, then expose only validated candidates needed by compilation. Later developer packaging stays M6-22 #422. |
| Persistent reuse and known-code preparation | M3-08/09 #6/#7, E12/E14 | Relevant code-lifetime qualification. Evaluate persistence and bounded in-memory preparation on their actual dependencies; include adopted reuse in comparisons. Compare local observation before metadata; count unused work, first-use cost and contention. |
| Broader discovery and cross-game recognition | M6-01 #3, E15 | Offline analysis can begin early; executing larger regions consumes relevant compiler/lifetime behavior. Freeze before a withheld workload, reject near matches, and measure incremental benefit and new manual work. |
| One equivalent native routine | M6-02 #4, E17 | A useful measured routine and applicable machine contract. Compare ordinary compilation, improved compilation and a native equivalent; qualify guards, faults, observers, time and reference continuation. |
| Authored native services | M6-02 #4, E18 | Consume the delivered authored baseline, generated callbacks, receive-window proof and retail benefit findings. Add missing timer/queue/yield/lifecycle cases only for a changed useful premise; retain scoped dispositions. |
| Current native delivery and parallel base runtime gate | M6-01/02 #3/#4, E21 | #3 owns the code map and preparation. #4 owns the native build, runtime and parallel gate. Follow the [December 23 status](#december-23-status). E20’s checkpoints are historical. |
| RSP and game-aware presentation | M3-01 #32, graphics owners, M6-20/25 #420/#499 | Measured workload or presentation need. Preserve distinct RSP semantics and native framebuffer/hidden-state feedback. Verified object/camera information may drive a scoped enhancement; simulation changes retain opt-in ownership. |
| Player delivery and cumulative reuse | Existing M4/M5 owners | Usable production session slices. Coordinate parallel work on the Slint player, controls, saves, audio, pacing, libretro and packages. Qualify exact features and measure maintenance across game revisions, modified code and compiler/timing changes. |

The early native-service and prepared-runtime experiments consume their declared subset; neither
waits for all-M2 or all-M5 closure, cache adoption, a production JIT speedup or
the first beta. A separate runtime does not inherit machine checkpoints, replay,
rewind, netplay, achievements or libretro. Each feature receives scoped evidence.
Shared-machine services instead must materialize ordinary guest continuation at
every exposed boundary and pass reference/IR continuation with substitutions
disabled. D22 remains a host-quality policy and cannot switch runtimes.

Follow the [current native-build order](#december-23-status) and the separate
base runtime's gate alongside current-cost and product/renderer delivery.
Reuse completed native/lifetime/diagnostic work; keep existing RSP and
player claims active. If an execution dependency is missing, name and implement
the smallest needed slice with its current owner. Preserve one integration owner
for changes to shared state and scheduling.

Track whether each addition improves more than its first workload. Report
common implementation, title-specific data/adapters, false acceptance, rejected
near matches, withheld-case benefit and revision/compiler/timing maintenance.
Keep useful diagnostic or compiler results even when a native substitute is
declined. Optional research failure cannot prevent an otherwise qualified beta;
no cache, metadata service, general decompiler or native-game export is a new
release prerequisite.

### Near-term evidence and parallel work

Follow the [current investment priority](PRODUCT_ROADMAP.md#current-investment-priority):
advance useful native execution and reusable program understanding, with a
usable preview and shared correctness supporting the proof. Broad beta
qualification is lower scheduling priority. The milestone IDs describe scope,
not a requirement to finish the beta before strategic work. Start each authorized
experiment when its inputs are usable. Keep live assignments and first failures on the owning
issues. The [December 9](audits/2026-12-09-roadmap.md) and
[December 11](audits/2026-12-11-architecture.md#delivery-and-experiments)
assessments preserve earlier evidence.

When PC release qualification is scheduled, use the following candidate and
evidence procedure. All [beta criteria](#11-beta-acceptance-criteria) still apply;
beta nomination includes the useful integrated product-value requirement.
Qualified previews continue independently, and no particular research
experiment must succeed.

**Use the integrated Slint player for standalone trials.**
Coordinate shared contracts with one integration owner. Shared service and
libretro work can proceed independently.
Use the delivered Slint packages for #41 and the installed-player announcement
checks under #1264.

**Identify one candidate across paths.** Start with staged builds while the
packages mature. Pin one source revision and distinguish each artifact and
build configuration. Main can advance independently.

| Decision | Existing owner | Evidence to share |
| --- | --- | --- |
| What exactly ran? | [M5-05 / #41](https://github.com/boburning/pinch64/issues/41) | Identify package, digest, build inputs, defaults and installed files. Exercise offline launch, recovery and update outside the development environment. Repeat standalone ZIP launch from the package with existing raw progress. |
| What will count as smooth play? | [M5-04 / #15](https://github.com/boburning/pinch64/issues/15) | Choose hosts, revisions, modes and objectives first. Estimate variability with unchanged controls, M4-04 paced data and relevant M5-03 comparisons. Record [budgets](TESTING.md#player-experience-measurement-and-release-budgets) and rationale before judging fresh repeats at fixed native 1×, including cold starts, sustained load and recovery. [D32](DECISIONS.md#d32-delivery-boundaries) defers Auto to [M6-27 / #1520](https://github.com/boburning/pinch64/issues/1520). |
| Which claims survive? | [M5-02 / #39](https://github.com/boburning/pinch64/issues/39) | Link results per artifact, host and scenario. Identify the first failed observation and its owning package. On replacement, justify any carried evidence against changed inputs and rerun affected paths. Final package checks use the shipped files. |

**Start small and vary the risk.** Use a common objective on Windows and Linux
through the Slint candidate and a real libretro frontend such as RetroArch.
Record four separate results. Use public controls while access is pending. Run the other cases where
they distinguish behavior and on every path making the associated claim. The
examples guide selection alongside the [development order](SAVE_FIXTURES.md#recommended-development-order).
They neither promise support for those titles nor require a full cross-product.

| Question | Proposed first session or control |
| --- | --- |
| Can the player return? | Super Mario 64, NTSC-U rev 0, fresh File A. Earn Behind Chain Chomp’s Gate, Save & Continue, quit, cold reopen, verify the star, re-enter Bob-omb Battlefield and perform a long jump. Check visible play, audible output and control through the return. |
| Why did the session stall or diverge? | Tetris 64 row clear with and without the decisive left press. Ocarina of Time forest to inventory on first visit and replay. Locate scenes by guest events and compare intermediate input, PCM and video. |
| Do seats and cards stay independent? | Mario Kart 64 split-screen with two, three and four players. Verify distinct inputs, remapping and reconnect. Pair [seat ownership](MULTIPLAYER.md#local-player-experience) with numbered cards, a retail Pak case and physical rumble where claimed. |
| Does new progress survive? | Free64Doom Controller Pak, Paper Mario FlashRAM and a verified SRAM route. Make a new guest-visible change, interrupt publication and exercise [cold recovery](TESTING.md#ordinary-save-recovery-journey). Keep seeded setup distinct from a fresh start. |
| What assumptions fail elsewhere? | Select PAL cadence, a genuine Expansion Pak requirement, different RSP microcode and modified or unknown content as applicable. Check effective hardware and memory before writing. Exercise independent port choices and the generic path. |

**Follow the first failure.** Protect ordinary progress before widening launch
or restore defaults (#13, #34, #36). Keep one writer. Distinguish header hints
from exact content and verify the selected TV type, board and FlashRAM model
against boot behavior. Preserve explicit EEPROM choices. For guest divergence
(#27, #29, #30, #31, #38), isolate the earliest disputed effect with an
[independent timing case](TESTING.md#timing-model-qualification). Retain hidden
graphics state, pending operations and failure coverage across reconstruction
and frontend handoff, including [#573](https://github.com/boburning/pinch64/pull/573)
and [#577](https://github.com/boburning/pinch64/pull/577).

When guest work agrees, separate execution cost from input pickup, GPU waits
and host delivery (#2, #5, #9, #10, #11, #32). Keep a new candidate opt-in until it
shows a repeatable paced benefit, safe fallback, invalidation and
restore, with bounded cold and steady costs. Pursue [transfer to a withheld engine](EXECUTION_STRATEGY.md#decisions-unresolved-questions-and-next-result)
in parallel. Test [native image clarity](TESTING.md#image-clarity-comparisons)
in motion on the same routes. Evaluate [fixed higher resolution](GRAPHICS_STRATEGY.md#first-higher-resolution-trial)
separately before live changes.

Dependencies refer to the behavior needed on each PC path. M1-05 PC replay
can use the covered M1-04 behavior while native ARM64 and Android checks
remain pending. Use suitable local or cloud hosts. Keep early portability and
cross-build checks, with Android Studio/AVD optional. A cross-build proves
compilation alone. Additional devices qualify separately.

After M0 contracts exist, three workstreams can proceed:

| Workstream | Owns | Coordination point |
| --- | --- | --- |
| Machine and execution | CPU/RSP, memory, devices, timing, IR/native execution | Changes to guest state, observation boundaries, and memory visibility |
| Graphics | paraLLEl-RDP integration, existing comparison/capture facilities, VI, dependency tracking | Source-memory versions, guest completion, and snapshot materialization |
| Host and product | Desktop/Android/libretro, input/audio services, persistence UX, packaging | Core execution/output API and resource rebuilding |

Use one primary implementation/integration agent and follow the [coordination policy](DEVELOPMENT.md#coordinate-delegated-work). Keep one integration owner for shared contracts and preserve the common memory and timing rules across workstreams. With one implementer, follow the same dependency order serially. Review existing Rust implementations and their tooling where relevant; avoid claiming the new project is the first to use these techniques.

M3 experiments can overlap M2 implementation on already validated subsets. M5-01
and M5-02 begin with runnable M2 workloads. M5-03 can collect current comparator
evidence as corresponding workloads become measurable. M4-09, M5-04 and M5-05 can
exercise early installations together. Final package verification requires integrated
host behavior. Publication requires measured qualification.

For D21, qualify reference semantics and state, demand JIT (M3-02), and code
lifetime and safe transitions (M3-03). Persistent reuse (M3-08) and optional
known-code preparation (M3-09) consume those relevant contracts. A bounded
in-memory preparation experiment need not wait for a persistence disposition;
include adopted reuse in its comparison when available.
M6-01 analysis and D30's authored experiments use their early entry points above;
broader execution and native-game products qualify on the behavior they consume.
CPU and GPU pipeline preparation share measurement concerns and use separate
artifact owners. A declined cache/preparation experiment does not block native
research or ordinary play.

For D22, M0-02 fixes only the guest/host measurement boundary. M3-04/M3-05 identify and qualify renderer controls and transitions; M3-07 exposes costs, and E16 records live versus startup-only findings. M4-04 establishes pacing/audio signals. Under D32 the first beta ships fixed native 1× by default; for a release that enables Auto, M6-27 provides the shared controller and its standalone controls, and M4-06 and M4-05 then integrate the policy for their own frontend contracts, followed by M5-04 sustained qualification. M6-27 does not wait for completed M4-05/M4-06, M3-08/M3-09, or new M6 enhancements. PC libretro checks remain on the current path; Android preparation and deferred native qualification follow D23's host scope. A missing safe live-resolution path narrows the controls rather than expanding the baseline renderer project.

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

### Gameplay efficiency

Use the [installed Windows results](https://github.com/boburning/pinch64/issues/1264#issuecomment-7790917686)
as a baseline for package `c5669de8`. Two runs each in Bob-omb Battlefield,
Luigi Raceway traffic and Kokiri Forest all fell below real time
(0.8461–0.8941×) and missed audio frames.
Repeat affected intervals on a named candidate with real playback.
Keep the castle, clear track and ladder descent as lighter controls.

Distinguish sustained overload from intermittent late audio. In a separate
[fixed-input Kart replay with disk audio](https://github.com/boburning/pinch64/issues/11#issuecomment-7791384635),
the pack used 1,090–1,105 worker ms per guest second. The grid sometimes
ran short at 880–912. Find the cost that keeps the pack behind and the
individual requests that miss the grid's deadlines. Rank fixes by time
recoverable in play, severity and reach across games. Favor shared CPU,
RSP and device work when it accounts for the loss. Follow other evidence
when graphics, scheduling or handoff dominates.
Prioritize the base runtime and shared improvements under
[D34's December 29 performance policy](DECISIONS.md#d34-delivery-boundaries).
Work only for the exact machine needs the bounded, measured justification there.
The questions below do not reopen stopped recognizer or compiled-CPU experiments;
reuse completed measurement evidence and track any selected work with its affected owner.

| Question | Existing owner | What would justify a change? |
| --- | --- | --- |
| When does one processor make the other step a tick at a time? | [#10](https://github.com/boburning/pinch64/issues/10) with [#29](https://github.com/boburning/pinch64/issues/29) | Find time lost during SP transfers, polling and replay. Batch independent work only up to the next observable effect and verify event order against stepping. |
| Which CPU exit costs enough to change? | [#3](https://github.com/boburning/pinch64/issues/3) with [#5](https://github.com/boburning/pinch64/issues/5) | On the [Mario replay](https://github.com/boburning/pinch64/issues/1263#issuecomment-7763488425), separate repeated checks at a [partial exit](https://github.com/boburning/pinch64/issues/3#issuecomment-7785171647) from required fetch visibility and event delivery. Compare the simplest fix with ordinary and demand execution. Try a larger region only if meaningful cost remains. Check first use, fallback, restore and a different engine held out of tuning. |
| What does the RSP spend between blocks? | #10 with #5 | Separate timing, dispatch and vector helper costs. Compare [transition work](https://github.com/boburning/pinch64/issues/10#issuecomment-7794100181) with current chaining before expanding compiled loops. After timing changes, check [equivalent issues within each build](../tools/bench/README.md#compare-rsp-execution) and player outcomes across builds. Preserve arbitrary microcode, code replacement and exact continuation. |
| Which graphics waits delay play? | [#9](https://github.com/boburning/pinch64/issues/9) with #10 | Separate publication, transfers, readback, diagnostic hashing and presentation. If transfers matter, [compare imported and forced mirrored RDRAM](https://github.com/boburning/pinch64/issues/10#issuecomment-7781727701) on the same device and executable before attributing a difference across hosts. Test narrower waits or GPU image sharing where they could save time. Preserve guest completion timing, the first observer’s memory view and the existing fallback. |

Use [Pinch64 controls](TESTING.md#player-experience-measurement-and-release-budgets)
to measure gains beyond repeat variation. Keep useful negative results with
their reconsideration conditions. Recheck affected player intervals under
[#11](https://github.com/boburning/pinch64/issues/11) and [#15](https://github.com/boburning/pinch64/issues/15).
These experiments add no release condition.

### Comparative engineering follow-through

The December 11 [comparative findings](ECOSYSTEM.md#comparative-engineering-findings)
reconcile external source/history with existing local experiments. This table
refines the existing owners and acceptance; it creates no new milestone, beta
gate or parallel status system. The source review reaffirms one shared machine,
distinct CPU/RSP semantics, Cranelift, paraLLEl-RDP and current frontend ownership.
It establishes no new graphics redesign premise or measured audit speedup.

The December 18 [build-versus-adopt dispositions](audits/2026-12-18-build-versus-adopt.md)
record retained integrations and the conditional refinements in their owning sections.

The December 13 [PPSSPP 2.0 applicability review](ECOSYSTEM.md#ppsspp-20-applicability)
adds two bounded evaluations below. Reuse runnable slices and existing evidence;
neither a generated-comparison framework nor background persistence becomes a
beta dependency. Performance work still follows the next measured whole-session
bottleneck or compatibility failure, rather than assuming CPU compilation is the
limiting cost.

Useful upstream follow-through belongs to the affected implementation or
dependency owner under the [existing guidance](DEPENDENCIES.md#upstream-findings).
Prioritize qualified adoption of existing fixes and retirement of unnecessary
local patches. Prepare a reduced contribution when related product work and
available capacity justify it; completing an iteration without a submission is
valid. Preserve current hardware and release acceptance, and follow
[contribution authority and private security handling](../CONTRIBUTING.md#contributing-upstream).
This creates no separate work package, contribution quota or recurring scan.
The linked issues hold each evaluation's current disposition; the Project holds
execution status. Preserve the scoped order and re-entry conditions below before
repeating an evaluation.

| Investigation scope | Existing owner, dependencies and value | Acceptance or re-entry evidence |
| --- | --- | --- |
| **Reuse the executed comparisons** | M5-03 [#40](https://github.com/boburning/pinch64/issues/40) | The [RDPQ placement check](https://github.com/boburning/pinch64/issues/40#issuecomment-7634745472) and [fixed-work comparison](https://github.com/boburning/pinch64/issues/40#issuecomment-7648484397) answer different questions. Reuse each within its scope. Related RSP and renderer implementations cannot independently establish hardware behavior. |
| **First: qualify delivered performance options at their real product boundary** | M3-07/M3-05 [#10](https://github.com/boburning/pinch64/issues/10)/[#9](https://github.com/boburning/pinch64/issues/9), then M4-04 [#11](https://github.com/boburning/pinch64/issues/11) and the Slint migration owner (#370). Consume the delivered public-training PGO recipe and opt-in #614 host Load Block experiment. Potentially useful beta work; native device time is the main cost. | Preserve the existing headless results and limitations. Before any default/release promotion, qualify the affected executable and sustained paced workload, complete guest outputs, audio underruns/queue behavior, presentation and recovery. Keep stock fallback and disclose actual memory-mode coverage. The audit does not claim these existing deliveries as its own. |
| **Next: evaluate an original RSP SIMD candidate only if code evidence selects one** | M3-01 [#32](https://github.com/boburning/pinch64/issues/32), coordinated with #10. Gopher64's native vector/accumulator design makes this a plausible CPU-cost question; it does not establish an available win. Medium engineering cost and material flag/accumulator/portability risk. | Reuse the existing opcode and linked-loop censuses; fill only missing selector, emitted-SIMD or conversion-cost evidence. Reuse independent lane/flag/accumulator expectations and arbitrary-microcode continuations. Compare complete execution cost on representative workloads with the portable path available. Keep out of production if the gain exists only in a kernel, and preserve the prior scalar/specialization/copy failures. |
| **Retain native infrastructure; scope each expansion** | M3-02/03/08/09 [#2](https://github.com/boburning/pinch64/issues/2)/[#5](https://github.com/boburning/pinch64/issues/5)/[#6](https://github.com/boburning/pinch64/issues/6)/[#7](https://github.com/boburning/pinch64/issues/7) retain ordinary-machine scope. M6-01/02 [#3](https://github.com/boburning/pinch64/issues/3)/[#4](https://github.com/boburning/pinch64/issues/4) own [E21](#december-23-status). | Current SSA exits already avoid per-instruction full-state stores. The native CPU path and its tests were removed on December 28. E20’s gameplay and transfer gates are historical. Both paths must qualify their actual publication, invalidation, active-reference and cancellation behavior. Reuse infrastructure only where its contract fits. |
| **Evaluate a bounded generated native comparison** | M3-02 [#2](https://github.com/boburning/pinch64/issues/2) and M5-01 [#38](https://github.com/boburning/pinch64/issues/38), consuming M3-03 [#5](https://github.com/boburning/pinch64/issues/5) where applicable. Start with one already-supported native-region family and reuse existing cases/reports. | Vary meaningful operands, aliases, branch outcomes and exits; prove generated code executes and preserve replayable inputs and relevant intermediate observations. Distinguish backend agreement from independent expectations. Evaluate added defect-finding coverage and maintenance cost; retain useful compact regressions. The pilot ended with the native CPU path. Retain, narrow, defer or reject without a general CPU/RSP fuzzer or revival of deferred native prototypes. |
| **Measure persistence stalls before adding a worker** | M4-03 [#36](https://github.com/boburning/pinch64/issues/36), M4-04 [#11](https://github.com/boburning/pinch64/issues/11) and the standalone player [#370](https://github.com/boburning/pinch64/issues/370). Consume existing save/durability and audio observations; preserve active implementation ownership. | Separate ordinary cartridge/Pak commits from snapshots and attribute capture/materialization, encoding and storage costs at the actual paced adapter. Evaluate bounded off-thread host work only for a demonstrated bottleneck, preserving coherent capture, ordered durable completion, recovery and session/timeline identity. [Persistence qualification](TESTING.md#persistence-stall-evaluation). Retaining the current path is a valid result; libretro keeps its frontend persistence and serialization contract. |
| **Retain current graphics; defer tested broader alternatives** | M3-05/E05/E09 [#9](https://github.com/boburning/pinch64/issues/9), with timing calibration under M2-04 [#29](https://github.com/boburning/pinch64/issues/29)/[#497](https://github.com/boburning/pinch64/issues/497). Avoiding duplicate experiments has immediate value. | Account for the [negative ledger](ECOSYSTEM.md#graphics-publication-and-historical-source-bytes) before reopening TMEM omission, broader cache/COP1 admission, source staging/epochs, AI/VI windows, co-submit, pass retention or extra queues. Require a materially changed mechanism, condition or independently supported missing premise. Fewer waits/publications alone do not pass. DPC timing changes separately require hardware evidence, exact observers and preserved source versions. |

Host audio, save recovery, content/peripherals, libretro and packaging retain
their existing M4/M5 ownership and the [product research](PRODUCT_RESEARCH.md).
Check mature facilities already in the selected dependencies before extending
custom host code. A comparison that validates the present choice is a completed
investigation; it does not create a requirement to replace that choice.

### fn64 follow-through

Use the [source comparison](ECOSYSTEM.md#fn64-discovery-and-verification)
to refine three existing experiments. Start the first two independently on
current routes. Start discovery where a measured miss warrants it. These
are optional investigations within existing packages, with no new beta gates.

1. **Which failures share a cause?** [#38](https://github.com/boburning/pinch64/issues/38)
   and [#454](https://github.com/boburning/pinch64/issues/454) use existing
   replay and case reports to group the first failing observation across
   revisions. Try one input-sensitive route and a second game with a similar
   symptom. Retain a grouping only if it helps isolate a common mechanism or
   separates misleading matches. [#39](https://github.com/boburning/pinch64/issues/39)
   keeps the individual outcomes. Use the [paired controls](TESTING.md#paired-input-and-timing-diagnostics).
2. **Can a repeatable run still have the wrong cadence?**
   [#29](https://github.com/boburning/pinch64/issues/29) with #38 tests one
   independently specified device rate and one workload-dependent indicator
   in the same guest-time window. Require detection of a deliberately mistimed
   fixture and no alarm on its correct counterpart before expanding coverage.
   Keep only observations that help localize a defect at measured overhead.
3. **Can preparation cover a scene change?** [#3](https://github.com/boburning/pinch64/issues/3)
   and [#7](https://github.com/boburning/pinch64/issues/7) compare a withheld
   transition under the [E14/E15 protocol](EXECUTION_STRATEGY.md#preparation-across-scene-changes).
   [#5](https://github.com/boburning/pinch64/issues/5) owns entry safety and
   [#10](https://github.com/boburning/pinch64/issues/10) measures net cost.
   Keep demand compilation if preparation loses. Carry a useful diagnostic
   forward independently of any decision on persistence (#6).

### Execution research priorities

The [five-project comparison](ECOSYSTEM.md#execution-references-beyond-fn64)
extends the fn64 work above. Use existing issues. These experiments add no
Windows/Linux beta requirement or change of defaults. The [December 23 status](#december-23-status)
supersedes the December 20 priority. Ordinary-machine comparisons below
do not bring back the removed native CPU path.

| When | Work and owners | Decision |
| --- | --- | --- |
| Next native research result | M6-01/02 [#3](https://github.com/boburning/pinch64/issues/3)/[#4](https://github.com/boburning/pinch64/issues/4) | Follow the [current native-build order and separate base runtime gate](#december-23-status) under [D33](DECISIONS.md#d33-delivery-boundaries). The hybrid's [speed test](https://github.com/boburning/pinch64/issues/4#issuecomment-7956803824) is recorded on #4. Keep normal player work parallel and advanced feature implementation conditional on adoption. |
| Next measured transition | M3-07 [#10](https://github.com/boburning/pinch64/issues/10), M3-02 [#2](https://github.com/boburning/pinch64/issues/2) and M3-03 [#5](https://github.com/boburning/pinch64/issues/5) | Prioritize base-runtime and shared gains; accurate-only work needs [D34's bounded, measured exception](DECISIONS.md#d34-delivery-boundaries). Distinguish work in generated code from setup, helpers and exits. Revisit [E19](EXECUTION_STRATEGY.md#compiler-scheduling-and-promotion) if compilation repeatedly delays play or hot work can repay promotion. Test cheaper synchronous options first. Stop when fallback, contention or wasted work consumes the gain. |
| Alongside native work | M3-01 [#32](https://github.com/boburning/pinch64/issues/32), #5 and M5-01 [#38](https://github.com/boburning/pinch64/issues/38) | Exercise [partial RSP replacement and CPU invalidation](TESTING.md#compiled-code-replacement-cases) with authored guests. Test existing boundaries now and linked or pending code as those paths land. |
| Next recurring failure | M2-07 [#454](https://github.com/boburning/pinch64/issues/454), #38 and M5-02 [#39](https://github.com/boburning/pinch64/issues/39) | [Regroup and replay](AGENT_TESTING.md#reclassifying-a-failure) existing evidence. Retain only fields needed to reproduce or distinguish causes. |
| A costly unexplained miss | M6-01 [#3](https://github.com/boburning/pinch64/issues/3), #454 and M3-09 [#7](https://github.com/boburning/pinch64/issues/7) | Compare [load history](EXECUTION_STRATEGY.md#learning-from-misses) with optional, provenance-checked symbols or sections from a matching revision. Treat N64Recomp maps as hints. Verify the active overlay and visible instructions before trusting an address. Keep a useful diagnostic independently. Adopt metadata for preparation only if it beats local observations after validation, unused work and [later displacement](https://github.com/boburning/pinch64/issues/3#issuecomment-7741510935). |
| Before relying on recognized routines | M6-02 [#4](https://github.com/boburning/pinch64/issues/4) | Add [contextual near matches](TESTING.md#routine-recognition-controls) to E17/E18. Keep ordinary continuation and service equivalence separate from recognition. |

### December 15 audit follow-through

The owner accepted these dispositions on December 15, 2026 after a roadmap
audit and an independent assessment of it. They refine existing owners. They
add no milestone, package or beta gate, and the
[beta criteria](#11-beta-acceptance-criteria) are unchanged. The preview
announce conditions are the only release change. They add to the
[first published preview](PRODUCT_ROADMAP.md#public-presence-and-release-delivery)
prerequisites and M5-05's artifact obligations. They replace none of them.

| Disposition | Existing owner | Evidence or decision |
| --- | --- | --- |
| **Size the speed gap per title** | M3-07 [#10](https://github.com/boburning/pinch64/issues/10), M5-04 [#15](https://github.com/boburning/pinch64/issues/15) | Use the [installed intervals](#gameplay-efficiency) for each title. Require sustained 1× guest time under the [release budgets](TESTING.md#player-experience-measurement-and-release-budgets). Keep the [older Windows matrix](https://github.com/boburning/pinch64/issues/10#issuecomment-7731641400) as rendered, unpaced headless evidence. Retain 90 unpaced headless fields/s on the owner’s PC as a headroom goal only. |
| **Test execution changes against play** | [#10](https://github.com/boburning/pinch64/issues/10) and [#3](https://github.com/boburning/pinch64/issues/3) | The [Mario investigation](https://github.com/boburning/pinch64/issues/1263#issuecomment-7769462561) retained the reference CPU default. Use [identical-executable controls](../tools/bench/README.md#compare-builds). A reduction in host work or exits warrants a player check. Change defaults only after repeatable benefit with correct continuation. |
| **Use the December 16 comparison** | M5-03 [#40](https://github.com/boburning/pinch64/issues/40) | Keep the [three attract sequences](https://github.com/boburning/pinch64/issues/40#issuecomment-7759800013) as [scoped historical evidence](ECOSYSTEM.md#gopher64s-interpreter-economics). The [ordinary save comparison](https://github.com/boburning/pinch64/issues/40#issuecomment-7752313433) covers a different outcome. Neither qualifies sustained play. |
| **Try build settings on retail routes** | #10 | Under the [delivered performance options](#comparative-engineering-follow-through) row and its promotion and fallback rules, compare link-time optimization, one codegen unit and a higher x86-64 level on the owner's PC. Try each alone, then combine those that help. Keep a baseline x86-64 path. |
| **Keep one timing contract** | D05, D22 and D23, M2-04 [#29](https://github.com/boburning/pinch64/issues/29) | Add no reduced-timing mode. Bring the question to the owner under the [tradeoff workflow](DEVELOPMENT.md#resolving-tradeoffs) only if the attribution shows that required guest work, not its implementation, accounts for the shortfall. Decided on December 28 for the base runtime: [D34](DECISIONS.md#d34-delivery-boundaries). The exact machine still gets no reduced-timing mode. |
| **Preview before beta** | M5-05 [#41](https://github.com/boburning/pinch64/issues/41), M4-09 [#370](https://github.com/boburning/pinch64/issues/370), M4-04 [#11](https://github.com/boburning/pinch64/issues/11), #15 | Verify [clean Windows and Linux launches](https://github.com/boburning/pinch64/issues/41#issuecomment-7784693601) of the pinned standalone packages. Under the [owner's December 18 decision](https://github.com/boburning/pinch64/issues/41#issuecomment-7826749569), gated [preview releases](DEVELOPMENT.md#preview-releases) publish the standalone player and the libretro cores nightly and on request without the owner's PC. Use the [player candidate workflows](../tools/package/README.md#candidate-and-release-scope) for package checks on a pinned revision. A candidate run leaves the release and announcement gates open. Announce a labeled preview when Super Mario 64, Mario Kart 64 and Ocarina of Time each sustain 1× with audible output in the installed shipping configuration on the owner’s PC and the player returns to saved progress. Keep [Zelda’s cold return](https://github.com/boburning/pinch64/issues/370#issuecomment-7778392379) scoped to its package. The libretro condition for preview, that an older state cannot overwrite newer progress without consent, is met by default: M4-06 [#13](https://github.com/boburning/pinch64/issues/13) and M4-03 [#36](https://github.com/boburning/pinch64/issues/36) retain [save protection](../crates/pinch64-libretro/README.md#protect-saves-from-state-loads), with [Windows cancellation, incompatible loads, Pak and clock controls verified on d5043258](https://github.com/boburning/pinch64/issues/1261#issuecomment-7795166870). Steam Deck evidence on a named SteamOS build remains optional. |
| **Publish compatibility by title** | M5-02 [#39](https://github.com/boburning/pinch64/issues/39) | The [unattended survey](../tools/bench/README.md#survey-a-private-collection) records title-level Boots evidence under the [publication rule](TESTING.md#compatibility-evidence-levels). Repeat the [initial collection survey](https://github.com/boburning/pinch64/issues/39#issuecomment-7776011399) when execution or renderer changes warrant it. Check a known answer first. Keep inconclusive routes pending unless another route passes. Scanout digests alone cannot show motion. If the [earlier deep pass](https://github.com/boburning/pinch64/issues/39#issuecomment-7690581769) judged motion from them, its moving-picture count may be too high. |

The [first higher resolution trial](GRAPHICS_STRATEGY.md#first-higher-resolution-trial)
already tests upscaling as one fixed 2× launch scale.

### Gameplay research

A replay can still win a race after the game starts accepting a button one
controller read later. [E22](https://github.com/boburning/pinch64/issues/1944)
extends [paired input checks](TESTING.md#paired-input-and-timing-diagnostics)
to test which nearby inputs work. Start headless with a known shift that
preserves the winning attempt. Then, on independent material, try a Mario
Kart 64 start boost and a different engine. Hold starting conditions and
input history fixed within each comparison. Move one press relative to an
earlier cue, first by controller read and separately by guest time. Record
delivery and the first changed effect. Leave unobservable outcomes unknown.

Two existing packages can use this evidence independently.

- [M5-01](https://github.com/boburning/pinch64/issues/38) can rank hardware
  probes by which competing predictions they separate and sample regressions
  by behavior across the catalog. Compare with simple test orders and fixed
  suites on withheld cases. Count time saved, distinct failures and misses.
  Keep required checks and broad runs.
- [M6-01](https://github.com/boburning/pinch64/issues/3) can trace a rule
  from controller processing through object state to an outcome. Test unseen
  successes, failures and out-of-scope cases. Compare accuracy and upkeep
  with a manual check. A useful explanation can stand without a speedup.

**Which timings matter?** For [memory contention and hidden pixels](https://github.com/boburning/pinch64/issues/1911),
hold inputs fixed. In a test program, compare an intermediate read near a
predicted deadline with a harmless later read. Track the first changed guest
decision and visible consequence, including observer costs and uncertainty.
Use the existing M5-01 probe comparison. Require independent console evidence
before adopting a model. Guest time must stay independent of host GPU timing.

**What else can a recovered fact explain?** Under M6-01, compare a scoped
rule with a direct check. A slot-selection rule might diagnose a failed load
and verify preserved progress. A viewport rule might help an enhancement
or isolate a mod interaction. Record measured benefits separately from
execution speed, including false matches, refusals, author time and upkeep
after updates. Distinguish a new revision from a different engine. Keep
[the G2 sequence](#generalized-whole-game-progression) and discard costly
generalizations.

**Does the old progress still work?** [E23](https://github.com/boburning/pinch64/issues/1956)
extends [cold-boot comparisons](https://github.com/boburning/pinch64/pull/1932).
A new save can replace the backup under test. Isolate every writable medium
before boot. On one fresh copy test recovery before saving. On another earn
progress, save and restart. Check a specific objective even when totals
agree. Report unknown if a startup write erased the evidence. Only consider
[a player check](PRODUCT_ROADMAP.md#checking-progress-and-personalizing-play)
after a repeatable benefit on two unrelated save systems.

Keep these diagnostics separate from E21 routes, scripts, keys and reserved
material. Use an authored fixture when independence is uncertain. Preserve
[D33](DECISIONS.md#d33-delivery-boundaries), including its stop on new compiled CPU units and recognizers in the ordinary machine.
No result authorizes behavior replacement, changes a gate or establishes
hardware accuracy. [Practice and playable comparisons](PRODUCT_ROADMAP.md#practice-and-playable-comparisons)
can proceed on verified examples without a general rule extractor.

## 9. Experiment register

Each experiment starts with a written question, comparison workload, correctness condition, metrics, and a bounded engineering allocation. End it with adopt, narrow, defer, or reject. Retain the findings and remove abandoned runtime code.

| ID | Experiment | Baseline | Adopt or continue when |
| --- | --- | --- | --- |
| E01 | Measure and qualify the initial Cranelift backend | Optimized IR interpreter | Total execution/compilation cost materially improves with preserved observations, demonstrated native execution coverage, and manageable memory/deployment cost. |
| E02 | [Alternative code generation](EXECUTION_STRATEGY.md#compiler-choice) for a measured CPU or RSP limitation (D11) | Same region, guards, helpers, target and continuation with Cranelift | Compare only when a compiler cost or host limitation remains after simpler changes. Require a reproducible gain or needed host capability worth the build, distribution, memory and maintenance costs. End the trial if existing lowering delivers the same result. |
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
| E15 | Generalized discovery, adaptive regions and AOT (M6-01) | A runnable consumer and relevant decoding, mapping/loading, execution and lifetime behavior for its declared contract | Separate discovery, optimization and scheduling hypotheses. Same-machine work uses M3-03 where applicable; E20 declared its corresponding boundaries and needed no production JIT speedup or persistent-cache adoption. Demonstrate frozen-workload benefit and record CPU/RSP scope, manual work and per-content costs. No-runtime-compilation and compiled-only closure retain separate [qualification](TESTING.md#whole-game-execution-qualification). |
| E16 | Safe adaptive controls and live scale transitions (M3-04/M3-05, M6-27) | Fixed qualified renderer/settings; paced fixed-quality sessions after M4-04 exists | Native/hidden/TMEM state, pending effects, and visual history survive transitions; change and rollback costs are bounded. Comparable paced trials improve sustained output health or usable quality without guest divergence, latency regression, or oscillation. Record supported controls/hosts and live versus startup-only findings; a defer/reject result does not block baseline rendering or require a replacement. |
| E17 | One shared-machine native specialization (M6-02) | Best qualified ordinary compiled form and an improved compiled form | A bounded native equivalent preserves all claimed intermediate effects, faults, time and continuation. Include guards/state-transfer cost, two independently linked programs, a withheld example and rejected near matches. Retain useful analysis/IR results if substitution is declined. |
| E18 | Homegrown native-service ownership (M6-02) | Authored guest timer/message/yield service with independent expected behavior and compiled callbacks | Exercise pending operations, callback return, a dynamic-code/indirect boundary and a second fixture. Establish reference/IR continuation with substitutions disabled at every exposed boundary or define a separate runtime contract. Measure work reduction, host cost, determinism, lifecycle and shared implementation. A positive result permits later game/reuse qualification; an isolated stub cannot close it. |
| E19 | [Compilation scheduling and tiered promotion](EXECUTION_STRATEGY.md#compiler-scheduling-and-promotion) (M3-02/03/07) | Current synchronous demand execution with the same guest work | Trial only for measured compilation stalls or repeated hot work. Require equivalent guest continuation, reproducible player benefit and bounded contention, memory and wasted work. |
| E20 | [Prepared native runtime and transfer](#prepared-native-gameplay-and-transfer) (M6-01/02) | Default-player route and scoped reusable component candidate; independent of old E17/E18 success, faster CPU JIT or cache adoption | Declare the runtime and finite budget with numerical route-level gates, demonstrate useful gameplay/preparation/internal fallback, then freeze shared runtime/translator/bridge/recognizers/preparation for a different workload. Account for manual facts, behavioral patches and total cost; decide reuse, adapt, narrow or reject before separate product adoption. [Evidence](TESTING.md#prepared-native-gameplay-and-transfer). Its checkpoints were closed on December 23 as superseded, not as passed; E21 replaces them. |
| E21 | [Per-game factory test](#december-23-status) (M6-01/02, [D33](DECISIONS.md#d33-delivery-boundaries)) | The interpreted base runtime on each game's frozen scoring route and coverage script, and the exact machine for named actions, audio and saves | All four parts of the [frozen gate](audits/2026-12-22-native-builds-proposal.md#5-phase-a--the-factory-test) pass over five games: a code map without a decompilation on all five, a working native build on at least three with one unkeyed, a checked gain on one or two, and a median cost within its limit that falls from the first game to the fifth. Its outcome table names the step to propose; a step outside phase A needs its own decision. Headless research only; a pass authorizes no product work by itself. |
| E22 | [Probe gameplay response windows](#gameplay-research) alongside M5-01 | One replay, withholding a press and equal-cost simple variations | Spend one session on authored controls. Detect a dropped pulse and both edges of a shifted window while unchanged runs agree. Continue only for a reproducible extra finding or resolved false alarm worth the cost. Check another engine before reuse. |
| E23 | [Check saved progress through recovery and continued play](https://github.com/boburning/pinch64/issues/1956) alongside M5-01 | Format reader, manual preview and ordinary save/reload | Spend one session on an authored two-copy fixture. Distinguish valid but different histories, intentional repair and a skipped record without touching originals. Require an extra finding over the simplest check and no false reassurance. Otherwise retain useful regressions and stop. |

E01 measures the approved initial CPU backend and E13 resolves the approved RSP reuse question early. E02–E11 are triggered by concrete evidence or product readiness. E12 and E14 are staged optional late-M3 evaluations. E15/E17/E18 retain M6 ownership and the early research entry points above, separately from later execution/product qualification. A defer or reject decision remains valid when the measured benefit does not justify implementation. E16 begins with renderer capability/state/cost evidence in M3 and validates policy outcomes under actual pacing in M4; it can narrow live control to existing safe effects or startup-only scale selection. Neither a second compiler comparison, E04 shader migration, persistent caching, broader AOT, native-service experiments, nor live internal-resolution switching is an initial delivery gate.

### Recorded outcomes of execution research

Read this before proposing or starting execution research, so that an earlier result is built on and not repeated. Each row states what its linked record states: what was tested and where, the result, and what the record itself left open. A result holds for that implementation, workload and host. The linked record owns the detail and the full conditions. This index authorizes nothing: [D33](DECISIONS.md#d33-delivery-boundaries), [D34](DECISIONS.md#d34-delivery-boundaries), [D35](DECISIONS.md#d35-delivery-boundaries) and the [research rules](WORK_SELECTION.md#research-and-effectiveness) govern what may start, and several rows are items the owner stopped or parked. When execution research stops or is parked, add a row in the change that records the result. The [December 29 assessment](audits/2026-12-29-agent-autonomy.md#what-the-stopped-research-shows) gives a dated reading of these rows; it changes none of them.

| What was tried | When and where | Recorded result | What the record left open | Record |
| --- | --- | --- | --- | --- |
| Compiled CPU code in the exact machine: windows with linking, prepared units, compiled units inside resident windows | December 15, a Windows release build, three games; December 19 to 20 on one cloud host with software drawing | On December 15 native CPU code was 8 to 11% faster than the reference with compiled RSP blocks on. After the interpreter improved, no design reached its target of 0.85 times the reference's emulation-thread time. Units inside resident windows were 1.036 times slower. The path was removed on December 28 | Its earlier reopening criteria are historical: "The path is gone, so these no longer apply" | [Execution strategy](EXECUTION_STRATEGY.md#native-cpu-speed-measured-and-removed), [#10](https://github.com/boburning/pinch64/issues/10#issuecomment-7731641400) |
| RSP leads on a second host thread | December 14; owner's PC; three games | 20 to 23% slower with identical output. Retail microcode reaches a COP0 issue every few hundred ticks, so a lead covered less work than its hand-off cost | "A worker would only pay off if it could also run across COP0/DMA issues" | [#1013](https://github.com/boburning/pinch64/pull/1013#issuecomment-7688677870), [diagnosis](https://github.com/boburning/pinch64/pull/1013#issuecomment-7688865520) |
| Exact-timing redesign of the CPU and RSP loops | December 21; cost account on one cloud host; nothing built | Projected at about 1.17 times in one game against a target of 1.5 | Building elements 1 and 2 alone "would need an owner decision to accept a lower bar" | [#10](https://github.com/boburning/pinch64/issues/10#issuecomment-7925853555) |
| E20: prepared code with recognized native services | December 21 to 22; one tuned game and one withheld game | The frozen transfer failed on a boot entry address. An unscored follow-up stopped at library code it did not recognize: "Recognition was therefore all or nothing" | The hybrid that keeps the game's own kernel followed | [Execution strategy](EXECUTION_STRATEGY.md#hybrid-with-the-games-own-kernel), [#4](https://github.com/boburning/pinch64/issues/4#issuecomment-7917014279), [#4](https://github.com/boburning/pinch64/issues/4#issuecomment-7934409821) |
| E20 hybrid: compiled CPU regions on the game's own kernel | December 22; five games on a cloud host; one game on the Steam Deck, not scored | No reliable gain from compiled CPU code on the cloud host. On the Steam Deck it was 1.07 times as fast in one game, unscored | The proposal records that the speed test said compiled CPU code "needs a new design" | [#4](https://github.com/boburning/pinch64/issues/4#issuecomment-7960185789), [proposal](audits/2026-12-22-native-builds-proposal.md#2-the-bet) |
| Early hand-off of drawing commands | December 23, six games, and December 28, three games, on the Steam Deck | Guest output identical. At one setting 51% of the publishing wait was recovered in the six-game mean. In the later run one game held full speed in three of three runs against none of two, with part of that difference possibly from the processor's clock. It costs more processor time and is slower without a hardware GPU | Parked by the owner on December 23. Adopting it is the owner's decision | [D33](DECISIONS.md#d33-delivery-boundaries), [#4](https://github.com/boburning/pinch64/issues/4#issuecomment-8149677613) |
| E21, phase A of the native builds proposal | December 23 to 27; two rounds of five games | Phase A has not passed. A1, A2 and A3 passed in the first round. A4's clause that the fifth game costs less than the first missed in both rounds, so the catalogue starts small and may grow | The A4 gate and its misses stand. On December 28 the owner removed the later comparison of the last ten games' cost with the first ten's. A route well past each opening area and a speed gain from a native build are not shown | [D33, December 27](DECISIONS.md#december-27-catalogue-scope), [December 28](DECISIONS.md#december-28-speed-direction-for-native-builds) |
| Native build against the interpreted base runtime | December 28; five games, seven paired rounds, cloud host with software drawing | The native build used more emulation-thread time in three games and less in two. A second host did not show the loss in one of the three | The claims cover that host and those routes. The result led to #2299 | [#2128](https://github.com/boburning/pinch64/issues/2128#issuecomment-8141104673) |
| Smaller compiled code and hot-first layout | December 28; three games, seven rounds, cloud host. A counter run on a second host was declared in the same thread | No arm reached the gate, which asked whether one cause removes 10%. Smaller code was above base with its whole interval in two games, at 1.054 and 1.069 | Stage 2 and a confirmation round did not run | [#2299](https://github.com/boburning/pinch64/issues/2299#issuecomment-8160064267) |
| Compiling only the most-run functions | December 28 to 29; five games, ten rounds, cloud host. The cut came from the timed route: "a diagnosis. It is not a product method" | No arm reached the gate. The 90% selection was cheaper than interpreting in all five games by estimate, with the whole interval above 1 in four. The 99% selection cost more than interpreting in two games | The claims "say nothing about a hardware GPU or a frame rate". The 10% needed to win has no recorded reason. The 90% selection also missed the separate gate reading, in one game (lower end 0.989). On December 30 the owner asked for a second look on the merits. [#2522](https://github.com/boburning/pinch64/issues/2522) plans it with the later lean generator | [#2299](https://github.com/boburning/pinch64/issues/2299#issuecomment-8175901061) |
| Direct hand-off between compiled functions | December 29; two games, six rounds, cloud host | No gain in the deciding game, which "had little room". The item stopped by its rule and the issue was closed | "Linking functions to each other for good, or keeping guest registers in host registers across them, was not tried." "The Steam Deck was not used." Another generator "is a separate decision" | [#2299](https://github.com/boburning/pinch64/issues/2299#issuecomment-8183422876) |
| Lean Cranelift generator in real games | December 29; four games, four rounds, cloud host where repeated totals varied by 7 to 38%. The two deciding games used the 99% plans | Equal work in all four games. The predeclared measure was below 1.02 in both deciding games, so the screen stopped. The paired intervals still include 1.05; a check that was not predeclared excludes it. About a third of the interpreter's host instructions for each guest instruction "did not become time" | "The cause was not measured." Another variant of function-sized compiled code "should not start without a measured reason to expect a different outcome". The next row times this generator on the Steam Deck | [#2384](https://github.com/boburning/pinch64/issues/2384#issuecomment-8190022479) |
| The same lean generator on the Steam Deck, with hardware counters | December 30; the same four games, up to 3,500 fields each, nothing drawn, 99% plans; five pairs for thread time and two rounds with counters | Equal results in all 104 runs. The lean code used 0.940, 0.935, 0.929 and 0.873 times the interpreted emulation-thread time in games 5, 3, 1 and 2, and less than 0.95 in every pair. Inside bursts it ran 0.50 to 0.64 times the host instructions in 0.66 to 0.80 times the cycles. Bursts were only 20 to 38% of the thread's cycles when interpreted. No main cause was shown for cycles falling less than instructions. Data fills contribute, at prices that are upper bounds. A reading that was not declared points to instruction supply, about 2 to 4% of the thread. The cloud screen above did not speak for the Deck | Drawing on, functions chosen from other play and a second build of the same code were not tried. Both sides used the research runtime, so it says nothing about the base runtime's engine in `main`. [#2522](https://github.com/boburning/pinch64/issues/2522) is the next step | [#2384](https://github.com/boburning/pinch64/issues/2384#issuecomment-8226316808) |
| Leaner forms of the base runtime's interpreter | December 30; four forms on one cloud host, two to five games; two of them on the Steam Deck, four scenes, two rounds | Guest results equal. On the Deck the two forms used 0.980 and 0.976 times today's emulation-thread time. By the declared reading that is a small gain, short of the 5% floor. Two rounds alone are too few to exclude 5%, and the Deck run had no second build of the same code. On the cloud host no form saved emulation-thread time beyond the noise, and decoding each line once was slower. The implementation fell short; this is not evidence against the approach. Hardware counters on the Deck then put about a fifth of game-code cycles in wrong branch predictions and 4 to 6% in data waits, prefetches not counted. Direct jumps between handlers had 0.92 times today's wrong predictions. Lean handlers with repaired loads had 1.08 times, with 0.83 times the host instructions and 0.93 times the cycles | Parked. Not tried: a plain speed run of the lean handlers with repaired loads on the Deck, direct jumps in a profile-guided build, and handling frequent pairs together, which could at best halve the dispatch jumps. Reopens for a form not yet timed on the Deck, with a measured reason to expect a saving larger than the smallest difference the planned rounds can show there, stated beforehand and with a second build of the same code. For the lean handlers with repaired loads, which used 0.96 times the thread time in the counter run, that means a run planned to show about 4%. Also reopens if guaranteed tail calls reach stable Rust. Until December 30 the condition was 5% of the emulation thread, a number with no recorded reason ([change](https://github.com/boburning/pinch64/issues/2475#issuecomment-8224913308)) | [#2475](https://github.com/boburning/pinch64/issues/2475#issuecomment-8211836481), [log](https://github.com/boburning/pinch64/issues/2475#issuecomment-8211251871), [counters](https://github.com/boburning/pinch64/issues/2475#issuecomment-8213385954), [second counter run](https://github.com/boburning/pinch64/issues/2475#issuecomment-8214236733) |
| Compiled RSP code on an ARM64 phone, exact machine and base runtime | December 29; one batch on one phone, headless; four small public programs checked, one timed over four rounds | Guest results equal. The base runtime with compiled RSP code took 6.64% more time than the exact machine interpreting the RSP, so the trial's one criterion was missed and it stopped. In the same rounds the exact machine with compiled RSP code took 0.27 seconds per guest second against 2.63. That comparison was outside the criterion | No game was run, and the large gain "belongs to this loop". Android stays on the exact machine with an interpreted RSP. On December 30 the owner asked for a second look on the merits: [#2520](https://github.com/boburning/pinch64/issues/2520) | [#4](https://github.com/boburning/pinch64/issues/4#issuecomment-8197136319) |
| Saves written on a separate thread | December 25; owner's PC, one game, 32 save confirmations on a hard disk and an SSD, before the base runtime became the default | On the hard disk missing sound frames fell from 4,881 to 333 and affected confirmations from six of six to two of six. The SSD had no gaps either way. A preset criterion on guest progress was missed by a median of 8.36 ms of guest time, which "cannot establish a sustained slowdown". A separate criterion, for claiming that the gaps were gone, was also missed: two confirmations still had one. Saving stayed as it was | A process that dies while a save is pending can leave only the earlier generation. A sustained backlog is not absorbed. On December 30 the owner asked for a second look on the merits: [#2521](https://github.com/boburning/pinch64/issues/2521) | [#11](https://github.com/boburning/pinch64/issues/11#issuecomment-8063554755), [interruptions](https://github.com/boburning/pinch64/issues/11#issuecomment-8063954042) |
| Persistent reuse of compiled blocks and preparation of known code (E12, E14) | December 17 to 19; bounds from compile time on the CPU path that was removed on December 28 | Compile time was too small a share to repay either. Both were deferred | E14 is revisited when a compile-related frame-time tail that a player can see, a cold launch that compilation delays materially, or a costlier demand compiler is measured | [#6](https://github.com/boburning/pinch64/issues/6#issuecomment-7800478651), [#7](https://github.com/boburning/pinch64/issues/7#issuecomment-7865656378) |

## 10. Verification and performance policy

### Evidence hierarchy

Use [independently derived expectations](TESTING.md#evidence-and-independent-expectations)
and record their provenance and scope. Comparators can reveal a difference;
hardware observations and primary specifications establish the expected result
where available.

### Proposed diagnostic result contract

The [case guide](../cases/README.md#outcomes) owns the implemented report format
and outcome vocabulary. Apply the [qualification protocol](TESTING.md#observe-the-real-contract)
to comparison and completion, actual backend execution, canonical observations,
ordered effects and bounded trace output. M2-04/M2-06 stage device and snapshot
observations; M3-01–03 stage comparable reference and accelerated stops and
backend attribution before broad checkpoint-based divergence search.

### Test layers

See [focused test selection](TESTING.md#choose-the-smallest-useful-boundary).
Use generated inputs and fuzzing for difficult cases. Consider bounded
Kani/SMT/Alive2 checks for a consequential transformation or HDL/Verilator for
a useful independent model of a hardware question.

### Compiled-code reuse and transition evidence

Add focused redistributable cases as M3-02/M3-03 and the optional M3-08/M3-09 implementations become available:

- Load different executable overlays at the same address and exercise indirect targets absent from compiled coverage.
- Change executable memory through CPU/DMA paths and vary mappings/cache operations; check the instructions the guest can actually see, including cases where a RAM write is not yet instruction-visible.
- Deliver timer/device events and precise exceptions during native execution, comparing ordered effects as well as endpoint state.
- Force allowed transitions among reference, demand-JIT, and cached/precompiled paths; reconstruct required state before fallback and avoid repeated partial side effects.
- Save under one qualified backend and restore under another, including with the compiled cache deleted or rejected. Compare continuation and unfinished operations for the declared supported snapshot contract.
- Reject incomplete, stale, wrong-target, or incompatible compiled artifacts before execution; revalidate publication against guest changes and retire code safely after active references are gone.

Report actual reuse/native execution, cache acceptance/rejection, fallback reasons, and the first meaningful divergence. Preserve independently specified instruction cases and hardware-derived evidence because engines sharing IR can share a mistake. These are staged behavioral acceptance cases, not new compiler requirements for M0/M1 or a mandatory every-title/every-host matrix for each PR.

For D29/D30, include the consumer that gives program information its value,
absent/stale/wrong-revision and near-match refusal, a frozen implementation on a
withheld workload, and maintenance across changed code and compiler/timing
contracts. E17/E18 need independently specified effects and interrupted
continuation. Shared-machine native services must restore with substitutions
disabled; a separately classified runtime reports its own checkpoint and feature
evidence. Stage these cases with the capability being claimed under the
[execution and native research qualification](TESTING.md#shared-execution-and-native-qualification).

### Adaptive-quality evidence

The first beta renders at fixed native 1× by default ([D32](DECISIONS.md#d32-delivery-boundaries)), so these checks apply to M6-27 and any later release that enables Auto. Stage D22 tests with the functionality they qualify, using the existing case/trace and renderer facilities:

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

**Start with evidence available at no cost.** From M2 onward,
[M5-01/#38](https://github.com/boburning/pinch64/issues/38) and the affected
subsystem owner should take a live discrepancy or a
[deferred measurement](https://github.com/boburning/pinch64/issues/1421) and
[check existing evidence](TESTING.md#resolve-a-hardware-question) first.
Prefer a public recording, pinned diagnostic or small authored case that can
settle the question. Retain a regression that detects the wrong behavior on
applicable execution paths, or document the precise observation still missing
and the approximation it limits. Use other emulators only for a specific
unanswered question.

Seek a reproducible contributor capture before considering a local N64 and
SummerCart64. That future option is independent of
[emulating flashcart interfaces](https://github.com/boburning/pinch64/issues/404).
No purchase or physical runner is required for M2 closure or Required CI.
The release owner assesses outstanding gaps at beta acceptance.

Use [save-seeded scenes](TESTING.md#save-seeded-scenes) to shorten active
investigations from runnable M2 workloads. M5-01/#38 retains useful reproductions;
M5-02/#39 records their observed scope. Reuse existing cartridge, input, control
and benchmark interfaces, selecting scenes by the behavior under investigation.
Use the [recommended A–D tiers and numbered order](SAVE_FIXTURES.md#recommended-development-order)
for otherwise comparable ready work; relevant later cases can advance without
waiting for earlier tiers to finish.
M2-07/#454 and M4-03/#36 own additional control or normal-save handoff work when
needed. Prepared source bytes are intake evidence; a new preparation framework
or completion of the researched title list is not a delivery prerequisite.

### Practical CI

See the [CI and merge contract](DEVELOPMENT.md#ci-and-merge-contract) for the
standing checks, and [choose the smallest useful boundary](TESTING.md#choose-the-smallest-useful-boundary)
for verification selected by the changed contract and host scope.

### Performance measures

Use the [measurement protocol](TESTING.md#measurement-and-control-evidence)
and [host scope](TESTING.md#development-targets-and-release-qualification).
Set budgets from M1/M2 baselines and the declared floor, then qualify paced
and sustained behavior in M4/M5. Include snapshot/restore cost where a workload
depends on it. For developer tooling, measure time to reproduce, localize and
verify concrete failures, subsystem build time and diagnostic usefulness.
Preserve coverage and confirm that the intended backend actually ran.

## 11. Beta acceptance criteria

Reserve the first beta for a coherent, dependable product that gives its
intended players a practical reason to choose Pinch64 through a useful,
integrated capability from the long-term native-execution and reusable
program-understanding direction. Demonstrate that value through normal use of
the installed product and show what transfers beyond its first implementation
workload. A headless result or a promise of later value does not establish beta
readiness.

Timing and product scope follow demonstrated usefulness and readiness, without
an arbitrary release date, title quota or feature quota. Qualified previews
continue under their existing publication and announcement conditions. This
does not require the complete catalogue, every planned feature or platform,
compiled-only execution or success of a particular compiler experiment.
Research stop rules, adoption approvals and the concrete requirements below
remain in force.

The combined PC beta covers Windows and native Linux through the standalone
player and a named real libretro frontend, with separate qualification for all
four OS/frontend combinations. A narrower platform-specific beta may be
published after an explicit [scope decision](DEVELOPMENT.md#resolving-tradeoffs),
with every applicable gate met for its named configurations and other builds
remaining previews. That release does not complete the combined PC beta milestone.
Scope claims to actual OS, backend, driver, frontend and workload evidence under
the [host policy](TESTING.md#current-host-verification-scope). WSL evidence covers
its tested configuration; it does not establish native Linux qualification.
Additional device qualification belongs to its host release, including
Android lifecycle, resource rebuilding, recovery, thermals and power.

Agents may perform every check under the [validation operator rule](TESTING.md#validation-operators).
Required endpoint observations and independent review remain part of acceptance.
Keep one concise candidate acceptance record on [M5-04 / #15](https://github.com/boburning/pinch64/issues/15):
source and package identities, the intended player task and benefit, a relevant
comparison and question-specific success condition, qualified configurations,
the declared representative cohort and objectives, predeclared windows and budgets,
linked evidence, each gate's
result and the owner of remaining work. Link #41's package record and #39's
compatibility evidence instead of copying their results. Carry forward unaffected
evidence with its applicability explained; rerun affected paths when inputs change.
Choose coverage from the claimed capabilities and risks, not a product-size target.

Record an accepted limitation with its scenario, consequence, affected claim and
decision. It neither supplies missing evidence nor promotes a compatibility level.
For example, the [accepted Kart course-load sound hitch](https://github.com/boburning/pinch64/issues/1264#issuecomment-7923943984)
retains its existing audio target and does not excuse lost guest time or later
gameplay audio gaps. Deferred physical-input observations remain pending for a
capable runner; an agent may supply them. Any narrower device or mode promise
needs the same explicit scope decision as other changes to accepted requirements.

| Outcome | Release evidence |
| --- | --- |
| Compressed standalone content | The shipped PC player opens supported ZIPs offline through Open, drag-and-drop and positional launch. Single-game ZIPs open automatically. Multi-game ZIPs offer a choice. Verify canonical identity and existing progress, bounded handling, cancellation and recovery. Include 7-Zip if it passes its separate [format qualification](TESTING.md#compressed-cartridge-qualification). Android and libretro retain their own storage and delivery contracts. |
| Open and play with defaults | From the delivered package and clean settings, load each supported cohort case by the normal cartridge path and reach its declared playable session. With automatic hardware selection enabled by default, demonstrate required memory, cartridge save boards, standard controller ports, Controller Pak and qualified Rumble Pak selection across the declared cohorts. Verify offline defaults, generic launch, user overrides and recovery on the shipped standalone and libretro paths. Use baseline rendering and supported input. Record interventions and unavailable modes. Zero required per-title technical changes for the declared default cohort. |
| Faithful and consistent guest behavior | Pass focused hardware-derived and renderer cases, including native framebuffer/depth/coverage effects and VI, device order and timing. Compare identical guest inputs at declared boundaries across the exact machine's qualified paths, and hold the base runtime to its own declared timing and its [check of games](DECISIONS.md#condition-for-switching-it-on). Preserve hardware slowdown and non-uniform native game cadence while sustaining 1× guest time. Publish reproducible evidence and known differences. |
| Smooth, responsive play | Meet the scoped budgets defined with the [measurement protocol](TESTING.md#player-experience-measurement-and-release-budgets). Record first usable output, deadline/tail behavior, audio underruns and sync, input-to-output latency, peak/sustained memory and session continuity for representative loads. Keep compiler and renderer stalls distinguishable. |
| Controls and local multiplayer | Exercise documented defaults, remapping, C-buttons, analog movement, two-, three- and four-player play, controller reconnect, per-port Controller Pak ownership and rumble on the declared host paths. See [M4 input coverage](#input-and-peripherals). |
| Progress and recovery | Protect previously committed cartridge and Controller Pak data at the applicable interruption boundaries. Verify a cold restart and an update over representative existing data. Versioned snapshots reproduce continuation across the paths claimed; a failed restore leaves the session and save data intact. Verify libretro handoff with a single save owner. |
| Standalone and libretro journeys | Verify accessible standalone controls and recovery, plus real libretro negotiation, lifecycle, callbacks, supported devices, save memory and serialization. Each host owns its documented integration and presents supported capabilities clearly. |
| Safe performance controls | Verify correct fallback at execution boundaries, bounded resources and compatible restore without compiled artifacts. Rendering stays at its launch scale, native 1× by default, and reports its effective setting and sustained limits ([D32](DECISIONS.md#d32-delivery-boundaries)). Ship no automatic quality mode or live transition. Take the exact machine where the base runtime does not cover the host or a feature, and report the engine in use ([D34](DECISIONS.md#d34-delivery-boundaries)). |
| Compatibility and updates | M5-02 reports scoped compatibility and changes against comparable releases. Resolve blockers in the declared default workflows and conformance cases, including regressions and defects that threaten progress. If an unresolved defect requires containment, qualify only the explicitly bounded scope with the affected claim removed under the tradeoff policy. |
| Diagnostic completion | Each required case reaches its declared completion, passes its required comparisons, and exercises the actual selected backend. Failures, unsupported cases, timeouts, harness errors, skips and fallback-only runs leave the affected requirement pending. |
| A reproducible, explainable release | M5-05 verifies install, play, save, applicable upgrade or incompatibility handling, and recovery from the shipped artifact. Test whether representative failures let a player identify an action without editing technical settings. Supply accessible local guidance, deliberate privacy-preserving diagnostic export, and documented package inputs. |
| Useful, distinctive product value | Demonstrate a useful, repeatable benefit through the normal installed player and explain why it gives the intended player a reason to choose Pinch64 for the declared task. M6-01/#3 and M6-02/#4 identify the capability, evidence of transfer, and remaining manual or title-specific work. M5-03/M5-04 assess the delivered benefit against a relevant alternative or baseline for that task, including preparation, first use, sustained use, resource and maintenance costs where applicable. Reuse matching evidence and disclose limitations; an internal technique or an unintegrated proof alone does not qualify. Broad competitive superiority and a new external benchmark campaign are not prerequisites. |

Completion of persistent compiled caches, broader AOT, native-service experiments
or exports, rewind, netplay, automatic quality, higher internal resolution or live
internal-resolution switching is not individually required. A capability selected
to establish the beta's product value needs its applicable qualification and
adoption decision; this criterion authorizes none of those implementations or
changes to their existing boundaries. Online mode claims use the
[multiplayer qualification](TESTING.md#multiplayer-qualification) envelope.
A published evidence level is scoped to the tested scenario and configuration. See
[compatibility evidence levels](TESTING.md#compatibility-evidence-levels).

## 12. Development workflow and clean architecture policy

Use the [contribution guide](../CONTRIBUTING.md), [development policy](DEVELOPMENT.md),
[testing strategy](TESTING.md), and [dependency policy](DEPENDENCIES.md). Link work
to the stable package IDs above. Keep unusual hardware observations, provenance,
reproducing cases, and unresolved assumptions near the affected code or fixture.

## 13. Risk register

| Risk | First mitigation | Escalation trigger |
| --- | --- | --- |
| Hardware behavior remains uncertain | Evidence labels, focused hardware diagnostics, independent comparisons | Competing implementations agree differently or a title depends on the disputed behavior |
| Detailed timing overwhelms performance | Resumable contract with measured safe batching | Integrated profiles show timing work dominating |
| General compiler produces poor emulator code | Executable IR baseline and bounded backend comparison | Helpers, spills, guards, or compilation dominate |
| Guest cache correctness invalidates naive fast paths | Specify views before fastmem and code chaining | Instruction/data visibility tests diverge |
| Persistent artifacts or preparation select stale native code | Bind execution to guest-visible code, mappings, target/compiler/contract identity; revalidate publication and safely retire old links | Overlay, restore, cache rejection, or code-visibility cases diverge or reach obsolete code |
| Optional research delays ordinary delivery or drifts into independent game forks | Keep early M6 analysis/service slices bounded, preserve M3-08/09 optionality, classify D30 ownership and require common-revision second-game reuse | Ordinary play needs complete discovery/prepared artifacts, service feasibility is deferred behind unrelated milestones, or each new game needs another runtime fork |
| Recognition or substitution silently changes execution | Separate descriptive evidence, locally validated candidates and behavioral replacements; require near-match rejection and exact continuation | A plausible name/fingerprint bypasses code validity, effects repeat after fallback, or native state cannot resume through the claimed ordinary path |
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

The [original M0 assignment and bootstrap considerations](https://github.com/boburning/pinch64/blob/709df5c37ed1aa3580ea7b4d06d31448795d6403/docs/IMPLEMENTATION_PLAN.md#14-first-implementation-assignment)
record the initial planning baseline. Use the [M0 work packages](#m0--contracts-workspace-and-measurement)
for scope and the [fresh-checkout proof](DEVELOPMENT.md#m0-proof-from-a-fresh-cloud-checkout)
for the reproducible workflow.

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

- [nemu64-test](https://github.com/thelemmy/nemu64-test) and the [original n64-systemtest migration notice](https://github.com/lemmy-64/n64-systemtest) — upstream provenance for the [pinned conformance baseline](TESTING.md#nemu64-test-baseline).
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
